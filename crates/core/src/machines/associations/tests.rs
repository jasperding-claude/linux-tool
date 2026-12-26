use super::super::engine::{Engine, Now};
use super::*;
use crate::{Machine, PrView, RepoView, RunView};
use serde_json::json;

const API: &str = "https://api.github.com";
const REPO: &str = "https://GITHUB.com/ACME/Tools/";
const ORG: &str = "https://github.com/ACME/";
const ENTERPRISE: &str = "https://github.com/ENTERPRISES/org/";

fn machine(id: &str, url: Option<&str>) -> MachineState {
    let mut m = Engine::new(
        Machine {
            id: id.into(),
            name: id.into(),
            target: id.into(),
        },
        1,
        Now { wall: 0, mono: 0 },
    )
    .state;
    m.connection = Connection::Connected;
    m.sample = Some(serde_json::from_value(json!({
        "time":0, "host":{}, "runners":[{"registered":true,"name":"CI","directory":"/ci","state":"busy","github_url":url}]
    })).unwrap());
    m
}

fn job(id: u64, status: Status) -> JobView {
    JobView {
        id,
        name: None,
        status,
        runner_name: Some("CI".into()),
        html_url: None,
        started_at: None,
        completed_at: None,
        steps: vec![],
    }
}

fn snapshot(jobs: Vec<JobView>) -> Snapshot {
    let mut snapshot = crate::Engine::new().snapshot().clone();
    let run = RunView {
        id: 1,
        name: None,
        event: None,
        display_title: None,
        actor: None,
        run_number: None,
        head_branch: None,
        attempt: None,
        status: Status::Running,
        html_url: None,
        started_at: None,
        completed_at: None,
        jobs: Some(jobs),
        jobs_error: None,
    };
    let pr = PrView {
        number: 7,
        title: String::new(),
        author: String::new(),
        draft: false,
        html_url: None,
        head_ref: None,
        head_sha: String::new(),
        created_at: None,
        updated_at: None,
        status: Status::Running,
        loaded: true,
        error: None,
        runs: vec![run],
    };
    snapshot.repos.push(RepoView {
        repo: repo(),
        loaded: true,
        error: None,
        actions: vec![],
        actions_loaded: true,
        actions_error: None,
        prs: vec![pr],
    });
    snapshot
}

fn repo() -> RepoId {
    RepoId::new("acme", "tools")
}

fn matched(id: &str, stale: bool, reverse: bool) -> Association {
    Association::Matched {
        machine_id: id.into(),
        directory: "/ci".into(),
        stale,
        reverse,
    }
}

#[test]
fn requires_exact_nonempty_registered_name() {
    let mut j = job(1, Status::Running);
    let mut m = machine("m", None);
    let check =
        |j: &JobView, m: &MachineState| resolve(j, &repo(), std::slice::from_ref(m), "github.com");
    assert_eq!(check(&j, &m), matched("m", false, true));
    for name in [None, Some("ci"), Some("hosted")] {
        j.runner_name = name.map(String::from);
        assert_eq!(check(&j, &m), Association::None);
    }
    j.runner_name = Some("CI".into());
    m.sample.as_mut().unwrap().runners[0].registered = false;
    assert_eq!(check(&j, &m), Association::None);
    let r = &mut m.sample.as_mut().unwrap().runners[0];
    r.registered = true;
    r.name = None;
    assert_eq!(check(&j, &m), Association::None);
    m.sample.as_mut().unwrap().runners[0].name = Some(String::new());
    j.runner_name = Some(String::new());
    assert_eq!(check(&j, &m), Association::None);
}

#[test]
fn prefers_repository_then_owner_then_enterprise_ignoring_case_and_slashes() {
    let s = snapshot(vec![job(1, Status::Passed)]);
    let mut ms = vec![];
    for (id, url) in [("e", ENTERPRISE), ("o", ORG), ("r", REPO)] {
        ms.push(machine(id, Some(url)));
        assert_eq!(
            associate(&s, &ms, API)[0].association,
            matched(id, false, false)
        );
    }
    ms.reverse();
    assert_eq!(
        associate(&s, &ms, API)[0].association,
        matched("r", false, false)
    );
}

#[test]
fn excludes_other_sites_and_unrelated_paths() {
    let s = snapshot(vec![job(1, Status::Running)]);
    for url in [
        "https://other/acme/tools",
        "https://other/enterprises/org",
        "https://github.com/acme/tool",
        "https://github.com/other",
        "bad",
    ] {
        assert!(associate(&s, &[machine("m", Some(url))], API).is_empty());
    }
    assert_eq!(
        associate(
            &s,
            &[machine("m", Some("https://other/acme/tools"))],
            "https://other/api/v3"
        )
        .len(),
        1
    );
}

#[test]
fn counts_only_tied_best_candidates() {
    let s = snapshot(vec![job(1, Status::Running)]);
    let mut ms = vec![machine("a", None), machine("b", Some(ENTERPRISE))];
    assert_eq!(
        associate(&s, &ms, API)[0].association,
        Association::Ambiguous { count: 2 }
    );
    ms.extend([machine("c", Some(REPO)), machine("d", Some(REPO))]);
    assert_eq!(
        associate(&s, &ms, API)[0].association,
        Association::Ambiguous { count: 2 }
    );
}

#[test]
fn disconnected_is_stale_until_removed() {
    let s = snapshot(vec![job(1, Status::Running)]);
    let mut ms = [machine("m", None)];
    ms[0].connection = Connection::Connecting;
    assert_eq!(
        associate(&s, &ms, API)[0].association,
        matched("m", true, true)
    );
    ms[0].removed = true;
    assert!(associate(&s, &ms, API).is_empty());
}

#[test]
fn reverse_requires_busy_and_exactly_one_running_job() {
    let mut ms = [machine("m", None)];
    for count in 0..=2 {
        let mut jobs = vec![job(0, Status::Passed)];
        jobs.extend((1..=count).map(|i| job(i, Status::Running)));
        let links = associate(&snapshot(jobs), &ms, API);
        assert_eq!(links.len(), count as usize + 1);
        for link in links {
            assert_eq!(link.target, DetailTarget::Pr(7));
            assert_eq!(
                link.association,
                matched("m", false, count == 1 && link.job_id == 1)
            );
        }
    }
    ms[0].sample.as_mut().unwrap().runners[0].state = Some(RunnerState::Idle);
    assert_eq!(
        associate(&snapshot(vec![job(1, Status::Running)]), &ms, API)[0].association,
        matched("m", false, false)
    );
}

#[test]
fn actions_link_both_ways_and_shared_jobs_prefer_the_pr() {
    let mut s = snapshot(vec![job(8, Status::Running)]);
    let machines = [machine("m", None)];
    s.repos[0].actions = s.repos[0].prs[0].runs.clone();
    let links = associate(&s, &machines, API);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].target, DetailTarget::Pr(7));
    assert_eq!(links[0].association, matched("m", false, true));
    s.repos[0].prs.clear();
    let links = associate(&s, &machines, API);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].target, DetailTarget::Action(1));
    for (target, json) in [
        (DetailTarget::Action(1), json!({"action":1})),
        (DetailTarget::Pr(7), json!({"pr":7})),
    ] {
        assert_eq!(serde_json::to_value(target).unwrap(), json);
        assert_eq!(
            serde_json::from_value::<DetailTarget>(json).unwrap(),
            target
        );
    }
    assert_eq!(links[0].association, matched("m", false, true));
}
