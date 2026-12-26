//! Inputs and outputs of the monitoring engine.

use super::snapshot::Snapshot;
use crate::{GitHubError, Job, NotificationEvent, PullRequest, User, WorkflowRun};
use serde::{Deserialize, Serialize};
use std::fmt;

/// A GitHub token whose value never appears in debug output.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    /// Wraps a token value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Returns the secret value, for sending to GitHub only.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Token(redacted)")
    }
}

/// A repository. Names are compared without regard to ASCII case.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoId {
    /// Owner login.
    pub owner: String,
    /// Repository name.
    pub name: String,
}

impl RepoId {
    /// Creates a repository ID.
    pub fn new(owner: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            owner: owner.into(),
            name: name.into(),
        }
    }
}

impl PartialEq for RepoId {
    fn eq(&self, other: &Self) -> bool {
        self.owner.eq_ignore_ascii_case(&other.owner) && self.name.eq_ignore_ascii_case(&other.name)
    }
}

impl Eq for RepoId {}

/// A repository offered for monitoring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AvailableRepo {
    /// GitHub owner and name.
    pub repo: RepoId,
    /// Whether the repository is private.
    pub private: bool,
}

/// The most recently pushed repositories visible to the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct AvailableRepos {
    /// Active repositories in GitHub order.
    pub repos: Vec<AvailableRepo>,
    /// GitHub offered another page beyond the limit.
    pub truncated: bool,
}

/// Destination for both job links and detail requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetailTarget {
    /// Pull request number.
    Pr(u64),
    /// Workflow run ID.
    Action(u64),
}

/// An instruction from the user interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Enables discovery for this settings generation, or disables it.
    SetAutoAdd(Option<u64>),
    /// Uses a new token and starts over.
    SetToken(Token),
    /// Forgets the token and stops polling.
    ClearToken,
    /// Starts watching a repository.
    AddRepo(RepoId),
    /// Stops watching a repository.
    RemoveRepo(RepoId),
    /// Shows only pull requests written by the authenticated user.
    SetOnlyMine(bool),
    /// Refreshes every repository now, unless rate limited.
    Refresh,
    /// Keeps jobs loaded for one detail view. Replaces the previous one.
    OpenDetail {
        /// Repository containing the target.
        repo: RepoId,
        /// Selected detail.
        target: DetailTarget,
    },
    /// Stops loading jobs for the open detail.
    CloseDetail,
    /// Lists repositories for the picker.
    ListAvailableRepos {
        /// Returned with the matching reply.
        ticket: u64,
    },
    /// Downloads the log of a completed job.
    FetchLog {
        /// Repository of the job.
        repo: RepoId,
        /// Job ID.
        job_id: u64,
        /// Returned with the matching [`Effect::DeliverLog`].
        ticket: u64,
    },
}

/// Identifies one request for its whole life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RequestId(pub u64);

/// A read from GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Recently created repositories owned by the user.
    OwnedRepos,
    /// Repositories visible to the user.
    AvailableRepos,
    /// The authenticated user.
    User,
    /// Open pull requests.
    Pulls {
        /// Repository to read.
        repo: RepoId,
    },
    /// Latest runs of a repository.
    Actions {
        /// Repository to read.
        repo: RepoId,
    },
    /// Workflow runs of a commit.
    Runs {
        /// Repository to read.
        repo: RepoId,
        /// Head commit SHA.
        sha: String,
    },
    /// Jobs of a workflow run.
    Jobs {
        /// Repository to read.
        repo: RepoId,
        /// Workflow run ID.
        run_id: u64,
    },
    /// The log of a job.
    Log {
        /// Repository to read.
        repo: RepoId,
        /// Job ID.
        job_id: u64,
    },
}

/// The end of a job's log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobLog {
    /// Log text, treated as plain text.
    pub text: String,
    /// Whether the beginning was cut off.
    pub truncated: bool,
}

/// A successful answer to a [`Request`] of the same name.
#[derive(Debug, Clone)]
pub enum Response {
    /// Recently created repositories owned by the user.
    OwnedRepos(Vec<crate::OwnedRepo>),
    /// Repositories visible to the user.
    AvailableRepos(AvailableRepos),
    /// The authenticated user.
    User(User),
    /// Open pull requests.
    Pulls(Vec<PullRequest>),
    /// Workflow runs of a commit.
    Runs(Vec<WorkflowRun>),
    /// Latest runs of a repository.
    Actions(Vec<WorkflowRun>),
    /// Jobs of a workflow run.
    Jobs(Vec<Job>),
    /// The log of a job.
    Log(JobLog),
}

/// A notification together with the repository it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Notification {
    /// A pull request changed.
    Pr {
        /// Owning repository.
        repo: RepoId,
        /// Change to announce.
        event: NotificationEvent,
    },
    /// A workflow outside a PR completed.
    Action {
        /// Owning repository.
        repo: RepoId,
        /// Whether the workflow succeeded.
        passed: bool,
        /// Workflow, branch and title as plain text.
        body: String,
    },
}

/// One successful discovery check for the application to persist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovery {
    /// Identifies the token and switch state at the time of the check.
    pub generation: u64,
    /// Authenticated account.
    pub login: String,
    /// First page of owned repositories.
    pub repos: Vec<crate::OwnedRepo>,
}

/// Something the driver must do on behalf of the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Pass a successful check to the application.
    Discovered(Discovery),
    /// Use this token for later requests, or none at all.
    UseToken(Option<Token>),
    /// Send a request and report its result under the same ID.
    Send(RequestId, Request),
    /// Abort a request. Its result would be ignored.
    Cancel(RequestId),
    /// Show a notification.
    Notify(Notification),
    /// Publish new state.
    Publish(Snapshot),
    /// Answer a repository list request.
    DeliverRepos {
        /// Ticket of the command.
        ticket: u64,
        /// Repositories or the reason they are unavailable.
        result: Result<AvailableRepos, GitHubError>,
    },
    /// Answer a [`Command::FetchLog`].
    DeliverLog {
        /// Ticket of the command.
        ticket: u64,
        /// The log or the reason it is unavailable.
        result: Result<JobLog, GitHubError>,
    },
}
