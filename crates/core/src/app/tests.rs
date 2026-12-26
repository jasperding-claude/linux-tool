use super::*;
use crate::{AuthView, MemoryTokenStore, RateLimitInfo, Request, Response, SystemClock, User};
use futures_util::future::BoxFuture;
use std::path::PathBuf;
use tempfile::TempDir;

struct FakeGitHub;
impl DataSource for FakeGitHub {
    fn use_token(&self, _: Option<&Token>) {}
    fn fetch(&self, request: Request) -> BoxFuture<'_, Result<Response, GitHubError>> {
        Box::pin(async move {
            Ok(match request {
                Request::User => Response::User(User {
                    login: "alice".into(),
                }),
                Request::Pulls { .. } => Response::Pulls(Vec::new()),
                Request::Actions { .. } => Response::Actions(vec![]),
                Request::Runs { .. } => Response::Runs(Vec::new()),
                Request::Jobs { .. } => Response::Jobs(Vec::new()),
                Request::OwnedRepos => Response::OwnedRepos(vec![]),
                Request::AvailableRepos => Response::AvailableRepos(Default::default()),
                Request::Log { job_id, .. } => {
                    if job_id == 404 {
                        return Err(GitHubError::NotFound);
                    }
                    Response::Log(JobLog {
                        text: "done".into(),
                        truncated: false,
                    })
                }
            })
        })
    }
    fn rate_limit(&self) -> Option<RateLimitInfo> {
        None
    }
}

/// A credential store that refuses everything.
struct Locked;
impl TokenStore for Locked {
    fn load(&self) -> Result<Option<Token>, TokenStoreError> {
        Err(TokenStoreError::Unavailable)
    }
    fn save(&self, _: &Token) -> Result<(), TokenStoreError> {
        Err(TokenStoreError::Unavailable)
    }
    fn delete(&self) -> Result<(), TokenStoreError> {
        Err(TokenStoreError::Unavailable)
    }
}

struct Setup {
    _directory: TempDir,
    path: PathBuf,
    tokens: Arc<MemoryTokenStore>,
}

impl Setup {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        Self {
            path: directory.path().join("config.json"),
            _directory: directory,
            tokens: Arc::default(),
        }
    }

    fn start(&self) -> App {
        self.start_with(self.tokens.clone())
    }

    fn start_with(&self, tokens: Arc<dyn TokenStore>) -> App {
        App::start(
            Arc::new(FakeGitHub),
            Arc::new(SystemClock),
            tokens,
            ConfigStore::open(&self.path),
        )
        .0
    }

    fn saved(&self) -> Config {
        ConfigStore::open(&self.path).1
    }
}

async fn wait(app: &App, mut ready: impl FnMut(&AppState) -> bool) -> Arc<AppState> {
    let mut states = app.subscribe();
    let state = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        states.wait_for(|state| ready(state)),
    )
    .await
    .expect("state was not reached")
    .unwrap();
    Arc::clone(&state)
}

fn signed_in(state: &AppState) -> bool {
    matches!(state.monitor.auth, AuthView::Valid { .. })
}

#[tokio::test]
async fn everything_is_restored_after_a_restart() {
    let setup = Setup::new();
    let app = setup.start();
    let state = wait(&app, |state| !state.starting).await;
    assert_eq!(state.monitor.auth, AuthView::Missing);

    app.set_token("  ghp_x\n".into()).await.unwrap();
    wait(&app, signed_in).await;
    app.add_repo("https://github.com/octo/hello").unwrap();
    app.update_settings(Settings {
        auto_add: true,
        only_mine: true,
        notifications: NotificationSettings {
            ci_started: false,
            ..NotificationSettings::default()
        },
        alerts: AlertSettings {
            disk_percent: 100,
            memory_low: false,
            ..AlertSettings::default()
        },
    });
    assert_eq!(setup.tokens.load(), Ok(Some(Token::new("ghp_x"))));

    let again = setup.start();
    let state = wait(&again, |state| {
        signed_in(state) && state.monitor.repos.iter().any(|repo| repo.loaded)
    })
    .await;
    assert!(state.settings.only_mine);
    assert_eq!(state.settings.alerts.disk_percent, 99, "out of range");
    assert!(!state.settings.alerts.memory_low);
    assert!(state.monitor.only_mine);
    assert!(!state.settings.notifications.ci_started);
    assert_eq!(state.monitor.repos[0].repo, RepoId::new("octo", "hello"));
}

