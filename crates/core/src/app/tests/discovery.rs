use super::*;
use crate::{Discovery, OwnedRepo};

#[derive(Default)]
struct Source {
    login: Mutex<String>,
    page: Mutex<Vec<OwnedRepo>>,
}

impl DataSource for Source {
    fn use_token(&self, _: Option<&Token>) {}

    fn fetch(&self, request: Request) -> BoxFuture<'_, Result<Response, GitHubError>> {
        Box::pin(async move {
            match request {
                Request::User => Ok(Response::User(User {
                    login: self.login.lock().unwrap().clone(),
                })),
                Request::OwnedRepos => Ok(Response::OwnedRepos(self.page.lock().unwrap().clone())),
                Request::Pulls { .. } => Ok(Response::Pulls(vec![serde_json::from_value(
                    serde_json::json!({
                        "number": 1, "title": "existing", "head": {"sha":"abc"}
                    }),
                )
                .unwrap()])),
                _ => FakeGitHub.fetch(request).await,
            }
        })
    }

    fn rate_limit(&self) -> Option<RateLimitInfo> {
        None
    }
}

impl Source {
    fn page(&self, login: &str, entries: &[(&str, i64)]) {
        *self.login.lock().unwrap() = login.into();
        *self.page.lock().unwrap() = entries
            .iter()
            .map(|(name, time)| OwnedRepo {
                repo: RepoId::new(login, *name),
                created_at: DateTime::from_timestamp(*time, 0).unwrap(),
                archived: false,
            })
            .collect();
    }

    fn start(self: &Arc<Self>, setup: &Setup) -> (App, mpsc::UnboundedReceiver<Notification>) {
        App::start(
            self.clone(),
            Arc::new(SystemClock),
            setup.tokens.clone(),
            ConfigStore::open(&setup.path),
        )
    }
}

// Baseline-only changes intentionally do not cause a UI event.
async fn baseline(app: &App, setup: &Setup, second: i64) -> Config {
    let expected = DateTime::from_timestamp(second, 0);
    for _ in 0..100 {
        if app.lock().config.auto_add.created_after == expected {
            break;
        }
        tokio::task::yield_now().await;
    }
    let config = setup.saved();
    assert_eq!(config.auto_add.created_after, expected);
    config
}

#[tokio::test]
async fn discovery_persists_additions_skips_removed_and_catches_up_after_restart() {
    let setup = Setup::new();
    let source = Arc::new(Source::default());
    source.page("alice", &[("old", 10)]);
    let (app, mut notifications) = source.start(&setup);
    wait(&app, |state| !state.starting).await;
    app.set_token("first".into()).await.unwrap();
    wait(&app, signed_in).await;
    assert!(baseline(&app, &setup, 10).await.repos.is_empty());
    app.add_repo("Alice/known").unwrap();
    source.page("alice", &[("new", 12), ("KNOWN", 11), ("tie", 10)]);
    app.refresh();
    let new = RepoId::new("alice", "new");
    let known = RepoId::new("Alice", "known");
    let saved = baseline(&app, &setup, 12).await;
    assert_eq!(saved.repos, [known.clone(), new.clone()]);
    assert_eq!(saved.repos[0].name, "known");
    wait(&app, |state| {
        state.monitor.repos.len() == 2
            && state
                .monitor
                .repos
                .iter()
                .all(|repo| repo.prs.first().is_some_and(|pr| pr.loaded))
    })
    .await;
    assert!(notifications.try_recv().is_err());
    app.remove_repo(new).unwrap();
    source.page("alice", &[("offline", 13), ("new", 12)]);
    let (again, _) = source.start(&setup);
    wait(&again, signed_in).await;
    assert_eq!(
        baseline(&again, &setup, 13).await.repos,
        [known, RepoId::new("alice", "offline")]
    );
}

#[tokio::test]
async fn token_rotation_keeps_only_the_same_account_baseline_and_reenable_starts_fresh() {
    let setup = Setup::new();
    let source = Arc::new(Source::default());
    source.page("alice", &[]);
    let (app, _) = source.start(&setup);
    wait(&app, |state| !state.starting).await;
    app.set_token("first".into()).await.unwrap();
    wait(&app, signed_in).await;
    baseline(&app, &setup, 0).await;
    let stale = Discovery {
        generation: app.lock().generation,
        login: "alice".into(),
        repos: vec![OwnedRepo {
            repo: RepoId::new("alice", "stale"),
            created_at: DateTime::from_timestamp(99, 0).unwrap(),
            archived: false,
        }],
    };
    source.page("ALICE", &[("one", 1)]);
    app.set_token("second".into()).await.unwrap();
    let watched = [RepoId::new("alice", "one")];
    assert_eq!(baseline(&app, &setup, 1).await.repos, watched);
    source.page("bob", &[("existing", 2)]);
    app.set_token("third".into()).await.unwrap();
    app.discovered(stale.clone());
    let saved = baseline(&app, &setup, 2).await;
    assert_eq!(saved.auto_add.login.as_deref(), Some("bob"));
    assert_eq!(saved.repos, watched);
    let generation = app.lock().generation;
    let mut settings = app.state().settings.clone();
    settings.auto_add = false;
    app.update_settings(settings.clone());
    assert!(!setup.saved().auto_add.enabled);
    source.page("bob", &[("during", 3)]);
    settings.auto_add = true;
    app.update_settings(settings);
    app.discovered(Discovery {
        generation,
        ..stale
    });
    assert_eq!(app.lock().config.auto_add.created_after, None);
    let saved = baseline(&app, &setup, 3).await;
    assert!(saved.auto_add.enabled);
    assert_eq!(saved.repos, watched);
}
