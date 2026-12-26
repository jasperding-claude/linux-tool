use super::*;
use crate::logs::LOG_LIMIT;
use reqwest::header::AUTHORIZATION;
use std::sync::Arc;
use wiremock::{
    matchers::{header, method, path, query_param},
    Mock, MockServer, Request, Respond, ResponseTemplate,
};

struct GateResponder {
    started: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    gate: Arc<std::sync::Barrier>,
    response: ResponseTemplate,
}
impl Respond for GateResponder {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        if let Some(sender) = self.started.lock().unwrap().take() {
            let _ = sender.send(());
        }
        self.gate.wait();
        self.response.clone()
    }
}

#[derive(Clone)]
struct FixedClock(chrono::DateTime<chrono::Utc>);
impl Clock for FixedClock {
    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.0
    }
}

fn pull(number: u64) -> serde_json::Value {
    serde_json::json!({"number": number, "title": format!("PR {number}"), "draft": false,
            "created_at": "2024-01-01T00:00:00Z", "updated_at": "2024-01-02T00:00:00Z",
            "html_url": "https://github.com/o/r/pull/1", "user": {"login": "alice"},
            "head": {"ref": "main", "sha": format!("sha{number}")}})
}

#[tokio::test]
async fn pulls_are_arrays_and_paginate_with_required_headers() {
    let server = MockServer::start().await;
    let next = format!("{}/page-2", server.uri());
    Mock::given(method("GET"))
        .and(path("/repos/acme/widget/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("sort", "updated"))
        .and(query_param("direction", "desc"))
        .and(query_param("per_page", "100"))
        .and(header("authorization", "Bearer secret"))
        .and(header("accept", "application/vnd.github+json"))
        .and(header("x-github-api-version", API_VERSION))
        .and(header("user-agent", "pr-monitor"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(vec![pull(1)])
                .insert_header("link", format!("<{next}>; rel=\"next\"")),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/page-2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![pull(2)]))
        .expect(1)
        .mount(&server)
        .await;
    let client = GitHubClient::new(&server.uri(), "secret").unwrap();
    let pulls = client.pulls("acme", "widget").await.unwrap();
    assert_eq!(pulls.len(), 2);
    assert_eq!(
        pulls[0].created_at.unwrap().to_rfc3339(),
        "2024-01-01T00:00:00+00:00"
    );
}

#[tokio::test]
async fn wrappers_and_wrong_shapes_are_handled_strictly() {
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/repos/o/r/actions/runs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"workflow_runs": [{"id": 9, "name": "CI", "status": "mystery", "conclusion": "new-value"}]})))
            .mount(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/actions/runs/9/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            serde_json::json!({"jobs": [{"id": 4, "status": "unknown", "steps": []}]}),
        ))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/pulls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"items": []})))
        .mount(&server)
        .await;
    let client = GitHubClient::new(&server.uri(), "token").unwrap();
    assert_eq!(
        client.runs("o", "r", "abc").await.unwrap()[0]
            .name
            .as_deref(),
        Some("CI")
    );
    assert_eq!(client.jobs("o", "r", 9).await.unwrap()[0].id, 4);
    assert!(matches!(
        client.pulls("o", "r").await,
        Err(GitHubError::Decode)
    ));
}

#[tokio::test]
async fn etag_304_reuses_body_and_link_then_token_change_misses_cache() {
    let server = MockServer::start().await;
    let next = format!("{}/p2", server.uri());
    Mock::given(method("GET"))
        .and(path("/repos/o/r/pulls"))
        .and(header("authorization", "Bearer one"))
        .and(header("if-none-match", "v1"))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/pulls"))
        .and(header("authorization", "Bearer one"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "v1")
                .insert_header("link", format!("<{next}>; rel=\"next\""))
                .set_body_json(vec![pull(1)]),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/p2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![pull(2)]))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/pulls"))
        .and(header("authorization", "Bearer two"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![pull(3)]))
        .expect(1)
        .mount(&server)
        .await;
    let client = GitHubClient::new(&server.uri(), "one").unwrap();
    assert_eq!(client.pulls("o", "r").await.unwrap().len(), 2);
    assert_eq!(client.pulls("o", "r").await.unwrap().len(), 2);
    client.set_token("two");
    assert_eq!(client.pulls("o", "r").await.unwrap()[0].number, 3);
    let requests = server.received_requests().await.unwrap();
    let new_request = requests
        .iter()
        .find(|request| {
            request
                .headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                == Some("Bearer two")
        })
        .unwrap();
    assert!(!new_request.headers.contains_key("if-none-match"));
}

