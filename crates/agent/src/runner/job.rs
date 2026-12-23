//! Track descendants even after their original parent exits.

use super::{
    process::{Id, Process, Table},
    Time,
};
use pr_monitor_protocol::JobUsage;
use rustix::param::{clock_ticks_per_second, page_size};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Job {
    members: HashMap<u32, Process>,
    started_at: Option<i64>,
}

fn contains(members: &HashMap<u32, Process>, id: Id) -> bool {
    members.get(&id.pid).is_some_and(|p| p.id == id)
}

impl Job {
    /// A surviving adopted process can itself fork more children.
    fn descendants(&self, worker: Id, table: &Table) -> HashMap<u32, Process> {
        let mut pending = vec![worker.pid];
        pending.extend(
            self.members
                .values()
                .filter(|p| contains(&table.processes, p.id))
                .map(|p| p.id.pid),
        );
        let mut members = HashMap::new();
        while let Some(pid) = pending.pop() {
            let p = table.processes[&pid];
            if members.insert(pid, p).is_none() {
                if let Some(children) = table.children.get(&pid) {
                    pending.extend(children);
                }
            }
        }
        members
    }

    // wait transfers a child's entire total into the parent. Subtracting the
    // previous tree total cancels the transfer, leaving only new work (also
    // for children born and waited between samples). A vanished detached
    // subtree paid its ticks to an outsider, so exclude its old total too.
    fn baseline(&self, current: &HashMap<u32, Process>) -> u128 {
        let mut vanished = HashMap::<u32, Vec<&Process>>::new();
        let mut pending = Vec::new();
        for p in self.members.values() {
            if contains(current, p.id) {
                pending.push(p);
            } else {
                vanished.entry(p.parent).or_default().push(p);
            }
        }
        let mut total = 0;
        while let Some(p) = pending.pop() {
            total += p.ticks;
            if let Some(children) = vanished.remove(&p.id.pid) {
                pending.extend(children);
            }
        }
        total
    }

    /// Compare boot-relative ticks, independent of changes to wall time.
    pub fn measure(
        &mut self,
        worker: Id,
        table: &Table,
        time: Time,
        previous: Option<Time>,
    ) -> JobUsage {
        let hz = clock_ticks_per_second();
        let current = self.descendants(worker, table);
        if let (None, Some(uptime)) = (self.started_at, time.uptime) {
            let start_ms = u128::from(worker.start) * 1000 / u128::from(hz);
            self.started_at =
                i64::try_from(i128::from(time.utc) - uptime.as_millis() as i128 + start_ms as i128)
                    .ok();
        }
        let cpu = previous.and_then(|before| {
            let seconds = time.elapsed.checked_sub(before.elapsed)?.as_secs_f64();
            if seconds == 0. {
                return None;
            }
            let new = |p: &Process| {
                before.uptime.is_some_and(|up| {
                    u128::from(p.id.start) * 1_000_000_000 > up.as_nanos() * u128::from(hz)
                })
            };
            if self.members.is_empty() && !new(&table.processes[&worker.pid]) {
                return None;
            }
            // Older newcomers have no baseline. Their current totals cancel
            // on entry and participate normally in the next interval.
            let total: u128 = current
                .values()
                .filter(|p| contains(&self.members, p.id) || new(p))
                .map(|p| p.ticks)
                .sum();
            Some(total.saturating_sub(self.baseline(&current)) as f64 / hz as f64 / seconds)
        });
        let mut live = current.values().filter(|p| !p.zombie);
        let processes = live.clone().count() as u32;
        let memory = live
            .try_fold(0u64, |sum, p| sum.checked_add(p.pages?))
            .and_then(|pages| pages.checked_mul(page_size() as u64));
        self.members = current;
        JobUsage {
            started_at: self.started_at,
            cpu,
            memory,
            processes,
        }
    }
}
