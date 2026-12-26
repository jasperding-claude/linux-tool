//! State and timing of one watched repository.

use super::snapshot::{ErrorKind, PrView, RepoView, RunView};
use super::types::{DetailTarget, Notification, RepoId, RequestId};
use crate::action_notifications::ActionNotifier;
use crate::{
    select_latest_runs, summarize_pr, GitHubError, Job, Notifier, PrObservation, PullRequest,
    Status, WorkflowRun,
};
use chrono::{DateTime, Duration, Utc};
use std::collections::{BTreeMap, BTreeSet};

const LIST_INTERVAL: Duration = Duration::seconds(60);
const ACTIVE_INTERVAL: Duration = Duration::seconds(10);
const DENIED_INTERVAL: Duration = Duration::minutes(5);
const FIRST_BACKOFF: Duration = Duration::seconds(10);
const MAX_BACKOFF: Duration = Duration::minutes(5);
const LOW_QUOTA_FACTOR: i32 = 5;
/// No poll is ever planned further ahead than this.
const MAX_INTERVAL: Duration = Duration::minutes(5);

/// Limits which pull requests are shown and polled.
pub(super) struct Filter<'a> {
    pub(super) only_mine: bool,
    pub(super) login: &'a str,
}

/// What a refresh covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    /// The pull request list and the runs of every visible pull request.
    Full,
    /// Only active pull requests and unfinished Actions runs.
    Active,
}

/// A refresh in progress.
#[derive(Debug)]
pub(super) struct Round {
    scope: Scope,
    waiting: BTreeSet<RequestId>,
    listed: bool,
    actions_fresh: bool,
    requested: BTreeSet<RunKey>,
    fresh: BTreeSet<u64>,
    error: Option<GitHubError>,
}

type RunKey = (u64, Option<u64>);

fn key(run: &WorkflowRun) -> RunKey {
    (run.id, run.run_attempt)
}

fn completed(run: &WorkflowRun) -> bool {
    run.status.as_deref() == Some("completed")
}

#[derive(Debug, Default)]
struct JobState {
    jobs: Option<Vec<Job>>,
    /// The jobs were fetched after the run had completed.
    jobs_final: bool,
    jobs_error: Option<ErrorKind>,
}

#[derive(Debug)]
struct PrState {
    pr: PullRequest,
    status: Status,
    loaded: bool,
    error: Option<ErrorKind>,
    runs: Vec<WorkflowRun>,
}

impl PrState {
    fn author(&self) -> &str {
        self.pr.user.as_ref().map_or("", |user| &user.login)
    }

    fn visible(&self, filter: &Filter<'_>) -> bool {
        !filter.only_mine || self.author().eq_ignore_ascii_case(filter.login)
    }
}

/// A run whose jobs should be fetched, and whether that result is final.
pub(super) struct JobsWanted {
    pub(super) run_id: u64,
    pub(super) attempt: Option<u64>,
    pub(super) is_final: bool,
}

#[derive(Debug)]
pub(super) struct RepoState {
    pub(super) id: RepoId,
    prs: Vec<PrState>,
    actions: Vec<WorkflowRun>,
    actions_loaded: bool,
    actions_error: Option<ErrorKind>,
    action_notifier: ActionNotifier,
    // Both lists may reference the same attempt, in either response order.
    jobs: BTreeMap<RunKey, JobState>,
    loaded: bool,
    error: Option<ErrorKind>,
    notifier: Notifier,
    round: Option<Round>,
    refresh_again: bool,
    next_list: DateTime<Utc>,
    next_active: Option<DateTime<Utc>>,
    backoff: Option<Duration>,
}

impl RepoState {
    pub(super) fn new(id: RepoId, now: DateTime<Utc>) -> Self {
        Self {
            id,
            prs: Vec::new(),
            actions: Vec::new(),
            actions_loaded: false,
            actions_error: None,
            action_notifier: ActionNotifier::default(),
            jobs: BTreeMap::new(),
            loaded: false,
            error: None,
            notifier: Notifier::new(),
            round: None,
            refresh_again: false,
            next_list: now,
            next_active: None,
            backoff: None,
        }
    }

