//! What the user interface can do, independent of any window toolkit.

use crate::{
    AlertSettings, AvailableRepos, Clock, Command, Config, ConfigProblem, ConfigSaveError,
    ConfigStore, DataSource, ErrorKind, GitHubError, JobLog, Monitor, MonitorHandle, Notification,
    NotificationSettings, RepoId, Snapshot, Token, TokenStore, TokenStoreError,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use thiserror::Error;
use tokio::sync::{mpsc, watch};

/// Longer input is certainly not a token.
const MAX_TOKEN_LENGTH: usize = 1024;

/// Settings the user can change directly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Watch newly created personal repositories.
    pub auto_add: bool,
    /// Whether to show only the user's own pull requests.
    pub only_mine: bool,
    /// Which notifications to show.
    pub notifications: NotificationSettings,
    /// Which machine problems to report.
    pub alerts: AlertSettings,
}

/// Everything the user interface needs. Never contains the token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppState {
    /// Increases whenever any other field changes.
    pub revision: u64,
    /// The stored token has not been read yet.
    pub starting: bool,
    /// Repositories, pull requests and CI.
    pub monitor: Snapshot,
    /// Current settings.
    pub settings: Settings,
    /// Why the saved settings could not be used.
    pub config_problem: Option<ConfigProblem>,
    /// The last change to the settings could not be written to disk.
    pub settings_unsaved: bool,
    /// Why the stored token could not be read.
    pub token_problem: Option<TokenStoreError>,
}

/// Why an action failed.
#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum AppError {
    /// Invalid SSH destination.
    #[error("invalid SSH target")]
    InvalidTarget,
    /// No more machines can be added.
    #[error("machine limit reached")]
    MachineLimit,
    /// The machine is no longer watched.
    #[error("unknown machine")]
    UnknownMachine,
    /// The text is not a repository.
    #[error("invalid repository")]
    InvalidRepo,
    /// The repository is already watched.
    #[error("repository is already watched")]
    DuplicateRepo,
    /// The repository is not watched.
    #[error("repository is not watched")]
    UnknownRepo,
    /// The text cannot be a token.
    #[error("invalid token")]
    InvalidToken,
    /// The token could not be stored or removed.
    #[error("credential store error")]
    TokenStore {
        /// What went wrong.
        reason: TokenStoreError,
    },
    /// The link does not lead to github.com.
    #[error("link is not allowed")]
    LinkNotAllowed,
    /// The system could not open the browser or show the notification.
    #[error("system request failed")]
    System,
    /// GitHub did not deliver.
    #[serde(rename = "github")]
    #[error("GitHub request failed")]
    GitHub {
        /// What went wrong.
        reason: ErrorKind,
        /// When to try again, if rate limited.
        retry_at: Option<DateTime<Utc>>,
    },
}

impl From<GitHubError> for AppError {
    fn from(error: GitHubError) -> Self {
        Self::GitHub {
            reason: (&error).into(),
            retry_at: match error {
                GitHubError::RateLimited { retry_at } => Some(retry_at),
                _ => None,
            },
        }
    }
}

struct Inner {
    generation: u64,
    store: ConfigStore,
    config: Config,
    state: AppState,
}

/// The running application. Cheap to clone.
#[derive(Clone)]
pub struct App {
    monitor: MonitorHandle,
    tokens: Arc<dyn TokenStore>,
    /// Keeps the stored token and the one in use from drifting apart.
    token_order: Arc<tokio::sync::Mutex<()>>,
    inner: Arc<Mutex<Inner>>,
    states: watch::Sender<Arc<AppState>>,
}

impl App {
    pub(crate) fn machines(&self) -> Vec<crate::Machine> {
        self.lock().config.machines.clone()
    }

    pub(crate) fn save_machines(&self, machines: Vec<crate::Machine>) {
        self.change(|inner| {
            inner.config.machines = machines;
            inner.save();
        });
    }

