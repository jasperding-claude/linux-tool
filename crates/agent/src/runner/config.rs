//! Only registration commands need access to runner installations.

use super::process::Table;
use crate::{cli::escape, Root};
use rustix::fs::OFlags;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, ErrorKind, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};

const LIMIT: u64 = 64 * 1024;

#[derive(Default, Deserialize, Serialize)]
struct Config {
    #[serde(default)]
    runners: Vec<Registration>,
}

/// Metadata copied out of a runner's private installation.
#[derive(Deserialize, Serialize)]
pub(super) struct Registration {
    pub directory: String,
    pub name: Option<String>,
    pub github_url: Option<String>,
}

fn directory(path: &Path) -> io::Result<String> {
    let absolute = std::path::absolute(path)?;
    let text = absolute
        .to_str()
        .ok_or(ErrorKind::InvalidInput)?
        .trim_end_matches('/');
    Ok(if text.is_empty() { "/" } else { text }.into())
}

fn check_path(path: &Path) -> io::Result<()> {
    if path
        .file_name()
        .is_none_or(|name| name == ".credentials" || name == ".credentials_rsaparams")
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    Ok(())
}

fn regular(path: &Path) -> io::Result<File> {
    check_path(path)?;
    // Reject aliases before opening, and check again in case of replacement.
    let check = |m: fs::Metadata| {
        if m.is_file() && m.nlink() == 1 {
            Ok(())
        } else {
            Err(io::Error::from(ErrorKind::InvalidData))
        }
    };
    check(fs::symlink_metadata(path)?)?;
    let file = File::options()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)?;
    check(file.metadata()?)?;
    Ok(file)
}

fn metadata(dir: &str) -> io::Result<Registration> {
    let file = regular(&Path::new(dir).join(".runner"))?;
    if file.metadata()?.len() > LIMIT {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    (&file).take(LIMIT).read_to_end(&mut bytes)?;
    if bytes.len() as u64 == LIMIT && file.metadata()?.len() > LIMIT {
        return Err(ErrorKind::InvalidData.into());
    }
    let json: serde_json::Map<String, serde_json::Value> =
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))?;
    let field = |name: &str| {
        json.iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .and_then(|(_, v)| v.as_str())
            .map(String::from)
    };
    let name = field("agentName")
        .filter(|s| !s.is_empty())
        .ok_or(ErrorKind::InvalidData)?;
    Ok(Registration {
        directory: dir.into(),
        name: Some(name),
        github_url: field("gitHubUrl"),
    })
}

impl Config {
    fn load(path: &Path) -> io::Result<Self> {
        let file = match regular(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            result => result?,
        };
        let mut config: Self = serde_json::from_reader(io::BufReader::new(file))?;
        for r in &mut config.runners {
            if !Path::new(&r.directory).is_absolute() {
                return Err(ErrorKind::InvalidData.into());
            }
            r.directory = directory(Path::new(&r.directory))?;
        }
        Ok(config)
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut tmp, self)?;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o644))?;
        tmp.persist(path)?;
        Ok(())
    }

    fn register(&mut self, r: Registration) {
        self.runners.retain(|old| old.directory != r.directory);
        self.runners.push(r);
    }
}

fn print(r: &Registration) {
    println!(
        "{}\t{}\t{}",
        escape(&r.directory),
        escape(r.name.as_deref().unwrap_or("-")),
        escape(r.github_url.as_deref().unwrap_or("-"))
    );
}

/// Apply a local registration command, leaving unreadable configs intact.
pub(crate) fn command(root: &Root, path: &Path, args: &[OsString]) -> io::Result<()> {
    let mut config = Config::load(path)?;
    match args {
        [op] if op == "list" => {
            config.runners.iter().for_each(print);
            return Ok(());
        }
        [op, dir] if op == "add" => config.register(metadata(&directory(Path::new(dir))?)?),
        [op, dir] if op == "remove" => {
            let dir = directory(Path::new(dir))?;
            config.runners.retain(|r| r.directory != dir);
        }
        [op] if op == "scan" => {
            let dirs = Table::read(root)?.listeners;
            if dirs.is_empty() {
                return Ok(());
            }
            for dir in dirs {
                let r = metadata(&dir).unwrap_or_else(|e| {
                    eprintln!(
                        "warning: {}/.runner: {}",
                        escape(&dir),
                        escape(&e.to_string())
                    );
                    Registration {
                        directory: dir,
                        name: None,
                        github_url: None,
                    }
                });
                print(&r);
                config.register(r);
            }
        }
        _ => {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "usage: runner add DIR | remove DIR | scan | list",
            ))
        }
    }
    config.save(path)
}

/// Cache failures too, to report a damaged file once per revision.
#[derive(Default)]
pub(super) struct Registry {
    revision: Option<(i64, i64, u64, u64)>,
    failed: bool,
    config: Config,
}

impl Registry {
    /// Keep the last good registrations until the file is repaired.
    pub fn read(&mut self, path: &Path) -> &[Registration] {
        let revision = fs::symlink_metadata(path);
        let result = match revision {
            Ok(m) => {
                let stamp = (m.mtime(), m.mtime_nsec(), m.ino(), m.len());
                if self.revision == Some(stamp) {
                    return &self.config.runners;
                }
                self.revision = Some(stamp);
                self.failed = false;
                Config::load(path)
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                self.revision = None;
                Ok(Config::default())
            }
            Err(e) => Err(e),
        };
        match result {
            Ok(config) => {
                self.config = config;
                self.failed = false;
            }
            Err(e) if !self.failed => {
                eprintln!("runner config: {}", escape(&e.to_string()));
                self.failed = true;
            }
            Err(_) => {}
        }
        &self.config.runners
    }
}
