//! The monitoring engine: decides what to fetch, when, and what to report.
//!
//! The engine performs no IO and never reads the clock. A driver feeds it
//! commands, responses and time, and carries out the returned [`Effect`]s.

mod repo;
mod snapshot;
mod types;

pub use snapshot::*;
pub use types::*;

use crate::{overall_status, GitHubError, RateLimitInfo};
use chrono::{DateTime, Duration, Utc};
use repo::{Filter, JobsWanted, RepoState, Scope};
use std::collections::{BTreeMap, VecDeque};

/// Requests that may be in flight at once.
pub const MAX_IN_FLIGHT: usize = 4;

const MIN_RATE_LIMIT_PAUSE: Duration = Duration::seconds(10);
const FIRST_USER_RETRY: Duration = Duration::seconds(10);
const MAX_USER_RETRY: Duration = Duration::minutes(5);

enum Auth {
    Missing,
    Verifying {
        /// When to ask GitHub, or `None` while the request is under way.
        due: Option<DateTime<Utc>>,
        backoff: Duration,
        error: Option<ErrorKind>,
    },
    Valid {
        login: String,
    },
    Invalid,
}

/// Why a request was made, so that its result reaches the right place.
enum Purpose {
    OwnedRepos,
    AvailableRepos {
        ticket: u64,
    },
    User,
    Actions {
        repo: RepoId,
    },
    Pulls {
        repo: RepoId,
    },
    Runs {
        repo: RepoId,
        number: u64,
        sha: String,
    },
    Jobs {
        repo: RepoId,
        wanted: JobsWanted,
    },
    Log {
        repo: RepoId,
        job_id: u64,
        ticket: u64,
    },
}

impl Purpose {
    fn fail_caller(&self, error: GitHubError, effects: &mut Vec<Effect>) {
        match *self {
            Self::Log { ticket, .. } => effects.push(Effect::DeliverLog {
                ticket,
                result: Err(error),
            }),
            Self::AvailableRepos { ticket } => effects.push(Effect::DeliverRepos {
                ticket,
                result: Err(error),
            }),
            _ => {}
        }
    }

    fn repo(&self) -> Option<&RepoId> {
        match self {
            Self::OwnedRepos | Self::User | Self::AvailableRepos { .. } => None,
            Self::Actions { repo }
            | Self::Pulls { repo }
            | Self::Runs { repo, .. }
            | Self::Jobs { repo, .. }
            | Self::Log { repo, .. } => Some(repo),
        }
    }

    fn request(&self) -> Request {
        match self {
            Self::User => Request::User,
            Self::OwnedRepos => Request::OwnedRepos,
            Self::AvailableRepos { .. } => Request::AvailableRepos,
            Self::Actions { repo } => Request::Actions { repo: repo.clone() },
            Self::Pulls { repo } => Request::Pulls { repo: repo.clone() },
            Self::Runs { repo, sha, .. } => Request::Runs {
                repo: repo.clone(),
                sha: sha.clone(),
            },
            Self::Jobs { repo, wanted, .. } => Request::Jobs {
                repo: repo.clone(),
                run_id: wanted.run_id,
            },
            Self::Log { repo, job_id, .. } => Request::Log {
                repo: repo.clone(),
                job_id: *job_id,
            },
        }
    }
}

struct DiscoveryPoll {
    generation: u64,
    due: Option<DateTime<Utc>>,
    refresh_again: bool,
    backoff: Option<Duration>,
    error: Option<ErrorKind>,
}

impl DiscoveryPoll {
    fn new(generation: u64, now: DateTime<Utc>) -> Self {
        Self {
            generation,
            due: Some(now),
            refresh_again: false,
            backoff: None,
            error: None,
        }
    }
}

