use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// The authenticated GitHub user.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct User {
    /// Login name.
    pub login: String,
}

/// A pull request.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PullRequest {
    /// Pull request number.
    pub number: u64,
    /// Title rendered as plain text by callers.
    pub title: String,
    /// Whether the pull request is a draft.
    #[serde(default)]
    pub draft: bool,
    /// Creation time in UTC.
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
    /// Last update time in UTC.
    #[serde(default)]
    pub updated_at: Option<DateTime<Utc>>,
    /// GitHub web URL.
    #[serde(default)]
    pub html_url: Option<String>,
    /// Head branch and commit.
    pub head: Branch,
    /// Author.
    #[serde(default)]
    pub user: Option<User>,
}

/// A pull request head branch.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Branch {
    /// Commit SHA.
    pub sha: String,
    /// Branch name.
    #[serde(rename = "ref", default)]
    pub ref_: Option<String>,
}

/// Optional identity attached to a workflow run.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Actor {
    /// Login, when available.
    pub login: Option<String>,
}

/// A GitHub Actions workflow run.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WorkflowRun {
    /// Run ID.
    pub id: u64,
    /// Title supplied by GitHub.
    pub display_title: Option<String>,
    /// Branch on which the workflow ran.
    pub head_branch: Option<String>,
    /// Who triggered the run.
    pub actor: Option<Actor>,
    /// Workflow display name.
    #[serde(default)]
    pub name: Option<String>,
    /// Workflow ID.
    pub workflow_id: Option<u64>,
    /// Run number.
    pub run_number: Option<u64>,
    /// Attempt number.
    pub run_attempt: Option<u64>,
    /// Triggering event.
    pub event: Option<String>,
    /// Current status.
    pub status: Option<String>,
    /// Completion conclusion.
    pub conclusion: Option<String>,
    /// Head commit SHA.
    pub head_sha: Option<String>,
    /// GitHub web URL.
    #[serde(default)]
    pub html_url: Option<String>,
    /// Creation time in UTC.
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
    /// Start time in UTC.
    #[serde(default)]
    pub run_started_at: Option<DateTime<Utc>>,
    /// Last update time in UTC.
    #[serde(default)]
    pub updated_at: Option<DateTime<Utc>>,
}

/// A job belonging to a workflow run.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Job {
    /// Job ID.
    pub id: u64,
    /// Parent run ID.
    #[serde(default)]
    pub run_id: Option<u64>,
    /// Job name.
    pub name: Option<String>,
    /// Current status.
    pub status: Option<String>,
    /// Completion conclusion.
    pub conclusion: Option<String>,
    /// Start time in UTC.
    pub started_at: Option<DateTime<Utc>>,
    /// Completion time in UTC.
    pub completed_at: Option<DateTime<Utc>>,
    /// GitHub web URL.
    #[serde(default)]
    pub html_url: Option<String>,
    /// Self-hosted runner name.
    pub runner_name: Option<String>,
    /// Steps in execution order.
    #[serde(default)]
    pub steps: Vec<Step>,
}

/// A step within a job.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Step {
    /// Step name.
    pub name: Option<String>,
    /// Current status.
    pub status: Option<String>,
    /// Completion conclusion.
    pub conclusion: Option<String>,
    /// Step number.
    pub number: Option<u64>,
    /// Start time in UTC.
    pub started_at: Option<DateTime<Utc>>,
    /// Completion time in UTC.
    pub completed_at: Option<DateTime<Utc>>,
}
