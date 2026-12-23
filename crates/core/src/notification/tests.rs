use super::*;
use NotificationKind::*;

const ALL: [Status; 8] = [
    Status::NoChecks,
    Status::Failed,
    Status::NeedsAttention,
    Status::Running,
    Status::Queued,
    Status::Cancelled,
    Status::Passed,
    Status::Unknown,
];

fn pr(number: u64, status: Status) -> PrObservation {
    PrObservation {
        number,
        title: format!("PR {number}"),
        author: "alice".into(),
        head_sha: "sha-a".into(),
        status,
        runs: RunSet::from([(number * 10, 1)]),
        fresh: true,
        visible: true,
    }
}

fn kinds(events: &[NotificationEvent]) -> Vec<(u64, NotificationKind)> {
    events.iter().map(|e| (e.number, e.kind)).collect()
}

fn see(notifier: &mut Notifier, pr: PrObservation) -> Vec<NotificationKind> {
    notifier.observe(&[pr]).iter().map(|e| e.kind).collect()
}

/// A notifier that has PR 1 in its baseline with the given status.
fn baseline(status: Status) -> Notifier {
    let mut notifier = Notifier::new();
    assert_eq!(see(&mut notifier, pr(1, status)), []);
    notifier
}

/// Feeds statuses for PR 1 and returns the notifications of each step.
fn play(notifier: &mut Notifier, statuses: &[Status]) -> Vec<Vec<NotificationKind>> {
    statuses
        .iter()
        .map(|status| see(notifier, pr(1, *status)))
        .collect()
}

#[test]
fn baseline_is_silent_for_every_status() {
    for status in ALL {
        let mut notifier = baseline(status);
        assert_eq!(see(&mut notifier, pr(1, status)), [], "{status:?}");
        assert!(!notifier.needs_confirmation(1), "{status:?}");
    }
}

#[test]
fn empty_baseline_still_counts() {
    let mut notifier = Notifier::new();
    assert_eq!(notifier.observe(&[]), []);
    assert_eq!(see(&mut notifier, pr(1, Status::NoChecks)), [NewPr]);
}

#[test]
fn new_pr_is_announced_once_with_its_details() {
    let mut notifier = baseline(Status::NoChecks);
    let prs = [pr(1, Status::NoChecks), pr(2, Status::NoChecks)];
    assert_eq!(
        notifier.observe(&prs),
        [NotificationEvent {
            kind: NewPr,
            number: 2,
            title: "PR 2".into(),
            author: "alice".into(),
        }]
    );
    assert_eq!(notifier.observe(&prs), []);
}

#[test]
fn new_pr_reports_ci_that_already_progressed() {
    for (status, expected) in [
        (Status::Queued, vec![NewPr]),
        (Status::Running, vec![NewPr, CiStarted]),
        (Status::NeedsAttention, vec![NewPr, NeedsAttention]),
        (Status::Failed, vec![NewPr, CiFailed]),
    ] {
        let mut notifier = Notifier::new();
        notifier.observe(&[]);
        assert_eq!(see(&mut notifier, pr(1, status)), expected, "{status:?}");
    }
}

#[test]
fn new_pr_that_already_passed_is_confirmed_first() {
    let mut notifier = Notifier::new();
    notifier.observe(&[]);
    assert_eq!(
        play(&mut notifier, &[Status::Passed, Status::Passed]),
        [vec![NewPr], vec![CiPassed]]
    );
}

#[test]
fn ci_start_is_reported_from_every_idle_status() {
    for before in [
        Status::NoChecks,
        Status::Queued,
        Status::NeedsAttention,
        Status::Unknown,
    ] {
        let mut notifier = baseline(before);
        assert_eq!(
            see(&mut notifier, pr(1, Status::Running)),
            [CiStarted],
            "{before:?}"
        );
    }
}

#[test]
fn ci_start_is_reported_once_per_cycle() {
    let mut notifier = baseline(Status::NoChecks);
    assert_eq!(
        play(
            &mut notifier,
            &[Status::Running, Status::Queued, Status::Running]
        ),
        [vec![CiStarted], vec![], vec![]]
    );
    let mut more_runs = pr(1, Status::Running);
    more_runs.runs.insert((99, 1));
    assert_eq!(see(&mut notifier, more_runs), []);
}