#[tokio::test]
async fn error_categories_and_safe_display_are_distinct() {
    let server = MockServer::start().await;
    for (route, status, body, extra) in [
        ("unauthorized", 401, "token secret", None),
        ("forbidden", 403, "ordinary", None),
        ("not-found", 404, "missing", None),
        ("server", 500, "oops", None),
        (
            "rate",
            429,
            "busy",
            Some(("retry-after", "999999999999999999999999")),
        ),
        (
            "secondary",
            403,
            "You have exceeded a secondary rate limit",
            None,
        ),
    ] {
        let mut response = ResponseTemplate::new(status).set_body_string(body);
        if let Some((name, value)) = extra {
            response = response.insert_header(name, value);
        }
        Mock::given(method("GET"))
            .and(path(format!("/{}", route)))
            .respond_with(response)
            .mount(&server)
            .await;
    }
    let client = GitHubClient::new(&server.uri(), "secret").unwrap();
    let cases = [
        ("unauthorized", GitHubError::Unauthorized),
        ("forbidden", GitHubError::Forbidden),
        ("not-found", GitHubError::NotFound),
        ("server", GitHubError::Server(500)),
    ];
    for (route, expected) in cases {
        let result = client
            .get_bytes(Url::parse(&format!("{}/{route}", server.uri())).unwrap())
            .await;
        assert_eq!(result.unwrap_err(), expected);
    }
    assert!(matches!(
        client
            .get_bytes(Url::parse(&format!("{}/rate", server.uri())).unwrap())
            .await,
        Err(GitHubError::RateLimited { .. })
    ));
    assert!(matches!(
        client
            .get_bytes(Url::parse(&format!("{}/secondary", server.uri())).unwrap())
            .await,
        Err(GitHubError::RateLimited { .. })
    ));
    assert!(!format!("{:?}", GitHubError::Unauthorized).contains("secret"));
}

