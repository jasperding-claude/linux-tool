//! Settings kept between runs. The token is not one of them.

use crate::{NotificationKind, RepoId};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};
use thiserror::Error;

/// Version of the file format written by this release.
const VERSION: u64 = 1;

/// Maximum number of simultaneous destinations.
pub const MAX_MACHINES: usize = 20;

/// A saved SSH destination.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    /// Stable across edits.
    pub id: String,
    /// Display name.
    pub name: String,
    /// SSH alias or [user@]host.
    pub target: String,
}

pub(crate) fn valid_target(target: &str) -> bool {
    !target.is_empty()
        && !target.starts_with('-')
        && !target.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// User settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Automatic monitoring of newly created repositories.
    pub auto_add: crate::AutoAdd,
    /// SSH destinations in display order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub machines: Vec<Machine>,
    /// Watched repositories, without duplicates.
    pub repos: Vec<RepoId>,
    /// Whether to show only the user's own pull requests.
    pub only_mine: bool,
    /// Which notifications to show.
    pub notifications: NotificationSettings,
    /// Which machine problems to report.
    pub alerts: AlertSettings,
}

impl Config {
    /// Adds a repository. Returns `false` if it is already there.
    pub fn add_repo(&mut self, repo: RepoId) -> bool {
        let is_new = !self.repos.contains(&repo);
        if is_new {
            self.repos.push(repo);
        }
        is_new
    }

    /// Removes a repository. Returns `false` if it is not there.
    pub fn remove_repo(&mut self, repo: &RepoId) -> bool {
        let before = self.repos.len();
        self.repos.retain(|known| known != repo);
        self.repos.len() != before
    }
}

/// A switch for each kind of notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationSettings {
    /// A pull request was opened.
    pub new_pr: bool,
    /// CI started.
    pub ci_started: bool,
    /// CI waits for someone.
    pub needs_attention: bool,
    /// CI failed.
    pub ci_failed: bool,
    /// CI passed.
    pub ci_passed: bool,
    /// A workflow outside a PR failed.
    pub action_failed: bool,
    /// A workflow outside a PR passed.
    pub action_passed: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            new_pr: true,
            ci_started: true,
            needs_attention: true,
            ci_failed: true,
            ci_passed: true,
            action_failed: true,
            action_passed: false,
        }
    }
}

impl NotificationSettings {
    /// Whether this kind of notification should be shown.
    pub fn allows(&self, kind: NotificationKind) -> bool {
        match kind {
            NotificationKind::NewPr => self.new_pr,
            NotificationKind::CiStarted => self.ci_started,
            NotificationKind::NeedsAttention => self.needs_attention,
            NotificationKind::CiFailed => self.ci_failed,
            NotificationKind::CiPassed => self.ci_passed,
        }
    }
}

/// Which machine problems to report, and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertSettings {
    /// A file system is almost full.
    pub disk_full: bool,
    /// Usage in percent from which a disk counts as almost full.
    pub disk_percent: u8,
    /// Memory is nearly exhausted.
    pub memory_low: bool,
    /// A runner stopped.
    pub runner_stopped: bool,
    /// A machine cannot be reached.
    pub offline: bool,
}

impl Default for AlertSettings {
    fn default() -> Self {
        Self {
            disk_full: true,
            disk_percent: 90,
            memory_low: true,
            runner_stopped: true,
            offline: true,
        }
    }
}

impl AlertSettings {
    /// Brings the threshold into the supported range.
    pub fn sanitized(mut self) -> Self {
        self.disk_percent = self.disk_percent.clamp(50, 99);
        self
    }
}

/// Why the saved settings are not in use. The user should be told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "problem", rename_all = "snake_case")]
pub enum ConfigProblem {
    /// The file was damaged. It was moved away and defaults are used.
    Damaged {
        /// Where the damaged file is now.
        backup: PathBuf,
    },
    /// A newer release wrote the file. It is left alone, so changes are not saved.
    NewerVersion,
    /// The file could not be read or moved. It is left alone, so changes are not saved.
    Unreadable,
}

/// Why settings were not saved.
#[derive(Debug, Error)]
pub enum ConfigSaveError {
    /// Saving would destroy a file that could not be loaded.
    #[error("the existing settings file must not be overwritten")]
    Protected,
    /// Writing failed.
    #[error("could not write the settings file")]
    Io(#[from] io::Error),
}

#[derive(Deserialize)]
struct Header {
    version: u64,
}

#[derive(Serialize, Deserialize)]
struct Document<T> {
    version: u64,
    #[serde(flatten)]
    config: T,
}

/// Reads and writes the settings file.
#[derive(Debug)]
pub struct ConfigStore {
    path: PathBuf,
    protected: bool,
}

impl ConfigStore {
    /// Loads the settings, falling back to defaults if there are none.
    pub fn open(path: impl Into<PathBuf>) -> (Self, Config, Option<ConfigProblem>) {
        let path = path.into();
        let (config, problem) = match fs::read(&path) {
            Ok(bytes) => match parse(&bytes) {
                Parsed::Valid(config) => (config, None),
                Parsed::Newer => (Config::default(), Some(ConfigProblem::NewerVersion)),
                Parsed::Damaged => {
                    let problem = match move_away(&path) {
                        Ok(backup) => ConfigProblem::Damaged { backup },
                        Err(_) => ConfigProblem::Unreadable,
                    };
                    (Config::default(), Some(problem))
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Config::default(), None),
            Err(_) => (Config::default(), Some(ConfigProblem::Unreadable)),
        };
        let protected = matches!(
            problem,
            Some(ConfigProblem::NewerVersion | ConfigProblem::Unreadable)
        );
        (Self { path, protected }, config, problem)
    }

    /// Replaces the settings file in one step, so a crash cannot damage it.
    pub fn save(&self, config: &Config) -> Result<(), ConfigSaveError> {
        if self.protected {
            return Err(ConfigSaveError::Protected);
        }
        let directory = self.path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        let document = Document {
            version: VERSION,
            config,
        };
        serde_json::to_writer_pretty(&mut file, &document).map_err(io::Error::from)?;
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist(&self.path).map_err(|error| error.error)?;
        Ok(())
    }
}

enum Parsed {
    Valid(Config),
    Newer,
    Damaged,
}

fn parse(bytes: &[u8]) -> Parsed {
    // The version comes first: the rest of a newer file may look different.
    match serde_json::from_slice::<Header>(bytes) {
        Ok(Header { version }) if version > VERSION => return Parsed::Newer,
        Ok(Header { version: VERSION }) => {}
        _ => return Parsed::Damaged,
    }
    let Ok(Document { mut config, .. }) = serde_json::from_slice::<Document<Config>>(bytes) else {
        return Parsed::Damaged;
    };
    if config.machines.len() > MAX_MACHINES
        || config.machines.iter().enumerate().any(|(i, m)| {
            m.id.is_empty()
                || !valid_target(&m.target)
                || config.machines[..i].iter().any(|other| other.id == m.id)
        })
    {
        return Parsed::Damaged;
    }
    if !config.repos.iter().all(RepoId::is_valid) {
        return Parsed::Damaged;
    }
    config.alerts = config.alerts.sanitized();
    for repo in std::mem::take(&mut config.repos) {
        config.add_repo(repo);
    }
    Parsed::Valid(config)
}

/// Renames a damaged file without replacing an earlier backup.
fn move_away(path: &Path) -> io::Result<PathBuf> {
    for number in 1..1000 {
        let backup = path.with_extension(format!("damaged-{number}.json"));
        if fs::symlink_metadata(&backup).is_err() {
            fs::rename(path, &backup)?;
            return Ok(backup);
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests;
