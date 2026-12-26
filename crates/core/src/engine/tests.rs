use super::*;
use crate::{Branch, Job, NotificationKind, PullRequest, Status, User, WorkflowRun};
use std::collections::BTreeMap;
use NotificationKind::*;

fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_700_000_000 + seconds, 0).unwrap()
}

fn repo(name: &str) -> RepoId {
    RepoId::new("acme", name)
}

fn pull(number: u64, sha: &str) -> PullRequest {
    PullRequest {
        number,
        title: format!("PR {number}"),
        draft: false,
        created_at: None,
        updated_at: None,
        html_url: None,
        head: Branch {
            sha: sha.into(),
            ref_: None,
        },
        user: Some(User {
            login: "alice".into(),
        }),
    }
}

fn run(id: u64, status: &str, conclusion: Option<&str>) -> WorkflowRun {
    WorkflowRun {
        id,
        name: None,
        workflow_id: Some(id),
        run_number: Some(1),
        run_attempt: Some(1),
        event: None,
        status: Some(status.into()),
        conclusion: conclusion.map(Into::into),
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

fn running(id: u64) -> WorkflowRun {
    run(id, "in_progress", None)
}

fn passed(id: u64) -> WorkflowRun {
    run(id, "completed", Some("success"))
}

fn failed(id: u64) -> WorkflowRun {
    run(id, "completed", Some("failure"))
}

fn job(id: u64) -> Job {
    Job {
        id,
        run_id: None,
        name: None,
        status: Some("in_progress".into()),
        conclusion: None,
        started_at: None,
        completed_at: None,
        html_url: None,
        runner_name: Some("ci-1".into()),
        steps: Vec::new(),
    }
}

fn limited(until: i64) -> GitHubError {
    GitHubError::RateLimited {
        retry_at: at(until),
    }
}

/// An engine together with a pretend GitHub that answers instantly.
struct Sim {
    engine: Engine,
    now: i64,
    in_flight: Vec<(RequestId, Request)>,
    /// Every request with the second at which it was sent.
    sent: Vec<(i64, String)>,
    actions: Result<Vec<WorkflowRun>, GitHubError>,
    action_notes: Vec<Notification>,
    notes: Vec<(i64, u64, NotificationKind)>,
    lists: Vec<(u64, Result<AvailableRepos, GitHubError>)>,
    logs: Vec<(u64, Result<JobLog, GitHubError>)>,
    cancelled: Vec<RequestId>,
    published: Vec<Snapshot>,
    login: Result<String, GitHubError>,
    pulls: BTreeMap<String, Result<Vec<PullRequest>, GitHubError>>,
    runs: BTreeMap<String, Result<Vec<WorkflowRun>, GitHubError>>,
    jobs: BTreeMap<u64, Result<Vec<Job>, GitHubError>>,
    quota: Option<RateLimitInfo>,
}

impl Sim {
    fn new() -> Self {
        Self {
            engine: Engine::new(),
            now: 0,
            in_flight: Vec::new(),
            sent: Vec::new(),
            actions: Ok(vec![]),
            action_notes: vec![],
            notes: Vec::new(),
            lists: Vec::new(),
            logs: Vec::new(),
            cancelled: Vec::new(),
            published: Vec::new(),
            login: Ok("alice".into()),
            pulls: BTreeMap::new(),
            runs: BTreeMap::new(),
            jobs: BTreeMap::new(),
            quota: None,
        }
    }

    /// One repository "a" with PR 1 whose runs are given, polled once.
    fn watching(runs: Vec<WorkflowRun>) -> Self {
        let mut sim = Self::new();
        sim.set_pulls("a", vec![pull(1, "s1")]);
        sim.set_runs("s1", runs);
        sim.start(&["a"]);
        sim.sent.clear();
        sim
    }

    fn set_pulls(&mut self, repo: &str, pulls: Vec<PullRequest>) {
        self.pulls.insert(repo.into(), Ok(pulls));
    }

    fn set_runs(&mut self, sha: &str, runs: Vec<WorkflowRun>) {
        self.runs.insert(sha.into(), Ok(runs));
    }

    fn start(&mut self, repos: &[&str]) {
        for name in repos {
            self.command(Command::AddRepo(repo(name)));
        }
        self.command(Command::SetToken(Token::new("secret")));
        self.answer();
    }

    fn command(&mut self, command: Command) {
        let effects = self.engine.handle_command(at(self.now), command);
        self.absorb(effects);
    }

    fn absorb(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Discovered(_) => {}
                Effect::UseToken(_) => {}
                Effect::Send(id, request) => {
                    let text = match &request {
                        Request::User => "user".into(),
                        Request::Pulls { repo } => format!("pulls {}", repo.name),
                        Request::Actions { repo } => format!("actions {}", repo.name),
                        Request::Runs { sha, .. } => format!("runs {sha}"),
                        Request::Jobs { run_id, .. } => format!("jobs {run_id}"),
                        Request::OwnedRepos => "owned repos".into(),
                        Request::AvailableRepos => "available repos".into(),
                        Request::Log { job_id, .. } => format!("log {job_id}"),
                    };
                    self.sent.push((self.now, text));
                    self.in_flight.push((id, request));
                    assert!(self.in_flight.len() <= MAX_IN_FLIGHT);
                }
                Effect::Cancel(id) => {
                    self.in_flight.retain(|(other, _)| *other != id);
                    self.cancelled.push(id);
                }
                Effect::Notify(note @ Notification::Action { .. }) => self.action_notes.push(note),
                Effect::Notify(Notification::Pr { event, .. }) => {
                    self.notes.push((self.now, event.number, event.kind));
                }
                Effect::Publish(snapshot) => self.published.push(snapshot),
                Effect::DeliverRepos { ticket, result } => self.lists.push((ticket, result)),
                Effect::DeliverLog { ticket, result } => self.logs.push((ticket, result)),
            }
        }
    }

    fn reply(&self, request: &Request) -> Result<Response, GitHubError> {
        Ok(match request {
            Request::User => Response::User(User {
                login: self.login.clone()?,
            }),
            Request::Pulls { repo } => {
                Response::Pulls(self.pulls.get(&repo.name).cloned().unwrap_or(Ok(vec![]))?)
            }
            Request::Actions { .. } => Response::Actions(self.actions.clone()?),
            Request::Runs { sha, .. } => {
                Response::Runs(self.runs.get(sha).cloned().unwrap_or(Ok(vec![]))?)
            }
            Request::Jobs { run_id, .. } => Response::Jobs(
                self.jobs
                    .get(run_id)
                    .cloned()
                    .unwrap_or_else(|| Ok(vec![job(run_id * 10)]))?,
            ),
            Request::OwnedRepos => Response::OwnedRepos(vec![]),
            Request::AvailableRepos => Response::AvailableRepos(Default::default()),
            Request::Log { job_id, .. } => Response::Log(JobLog {
                text: format!("log {job_id}"),
                truncated: false,
            }),
        })
    }

    fn respond(&mut self, id: RequestId, result: Result<Response, GitHubError>) {
        self.in_flight.retain(|(other, _)| *other != id);
        let effects = self
            .engine
            .handle_response(at(self.now), id, result, self.quota.clone());
        self.absorb(effects);
    }

    fn answer_one(&mut self) {
        let (id, request) = self.in_flight[0].clone();
        let result = self.reply(&request);
        self.respond(id, result);
    }

    /// Answers requests until none are left.
    fn answer(&mut self) {
        while !self.in_flight.is_empty() {
            self.answer_one();
        }
    }

    /// Lets time pass, waking the engine exactly when it asks for it.
    fn run_to(&mut self, end: i64) {
        while let Some(wake) = self.engine.next_wakeup().filter(|wake| *wake <= at(end)) {
            self.now = self.now.max((wake - at(0)).num_seconds());
            let before = self.sent.len();
            let effects = self.engine.tick(at(self.now));
            self.absorb(effects);
            self.answer();
            assert!(
                self.sent.len() > before || self.engine.next_wakeup() != Some(wake),
                "woke up at {} for nothing",
                self.now
            );
        }
        self.now = end;
    }

    /// Seconds at which a request was sent.
    fn times(&self, request: &str) -> Vec<i64> {
        self.sent
            .iter()
            .filter(|(_, text)| text == request)
            .map(|(time, _)| *time)
            .collect()
    }

    fn sent_now(&self) -> Vec<&str> {
        self.sent.iter().map(|(_, text)| text.as_str()).collect()
    }

    fn repo_view(&self, index: usize) -> &RepoView {
        &self.engine.snapshot().repos[index]
    }

    fn pr(&self) -> &PrView {
        &self.repo_view(0).prs[0]
    }
}

