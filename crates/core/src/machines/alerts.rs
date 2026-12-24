//! Decides when a machine deserves attention. Runs only while the desktop application does.

use super::{engine::Now, Connection, MachineState};
use crate::{AlertSettings, AppState, AuthView, ErrorKind};
use pr_monitor_protocol::RunnerState;
use serde::Serialize;
use std::{collections::BTreeMap, time::Instant};

const MINUTE: i64 = 60_000;
/// A longer pause between two checks means that the computer slept.
const SLEPT: i64 = 30_000;
/// Percentage points a disk must recover before it can raise another alert.
const DISK_MARGIN: f64 = 5.;

/// What is wrong.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Problem {
    /// A file system is almost full.
    DiskFull {
        /// Where it is mounted.
        mount: String,
    },
    /// Memory has been nearly exhausted for a while.
    MemoryLow,
    /// A runner that used to run no longer does.
    RunnerStopped {
        /// Installation directory.
        directory: String,
        /// Registered name.
        name: Option<String>,
    },
    /// The machine cannot be reached any more.
    Offline,
}

/// A problem that has not been resolved yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Alert {
    /// Stable machine ID.
    pub machine_id: String,
    /// What is wrong.
    #[serde(flatten)]
    pub problem: Problem,
    /// When it began, in milliseconds on the desktop clock.
    pub since: i64,
}

/// A new alert, to be shown once as a notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raised {
    /// Display name of the machine.
    pub machine: String,
    /// What is wrong.
    pub problem: Problem,
    /// Usage of the disk or memory.
    pub percent: Option<u8>,
}

#[derive(Clone, Copy)]
enum Reading {
    Bad,
    /// Neither bad enough to raise an alert nor good enough to end it.
    Between,
    Good,
    Unknown,
}

/// One condition that has to last before it counts.
#[derive(Default)]
struct Timer {
    bad: Option<Now>,
    good: Option<Now>,
    active: Option<i64>,
}

impl Timer {
    /// Returns `true` when the alert begins.
    fn step(&mut self, now: Now, reading: Reading, raise_after: i64, clear_after: i64) -> bool {
        match reading {
            Reading::Bad => {
                self.good = None;
                if self.active.is_some() {
                    return false;
                }
                let start = *self.bad.get_or_insert(now);
                if now.mono - start.mono < raise_after {
                    return false;
                }
                self.bad = None;
                self.active = Some(start.wall);
                return true;
            }
            Reading::Good => {
                self.bad = None;
                if self.active.is_some() {
                    let start = *self.good.get_or_insert(now);
                    if now.mono - start.mono >= clear_after {
                        *self = Self::default();
                    }
                }
            }
            // Nobody knows what happened meanwhile, so durations start over.
            Reading::Between | Reading::Unknown => self.pause(),
        }
        false
    }

    fn pause(&mut self) {
        self.bad = None;
        self.good = None;
    }
}

#[derive(Default)]
struct Runner {
    name: Option<String>,
    has_run: bool,
    timer: Timer,
}

#[derive(Default)]
struct Machine {
    target: String,
    last_sample_at: Option<i64>,
    disks: BTreeMap<String, Timer>,
    memory: Timer,
    runners: BTreeMap<String, Runner>,
    offline: Timer,
}

impl Machine {
    fn timers(&mut self) -> impl Iterator<Item = &mut Timer> {
        self.disks
            .values_mut()
            .chain(self.runners.values_mut().map(|runner| &mut runner.timer))
            .chain([&mut self.memory, &mut self.offline])
    }

    fn active(&self) -> impl Iterator<Item = (Problem, i64)> + '_ {
        let disks = self.disks.iter().map(|(mount, timer)| {
            let mount = mount.clone();
            (Problem::DiskFull { mount }, timer.active)
        });
        let runners = self.runners.iter().map(|(directory, runner)| {
            let problem = Problem::RunnerStopped {
                directory: directory.clone(),
                name: runner.name.clone(),
            };
            (problem, runner.timer.active)
        });
        [
            (Problem::Offline, self.offline.active),
            (Problem::MemoryLow, self.memory.active),
        ]
        .into_iter()
        .chain(disks)
        .chain(runners)
        .filter_map(|(problem, since)| Some((problem, since?)))
    }
}

/// Follows all machines.
pub struct Alerts {
    start: Instant,
    previous: Option<Now>,
    disk_percent: Option<u8>,
    machines: BTreeMap<String, Machine>,
}

impl Default for Alerts {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            previous: None,
            disk_percent: None,
            machines: BTreeMap::new(),
        }
    }
}

impl Alerts {
    /// Examines the latest measurements. Call it every few seconds.
    pub fn check(&mut self, app: &AppState, machines: &[MachineState]) -> Vec<Raised> {
        let now = Now {
            wall: chrono::Utc::now().timestamp_millis(),
            mono: self.start.elapsed().as_millis() as i64,
        };
        let no_network = matches!(
            app.monitor.auth,
            AuthView::Verifying {
                error: Some(ErrorKind::Network)
            }
        ) || app
            .monitor
            .repos
            .iter()
            .any(|repo| repo.error == Some(ErrorKind::Network));
        self.evaluate(now, &app.settings.alerts, machines, no_network)
    }

