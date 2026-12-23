//! Decides which pull request changes deserve a notification.
//!
//! This is a pure state machine: it performs no IO and never reads the clock.

use crate::Status;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Run IDs and attempts that produced a rolled-up status.
pub type RunSet = BTreeSet<(u64, u64)>;

/// What is currently known about one open pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrObservation {
    /// Pull request number.
    pub number: u64,
    /// Title, treated as plain text.
    pub title: String,
    /// Author login.
    pub author: String,
    /// Head commit SHA.
    pub head_sha: String,
    /// Rolled-up CI status.
    pub status: Status,
    /// Selected runs behind `status`.
    pub runs: RunSet,
    /// Whether the runs were fetched successfully this time.
    pub fresh: bool,
    /// Whether the pull request passes the user's filter.
    pub visible: bool,
}

/// Kinds of notification, in the order they are reported for one PR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    /// A pull request was opened.
    NewPr,
    /// CI started running.
    CiStarted,
    /// CI is waiting for a person.
    NeedsAttention,
    /// CI failed.
    CiFailed,
    /// CI passed.
    CiPassed,
}

/// A notification to show for one pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationEvent {
    /// What happened.
    pub kind: NotificationKind,
    /// Pull request number.
    pub number: u64,
    /// Pull request title, treated as plain text.
    pub title: String,
    /// Author login.
    pub author: String,
}

/// CI progress for one head SHA.
#[derive(Debug, Clone)]
struct CiState {
    head_sha: String,
    status: Status,
    /// The current cycle reached a terminal status.
    ended: bool,
    /// "Started" was already reported in this cycle.
    started: bool,
    /// "Needs attention" was already reported in this cycle.
    attention: bool,
    /// The terminal result already reported, to survive brief status flapping.
    reported: Option<(Status, RunSet)>,
    /// `Passed` was seen once and awaits confirmation.
    confirming: bool,
}

impl CiState {
    fn new(head_sha: &str) -> Self {
        Self {
            head_sha: head_sha.to_owned(),
            status: Status::NoChecks,
            ended: false,
            started: false,
            attention: false,
            reported: None,
            confirming: false,
        }
    }

    /// Takes over an existing status as if it had already been reported.
    fn adopt(pr: &PrObservation) -> Self {
        let mut state = Self::new(&pr.head_sha);
        state.status = pr.status;
        state.ended = is_terminal(pr.status);
        state.started = pr.status == Status::Running;
        state.attention = pr.status == Status::NeedsAttention;
        if matches!(pr.status, Status::Failed | Status::Passed) {
            state.reported = Some((pr.status, pr.runs.clone()));
        }
        state
    }

    fn advance(&mut self, pr: &PrObservation) -> Option<NotificationKind> {
        let previous = std::mem::replace(&mut self.status, pr.status);
        let confirming = std::mem::take(&mut self.confirming);

        if self.ended
            && matches!(
                pr.status,
                Status::Queued | Status::Running | Status::NeedsAttention
            )
        {
            self.ended = false;
            self.started = false;
            self.attention = false;
            self.reported = None;
        }
        self.ended |= is_terminal(pr.status);

        match pr.status {
            Status::Running if !self.started => {
                self.started = true;
                Some(NotificationKind::CiStarted)
            }
            Status::NeedsAttention if !self.attention => {
                self.attention = true;
                Some(NotificationKind::NeedsAttention)
            }
            Status::Failed if previous != Status::Failed && !self.was_reported(pr) => {
                self.reported = Some((Status::Failed, pr.runs.clone()));
                Some(NotificationKind::CiFailed)
            }
            Status::Passed if confirming => {
                self.reported = Some((Status::Passed, pr.runs.clone()));
                Some(NotificationKind::CiPassed)
            }
            Status::Passed if previous != Status::Passed && !self.was_reported(pr) => {
                self.confirming = true;
                None
            }
            _ => None,
        }
    }

    fn was_reported(&self, pr: &PrObservation) -> bool {
        self.reported
            .as_ref()
            .is_some_and(|(status, runs)| *status == pr.status && *runs == pr.runs)
    }
}

/// Tracks the pull requests of one repository.
#[derive(Debug, Default)]
pub struct Notifier {
    has_baseline: bool,
    /// Every pull request number seen so far, including closed ones.
    seen: BTreeSet<u64>,
    /// Open pull requests. `None` means the next fresh status is adopted silently.
    open: BTreeMap<u64, Option<CiState>>,
}

impl Notifier {
    /// Creates a notifier whose first observation becomes the silent baseline.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a pull request passed once and must be observed again.
    pub fn needs_confirmation(&self, number: u64) -> bool {
        self.open
            .get(&number)
            .and_then(Option::as_ref)
            .is_some_and(|state| state.confirming)
    }

    /// Records all currently open pull requests and returns what to announce,
    /// ordered by pull request number and kind.
    pub fn observe(&mut self, prs: &[PrObservation]) -> Vec<NotificationEvent> {
        let numbers: BTreeSet<u64> = prs.iter().map(|pr| pr.number).collect();
        self.open.retain(|number, _| numbers.contains(number));

        let mut events = Vec::new();
        for pr in prs {
            let is_new = self.seen.insert(pr.number) && self.has_baseline && pr.visible;
            if is_new {
                events.push(event(pr, NotificationKind::NewPr));
            }
            let state = self
                .open
                .entry(pr.number)
                .or_insert_with(|| is_new.then(|| CiState::new(&pr.head_sha)));
            if !pr.visible {
                *state = None;
                continue;
            }
            if !pr.fresh {
                continue;
            }
            match state {
                None => *state = Some(CiState::adopt(pr)),
                Some(state) => {
                    if state.head_sha != pr.head_sha {
                        *state = CiState::new(&pr.head_sha);
                    }
                    events.extend(state.advance(pr).map(|kind| event(pr, kind)));
                }
            }
        }
        self.has_baseline = true;
        events.sort_by_key(|event| (event.number, event.kind));
        events
    }
}

fn is_terminal(status: Status) -> bool {
    matches!(status, Status::Failed | Status::Passed | Status::Cancelled)
}

fn event(pr: &PrObservation, kind: NotificationKind) -> NotificationEvent {
    NotificationEvent {
        kind,
        number: pr.number,
        title: pr.title.clone(),
        author: pr.author.clone(),
    }
}

#[cfg(test)]
mod tests;
