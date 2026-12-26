//! Serializable state for the user interface. Never contains the token.

use super::types::RepoId;
use crate::{job_status, run_status, step_status, GitHubError, Job, Status, WorkflowRun};
use chrono::{DateTime, Utc};
use serde::Serialize;

/// Everything the user interface needs to draw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Snapshot {
    /// Increases whenever any other field changes.
    pub revision: u64,
    /// Authentication state.
    pub auth: AuthView,
    /// Whether only the user's own pull requests are shown.
    pub only_mine: bool,
    /// Failure of the last automatic repository check.
    pub auto_add_error: Option<ErrorKind>,
    /// Highest-priority status of all shown pull requests.
    pub overall: Status,
    /// Polling is paused until this instant.
    pub rate_limited_until: Option<DateTime<Utc>>,
    /// Repositories in the order they were added.
    pub repos: Vec<RepoView>,
}

/// Authentication state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AuthView {
    /// No token is set.
    Missing,
    /// The token is being checked.
    Verifying {
        /// Why the last check did not finish.
        error: Option<ErrorKind>,
    },
    /// The token works.
    Valid {
        /// Login of the authenticated user.
        login: String,
    },
    /// GitHub rejected the token.
    Invalid,
}

/// Why data could not be refreshed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// The token was rejected.
    Unauthorized,
    /// The token lacks access.
    Forbidden,
    /// The repository does not exist or is hidden from the token.
    NotFound,
    /// Polling is paused by a rate limit.
    RateLimited,
    /// GitHub could not be reached.
    Network,
    /// GitHub returned an error.
    Server,
    /// GitHub returned something unexpected.
    Decode,
    /// The request could not be made.
    Internal,
}

impl From<&GitHubError> for ErrorKind {
    fn from(error: &GitHubError) -> Self {
        match error {
            GitHubError::Unauthorized => Self::Unauthorized,
            GitHubError::Forbidden => Self::Forbidden,
            GitHubError::NotFound | GitHubError::InvalidRepository => Self::NotFound,
            GitHubError::RateLimited { .. } => Self::RateLimited,
            GitHubError::Network => Self::Network,
            GitHubError::Server(_) => Self::Server,
            GitHubError::Decode => Self::Decode,
            GitHubError::InvalidBaseUrl | GitHubError::ClientBuild | GitHubError::Cancelled => {
                Self::Internal
            }
        }
    }
}

/// One watched repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepoView {
    /// Repository.
    pub repo: RepoId,
    /// Whether the pull request list was fetched at least once.
    pub loaded: bool,
    /// Why the shown data is out of date, if it is.
    pub error: Option<ErrorKind>,
    /// Latest runs across all events.
    pub actions: Vec<RunView>,
    /// Whether a run list has arrived.
    pub actions_loaded: bool,
    /// Last failure fetching the run list.
    pub actions_error: Option<ErrorKind>,
    /// Shown pull requests, most recently updated first.
    pub prs: Vec<PrView>,
}

/// One open pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PrView {
    /// Pull request number.
    pub number: u64,
    /// Title, to be rendered as plain text.
    pub title: String,
    /// Author login.
    pub author: String,
    /// Whether this is a draft.
    pub draft: bool,
    /// GitHub web URL.
    pub html_url: Option<String>,
    /// Head branch name.
    pub head_ref: Option<String>,
    /// Head commit SHA.
    pub head_sha: String,
    /// Creation time.
    pub created_at: Option<DateTime<Utc>>,
    /// Last update time.
    pub updated_at: Option<DateTime<Utc>>,
    /// Rolled-up CI status. Meaningless until `loaded`.
    pub status: Status,
    /// Whether runs of this head SHA were fetched at least once.
    pub loaded: bool,
    /// Why the runs are out of date, if they are.
    pub error: Option<ErrorKind>,
    /// Latest run of each workflow.
    pub runs: Vec<RunView>,
}

/// One workflow run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunView {
    /// Run ID.
    pub id: u64,
    /// Title supplied by GitHub.
    pub display_title: Option<String>,
    /// Branch on which the workflow ran.
    pub head_branch: Option<String>,
    /// Who triggered the run.
    pub actor: Option<String>,
    /// Sequence number within the workflow.
    pub run_number: Option<u64>,
    /// Workflow name.
    pub name: Option<String>,
    /// Triggering event.
    pub event: Option<String>,
    /// Attempt number.
    pub attempt: Option<u64>,
    /// Status.
    pub status: Status,
    /// GitHub web URL.
    pub html_url: Option<String>,
    /// Start time.
    pub started_at: Option<DateTime<Utc>>,
    /// End time, only for completed runs.
    pub completed_at: Option<DateTime<Utc>>,
    /// Jobs, once fetched.
    pub jobs: Option<Vec<JobView>>,
    /// Why the jobs are missing or out of date, if they are.
    pub jobs_error: Option<ErrorKind>,
}

/// One job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobView {
    /// Job ID.
    pub id: u64,
    /// Job name.
    pub name: Option<String>,
    /// Status.
    pub status: Status,
    /// Name of the runner that took the job.
    pub runner_name: Option<String>,
    /// GitHub web URL.
    pub html_url: Option<String>,
    /// Start time.
    pub started_at: Option<DateTime<Utc>>,
    /// End time.
    pub completed_at: Option<DateTime<Utc>>,
    /// Steps in execution order.
    pub steps: Vec<StepView>,
}

/// One step of a job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StepView {
    /// Position within the job.
    pub number: Option<u64>,
    /// Step name.
    pub name: Option<String>,
    /// Status.
    pub status: Status,
    /// Start time.
    pub started_at: Option<DateTime<Utc>>,
    /// End time.
    pub completed_at: Option<DateTime<Utc>>,
}

impl RunView {
    pub(super) fn new(
        run: &WorkflowRun,
        jobs: Option<&[Job]>,
        jobs_error: Option<ErrorKind>,
    ) -> Self {
        let completed = run.status.as_deref() == Some("completed");
        Self {
            id: run.id,
            run_number: run.run_number,
            display_title: run.display_title.clone(),
            head_branch: run.head_branch.clone(),
            actor: run.actor.as_ref().and_then(|actor| actor.login.clone()),
            name: run.name.clone(),
            event: run.event.clone(),
            attempt: run.run_attempt,
            status: run_status(run),
            html_url: run.html_url.clone(),
            started_at: run.run_started_at,
            completed_at: run.updated_at.filter(|_| completed),
            jobs: jobs.map(|jobs| jobs.iter().map(JobView::from).collect()),
            jobs_error,
        }
    }
}

impl From<&Job> for JobView {
    fn from(job: &Job) -> Self {
        Self {
            id: job.id,
            name: job.name.clone(),
            status: job_status(job),
            runner_name: job.runner_name.clone(),
            html_url: job.html_url.clone(),
            started_at: job.started_at,
            completed_at: job.completed_at,
            steps: job
                .steps
                .iter()
                .map(|step| StepView {
                    number: step.number,
                    name: step.name.clone(),
                    status: step_status(step),
                    started_at: step.started_at,
                    completed_at: step.completed_at,
                })
                .collect(),
        }
    }
}