// Authentication

#[test]
fn nothing_is_requested_without_a_token() {
    let mut sim = Sim::new();
    sim.command(Command::AddRepo(repo("a")));
    sim.command(Command::Refresh);
    sim.run_to(1000);
    assert_eq!(sim.sent, []);
    assert_eq!(sim.engine.next_wakeup(), None);
}

#[test]
fn polling_starts_after_the_token_is_verified() {
    let mut sim = Sim::new();
    sim.command(Command::AddRepo(repo("a")));
    let effects = sim
        .engine
        .handle_command(at(0), Command::SetToken(Token::new("secret")));
    assert_eq!(effects[0], Effect::UseToken(Some(Token::new("secret"))));
    sim.absorb(effects);
    assert_eq!(sim.sent_now(), ["user"]);
    assert_eq!(
        sim.engine.snapshot().auth,
        AuthView::Verifying { error: None }
    );
    sim.answer();
    assert_eq!(sim.sent_now(), ["user", "pulls a", "actions a"]);
    assert_eq!(
        sim.engine.snapshot().auth,
        AuthView::Valid {
            login: "alice".into()
        }
    );
}

#[test]
fn token_check_is_retried_with_backoff() {
    let mut sim = Sim::new();
    sim.login = Err(GitHubError::Network);
    sim.start(&["a"]);
    sim.run_to(1000);
    assert_eq!(sim.times("user"), [0, 10, 30, 70, 150, 310, 610, 910]);
    assert_eq!(
        sim.engine.snapshot().auth,
        AuthView::Verifying {
            error: Some(ErrorKind::Network)
        }
    );
    sim.login = Ok("alice".into());
    sim.command(Command::Refresh);
    sim.answer();
    assert_eq!(sim.times("pulls a"), [1000]);
}

#[test]
fn unauthorized_stops_everything_until_a_new_token() {
    let mut sim = Sim::watching(vec![running(1)]);
    sim.pulls.insert("a".into(), Err(GitHubError::Unauthorized));
    sim.run_to(60);
    sim.sent.clear();
    sim.command(Command::Refresh);
    sim.run_to(5000);
    assert_eq!(sim.sent, []);
    assert_eq!(sim.engine.next_wakeup(), None);
    assert_eq!(sim.engine.snapshot().auth, AuthView::Invalid);
    assert_eq!(sim.repo_view(0).error, Some(ErrorKind::Unauthorized));
    assert_eq!(sim.repo_view(0).prs.len(), 1, "old data stays visible");

    sim.set_pulls("a", vec![pull(1, "s1")]);
    sim.command(Command::SetToken(Token::new("new")));
    sim.answer();
    assert_eq!(
        sim.sent_now(),
        ["user", "pulls a", "actions a", "runs s1", "jobs 1"]
    );
}

#[test]
fn old_token_results_do_not_touch_the_new_token() {
    let mut sim = Sim::new();
    sim.command(Command::AddRepo(repo("a")));
    sim.command(Command::SetToken(Token::new("old")));
    let old = sim.in_flight[0].0;
    sim.command(Command::SetToken(Token::new("new")));
    assert_eq!(sim.cancelled, [old]);
    sim.respond(old, Err(GitHubError::Unauthorized));
    assert_eq!(
        sim.engine.snapshot().auth,
        AuthView::Verifying { error: None }
    );
    sim.answer();
    assert_eq!(sim.times("pulls a"), [0]);
}

#[test]
fn changing_the_token_forgets_data_and_notifies_nothing() {
    let mut sim = Sim::watching(vec![running(1)]);
    sim.set_runs("s1", vec![failed(1)]);
    sim.command(Command::SetToken(Token::new("new")));
    assert!(!sim.repo_view(0).loaded);
    assert_eq!(sim.repo_view(0).prs, []);
    sim.answer();
    assert_eq!(sim.pr().status, Status::Failed);
    assert_eq!(sim.notes, []);
}

#[test]
fn clearing_the_token_stops_polling() {
    let mut sim = Sim::watching(vec![running(1)]);
    let effects = sim.engine.handle_command(at(1), Command::ClearToken);
    assert_eq!(effects[0], Effect::UseToken(None));
    sim.run_to(1000);
    assert_eq!(sim.sent, []);
    assert_eq!(sim.engine.snapshot().auth, AuthView::Missing);
}

