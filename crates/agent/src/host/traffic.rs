//! Network and disk traffic from ever-growing counters.

use crate::Root;
use std::{collections::BTreeMap, time::Duration};

const SECTOR: u64 = 512;

/// Bytes in and out for each device.
pub(super) type Counters = BTreeMap<String, (u64, u64)>;

/// Turns counters into bytes per second.
#[derive(Debug, Default)]
pub(super) struct Traffic {
    before: Option<(Duration, Counters)>,
}

impl Traffic {
    /// Total rate since the previous call that had counters.
    ///
    /// Devices that just appeared do not count yet. If a counter went back,
    /// the rate is unknown this time.
    pub(super) fn rate(&mut self, now: Duration, counters: Option<Counters>) -> Option<(u64, u64)> {
        let counters = counters?;
        let (then, before) = self.before.replace((now, counters.clone()))?;
        let seconds = now.checked_sub(then)?.as_secs_f64();
        if seconds == 0.0 {
            return None;
        }
        let mut total: Option<(u64, u64)> = None;
        for (name, (input, output)) in &counters {
            let Some((input_before, output_before)) = before.get(name) else {
                continue;
            };
            let sum = total.unwrap_or_default();
            total = Some((
                sum.0.checked_add(input.checked_sub(*input_before)?)?,
                sum.1.checked_add(output.checked_sub(*output_before)?)?,
            ));
        }
        let per_second = |bytes: u64| (bytes as f64 / seconds).round() as u64;
        total.map(|(input, output)| (per_second(input), per_second(output)))
    }
}

/// Bytes received and sent by each physical interface.
///
/// Bridges, tunnels and the like only pass on what a physical one carries.
pub(super) fn network_counters(root: &Root) -> Option<Counters> {
    let text = root.text("proc/net/dev")?;
    let is_physical = |name: &str| {
        root.path("sys/class/net").join(name).exists()
            && !root.path("sys/devices/virtual/net").join(name).exists()
    };
    // Some virtual machines pair two interfaces that count the same traffic.
    let is_paired = |name: &str| {
        std::fs::read_link(root.path("sys/class/net").join(name).join("master"))
            .ok()
            .and_then(|master| Some(is_physical(master.file_name()?.to_str()?)))
            .unwrap_or(false)
    };
    let counters = text
        .lines()
        .filter_map(|line| {
            let (name, values) = line.split_once(':')?;
            let name = name.trim();
            let values: Vec<_> = values.split_whitespace().collect();
            let counters = (values.first()?.parse().ok()?, values.get(8)?.parse().ok()?);
            (is_physical(name) && !is_paired(name)).then(|| (name.to_owned(), counters))
        })
        .collect();
    Some(counters)
}

