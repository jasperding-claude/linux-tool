use super::super::engine::Engine;
use super::*;
use crate::machines::Reason;
use serde_json::{json, Value};

/// Feeds one state every two seconds, like the application does.
struct Bench {
    alerts: Alerts,
    settings: AlertSettings,
    time: i64,
    offset: i64,
    no_network: bool,
}

const WALL: i64 = 1_000_000;

impl Bench {
    fn new() -> Self {
        Self {
            alerts: Alerts::default(),
            settings: AlertSettings::default(),
            time: 0,
            offset: WALL,
            no_network: false,
        }
    }

    fn check(&mut self, states: &[MachineState]) -> Vec<Raised> {
        self.time += 2000;
        let now = Now {
            wall: self.time + self.offset,
            mono: self.time,
        };
        self.alerts
            .evaluate(now, &self.settings, states, self.no_network)
    }

    /// Repeats the state, with fresh samples while connected. Returns the seconds
    /// after which each alert was raised.
    fn hold(&mut self, state: &MachineState, seconds: i64) -> Vec<i64> {
        let start = self.time + 2000;
        let mut raised = Vec::new();
        while self.time < start + seconds * 1000 - 2000 {
            let mut state = state.clone();
            if state.connection == Connection::Connected {
                state.last_sample_at = Some(self.time);
            }
            for _ in self.check(&[state]) {
                raised.push((self.time - start) / 1000);
            }
        }
        raised
    }

    fn kinds(&self) -> Vec<Problem> {
        let active = self.alerts.active();
        active.into_iter().map(|alert| alert.problem).collect()
    }
}

fn machine(host: Value, runners: Value) -> MachineState {
    let saved = crate::Machine {
        id: "m".into(),
        name: "CI".into(),
        target: "ci".into(),
    };
    let mut state = Engine::new(saved, 1, Now { wall: 0, mono: 0 }).state;
    state.connection = Connection::Connected;
    state.last_sample_at = Some(-1);
    state.sample = serde_json::from_value(json!({
        "time": 0, "host": host, "runners": runners
    }))
    .unwrap();
    state
}

fn disk(used: u64) -> MachineState {
    let space = json!({"used": used, "available": 100 - used});
    machine(
        json!({"disks": [{"mount": "/", "space": space}]}),
        json!([]),
    )
}

fn memory(used: u64) -> MachineState {
    machine(
        json!({"memory": {"used": used, "total": 100, "swap_used": null, "swap_total": null}}),
        json!([]),
    )
}

fn runner(state: &str) -> MachineState {
    let runner = json!({
        "directory": "/ci", "registered": true, "name": "one", "github_url": null,
        "state": state, "job": null
    });
    machine(json!({}), json!([runner]))
}

fn offline() -> MachineState {
    let mut state = machine(json!({}), json!([]));
    state.connection = Connection::Waiting {
        reason: Reason::Interrupted,
        stderr: String::new(),
        retry_at: 0,
    };
    state
}

fn mount() -> Problem {
    Problem::DiskFull { mount: "/".into() }
}

#[test]
fn a_full_disk_is_reported_once_from_the_first_sample_until_it_recovers() {
    let mut bench = Bench::new();
    let raised = bench.check(&[disk(90)]);
    assert_eq!(raised.len(), 1);
    assert_eq!(raised[0].machine, "CI");
    assert_eq!(raised[0].problem, mount());
    assert_eq!(raised[0].percent, Some(90));
    let active = bench.alerts.active();
    assert_eq!(active[0].since, WALL + 2000);
    assert_eq!(
        serde_json::to_value(&active[0]).unwrap(),
        json!({"machine_id": "m", "kind": "disk_full", "mount": "/", "since": WALL + 2000})
    );
    // Going back and forth around the threshold is still the same alert.
    for used in [89, 90, 86, 99] {
        assert!(bench.check(&[disk(used)]).is_empty());
        assert_eq!(bench.kinds(), [mount()], "{used}");
    }
    assert!(bench.check(&[disk(85)]).is_empty());
    assert!(bench.kinds().is_empty());
    assert!(bench.check(&[disk(89)]).is_empty());
    assert_eq!(bench.check(&[disk(90)]).len(), 1);
    // Unmounted.
    bench.check(&[machine(json!({"disks": []}), json!([]))]);
    assert!(bench.kinds().is_empty());
}

