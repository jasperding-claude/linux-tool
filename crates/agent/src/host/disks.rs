//! Space of local file systems.

use crate::Root;
use pr_monitor_protocol::{Disk, DiskSpace};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

const REFRESH: Duration = Duration::from_secs(30);
/// A file system that takes longer than this counts as unknown.
const PATIENCE: Duration = Duration::from_secs(5);

/// Images that are always full, so their usage says nothing.
const IMAGES: [&str; 4] = ["squashfs", "erofs", "iso9660", "udf"];

/// Asks file systems for their space without waiting for them.
pub(super) trait Probe {
    /// Starts asking.
    fn start(&mut self, mount: &Path);
    /// Answers that arrived since the last call.
    fn finished(&mut self) -> Vec<(PathBuf, Option<DiskSpace>)>;
}

/// Uses one thread per question, because a broken disk may never answer.
pub(super) struct ThreadProbe {
    sender: mpsc::Sender<(PathBuf, Option<DiskSpace>)>,
    receiver: mpsc::Receiver<(PathBuf, Option<DiskSpace>)>,
}

impl Default for ThreadProbe {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self { sender, receiver }
    }
}

impl Probe for ThreadProbe {
    fn start(&mut self, mount: &Path) {
        let sender = self.sender.clone();
        let path = mount.to_owned();
        let thread = std::thread::Builder::new()
            .name("statvfs".into())
            .spawn(move || {
                let space = space_of(&path);
                let _ = sender.send((path, space));
            });
        if thread.is_err() {
            let _ = self.sender.send((mount.to_owned(), None));
        }
    }

    fn finished(&mut self) -> Vec<(PathBuf, Option<DiskSpace>)> {
        self.receiver.try_iter().collect()
    }
}

fn space_of(mount: &Path) -> Option<DiskSpace> {
    let info = rustix::fs::statvfs(mount).ok()?;
    let bytes = |blocks: u64| blocks.checked_mul(info.f_frsize);
    Some(DiskSpace {
        used: bytes(info.f_blocks.checked_sub(info.f_bfree)?)?,
        available: bytes(info.f_bavail)?,
    })
}

/// Follows the mounted file systems.
pub(super) struct Disks<P> {
    probe: P,
    refreshed: Option<Duration>,
    /// `None` if the list of mounts is unavailable.
    mounts: Option<Vec<PathBuf>>,
    known: BTreeMap<PathBuf, DiskSpace>,
    /// Questions without an answer, including those for mounts since removed.
    asked: BTreeMap<PathBuf, Duration>,
}

impl<P: Probe> Disks<P> {
    pub(super) fn new(probe: P) -> Self {
        Self {
            probe,
            refreshed: None,
            mounts: None,
            known: BTreeMap::new(),
            asked: BTreeMap::new(),
        }
    }

    /// The latest known space. Never blocks.
    pub(super) fn sample(&mut self, now: Duration, root: &Root) -> Option<Vec<Disk>> {
        for (mount, space) in self.probe.finished() {
            self.asked.remove(&mount);
            match space {
                Some(space) => self.known.insert(mount, space),
                None => self.known.remove(&mount),
            };
        }
        if self
            .refreshed
            .is_none_or(|then| now.saturating_sub(then) >= REFRESH)
        {
            self.refreshed = Some(now);
            self.mounts = root
                .bytes("proc/self/mountinfo")
                .map(|bytes| local_mounts(&bytes));
            let mounts = self.mounts.as_deref().unwrap_or_default();
            self.known.retain(|mount, _| mounts.contains(mount));
            for mount in mounts {
                if !self.asked.contains_key(mount) {
                    self.asked.insert(mount.clone(), now);
                    self.probe.start(mount);
                }
            }
        }
        for (mount, since) in &self.asked {
            if now.saturating_sub(*since) >= PATIENCE {
                self.known.remove(mount);
            }
        }
        let mounts = self.mounts.as_ref()?;
        Some(
            mounts
                .iter()
                .map(|mount| Disk {
                    mount: mount.to_string_lossy().into_owned(),
                    space: self.known.get(mount).copied(),
                })
                .collect(),
        )
    }
}

struct Mount {
    /// Equal for all mounts of the same file system.
    file_system: Vec<u8>,
    /// Shows only a part of the file system.
    partial: bool,
    path: PathBuf,
}

/// Picks one mount for each local file system, sorted by path.
fn local_mounts(mountinfo: &[u8]) -> Vec<PathBuf> {
    let mut chosen: BTreeMap<Vec<u8>, Mount> = BTreeMap::new();
    let mut covered = BTreeSet::new();
    // Later mounts cover earlier ones at the same place.
    for line in mountinfo.split(|byte| *byte == b'\n').rev() {
        let Some((path, mount)) = parse_mount(line) else {
            continue;
        };
        if !covered.insert(path) {
            continue;
        }
        let Some(mount) = mount else { continue };
        let rank = |mount: &Mount| (mount.partial, mount.path.as_os_str().len());
        match chosen.get(&mount.file_system) {
            Some(best) if rank(best) < rank(&mount) => {}
            _ => {
                chosen.insert(mount.file_system.clone(), mount);
            }
        }
    }
    let mut paths: Vec<_> = chosen.into_values().map(|mount| mount.path).collect();
    paths.sort();
    paths
}

/// Returns the mount point and, if it is a local file system, its details.
fn parse_mount(line: &[u8]) -> Option<(PathBuf, Option<Mount>)> {
    // id parent major:minor root path options [optional...] - type source options
    let mut fields = line.split(|byte| *byte == b' ');
    let device = fields.nth(2)?;
    let root = fields.next()?;
    let path = PathBuf::from(OsString::from_vec(unescape(fields.next()?)));
    fields.find(|field| *field == b"-")?;
    let kind = std::str::from_utf8(fields.next()?).ok()?;
    let source = fields.next()?;

    let file_system = match kind {
        // Each dataset looks like a file system of its own, but they share a pool.
        "zfs" => Some(source.split(|byte| *byte == b'/').next()?.to_vec()),
        // Each subvolume has a device number of its own.
        "btrfs" => Some(source.to_vec()),
        _ if IMAGES.contains(&kind) || kind.starts_with("fuse") => None,
        _ if source.starts_with(b"/dev/") && !device.starts_with(b"0:") => Some(device.to_vec()),
        _ => None,
    };
    let mount = file_system.map(|file_system| Mount {
        file_system,
        partial: root != b"/",
        path: path.clone(),
    });
    Some((path, mount))
}

/// Resolves escapes such as `\040` for a space.
fn unescape(field: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(field.len());
    let mut rest = field;
    while let Some((first, tail)) = rest.split_first() {
        if let (b'\\', Some(digits)) = (first, tail.get(..3)) {
            let code = std::str::from_utf8(digits)
                .ok()
                .and_then(|digits| u8::from_str_radix(digits, 8).ok());
            if let Some(code) = code {
                result.push(code);
                rest = &tail[3..];
                continue;
            }
        }
        result.push(*first);
        rest = tail;
    }
    result
}

#[cfg(test)]
mod tests;