#[tokio::test]
async fn logs_drop_auth_on_same_and_cross_origin_redirects_and_keep_utf8_tail() {
    let source = MockServer::start().await;
    let target = MockServer::start().await;
    let location = format!("{}/download", target.uri());
    Mock::given(method("GET"))
        .and(path("/repos/o/r/actions/jobs/7/logs"))
        .and(header("authorization", "Bearer secret"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", location))
        .mount(&source)
        .await;
    let body = "界".repeat(LOG_LIMIT / 3 + 2);
    Mock::given(method("GET"))
        .and(path("/download"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&target)
        .await;
    let client = GitHubClient::new(&source.uri(), "secret").unwrap();
    let (log, truncated) = client.logs("o", "r", 7).await.unwrap();
    assert!(truncated);
    assert!(!log.starts_with('\u{fffd}'));
    assert!(log.ends_with("界"));
    let requests = target.received_requests().await.unwrap();
    assert!(!requests[0].headers.contains_key(AUTHORIZATION.as_str()));
}

#[tokio::test]
async fn truncated_logs_skip_only_cut_utf8_prefix_and_keep_internal_invalid_bytes() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/actions/jobs/2/logs"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/log2"))
        .mount(&server)
        .await;
    let mut body = vec![b'a'; LOG_LIMIT + 1];
    body.extend_from_slice(&[0xff, b't', b'a', b'i', b'l']);
    Mock::given(method("GET"))
        .and(path("/log2"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
        .mount(&server)
        .await;
    let client = GitHubClient::new(&server.uri(), "token").unwrap();
    let (log, truncated) = client.logs("o", "r", 2).await.unwrap();
    assert!(truncated);
    assert!(log.contains('\u{fffd}'));
    assert!(log.ends_with("tail"));
}

#[tokio::test]
async fn one_byte_over_mib_is_truncated() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/actions/jobs/3/logs"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/log3"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/log3"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'x'; LOG_LIMIT + 1]))
        .mount(&server)
        .await;
    let client = GitHubClient::new(&server.uri(), "token").unwrap();
    assert!(client.logs("o", "r", 3).await.unwrap().1);
}

#[tokio::test]
async fn cross_origin_next_link_is_rejected_before_target_request() {
    let source = MockServer::start().await;
    let target = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/pulls"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", format!("<{}/next>; rel=\"next\"", target.uri()))
                .set_body_json(vec![pull(1)]),
        )
        .mount(&source)
        .await;
    let client = GitHubClient::new(&source.uri(), "token").unwrap();
    assert!(matches!(
        client.pulls("o", "r").await,
        Err(GitHubError::Forbidden)
    ));
    assert!(target.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn same_origin_api_redirect_is_followed_and_cross_origin_is_rejected() {
    let source = MockServer::start().await;
    let target = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/user-final"))
        .mount(&source)
        .await;
    Mock::given(method("GET"))
        .and(path("/user-final"))
        .and(header("authorization", "Bearer token"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"login": "alice"})),
        )
        .mount(&source)
        .await;
    let client = GitHubClient::new(&source.uri(), "token").unwrap();
    assert_eq!(client.user().await.unwrap().login, "alice");

    let cross_source = MockServer::start().await;
    let other_location = format!("{}/never", target.uri());
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", other_location))
        .mount(&cross_source)
        .await;
    let cross_client = GitHubClient::new(&cross_source.uri(), "token").unwrap();
    assert!(matches!(
        cross_client.user().await,
        Err(GitHubError::Forbidden)
    ));
    assert!(target.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn exact_mib_is_not_truncated_and_invalid_repo_is_rejected_before_request() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/actions/jobs/1/logs"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", format!("{}/log", server.uri())),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/log"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-ratelimit-limit", "1")
                .insert_header("x-ratelimit-remaining", "0")
                .set_body_bytes(vec![b'a'; LOG_LIMIT]),
        )
        .mount(&server)
        .await;
    let client = GitHubClient::new(&server.uri(), "token").unwrap();
    let (_, truncated) = client.logs("o", "r", 1).await.unwrap();
    assert!(!truncated);
    let requests = server.received_requests().await.unwrap();
    assert!(!requests[1].headers.contains_key(AUTHORIZATION.as_str()));
    assert!(client.rate_limit().is_none());
    for part in ["", ".", "..", "bad/name", "bad?name"] {
        assert!(matches!(
            client.pulls(part, "r").await,
            Err(GitHubError::InvalidRepository)
        ));
    }
}

#[tokio::test]
async fn old_in_flight_response_does_not_populate_new_token_cache() {
    let server = MockServer::start().await;
    let (started, started_rx) = tokio::sync::oneshot::channel();
    let gate = Arc::new(std::sync::Barrier::new(2));
    Mock::given(method("GET"))
        .and(path("/repos/o/r/pulls"))
        .and(header("authorization", "Bearer old"))
        .respond_with(GateResponder {
            started: std::sync::Mutex::new(Some(started)),
            gate: Arc::clone(&gate),
            response: ResponseTemplate::new(200)
                .insert_header("etag", "old-etag")
                .set_body_json(vec![pull(1)]),
        })
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/pulls"))
        .and(header("authorization", "Bearer new"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![pull(2)]))
        .mount(&server)
        .await;
    let client = Arc::new(GitHubClient::new(&server.uri(), "old").unwrap());
    let pending = {
        let client = Arc::clone(&client);
        tokio::spawn(async move { client.pulls("o", "r").await.unwrap() })
    };
    started_rx.await.unwrap();
    client.set_token("new");
    gate.wait();
    assert_eq!(pending.await.unwrap()[0].number, 1);
    assert_eq!(client.pulls("o", "r").await.unwrap()[0].number, 2);
    let requests = server.received_requests().await.unwrap();
    let new_request = requests
        .iter()
        .find(|request| {
            request
                .headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                == Some("Bearer new")
        })
        .unwrap();
    assert!(!new_request.headers.contains_key("if-none-match"));
}

