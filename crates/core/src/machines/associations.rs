//! Resolve runner identities without using timing or resource usage as evidence.

use super::{Connection, MachineState};
use crate::{JobView, RepoId, Snapshot, Status};
use pr_monitor_protocol::RunnerState;
use serde::Serialize;
use std::collections::HashMap;
use url::Url;

/// One job within a monitored PR.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct JobLink {
    /// Repository owning the job.
    pub repo: RepoId,
    /// Pull request number.
    pub number: u64,
    /// Actions job ID.
    pub job_id: u64,
    /// Result for this job.
    #[serde(flatten)]
    pub association: Association,
}

/// Strongest available evidence for a runner identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Association {
    /// No eligible runner.
    None,
    /// Multiple runners at the same priority.
    Ambiguous {
        /// Number remaining after applying scope priority.
        count: usize,
    },
    /// Exactly one runner.
    Matched {
        /// Stable machine ID.
        machine_id: String,
        /// Runner installation directory.
        directory: String,
        /// Based on an old sample or disconnected machine.
        stale: bool,
        /// The only running job linked to this busy runner.
        reverse: bool,
    },
}

/// Computes both directions from the same snapshot. Omit unmatched jobs from events.
pub fn associate(snapshot: &Snapshot, machines: &[MachineState], api_url: &str) -> Vec<JobLink> {
    let api = Url::parse(api_url).ok();
    let site = match api.as_ref().and_then(Url::host_str) {
        Some("api.github.com") => "github.com",
        host => host.unwrap_or_default(),
    };
    let mut links = Vec::new();
    let mut running = HashMap::new();
    for repo in &snapshot.repos {
        for pr in &repo.prs {
            for job in pr.runs.iter().flat_map(|r| r.jobs.iter().flatten()) {
                let association = resolve(job, &repo.repo, machines, site);
                match &association {
                    Association::None => continue,
                    Association::Matched {
                        machine_id,
                        directory,
                        reverse: true,
                        ..
                    } => {
                        let key = (machine_id.clone(), directory.clone());
                        *running.entry(key).or_insert(0) += 1;
                    }
                    _ => {}
                }
                links.push(JobLink {
                    repo: repo.repo.clone(),
                    number: pr.number,
                    job_id: job.id,
                    association,
                });
            }
        }
    }
    for link in &mut links {
        if let Association::Matched {
            machine_id,
            directory,
            reverse,
            ..
        } = &mut link.association
        {
            *reverse =
                *reverse && running.get(&(machine_id.clone(), directory.clone())) == Some(&1);
        }
    }
    links
}

fn resolve(job: &JobView, repo: &RepoId, machines: &[MachineState], site: &str) -> Association {
    let Some(name) = job.runner_name.as_deref().filter(|s| !s.is_empty()) else {
        return Association::None;
    };
    let mut best = 0;
    let mut candidates = Vec::new();
    for machine in machines.iter().filter(|m| !m.removed) {
        let Some(sample) = &machine.sample else {
            continue;
        };
        for runner in &sample.runners {
            if !runner.registered || runner.name.as_deref() != Some(name) {
                continue;
            }
            let Some(rank) = scope(runner.github_url.as_deref(), repo, site) else {
                continue;
            };
            if rank > best {
                best = rank;
                candidates.clear();
            }
            if rank == best {
                candidates.push((machine, runner));
            }
        }
    }
    match candidates.as_slice() {
        [] => Association::None,
        [(machine, runner)] => Association::Matched {
            machine_id: machine.machine.id.clone(),
            directory: runner.directory.clone(),
            stale: machine.stale || machine.connection != Connection::Connected,
            reverse: job.status == Status::Running && runner.state == Some(RunnerState::Busy),
        },
        _ => Association::Ambiguous {
            count: candidates.len(),
        },
    }
}

fn scope(address: Option<&str>, repo: &RepoId, site: &str) -> Option<u8> {
    let Some(address) = address else {
        return Some(0);
    };
    let url = Url::parse(address).ok()?;
    if url.host_str()? != site || !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let path = url.path().trim_end_matches('/').strip_prefix('/')?;
    if path.eq_ignore_ascii_case(&format!("{}/{}", repo.owner, repo.name)) {
        Some(2)
    } else if path.eq_ignore_ascii_case(&repo.owner) {
        Some(1)
    } else if path.split_once('/').is_some_and(|(prefix, slug)| {
        prefix.eq_ignore_ascii_case("enterprises") && !slug.is_empty() && !slug.contains('/')
    }) {
        Some(0)
    } else {
        None
    }
}

#[cfg(test)]
mod tests;
