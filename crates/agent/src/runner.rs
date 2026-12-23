//! Match the registry to running processes without entering runner directories.

mod config;
mod job;
mod process;

use crate::Root;
pub(crate) use config::command;
use job::Job;
use pr_monitor_protocol::{RunnerSample, RunnerState};
use process::{Id, Table};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    time::Duration,
};

/// The two clocks share a sample boundary. Only uptime is comparable to starttime.
#[derive(Clone, Copy)]
struct Time {
    elapsed: Duration,
    utc: i64,
    uptime: Option<Duration>,
}

/// State retained between samples of the same Worker.
#[derive(Default)]
pub(crate) struct Sampler {
    identity: process::Identity,
    registry: config::Registry,
    jobs: HashMap<Id, Job>,
    previous: Option<Time>,
}

impl Sampler {
    /// Measure visibility and runners together so hidden processes never imply downtime.
    pub fn sample(
        &mut self,
        root: &Root,
        path: &Path,
        elapsed: Duration,
        utc: i64,
    ) -> (Vec<RunnerSample>, bool) {
        let hidden = self.identity.restricted(root);
        let uptime = root.text("proc/uptime").and_then(|text| {
            Duration::try_from_secs_f64(text.split_ascii_whitespace().next()?.parse().ok()?).ok()
        });
        let time = Time {
            elapsed,
            utc,
            uptime,
        };
        let table = Table::read(root);
        let unknown = hidden || table.is_err();
        let table = table.unwrap_or_default();
        let mut known = BTreeMap::new();
        for r in self.registry.read(path) {
            known.insert(&r.directory, Some(r));
        }
        for dir in table.listeners.iter().chain(table.workers.keys()) {
            known.entry(dir).or_default();
        }
        let mut jobs = HashMap::new();
        let mut runners = Vec::new();
        for (directory, registration) in known {
            let job = table.workers.get(directory).map(|&worker| {
                let mut job = self.jobs.remove(&worker).unwrap_or_default();
                let usage = job.measure(worker, &table, time, self.previous);
                jobs.insert(worker, job);
                usage
            });
            let state = if job.is_some() {
                Some(RunnerState::Busy)
            } else if table.listeners.contains(directory) {
                Some(RunnerState::Idle)
            } else if unknown {
                None
            } else {
                Some(RunnerState::NotRunning)
            };
            runners.push(RunnerSample {
                directory: directory.clone(),
                name: registration.and_then(|r| r.name.clone()),
                github_url: registration.and_then(|r| r.github_url.clone()),
                registered: registration.is_some(),
                state,
                job,
            });
        }
        self.previous = Some(time);
        self.jobs = jobs;
        (runners, hidden)
    }
}

#[cfg(test)]
mod tests;
