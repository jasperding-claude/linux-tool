use super::*;
use crate::{Job, Step, WorkflowRun};
use chrono::{DateTime, Duration, TimeZone, Utc};

fn run(
    id: u64,
    workflow_id: Option<u64>,
    event: Option<&str>,
    run_number: Option<u64>,
    run_attempt: Option<u64>,
    status: Option<&str>,
    conclusion: Option<&str>,
) -> WorkflowRun {
    WorkflowRun {
        id,
        name: None,
        workflow_id,
        run_number,
        run_attempt,
        event: event.map(str::to_owned),
        status: status.map(str::to_owned),
        conclusion: conclusion.map(str::to_owned),
        display_title: None,
        head_branch: None,
        actor: None,
        head_sha: None,
        html_url: None,
        created_at: None,
        run_started_at: None,
        updated_at: None,
    }
}

fn time(seconds: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(seconds, 0).single().unwrap()
}

#[test]
fn status_table_covers_every_row_and_value() {
    let cases = [
        (Some("completed"), Some("failure"), Status::Failed),
        (Some("completed"), Some("timed_out"), Status::Failed),
        (Some("completed"), Some("startup_failure"), Status::Failed),
        (
            Some("completed"),
            Some("action_required"),
            Status::NeedsAttention,
        ),
        (Some("waiting"), Some("success"), Status::NeedsAttention),
        (Some("in_progress"), Some("failure"), Status::Running),
        (Some("queued"), Some("failure"), Status::Queued),
        (Some("pending"), None, Status::Queued),
        (Some("requested"), None, Status::Queued),
        (Some("completed"), Some("cancelled"), Status::Cancelled),
        (Some("completed"), Some("stale"), Status::Cancelled),
        (Some("completed"), Some("success"), Status::Passed),
        (Some("completed"), Some("neutral"), Status::Passed),
        (Some("completed"), Some("skipped"), Status::Passed),
        (Some("unknown_status"), Some("success"), Status::Unknown),
        (
            Some("completed"),
            Some("unknown_conclusion"),
            Status::Unknown,
        ),
        (Some("completed"), None, Status::Unknown),
        (None, Some("failure"), Status::Unknown),
    ];
    for (status, conclusion, expected) in cases {
        assert_eq!(
            classify_status(status, conclusion),
            expected,
            "{status:?} {conclusion:?}"
        );
    }
}

#[test]
fn completed_uses_only_conclusion_and_unfinished_uses_only_status() {
    assert_eq!(
        classify_status(Some("completed"), Some("failure")),
        Status::Failed
    );
    assert_eq!(
        classify_status(Some("waiting"), Some("failure")),
        Status::NeedsAttention
    );
    assert_eq!(
        classify_status(Some("in_progress"), Some("success")),
        Status::Running
    );
    assert_eq!(
        classify_status(Some("queued"), Some("success")),
        Status::Queued
    );
}

#[test]
fn run_job_and_step_use_the_same_classifier() {
    let workflow_run = run(
        1,
        Some(1),
        Some("push"),
        Some(1),
        Some(1),
        Some("completed"),
        Some("success"),
    );
    let job = Job {
        id: 2,
        run_id: Some(1),
        name: None,
        status: Some("completed".into()),
        conclusion: Some("success".into()),
        started_at: None,
        completed_at: None,
        html_url: None,
        runner_name: None,
        steps: Vec::new(),
    };
    let step = Step {
        name: None,
        status: Some("completed".into()),
        conclusion: Some("success".into()),
        number: None,
        started_at: None,
        completed_at: None,
    };
    assert_eq!(run_status(&workflow_run), Status::Passed);
    assert_eq!(job_status(&job), Status::Passed);
    assert_eq!(step_status(&step), Status::Passed);
}