#[test]
fn a_new_disk_threshold_applies_at_once() {
    let mut bench = Bench::new();
    bench.check(&[disk(92)]);
    bench.settings.disk_percent = 95;
    assert!(bench.check(&[disk(92)]).is_empty());
    assert!(bench.kinds().is_empty());
    bench.settings.disk_percent = 92;
    assert_eq!(bench.check(&[disk(92)]).len(), 1);
    bench.settings.disk_percent = 80;
    assert!(bench.check(&[disk(92)]).is_empty(), "still the same alert");
    assert_eq!(bench.kinds(), [mount()]);
}

#[test]
fn memory_must_stay_low_for_two_minutes_and_recover_for_one() {
    let mut bench = Bench::new();
    assert!(bench.hold(&memory(95), 118).is_empty());
    assert!(bench.hold(&memory(94), 2).is_empty());
    assert_eq!(bench.hold(&memory(95), 300), [120]);
    assert_eq!(bench.kinds(), [Problem::MemoryLow]);
    bench.hold(&memory(89), 58);
    bench.hold(&memory(90), 4);
    bench.hold(&memory(89), 60);
    assert_eq!(bench.kinds(), [Problem::MemoryLow]);
    bench.hold(&memory(89), 2);
    assert!(bench.kinds().is_empty());
}

#[test]
fn only_a_runner_that_was_running_can_stop() {
    let mut bench = Bench::new();
    assert!(bench.hold(&runner("not_running"), 200).is_empty());
    for state in ["idle", "busy"] {
        bench.hold(&runner(state), 2);
        assert!(bench.hold(&runner("not_running"), 60).is_empty(), "{state}");
        bench.hold(&runner(state), 2);
        assert_eq!(bench.hold(&runner("not_running"), 200), [60], "{state}");
        assert_eq!(
            bench.kinds(),
            [Problem::RunnerStopped {
                directory: "/ci".into(),
                name: Some("one".into())
            }]
        );
        bench.hold(&runner(state), 2);
        assert!(bench.kinds().is_empty());
    }
    bench.hold(&runner("not_running"), 100);
    let mut unregistered = runner("not_running");
    unregistered.sample.as_mut().unwrap().runners[0].registered = false;
    bench.hold(&unregistered, 2);
    assert!(bench.kinds().is_empty());
}

#[test]
fn an_outage_lasts_until_a_new_sample_arrives() {
    let mut bench = Bench::new();
    let online = machine(json!({}), json!([]));
    bench.hold(&online, 2);
    assert!(bench.hold(&offline(), 300).is_empty());
    bench.hold(&online, 2);
    let mut lost = offline();
    lost.last_sample_at = Some(bench.time);
    let mut hello = lost.clone();
    hello.connection = Connection::Connected;
    let mut raised = 0;
    for second in (0..=300).step_by(2) {
        // A connection without measurements does not count as recovery.
        let state = if second == 200 { &hello } else { &lost };
        raised = bench.check(std::slice::from_ref(state)).len();
        assert_eq!(raised, usize::from(second == 300), "{second}");
    }
    assert_eq!(raised, 1);
    assert_eq!(bench.kinds(), [Problem::Offline]);
    assert!(bench.check(&[hello]).is_empty());
    assert_eq!(bench.kinds(), [Problem::Offline]);
    bench.hold(&online, 2);
    assert!(bench.kinds().is_empty());
}

#[test]
fn a_machine_that_never_answered_is_not_lost() {
    let mut state = offline();
    state.sample = None;
    state.last_sample_at = None;
    assert!(Bench::new().hold(&state, 1000).is_empty());
}