    /// Asks for a full refresh now, or right after the one in progress.
    pub(super) fn request_refresh(&mut self, now: DateTime<Utc>) {
        if self.round.is_some() {
            self.refresh_again = true;
        } else {
            self.next_list = now;
        }
    }

    /// Drops the refresh in progress and plans a full one at `at`.
    pub(super) fn interrupt(&mut self, at: DateTime<Utc>, error: ErrorKind) {
        self.round = None;
        self.refresh_again = false;
        self.next_list = at;
        self.next_active = None;
        self.error = Some(error);
    }

    /// When the next refresh is due, unless one is in progress.
    pub(super) fn next_due(&self) -> Option<DateTime<Utc>> {
        if self.round.is_some() {
            return None;
        }
        Some(
            self.next_active
                .map_or(self.next_list, |at| at.min(self.next_list)),
        )
    }

    /// Starts a refresh if one is due and says what it covers.
    pub(super) fn start_if_due(&mut self, now: DateTime<Utc>) -> Option<Scope> {
        if self.round.is_some() {
            return None;
        }
        let due = |at| is_due(now, at);
        let scope = if due(self.next_list) {
            Scope::Full
        } else if self.next_active.is_some_and(due) {
            Scope::Active
        } else {
            return None;
        };
        self.round = Some(Round {
            scope,
            waiting: BTreeSet::new(),
            listed: false,
            actions_fresh: false,
            requested: BTreeSet::new(),
            fresh: BTreeSet::new(),
            error: None,
        });
        Some(scope)
    }

    /// Makes the refresh in progress wait for a request.
    pub(super) fn wait_for(&mut self, id: RequestId) {
        if let Some(round) = &mut self.round {
            round.waiting.insert(id);
        }
    }

    pub(super) fn arrived(&mut self, id: RequestId) {
        if let Some(round) = &mut self.round {
            round.waiting.remove(&id);
        }
    }

    pub(super) fn round_is_done(&self) -> bool {
        self.round
            .as_ref()
            .is_some_and(|round| round.waiting.is_empty())
    }

    /// Head commits whose runs belong in a refresh of this scope.
    pub(super) fn runs_wanted(&self, scope: Scope, filter: &Filter<'_>) -> Vec<(u64, String)> {
        self.prs
            .iter()
            .filter(|pr| pr.visible(filter))
            .filter(|pr| scope == Scope::Full || (self.error.is_none() && self.is_active(pr)))
            .map(|pr| (pr.pr.number, pr.pr.head.sha.clone()))
            .collect()
    }

    fn is_active(&self, pr: &PrState) -> bool {
        matches!(
            pr.status,
            Status::Running | Status::Queued | Status::NeedsAttention
        ) || self.notifier.needs_confirmation(pr.pr.number)
    }

    pub(super) fn actions_active(&self) -> bool {
        self.actions_error.is_none() && self.actions.iter().any(|run| !completed(run))
    }

    pub(super) fn set_actions(&mut self, result: Result<Vec<WorkflowRun>, GitHubError>) {
        match result {
            Ok(runs) => {
                self.actions = runs;
                self.actions_loaded = true;
                self.actions_error = None;
                if let Some(round) = &mut self.round {
                    round.actions_fresh = true;
                }
            }
            Err(error) => self.actions_error = Some((&error).into()),
        }
    }

    /// A missing target selects the whole Actions list.
    pub(super) fn jobs_wanted(
        &mut self,
        target: Option<DetailTarget>,
        detail: Option<DetailTarget>,
    ) -> Vec<JobsWanted> {
        let runs = match target {
            Some(DetailTarget::Pr(number)) => {
                let Some(pr) = self.prs.iter().find(|pr| pr.pr.number == number) else {
                    return vec![];
                };
                &pr.runs
            }
            _ => &self.actions,
        };
        let mut wanted = Vec::new();
        for run in runs {
            let action = DetailTarget::Action(run.id);
            if matches!(target, Some(DetailTarget::Action(_))) && target != Some(action) {
                continue;
            }
            let open = detail == Some(target.unwrap_or(action));
            let cached = self.jobs.get(&key(run));
            // Opening a detail between polls can use the live jobs already on screen.
            if !completed(run) && self.round.is_none() && cached.is_some_and(|j| j.jobs.is_some()) {
                continue;
            }
            if completed(run)
                && (cached.is_some_and(|j| j.jobs_final)
                    || (!open && !cached.is_some_and(|j| j.jobs.is_some())))
            {
                continue;
            }
            // A fast job response can arrive before the second list in this round.
            if self
                .round
                .as_mut()
                .is_some_and(|round| !round.requested.insert(key(run)))
            {
                continue;
            }
            wanted.push(JobsWanted {
                run_id: run.id,
                attempt: run.run_attempt,
                is_final: completed(run),
            });
        }
        wanted
    }

