//! Memory and load averages.

use crate::Root;
use pr_monitor_protocol::{Load, Memory};

pub(super) fn read_memory(root: &Root) -> Option<Memory> {
    parse_memory(&root.text("proc/meminfo")?)
}

fn parse_memory(text: &str) -> Option<Memory> {
    let bytes = |name: &str| -> Option<u64> {
        let value = text
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))?;
        let kibibytes: u64 = value.trim().strip_suffix("kB")?.trim_end().parse().ok()?;
        kibibytes.checked_mul(1024)
    };
    let total = bytes("MemTotal")?;
    let swap_total = bytes("SwapTotal");
    Some(Memory {
        used: total.checked_sub(bytes("MemAvailable")?)?,
        total,
        swap_used: swap_total
            .zip(bytes("SwapFree"))
            .and_then(|(total, free)| total.checked_sub(free)),
        swap_total,
    })
}

pub(super) fn read_load(root: &Root) -> Option<Load> {
    parse_load(&root.text("proc/loadavg")?)
}

fn parse_load(text: &str) -> Option<Load> {
    let mut averages = text.split_whitespace().map(|field| {
        field
            .parse()
            .ok()
            .filter(|value: &f64| value.is_finite() && *value >= 0.0)
    });
    Some(Load {
        one: averages.next()??,
        five: averages.next()??,
        fifteen: averages.next()??,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEMINFO: &str = "MemTotal:       1000 kB\nMemFree:         100 kB\n\
        MemAvailable:    400 kB\nSwapCached:        7 kB\nSwapTotal:       200 kB\n\
        SwapFree:        150 kB\nHugePages_Total:       0\n";

    #[test]
    fn caches_do_not_count_as_used() {
        assert_eq!(
            parse_memory(MEMINFO),
            Some(Memory {
                used: 600 * 1024,
                total: 1000 * 1024,
                swap_used: Some(50 * 1024),
                swap_total: Some(200 * 1024),
            })
        );
    }

    #[test]
    fn swap_is_optional_but_available_memory_is_not() {
        let without = |name| {
            let text: String = MEMINFO
                .lines()
                .filter(|line| !line.starts_with(name))
                .flat_map(|line| [line, "\n"])
                .collect();
            parse_memory(&text)
        };
        let memory = without("Swap").unwrap();
        assert_eq!((memory.swap_used, memory.swap_total), (None, None));
        assert_eq!(without("SwapFree").unwrap().swap_used, None);
        assert_eq!(without("MemAvailable"), None);
        assert_eq!(without("MemTotal"), None);
    }

    #[test]
    fn unexpected_memory_values_are_refused() {
        for value in [
            "",
            "x kB",
            "-1 kB",
            "400",
            "2000 kB",
            "99999999999999999999 kB",
        ] {
            let text = MEMINFO.replace("400 kB", value);
            assert_eq!(parse_memory(&text), None, "{value}");
        }
    }

    #[test]
    fn load_averages() {
        assert_eq!(
            parse_load("0.50 1.25 12.00 3/512 12345\n"),
            Some(Load {
                one: 0.5,
                five: 1.25,
                fifteen: 12.0
            })
        );
        for text in [
            "",
            "1.0 2.0",
            "1.0 x 2.0 1/2 3",
            "nan 1 1",
            "1 inf 1",
            "-1 1 1",
        ] {
            assert_eq!(parse_load(text), None, "{text}");
        }
    }
}
