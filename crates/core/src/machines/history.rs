//! Keep agent timestamps until display, so a new clock estimate applies to all points.

use pr_monitor_protocol::{
    DiskHistory, DiskPoint, GetHistory, History, HostPoint, RunnerHistory, RunnerPoint, Stat,
};
use std::collections::{BTreeMap, VecDeque};

const DAY: i64 = 86_400_000;
const BUCKET: i64 = 10_000;

#[derive(Default)]
pub(super) struct Cache {
    host: VecDeque<HostPoint>,
    disks: BTreeMap<String, VecDeque<DiskPoint>>,
    runners: BTreeMap<String, (Option<String>, VecDeque<RunnerPoint>)>,
    page_size: Option<i64>,
    through: Option<i64>,
    pending: Option<(GetHistory, i64)>,
    next_id: u64,
}

impl Cache {
    pub fn reconnect(&mut self, same_start: bool, now: i64) {
        self.pending = None;
        if !same_start || self.through.is_some_and(|end| end > now) {
            self.host.clear();
            self.disks.clear();
            self.runners.clear();
            self.through = None;
            self.page_size = None;
        }
        self.expire(now);
    }

    pub fn request(&mut self, now: i64, mono: i64) -> Option<GetHistory> {
        if self.pending.is_some_and(|(_, sent)| mono - sent < 30_000) {
            return None;
        }
        // The open bucket can still change. Never advance past it.
        let to = now.saturating_sub(now.rem_euclid(BUCKET));
        let oldest = now.saturating_sub(DAY);
        let from = self.through.unwrap_or(oldest).max(oldest);
        if from >= to {
            return None;
        }
        self.next_id += 1;
        let request = GetHistory {
            request_id: self.next_id,
            from,
            to: to.min(
                from.saturating_add(self.page_size.unwrap_or(2000 * BUCKET))
                    .saturating_sub(from.rem_euclid(BUCKET)),
            ),
            max_points: 2000,
        };
        self.pending = Some((request, mono));
        Some(request)
    }

    pub fn failed(&mut self, id: Option<u64>) {
        if self.pending.is_some_and(|(q, _)| Some(q.request_id) == id) {
            self.pending = None;
        }
    }

    pub fn accept(&mut self, result: History) -> bool {
        let Some((q, _)) = self
            .pending
            .filter(|(q, _)| q.request_id == result.request_id)
        else {
            return false;
        };
        self.pending = None;
        // The agent may reduce resolution to fit its frame limit. Retry a shorter page.
        if result.interval > BUCKET as u64 && q.to.saturating_sub(q.from) > BUCKET {
            self.page_size = Some((q.to.saturating_sub(q.from) / (2 * BUCKET)).max(1) * BUCKET);
            return true;
        }
        self.through = Some(q.to);
        insert(&mut self.host, result.host, q, |p| p.time);
        for disk in result.disks {
            insert(
                self.disks.entry(disk.mount).or_default(),
                disk.points,
                q,
                |p| p.time,
            );
        }
        for runner in result.runners {
            let (name, points) = self.runners.entry(runner.directory).or_default();
            *name = runner.name;
            insert(points, runner.points, q, |p| p.time);
        }
        true
    }

    pub fn expire(&mut self, now: i64) {
        let cutoff = now.saturating_sub(DAY);
        while self.host.front().is_some_and(|p| p.time < cutoff) {
            self.host.pop_front();
        }
        self.disks.retain(|_, points| {
            while points.front().is_some_and(|p| p.time < cutoff) {
                points.pop_front();
            }
            !points.is_empty()
        });
        self.runners.retain(|_, (_, points)| {
            while points.front().is_some_and(|p| p.time < cutoff) {
                points.pop_front();
            }
            !points.is_empty()
        });
    }

    pub fn available(&self) -> bool {
        !self.host.is_empty() || !self.disks.is_empty() || !self.runners.is_empty()
    }