#[tokio::test]
async fn stored_token_never_looks_missing_at_startup() {
    let setup = Setup::new();
    setup.tokens.save(&Token::new("ghp_x")).unwrap();
    let state = wait(&setup.start(), |state| !state.starting).await;
    assert_ne!(state.monitor.auth, AuthView::Missing);
}

#[tokio::test]
async fn state_never_contains_the_token() {
    let setup = Setup::new();
    let app = setup.start();
    app.set_token("hunter2".into()).await.unwrap();
    app.add_repo("octo/hello").unwrap();
    let state = wait(&app, signed_in).await;
    assert!(!serde_json::to_string(&*state).unwrap().contains("hunter2"));
    assert!(!std::fs::read_to_string(&setup.path)
        .unwrap()
        .contains("hunter2"));
}

#[tokio::test]
async fn impossible_tokens_are_rejected() {
    let setup = Setup::new();
    let app = setup.start();
    for input in ["", "  \n", "a b", "tökén", "a\nb", &"x".repeat(1025)] {
        assert_eq!(
            app.set_token(input.into()).await,
            Err(AppError::InvalidToken)
        );
    }
    assert_eq!(setup.tokens.load(), Ok(None));
}

#[tokio::test]
async fn clearing_removes_the_stored_token() {
    let setup = Setup::new();
    let app = setup.start();
    app.set_token("ghp_x".into()).await.unwrap();
    wait(&app, signed_in).await;
    app.clear_token().await.unwrap();
    wait(&app, |state| state.monitor.auth == AuthView::Missing).await;
    assert_eq!(setup.tokens.load(), Ok(None));
}

#[tokio::test]
async fn locked_credential_store_is_reported() {
    let setup = Setup::new();
    let app = setup.start_with(Arc::new(Locked));
    let state = wait(&app, |state| !state.starting).await;
    assert_eq!(state.token_problem, Some(TokenStoreError::Unavailable));
    let error = AppError::TokenStore {
        reason: TokenStoreError::Unavailable,
    };
    assert_eq!(app.set_token("ghp_x".into()).await, Err(error.clone()));
    assert_eq!(app.state().monitor.auth, AuthView::Missing);
    assert_eq!(app.clear_token().await, Err(error));
}

#[tokio::test]
async fn repositories_are_validated_saved_and_removed() {
    let setup = Setup::new();
    let app = setup.start();
    assert_eq!(app.add_repo("nonsense"), Err(AppError::InvalidRepo));
    app.add_repo("octo/hello").unwrap();
    assert_eq!(app.add_repo("Octo/Hello"), Err(AppError::DuplicateRepo));
    wait(&app, |state| state.monitor.repos.len() == 1).await;
    assert_eq!(setup.saved().repos.len(), 1);

    app.remove_repo(RepoId::new("octo", "hello")).unwrap();
    assert_eq!(
        app.remove_repo(RepoId::new("octo", "hello")),
        Err(AppError::UnknownRepo)
    );
    wait(&app, |state| state.monitor.repos.is_empty()).await;
    assert_eq!(setup.saved().repos, []);
}

#[tokio::test]
async fn unsaved_settings_still_apply_and_are_reported() {
    let setup = Setup::new();
    let app = setup.start();
    std::fs::create_dir(&setup.path).unwrap();
    app.add_repo("octo/hello").unwrap();
    let state = wait(&app, |state| state.monitor.repos.len() == 1).await;
    assert!(state.settings_unsaved);
    std::fs::remove_dir(&setup.path).unwrap();
    app.add_repo("octo/world").unwrap();
    assert!(!app.state().settings_unsaved);
    assert_eq!(setup.saved().repos.len(), 2);
}