/// Bytes read and written by each physical disk.
pub(super) fn disk_counters(root: &Root) -> Option<Counters> {
    let text = root.text("proc/diskstats")?;
    let is_physical = |name: &str| {
        // Partitions are not listed here, and slashes are replaced.
        let name = name.replace('/', "!");
        root.path("sys/block").join(&name).exists()
            && !root.path("sys/devices/virtual/block").join(&name).exists()
    };
    let bytes = |sectors: &str| sectors.parse::<u64>().ok()?.checked_mul(SECTOR);
    let counters = text
        .lines()
        .filter_map(|line| {
            let values: Vec<_> = line.split_whitespace().collect();
            let name = *values.get(2)?;
            let counters = (bytes(values.get(5)?)?, bytes(values.get(9)?)?);
            is_physical(name).then(|| (name.to_owned(), counters))
        })
        .collect();
    Some(counters)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn counters(values: &[(&str, u64, u64)]) -> Option<Counters> {
        Some(
            values
                .iter()
                .map(|(name, input, output)| ((*name).to_owned(), (*input, *output)))
                .collect(),
        )
    }

    fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn rate_is_the_sum_over_devices_per_second() {
        let mut traffic = Traffic::default();
        assert_eq!(
            traffic.rate(at(0), counters(&[("a", 100, 0), ("b", 0, 0)])),
            None
        );
        assert_eq!(
            traffic.rate(at(2), counters(&[("a", 300, 20), ("b", 100, 0)])),
            Some((150, 10))
        );
        assert_eq!(
            traffic.rate(at(4), counters(&[("a", 300, 20), ("b", 100, 0)])),
            Some((0, 0)),
            "silence is known, not unknown"
        );
    }

    #[test]
    fn a_failed_reading_only_costs_its_own_sample() {
        let mut traffic = Traffic::default();
        traffic.rate(at(0), counters(&[("a", 0, 0)]));
        assert_eq!(traffic.rate(at(2), None), None);
        assert_eq!(
            traffic.rate(at(4), counters(&[("a", 400, 0)])),
            Some((100, 0))
        );
    }

    #[test]
    fn counters_that_went_back_are_unknown_once() {
        let mut traffic = Traffic::default();
        traffic.rate(at(0), counters(&[("a", 1000, 1000), ("b", 0, 0)]));
        assert_eq!(
            traffic.rate(at(1), counters(&[("a", 5, 1000), ("b", 9, 0)])),
            None
        );
        assert_eq!(
            traffic.rate(at(2), counters(&[("a", 10, 1000), ("b", 9, 0)])),
            Some((5, 0))
        );
    }

    #[test]
    fn devices_come_and_go() {
        let mut traffic = Traffic::default();
        traffic.rate(at(0), counters(&[("a", 0, 0), ("gone", 50, 50)]));
        assert_eq!(
            traffic.rate(at(1), counters(&[("a", 1, 2), ("new", 1_000_000, 0)])),
            Some((1, 2))
        );
        assert_eq!(traffic.rate(at(2), counters(&[("other", 1, 1)])), None);
        assert_eq!(traffic.rate(at(3), counters(&[])), None);
    }

    #[test]
    fn time_must_pass() {
        let mut traffic = Traffic::default();
        traffic.rate(at(1), counters(&[("a", 0, 0)]));
        assert_eq!(traffic.rate(at(1), counters(&[("a", 5, 5)])), None);
        assert_eq!(traffic.rate(at(0), counters(&[("a", 9, 9)])), None);
    }

    #[test]
    fn only_physical_interfaces_count() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        for name in ["eth0", "vf0", "wlan0", "docker0", "lo", "bond0", "eno1"] {
            fs::create_dir_all(path.join("sys/class/net").join(name)).unwrap();
        }
        for name in ["docker0", "lo", "bond0"] {
            fs::create_dir_all(path.join("sys/devices/virtual/net").join(name)).unwrap();
        }
        #[cfg(unix)]
        for (name, master) in [("vf0", "eth0"), ("eno1", "bond0")] {
            let link = path.join("sys/class/net").join(name).join("master");
            std::os::unix::fs::symlink(format!("../{master}"), link).unwrap();
        }
        fs::create_dir_all(path.join("proc/net")).unwrap();
        let line = |name: &str, received: u64| {
            format!(
                "{name:>6}: {received} 1 0 0 0 0 0 0 {} 1 0 0 0 0 0 0\n",
                received + 1
            )
        };
        let text = format!(
            "Inter-|   Receive  |  Transmit\n face |bytes packets|bytes packets\n{}{}{}{}{}{}{}broken: 1 2\n",
            line("lo", 1),
            line("eth0", 10),
            line("vf0", 20),
            // No space after the colon if the number is large.
            "wlan0:1234567890 1 0 0 0 0 0 0 5 1 0 0 0 0 0 0\n",
            line("docker0", 40),
            line("bond0", 50),
            line("eno1", 60),
        );
        fs::write(path.join("proc/net/dev"), text).unwrap();
        assert_eq!(
            network_counters(&Root::new(path)),
            counters(&[
                ("eno1", 60, 61),
                ("eth0", 10, 11),
                ("wlan0", 1_234_567_890, 5)
            ])
        );
    }

    #[test]
    fn only_whole_physical_disks_count() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        for name in ["sda", "nvme0n1", "cciss!c0d0", "loop0", "dm-0", "md0"] {
            fs::create_dir_all(path.join("sys/block").join(name)).unwrap();
        }
        for name in ["loop0", "dm-0", "md0"] {
            fs::create_dir_all(path.join("sys/devices/virtual/block").join(name)).unwrap();
        }
        fs::create_dir_all(path.join("proc")).unwrap();
        let text = "   8       0 sda 10 1 4 7 20 2 6 9 0 5 16 0 0 0 0\n   \
            8       1 sda1 10 1 4 7 20 2 6 9 0 5 16\n 259 0 nvme0n1 1 1 1 1 1 1 2 1 0 1 1\n \
            104 0 cciss/c0d0 1 1 0 1 1 1 1 1 0 1 1\n 7 0 loop0 1 1 9 1 1 1 9 1 0 1 1\n \
            253 0 dm-0 1 1 9 1 1 1 9 1 0 1 1\n 9 0 md0 1 1 9 1 1 1 9 1 0 1 1\n 8 16 sdb 1\n";
        fs::write(path.join("proc/diskstats"), text).unwrap();
        assert_eq!(
            disk_counters(&Root::new(path)),
            counters(&[
                ("cciss/c0d0", 0, 512),
                ("nvme0n1", 512, 1024),
                ("sda", 2048, 3072)
            ])
        );
    }
}
