//! Ten-second measurements kept for one day.

use pr_monitor_protocol::{
    AgentMessage, Containers, DiskHistory, DiskPoint, GetHistory, History, HostPoint, LineTooLong,
    RunnerHistory, RunnerPoint, RunnerState, Sample, Stat,
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
};

const STEP: i64 = 10_000;
const DAY: i64 = 86_400_000;

#[derive(Clone, Copy, Default)]
struct Values {
    sum: f64,
    max: f64,
    count: u32,
}

impl Values {
    fn add(&mut self, value: Option<f64>) {
        if let Some(value) = value.filter(|v| v.is_finite()) {
            self.merge(Self {
                sum: value,
                max: value,
                count: 1,
            });
        }
    }

    fn merge(&mut self, other: Self) {
        if other.count == 0 {
            return;
        }
        self.max = if self.count == 0 {
            other.max
        } else {
            self.max.max(other.max)
        };
        self.sum += other.sum;
        self.count += other.count;
    }

    fn stat(self) -> Option<Stat> {
        let avg = self.sum / f64::from(self.count);
        avg.is_finite().then_some(Stat { avg, max: self.max })
    }
}

#[derive(Clone, Default)]
struct Runner {
    directory: String,
    name: Option<String>,
    state: Option<RunnerState>,
    cpu: Values,
    memory: Option<u64>,
}

#[derive(Clone, Default)]
struct Bucket {
    time: i64,
    host: [Values; 8],
    disks: Vec<(String, Option<f64>)>,
    runners: Vec<Runner>,
}

impl Bucket {
    fn runner(&mut self, directory: &str) -> &mut Runner {
        if let Some(i) = self.runners.iter().position(|r| r.directory == directory) {
            return &mut self.runners[i];
        }
        self.runners.push(Runner {
            directory: directory.to_owned(),
            ..Runner::default()
        });
        self.runners.last_mut().unwrap()
    }

    fn add(&mut self, sample: &Sample) {
        let host = &sample.host;
        let [cpu, memory, received, sent, read, written, container_cpu, container_memory] =
            &mut self.host;
        cpu.add(host.cpu.map(|v| v.busy));
        memory.add(host.memory.map(|v| v.used as f64));
        received.add(host.network.map(|v| v.received as f64));
        sent.add(host.network.map(|v| v.sent as f64));
        read.add(host.disk_io.map(|v| v.read as f64));
        written.add(host.disk_io.map(|v| v.written as f64));
        if let Some(Containers::Ready {
            count: 1..,
            cpu,
            memory,
            ..
        }) = &host.containers
        {
            container_cpu.add(*cpu);
            container_memory.add(Some(*memory as f64));
        }
        if let Some(disks) = &host.disks {
            self.disks.clear();
            for disk in disks {
                let used = disk.space.and_then(|v| {
                    let total = v.used as f64 + v.available as f64;
                    (total > 0.).then_some(v.used as f64 / total)
                });
                self.disks.push((disk.mount.clone(), used));
            }
        }
        for r in &sample.runners {
            let runner = self.runner(&r.directory);
            runner.name.clone_from(&r.name);
            runner.state = r.state;
            runner.cpu.add(r.job.and_then(|j| j.cpu));
            runner.memory = runner.memory.max(r.job.and_then(|j| j.memory));
        }
    }

    fn merge(&mut self, other: &Self) {
        for (a, b) in self.host.iter_mut().zip(other.host) {
            a.merge(b);
        }
        self.disks.clone_from(&other.disks);
        for r in &other.runners {
            let runner = self.runner(&r.directory);
            runner.name.clone_from(&r.name);
            runner.state = r.state;
            runner.cpu.merge(r.cpu);
            runner.memory = runner.memory.max(r.memory);
        }
    }
}

/// Snapshots share finished buckets so encoding never holds up sampling.
#[derive(Clone, Default)]
pub(crate) struct Archive(VecDeque<Arc<Bucket>>);

impl Archive {
    /// Records one sample, forgetting points outside the current day.
    pub(crate) fn record(&mut self, sample: &Sample) {
        let time = sample.time.saturating_sub(sample.time.rem_euclid(STEP));
        while self.0.back().is_some_and(|b| b.time > time) {
            self.0.pop_back();
        }
        while self
            .0
            .front()
            .is_some_and(|b| time.saturating_sub(b.time) >= DAY)
        {
            self.0.pop_front();
        }
        if self.0.back().is_none_or(|b| b.time != time) {
            self.0.push_back(Arc::new(Bucket {
                time,
                ..Bucket::default()
            }));
        }
        Arc::make_mut(self.0.back_mut().unwrap()).add(sample);
    }

    /// Retries with fewer points if the encoded frame is too large.
    pub(crate) fn answer(&self, mut request: GetHistory) -> Result<Vec<u8>, LineTooLong> {
        loop {
            let history = self.query(request);
            let count = history.host.len();
            match AgentMessage::History(history).to_line() {
                Err(_) if count > 1 => request.max_points = (count / 2) as u32,
                result => return result,
            }
        }
    }

    fn query(&self, request: GetHistory) -> History {
        let limit = request.max_points as usize;
        let selected: Vec<_> = self
            .0
            .iter()
            .filter(|b| (request.from..request.to).contains(&b.time))
            .collect();
        let mut runs: Vec<_> = selected.chunk_by(|a, b| b.time - a.time == STEP).collect();
        // Even one point per run may not fit. Keep the most recent runs.
        runs.drain(..runs.len().saturating_sub(limit));
        // Find the shortest common interval that fits without bridging gaps.
        let mut low = 1;
        let mut width = runs.iter().map(|run| run.len()).max().unwrap_or(1);
        while low < width {
            let mid = (low + width) / 2;
            let count: usize = runs.iter().map(|run| run.len().div_ceil(mid)).sum();
            if count > limit {
                low = mid + 1;
            } else {
                width = mid;
            }
        }
        let mut host = Vec::new();
        let mut disks = BTreeMap::new();
        let mut runners = BTreeMap::new();
        for group in runs.iter().flat_map(|run| run.chunks(width)) {
            let mut point = Bucket::default();
            for bucket in group {
                point.merge(bucket);
            }
            let time = group[0].time;
            let [cpu, memory, received, sent, read, written, container_cpu, container_memory] =
                point.host.map(Values::stat);
            host.push(HostPoint {
                time,
                cpu,
                memory,
                received,
                sent,
                read,
                written,
                container_cpu,
                container_memory,
            });
            for (mount, used) in point.disks {
                disks
                    .entry(mount)
                    .or_insert_with(Vec::new)
                    .push(DiskPoint { time, used });
            }
            for r in point.runners {
                let series = runners
                    .entry(r.directory.clone())
                    .or_insert_with(|| RunnerHistory {
                        directory: r.directory,
                        name: None,
                        points: Vec::new(),
                    });
                series.name = r.name;
                series.points.push(RunnerPoint {
                    time,
                    state: r.state,
                    cpu: r.cpu.stat(),
                    memory_max: r.memory,
                });
            }
        }
        History {
            request_id: request.request_id,
            interval: width as u64 * STEP as u64,
            host,
            disks: disks
                .into_iter()
                .map(|(mount, points)| DiskHistory { mount, points })
                .collect(),
            runners: runners.into_values().collect(),
        }
    }
}

#[cfg(test)]
mod tests;