#[test]
fn secrets_stay_out_of_debug_output_and_snapshots() {
    let mut sim = Sim::new();
    let command = Command::SetToken(Token::new("hunter2"));
    assert!(!format!("{command:?}").contains("hunter2"));
    let effects = sim.engine.handle_command(at(0), command);
    assert!(!format!("{effects:?}").contains("hunter2"));
    let json = serde_json::to_string(sim.engine.snapshot()).unwrap();
    assert!(!json.contains("hunter2"));
}

// Intervals

#[test]
fn idle_repository_is_polled_every_minute() {
    let mut sim = Sim::watching(vec![passed(1)]);
    sim.run_to(180);
    assert_eq!(sim.times("pulls a"), [60, 120, 180]);
    assert_eq!(sim.times("runs s1"), [60, 120, 180]);
    assert!(sim.times("jobs 1").is_empty());
}

#[test]
fn moving_ci_is_polled_every_ten_seconds() {
    for status in ["in_progress", "queued", "waiting"] {
        let mut sim = Sim::watching(vec![run(1, status, None)]);
        sim.run_to(65);
        assert_eq!(sim.times("runs s1"), [10, 20, 30, 40, 50, 60], "{status}");
        assert_eq!(sim.times("jobs 1"), [10, 20, 30, 40, 50, 60], "{status}");
        assert_eq!(sim.times("pulls a"), [60], "{status}");
    }
}

#[test]
fn only_moving_pull_requests_are_polled_often() {
    let mut sim = Sim::new();
    sim.set_pulls("a", vec![pull(1, "s1"), pull(2, "s2")]);
    sim.set_runs("s1", vec![running(1)]);
    sim.set_runs("s2", vec![passed(2)]);
    sim.start(&["a"]);
    sim.run_to(60);
    assert_eq!(sim.times("runs s1"), [0, 10, 20, 30, 40, 50, 60]);
    assert_eq!(sim.times("runs s2"), [0, 60]);
}

#[test]
fn interval_counts_from_the_end_of_a_refresh() {
    let mut sim = Sim::watching(vec![passed(1)]);
    sim.now = 60;
    let effects = sim.engine.tick(at(60));
    sim.absorb(effects);
    assert_eq!(sim.engine.next_wakeup(), None, "waiting for the response");
    sim.now = 85;
    sim.answer();
    assert_eq!(sim.engine.next_wakeup(), Some(at(145)));
}

#[test]
fn repositories_are_polled_independently() {
    let mut sim = Sim::watching(vec![passed(1)]);
    sim.now = 20;
    sim.command(Command::AddRepo(repo("b")));
    sim.answer();
    sim.run_to(140);
    assert_eq!(sim.times("pulls a"), [60, 120]);
    assert_eq!(sim.times("pulls b"), [20, 80, 140]);
}

#[test]
fn sleeping_through_many_intervals_refreshes_once() {
    let mut sim = Sim::watching(vec![running(1)]);
    sim.now = 36_000;
    let effects = sim.engine.tick(at(36_000));
    sim.absorb(effects);
    sim.answer();
    assert_eq!(sim.times("pulls a"), [36_000]);
    assert_eq!(sim.times("runs s1"), [36_000]);
}

#[test]
fn clock_set_back_does_not_stall_polling() {
    let mut sim = Sim::watching(vec![passed(1)]);
    sim.now = -36_000;
    let effects = sim.engine.tick(at(-36_000));
    sim.absorb(effects);
    assert_eq!(sim.sent_now(), ["pulls a", "actions a"]);
}

#[test]
fn low_quota_slows_polling_down_until_it_resets() {
    let quota = |remaining| {
        Some(RateLimitInfo {
            limit: Some(5000),
            remaining: Some(remaining),
            reset: Some(at(1000)),
        })
    };
    let mut sim = Sim::new();
    sim.set_pulls("a", vec![pull(1, "s1")]);
    sim.set_runs("s1", vec![running(1)]);
    sim.quota = quota(499);
    sim.start(&["a"]);
    sim.run_to(300);
    assert_eq!(sim.times("pulls a"), [0, 300]);
    assert_eq!(sim.times("runs s1"), [0, 50, 100, 150, 200, 250, 300]);

    let mut enough = Sim::new();
    enough.quota = quota(500);
    enough.start(&["a"]);
    enough.run_to(60);
    assert_eq!(enough.times("pulls a"), [0, 60]);

    let mut reset = Sim::new();
    reset.now = 1000;
    reset.quota = quota(0);
    reset.start(&["a"]);
    reset.run_to(1060);
    assert_eq!(reset.times("pulls a"), [1000, 1060]);
}

// Manual refresh and concurrency

#[test]
fn manual_refresh_runs_immediately() {
    let mut sim = Sim::watching(vec![passed(1)]);
    sim.now = 5;
    sim.command(Command::Refresh);
    sim.answer();
    assert_eq!(sim.sent_now(), ["pulls a", "actions a", "runs s1"]);
    assert_eq!(sim.engine.next_wakeup(), Some(at(65)));
}

#[test]
fn refreshes_requested_during_a_refresh_are_merged() {
    let mut sim = Sim::watching(vec![passed(1)]);
    for _ in 0..3 {
        sim.command(Command::Refresh);
    }
    assert_eq!(sim.sent_now(), ["pulls a", "actions a"]);
    sim.answer();
    let effects = sim.engine.tick(at(0));
    sim.absorb(effects);
    sim.answer();
    assert_eq!(
        sim.sent_now(),
        [
            "pulls a",
            "actions a",
            "runs s1",
            "pulls a",
            "actions a",
            "runs s1"
        ]
    );
    assert_eq!(sim.engine.next_wakeup(), Some(at(60)));
}

#[test]
fn at_most_four_requests_are_in_flight() {
    let mut sim = Sim::new();
    let names = ["a", "b", "c", "d", "e", "f"];
    sim.start(&[]);
    for name in names {
        sim.command(Command::AddRepo(repo(name)));
    }
    assert_eq!(sim.in_flight.len(), 4);
    assert_eq!(
        sim.sent_now(),
        ["user", "pulls a", "actions a", "pulls b", "actions b"]
    );

    // Commands still work while every slot is taken.
    sim.command(Command::SetOnlyMine(true));
    assert!(sim.engine.snapshot().only_mine);
    sim.command(Command::FetchLog {
        repo: repo("a"),
        job_id: 9,
        ticket: 1,
    });
    assert_eq!(sim.in_flight.len(), 4);

    // The log someone is waiting for goes first.
    sim.answer_one();
    assert_eq!(sim.sent.last().unwrap().1, "log 9");
    sim.answer();
    assert!(sim.sent_now().contains(&"pulls f"));
}