#[test]
fn losing_the_network_here_is_not_an_outage_there() {
    let mut bench = Bench::new();
    bench.hold(&machine(json!({}), json!([])), 2);
    bench.hold(&offline(), 100);
    bench.no_network = true;
    assert!(bench.hold(&offline(), 1000).is_empty());
    bench.no_network = false;
    assert!(bench.hold(&offline(), 300).is_empty(), "timing starts over");
    assert_eq!(bench.hold(&offline(), 2), [0]);

    // Another machine still answers, so the network works.
    let mut bench = Bench::new();
    bench.no_network = true;
    let mut other = machine(json!({}), json!([]));
    other.machine.id = "other".into();
    let raised: usize = (0..200)
        .map(|_| bench.check(&[offline(), other.clone()]).len())
        .sum();
    assert_eq!(raised, 1);
}

#[test]
fn unknown_values_neither_raise_nor_clear() {
    let mut bench = Bench::new();
    let full = disk(95);
    let mut stale = full.clone();
    stale.stale = true;
    let mut away = offline();
    away.sample = full.sample.clone();
    for state in [&stale, &away] {
        assert!(bench.check(std::slice::from_ref(state)).is_empty());
    }
    bench.check(&[full]);
    let nothing = machine(json!({}), json!([]));
    let unreadable = machine(json!({"disks": [{"mount": "/", "space": null}]}), json!([]));
    let mut empty_but_stale = disk(1);
    empty_but_stale.stale = true;
    for state in [nothing.clone(), unreadable, empty_but_stale] {
        assert!(bench.check(&[state]).is_empty());
        assert_eq!(bench.kinds(), [mount()]);
    }

    let mut bench = Bench::new();
    bench.hold(&memory(99), 100);
    bench.hold(&nothing, 2);
    assert!(bench.hold(&memory(99), 100).is_empty(), "not continuous");

    let mut bench = Bench::new();
    bench.hold(&runner("idle"), 2);
    let mut hidden = runner("not_running");
    hidden.sample.as_mut().unwrap().processes_restricted = true;
    assert!(bench.hold(&hidden, 200).is_empty());
    assert!(bench.hold(&runner("unknown"), 200).is_empty());
    assert_eq!(bench.hold(&runner("not_running"), 100), [60]);
    bench.hold(&hidden, 100);
    assert_eq!(bench.kinds().len(), 1);
}

#[test]
fn durations_start_over_after_sleep() {
    // Depending on the system, the monotonic clock stops during sleep or not.
    for (wall, mono) in [(3_600_000, 0), (0, 3_600_000)] {
        let mut bench = Bench::new();
        bench.hold(&memory(99), 100);
        bench.offset += wall;
        bench.time += mono;
        assert_eq!(bench.hold(&memory(99), 130), [120]);

        let mut bench = Bench::new();
        bench.hold(&machine(json!({}), json!([])), 2);
        bench.hold(&offline(), 200);
        bench.offset += wall;
        bench.time += mono;
        assert!(bench.hold(&offline(), 300).is_empty());
    }
}

#[test]
fn every_kind_can_be_switched_off() {
    let mut bench = Bench::new();
    bench.check(&[disk(95)]);
    bench.settings = AlertSettings {
        disk_full: false,
        memory_low: false,
        runner_stopped: false,
        offline: false,
        ..AlertSettings::default()
    };
    bench.hold(&disk(95), 2);
    assert!(bench.kinds().is_empty());
    assert!(bench.hold(&memory(99), 200).is_empty());
    bench.hold(&runner("idle"), 2);
    assert!(bench.hold(&runner("not_running"), 200).is_empty());
    assert!(bench.hold(&offline(), 400).is_empty());
    // It was seen running while the switch was off.
    bench.hold(&runner("not_running"), 2);
    bench.settings.runner_stopped = true;
    bench.hold(&runner("idle"), 2);
    assert_eq!(bench.hold(&runner("not_running"), 100), [60]);
}

#[test]
fn removed_and_redirected_machines_start_afresh() {
    let mut bench = Bench::new();
    bench.check(&[disk(95)]);
    let mut moved = disk(95);
    moved.machine.target = "other".into();
    moved.sample = None;
    moved.last_sample_at = None;
    bench.check(&[moved]);
    assert!(bench.kinds().is_empty());
    bench.check(&[disk(95)]);
    bench.check(&[]);
    assert!(bench.kinds().is_empty());
}