    pub(super) fn set_pulls(&mut self, pulls: Vec<PullRequest>) {
        let mut old = std::mem::take(&mut self.prs);
        self.prs = pulls
            .into_iter()
            .map(|pr| {
                let known = old
                    .iter()
                    .position(|old| old.pr.number == pr.number && old.pr.head.sha == pr.head.sha)
                    .map(|index| old.swap_remove(index));
                match known {
                    Some(known) => PrState { pr, ..known },
                    None => PrState {
                        pr,
                        status: Status::NoChecks,
                        loaded: false,
                        error: None,
                        runs: Vec::new(),
                    },
                }
            })
            .collect();
        self.loaded = true;
        if let Some(round) = &mut self.round {
            round.listed = true;
        }
    }

    pub(super) fn set_runs(&mut self, number: u64, sha: &str, runs: &[WorkflowRun]) {
        let Some(pr) = self
            .prs
            .iter_mut()
            .find(|pr| pr.pr.number == number && pr.pr.head.sha == sha)
        else {
            return;
        };
        pr.runs = select_latest_runs(runs);
        pr.status = summarize_pr(runs);
        pr.loaded = true;
        pr.error = None;
        if let Some(round) = &mut self.round {
            round.fresh.insert(number);
        }
    }

    pub(super) fn set_runs_error(&mut self, number: u64, error: &GitHubError) {
        if let Some(pr) = self.prs.iter_mut().find(|pr| pr.pr.number == number) {
            pr.error = Some(error.into());
        }
    }

    pub(super) fn set_jobs(&mut self, wanted: &JobsWanted, result: Result<Vec<Job>, GitHubError>) {
        let id = (wanted.run_id, wanted.attempt);
        let state = self.jobs.entry(id).or_default();
        match result {
            Ok(jobs) => {
                state.jobs = Some(jobs);
                state.jobs_final = wanted.is_final;
                state.jobs_error = None;
            }
            Err(error) => {
                state.jobs_error = Some((&error).into());
                if error != GitHubError::NotFound
                    && self
                        .prs
                        .iter()
                        .flat_map(|pr| &pr.runs)
                        .any(|run| key(run) == id)
                {
                    self.note_error(error);
                }
            }
        }
    }

    fn run_view(&self, run: &WorkflowRun) -> RunView {
        let jobs = self.jobs.get(&key(run));
        RunView::new(
            run,
            jobs.and_then(|j| j.jobs.as_deref()),
            jobs.and_then(|j| j.jobs_error),
        )
    }

    /// Remembers why the refresh in progress is incomplete.
    pub(super) fn note_error(&mut self, error: GitHubError) {
        if let Some(round) = &mut self.round {
            // Missing access will not fix itself, so it wins over retries.
            if round.error.is_none() || is_denied(&error) {
                round.error = Some(error);
            }
        }
    }