#[test]
fn removing_a_repository_cancels_its_requests() {
    let mut sim = Sim::new();
    sim.start(&[]);
    for name in ["a", "b", "c", "d", "e"] {
        sim.command(Command::AddRepo(repo(name)));
    }
    let removed = sim.in_flight[0].0;
    let action = sim.in_flight[1].0;
    sim.command(Command::RemoveRepo(RepoId::new("ACME", "A")));
    assert_eq!(sim.cancelled, [removed, action]);
    assert_eq!(
        sim.sent_now()[5..],
        ["pulls c", "actions c"],
        "both slots are reused"
    );
    sim.respond(removed, Ok(Response::Pulls(vec![pull(1, "s1")])));
    sim.answer();
    assert_eq!(sim.engine.snapshot().repos.len(), 4);
    assert!(sim.times("runs s1").is_empty());
}

#[test]
fn adding_a_known_repository_changes_nothing() {
    let mut sim = Sim::watching(vec![passed(1)]);
    sim.command(Command::AddRepo(RepoId::new("Acme", "A")));
    assert_eq!(sim.engine.snapshot().repos.len(), 1);
    assert_eq!(sim.sent, []);
}

// Errors

#[test]
fn network_errors_back_off_and_recover() {
    for error in [GitHubError::Network, GitHubError::Server(502)] {
        let mut sim = Sim::watching(vec![passed(1)]);
        sim.pulls.insert("a".into(), Err(error));
        sim.run_to(1000);
        assert_eq!(
            sim.times("pulls a"),
            [60, 70, 90, 130, 210, 370, 670, 970],
            "10 s doubling up to 5 min"
        );
        assert_eq!(sim.repo_view(0).prs.len(), 1, "old data stays visible");
        assert!(sim.repo_view(0).error.is_some());

        sim.set_pulls("a", vec![pull(1, "s1")]);
        sim.sent.clear();
        sim.run_to(1330);
        assert_eq!(sim.times("pulls a"), [1270, 1330], "back to normal");
        assert_eq!(sim.repo_view(0).error, None);

        sim.pulls.insert("a".into(), Err(GitHubError::Network));
        sim.sent.clear();
        sim.run_to(1420);
        assert_eq!(
            sim.times("pulls a"),
            [1390, 1400, 1420],
            "backoff restarted"
        );
        assert_eq!(sim.notes, []);
    }
}

#[test]
fn denied_repository_is_retried_every_five_minutes_without_affecting_others() {
    for error in [GitHubError::Forbidden, GitHubError::NotFound] {
        let mut sim = Sim::new();
        sim.pulls.insert("a".into(), Err(error.clone()));
        sim.start(&["a", "b"]);
        sim.run_to(600);
        assert_eq!(sim.times("pulls a"), [0, 300, 600]);
        assert_eq!(sim.times("pulls b").len(), 11);
        assert_eq!(sim.repo_view(0).error, Some((&error).into()));
        assert_eq!(sim.repo_view(1).error, None);
    }
}

#[test]
fn failed_runs_request_keeps_old_data_and_is_not_a_transition() {
    let mut sim = Sim::watching(vec![running(1)]);
    sim.runs.insert("s1".into(), Err(GitHubError::Network));
    sim.run_to(10);
    assert_eq!(sim.pr().status, Status::Running);
    assert_eq!(sim.pr().error, Some(ErrorKind::Network));
    sim.set_runs("s1", vec![running(1)]);
    sim.run_to(20);
    assert_eq!(sim.pr().error, None);
    assert_eq!(sim.notes, []);
}

#[test]
fn one_failing_pull_request_does_not_hide_the_others() {
    let mut sim = Sim::new();
    sim.set_pulls("a", vec![pull(1, "s1"), pull(2, "s2")]);
    sim.set_runs("s1", vec![running(1)]);
    sim.set_runs("s2", vec![running(2)]);
    sim.start(&["a"]);
    sim.runs.insert("s1".into(), Err(GitHubError::Network));
    sim.set_runs("s2", vec![failed(2)]);
    sim.run_to(10);
    assert_eq!(sim.notes, [(10, 2, CiFailed)]);
}

#[test]
fn deleted_run_does_not_block_the_repository() {
    let mut sim = Sim::watching(vec![running(1)]);
    sim.jobs.insert(1, Err(GitHubError::NotFound));
    sim.run_to(20);
    assert_eq!(sim.times("runs s1"), [10, 20]);
    assert_eq!(sim.repo_view(0).error, None);
    assert_eq!(sim.pr().runs[0].jobs_error, Some(ErrorKind::NotFound));
}

// Rate limit

#[test]
fn rate_limit_pauses_every_repository_and_manual_refresh() {
    let mut sim = Sim::new();
    sim.set_pulls("a", vec![pull(1, "s1")]);
    sim.set_runs("s1", vec![running(1)]);
    sim.start(&["a", "b"]);
    sim.runs.insert("s1".into(), Err(limited(500)));
    sim.run_to(10);
    sim.sent.clear();
    assert_eq!(
        sim.engine.snapshot().rate_limited_until,
        Some(at(500)),
        "shown to the user"
    );
    assert_eq!(sim.repo_view(0).error, Some(ErrorKind::RateLimited));
    sim.command(Command::Refresh);
    assert_eq!(sim.engine.next_wakeup(), Some(at(500)));
    sim.set_runs("s1", vec![running(1)]);
    sim.run_to(500);
    assert_eq!(sim.times("pulls a"), [500]);
    assert_eq!(sim.times("pulls b"), [500]);
    assert_eq!(sim.engine.snapshot().rate_limited_until, None);
    assert_eq!(sim.repo_view(0).error, None);
    assert_eq!(sim.notes, []);
}

#[test]
fn rate_limit_cancels_requests_in_flight() {
    let mut sim = Sim::new();
    sim.start(&[]);
    for name in ["a", "b", "c", "d", "e"] {
        sim.command(Command::AddRepo(repo(name)));
    }
    let ids: Vec<_> = sim.in_flight.iter().map(|(id, _)| *id).collect();
    sim.respond(ids[0], Err(limited(100)));
    assert_eq!(sim.cancelled, ids[1..]);
    assert!(sim.times("pulls e").is_empty());
    sim.respond(ids[1], Err(limited(9000)));
    assert_eq!(sim.engine.snapshot().rate_limited_until, Some(at(100)));
}

#[test]
fn rate_limit_in_the_past_still_pauses_briefly() {
    let mut sim = Sim::new();
    sim.pulls.insert("a".into(), Err(limited(-100)));
    sim.start(&["a"]);
    sim.run_to(35);
    assert_eq!(sim.times("pulls a"), [0, 10, 20, 30]);
}