    /// Starts monitoring the configured repositories with the stored token.
    /// Must be called within a Tokio runtime.
    pub fn start(
        source: Arc<dyn DataSource>,
        clock: Arc<dyn Clock>,
        tokens: Arc<dyn TokenStore>,
        (store, config, config_problem): (ConfigStore, Config, Option<ConfigProblem>),
    ) -> (Self, mpsc::UnboundedReceiver<Notification>) {
        let (mut monitor, notifications) = Monitor::start(source, clock);
        let handle = monitor.handle();
        handle.send(Command::SetOnlyMine(config.only_mine));
        for repo in &config.repos {
            handle.send(Command::AddRepo(repo.clone()));
        }
        let state = AppState {
            revision: 0,
            starting: true,
            monitor: (*handle.snapshot()).clone(),
            settings: settings_of(&config),
            config_problem,
            settings_unsaved: false,
            token_problem: None,
        };
        let app = Self {
            monitor: handle.clone(),
            tokens,
            token_order: Arc::default(),
            states: watch::channel(Arc::new(state.clone())).0,
            inner: Arc::new(Mutex::new(Inner {
                generation: 0,
                store,
                config,
                state,
            })),
        };

        tokio::spawn({
            let app = app.clone();
            let mut snapshots = handle.subscribe();
            async move {
                loop {
                    tokio::select! {
                        changed = snapshots.changed() => {
                            if changed.is_err() { break; }
                            app.change(|_| {});
                        }
                        Some(check) = monitor.discoveries.recv() => app.discovered(check),
                    }
                }
            }
        });
        tokio::spawn({
            let app = app.clone();
            async move { app.load_token().await }
        });
        (app, notifications)
    }

    /// The current state.
    pub fn state(&self) -> Arc<AppState> {
        self.states.borrow().clone()
    }

    /// Follows the state. Slow readers skip to the latest one.
    pub fn subscribe(&self) -> watch::Receiver<Arc<AppState>> {
        self.states.subscribe()
    }

    /// Stores a token and starts using it.
    pub async fn set_token(&self, input: String) -> Result<(), AppError> {
        let text = input.trim();
        if text.is_empty()
            || text.len() > MAX_TOKEN_LENGTH
            || !text.chars().all(|c| c.is_ascii_graphic())
        {
            return Err(AppError::InvalidToken);
        }
        let token = Token::new(text);
        let _order = self.token_order.lock().await;
        let stored = token.clone();
        self.with_tokens(move |tokens| tokens.save(&stored))
            .await
            .map_err(|reason| AppError::TokenStore { reason })?;
        self.change_token(Command::SetToken(token));
        self.change(|inner| inner.state.token_problem = None);
        Ok(())
    }

    /// Stops using the token and removes it from storage.
    pub async fn clear_token(&self) -> Result<(), AppError> {
        let _order = self.token_order.lock().await;
        // Stop using it even if it cannot be removed.
        self.change_token(Command::ClearToken);
        self.with_tokens(|tokens| tokens.delete())
            .await
            .map_err(|reason| AppError::TokenStore { reason })?;
        self.change(|inner| inner.state.token_problem = None);
        Ok(())
    }

    /// Starts watching a repository given as `owner/repo` or URL.
    pub fn add_repo(&self, input: &str) -> Result<(), AppError> {
        let repo: RepoId = input.parse().map_err(|_| AppError::InvalidRepo)?;
        self.change(|inner| {
            if !inner.config.add_repo(repo.clone()) {
                return Err(AppError::DuplicateRepo);
            }
            inner.save();
            self.monitor.send(Command::AddRepo(repo));
            Ok(())
        })
    }

    /// Lists repositories visible to the current user on demand.
    pub async fn list_available_repos(&self) -> Result<AvailableRepos, AppError> {
        Ok(self.monitor.list_available_repos().await?)
    }

    /// Adds all new repositories after validating the entire selection.
    pub fn add_repos(&self, repos: Vec<RepoId>) -> Result<(), AppError> {
        if !repos.iter().all(RepoId::is_valid) {
            return Err(AppError::InvalidRepo);
        }
        self.change(|inner| self.add_batch(inner, repos, false));
        Ok(())
    }

    fn add_batch(&self, inner: &mut Inner, repos: Vec<RepoId>, baseline_changed: bool) {
        let added: Vec<_> = repos
            .into_iter()
            .filter(|repo| inner.config.add_repo(repo.clone()))
            .collect();
        if baseline_changed || !added.is_empty() {
            inner.save();
            for repo in added {
                self.monitor.send(Command::AddRepo(repo));
            }
        }
    }

    // A completed request can still be waiting in the channel when the user changes settings.
    fn configure_discovery(&self, inner: &mut Inner) {
        inner.generation += 1;
        self.monitor.send(Command::SetAutoAdd(
            inner.config.auto_add.enabled.then_some(inner.generation),
        ));
    }

    fn change_token(&self, command: Command) {
        let mut inner = self.lock();
        // Even an immediate login response must not start a check with the old generation.
        self.monitor.send(Command::SetAutoAdd(None));
        self.monitor.send(command);
        self.configure_discovery(&mut inner);
    }