#[tokio::test]
async fn rate_limit_sources_and_latest_values_are_exact() {
    let server = MockServer::start().await;
    for (route, status, headers) in [
        ("remaining", 403, vec![("x-ratelimit-remaining", "0")]),
        ("retry", 403, vec![("retry-after", "30")]),
        (
            "reset",
            403,
            vec![
                ("x-ratelimit-reset", "1700000100"),
                ("x-ratelimit-remaining", "0"),
            ],
        ),
        ("default", 403, vec![("x-ratelimit-remaining", "0")]),
    ] {
        let mut response = ResponseTemplate::new(status);
        for (name, value) in headers {
            response = response.insert_header(name, value);
        }
        Mock::given(method("GET"))
            .and(path(format!("/{route}")))
            .respond_with(response)
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-ratelimit-limit", "5000")
                .insert_header("x-ratelimit-remaining", "4999")
                .insert_header("x-ratelimit-reset", "1700000200")
                .set_body_json(serde_json::json!({"login":"alice"})),
        )
        .mount(&server)
        .await;
    let now = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    let client =
        GitHubClient::with_clock(&server.uri(), "secret", Arc::new(FixedClock(now))).unwrap();
    assert!(matches!(
        client
            .get_bytes(Url::parse(&format!("{}/remaining", server.uri())).unwrap())
            .await,
        Err(GitHubError::RateLimited { .. })
    ));
    assert!(
        matches!(client.get_bytes(Url::parse(&format!("{}/retry", server.uri())).unwrap()).await, Err(GitHubError::RateLimited { retry_at }) if retry_at == now + chrono::Duration::seconds(30))
    );
    let reset_error = client
        .get_bytes(Url::parse(&format!("{}/reset", server.uri())).unwrap())
        .await
        .unwrap_err();
    assert!(
        matches!(reset_error, GitHubError::RateLimited { retry_at } if retry_at.timestamp() == 1_700_000_100),
        "{reset_error:?}"
    );
    assert!(
        matches!(client.get_bytes(Url::parse(&format!("{}/default", server.uri())).unwrap()).await, Err(GitHubError::RateLimited { retry_at }) if retry_at == now + chrono::Duration::seconds(60))
    );
    client.user().await.unwrap();
    let limits = client.rate_limit().unwrap();
    assert_eq!(limits.limit, Some(5000));
    assert_eq!(limits.remaining, Some(4999));
    assert_eq!(limits.reset.unwrap().timestamp(), 1_700_000_200);
}