    /// Ends the refresh in progress, plans the next one and returns what to announce.
    pub(super) fn finish_round(
        &mut self,
        now: DateTime<Utc>,
        filter: &Filter<'_>,
        low_quota: bool,
    ) -> Vec<Notification> {
        let Some(round) = self.round.take() else {
            return Vec::new();
        };
        let current: BTreeSet<_> = self
            .actions
            .iter()
            .chain(self.prs.iter().flat_map(|pr| &pr.runs))
            .map(key)
            .collect();
        self.jobs.retain(|id, _| current.contains(id));
        let mut events = Vec::new();
        let heads_known = round.listed || (round.scope == Scope::Active && self.error.is_none());
        if heads_known {
            let observations: Vec<_> = self
                .prs
                .iter()
                .map(|pr| PrObservation {
                    number: pr.pr.number,
                    title: pr.pr.title.clone(),
                    author: pr.author().to_owned(),
                    head_sha: pr.pr.head.sha.clone(),
                    status: pr.status,
                    runs: pr
                        .runs
                        .iter()
                        .map(|run| (run.id, run.run_attempt.unwrap_or(0)))
                        .collect(),
                    fresh: round.fresh.contains(&pr.pr.number),
                    visible: pr.visible(filter),
                })
                .collect();
            events.extend(
                self.notifier
                    .observe(&observations)
                    .into_iter()
                    .map(|event| Notification::Pr {
                        repo: self.id.clone(),
                        event,
                    }),
            );
        }
        if round.actions_fresh {
            let heads =
                heads_known.then(|| self.prs.iter().map(|pr| pr.pr.head.sha.as_str()).collect());
            events.extend(
                self.action_notifier
                    .observe(&self.id, &self.actions, heads.as_ref()),
            );
        }

        // An Actions-only round during PR backoff cannot clear or postpone the PR retry.
        if round.scope == Scope::Full || self.error.is_none() {
            self.error = round.error.as_ref().map(ErrorKind::from);
            let delay = list_delay(low_quota, round.error.as_ref(), &mut self.backoff);
            if round.scope == Scope::Full || round.error.is_some() {
                self.next_list = now + delay;
            }
        }
        let active = self.actions_active()
            || (self.error.is_none()
                && self
                    .prs
                    .iter()
                    .any(|pr| pr.visible(filter) && self.is_active(pr)));
        self.next_active = active.then(|| now + ACTIVE_INTERVAL * quota_factor(low_quota));
        if std::mem::take(&mut self.refresh_again) {
            self.next_list = now;
        }
        events
    }

    pub(super) fn view(&self, filter: &Filter<'_>) -> RepoView {
        let mut prs: Vec<_> = self
            .prs
            .iter()
            .filter(|pr| pr.visible(filter))
            .map(|pr| PrView {
                number: pr.pr.number,
                title: pr.pr.title.clone(),
                author: pr.author().to_owned(),
                draft: pr.pr.draft,
                html_url: pr.pr.html_url.clone(),
                head_ref: pr.pr.head.ref_.clone(),
                head_sha: pr.pr.head.sha.clone(),
                created_at: pr.pr.created_at,
                updated_at: pr.pr.updated_at,
                status: pr.status,
                loaded: pr.loaded,
                error: pr.error,
                runs: pr.runs.iter().map(|run| self.run_view(run)).collect(),
            })
            .collect();
        prs.sort_by_key(|pr| std::cmp::Reverse((pr.updated_at, pr.number)));
        RepoView {
            repo: self.id.clone(),
            actions: self.actions.iter().map(|run| self.run_view(run)).collect(),
            actions_loaded: self.actions_loaded,
            actions_error: self.actions_error,
            loaded: self.loaded,
            error: self.error,
            prs,
        }
    }
}

fn is_denied(error: &GitHubError) -> bool {
    matches!(
        error,
        GitHubError::Forbidden | GitHubError::NotFound | GitHubError::InvalidRepository
    )
}

pub(super) fn is_due(now: DateTime<Utc>, at: DateTime<Utc>) -> bool {
    // A plan too far ahead means that the clock was set back.
    at <= now || at - now > MAX_INTERVAL
}

fn quota_factor(low_quota: bool) -> i32 {
    if low_quota {
        LOW_QUOTA_FACTOR
    } else {
        1
    }
}

pub(super) fn list_delay(
    low_quota: bool,
    error: Option<&GitHubError>,
    backoff: &mut Option<Duration>,
) -> Duration {
    let previous = backoff.take();
    match error {
        None => LIST_INTERVAL * quota_factor(low_quota),
        Some(error) if is_denied(error) => DENIED_INTERVAL,
        Some(_) => {
            let delay = previous.map_or(FIRST_BACKOFF, |last| (last * 2).min(MAX_BACKOFF));
            *backoff = Some(delay);
            delay
        }
    }
}