#[test]
fn rate_limited_token_check_resumes_later() {
    let mut sim = Sim::new();
    sim.login = Err(limited(100));
    sim.start(&["a"]);
    sim.login = Ok("alice".into());
    sim.command(Command::Refresh);
    sim.run_to(100);
    assert_eq!(sim.times("user"), [0, 100]);
    assert_eq!(sim.times("pulls a"), [100]);
}

// Pull requests, runs and jobs

#[test]
fn new_head_commit_replaces_old_runs() {
    let mut sim = Sim::watching(vec![failed(1)]);
    sim.set_pulls("a", vec![pull(1, "s2")]);
    sim.set_runs("s2", vec![running(2)]);
    sim.now = 60;
    let effects = sim.engine.tick(at(60));
    sim.absorb(effects);
    sim.answer_one();
    assert_eq!(sim.pr().head_sha, "s2");
    assert!(!sim.pr().loaded, "old results are not shown for new code");
    assert_eq!(sim.pr().runs, []);
    sim.answer();
    assert!(sim.times("runs s1").is_empty());
    assert_eq!(sim.pr().status, Status::Running);
    assert_eq!(sim.notes, [(60, 1, CiStarted)]);
}

#[test]
fn jobs_are_fetched_while_running_and_once_after() {
    let mut sim = Sim::watching(vec![running(1)]);
    assert_eq!(
        sim.pr().runs[0].jobs.as_ref().unwrap()[0].runner_name,
        Some("ci-1".into())
    );
    sim.set_runs("s1", vec![failed(1)]);
    sim.run_to(200);
    assert_eq!(sim.times("jobs 1"), [10]);
}

#[test]
fn new_attempt_drops_the_jobs_of_the_old_one() {
    let mut sim = Sim::watching(vec![running(1)]);
    let mut rerun = running(1);
    rerun.run_attempt = Some(2);
    sim.set_runs("s1", vec![rerun]);
    sim.jobs.insert(1, Err(GitHubError::Network));
    sim.run_to(10);
    assert_eq!(sim.pr().runs[0].jobs, None);
}

#[test]
fn opening_a_pull_request_loads_its_finished_jobs_once() {
    let mut sim = Sim::watching(vec![passed(1)]);
    let open = Command::OpenDetail {
        repo: repo("a"),
        target: DetailTarget::Pr(1),
    };
    sim.command(open.clone());
    sim.command(open.clone());
    assert_eq!(sim.sent_now(), ["jobs 1"], "no duplicate request");
    sim.answer();
    sim.command(open);
    sim.run_to(120);
    assert_eq!(sim.times("jobs 1"), [0]);

    sim.command(Command::CloseDetail);
    sim.set_runs("s1", vec![passed(1), passed(2)]);
    sim.run_to(180);
    assert!(sim.times("jobs 2").is_empty());
}

#[test]
fn only_the_latest_run_of_a_workflow_counts() {
    let mut old = failed(1);
    old.workflow_id = Some(7);
    let mut new = passed(2);
    new.workflow_id = Some(7);
    new.run_number = Some(2);
    let sim = Sim::watching(vec![old, new]);
    assert_eq!(sim.pr().status, Status::Passed);
    assert_eq!(sim.pr().runs.len(), 1);
}

// Notifications

#[test]
fn first_refresh_is_silent_and_later_changes_are_announced() {
    let mut sim = Sim::watching(vec![failed(1)]);
    assert_eq!(sim.notes, []);
    sim.set_pulls("a", vec![pull(1, "s1"), pull(2, "s2")]);
    sim.set_runs("s2", vec![failed(2)]);
    sim.run_to(60);
    assert_eq!(sim.notes, [(60, 2, NewPr), (60, 2, CiFailed)]);
}

#[test]
fn added_repository_has_its_own_silent_baseline() {
    let mut sim = Sim::watching(vec![passed(1)]);
    sim.set_pulls("b", vec![pull(5, "s5")]);
    sim.set_runs("s5", vec![failed(5)]);
    sim.command(Command::AddRepo(repo("b")));
    sim.answer();
    assert_eq!(sim.repo_view(1).prs[0].status, Status::Failed);
    assert_eq!(sim.notes, []);
}

#[test]
fn pass_is_confirmed_ten_seconds_later() {
    let mut sim = Sim::watching(vec![running(1)]);
    sim.set_runs("s1", vec![passed(1)]);
    sim.run_to(59);
    assert_eq!(sim.times("runs s1"), [10, 20]);
    assert_eq!(sim.notes, [(20, 1, CiPassed)]);
}

#[test]
fn follow_up_workflow_prevents_an_early_pass() {
    let mut sim = Sim::watching(vec![running(1)]);
    sim.set_runs("s1", vec![passed(1)]);
    sim.run_to(10);
    sim.set_runs("s1", vec![passed(1), running(2)]);
    sim.run_to(20);
    sim.set_runs("s1", vec![passed(1), passed(2)]);
    sim.run_to(59);
    assert_eq!(sim.notes, [(20, 1, CiStarted), (40, 1, CiPassed)]);
}

#[test]
fn failure_is_announced_at_once() {
    let mut sim = Sim::watching(vec![running(1)]);
    sim.set_runs("s1", vec![failed(1)]);
    sim.run_to(200);
    assert_eq!(sim.notes, [(10, 1, CiFailed)]);
}

#[test]
fn recovery_from_errors_is_silent() {
    let mut sim = Sim::watching(vec![failed(1)]);
    sim.pulls.insert("a".into(), Err(GitHubError::Network));
    sim.run_to(100);
    sim.set_pulls("a", vec![pull(1, "s1")]);
    sim.run_to(400);
    assert_eq!(sim.repo_view(0).error, None);
    assert_eq!(sim.notes, []);
}

#[test]
fn closed_pull_request_disappears_silently() {
    let mut sim = Sim::watching(vec![running(1)]);
    sim.set_pulls("a", vec![]);
    sim.run_to(60);
    assert_eq!(sim.repo_view(0).prs, []);
    sim.set_pulls("a", vec![pull(1, "s1")]);
    sim.run_to(120);
    assert_eq!(sim.repo_view(0).prs.len(), 1);
    assert_eq!(sim.notes, []);
}

// Filter

