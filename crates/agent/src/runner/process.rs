//! One pass over the process table for both scan and serve.

use crate::Root;
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    io::{self, Read},
    path::Path,
};

/// A pid is unique only for the lifetime of the process.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) struct Id {
    pub pid: u32,
    pub start: u64,
}

/// Counters include reaped children, even for zombies awaiting their own wait.
#[derive(Clone, Copy)]
pub(super) struct Process {
    pub id: Id,
    pub parent: u32,
    pub ticks: u128,
    pub pages: Option<u64>,
    pub zombie: bool,
}

fn stat(bytes: &[u8]) -> Option<(&[u8], Process)> {
    let open = bytes.iter().position(|b| *b == b'(')?;
    let close = bytes.iter().rposition(|b| *b == b')')?;
    let comm = bytes.get(open + 1..close)?;
    let pid = std::str::from_utf8(&bytes[..open])
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let mut fields = std::str::from_utf8(&bytes[close + 1..])
        .ok()?
        .split_ascii_whitespace();
    let zombie = matches!(fields.next()?, "Z" | "X");
    let parent = fields.next()?.parse().ok()?;
    let mut ticks = 0;
    // Fields 14–17 and 22 are in clock ticks. RSS (24) is in pages.
    for value in fields.by_ref().skip(9).take(4) {
        ticks += u128::from(value.parse::<u64>().ok()?);
    }
    let start = fields.nth(4)?.parse().ok()?;
    let pages = fields.nth(1).and_then(|v| v.parse().ok());
    Some((
        comm,
        Process {
            id: Id { pid, start },
            parent,
            ticks,
            pages,
            zombie,
        },
    ))
}

fn installation(cmdline: &[u8], comm: &[u8]) -> Option<String> {
    let argv0 = cmdline.split(|b| *b == 0).next()?;
    let path = Path::new(std::str::from_utf8(argv0).ok()?);
    if !path.is_absolute() || path.file_name()?.as_encoded_bytes() != comm {
        return None;
    }
    let bin = path.parent()?;
    let name = bin.file_name()?.to_str()?;
    if name != "bin" && !name.starts_with("bin.") {
        return None;
    }
    Some(bin.parent()?.to_str()?.into())
}

/// Processes and the installations identified by argv[0].
#[derive(Default)]
pub(super) struct Table {
    pub processes: HashMap<u32, Process>,
    pub children: HashMap<u32, Vec<u32>>,
    pub listeners: BTreeSet<String>,
    pub workers: HashMap<String, Id>,
}

impl Table {
    /// Races with exit affect only the disappearing process.
    pub fn read(root: &Root) -> io::Result<Self> {
        let mut table = Self::default();
        let mut buffer = [0; 4096];
        for entry in fs::read_dir(root.path("proc"))? {
            let entry = entry?;
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };
            let path = entry.path();
            let Ok(n) = fs::File::open(path.join("stat")).and_then(|mut f| f.read(&mut buffer))
            else {
                continue;
            };
            let Some((comm, p)) = stat(&buffer[..n]) else {
                continue;
            };
            if p.id.pid != pid {
                continue;
            }
            table.processes.insert(pid, p);
            table.children.entry(p.parent).or_default().push(pid);
            if p.zombie || !matches!(comm, b"Runner.Listener" | b"Runner.Worker") {
                continue;
            }
            let mut cmd = [0; 4096];
            let Ok(n) = fs::File::open(path.join("cmdline")).and_then(|mut f| f.read(&mut cmd))
            else {
                continue;
            };
            let Some(directory) = installation(&cmd[..n], comm) else {
                continue;
            };
            if comm == b"Runner.Listener" {
                table.listeners.insert(directory);
            } else {
                table.workers.insert(directory, p.id);
            }
        }
        Ok(table)
    }
}

/// The agent runs with fixed credentials for its lifetime.
pub(super) struct Identity {
    pub root: bool,
    pub groups: Vec<u32>,
}

impl Default for Identity {
    fn default() -> Self {
        use rustix::process::{getegid, geteuid, getgroups};
        let mut groups: Vec<_> = getgroups()
            .unwrap_or_default()
            .iter()
            .map(|g| g.as_raw())
            .collect();
        groups.push(getegid().as_raw());
        Self {
            root: geteuid().is_root(),
            groups,
        }
    }
}

impl Identity {
    /// Only the super options of the proc mount determine visibility.
    pub fn restricted(&self, root: &Root) -> bool {
        !self.root
            && root
                .text("proc/self/mountinfo")
                .unwrap_or_default()
                .lines()
                .any(|line| {
                    let mut fields = line.split_ascii_whitespace();
                    if fields.nth(4) != Some("/proc")
                        || !fields.any(|s| s == "-")
                        || fields.next() != Some("proc")
                    {
                        return false;
                    }
                    let mut hidden = false;
                    for option in fields.nth(1).unwrap_or_default().split(',') {
                        if matches!(
                            option,
                            "hidepid=1"
                                | "hidepid=2"
                                | "hidepid=invisible"
                                | "hidepid=ptraceable"
                                | "hidepid=noaccess"
                        ) {
                            hidden = true;
                        }
                        if let Some(gid) = option.strip_prefix("gid=").and_then(|s| s.parse().ok())
                        {
                            if self.groups.contains(&gid) {
                                return false;
                            }
                        }
                    }
                    hidden
                })
    }
}