/// Watches repositories on behalf of one user.
pub struct Engine {
    auth: Auth,
    discovery: Option<DiscoveryPoll>,
    only_mine: bool,
    repos: Vec<RepoState>,
    detail: Option<(RepoId, DetailTarget)>,
    paused_until: Option<DateTime<Utc>>,
    quota: Option<RateLimitInfo>,
    last_id: u64,
    queue: VecDeque<(RequestId, Purpose)>,
    in_flight: BTreeMap<RequestId, Purpose>,
    snapshot: Snapshot,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    /// Creates an engine without a token or repositories.
    pub fn new() -> Self {
        Self {
            auth: Auth::Missing,
            discovery: None,
            only_mine: false,
            repos: Vec::new(),
            detail: None,
            paused_until: None,
            quota: None,
            last_id: 0,
            queue: VecDeque::new(),
            in_flight: BTreeMap::new(),
            snapshot: Snapshot {
                revision: 0,
                auth: AuthView::Missing,
                auto_add_error: None,
                only_mine: false,
                overall: crate::Status::NoChecks,
                rate_limited_until: None,
                repos: Vec::new(),
            },
        }
    }

    /// The most recently published state.
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// Applies a command.
    pub fn handle_command(&mut self, now: DateTime<Utc>, command: Command) -> Vec<Effect> {
        let mut effects = Vec::new();
        match command {
            Command::SetAutoAdd(generation) => {
                self.drop_requests(&mut effects, GitHubError::Cancelled, |purpose| {
                    matches!(purpose, Purpose::OwnedRepos)
                });
                self.discovery = generation.map(|generation| DiscoveryPoll::new(generation, now));
            }
            Command::SetToken(token) => {
                self.start_over(now, &mut effects);
                self.auth = Auth::Verifying {
                    due: Some(now),
                    backoff: FIRST_USER_RETRY,
                    error: None,
                };
                effects.push(Effect::UseToken(Some(token)));
            }
            Command::ClearToken => {
                self.start_over(now, &mut effects);
                self.auth = Auth::Missing;
                effects.push(Effect::UseToken(None));
            }
            Command::AddRepo(id) => {
                if !self.repos.iter().any(|repo| repo.id == id) {
                    self.repos.push(RepoState::new(id, now));
                }
            }
            Command::RemoveRepo(id) => {
                self.repos.retain(|repo| repo.id != id);
                if self.detail.as_ref().is_some_and(|(repo, _)| *repo == id) {
                    self.detail = None;
                }
                self.drop_requests(&mut effects, GitHubError::Cancelled, |purpose| {
                    purpose.repo() == Some(&id)
                });
            }
            Command::SetOnlyMine(only_mine) => {
                if self.only_mine != only_mine {
                    self.only_mine = only_mine;
                    self.refresh_all(now);
                }
            }
            Command::Refresh => {
                self.refresh_all(now);
                if let Some(poll) = &mut self.discovery {
                    if poll.due.is_some() {
                        poll.due = Some(now);
                    } else {
                        poll.refresh_again = true;
                    }
                }
            }
            Command::OpenDetail { repo, target } => {
                self.detail = Some((repo.clone(), target));
                if self.paused_until.is_none() && matches!(self.auth, Auth::Valid { .. }) {
                    self.enqueue_jobs(&repo, Some(target));
                }
            }
            Command::CloseDetail => self.detail = None,
            Command::FetchLog {
                repo,
                job_id,
                ticket,
            } => self.on_demand(
                now,
                Purpose::Log {
                    repo,
                    job_id,
                    ticket,
                },
                &mut effects,
            ),
            Command::ListAvailableRepos { ticket } => {
                self.on_demand(now, Purpose::AvailableRepos { ticket }, &mut effects)
            }
        }
        self.advance(now, &mut effects);
        effects
    }

    /// Applies the result of a request. Unknown IDs are ignored.
    ///
    /// `quota` is the rate limit reported along with the result.
    pub fn handle_response(
        &mut self,
        now: DateTime<Utc>,
        id: RequestId,
        result: Result<Response, GitHubError>,
        quota: Option<RateLimitInfo>,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        if let Some(purpose) = self.in_flight.remove(&id) {
            if quota.is_some() {
                self.quota = quota;
            }
            self.apply(now, id, purpose, result, &mut effects);
        }
        self.advance(now, &mut effects);
        effects
    }