#[test]
fn direct_jump_to_a_terminal_status_skips_the_start() {
    let mut notifier = baseline(Status::NoChecks);
    assert_eq!(see(&mut notifier, pr(1, Status::Failed)), [CiFailed]);
}

#[test]
fn failure_is_not_repeated_while_other_runs_finish() {
    let mut notifier = baseline(Status::Running);
    assert_eq!(see(&mut notifier, pr(1, Status::Failed)), [CiFailed]);
    let mut more_runs = pr(1, Status::Failed);
    more_runs.runs.insert((99, 1));
    assert_eq!(see(&mut notifier, more_runs), []);
}

#[test]
fn flapping_through_unknown_does_not_repeat_results() {
    let mut failed = baseline(Status::Running);
    assert_eq!(
        play(
            &mut failed,
            &[Status::Failed, Status::Unknown, Status::Failed]
        ),
        [vec![CiFailed], vec![], vec![]]
    );
    let mut passed = baseline(Status::Running);
    assert_eq!(
        play(
            &mut passed,
            &[
                Status::Passed,
                Status::Passed,
                Status::Unknown,
                Status::Passed,
                Status::Passed
            ]
        ),
        [vec![], vec![CiPassed], vec![], vec![], vec![]]
    );
}

#[test]
fn baseline_results_are_not_reported_after_flapping() {
    for status in [Status::Failed, Status::Passed] {
        let mut notifier = baseline(status);
        assert_eq!(
            play(&mut notifier, &[Status::Unknown, status, status]),
            [vec![], vec![], vec![]],
            "{status:?}"
        );
    }
}

#[test]
fn rerun_starts_a_new_cycle() {
    let mut notifier = baseline(Status::Running);
    assert_eq!(
        play(
            &mut notifier,
            &[
                Status::Failed,
                Status::Queued,
                Status::Running,
                Status::Failed
            ]
        ),
        [vec![CiFailed], vec![], vec![CiStarted], vec![CiFailed]]
    );
}

#[test]
fn rerun_seen_through_unknown_starts_a_new_cycle() {
    let mut notifier = baseline(Status::Running);
    assert_eq!(
        play(
            &mut notifier,
            &[
                Status::Failed,
                Status::Unknown,
                Status::Running,
                Status::Failed
            ]
        ),
        [vec![CiFailed], vec![], vec![CiStarted], vec![CiFailed]]
    );
}

#[test]
fn pass_needs_a_second_observation() {
    let mut notifier = baseline(Status::Running);
    assert_eq!(see(&mut notifier, pr(1, Status::Passed)), []);
    assert!(notifier.needs_confirmation(1));
    assert_eq!(see(&mut notifier, pr(1, Status::Passed)), [CiPassed]);
    assert!(!notifier.needs_confirmation(1));
    assert_eq!(see(&mut notifier, pr(1, Status::Passed)), []);
}

#[test]
fn pass_followed_by_another_workflow_is_not_reported_early() {
    let mut notifier = baseline(Status::Running);
    assert_eq!(
        play(
            &mut notifier,
            &[
                Status::Passed,
                Status::Running,
                Status::Passed,
                Status::Passed
            ]
        ),
        [vec![], vec![CiStarted], vec![], vec![CiPassed]]
    );
}

#[test]
fn head_change_cancels_a_pending_pass() {
    let mut notifier = baseline(Status::Running);
    assert_eq!(see(&mut notifier, pr(1, Status::Passed)), []);
    let mut pushed = pr(1, Status::Passed);
    pushed.head_sha = "sha-b".into();
    assert_eq!(see(&mut notifier, pushed.clone()), []);
    assert!(notifier.needs_confirmation(1));
    assert_eq!(see(&mut notifier, pushed), [CiPassed]);
}

#[test]
fn head_change_restarts_from_no_checks() {
    for (status, expected) in [(Status::Running, CiStarted), (Status::Failed, CiFailed)] {
        let mut notifier = baseline(status);
        let mut pushed = pr(1, status);
        pushed.head_sha = "sha-b".into();
        assert_eq!(see(&mut notifier, pushed), [expected]);
    }
}