#[tokio::test]
async fn network_and_log_target_errors_are_safe_and_log_errors_are_classified() {
    let unreachable = GitHubClient::new("http://127.0.0.1:1", "super-secret").unwrap();
    let network = unreachable.user().await.unwrap_err();
    assert!(matches!(network, GitHubError::Network));
    assert!(!format!("{} {:?}", network, network).contains("super-secret"));

    let source = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/actions/jobs/4/logs"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", "http://127.0.0.1:1/download?sig=signature"),
        )
        .mount(&source)
        .await;
    let client = GitHubClient::new(&source.uri(), "super-secret").unwrap();
    let failed = client.logs("o", "r", 4).await.unwrap_err();
    let rendered = format!("{} {:?}", failed, failed);
    assert!(matches!(failed, GitHubError::Network));
    assert!(!rendered.contains("super-secret"));
    assert!(!rendered.contains("signature"));

    let first = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/actions/jobs/5/logs"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&first)
        .await;
    let first_error = GitHubClient::new(&first.uri(), "token")
        .unwrap()
        .logs("o", "r", 5)
        .await
        .unwrap_err();
    assert!(matches!(first_error, GitHubError::Unauthorized));
    let second_source = MockServer::start().await;
    let second_target = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/actions/jobs/6/logs"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/log", second_target.uri())),
        )
        .mount(&second_source)
        .await;
    Mock::given(method("GET"))
        .and(path("/log"))
        .respond_with(ResponseTemplate::new(403).insert_header("retry-after", "5"))
        .mount(&second_target)
        .await;
    let second_error = GitHubClient::new(&second_source.uri(), "token")
        .unwrap()
        .logs("o", "r", 6)
        .await
        .unwrap_err();
    assert_eq!(second_error, GitHubError::Server(403));
}

#[tokio::test]
async fn redirect_limit_and_repeated_page_are_rejected() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/user"))
        .expect(4)
        .mount(&server)
        .await;
    let client = GitHubClient::new(&server.uri(), "token").unwrap();
    assert!(matches!(client.user().await, Err(GitHubError::Server(302))));

    let page_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/pulls"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(
                    "link",
                    format!("<{}/repos/o/r/pulls>; rel=\"next\"", page_server.uri()),
                )
                .set_body_json(Vec::<serde_json::Value>::new()),
        )
        .mount(&page_server)
        .await;
    let page_client = GitHubClient::new(&page_server.uri(), "token").unwrap();
    assert!(matches!(
        page_client.pulls("o", "r").await,
        Err(GitHubError::Decode)
    ));
}

#[tokio::test]
async fn plain_http_non_loopback_is_rejected() {
    assert!(matches!(
        GitHubClient::new("http://example.com", "token"),
        Err(GitHubError::InvalidBaseUrl)
    ));
}

fn repository(owner: &str, name: &str, private: bool, archived: bool) -> serde_json::Value {
    serde_json::json!({
        "owner": {"login": owner}, "name": name, "private": private, "archived": archived,
        "full_name": "ignore/me", "unknown": 42
    })
}

#[tokio::test]
async fn available_repos_follow_push_order_and_stop_after_three_pages() {
    for more in [false, true] {
        let server = MockServer::start().await;
        for (index, name) in ["z", "a", "b"].into_iter().enumerate() {
            let request = if index == 0 {
                Mock::given(method("GET"))
                    .and(path("/user/repos"))
                    .and(query_param(
                        "affiliation",
                        "owner,collaborator,organization_member",
                    ))
                    .and(query_param("sort", "pushed"))
                    .and(query_param("direction", "desc"))
                    .and(query_param("per_page", "100"))
            } else {
                Mock::given(method("GET")).and(path(format!("/page-{index}")))
            };
            let mut response =
                ResponseTemplate::new(200).set_body_json([repository("octo", name, false, false)]);
            if index < 2 || more {
                response =
                    response.insert_header("link", format!("</page-{}>; rel=\"next\"", index + 1));
            }
            request
                .and(header("authorization", "Bearer secret"))
                .respond_with(response)
                .expect(1)
                .mount(&server)
                .await;
        }
        let client = GitHubClient::new(&server.uri(), "secret").unwrap();
        let result = client.list_available_repos().await.unwrap();
        assert_eq!(result.truncated, more);
        assert_eq!(
            result
                .repos
                .iter()
                .map(|item| item.repo.name.as_str())
                .collect::<Vec<_>>(),
            ["z", "a", "b"]
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 3);
    }
}