#[test]
fn only_mine_hides_and_does_not_poll_other_authors() {
    let mut other = pull(2, "s2");
    other.user = Some(User {
        login: "bob".into(),
    });
    let mut mine = pull(1, "s1");
    mine.user = Some(User {
        login: "Alice".into(),
    });
    let mut sim = Sim::new();
    sim.command(Command::SetOnlyMine(true));
    sim.set_pulls("a", vec![mine, other]);
    sim.set_runs("s1", vec![passed(1)]);
    sim.set_runs("s2", vec![failed(2)]);
    sim.start(&["a"]);
    assert!(sim.times("runs s2").is_empty());
    assert_eq!(sim.repo_view(0).prs.len(), 1);
    assert_eq!(sim.engine.snapshot().overall, Status::Passed);

    // Showing everything loads the hidden ones, without announcing them.
    sim.command(Command::SetOnlyMine(false));
    sim.answer();
    assert_eq!(sim.times("runs s2"), [0]);
    assert_eq!(sim.repo_view(0).prs.len(), 2);
    assert_eq!(sim.engine.snapshot().overall, Status::Failed);
    sim.command(Command::SetOnlyMine(true));
    sim.answer();
    assert_eq!(sim.notes, []);
}

#[test]
fn available_repos_do_not_change_polling_or_notifications() {
    let mut sim = Sim::watching(vec![passed(1)]);
    let before = sim.engine.snapshot().clone();
    sim.command(Command::ListAvailableRepos { ticket: 1 });
    sim.answer();
    sim.command(Command::ListAvailableRepos { ticket: 2 });
    sim.respond(sim.in_flight[0].0, Err(GitHubError::Unauthorized));
    assert_eq!(
        sim.lists,
        [
            (1, Ok(AvailableRepos::default())),
            (2, Err(GitHubError::Unauthorized))
        ]
    );
    assert_eq!(sim.engine.snapshot(), &before);
    sim.run_to(120);
    assert_eq!(sim.times("pulls a"), [60, 120]);
    assert_eq!(sim.times("available repos"), [0, 0]);
    assert!(sim.notes.is_empty());
}

// Logs

#[test]
fn logs_are_delivered_with_their_ticket() {
    let mut sim = Sim::watching(vec![passed(1)]);
    sim.command(Command::FetchLog {
        repo: repo("a"),
        job_id: 9,
        ticket: 42,
    });
    sim.answer();
    assert_eq!(
        sim.logs,
        [(
            42,
            Ok(JobLog {
                text: "log 9".into(),
                truncated: false
            })
        )]
    );
}

#[test]
fn log_errors_do_not_affect_polling() {
    for error in [
        GitHubError::Unauthorized,
        GitHubError::NotFound,
        GitHubError::Server(403),
        GitHubError::Network,
    ] {
        let mut sim = Sim::watching(vec![passed(1)]);
        sim.command(Command::FetchLog {
            repo: repo("a"),
            job_id: 9,
            ticket: 1,
        });
        let id = sim.in_flight[0].0;
        sim.respond(id, Err(error.clone()));
        assert_eq!(sim.logs, [(1, Err(error))]);
        assert_eq!(sim.repo_view(0).error, None);
        sim.run_to(60);
        assert_eq!(sim.times("pulls a"), [60]);
    }
}

#[test]
fn rate_limited_log_pauses_polling() {
    let mut sim = Sim::watching(vec![passed(1)]);
    let fetch = |ticket| Command::FetchLog {
        repo: repo("a"),
        job_id: 9,
        ticket,
    };
    sim.command(fetch(1));
    sim.command(fetch(2));
    let id = sim.in_flight[0].0;
    sim.respond(id, Err(limited(300)));
    sim.command(fetch(3));
    assert_eq!(
        sim.logs,
        [
            (1, Err(limited(300))),
            (2, Err(limited(300))),
            (3, Err(limited(300)))
        ]
    );
    sim.run_to(300);
    assert_eq!(sim.times("pulls a"), [300]);
}

#[test]
fn logs_are_answered_when_they_can_no_longer_arrive() {
    let fetch = Command::FetchLog {
        repo: repo("a"),
        job_id: 9,
        ticket: 1,
    };
    let mut no_token = Sim::new();
    no_token.command(fetch.clone());
    assert_eq!(no_token.logs, [(1, Err(GitHubError::Unauthorized))]);

    for command in [
        Command::RemoveRepo(repo("a")),
        Command::SetToken(Token::new("new")),
        Command::ClearToken,
    ] {
        let mut sim = Sim::watching(vec![passed(1)]);
        sim.command(fetch.clone());
        sim.command(command);
        assert_eq!(sim.logs, [(1, Err(GitHubError::Cancelled))]);
    }
}

// Snapshots

#[test]
fn revision_grows_by_one_and_only_with_changes() {
    let mut sim = Sim::watching(vec![passed(1)]);
    let revisions: Vec<_> = sim.published.iter().map(|s| s.revision).collect();
    assert_eq!(revisions, (1..=revisions.len() as u64).collect::<Vec<_>>());
    for pair in sim.published.windows(2) {
        let same = Snapshot {
            revision: pair[1].revision,
            ..pair[0].clone()
        };
        assert_ne!(same, pair[1]);
    }
    let last = sim.engine.snapshot().revision;
    sim.run_to(600);
    assert_eq!(sim.engine.snapshot().revision, last, "nothing changed");
    sim.set_runs("s1", vec![failed(1)]);
    sim.run_to(660);
    assert_eq!(sim.engine.snapshot().revision, last + 1);
}

#[test]
fn snapshot_has_the_shape_the_frontend_expects() {
    let mut sim = Sim::watching(vec![running(1)]);
    sim.pulls.insert("a".into(), Err(GitHubError::NotFound));
    sim.run_to(60);
    let json = serde_json::to_value(sim.engine.snapshot()).unwrap();
    assert_eq!(
        json["auth"],
        serde_json::json!({"state": "valid", "login": "alice"})
    );
    assert_eq!(json["overall"], "running");
    let repo = &json["repos"][0];
    assert_eq!(
        repo["repo"],
        serde_json::json!({"owner": "acme", "name": "a"})
    );
    assert_eq!(repo["error"], "not_found");
    let pr = &repo["prs"][0];
    assert_eq!(pr["head_sha"], "s1");
    assert_eq!(pr["runs"][0]["jobs"][0]["runner_name"], "ci-1");
}

#[test]
fn discovery_polls_without_repos_and_honors_refresh_sleep_and_disable() {
    let mut sim = Sim::new();
    sim.command(Command::SetAutoAdd(Some(1)));
    assert!(sim.sent.is_empty());
    sim.start(&[]);
    sim.run_to(61);
    assert_eq!(sim.times("owned repos"), [0, 60]);
    sim.command(Command::Refresh);
    sim.command(Command::Refresh);
    assert_eq!(sim.in_flight.len(), 1);
    sim.answer();
    sim.now = 1000;
    let effects = sim.engine.tick(at(sim.now));
    sim.absorb(effects);
    sim.answer();
    assert_eq!(sim.times("owned repos"), [0, 60, 61, 61, 1000]);
    sim.command(Command::SetAutoAdd(None));
    sim.command(Command::Refresh);
    sim.run_to(2000);
    assert_eq!(sim.engine.next_wakeup(), None);
    assert_eq!(sim.times("owned repos").len(), 5);
}