#[test]
fn pr_summary_matches_rows_and_adjacent_priority_combinations() {
    let rows = [
        (vec![], Status::NoChecks),
        (
            vec![run(
                1,
                Some(1),
                Some("push"),
                Some(1),
                Some(1),
                Some("completed"),
                Some("success"),
            )],
            Status::Passed,
        ),
        (
            vec![run(
                1,
                Some(1),
                Some("push"),
                Some(1),
                Some(1),
                Some("completed"),
                Some("failure"),
            )],
            Status::Failed,
        ),
        (
            vec![run(
                1,
                Some(1),
                Some("push"),
                Some(1),
                Some(1),
                Some("waiting"),
                None,
            )],
            Status::NeedsAttention,
        ),
        (
            vec![run(
                1,
                Some(1),
                Some("push"),
                Some(1),
                Some(1),
                Some("in_progress"),
                None,
            )],
            Status::Running,
        ),
        (
            vec![run(
                1,
                Some(1),
                Some("push"),
                Some(1),
                Some(1),
                Some("queued"),
                None,
            )],
            Status::Queued,
        ),
        (
            vec![run(
                1,
                Some(1),
                Some("push"),
                Some(1),
                Some(1),
                Some("completed"),
                Some("cancelled"),
            )],
            Status::Cancelled,
        ),
        (
            vec![run(
                1,
                Some(1),
                Some("push"),
                Some(1),
                Some(1),
                Some("mystery"),
                None,
            )],
            Status::Unknown,
        ),
        (
            vec![
                run(
                    1,
                    Some(1),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("completed"),
                    Some("failure"),
                ),
                run(
                    2,
                    Some(2),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("in_progress"),
                    None,
                ),
            ],
            Status::Failed,
        ),
        (
            vec![
                run(
                    1,
                    Some(1),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("completed"),
                    Some("failure"),
                ),
                run(
                    2,
                    Some(1),
                    Some("push"),
                    Some(2),
                    Some(1),
                    Some("completed"),
                    Some("success"),
                ),
            ],
            Status::Passed,
        ),
        (
            vec![
                run(
                    1,
                    Some(1),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("completed"),
                    Some("failure"),
                ),
                run(
                    2,
                    Some(2),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("waiting"),
                    None,
                ),
            ],
            Status::Failed,
        ),
        (
            vec![
                run(
                    1,
                    Some(1),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("waiting"),
                    None,
                ),
                run(
                    2,
                    Some(2),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("in_progress"),
                    None,
                ),
            ],
            Status::NeedsAttention,
        ),
        (
            vec![
                run(
                    1,
                    Some(1),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("in_progress"),
                    None,
                ),
                run(
                    2,
                    Some(2),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("queued"),
                    None,
                ),
            ],
            Status::Running,
        ),
        (
            vec![
                run(
                    1,
                    Some(1),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("queued"),
                    None,
                ),
                run(
                    2,
                    Some(2),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("completed"),
                    Some("cancelled"),
                ),
            ],
            Status::Queued,
        ),
        (
            vec![
                run(
                    1,
                    Some(1),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("completed"),
                    Some("cancelled"),
                ),
                run(
                    2,
                    Some(2),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("completed"),
                    Some("success"),
                ),
            ],
            Status::Cancelled,
        ),
        (
            vec![
                run(
                    1,
                    Some(1),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("completed"),
                    Some("cancelled"),
                ),
                run(
                    2,
                    Some(2),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("mystery"),
                    None,
                ),
            ],
            Status::Cancelled,
        ),
        (
            vec![
                run(
                    1,
                    Some(1),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("completed"),
                    Some("success"),
                ),
                run(
                    2,
                    Some(2),
                    Some("push"),
                    Some(1),
                    Some(1),
                    Some("completed"),
                    Some("mystery"),
                ),
            ],
            Status::Unknown,
        ),
    ];
    for (runs, expected) in rows {
        assert_eq!(summarize_pr(&runs), expected, "expected {expected:?}");
    }
}

#[test]
fn deduplication_applies_every_rule_and_is_order_independent() {
    let old = run(
        10,
        Some(7),
        Some("push"),
        Some(3),
        Some(1),
        Some("completed"),
        Some("failure"),
    );
    let newer_number = run(
        11,
        Some(7),
        Some("push"),
        Some(4),
        Some(1),
        Some("completed"),
        Some("success"),
    );
    let newer_attempt = run(
        12,
        Some(7),
        Some("push"),
        Some(4),
        Some(2),
        Some("completed"),
        Some("success"),
    );
    let same_numbers_higher_id = run(
        13,
        Some(7),
        Some("push"),
        Some(4),
        Some(2),
        Some("completed"),
        Some("success"),
    );
    let different_event = run(
        14,
        Some(7),
        Some("pull_request"),
        Some(1),
        Some(1),
        Some("completed"),
        Some("success"),
    );
    let missing_number = run(
        15,
        Some(8),
        Some("push"),
        None,
        None,
        Some("completed"),
        Some("success"),
    );
    let present_number = run(
        16,
        Some(8),
        Some("push"),
        Some(1),
        Some(1),
        Some("completed"),
        Some("success"),
    );
    let missing_workflow_a = run(
        17,
        None,
        Some("push"),
        Some(9),
        Some(9),
        Some("completed"),
        Some("success"),
    );
    let missing_workflow_b = run(
        18,
        None,
        Some("push"),
        Some(1),
        Some(1),
        Some("completed"),
        Some("success"),
    );
    let missing_fields_a = run(
        19,
        Some(9),
        None,
        None,
        None,
        Some("completed"),
        Some("success"),
    );
    let missing_fields_b = run(
        20,
        Some(9),
        None,
        None,
        None,
        Some("completed"),
        Some("success"),
    );

    let input = vec![
        same_numbers_higher_id.clone(),
        old,
        missing_workflow_b.clone(),
        missing_number,
        different_event,
        newer_attempt,
        present_number,
        missing_fields_a,
        newer_number,
        missing_workflow_a.clone(),
        missing_fields_b,
    ];
    let selected = select_latest_runs(&input);
    let ids: Vec<u64> = selected.iter().map(|item| item.id).collect();
    assert_eq!(ids, vec![18, 17, 14, 13, 16, 20]);

    let reversed = input.into_iter().rev().collect::<Vec<_>>();
    let reversed_ids: Vec<u64> = select_latest_runs(&reversed)
        .iter()
        .map(|item| item.id)
        .collect();
    assert_eq!(reversed_ids, ids);
}

