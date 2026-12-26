use super::*;
use crate::{AuthView, NotificationKind, Status, User};
use chrono::{DateTime, Utc};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex,
};
use tokio::{sync::Semaphore, time::Instant};
use wiremock::{
    matchers::{header, method, path},
    Mock, MockServer, ResponseTemplate,
};

/// Follows Tokio's paused test clock, so nothing really waits.
struct TestClock(Instant);
impl Clock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        DateTime::from_timestamp(1_700_000_000, 0).unwrap() + self.0.elapsed()
    }
}

/// Counts how many requests are alive, including aborted ones until dropped.
struct Alive<'a>(&'a AtomicUsize);
impl Drop for Alive<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct FakeSource {
    start: Instant,
    gate: Semaphore,
    alive: AtomicUsize,
    most_alive: AtomicUsize,
    requested: tokio::sync::Notify,
    sent: Mutex<Vec<(u64, Request)>>,
    tokens: Mutex<Vec<Option<String>>>,
    crash_on_pulls: bool,
}

impl FakeSource {
    fn new(open: bool) -> Self {
        Self {
            start: Instant::now(),
            gate: Semaphore::new(if open { Semaphore::MAX_PERMITS } else { 0 }),
            alive: AtomicUsize::new(0),
            most_alive: AtomicUsize::new(0),
            requested: tokio::sync::Notify::new(),
            sent: Mutex::new(Vec::new()),
            tokens: Mutex::new(Vec::new()),
            crash_on_pulls: false,
        }
    }

    fn pulls_at(&self) -> Vec<u64> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, request)| matches!(request, Request::Pulls { .. }))
            .map(|(time, _)| *time)
            .collect()
    }
}

impl DataSource for FakeSource {
    fn use_token(&self, token: Option<&Token>) {
        self.tokens
            .lock()
            .unwrap()
            .push(token.map(|token| token.expose().to_owned()));
    }

    fn fetch(&self, request: Request) -> BoxFuture<'_, Result<Response, GitHubError>> {
        Box::pin(async move {
            let alive = self.alive.fetch_add(1, Ordering::SeqCst) + 1;
            let _alive = Alive(&self.alive);
            self.most_alive.fetch_max(alive, Ordering::SeqCst);
            self.sent
                .lock()
                .unwrap()
                .push((self.start.elapsed().as_secs(), request.clone()));
            if !matches!(request, Request::User) {
                self.requested.notify_one();
                self.gate.acquire().await.unwrap().forget();
            }
            Ok(match request {
                Request::User => Response::User(User {
                    login: "alice".into(),
                }),
                Request::Pulls { .. } => {
                    assert!(!self.crash_on_pulls, "simulated crash");
                    Response::Pulls(Vec::new())
                }
                Request::Actions { .. } => Response::Actions(vec![]),
                Request::Runs { .. } => Response::Runs(Vec::new()),
                Request::Jobs { .. } => Response::Jobs(Vec::new()),
                Request::OwnedRepos => Response::OwnedRepos(vec![]),
                Request::AvailableRepos => Response::AvailableRepos(Default::default()),
                Request::Log { job_id, .. } => Response::Log(JobLog {
                    text: format!("log {job_id}"),
                    truncated: false,
                }),
            })
        })
    }

    fn rate_limit(&self) -> Option<RateLimitInfo> {
        None
    }
}

fn start(source: &Arc<FakeSource>, repos: usize) -> Monitor {
    let clock = Arc::new(TestClock(source.start));
    let (monitor, _) = Monitor::start(source.clone(), clock);
    let handle = monitor.handle();
    for index in 0..repos {
        handle.send(Command::AddRepo(repo(index)));
    }
    handle.send(Command::SetToken(Token::new("secret")));
    monitor
}

fn repo(index: usize) -> RepoId {
    RepoId::new("acme", format!("repo-{index}"))
}

