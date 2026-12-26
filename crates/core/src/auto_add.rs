//! Repository discovery uses only GitHub creation times.

use crate::RepoId;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Saved discovery preference and per-account baseline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoAdd {
    /// Whether to check for new repositories.
    pub enabled: bool,
    /// Account that established the baseline.
    pub login: Option<String>,
    /// Latest creation time seen for this account.
    pub created_after: Option<DateTime<Utc>>,
}

impl Default for AutoAdd {
    fn default() -> Self {
        Self {
            enabled: true,
            login: None,
            created_after: None,
        }
    }
}

/// One entry in GitHub's newest-first list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedRepo {
    /// Owner and repository name.
    pub repo: RepoId,
    /// Creation time reported by GitHub.
    pub created_at: DateTime<Utc>,
    /// Archived entries still advance the baseline.
    pub archived: bool,
}

impl AutoAdd {
    pub(crate) fn check(&self, login: &str, repos: Vec<OwnedRepo>) -> (Self, Vec<RepoId>) {
        let after = self.created_after.filter(|_| {
            self.login
                .as_ref()
                .is_some_and(|owner| owner.eq_ignore_ascii_case(login))
        });
        let latest = repos
            .iter()
            .map(|r| r.created_at)
            .chain(after)
            .max()
            .unwrap_or(DateTime::UNIX_EPOCH);
        let additions = repos
            .into_iter()
            .filter(|r| !r.archived && after.is_some_and(|time| r.created_at > time))
            .map(|r| r.repo)
            .collect();
        (
            Self {
                login: Some(login.into()),
                created_after: Some(latest),
                ..*self
            },
            additions,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, second: i64, archived: bool) -> OwnedRepo {
        OwnedRepo {
            repo: RepoId::new("alice", name),
            created_at: DateTime::from_timestamp(second, 0).unwrap(),
            archived,
        }
    }

    #[test]
    fn first_check_uses_latest_creation_or_epoch_without_adding() {
        let (empty, added) = AutoAdd::default().check("alice", vec![]);
        assert!(added.is_empty());
        assert_eq!(empty.created_after, Some(DateTime::UNIX_EPOCH));
        let (base, added) = AutoAdd::default().check(
            "alice",
            vec![entry("old", 2, false), entry("archive", 5, true)],
        );
        assert!(added.is_empty());
        assert_eq!(base.created_after.unwrap().timestamp(), 5);
        assert_eq!(base.login.as_deref(), Some("alice"));
    }

    #[test]
    fn only_strictly_newer_active_repos_are_added_and_baseline_never_recedes() {
        let (base, _) = AutoAdd::default().check("Alice", vec![entry("old", 5, false)]);
        let (next, added) = base.check(
            "alice",
            vec![
                entry("archive", 9, true),
                entry("new", 7, false),
                entry("tie", 5, false),
            ],
        );
        assert_eq!(added, [RepoId::new("alice", "new")]);
        assert_eq!(next.created_after.unwrap().timestamp(), 9);
        assert_eq!(
            next.check("alice", vec![entry("older", 1, false)]),
            (next.clone(), vec![])
        );
        assert_eq!(next.check("alice", vec![]), (next, vec![]));
    }

    #[test]
    fn different_login_replaces_the_baseline() {
        let (base, _) = AutoAdd::default().check("bob", vec![entry("old", 5, false)]);
        let (next, added) = base.check("alice", vec![entry("existing", 8, false)]);
        assert!(added.is_empty());
        assert_eq!(next.login.as_deref(), Some("alice"));
        assert_eq!(next.created_after.unwrap().timestamp(), 8);
    }
}
