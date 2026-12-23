//! Resources of the whole machine.

mod containers;
mod cpu;
mod disks;
mod memory;
mod traffic;

use crate::Root;
use cpu::CpuTimes;
use disks::{Disks, ThreadProbe};
use pr_monitor_protocol::{DiskIo, HostSample, Network};
use std::time::Duration;
use traffic::Traffic;

/// Measures the machine. Each value fails on its own.
pub struct HostSampler {
    root: Root,
    containers: containers::Sampler,
    cpu: Option<CpuTimes>,
    network: Traffic,
    disk_io: Traffic,
    disks: Disks<ThreadProbe>,
}

impl HostSampler {
    /// Creates a sampler. Rates are known from the second sample on.
    pub fn new(root: Root) -> Self {
        Self {
            root,
            containers: containers::Sampler::default(),
            cpu: None,
            network: Traffic::default(),
            disk_io: Traffic::default(),
            disks: Disks::new(ThreadProbe::default()),
        }
    }

    /// Takes a sample without blocking. `now` comes from a monotonic clock.
    pub fn sample(&mut self, now: Duration) -> HostSample {
        self.sample_with_runners(now, &[], false)
    }

    pub(crate) fn sample_with_runners(
        &mut self,
        now: Duration,
        runners: &[pr_monitor_protocol::RunnerSample],
        restricted: bool,
    ) -> HostSample {
        let times = CpuTimes::read(&self.root);
        let cpu = times
            .as_ref()
            .zip(self.cpu.as_ref())
            .and_then(|(times, before)| times.since(before));
        if times.is_some() {
            self.cpu = times;
        }
        HostSample {
            containers: Some(self.containers.sample(&self.root, now, runners, restricted)),
            cpu,
            memory: memory::read_memory(&self.root),
            load: memory::read_load(&self.root),
            network: self
                .network
                .rate(now, traffic::network_counters(&self.root))
                .map(|(received, sent)| Network { received, sent }),
            disks: self.disks.sample(now, &self.root),
            disk_io: self
                .disk_io
                .rate(now, traffic::disk_counters(&self.root))
                .map(|(read, written)| DiskIo { read, written }),
        }
    }
}

#[cfg(test)]
mod tests;