#[test]
fn discovery_errors_back_off_independently_and_clear_on_success() {
    let mut sim = Sim::watching(vec![passed(1)]);
    let status = sim.engine.snapshot().overall;
    sim.command(Command::SetAutoAdd(Some(1)));
    sim.respond(sim.in_flight[0].0, Err(GitHubError::Network));
    assert_eq!(sim.engine.next_wakeup(), Some(at(10)));
    sim.now = 10;
    let effects = sim.engine.tick(at(10));
    sim.absorb(effects);
    sim.respond(sim.in_flight[0].0, Err(GitHubError::Network));
    assert_eq!(sim.engine.next_wakeup(), Some(at(30)));
    assert_eq!(
        sim.engine.snapshot().auto_add_error,
        Some(ErrorKind::Network)
    );
    assert_eq!(sim.engine.snapshot().repos[0].error, None);
    assert_eq!(sim.engine.snapshot().overall, status);

    assert!(sim.notes.is_empty());
    sim.command(Command::Refresh);
    sim.answer();
    assert_eq!(sim.times("pulls a"), [10]);
    assert_eq!(sim.engine.snapshot().auto_add_error, None);
    sim.quota = Some(RateLimitInfo {
        limit: Some(100),
        remaining: Some(9),
        reset: Some(at(500)),
    });
    sim.command(Command::Refresh);
    sim.answer();
    assert_eq!(sim.engine.next_wakeup(), Some(at(310)));
}

#[test]
fn discovery_obeys_global_pause_and_invalid_token() {
    let mut sim = Sim::new();
    sim.start(&[]);
    sim.command(Command::SetAutoAdd(Some(1)));
    sim.respond(sim.in_flight[0].0, Err(limited(90)));
    assert_eq!(
        sim.engine.snapshot().auto_add_error,
        Some(ErrorKind::RateLimited)
    );
    sim.command(Command::Refresh);
    sim.run_to(89);
    assert_eq!(sim.times("owned repos"), [0]);
    sim.run_to(90);
    assert_eq!(sim.times("owned repos"), [0, 90]);
    sim.command(Command::Refresh);
    sim.respond(sim.in_flight[0].0, Err(GitHubError::Unauthorized));
    assert_eq!(sim.engine.snapshot().auth, AuthView::Invalid);
    sim.command(Command::Refresh);
    sim.run_to(500);
    assert_eq!(sim.times("owned repos"), [0, 90, 90]);
}

#[test]
fn discovery_discards_late_results_after_token_or_switch_changes() {
    for command in [
        Command::SetAutoAdd(None),
        Command::SetToken(Token::new("next")),
    ] {
        let mut sim = Sim::new();
        sim.start(&[]);
        sim.command(Command::SetAutoAdd(Some(1)));
        let id = sim.in_flight[0].0;
        sim.command(command);
        assert!(sim.cancelled.contains(&id));
        sim.command(Command::SetAutoAdd(Some(2)));
        sim.answer();
        assert!(sim
            .engine
            .handle_response(at(1), id, Ok(Response::OwnedRepos(vec![])), None)
            .is_empty());
    }
}

#[test]
fn failed_discovery_leaves_concurrent_pull_refresh_and_status_intact() {
    let mut sim = Sim::watching(vec![failed(1)]);
    let status = sim.engine.snapshot().overall;
    sim.command(Command::SetAutoAdd(Some(1)));
    sim.answer();
    let mut updated = pull(1, "s1");
    updated.title = "edited".into();
    sim.set_pulls("a", vec![updated]);
    sim.command(Command::Refresh);
    let id = sim
        .in_flight
        .iter()
        .find(|(_, request)| *request == Request::OwnedRepos)
        .unwrap()
        .0;
    sim.respond(id, Err(GitHubError::Forbidden));
    sim.answer();
    let snapshot = sim.engine.snapshot();
    assert_eq!(snapshot.auto_add_error, Some(ErrorKind::Forbidden));
    assert_eq!(snapshot.repos[0].prs[0].title, "edited");
    assert_eq!(snapshot.overall, status);
    assert!(sim.notes.is_empty());
    sim.run_to(299);
    assert_eq!(sim.times("owned repos"), [0, 0]);
    assert_eq!(sim.times("pulls a"), [0, 60, 120, 180, 240]);
    sim.run_to(300);
    assert_eq!(sim.times("owned repos"), [0, 0, 300]);
}

#[test]
fn actions_poll_only_moving_work_between_full_refreshes() {
    let mut sim = Sim::new();
    sim.set_pulls("a", vec![pull(1, "moving"), pull(2, "idle")]);
    sim.set_runs("moving", vec![running(1)]);
    sim.set_runs("idle", vec![passed(2)]);
    sim.actions = Ok(vec![running(3), passed(4)]);
    sim.start(&["a"]);
    assert_eq!(
        sim.sent_now(),
        [
            "user",
            "pulls a",
            "actions a",
            "runs moving",
            "runs idle",
            "jobs 3",
            "jobs 1"
        ]
    );
    sim.sent.clear();
    sim.set_runs("moving", vec![failed(1)]);
    sim.run_to(10);
    assert_eq!(
        sim.sent_now(),
        ["runs moving", "actions a", "jobs 1", "jobs 3"]
    );
    sim.sent.clear();
    sim.actions = Ok(vec![failed(3)]);
    sim.run_to(59);
    assert_eq!(sim.sent_now(), ["actions a", "jobs 3"]);
    assert_eq!(sim.engine.next_wakeup(), Some(at(60)));
    sim.run_to(120);
    assert_eq!(sim.times("actions a"), [20, 60, 120]);
    assert_eq!(sim.times("pulls a"), [60, 120]);
}