    /// Problems that have not been resolved yet.
    pub fn active(&self) -> Vec<Alert> {
        self.machines
            .iter()
            .flat_map(|(id, machine)| {
                machine.active().map(|(problem, since)| Alert {
                    machine_id: id.clone(),
                    problem,
                    since,
                })
            })
            .collect()
    }

    fn evaluate(
        &mut self,
        now: Now,
        settings: &AlertSettings,
        states: &[MachineState],
        no_network: bool,
    ) -> Vec<Raised> {
        let slept = self
            .previous
            .replace(now)
            .is_some_and(|before| now.wall - before.wall >= SLEPT);
        if slept {
            self.machines
                .values_mut()
                .flat_map(Machine::timers)
                .for_each(Timer::pause);
        }
        // A new threshold applies at once, without the margin of the old one.
        let changed = self.disk_percent.replace(settings.disk_percent) != self.disk_percent;
        let disk_good = if changed {
            f64::from(settings.disk_percent) - 1e-9
        } else {
            f64::from(settings.disk_percent) - DISK_MARGIN
        };
        // Every machine is gone and so is GitHub: the problem is on this side.
        let cut_off = no_network
            && states
                .iter()
                .all(|state| state.connection != Connection::Connected);

        self.machines
            .retain(|id, _| states.iter().any(|state| state.machine.id == *id));
        let mut raised = Vec::new();
        for state in states {
            let machine = self.machines.entry(state.machine.id.clone()).or_default();
            if machine.target != state.machine.target {
                *machine = Machine {
                    target: state.machine.target.clone(),
                    ..Machine::default()
                };
            }
            let mut raise = |problem, percent: Option<f64>| {
                raised.push(Raised {
                    machine: state.machine.name.clone(),
                    problem,
                    percent: percent.map(|value| value.round() as u8),
                });
            };

            if state.last_sample_at != machine.last_sample_at {
                machine.last_sample_at = state.last_sample_at;
                machine.offline = Timer::default();
            }
            let connected = state.connection == Connection::Connected;
            if !settings.offline {
                machine.offline = Timer::default();
            } else if cut_off {
                machine.offline.pause();
            } else if machine.last_sample_at.is_some()
                // Connecting is not enough, only a new sample ends an outage.
                && !connected
                && machine.offline.step(now, Reading::Bad, 5 * MINUTE, 0)
            {
                raise(Problem::Offline, None);
            }

            let sample = state.sample.as_ref().filter(|_| connected && !state.stale);

            if !settings.memory_low {
                machine.memory = Timer::default();
            } else {
                let used = sample
                    .and_then(|sample| sample.host.memory.as_ref())
                    .and_then(|memory| percent(memory.used, memory.total));
                let reading = match used {
                    None => Reading::Unknown,
                    Some(used) if used >= 95. => Reading::Bad,
                    Some(used) if used < 90. => Reading::Good,
                    Some(_) => Reading::Between,
                };
                if machine.memory.step(now, reading, 2 * MINUTE, MINUTE) {
                    raise(Problem::MemoryLow, used);
                }
            }

            if !settings.disk_full {
                machine.disks.clear();
            } else if let Some(disks) = sample.and_then(|sample| sample.host.disks.as_ref()) {
                // An unmounted file system is no longer a problem.
                machine
                    .disks
                    .retain(|mount, _| disks.iter().any(|disk| disk.mount == *mount));
                for disk in disks {
                    let used = disk.space.as_ref().and_then(|space| {
                        percent(space.used, space.used.saturating_add(space.available))
                    });
                    let reading = match used {
                        None => Reading::Unknown,
                        Some(used) if used >= f64::from(settings.disk_percent) => Reading::Bad,
                        Some(used) if used <= disk_good => Reading::Good,
                        Some(_) => Reading::Between,
                    };
                    let timer = machine.disks.entry(disk.mount.clone()).or_default();
                    if timer.step(now, reading, 0, 0) {
                        let mount = disk.mount.clone();
                        raise(Problem::DiskFull { mount }, used);
                    }
                }
            }

            let runners = sample.filter(|sample| !sample.processes_restricted);
            if let Some(sample) = runners {
                machine.runners.retain(|directory, _| {
                    sample
                        .runners
                        .iter()
                        .any(|runner| runner.registered && runner.directory == *directory)
                });
                for runner in sample.runners.iter().filter(|runner| runner.registered) {
                    let known = machine.runners.entry(runner.directory.clone()).or_default();
                    known.name.clone_from(&runner.name);
                    let reading = match runner.state {
                        Some(RunnerState::Idle | RunnerState::Busy) => {
                            known.has_run = true;
                            Reading::Good
                        }
                        // It may have been retired before this application started.
                        Some(RunnerState::NotRunning) if known.has_run => Reading::Bad,
                        _ => Reading::Unknown,
                    };
                    if settings.runner_stopped && known.timer.step(now, reading, MINUTE, 0) {
                        let problem = Problem::RunnerStopped {
                            directory: runner.directory.clone(),
                            name: runner.name.clone(),
                        };
                        raise(problem, None);
                    }
                }
            } else {
                machine
                    .runners
                    .values_mut()
                    .for_each(|runner| runner.timer.pause());
            }
            if !settings.runner_stopped {
                for runner in machine.runners.values_mut() {
                    runner.timer = Timer::default();
                }
            }
        }
        raised
    }
}

fn percent(used: u64, total: u64) -> Option<f64> {
    (total > 0).then_some(used as f64 * 100. / total as f64)
}

#[cfg(test)]
mod tests;
