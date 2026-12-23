//! Pure status classification and aggregation for workflow runs, jobs, and steps.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

use crate::{Job, Step, WorkflowRun};

/// A normalized state shown by the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// No checks have been found.
    NoChecks,
    /// At least one check failed.
    Failed,
    /// A check requires attention before it can proceed.
    NeedsAttention,
    /// A check is currently running.
    Running,
    /// A check is waiting in the queue.
    Queued,
    /// A check was cancelled or became stale.
    Cancelled,
    /// All checks completed successfully or were skipped.
    Passed,
    /// The check state is not recognized.
    Unknown,
}

/// Select the latest run for each `(workflow_id, event)` group.
///
/// Runs without a workflow ID are deliberately never grouped. Missing run and
/// attempt numbers sort before every present number. The returned list is
/// sorted by its grouping key and selected run ID, so its order does not depend
/// on the order of `runs`.
pub fn select_latest_runs(runs: &[WorkflowRun]) -> Vec<WorkflowRun> {
    let mut selected: Vec<WorkflowRun> = Vec::new();

    for run in runs {
        let Some(workflow_id) = run.workflow_id else {
            selected.push(run.clone());
            continue;
        };

        if let Some(existing) = selected.iter_mut().find(|candidate| {
            candidate.workflow_id == Some(workflow_id) && candidate.event == run.event
        }) {
            if is_newer(run, existing) {
                *existing = run.clone();
            }
        } else {
            selected.push(run.clone());
        }
    }

    selected.sort_by(compare_runs);
    selected
}

fn is_newer(candidate: &WorkflowRun, current: &WorkflowRun) -> bool {
    candidate
        .run_number
        .cmp(&current.run_number)
        .then_with(|| candidate.run_attempt.cmp(&current.run_attempt))
        .then_with(|| candidate.id.cmp(&current.id))
        .then_with(|| compare_runs(candidate, current))
        .is_gt()
}

fn compare_runs(left: &WorkflowRun, right: &WorkflowRun) -> Ordering {
    left.workflow_id
        .cmp(&right.workflow_id)
        .then_with(|| left.event.cmp(&right.event))
        .then_with(|| left.run_number.cmp(&right.run_number))
        .then_with(|| left.run_attempt.cmp(&right.run_attempt))
        .then_with(|| left.id.cmp(&right.id))
        .then_with(|| left.name.cmp(&right.name))
        .then_with(|| left.status.cmp(&right.status))
        .then_with(|| left.conclusion.cmp(&right.conclusion))
        .then_with(|| left.head_sha.cmp(&right.head_sha))
        .then_with(|| left.html_url.cmp(&right.html_url))
        .then_with(|| left.created_at.cmp(&right.created_at))
        .then_with(|| left.run_started_at.cmp(&right.run_started_at))
        .then_with(|| left.updated_at.cmp(&right.updated_at))
}

/// Classify a single status/conclusion pair according to the P1-03 rules.
pub fn classify_status(status: Option<&str>, conclusion: Option<&str>) -> Status {
    if status == Some("completed") {
        return match conclusion {
            Some("failure" | "timed_out" | "startup_failure") => Status::Failed,
            Some("action_required") => Status::NeedsAttention,
            Some("cancelled" | "stale") => Status::Cancelled,
            Some("success" | "neutral" | "skipped") => Status::Passed,
            _ => Status::Unknown,
        };
    }

    match status {
        Some("waiting") => Status::NeedsAttention,
        Some("in_progress") => Status::Running,
        Some("queued" | "pending" | "requested") => Status::Queued,
        _ => Status::Unknown,
    }
}

/// Classify one workflow run.
pub fn run_status(run: &WorkflowRun) -> Status {
    classify_status(run.status.as_deref(), run.conclusion.as_deref())
}

/// Classify one job.
pub fn job_status(job: &Job) -> Status {
    classify_status(job.status.as_deref(), job.conclusion.as_deref())
}

/// Classify one step.
pub fn step_status(step: &Step) -> Status {
    classify_status(step.status.as_deref(), step.conclusion.as_deref())
}

/// Summarize the selected runs belonging to a pull request.
pub fn summarize_pr(runs: &[WorkflowRun]) -> Status {
    let runs = select_latest_runs(runs);
    if runs.is_empty() {
        return Status::NoChecks;
    }

    let statuses: Vec<Status> = runs.iter().map(run_status).collect();
    if statuses.contains(&Status::Failed) {
        Status::Failed
    } else if statuses.contains(&Status::NeedsAttention) {
        Status::NeedsAttention
    } else if statuses.contains(&Status::Running) {
        Status::Running
    } else if statuses.contains(&Status::Queued) {
        Status::Queued
    } else if statuses.contains(&Status::Cancelled) {
        Status::Cancelled
    } else if statuses.iter().all(|status| *status == Status::Passed) {
        Status::Passed
    } else {
        Status::Unknown
    }
}

/// Return the highest-priority status among visible pull requests.
pub fn overall_status(statuses: &[Status]) -> Status {
    [
        Status::Failed,
        Status::NeedsAttention,
        Status::Running,
        Status::Queued,
        Status::Unknown,
        Status::Cancelled,
        Status::Passed,
        Status::NoChecks,
    ]
    .into_iter()
    .find(|candidate| statuses.contains(candidate))
    .unwrap_or(Status::NoChecks)
}

/// Calculate elapsed time for an item with a start, optional end, and status.
/// A missing start produces no duration. In-progress items use `now`, while a
/// completed item requires its end time. Negative durations are clamped to zero.
pub fn duration(
    start: Option<DateTime<Utc>>,
    end: Option<DateTime<Utc>>,
    status: Option<&str>,
    now: DateTime<Utc>,
) -> Option<Duration> {
    if matches!(status, Some("queued" | "pending" | "requested" | "waiting")) {
        return None;
    }
    let start = start?;
    let finish = if status == Some("completed") {
        end?
    } else {
        now
    };
    Some((finish - start).max(Duration::zero()))
}

/// Calculate a workflow run's duration using `run_started_at` and `updated_at`.
pub fn run_duration(run: &WorkflowRun, now: DateTime<Utc>) -> Option<Duration> {
    duration(
        run.run_started_at,
        run.updated_at,
        run.status.as_deref(),
        now,
    )
}

/// Calculate a job's duration using `started_at` and `completed_at`.
pub fn job_duration(job: &Job, now: DateTime<Utc>) -> Option<Duration> {
    duration(job.started_at, job.completed_at, job.status.as_deref(), now)
}

/// Calculate a step's duration using `started_at` and `completed_at`.
pub fn step_duration(step: &Step, now: DateTime<Utc>) -> Option<Duration> {
    duration(
        step.started_at,
        step.completed_at,
        step.status.as_deref(),
        now,
    )
}

#[cfg(test)]
mod tests;