#[tokio::test]
async fn config_problem_is_reported() {
    let setup = Setup::new();
    std::fs::write(&setup.path, r#"{"version": 99}"#).unwrap();
    let app = setup.start();
    app.add_repo("octo/hello").unwrap();
    let state = app.state();
    assert_eq!(state.config_problem, Some(ConfigProblem::NewerVersion));
    assert!(!state.settings_unsaved);
}

#[tokio::test]
async fn logs_are_limited_to_watched_repositories() {
    let setup = Setup::new();
    let app = setup.start();
    let repo = RepoId::new("octo", "hello");
    assert_eq!(
        app.job_log(repo.clone(), 1).await,
        Err(AppError::UnknownRepo)
    );
    app.set_token("ghp_x".into()).await.unwrap();
    app.add_repo("octo/hello").unwrap();
    wait(&app, signed_in).await;
    assert_eq!(app.job_log(repo.clone(), 1).await.unwrap().text, "done");
    assert_eq!(
        app.job_log(repo, 404).await,
        Err(AppError::GitHub {
            reason: ErrorKind::NotFound,
            retry_at: None
        })
    );
}

#[tokio::test]
async fn revision_grows_with_every_change_and_only_then() {
    let setup = Setup::new();
    let app = setup.start();
    wait(&app, |state| !state.starting).await;
    let before = app.state().revision;
    let same = app.state().settings.clone();
    app.update_settings(same.clone());
    assert_eq!(app.state().revision, before);
    app.update_settings(Settings {
        only_mine: true,
        ..same
    });
    assert!(app.state().revision > before);
}

#[tokio::test]
async fn unwanted_notifications_are_recognized_at_once() {
    use crate::{NotificationEvent, NotificationKind};
    let setup = Setup::new();
    let app = setup.start();
    let started = Notification::Pr {
        repo: RepoId::new("octo", "hello"),
        event: NotificationEvent {
            kind: NotificationKind::CiStarted,
            number: 1,
            title: String::new(),
            author: String::new(),
        },
    };
    assert!(app.wants(&started));
    app.update_settings(Settings {
        auto_add: true,
        only_mine: false,
        notifications: NotificationSettings {
            ci_started: false,
            ..NotificationSettings::default()
        },
        alerts: AlertSettings {
            disk_percent: 100,
            memory_low: false,
            ..AlertSettings::default()
        },
    });
    assert!(!app.wants(&started));
}

#[test]
fn errors_have_the_shape_the_frontend_expects() {
    let json = |error: AppError| serde_json::to_value(error).unwrap();
    assert_eq!(
        json(AppError::InvalidRepo),
        serde_json::json!({"code": "invalid_repo"})
    );
    assert_eq!(
        json(AppError::TokenStore {
            reason: TokenStoreError::Unavailable
        }),
        serde_json::json!({"code": "token_store", "reason": "unavailable"})
    );
    let retry_at = DateTime::from_timestamp(0, 0).unwrap();
    assert_eq!(
        json(GitHubError::RateLimited { retry_at }.into()),
        serde_json::json!({"code": "github", "reason": "rate_limited",
            "retry_at": "1970-01-01T00:00:00Z"})
    );
}

#[tokio::test]
async fn add_repos_persists_only_new_repositories_in_order() {
    let setup = Setup::new();
    let app = setup.start();
    app.add_repo("octo/one").unwrap();
    app.add_repos(
        ["ONE", "two", "TWO", "three"]
            .map(|name| RepoId::new("octo", name))
            .into(),
    )
    .unwrap();
    let saved = setup.saved().repos;
    assert_eq!(
        saved,
        ["one", "two", "three"].map(|name| RepoId::new("octo", name))
    );
    assert_eq!(saved[0].name, "one");
    assert_eq!(saved[1].name, "two");
    let state = wait(&app, |state| state.monitor.repos.len() == 3).await;
    assert!(state
        .monitor
        .repos
        .iter()
        .map(|entry| &entry.repo)
        .eq(&saved));
}

#[tokio::test]
async fn add_repos_rejects_entire_invalid_selection() {
    let setup = Setup::new();
    let app = setup.start();
    app.add_repo("octo/one").unwrap();
    let before = std::fs::read(&setup.path).unwrap();
    for bad in [
        RepoId::new("bad/owner", "x"),
        RepoId::new("octo", ".."),
        RepoId::new("octo", "x".repeat(101)),
    ] {
        assert_eq!(
            app.add_repos(vec![RepoId::new("octo", "two"), bad]),
            Err(AppError::InvalidRepo)
        );
        assert_eq!(std::fs::read(&setup.path).unwrap(), before);
        assert_eq!(app.lock().config.repos, [RepoId::new("octo", "one")]);
    }
}

#[tokio::test]
async fn available_repos_are_on_demand_and_leave_snapshot_unchanged() {
    use wiremock::{matchers::path, Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    Mock::given(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"login":"octo"})))
        .expect(1)
        .mount(&server)
        .await;
    let repo = serde_json::json!({
        "owner": {"login": "octo"}, "name": "tools", "private": true, "archived": false
    });
    Mock::given(path("/user/repos"))
        .respond_with(ResponseTemplate::new(200).set_body_json([repo]))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/user/repos"))
        .respond_with(ResponseTemplate::new(429))
        .expect(1)
        .mount(&server)
        .await;
    let setup = Setup::new();
    struct FixedClock;
    impl Clock for FixedClock {
        fn now(&self) -> DateTime<Utc> {
            DateTime::UNIX_EPOCH
        }
    }
    let clock = Arc::new(FixedClock);
    // Isolate picker traffic from the periodic check on the same endpoint.
    let (store, mut config, problem) = ConfigStore::open(&setup.path);
    config.auto_add.enabled = false;
    let (app, mut notifications) = App::start(
        Arc::new(crate::GitHubClient::with_clock(&server.uri(), "", clock.clone()).unwrap()),
        clock,
        setup.tokens.clone(),
        (store, config, problem),
    );
    wait(&app, |state| !state.starting).await;
    assert_eq!(
        app.list_available_repos().await,
        Err(GitHubError::Unauthorized.into())
    );
    assert!(server.received_requests().await.unwrap().is_empty());
    app.set_token("secret".into()).await.unwrap();
    wait(&app, signed_in).await;
    let before = app.monitor.snapshot();
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    let list = app.list_available_repos().await.unwrap();
    assert_eq!(list.repos[0].repo, RepoId::new("octo", "tools"));
    assert_eq!(app.monitor.snapshot(), before);
    assert!(notifications.try_recv().is_err());
    assert!(!setup.path.exists());
    let limited = app.list_available_repos().await.unwrap_err();
    assert!(matches!(
        limited,
        AppError::GitHub {
            reason: ErrorKind::RateLimited,
            retry_at: Some(_)
        }
    ));
    assert_eq!(app.list_available_repos().await, Err(limited));
    assert_eq!(server.received_requests().await.unwrap().len(), 3);
}

mod discovery;
mod machines;

#[tokio::test]
async fn action_switches_apply_independently() {
    let setup = Setup::new();
    let app = setup.start();
    let note = |passed| Notification::Action {
        repo: RepoId::new("o", "r"),
        passed,
        body: String::new(),
    };
    assert!(app.wants(&note(false)));
    assert!(!app.wants(&note(true)));
    let mut settings = app.state().settings.clone();
    settings.notifications.action_failed = false;
    settings.notifications.action_passed = true;
    app.update_settings(settings);
    assert!(!app.wants(&note(false)));
    assert!(app.wants(&note(true)));
}
