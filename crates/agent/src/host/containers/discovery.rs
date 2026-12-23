//! Only the outermost cgroup is needed because counters include descendants.

use rustix::fs::{openat, Dir, FileType, Mode, OFlags};
use std::{
    ffi::OsStr,
    fs::File,
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

const MAX_DEPTH: usize = 32;
const MAX_DIRS: usize = 16_384;

pub(super) fn open(parent: &File, name: &OsStr, flags: OFlags) -> io::Result<File> {
    Ok(openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | flags,
        Mode::empty(),
    )?
    .into())
}

// Cached ancestors may have been replaced since discovery.
pub(super) fn directory(root: &File, path: &Path) -> io::Result<File> {
    let mut dir = None;
    for name in path {
        dir = Some(open(dir.as_ref().unwrap_or(root), name, OFlags::DIRECTORY)?);
    }
    dir.ok_or(io::ErrorKind::InvalidInput.into())
}

fn short_id(path: &Path) -> Option<&str> {
    let name = path.file_name()?.to_str()?;
    let id = if let Some(scope) = name.strip_suffix(".scope") {
        scope
            .strip_prefix("docker-")
            .or_else(|| scope.strip_prefix("libpod-"))?
    } else if path.parent()?.ends_with("docker") {
        name
    } else {
        return None;
    };
    if id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(&id[..12])
    } else {
        None
    }
}

pub(super) fn discover(root: &File) -> io::Result<Vec<(PathBuf, String)>> {
    let mut found = Vec::new();
    let mut remaining = MAX_DIRS;
    visit(root, Path::new(""), MAX_DEPTH, &mut remaining, &mut found)?;
    Ok(found)
}

fn visit(
    dir: &File,
    path: &Path,
    depth: usize,
    remaining: &mut usize,
    found: &mut Vec<(PathBuf, String)>,
) -> io::Result<()> {
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if entry.file_type() != FileType::Directory || name == "." || name == ".." {
            continue;
        }
        if depth == 0 || *remaining == 0 {
            // A partial scan must never look like a complete total.
            return Err(io::Error::other("cgroup discovery limit"));
        }
        *remaining -= 1;
        let child = path.join(name);
        if let Some(id) = short_id(&child) {
            let id = id.to_owned();
            found.push((child, id));
            continue;
        }
        match open(dir, name, OFlags::DIRECTORY) {
            Ok(subdir) => visit(&subdir, &child, depth - 1, remaining, found)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_at_both_limits_instead_of_reporting_partial_totals() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join("a/b")).unwrap();
        let root = File::open(temp.path()).unwrap();
        for (depth, mut remaining) in [(1, 2), (2, 1)] {
            assert!(visit(&root, Path::new(""), depth, &mut remaining, &mut vec![]).is_err());
        }
    }
}