#[test]
fn actions_failure_keeps_data_and_pr_schedule_and_recovers_on_full_refresh() {
    let mut sim = Sim::watching(vec![running(1)]);
    sim.actions = Ok(vec![running(2)]);
    sim.command(Command::Refresh);
    sim.answer();
    let old = sim.repo_view(0).actions.clone();
    sim.actions = Err(GitHubError::Forbidden);
    sim.run_to(50);
    assert_eq!(sim.times("actions a"), [0, 10]);
    assert_eq!(sim.times("runs s1"), [0, 10, 20, 30, 40, 50]);
    assert_eq!(sim.repo_view(0).actions, old);
    assert_eq!(sim.repo_view(0).actions_error, Some(ErrorKind::Forbidden));
    assert_eq!(sim.repo_view(0).error, None);
    assert_eq!(sim.pr().error, None);
    sim.actions = Ok(vec![failed(2)]);
    sim.run_to(60);
    assert_eq!(sim.repo_view(0).actions_error, None);
    assert_eq!(sim.action_notes.len(), 1);
    sim.actions = Err(GitHubError::Network);
    sim.run_to(120);
    sim.actions = Ok(vec![failed(2)]);
    sim.run_to(180);
    assert_eq!(sim.action_notes.len(), 1);
}

#[test]
fn actions_respect_global_pause_invalid_token_and_low_quota() {
    let mut sim = Sim::new();
    sim.actions = Err(limited(100));
    sim.start(&["a"]);
    sim.command(Command::Refresh);
    assert_eq!(sim.engine.snapshot().rate_limited_until, Some(at(100)));
    sim.actions = Ok(vec![running(1)]);
    sim.quota = Some(RateLimitInfo {
        limit: Some(100),
        remaining: Some(1),
        reset: Some(at(500)),
    });
    sim.run_to(149);
    assert_eq!(sim.times("actions a"), [0, 100]);
    sim.actions = Err(GitHubError::Unauthorized);
    sim.run_to(900);
    assert_eq!(sim.times("actions a"), [0, 100, 150]);
    assert_eq!(sim.engine.snapshot().auth, AuthView::Invalid);
}

#[test]
fn shared_attempt_fetches_once_even_when_jobs_arrive_before_pr_runs() {
    let mut sim = Sim::new();
    sim.set_pulls("a", vec![pull(1, "s")]);
    sim.set_runs("s", vec![running(3)]);
    sim.actions = Ok(vec![running(3)]);
    sim.command(Command::AddRepo(repo("a")));
    sim.command(Command::SetToken(Token::new("secret")));
    sim.answer_one();
    let actions = sim.in_flight[1].clone();
    sim.respond(actions.0, sim.reply(&actions.1));
    let jobs = sim.in_flight[1].clone();
    sim.respond(jobs.0, sim.reply(&jobs.1));
    sim.answer();
    assert_eq!(sim.times("jobs 3"), [0]);
    assert!(sim.pr().runs[0].jobs.is_some());
    assert_eq!(sim.repo_view(0).actions, sim.pr().runs);
    let mut retry = passed(3);
    retry.run_attempt = Some(2);
    sim.set_runs("s", vec![retry.clone()]);
    sim.actions = Ok(vec![retry, passed(4)]);
    sim.run_to(10);
    assert_eq!(sim.pr().runs[0].jobs, None);
    assert_eq!(sim.repo_view(0).actions[0].jobs, None);
    sim.command(Command::OpenDetail {
        repo: repo("a"),
        target: DetailTarget::Action(3),
    });
    sim.answer();
    assert!(sim.repo_view(0).actions[0].jobs.is_some());
    assert_eq!(sim.repo_view(0).actions[0], sim.pr().runs[0]);
    sim.command(Command::OpenDetail {
        repo: repo("a"),
        target: DetailTarget::Pr(1),
    });
    sim.answer();
    sim.run_to(120);
    assert_eq!(sim.times("jobs 3"), [0, 10]);
    assert!(sim.times("jobs 4").is_empty());
}

#[test]
fn hidden_heads_suppress_notifications_but_actions_never_affect_overall() {
    let mut sim = Sim::new();
    sim.command(Command::SetOnlyMine(true));
    sim.start(&["a"]);
    let mut hidden = pull(2, "hidden");
    hidden.user = None;
    sim.set_pulls("a", vec![hidden, pull(1, "visible")]);
    sim.set_runs("visible", vec![passed(5)]);
    let mut push = failed(3);
    push.head_sha = Some("hidden".into());
    sim.actions = Ok(vec![push, failed(4)]);
    sim.run_to(60);
    assert_eq!(sim.repo_view(0).actions.len(), 2);
    assert_eq!(sim.action_notes.len(), 1);
    assert_eq!(sim.engine.snapshot().overall, Status::Passed);
}

#[test]
fn actions_keep_polling_without_clearing_pr_backoff() {
    let mut sim = Sim::new();
    sim.actions = Ok(vec![running(3)]);
    sim.pulls.insert("a".into(), Err(GitHubError::Forbidden));
    sim.start(&["a"]);
    sim.run_to(20);
    assert_eq!(sim.times("actions a"), [0, 10, 20]);
    assert_eq!(sim.repo_view(0).error, Some(ErrorKind::Forbidden));
    sim.actions = Ok(vec![failed(3)]);
    sim.run_to(30);
    assert_eq!(sim.engine.next_wakeup(), Some(at(300)));
    assert!(sim.action_notes.is_empty());
    sim.set_pulls("a", vec![]);
    sim.run_to(300);
    assert_eq!(sim.times("pulls a"), [0, 300]);
    assert_eq!(sim.repo_view(0).error, None);
    assert_eq!(sim.action_notes.len(), 1);
}

#[test]
fn action_jobs_recover_independently_and_live_details_reuse_the_cache() {
    let mut sim = Sim::new();
    let action = serde_json::from_value(serde_json::json!({
        "id": 7, "status": "in_progress", "actor": {"login":"alice"}, "head_branch":"main",
        "display_title":"release", "run_number":15, "run_attempt":2
    }))
    .unwrap();
    sim.actions = Ok(vec![action]);
    sim.jobs.insert(7, Err(GitHubError::Forbidden));
    sim.start(&["a"]);
    let view = &sim.repo_view(0).actions[0];
    assert_eq!(view.jobs_error, Some(ErrorKind::Forbidden));
    assert_eq!(view.actor.as_deref(), Some("alice"));
    assert_eq!(view.run_number, Some(15));
    assert_eq!(view.display_title.as_deref(), Some("release"));
    assert_eq!(view.head_branch.as_deref(), Some("main"));
    assert_eq!(sim.repo_view(0).error, None);
    sim.jobs.insert(7, Ok(vec![job(70)]));
    sim.run_to(10);
    assert_eq!(sim.repo_view(0).actions[0].jobs_error, None);
    sim.command(Command::OpenDetail {
        repo: repo("a"),
        target: DetailTarget::Action(7),
    });
    sim.answer();
    sim.run_to(20);
    assert_eq!(sim.times("jobs 7"), [0, 10, 20]);
    assert_eq!(sim.times("pulls a"), [0]);
}
