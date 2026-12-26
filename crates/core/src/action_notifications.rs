//! Notification history for non-PR workflow runs in one repository.

use crate::{run_status, Notification, RepoId, Status, WorkflowRun};
use std::collections::{BTreeSet, VecDeque};

const HISTORY: usize = 1024;

#[derive(Debug, Default)]
pub(crate) struct ActionNotifier {
    initialized: bool,
    completed: VecDeque<(u64, Option<u64>)>,
}

impl ActionNotifier {
    /// Observe a successful list, including runs hidden from PR monitoring.
    pub(crate) fn observe(
        &mut self,
        repo: &RepoId,
        runs: &[WorkflowRun],
        heads: Option<&BTreeSet<&str>>,
    ) -> Vec<Notification> {
        // A missing PR list can establish the baseline, but cannot rule out a PR.
        if self.initialized && heads.is_none() {
            return Vec::new();
        }
        let mut events = Vec::new();
        for run in runs {
            if run.status.as_deref() != Some("completed") {
                continue;
            }
            let key = (run.id, run.run_attempt);
            if self.completed.contains(&key) {
                continue;
            }
            // Remember excluded results too, since their PR may close later.
            self.completed.push_back(key);
            if self.completed.len() > HISTORY {
                self.completed.pop_front();
            }
            if !self.initialized
                || run
                    .event
                    .as_deref()
                    .is_some_and(|e| e.starts_with("pull_request"))
                || run
                    .head_sha
                    .as_deref()
                    .is_some_and(|sha| heads.is_some_and(|heads| heads.contains(sha)))
            {
                continue;
            }
            let passed = match run_status(run) {
                Status::Failed => false,
                Status::Passed if run.conclusion.as_deref() == Some("success") => true,
                _ => continue,
            };
            events.push(Notification::Action {
                repo: repo.clone(),
                passed,
                body: format!(
                    "{} · {} · {}",
                    run.name.as_deref().unwrap_or("未命名 workflow"),
                    run.head_branch.as_deref().unwrap_or("未知分支"),
                    run.display_title.as_deref().unwrap_or("无标题")
                ),
            });
        }
        self.initialized = true;
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: u64, conclusion: &str) -> WorkflowRun {
        serde_json::from_value(serde_json::json!({
            "id":id, "run_attempt":1, "status":"completed", "conclusion":conclusion,
            "name":"CI", "head_branch":"main", "display_title":"<b>fix</b>"
        }))
        .unwrap()
    }

    #[test]
    fn baseline_is_silent_then_each_finished_attempt_reports_once() {
        let mut notifier = ActionNotifier::default();
        let repo = RepoId::new("o", "r");
        let mut observe =
            |runs: &[WorkflowRun]| notifier.observe(&repo, runs, Some(&BTreeSet::new()));
        let mut active = run(2, "success");
        active.status = Some("in_progress".into());
        assert!(observe(&[run(1, "failure"), active]).is_empty());
        let runs = [run(1, "failure"), run(2, "success"), run(3, "failure")];
        let note = |passed| Notification::Action {
            repo: repo.clone(),
            passed,
            body: "CI · main · <b>fix</b>".into(),
        };
        assert_eq!(observe(&runs), [note(true), note(false)]);
        assert!(observe(&[]).is_empty());
        assert!(observe(&runs).is_empty());
        let mut rerun = run(3, "success");
        rerun.run_attempt = Some(2);
        assert_eq!(observe(&[rerun]), [note(true)]);
    }

    #[test]
    fn ignores_pr_heads_events_and_non_results_and_bounds_history() {
        let mut notifier = ActionNotifier::default();
        let repo = RepoId::new("o", "r");
        let heads = BTreeSet::from(["abc"]);
        notifier.observe(&repo, &[], Some(&heads));
        let mut pr = run(1, "failure");
        pr.event = Some("pull_request_target".into());
        let mut push = run(2, "failure");
        push.head_sha = Some("abc".into());
        let runs = [
            pr,
            push,
            run(3, "skipped"),
            run(4, "cancelled"),
            run(5, "action_required"),
        ];
        assert!(notifier.observe(&repo, &runs, Some(&heads)).is_empty());
        assert!(notifier
            .observe(&repo, &runs, Some(&BTreeSet::new()))
            .is_empty());
        for id in 6..HISTORY as u64 + 10 {
            assert_eq!(
                notifier
                    .observe(&repo, &[run(id, "failure")], Some(&heads))
                    .len(),
                1
            );
        }
        assert_eq!(notifier.completed.len(), HISTORY);
    }
}
