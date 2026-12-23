//! CPU usage from `/proc/stat`.

use crate::Root;
use pr_monitor_protocol::Cpu;

/// Time spent since boot, in ticks summed over all cores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CpuTimes {
    cores: u32,
    /// Everything but idling. Guests are already part of user time.
    working: u64,
    steal: u64,
    idle: u64,
    iowait: u64,
}

impl CpuTimes {
    pub(super) fn read(root: &Root) -> Option<Self> {
        Self::parse(&root.text("proc/stat")?)
    }

    fn parse(text: &str) -> Option<Self> {
        let is_core = |line: &&str| {
            line.strip_prefix("cpu")
                .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        };
        let cores = text.lines().filter(is_core).count().try_into().ok()?;
        let total = text.lines().find_map(|line| line.strip_prefix("cpu "))?;
        let ticks: Vec<u64> = total
            .split_whitespace()
            .take(8)
            .map(|field| field.parse().ok())
            .collect::<Option<_>>()?;
        let [user, nice, system, idle, iowait, irq, softirq, steal] = ticks.try_into().ok()?;
        let working = [user, nice, system, irq, softirq, steal]
            .into_iter()
            .try_fold(0_u64, u64::checked_add)?;
        (cores > 0).then_some(Self {
            cores,
            working,
            steal,
            idle,
            iowait,
        })
    }

    /// Average usage since an earlier reading.
    pub(super) fn since(&self, before: &Self) -> Option<Cpu> {
        let working = self.working.checked_sub(before.working)?;
        let steal = self.steal.checked_sub(before.steal)?;
        // The kernel is known to correct these two downwards at times.
        let idle = self.idle.saturating_sub(before.idle);
        let iowait = self.iowait.saturating_sub(before.iowait);
        let total = working.checked_add(idle)?.checked_add(iowait)?;
        if total == 0 {
            return None;
        }
        let in_cores = |ticks: u64| ticks as f64 / total as f64 * f64::from(self.cores);
        Some(Cpu {
            busy: in_cores(working),
            iowait: in_cores(iowait),
            steal: in_cores(steal),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn times(line: &str) -> Option<CpuTimes> {
        CpuTimes::parse(&format!(
            "{line}\ncpu0 1 1 1 1 1 1 1 1 1 1\ncpu1 1 1 1 1 1 1 1 1 1 1\nintr 5\nctxt 1\n"
        ))
    }

    fn usage(before: &str, after: &str) -> Option<Cpu> {
        times(after)?.since(&times(before)?)
    }

    #[test]
    fn usage_is_measured_in_cores() {
        //                          user nice sys idle iowait irq softirq steal guest guest_nice
        let before = "cpu  100 10 50 1000 40 5 5 0 70 0";
        let after = "cpu  130 15 60 1100 90 6 5 4 90 0";
        // 30+5+10+1+0+4 = 50 working, 100 idle, 50 waiting: 200 ticks.
        assert_eq!(
            usage(before, after),
            Some(Cpu {
                busy: 0.5,
                iowait: 0.5,
                steal: 0.04
            }),
            "guest time must not be added to user time"
        );
    }

    #[test]
    fn full_load_equals_the_number_of_cores() {
        let cpu = usage("cpu  0 0 0 0 0 0 0 0 0 0", "cpu  400 0 0 0 0 0 0 0 0 0").unwrap();
        assert_eq!(cpu.busy, 2.0);
    }

    #[test]
    fn unusable_differences_are_unknown() {
        let before = "cpu  100 0 0 100 0 0 0 10 0 0";
        assert_eq!(usage(before, before), None, "no time has passed");
        assert_eq!(usage(before, "cpu  50 0 0 200 0 0 0 10 0 0"), None);
        assert_eq!(usage(before, "cpu  200 0 0 200 0 0 0 5 0 0"), None);
    }

    #[test]
    fn small_corrections_of_idle_times_do_no_harm() {
        let cpu = usage(
            "cpu  100 0 0 100 50 0 0 0 0 0",
            "cpu  150 0 0 150 49 0 0 0 0 0",
        )
        .unwrap();
        assert_eq!((cpu.busy, cpu.iowait), (1.0, 0.0));
    }

    #[test]
    fn unexpected_content_is_refused() {
        for line in [
            "",
            "cpu",
            "cpu  1 2 3",
            "cpu  1 2 3 4 5 6 7",
            "cpu  1 2 x 4 5 6 7 8",
            "cpu  1 2 -3 4 5 6 7 8",
            "cpu  18446744073709551615 2 3 4 5 6 7 8",
        ] {
            assert_eq!(times(line), None, "{line}");
        }
        assert_eq!(CpuTimes::parse("cpu  1 2 3 4 5 6 7 8\n"), None, "no cores");
    }
}
