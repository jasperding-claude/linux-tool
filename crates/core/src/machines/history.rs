//! Keep agent timestamps until display, so a new clock estimate applies to all points.

use pr_monitor_protocol::{GetHistory, History};
use std::collections::VecDeque;

const DAY: i64 = 86_400_000;
const BUCKET: i64 = 10_000;

#[derive(Default)]
pub(super) struct Cache {
    chunks: VecDeque<(GetHistory, History)>,
    through: Option<i64>,
    pending: Option<(GetHistory, i64)>,
    next_id: u64,
}

impl Cache {
    pub fn reconnect(&mut self, same_start: bool, now: i64) {
        self.pending = None;
        if !same_start || self.through.is_some_and(|end| end > now) {
            self.chunks.clear();
            self.through = None;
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
                from.saturating_add(2000 * BUCKET)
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

    pub fn accept(&mut self, mut result: History) -> bool {
        let Some((q, _)) = self
            .pending
            .filter(|(q, _)| q.request_id == result.request_id)
        else {
            return false;
        };
        self.pending = None;
        self.through = Some(q.to);
        filter(&mut result, q.from, q.to, 0);
        if has_points(&result) {
            self.chunks.push_back((q, result));
        }
        true
    }

    pub fn expire(&mut self, now: i64) {
        let cutoff = now.saturating_sub(DAY);
        while let Some((q, first)) = self.chunks.front_mut() {
            if q.from >= cutoff {
                break;
            }
            filter(first, cutoff, i64::MAX, 0);
            if has_points(first) {
                break;
            }
            self.chunks.pop_front();
        }
    }

    pub fn available(&self) -> bool {
        !self.chunks.is_empty()
    }

    pub fn range(&self, from: i64, to: i64, offset: i64) -> Vec<History> {
        self.chunks
            .iter()
            .filter(|(q, _)| {
                q.from.saturating_add(offset) < to && q.to.saturating_add(offset) > from
            })
            .filter_map(|(_, data)| {
                let mut chunk = data.clone();
                filter(&mut chunk, from, to, offset);
                has_points(&chunk).then_some(chunk)
            })
            .collect()
    }
}

fn has_points(h: &History) -> bool {
    !h.host.is_empty() || !h.disks.is_empty() || !h.runners.is_empty()
}

fn filter(h: &mut History, from: i64, to: i64, offset: i64) {
    let keep = |time: &mut i64| {
        *time = time.saturating_add(offset);
        (from..to).contains(time)
    };
    h.host.retain_mut(|p| keep(&mut p.time));
    h.disks.retain_mut(|d| {
        d.points.retain_mut(|p| keep(&mut p.time));
        !d.points.is_empty()
    });
    h.runners.retain_mut(|r| {
        r.points.retain_mut(|p| keep(&mut p.time));
        !r.points.is_empty()
    });
}
