//! State and timing of one watched repository.

use super::snapshot::{ErrorKind, PrView, RepoView, RunView};
use super::types::{RepoId, RequestId};
use crate::{
    select_latest_runs, summarize_pr, GitHubError, Job, Notifier, PrObservation, PullRequest,
    Status, WorkflowRun,
};
use chrono::{DateTime, Duration, Utc};
use std::collections::BTreeSet;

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
    /// Only pull requests whose CI is still moving.
    Active,
}

/// A refresh in progress.
#[derive(Debug)]
pub(super) struct Round {
    scope: Scope,
    waiting: BTreeSet<RequestId>,
    listed: bool,
    fresh: BTreeSet<u64>,
    error: Option<GitHubError>,
}

#[derive(Debug)]
struct RunState {
    run: WorkflowRun,
    jobs: Option<Vec<Job>>,
    /// The jobs were fetched after the run had completed.
    jobs_final: bool,
    jobs_error: Option<ErrorKind>,
}

impl RunState {
    fn completed(&self) -> bool {
        self.run.status.as_deref() == Some("completed")
    }
}

#[derive(Debug)]
struct PrState {
    pr: PullRequest,
    status: Status,
    loaded: bool,
    error: Option<ErrorKind>,
    runs: Vec<RunState>,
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
            .filter(|pr| scope == Scope::Full || self.is_active(pr))
            .map(|pr| (pr.pr.number, pr.pr.head.sha.clone()))
            .collect()
    }

    fn is_active(&self, pr: &PrState) -> bool {
        matches!(
            pr.status,
            Status::Running | Status::Queued | Status::NeedsAttention
        ) || self.notifier.needs_confirmation(pr.pr.number)
    }

    /// Runs of a pull request whose jobs should be fetched now.
    pub(super) fn jobs_wanted(&self, number: u64, detail_open: bool) -> Vec<JobsWanted> {
        let Some(pr) = self.prs.iter().find(|pr| pr.pr.number == number) else {
            return Vec::new();
        };
        pr.runs
            .iter()
            .filter(|run| {
                !run.completed() || (!run.jobs_final && (detail_open || run.jobs.is_some()))
            })
            .map(|run| JobsWanted {
                run_id: run.run.id,
                attempt: run.run.run_attempt,
                is_final: run.completed(),
            })
            .collect()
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
        let mut old = std::mem::take(&mut pr.runs);
        pr.runs = select_latest_runs(runs)
            .into_iter()
            .map(|run| {
                let known = old
                    .iter()
                    .position(|old| old.run.id == run.id && old.run.run_attempt == run.run_attempt)
                    .map(|index| old.swap_remove(index));
                match known {
                    Some(known) => RunState { run, ..known },
                    None => RunState {
                        run,
                        jobs: None,
                        jobs_final: false,
                        jobs_error: None,
                    },
                }
            })
            .collect();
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

    pub(super) fn set_jobs(
        &mut self,
        number: u64,
        wanted: &JobsWanted,
        result: Result<Vec<Job>, &GitHubError>,
    ) {
        let run = self
            .prs
            .iter_mut()
            .find(|pr| pr.pr.number == number)
            .and_then(|pr| {
                pr.runs.iter_mut().find(|run| {
                    run.run.id == wanted.run_id && run.run.run_attempt == wanted.attempt
                })
            });
        let Some(run) = run else { return };
        match result {
            Ok(jobs) => {
                run.jobs = Some(jobs);
                run.jobs_final = wanted.is_final;
                run.jobs_error = None;
            }
            Err(error) => run.jobs_error = Some(error.into()),
        }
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
    ) -> Vec<crate::NotificationEvent> {
        let Some(round) = self.round.take() else {
            return Vec::new();
        };
        let events = if round.listed || round.scope == Scope::Active {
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
                        .map(|run| (run.run.id, run.run.run_attempt.unwrap_or(0)))
                        .collect(),
                    fresh: round.fresh.contains(&pr.pr.number),
                    visible: pr.visible(filter),
                })
                .collect();
            self.notifier.observe(&observations)
        } else {
            Vec::new()
        };

        self.error = round.error.as_ref().map(ErrorKind::from);
        let delay = list_delay(low_quota, round.error.as_ref(), &mut self.backoff);
        if round.scope == Scope::Full || round.error.is_some() {
            self.next_list = now + delay;
        }
        let active = round.error.is_none()
            && self
                .prs
                .iter()
                .any(|pr| pr.visible(filter) && self.is_active(pr));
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
                runs: pr
                    .runs
                    .iter()
                    .map(|run| RunView::new(&run.run, run.jobs.as_deref(), run.jobs_error))
                    .collect(),
            })
            .collect();
        prs.sort_by_key(|pr| std::cmp::Reverse((pr.updated_at, pr.number)));
        RepoView {
            repo: self.id.clone(),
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