#[test]
fn all_status_variants_serialize_as_snake_case() {
    let statuses = [
        (Status::NoChecks, "\"no_checks\""),
        (Status::Failed, "\"failed\""),
        (Status::NeedsAttention, "\"needs_attention\""),
        (Status::Running, "\"running\""),
        (Status::Queued, "\"queued\""),
        (Status::Cancelled, "\"cancelled\""),
        (Status::Passed, "\"passed\""),
        (Status::Unknown, "\"unknown\""),
    ];
    for (status, expected) in statuses {
        assert_eq!(serde_json::to_string(&status).unwrap(), expected);
    }
}

#[test]
fn overall_status_follows_complete_priority_and_empty_is_no_checks() {
    assert_eq!(overall_status(&[]), Status::NoChecks);
    let ordered = [
        Status::Failed,
        Status::NeedsAttention,
        Status::Running,
        Status::Queued,
        Status::Unknown,
        Status::Cancelled,
        Status::Passed,
        Status::NoChecks,
    ];
    for (index, expected) in ordered.iter().enumerate() {
        let mut statuses = ordered[index..].to_vec();
        statuses.reverse();
        assert_eq!(overall_status(&statuses), *expected);
    }
}

#[test]
fn duration_covers_missing_running_completed_and_negative_cases() {
    let now = time(100);
    assert_eq!(
        duration(None, Some(time(120)), Some("completed"), now),
        None
    );
    assert_eq!(
        duration(Some(time(90)), None, Some("in_progress"), now),
        Some(Duration::seconds(10))
    );
    assert_eq!(
        duration(Some(time(90)), Some(time(120)), Some("completed"), now),
        Some(Duration::seconds(30))
    );
    assert_eq!(
        duration(Some(time(120)), Some(time(110)), Some("completed"), now),
        Some(Duration::zero())
    );
    assert_eq!(
        duration(Some(time(120)), None, Some("completed"), now),
        None
    );
    for status in ["queued", "pending", "requested", "waiting"] {
        assert_eq!(
            duration(Some(time(90)), Some(time(110)), Some(status), now),
            None,
            "{status} is not started"
        );
    }
}

#[test]
fn run_duration_uses_run_specific_timestamps() {
    let mut workflow_run = run(
        1,
        Some(1),
        Some("push"),
        Some(1),
        Some(1),
        Some("completed"),
        Some("success"),
    );
    workflow_run.run_started_at = Some(time(10));
    workflow_run.updated_at = Some(time(25));
    assert_eq!(
        run_duration(&workflow_run, time(100)),
        Some(Duration::seconds(15))
    );

    workflow_run.status = Some("in_progress".into());
    assert_eq!(
        run_duration(&workflow_run, time(100)),
        Some(Duration::seconds(90))
    );

    for status in ["queued", "pending", "requested", "waiting"] {
        workflow_run.status = Some(status.into());
        assert_eq!(run_duration(&workflow_run, time(100)), None, "{status}");
    }
}

#[test]
fn job_and_step_duration_use_their_timestamps() {
    let job = Job {
        id: 1,
        run_id: None,
        name: None,
        status: Some("completed".into()),
        conclusion: Some("success".into()),
        started_at: Some(time(20)),
        completed_at: Some(time(30)),
        html_url: None,
        runner_name: None,
        steps: Vec::new(),
    };
    let step = Step {
        name: None,
        status: Some("in_progress".into()),
        conclusion: None,
        number: None,
        started_at: Some(time(20)),
        completed_at: None,
    };
    assert_eq!(job_duration(&job, time(100)), Some(Duration::seconds(10)));
    assert_eq!(step_duration(&step, time(100)), Some(Duration::seconds(80)));

    for status in ["queued", "pending", "requested", "waiting"] {
        let mut queued_job = job.clone();
        queued_job.status = Some(status.into());
        assert_eq!(job_duration(&queued_job, time(100)), None, "job {status}");

        let mut queued_step = step.clone();
        queued_step.status = Some(status.into());
        assert_eq!(
            step_duration(&queued_step, time(100)),
            None,
            "step {status}"
        );
    }
}