    pub fn range(&self, from: i64, to: i64, offset: i64, max_points: u32) -> History {
        let limit = max_points as usize;
        let mut window = Window {
            from,
            to,
            offset,
            interval: BUCKET,
        };
        if limit == 0 {
            window.to = from;
        }
        let count = std::iter::once(window.indices(&self.host, |p| p.time).len())
            .chain(
                self.disks
                    .values()
                    .map(|d| window.indices(d, |p| p.time).len()),
            )
            .chain(
                self.runners
                    .values()
                    .map(|(_, r)| window.indices(r, |p| p.time).len()),
            )
            .max()
            .unwrap_or_default();
        if count > limit {
            let span = to.saturating_sub(from);
            let step = 1 + (span - 1) / i64::from(max_points);
            window.interval = step.saturating_add(BUCKET - 1) / BUCKET * BUCKET;
        }
        let host = window.groups(
            &self.host,
            |p| p.time,
            |time, group| HostPoint {
                time,
                cpu: stat(group, |p| p.cpu),
                memory: stat(group, |p| p.memory),
                received: stat(group, |p| p.received),
                sent: stat(group, |p| p.sent),
                read: stat(group, |p| p.read),
                written: stat(group, |p| p.written),
                container_cpu: stat(group, |p| p.container_cpu),
                container_memory: stat(group, |p| p.container_memory),
            },
        );
        let disks = self
            .disks
            .iter()
            .filter_map(|(mount, data)| {
                let points = window.groups(
                    data,
                    |p| p.time,
                    |time, group| DiskPoint {
                        time,
                        used: group[group.len() - 1].used,
                    },
                );
                (!points.is_empty()).then(|| DiskHistory {
                    mount: mount.clone(),
                    points,
                })
            })
            .collect();
        let runners = self
            .runners
            .iter()
            .filter_map(|(directory, (name, data))| {
                let points = window.groups(
                    data,
                    |p| p.time,
                    |time, group| RunnerPoint {
                        time,
                        state: group[group.len() - 1].state,
                        cpu: stat(group, |p| p.cpu),
                        memory_max: group.iter().filter_map(|p| p.memory_max).max(),
                    },
                );
                (!points.is_empty()).then(|| RunnerHistory {
                    directory: directory.clone(),
                    name: name.clone(),
                    points,
                })
            })
            .collect();
        History {
            request_id: 0,
            interval: window.interval as u64,
            host,
            disks,
            runners,
        }
    }
}

fn insert<T>(data: &mut VecDeque<T>, points: Vec<T>, q: GetHistory, time: impl Fn(&T) -> i64) {
    for point in points {
        let stamp = time(&point);
        if !(q.from..q.to).contains(&stamp) {
            continue;
        }
        if data.back().is_none_or(|last| time(last) < stamp) {
            data.push_back(point);
        } else {
            match data.binary_search_by_key(&stamp, &time) {
                Ok(i) => data[i] = point,
                Err(i) => data.insert(i, point),
            }
        }
    }
}

struct Window {
    from: i64,
    to: i64,
    offset: i64,
    interval: i64,
}

impl Window {
    fn indices<T>(&self, data: &VecDeque<T>, time: impl Fn(&T) -> i64) -> std::ops::Range<usize> {
        let before = |end| data.partition_point(|p| time(p).saturating_add(self.offset) < end);
        before(self.from)..before(self.to.max(self.from))
    }

    fn groups<T>(
        &self,
        data: &VecDeque<T>,
        time: impl Fn(&T) -> i64,
        merge: impl Fn(i64, &[&T]) -> T,
    ) -> Vec<T> {
        let stamp = |p: &T| time(p).saturating_add(self.offset);
        let aligned = |p: &T| {
            let t = stamp(p);
            if self.interval == BUCKET {
                t
            } else {
                t.saturating_sub(t.rem_euclid(self.interval))
            }
        };
        let selected: Vec<_> = data.range(self.indices(data, &time)).collect();
        let mut out = Vec::new();
        let mut consumed = 0;
        for group in selected.chunk_by(|a, b| aligned(a) == aligned(b)) {
            let first = stamp(group[0]);
            let start = aligned(group[0]);
            let last = stamp(group[group.len() - 1]);
            // Omit the bucket containing a missing slot, even if the gap is shorter
            // than the output interval. Partial edges of the recording are valid.
            let missing_start = consumed > 0 && first.saturating_sub(start) >= BUCKET;
            consumed += group.len();
            let missing_end =
                consumed < selected.len() && last.saturating_sub(start) < self.interval - BUCKET;
            let gap = group
                .windows(2)
                .any(|w| stamp(w[1]).saturating_sub(stamp(w[0])) > BUCKET);
            if start >= self.from && !gap && !missing_start && !missing_end {
                out.push(merge(start, group));
            }
        }
        out
    }
}

fn stat<T>(group: &[&T], field: impl Fn(&T) -> Option<Stat>) -> Option<Stat> {
    let mut sum = 0.;
    let mut max = f64::NEG_INFINITY;
    let mut count = 0;
    for value in group.iter().filter_map(|p| field(p)) {
        sum += value.avg;
        max = max.max(value.max);
        count += 1;
    }
    (count > 0).then(|| Stat {
        avg: sum / f64::from(count),
        max,
    })
}

#[cfg(test)]
mod tests;