async fn wait_until(handle: &MonitorHandle, ready: impl FnMut(&Arc<Snapshot>) -> bool) {
    handle.subscribe().wait_for(ready).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn polls_on_schedule() {
    let source = Arc::new(FakeSource::new(true));
    let monitor = start(&source, 1);
    tokio::time::sleep(Duration::from_secs(185)).await;
    assert_eq!(source.pulls_at(), [0, 60, 120, 180]);
    assert_eq!(*source.tokens.lock().unwrap(), [Some("secret".to_owned())]);
    monitor.stop().await;
}

#[tokio::test(start_paused = true)]
async fn commands_work_while_all_four_slots_hang() {
    let source = Arc::new(FakeSource::new(false));
    let monitor = start(&source, 6);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(source.alive.load(Ordering::SeqCst), 4);

    let handle = monitor.handle();
    handle.send(Command::SetOnlyMine(true));
    wait_until(&handle, |snapshot| snapshot.only_mine).await;
    assert_eq!(source.alive.load(Ordering::SeqCst), 4);

    source.gate.add_permits(100);
    wait_until(&handle, |snapshot| snapshot.repos.iter().all(|r| r.loaded)).await;
    assert_eq!(source.most_alive.load(Ordering::SeqCst), 4);
    monitor.stop().await;
}

#[tokio::test(start_paused = true)]
async fn cancelling_aborts_the_request_itself() {
    let source = Arc::new(FakeSource::new(false));
    let monitor = start(&source, 1);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(source.alive.load(Ordering::SeqCst), 2);
    monitor.handle().send(Command::RemoveRepo(repo(0)));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(source.alive.load(Ordering::SeqCst), 0);
    monitor.stop().await;
}

#[tokio::test(start_paused = true)]
async fn stopping_leaves_no_request_behind() {
    let source = Arc::new(FakeSource::new(false));
    let monitor = start(&source, 6);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let handle = monitor.handle();
    let log = tokio::spawn({
        let handle = handle.clone();
        async move { handle.fetch_log(repo(0), 1).await }
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    monitor.stop().await;
    assert_eq!(source.alive.load(Ordering::SeqCst), 0);
    assert_eq!(Arc::strong_count(&source), 1, "the driver is gone");
    assert_eq!(log.await.unwrap(), Err(GitHubError::Cancelled));

    let sent = source.sent.lock().unwrap().len();
    handle.send(Command::Refresh);
    assert_eq!(
        handle.fetch_log(repo(0), 1).await,
        Err(GitHubError::Cancelled)
    );
    tokio::time::sleep(Duration::from_secs(1000)).await;
    assert_eq!(source.sent.lock().unwrap().len(), sent);
}

#[tokio::test(start_paused = true)]
async fn logs_reach_the_caller_that_asked() {
    let source = Arc::new(FakeSource::new(true));
    let monitor = start(&source, 1);
    let handle = monitor.handle();
    wait_until(&handle, |s| matches!(s.auth, AuthView::Valid { .. })).await;
    let (first, second) = tokio::join!(handle.fetch_log(repo(0), 1), handle.fetch_log(repo(0), 2));
    assert_eq!(first.unwrap().text, "log 1");
    assert_eq!(second.unwrap().text, "log 2");
    monitor.stop().await;
}

#[tokio::test(start_paused = true)]
async fn crashed_request_is_retried_instead_of_blocking_the_repository() {
    let mut source = FakeSource::new(true);
    source.crash_on_pulls = true;
    let source = Arc::new(source);
    let monitor = start(&source, 1);
    tokio::time::sleep(Duration::from_secs(35)).await;
    assert_eq!(source.pulls_at(), [0, 10, 30]);
    monitor.stop().await;
}

/// The wall clock jumps ahead while the monotonic clock stood still.
#[tokio::test(start_paused = true)]
async fn waking_from_sleep_refreshes_within_seconds() {
    struct JumpingClock(TestClock, Mutex<chrono::Duration>);
    impl Clock for JumpingClock {
        fn now(&self) -> DateTime<Utc> {
            self.0.now() + *self.1.lock().unwrap()
        }
    }
    let source = Arc::new(FakeSource::new(true));
    let clock = Arc::new(JumpingClock(
        TestClock(source.start),
        Mutex::new(chrono::Duration::zero()),
    ));
    let (monitor, _notifications) = Monitor::start(source.clone(), clock.clone());
    let handle = monitor.handle();
    handle.send(Command::AddRepo(repo(0)));
    handle.send(Command::SetToken(Token::new("secret")));
    tokio::time::sleep(Duration::from_secs(1)).await;
    *clock.1.lock().unwrap() = chrono::Duration::hours(8);
    tokio::time::sleep(Duration::from_secs(20)).await;
    let polls = source.pulls_at();
    assert_eq!(polls.len(), 2);
    assert!(polls[1] <= 16, "{polls:?}");
    monitor.stop().await;
}

/// The real client, engine and driver against a local GitHub stand-in.
#[tokio::test]
async fn works_end_to_end_with_the_github_client() {
    async fn serve(server: &MockServer, route: &str, body: serde_json::Value) {
        Mock::given(method("GET"))
            .and(path(route))
            .and(header("authorization", "Bearer secret"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }
    let server = MockServer::start().await;
    serve(&server, "/user", serde_json::json!({"login": "alice"})).await;
    serve(
        &server,
        "/repos/acme/app/pulls",
        serde_json::json!([{"number": 7, "title": "Fix", "user": {"login": "alice"},
            "head": {"ref": "fix", "sha": "abc"}}]),
    )
    .await;
    let run = |conclusion: serde_json::Value, status: &str| {
        serde_json::json!({"workflow_runs": [{"id": 5, "workflow_id": 1, "run_number": 1,
            "run_attempt": 1, "event": "pull_request", "name": "CI",
            "status": status, "conclusion": conclusion}]})
    };
    let running = Mock::given(method("GET"))
        .and(path("/repos/acme/app/actions/runs"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(run(serde_json::Value::Null, "in_progress")),
        )
        .mount_as_scoped(&server)
        .await;
    serve(
        &server,
        "/repos/acme/app/actions/runs/5/jobs",
        serde_json::json!({"jobs": [{"id": 50, "name": "build", "status": "in_progress",
            "runner_name": "ci-1", "steps": []}]}),
    )
    .await;

    let client = GitHubClient::new(&server.uri(), "").unwrap();
    let (monitor, mut notifications) =
        Monitor::start(Arc::new(client), Arc::new(crate::SystemClock));
    let handle = monitor.handle();
    handle.send(Command::AddRepo(RepoId::new("acme", "app")));
    handle.send(Command::SetToken(Token::new("secret")));
    wait_until(&handle, |s| {
        s.repos
            .iter()
            .flat_map(|repo| &repo.prs)
            .flat_map(|pr| &pr.runs)
            .any(|run| run.jobs.is_some())
    })
    .await;
    let snapshot = handle.snapshot();
    assert_eq!(snapshot.overall, Status::Running);
    let jobs = snapshot.repos[0].prs[0].runs[0].jobs.as_ref().unwrap();
    assert_eq!(jobs[0].runner_name.as_deref(), Some("ci-1"));

    drop(running);
    serve(
        &server,
        "/repos/acme/app/actions/runs",
        run("failure".into(), "completed"),
    )
    .await;
    handle.send(Command::Refresh);
    let notification = notifications.recv().await.unwrap();
    let Notification::Pr { event, repo } = notification else {
        panic!()
    };
    assert_eq!(event.kind, NotificationKind::CiFailed);
    assert_eq!(event.number, 7);
    assert_eq!(repo, RepoId::new("acme", "app"));
    monitor.stop().await;
}

#[tokio::test(start_paused = true)]
async fn replacing_token_cancels_pending_repository_list() {
    let source = Arc::new(FakeSource::new(false));
    let monitor = start(&source, 0);
    let handle = monitor.handle();
    wait_until(&handle, |s| matches!(s.auth, AuthView::Valid { .. })).await;
    let pending = tokio::spawn({
        let handle = handle.clone();
        async move { handle.list_available_repos().await }
    });
    source.requested.notified().await;
    assert!(source
        .sent
        .lock()
        .unwrap()
        .iter()
        .any(|(_, request)| matches!(request, Request::AvailableRepos)));
    handle.send(Command::SetToken(Token::new("replacement")));
    assert_eq!(pending.await.unwrap(), Err(GitHubError::Cancelled));
    monitor.stop().await;
}