    fn discovered(&self, check: crate::Discovery) {
        self.change(|inner| {
            let saved = &mut inner.config.auto_add;
            if !saved.enabled || inner.generation != check.generation {
                return;
            }
            let (next, repos) = saved.check(&check.login, check.repos);
            let changed = *saved != next;
            *saved = next;
            self.add_batch(inner, repos, changed);
        });
    }

    /// Stops watching a repository.
    pub fn remove_repo(&self, repo: RepoId) -> Result<(), AppError> {
        self.change(|inner| {
            if !inner.config.remove_repo(&repo) {
                return Err(AppError::UnknownRepo);
            }
            inner.save();
            self.monitor.send(Command::RemoveRepo(repo));
            Ok(())
        })
    }

    /// Replaces the settings.
    pub fn update_settings(&self, settings: Settings) {
        self.change(|inner| {
            if inner.config.auto_add.enabled != settings.auto_add {
                inner.config.auto_add.enabled = settings.auto_add;
                if settings.auto_add {
                    inner.config.auto_add = crate::AutoAdd::default();
                }
                self.configure_discovery(inner);
            }
            inner.config.only_mine = settings.only_mine;
            inner.config.notifications = settings.notifications;
            inner.config.alerts = settings.alerts.sanitized();
            inner.save();
            self.monitor.send(Command::SetOnlyMine(settings.only_mine));
        });
    }

    /// Whether the user wants to see this notification.
    pub fn wants(&self, notification: &Notification) -> bool {
        let settings = &self.lock().config.notifications;
        match notification {
            Notification::Pr { event, .. } => settings.allows(event.kind),
            Notification::Action { passed: true, .. } => settings.action_passed,
            Notification::Action { passed: false, .. } => settings.action_failed,
        }
    }

    /// Refreshes everything now, unless rate limited.
    pub fn refresh(&self) {
        self.monitor.send(Command::Refresh);
    }

    /// Keeps the jobs of this detail view loaded, or of none.
    pub fn open_detail(&self, target: Option<(RepoId, crate::DetailTarget)>) {
        self.monitor.send(match target {
            Some((repo, target)) => Command::OpenDetail { repo, target },
            None => Command::CloseDetail,
        });
    }

    /// Downloads the log of a completed job in a watched repository.
    pub async fn job_log(&self, repo: RepoId, job_id: u64) -> Result<JobLog, AppError> {
        if !self.lock().config.repos.contains(&repo) {
            return Err(AppError::UnknownRepo);
        }
        Ok(self.monitor.fetch_log(repo, job_id).await?)
    }

    async fn load_token(&self) {
        let _order = self.token_order.lock().await;
        let result = self.with_tokens(|tokens| tokens.load()).await;
        if let Ok(Some(token)) = &result {
            self.change_token(Command::SetToken(token.clone()));
            // Avoid showing "no token" for a moment.
            let _ = self
                .monitor
                .subscribe()
                .wait_for(|snapshot| snapshot.auth != crate::AuthView::Missing)
                .await;
        }
        self.change(|inner| {
            inner.state.starting = false;
            inner.state.token_problem = result.err();
        });
    }

    /// Credential stores may block while the system asks for permission.
    async fn with_tokens<T: Send + 'static>(
        &self,
        work: impl FnOnce(&dyn TokenStore) -> Result<T, TokenStoreError> + Send + 'static,
    ) -> Result<T, TokenStoreError> {
        let tokens = Arc::clone(&self.tokens);
        tokio::task::spawn_blocking(move || work(&*tokens))
            .await
            .unwrap_or(Err(TokenStoreError::Failed))
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Applies a change and publishes the state if it is different.
    fn change<T>(&self, change: impl FnOnce(&mut Inner) -> T) -> T {
        let mut inner = self.lock();
        let result = change(&mut inner);
        inner.state.settings = settings_of(&inner.config);
        inner.state.monitor = (*self.monitor.snapshot()).clone();
        if inner.state != **self.states.borrow() {
            inner.state.revision += 1;
            self.states.send_replace(Arc::new(inner.state.clone()));
        }
        result
    }
}

impl Inner {
    fn save(&mut self) {
        let result = self.store.save(&self.config);
        // A protected file is already reported as `config_problem`.
        self.state.settings_unsaved = matches!(result, Err(ConfigSaveError::Io(_)));
    }
}

fn settings_of(config: &Config) -> Settings {
    Settings {
        auto_add: config.auto_add.enabled,
        only_mine: config.only_mine,
        notifications: config.notifications.clone(),
        alerts: config.alerts.clone(),
    }
}

#[cfg(test)]
mod tests;