#[tokio::test]
async fn available_repos_keep_first_active_spelling_and_privacy() {
    let server = MockServer::start().await;
    Mock::given(path("/user/repos"))
        .respond_with(ResponseTemplate::new(200).set_body_json([
            repository("octo", "old", false, true),
            repository("Octo", "Tools", true, false),
            repository("OCTO", "tools", false, false),
        ]))
        .mount(&server)
        .await;
    let result = GitHubClient::new(&server.uri(), "secret")
        .unwrap()
        .list_available_repos()
        .await
        .unwrap();
    assert_eq!(result.repos.len(), 1);
    let item = &result.repos[0];
    assert_eq!(item.repo.owner, "Octo");
    assert_eq!(item.repo.name, "Tools");
    assert!(item.private);
}

#[tokio::test]
async fn available_repos_require_all_fields() {
    for field in ["owner", "login", "name", "private", "archived"] {
        let server = MockServer::start().await;
        let mut item = repository("octo", "tools", false, false);
        let parent = if field == "login" {
            &mut item["owner"]
        } else {
            &mut item
        };
        parent.as_object_mut().unwrap().remove(field);
        Mock::given(path("/user/repos"))
            .respond_with(ResponseTemplate::new(200).set_body_json([item]))
            .mount(&server)
            .await;
        let client = GitHubClient::new(&server.uri(), "secret").unwrap();
        assert_eq!(
            client.list_available_repos().await,
            Err(GitHubError::Decode),
            "{field}"
        );
    }
}

#[tokio::test]
async fn owned_repos_only_fetches_first_created_page_and_reuses_etag() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/user/repos"))
        .and(header("if-none-match", "owned"))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .mount(&server)
        .await;
    let mut item = repository("octo", "tools", true, true);
    item["created_at"] = "2000-01-01T01:00:00+01:00".into();
    Mock::given(method("GET"))
        .and(path("/user/repos"))
        .and(query_param("affiliation", "owner"))
        .and(query_param("sort", "created"))
        .and(query_param("direction", "desc"))
        .and(query_param("per_page", "100"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", "</second>; rel=\"next\"")
                .insert_header("etag", "owned")
                .set_body_json([item]),
        )
        .expect(1)
        .mount(&server)
        .await;
    let client = GitHubClient::new(&server.uri(), "secret").unwrap();
    let page = client.owned_repos().await.unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    assert_eq!(
        page,
        [crate::OwnedRepo {
            repo: RepoId::new("octo", "tools"),
            archived: true,
            created_at: DateTime::from_timestamp(946684800, 0).unwrap(),
        }]
    );
    assert_eq!(client.owned_repos().await.unwrap(), page);
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn actions_cache_only_the_first_thirty_and_accept_missing_metadata() {
    let server = MockServer::start().await;
    let client = GitHubClient::new(&server.uri(), "secret").unwrap();
    let route = "/repos/o/r/actions/runs";
    let body = serde_json::json!({"workflow_runs":[
        {"id":1}, {"id":2,"head_branch":null,"actor":null,"display_title":null,"run_number":null},
        {"id":3,"head_branch":"main","actor":{"login":"alice"},"display_title":"build","run_number":7},
        {"id":4,"actor":{}}, {"id":5,"actor":{"login":null}}
    ]});
    let first = Mock::given(method("GET"))
        .and(path(route))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"runs\"")
                .insert_header("link", format!("<{}/more>; rel=\"next\"", server.uri()))
                .set_body_json(body),
        )
        .expect(1)
        .mount_as_scoped(&server)
        .await;
    assert_eq!(client.actions("o", "r").await.unwrap().len(), 5);
    drop(first);
    Mock::given(method("GET"))
        .and(path(route))
        .and(header("if-none-match", "\"runs\""))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .mount(&server)
        .await;
    let runs = client.actions("o", "r").await.unwrap();
    assert_eq!(
        runs[2].actor.as_ref().unwrap().login.as_deref(),
        Some("alice")
    );
    assert_eq!(runs[2].head_branch.as_deref(), Some("main"));
    assert_eq!(runs[2].display_title.as_deref(), Some("build"));
    assert_eq!(runs[2].run_number, Some(7));
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests
        .iter()
        .all(|r| r.url.query() == Some("per_page=30")));
}