#[test]
fn cancelled_is_silent_but_ends_the_cycle() {
    let mut notifier = baseline(Status::Running);
    assert_eq!(
        play(&mut notifier, &[Status::Cancelled, Status::Running]),
        [vec![], vec![CiStarted]]
    );
}

#[test]
fn attention_is_reported_once_per_cycle() {
    let mut notifier = baseline(Status::Queued);
    assert_eq!(
        play(
            &mut notifier,
            &[
                Status::NeedsAttention,
                Status::Running,
                Status::NeedsAttention,
                Status::Passed,
                Status::NeedsAttention
            ]
        ),
        [
            vec![NeedsAttention],
            vec![CiStarted],
            vec![],
            vec![],
            vec![NeedsAttention]
        ]
    );
}

#[test]
fn stale_data_changes_nothing() {
    let mut notifier = baseline(Status::Running);
    let mut stale = pr(1, Status::Failed);
    stale.fresh = false;
    assert_eq!(see(&mut notifier, stale.clone()), []);
    assert_eq!(see(&mut notifier, pr(1, Status::Running)), []);

    assert_eq!(see(&mut notifier, pr(1, Status::Passed)), []);
    stale.status = Status::Passed;
    assert_eq!(see(&mut notifier, stale), []);
    assert!(notifier.needs_confirmation(1));
    assert_eq!(see(&mut notifier, pr(1, Status::Passed)), [CiPassed]);
}

#[test]
fn stale_baseline_is_adopted_on_first_fresh_data() {
    let mut notifier = Notifier::new();
    let mut stale = pr(1, Status::NoChecks);
    stale.fresh = false;
    assert_eq!(see(&mut notifier, stale), []);
    assert_eq!(see(&mut notifier, pr(1, Status::Failed)), []);
}

#[test]
fn stale_new_pr_is_announced_and_reports_ci_later() {
    let mut notifier = Notifier::new();
    notifier.observe(&[]);
    let mut stale = pr(1, Status::NoChecks);
    stale.fresh = false;
    assert_eq!(see(&mut notifier, stale), [NewPr]);
    assert_eq!(see(&mut notifier, pr(1, Status::Failed)), [CiFailed]);
}

#[test]
fn closed_pr_is_silent_and_reopening_adopts_its_status() {
    let mut notifier = baseline(Status::Running);
    assert_eq!(see(&mut notifier, pr(1, Status::Passed)), []);
    assert_eq!(notifier.observe(&[]), []);
    assert!(!notifier.needs_confirmation(1));
    assert_eq!(see(&mut notifier, pr(1, Status::Failed)), []);
    assert_eq!(see(&mut notifier, pr(1, Status::Running)), [CiStarted]);
}

#[test]
fn hidden_prs_are_silent_and_adopted_when_shown() {
    let mut notifier = Notifier::new();
    notifier.observe(&[]);
    let mut hidden = pr(1, Status::NoChecks);
    hidden.visible = false;
    assert_eq!(see(&mut notifier, hidden.clone()), []);
    assert_eq!(see(&mut notifier, pr(1, Status::Failed)), []);
    assert_eq!(see(&mut notifier, pr(1, Status::Running)), [CiStarted]);
    assert_eq!(see(&mut notifier, hidden), []);
    assert_eq!(see(&mut notifier, pr(1, Status::Failed)), []);
}

#[test]
fn events_are_ordered_regardless_of_input_order() {
    let run = |order: &[u64]| {
        let mut notifier = Notifier::new();
        notifier.observe(&[]);
        let prs: Vec<_> = order.iter().map(|n| pr(*n, Status::Failed)).collect();
        kinds(&notifier.observe(&prs))
    };
    let expected = vec![(1, NewPr), (1, CiFailed), (2, NewPr), (2, CiFailed)];
    assert_eq!(run(&[1, 2]), expected);
    assert_eq!(run(&[2, 1]), expected);
}

#[test]
fn events_serialize_for_the_frontend() {
    let json = serde_json::to_value(event(&pr(1, Status::Passed), CiPassed)).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"kind": "ci_passed", "number": 1, "title": "PR 1", "author": "alice"})
    );
}