    /// Starts whatever is due.
    pub fn tick(&mut self, now: DateTime<Utc>) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.advance(now, &mut effects);
        effects
    }

    /// When [`Engine::tick`] next has something to do, apart from responses.
    pub fn next_wakeup(&self) -> Option<DateTime<Utc>> {
        let due = match &self.auth {
            Auth::Missing | Auth::Invalid => None,
            Auth::Verifying { due, .. } => *due,
            Auth::Valid { .. } => self
                .repos
                .iter()
                .filter_map(RepoState::next_due)
                .chain(self.discovery.as_ref().and_then(|poll| poll.due))
                .min(),
        };
        match (due, self.paused_until) {
            (Some(due), Some(paused)) => Some(due.max(paused)),
            (due, paused) => due.or(paused),
        }
    }

    /// Forgets everything that was learned with the previous token.
    fn start_over(&mut self, now: DateTime<Utc>, effects: &mut Vec<Effect>) {
        self.drop_requests(effects, GitHubError::Cancelled, |_| true);
        for repo in &mut self.repos {
            *repo = RepoState::new(repo.id.clone(), now);
        }
        self.paused_until = None;
        self.quota = None;
        if let Some(poll) = &mut self.discovery {
            *poll = DiscoveryPoll::new(poll.generation, now);
        }
    }

    fn refresh_all(&mut self, now: DateTime<Utc>) {
        if let Auth::Verifying { due: Some(due), .. } = &mut self.auth {
            *due = now;
        }
        for repo in &mut self.repos {
            repo.request_refresh(now);
        }
    }

    fn on_demand(&mut self, now: DateTime<Utc>, purpose: Purpose, effects: &mut Vec<Effect>) {
        if !matches!(self.auth, Auth::Valid { .. }) {
            purpose.fail_caller(GitHubError::Unauthorized, effects);
        } else if let Some(retry_at) = self.paused_until.filter(|until| *until > now) {
            purpose.fail_caller(GitHubError::RateLimited { retry_at }, effects);
        } else {
            let id = self.new_id();
            // The user is waiting for this one.
            self.queue.push_front((id, purpose));
        }
    }

    fn apply(
        &mut self,
        now: DateTime<Utc>,
        id: RequestId,
        purpose: Purpose,
        result: Result<Response, GitHubError>,
        effects: &mut Vec<Effect>,
    ) {
        match &result {
            Err(GitHubError::RateLimited { retry_at }) => {
                let retry_at = (*retry_at).max(now + MIN_RATE_LIMIT_PAUSE);
                let until = self.paused_until.map_or(retry_at, |at| at.max(retry_at));
                purpose.fail_caller(GitHubError::RateLimited { retry_at: until }, effects);
                if matches!(purpose, Purpose::OwnedRepos) {
                    if let Some(poll) = &mut self.discovery {
                        poll.error = Some(ErrorKind::RateLimited);
                    }
                }
                self.pause(until, effects);
                return;
            }
            Err(GitHubError::Unauthorized)
                if !matches!(
                    purpose,
                    Purpose::Log { .. } | Purpose::AvailableRepos { .. }
                ) =>
            {
                self.drop_requests(effects, GitHubError::Unauthorized, |_| true);
                for repo in &mut self.repos {
                    repo.interrupt(now, ErrorKind::Unauthorized);
                }
                self.auth = Auth::Invalid;
                return;
            }
            _ => {}
        }

        match purpose {
            Purpose::OwnedRepos => {
                let result = expect(result, |response| match response {
                    Response::OwnedRepos(repos) => Some(repos),
                    _ => None,
                });
                let low_quota = self.low_quota(now);
                if let Some(poll) = &mut self.discovery {
                    let error = result.as_ref().err();
                    poll.error = error.map(ErrorKind::from);
                    let delay = repo::list_delay(low_quota, error, &mut poll.backoff);
                    poll.due = Some(if std::mem::take(&mut poll.refresh_again) {
                        now
                    } else {
                        now + delay
                    });
                    if let Ok(repos) = result {
                        effects.push(Effect::Discovered(Discovery {
                            generation: poll.generation,
                            login: self.login(),
                            repos,
                        }));
                    }
                }
            }
            Purpose::AvailableRepos { ticket } => {
                let result = expect(result, |response| match response {
                    Response::AvailableRepos(repos) => Some(repos),
                    _ => None,
                });
                effects.push(Effect::DeliverRepos { ticket, result });
            }
            Purpose::User => self.apply_user(now, result),
            Purpose::Actions { repo } => {
                let result = expect(result, |response| match response {
                    Response::Actions(runs) => Some(runs),
                    _ => None,
                });
                let fresh = result.is_ok();
                if let Some(state) = self.repo_mut(&repo) {
                    state.set_actions(result);
                    if fresh {
                        self.enqueue_jobs(&repo, None);
                    }
                }
                self.arrived(&repo, id);
            }
            Purpose::Pulls { repo } => {
                let result = expect(result, |response| match response {
                    Response::Pulls(pulls) => Some(pulls),
                    _ => None,
                });
                let Some(state) = self.repo_mut(&repo) else {
                    return;
                };
                match result {
                    Ok(pulls) => {
                        state.set_pulls(pulls);
                        self.enqueue_runs(&repo, Scope::Full);
                    }
                    Err(error) => state.note_error(error),
                }
                self.arrived(&repo, id);
            }
            Purpose::Runs { repo, number, sha } => {
                let result = expect(result, |response| match response {
                    Response::Runs(runs) => Some(runs),
                    _ => None,
                });
                let Some(state) = self.repo_mut(&repo) else {
                    return;
                };
                match result {
                    Ok(runs) => {
                        state.set_runs(number, &sha, &runs);
                        self.enqueue_jobs(&repo, Some(DetailTarget::Pr(number)));
                    }
                    Err(error) => {
                        state.set_runs_error(number, &error);
                        state.note_error(error);
                    }
                }
                self.arrived(&repo, id);
            }
            Purpose::Jobs { repo, wanted } => {
                let result = expect(result, |response| match response {
                    Response::Jobs(jobs) => Some(jobs),
                    _ => None,
                });
                if let Some(state) = self.repo_mut(&repo) {
                    state.set_jobs(&wanted, result);
                }
                self.arrived(&repo, id);
            }
            Purpose::Log { ticket, .. } => {
                let result = expect(result, |response| match response {
                    Response::Log(log) => Some(log),
                    _ => None,
                });
                effects.push(Effect::DeliverLog { ticket, result });
            }
        }
    }

    fn apply_user(&mut self, now: DateTime<Utc>, result: Result<Response, GitHubError>) {
        let result = expect(result, |response| match response {
            Response::User(user) => Some(user),
            _ => None,
        });
        let Auth::Verifying { backoff, .. } = &self.auth else {
            return;
        };
        let backoff = *backoff;
        self.auth = match result {
            Ok(user) => Auth::Valid { login: user.login },
            Err(error) => Auth::Verifying {
                due: Some(now + backoff),
                backoff: (backoff * 2).min(MAX_USER_RETRY),
                error: Some((&error).into()),
            },
        };
    }

    /// Stops all polling until the rate limit is lifted.
    fn pause(&mut self, until: DateTime<Utc>, effects: &mut Vec<Effect>) {
        self.paused_until = Some(until);
        if let Some(poll) = &mut self.discovery {
            poll.due = Some(until);
            poll.refresh_again = false;
        }
        self.drop_requests(
            effects,
            GitHubError::RateLimited { retry_at: until },
            |_| true,
        );
        for repo in &mut self.repos {
            repo.interrupt(until, ErrorKind::RateLimited);
        }
        if let Auth::Verifying { due, error, .. } = &mut self.auth {
            *due = Some(until);
            *error = Some(ErrorKind::RateLimited);
        }
    }

    /// Drops matching requests, whether queued or in flight. Callers get `error`.
    fn drop_requests(
        &mut self,
        effects: &mut Vec<Effect>,
        error: GitHubError,
        matches: impl Fn(&Purpose) -> bool,
    ) {
        let mut dropped = Vec::new();
        let ids: Vec<_> = self
            .in_flight
            .iter()
            .filter(|(_, purpose)| matches(purpose))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            effects.push(Effect::Cancel(id));
            dropped.extend(self.in_flight.remove(&id));
        }
        for (id, purpose) in std::mem::take(&mut self.queue) {
            if matches(&purpose) {
                dropped.push(purpose);
            } else {
                self.queue.push_back((id, purpose));
            }
        }
        for purpose in dropped {
            purpose.fail_caller(error.clone(), effects);
        }
    }

    fn repo_mut(&mut self, id: &RepoId) -> Option<&mut RepoState> {
        self.repos.iter_mut().find(|repo| repo.id == *id)
    }

    fn arrived(&mut self, repo: &RepoId, id: RequestId) {
        if let Some(state) = self.repo_mut(repo) {
            state.arrived(id);
        }
    }

    fn new_id(&mut self) -> RequestId {
        self.last_id += 1;
        RequestId(self.last_id)
    }

    /// Queues a request that the repository's refresh has to wait for.
    fn enqueue(&mut self, repo: &RepoId, purpose: Purpose) {
        let id = self.new_id();
        if let Some(state) = self.repo_mut(repo) {
            state.wait_for(id);
            self.queue.push_back((id, purpose));
        }
    }

    fn enqueue_runs(&mut self, repo: &RepoId, scope: Scope) {
        let login = self.login();
        let filter = Filter {
            only_mine: self.only_mine,
            login: &login,
        };
        let Some(state) = self.repos.iter().find(|state| state.id == *repo) else {
            return;
        };
        for (number, sha) in state.runs_wanted(scope, &filter) {
            let repo = repo.clone();
            self.enqueue(&repo.clone(), Purpose::Runs { repo, number, sha });
        }
    }

    fn enqueue_jobs(&mut self, repo: &RepoId, target: Option<DetailTarget>) {
        let detail = self
            .detail
            .as_ref()
            .filter(|(id, _)| id == repo)
            .map(|(_, open)| *open);
        let Some(state) = self.repo_mut(repo) else {
            return;
        };
        for wanted in state.jobs_wanted(target, detail) {
            let same = |purpose: &Purpose| {
                matches!(purpose, Purpose::Jobs { repo: other, wanted: pending, .. }
                    if other == repo
                        && pending.run_id == wanted.run_id
                        && pending.attempt == wanted.attempt)
            };
            let pending = self.queue.iter().any(|(_, purpose)| same(purpose))
                || self.in_flight.values().any(same);
            if !pending {
                let repo = repo.clone();
                self.enqueue(&repo.clone(), Purpose::Jobs { repo, wanted });
            }
        }
    }

    fn login(&self) -> String {
        match &self.auth {
            Auth::Valid { login } => login.clone(),
            _ => String::new(),
        }
    }

    fn low_quota(&self, now: DateTime<Utc>) -> bool {
        self.quota.as_ref().is_some_and(|quota| {
            quota.reset.is_none_or(|reset| reset > now)
                && matches!((quota.limit, quota.remaining), (Some(limit), Some(remaining))
                    if remaining.saturating_mul(10) < limit)
        })
    }

    /// Finishes and starts refreshes, sends requests and publishes changes.
    fn advance(&mut self, now: DateTime<Utc>, effects: &mut Vec<Effect>) {
        if self.paused_until.is_some_and(|until| until <= now) {
            self.paused_until = None;
        }
        if self.paused_until.is_none() {
            self.start_due(now);
        }
        self.finish_rounds(now, effects);
        while self.in_flight.len() < MAX_IN_FLIGHT {
            let Some((id, purpose)) = self.queue.pop_front() else {
                break;
            };
            effects.push(Effect::Send(id, purpose.request()));
            self.in_flight.insert(id, purpose);
        }
        self.publish(effects);
    }

    fn start_due(&mut self, now: DateTime<Utc>) {
        if let Auth::Verifying { due, .. } = &mut self.auth {
            if due.is_some_and(|at| at <= now || at - now > MAX_USER_RETRY) {
                *due = None;
                let id = self.new_id();
                self.queue.push_back((id, Purpose::User));
            }
        }
        if !matches!(self.auth, Auth::Valid { .. }) {
            return;
        }
        if let Some(poll) = &mut self.discovery {
            if poll.due.is_some_and(|at| repo::is_due(now, at)) {
                poll.due = None;
                let id = self.new_id();
                self.queue.push_back((id, Purpose::OwnedRepos));
            }
        }
        let mut actions = Vec::new();
        for index in 0..self.repos.len() {
            let Some(scope) = self.repos[index].start_if_due(now) else {
                continue;
            };
            let repo = self.repos[index].id.clone();
            if scope == Scope::Full || self.repos[index].actions_active() {
                actions.push(repo.clone());
            }
            match scope {
                Scope::Full => self.enqueue(&repo.clone(), Purpose::Pulls { repo }),
                Scope::Active => self.enqueue_runs(&repo, scope),
            }
        }
        for repo in actions {
            self.enqueue(&repo.clone(), Purpose::Actions { repo });
        }
    }

    fn finish_rounds(&mut self, now: DateTime<Utc>, effects: &mut Vec<Effect>) {
        let login = self.login();
        let filter = Filter {
            only_mine: self.only_mine,
            login: &login,
        };
        let low_quota = self.low_quota(now);
        for repo in &mut self.repos {
            if repo.round_is_done() {
                let events = repo.finish_round(now, &filter, low_quota);
                effects.extend(events.into_iter().map(Effect::Notify));
            }
        }
    }

    fn publish(&mut self, effects: &mut Vec<Effect>) {
        let login = self.login();
        let filter = Filter {
            only_mine: self.only_mine,
            login: &login,
        };
        let repos: Vec<_> = self.repos.iter().map(|repo| repo.view(&filter)).collect();
        let statuses: Vec<_> = repos
            .iter()
            .flat_map(|repo| &repo.prs)
            .filter(|pr| pr.loaded)
            .map(|pr| pr.status)
            .collect();
        let next = Snapshot {
            revision: self.snapshot.revision,
            auth: match &self.auth {
                Auth::Missing => AuthView::Missing,
                Auth::Verifying { error, .. } => AuthView::Verifying { error: *error },
                Auth::Valid { login } => AuthView::Valid {
                    login: login.clone(),
                },
                Auth::Invalid => AuthView::Invalid,
            },
            only_mine: self.only_mine,
            auto_add_error: self.discovery.as_ref().and_then(|poll| poll.error),
            overall: overall_status(&statuses),
            rate_limited_until: self.paused_until,
            repos,
        };
        if next != self.snapshot {
            self.snapshot = Snapshot {
                revision: self.snapshot.revision + 1,
                ..next
            };
            effects.push(Effect::Publish(self.snapshot.clone()));
        }
    }
}

/// Unwraps the expected kind of response.
fn expect<T>(
    result: Result<Response, GitHubError>,
    pick: impl FnOnce(Response) -> Option<T>,
) -> Result<T, GitHubError> {
    pick(result?).ok_or(GitHubError::Decode)
}

#[cfg(test)]
mod tests;
