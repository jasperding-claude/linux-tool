//! Read unified cgroup counters without consulting a container runtime.

mod discovery;

use crate::Root;
use pr_monitor_protocol::{Container, Containers, RunnerSample, RunnerState};
use rustix::fs::OFlags;
use std::{
    collections::HashMap,
    fs::File,
    io::{self, ErrorKind, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Duration,
};

const REFRESH: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Sampler {
    refreshed: Option<Duration>,
    paths: Vec<(PathBuf, String)>,
    previous: HashMap<PathBuf, Counter>,
}

struct Counter {
    inode: u64,
    usage: u64,
    time: Duration,
}

impl Counter {
    fn cores(&self, before: &Self) -> Option<f64> {
        let elapsed = self.time.checked_sub(before.time)?.as_secs_f64();
        if self.inode != before.inode || elapsed == 0. {
            return None;
        }
        Some(self.usage.checked_sub(before.usage)? as f64 / 1e6 / elapsed)
    }
}

fn job_start(runners: &[RunnerSample], restricted: bool) -> Option<i64> {
    if restricted
        || runners
            .iter()
            .any(|r| matches!(r.state, None | Some(RunnerState::Unknown)))
    {
        return None;
    }
    let mut busy = runners
        .iter()
        .filter(|r| r.state == Some(RunnerState::Busy));
    let start = busy.next()?.job?.started_at?;
    busy.next().is_none().then_some(start)
}

impl Sampler {
    pub(super) fn sample(
        &mut self,
        root: &Root,
        now: Duration,
        runners: &[RunnerSample],
        restricted: bool,
    ) -> Containers {
        match self.measure(root, now, job_start(runners, restricted)) {
            Ok(result) => result,
            Err(_) => {
                self.previous.clear();
                Containers::Failed
            }
        }
    }

    fn measure(
        &mut self,
        root: &Root,
        now: Duration,
        start: Option<i64>,
    ) -> io::Result<Containers> {
        let base = File::open(root.path(""))?;
        let dir = discovery::directory(&base, Path::new("sys/fs/cgroup"))?;
        match discovery::open(&dir, "cgroup.controllers".as_ref(), OFlags::empty()) {
            Err(e) if e.kind() == ErrorKind::NotFound => {
                *self = Self::default();
                return Ok(Containers::Unsupported);
            }
            result => {
                result?;
            }
        }
        if self
            .refreshed
            .is_none_or(|last| now.saturating_sub(last) >= REFRESH)
        {
            self.paths = discovery::discover(&dir)?;
            self.refreshed = Some(now);
        }
        let mut next = HashMap::new();
        let mut items = Vec::new();
        for (path, id) in &self.paths {
            let group = match discovery::directory(&dir, path) {
                Ok(file) => file,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let Some((mut item, counter)) = read_live(&dir, path, &group, id, now, start)? else {
                continue;
            };
            item.cpu = self.previous.get(path).and_then(|old| counter.cores(old));
            next.insert(path.clone(), counter);
            items.push(item);
        }
        self.previous = next;
        let cpu = items.iter().map(|item| item.cpu).sum();
        let memory = items
            .iter()
            .try_fold(0u64, |sum, item| sum.checked_add(item.memory))
            .ok_or(ErrorKind::InvalidData)?;
        let count = items.len() as u32;
        items.sort_by(|a, b| b.memory.cmp(&a.memory).then_with(|| a.id.cmp(&b.id)));
        items.truncate(50);
        Ok(Containers::Ready {
            count,
            cpu,
            memory,
            items,
        })
    }
}

fn number(dir: &File, file: &str, key: Option<&str>) -> io::Result<u64> {
    let mut text = String::new();
    discovery::open(dir, file.as_ref(), OFlags::empty())?.read_to_string(&mut text)?;
    let value = match key {
        None => text.trim(),
        Some(key) => text
            .lines()
            .find_map(|line| {
                let mut fields = line.split_ascii_whitespace();
                if fields.next()? == key {
                    fields.next()
                } else {
                    None
                }
            })
            .ok_or(ErrorKind::InvalidData)?,
    };
    value.parse().map_err(|_| ErrorKind::InvalidData.into())
}

fn read_live(
    root: &File,
    path: &Path,
    dir: &File,
    id: &str,
    now: Duration,
    start: Option<i64>,
) -> io::Result<Option<(Container, Counter)>> {
    match read(dir, id, now, start) {
        Ok(result) => Ok(Some(result)),
        // The container may exit between opening its directory and reading the last
        // file. A removed cgroup keeps its link count, so look the path up again.
        Err(e) => match discovery::directory(root, path) {
            Err(gone) if gone.kind() == ErrorKind::NotFound => Ok(None),
            Ok(new) if new.metadata()?.ino() != dir.metadata()?.ino() => Ok(None),
            _ => Err(e),
        },
    }
}

fn read(
    dir: &File,
    id: &str,
    now: Duration,
    start: Option<i64>,
) -> io::Result<(Container, Counter)> {
    let meta = dir.metadata()?;
    // Runner start times already use this machine's wall clock in milliseconds.
    let created = i128::from(meta.ctime()) * 1000 + i128::from(meta.ctime_nsec()) / 1_000_000;
    let counter = Counter {
        inode: meta.ino(),
        usage: number(dir, "cpu.stat", Some("usage_usec"))?,
        time: now,
    };
    let current = number(dir, "memory.current", None)?;
    let inactive = number(dir, "memory.stat", Some("inactive_file"))?;
    Ok((
        Container {
            id: id.to_owned(),
            cpu: None,
            memory: current.saturating_sub(inactive),
            processes: number(dir, "pids.current", None)?,
            possible_job: start.is_some_and(|time| created > i128::from(time)),
        },
        counter,
    ))
}

#[cfg(test)]
mod tests;
