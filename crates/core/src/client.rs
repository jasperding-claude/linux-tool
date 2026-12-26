use crate::{
    cache::{CacheEntry, CacheKey, CacheStore},
    error::GitHubError,
    logs::{self, ERROR_BODY_LIMIT, LOG_TOTAL_TIMEOUT},
    model::*,
    pagination::{self, ListShape, PageGuard},
    AvailableRepo, AvailableRepos, RepoId,
};
use chrono::{DateTime, Duration, Utc};
use reqwest::{header, Client, Response, StatusCode};
use serde::de::DeserializeOwned;
use std::sync::{Arc, Mutex, RwLock};
use url::Url;

const API_VERSION: &str = "2022-11-28";
const USER_AGENT: &str = "pr-monitor";
const MAX_API_REDIRECTS: usize = 3;

/// Supplies the current time for rate-limit calculations.
pub trait Clock: Send + Sync {
    /// Returns the current UTC time.
    fn now(&self) -> DateTime<Utc>;
}

/// A wall-clock implementation used by the application.
#[derive(Clone, Default)]
pub struct SystemClock;
impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// The most recent rate-limit headers observed by the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateLimitInfo {
    /// The request limit, when supplied.
    pub limit: Option<u64>,
    /// The remaining request count, when supplied.
    pub remaining: Option<u64>,
    /// The reset instant, when valid.
    pub reset: Option<DateTime<Utc>>,
}

#[derive(Clone)]
struct AuthState {
    token: String,
    generation: u64,
    rate_limit: Option<RateLimitInfo>,
}

#[derive(Clone, Debug)]
struct CachedResponse {
    body: Vec<u8>,
    link: Option<String>,
}

/// A read-only GitHub REST API client.
#[derive(Clone)]
pub struct GitHubClient {
    http: Client,
    base: Url,
    auth: Arc<RwLock<AuthState>>,
    cache: Arc<Mutex<CacheStore>>,
    clock: Arc<dyn Clock>,
}

impl GitHubClient {
    /// Creates a client for `base` with the supplied token.
    pub fn new(base: &str, token: impl Into<String>) -> Result<Self, GitHubError> {
        Self::with_clock(base, token, Arc::new(SystemClock))
    }

    /// Creates a client with an injected clock.
    pub fn with_clock(
        base: &str,
        token: impl Into<String>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, GitHubError> {
        let mut base_url = Url::parse(base).map_err(|_| GitHubError::InvalidBaseUrl)?;
        if base_url.host().is_none()
            || !matches!(base_url.scheme(), "http" | "https")
            || base_url.query().is_some()
            || base_url.fragment().is_some()
        {
            return Err(GitHubError::InvalidBaseUrl);
        }
        if base_url.scheme() == "http" && !is_loopback(&base_url) {
            return Err(GitHubError::InvalidBaseUrl);
        }
        if !base_url.path().ends_with('/') {
            base_url.set_path(&format!("{}/", base_url.path()));
        }
        let http = Client::builder()
            .use_rustls_tls()
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| GitHubError::ClientBuild)?;
        Ok(Self {
            http,
            base: base_url,
            auth: Arc::new(RwLock::new(AuthState {
                token: token.into(),
                generation: 0,
                rate_limit: None,
            })),
            cache: Arc::new(Mutex::new(CacheStore::new())),
            clock,
        })
    }

    /// Replaces the token for this client and every clone of it.
    pub fn set_token(&self, token: impl Into<String>) {
        let mut auth = self
            .auth
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        auth.token = token.into();
        auth.generation = auth.generation.wrapping_add(1);
        auth.rate_limit = None;
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// Returns the most recently observed API rate-limit headers.
    pub fn rate_limit(&self) -> Option<RateLimitInfo> {
        self.auth
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .rate_limit
            .clone()
    }

    fn auth_snapshot(&self) -> (String, u64) {
        let auth = self
            .auth
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (auth.token.clone(), auth.generation)
    }

    fn same_origin(&self, url: &Url) -> bool {
        url.origin() == self.base.origin()
    }

    fn append_segments(&self, segments: &[&str]) -> Url {
        let mut url = self.base.clone();
        let mut path = url.path().to_owned();
        if !path.ends_with('/') {
            path.push('/');
        }
        for segment in segments {
            path.push_str(&urlencoding::encode(segment));
            path.push('/');
        }
        url.set_path(&path);
        url
    }

    fn repo(&self, owner: &str, repo: &str) -> Result<Url, GitHubError> {
        validate_repo_part(owner)?;
        validate_repo_part(repo)?;
        Ok(self.append_segments(&["repos", owner, repo]))
    }

    async fn get<T: DeserializeOwned>(&self, url: Url) -> Result<T, GitHubError> {
        let response = self.get_bytes(url).await?;
        serde_json::from_slice(&response.body).map_err(|_| GitHubError::Decode)
    }

    async fn get_bytes(&self, url: Url) -> Result<CachedResponse, GitHubError> {
        if !self.same_origin(&url) {
            return Err(GitHubError::Forbidden);
        }
        let (token, generation) = self.auth_snapshot();
        let key = CacheKey {
            generation,
            url: url.to_string(),
        };
        let old = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&key);
        let mut request_url = url;
        let mut redirects = 0;
        let response = loop {
            let mut request = self.api_request(request_url.clone(), &token);
            if let Some(entry) = &old {
                if let Some(etag) = &entry.etag {
                    request = request.header(header::IF_NONE_MATCH, etag);
                }
            }
            let response = request.send().await.map_err(|_| GitHubError::Network)?;
            self.record_rate_limit(response.headers(), generation);
            if is_followable_redirect(response.status()) {
                if redirects >= MAX_API_REDIRECTS {
                    return Err(GitHubError::Server(response.status().as_u16()));
                }
                let location = response
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or(GitHubError::Decode)?;
                let target = request_url
                    .join(location)
                    .map_err(|_| GitHubError::Decode)?;
                if !self.same_origin(&target) {
                    return Err(GitHubError::Forbidden);
                }
                request_url = target;
                redirects += 1;
                continue;
            }
            break response;
        };
        if response.status() == StatusCode::NOT_MODIFIED {
            return old
                .map(|entry| CachedResponse {
                    body: entry.body,
                    link: entry.link,
                })
                .ok_or(GitHubError::Decode);
        }
        if !response.status().is_success() {
            return Err(self.classify(response).await);
        }
        let etag = response
            .headers()
            .get(header::ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let link = response_link(&response);
        let body = response
            .bytes()
            .await
            .map_err(|_| GitHubError::Network)?
            .to_vec();
        let auth = self
            .auth
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if auth.generation == generation {
            self.cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(
                    key,
                    CacheEntry {
                        etag,
                        body: body.clone(),
                        link: link.clone(),
                    },
                );
        }
        Ok(CachedResponse { body, link })
    }

    fn api_request(&self, url: Url, token: &str) -> reqwest::RequestBuilder {
        self.http
            .get(url)
            .header(header::ACCEPT, "application/vnd.github+json")
            .header("X-GitHub-Api-Version", API_VERSION)
            .header(header::USER_AGENT, USER_AGENT)
            .bearer_auth(token)
    }

    async fn classify(&self, response: Response) -> GitHubError {
        let status = response.status();
        let headers = response.headers().clone();
        let text = String::from_utf8_lossy(&logs::read_limited(response, ERROR_BODY_LIMIT).await)
            .to_ascii_lowercase();
        if status == StatusCode::UNAUTHORIZED {
            return GitHubError::Unauthorized;
        }
        if status == StatusCode::NOT_FOUND {
            return GitHubError::NotFound;
        }
        if status == StatusCode::FORBIDDEN {
            if headers.contains_key("retry-after")
                || headers
                    .get("x-ratelimit-remaining")
                    .and_then(|value| value.to_str().ok())
                    == Some("0")
                || text.contains("secondary rate limit")
            {
                return self.rate_limited(&headers);
            }
            return GitHubError::Forbidden;
        }
        if status == StatusCode::TOO_MANY_REQUESTS {
            return self.rate_limited(&headers);
        }
        GitHubError::Server(status.as_u16())
    }

    fn rate_limited(&self, headers: &header::HeaderMap) -> GitHubError {
        let now = self.clock.now();
        let retry_after = headers
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|seconds| *seconds >= 0)
            .and_then(Duration::try_seconds)
            .and_then(|duration| now.checked_add_signed(duration));
        let reset = headers
            .get("x-ratelimit-reset")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<i64>().ok())
            .and_then(|seconds| DateTime::from_timestamp(seconds, 0));
        GitHubError::RateLimited {
            retry_at: retry_after
                .or(reset)
                .or_else(|| now.checked_add_signed(Duration::seconds(60)))
                .unwrap_or(now),
        }
    }

    fn record_rate_limit(&self, headers: &header::HeaderMap, generation: u64) {
        let info = RateLimitInfo {
            limit: headers.get("x-ratelimit-limit").and_then(parse_header_u64),
            remaining: headers
                .get("x-ratelimit-remaining")
                .and_then(parse_header_u64),
            reset: headers
                .get("x-ratelimit-reset")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<i64>().ok())
                .and_then(|seconds| DateTime::from_timestamp(seconds, 0)),
        };
        if info.limit.is_none() && info.remaining.is_none() && info.reset.is_none() {
            return;
        }
        let mut auth = self
            .auth
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if auth.generation == generation {
            auth.rate_limit = Some(info);
        }
    }

    async fn list<T: DeserializeOwned>(
        &self,
        first: Url,
        shape: ListShape,
    ) -> Result<Vec<T>, GitHubError> {
        let mut next = Some(first);
        let mut guard = PageGuard::new();
        let mut output = Vec::new();
        while let Some(url) = next.take() {
            guard.visit(&url)?;
            let response = self.get_bytes(url).await?;
            let value: serde_json::Value =
                serde_json::from_slice(&response.body).map_err(|_| GitHubError::Decode)?;
            let values = match shape {
                ListShape::Array => value.as_array().ok_or(GitHubError::Decode)?,
                ListShape::Object(field) => value
                    .get(field)
                    .and_then(serde_json::Value::as_array)
                    .ok_or(GitHubError::Decode)?,
            };
            output.extend(
                values
                    .iter()
                    .map(|item| {
                        serde_json::from_value(item.clone()).map_err(|_| GitHubError::Decode)
                    })
                    .collect::<Result<Vec<T>, _>>()?,
            );
            next = pagination::parse_next_link(response.link.as_deref(), &self.base)?;
        }
        Ok(output)
    }

    /// Fetches the authenticated user's login.
    pub async fn user(&self) -> Result<User, GitHubError> {
        let mut url = self.append_segments(&["user"]);
        let path = url.path().trim_end_matches('/').to_owned();
        url.set_path(&path);
        self.get(url).await
    }

    /// Fetches the first page of repositories owned by the authenticated user.
    pub async fn owned_repos(&self) -> Result<Vec<crate::OwnedRepo>, GitHubError> {
        #[derive(serde::Deserialize)]
        struct Repository {
            owner: User,
            name: String,
            archived: bool,
            created_at: DateTime<Utc>,
        }

        let mut url = self.append_segments(&["user"]);
        append_path(&mut url, "repos");
        url.query_pairs_mut()
            .append_pair("affiliation", "owner")
            .append_pair("sort", "created")
            .append_pair("direction", "desc")
            .append_pair("per_page", "100");
        let page: Vec<Repository> = self.get(url).await?;
        page.into_iter()
            .map(|item| {
                let repo = RepoId::new(item.owner.login, item.name);
                if !repo.is_valid() {
                    return Err(GitHubError::Decode);
                }
                Ok(crate::OwnedRepo {
                    repo,
                    archived: item.archived,
                    created_at: item.created_at,
                })
            })
            .collect()
    }

    /// Lists up to three pages of unarchived repositories in push order.
    pub async fn list_available_repos(&self) -> Result<AvailableRepos, GitHubError> {
        #[derive(serde::Deserialize)]
        struct Repository {
            owner: User,
            name: String,
            private: bool,
            archived: bool,
        }

        let mut url = self.append_segments(&["user"]);
        append_path(&mut url, "repos");
        url.query_pairs_mut()
            .append_pair("affiliation", "owner,collaborator,organization_member")
            .append_pair("sort", "pushed")
            .append_pair("direction", "desc")
            .append_pair("per_page", "100");

        let mut guard = PageGuard::new();
        let mut output = AvailableRepos::default();
        for _ in 0..3 {
            guard.visit(&url)?;
            let response = self.get_bytes(url).await?;
            let page: Vec<Repository> =
                serde_json::from_slice(&response.body).map_err(|_| GitHubError::Decode)?;
            for item in page {
                let repo = RepoId::new(item.owner.login, item.name);
                if !item.archived && !output.repos.iter().any(|entry| entry.repo == repo) {
                    output.repos.push(AvailableRepo {
                        repo,
                        private: item.private,
                    });
                }
            }
            let Some(next) = pagination::parse_next_link(response.link.as_deref(), &self.base)?
            else {
                return Ok(output);
            };
            url = next;
        }
        output.truncated = true;
        Ok(output)
    }

    /// Fetches open pull requests ordered by most recently updated.
    pub async fn pulls(&self, owner: &str, repo: &str) -> Result<Vec<PullRequest>, GitHubError> {
        let mut url = self.repo(owner, repo)?;
        append_path(&mut url, "pulls");
        url.query_pairs_mut()
            .append_pair("state", "open")
            .append_pair("sort", "updated")
            .append_pair("direction", "desc")
            .append_pair("per_page", "100");
        self.list(url, ListShape::Array).await
    }

    /// Fetches the latest 30 runs across all events, without following pagination.
    pub async fn actions(&self, owner: &str, repo: &str) -> Result<Vec<WorkflowRun>, GitHubError> {
        #[derive(serde::Deserialize)]
        struct Page {
            workflow_runs: Vec<WorkflowRun>,
        }
        let mut url = self.repo(owner, repo)?;
        append_path(&mut url, "actions");
        append_path(&mut url, "runs");
        url.query_pairs_mut().append_pair("per_page", "30");
        Ok(self.get::<Page>(url).await?.workflow_runs)
    }

    /// Fetches workflow runs for a commit.
    pub async fn runs(
        &self,
        owner: &str,
        repo: &str,
        sha: &str,
    ) -> Result<Vec<WorkflowRun>, GitHubError> {
        let mut url = self.repo(owner, repo)?;
        append_path(&mut url, "actions");
        append_path(&mut url, "runs");
        url.query_pairs_mut()
            .append_pair("head_sha", sha)
            .append_pair("per_page", "100");
        self.list(url, ListShape::Object("workflow_runs")).await
    }

    /// Fetches the latest jobs for a workflow run.
    pub async fn jobs(&self, owner: &str, repo: &str, id: u64) -> Result<Vec<Job>, GitHubError> {
        let mut url = self.repo(owner, repo)?;
        append_path(&mut url, "actions");
        append_path(&mut url, "runs");
        append_path(&mut url, &id.to_string());
        append_path(&mut url, "jobs");
        url.query_pairs_mut()
            .append_pair("filter", "latest")
            .append_pair("per_page", "100");
        self.list(url, ListShape::Object("jobs")).await
    }

    /// Downloads a completed job's log, retaining at most its final MiB.
    pub async fn logs(
        &self,
        owner: &str,
        repo: &str,
        id: u64,
    ) -> Result<(String, bool), GitHubError> {
        let mut url = self.repo(owner, repo)?;
        append_path(&mut url, "actions");
        append_path(&mut url, "jobs");
        append_path(&mut url, &id.to_string());
        append_path(&mut url, "logs");
        let (token, generation) = self.auth_snapshot();
        let response = self
            .api_request(url, &token)
            .send()
            .await
            .map_err(|_| GitHubError::Network)?;
        self.record_rate_limit(response.headers(), generation);
        if !response.status().is_redirection() {
            return Err(self.classify(response).await);
        }
        let location = response
            .headers()
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or(GitHubError::Decode)?;
        let target = self.base.join(location).map_err(|_| GitHubError::Decode)?;
        if target.scheme() != "https"
            && !(self.base.scheme() == "http" && target.scheme() == "http")
        {
            return Err(GitHubError::Forbidden);
        }
        let target_response = self
            .http
            .get(target)
            .timeout(LOG_TOTAL_TIMEOUT)
            .send()
            .await
            .map_err(|_| GitHubError::Network)?;
        if !target_response.status().is_success() {
            // The target is a storage host, so its status says nothing about
            // the GitHub token or rate limit.
            return Err(GitHubError::Server(target_response.status().as_u16()));
        }
        logs::read_log(target_response).await
    }
}

fn append_path(url: &mut Url, segment: &str) {
    let mut path = url.path().to_owned();
    if !path.ends_with('/') {
        path.push('/');
    }
    path.push_str(&urlencoding::encode(segment));
    url.set_path(&path);
}

fn validate_repo_part(value: &str) -> Result<(), GitHubError> {
    if value.is_empty()
        || value == "."
        || value == ".."
        || !value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(GitHubError::InvalidRepository);
    }
    Ok(())
}

fn parse_header_u64(value: &header::HeaderValue) -> Option<u64> {
    value.to_str().ok()?.parse().ok()
}
fn response_link(response: &Response) -> Option<String> {
    let values = response
        .headers()
        .get_all(header::LINK)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect::<Vec<_>>();
    (!values.is_empty()).then(|| values.join(","))
}
fn is_followable_redirect(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    )
}
fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

#[cfg(test)]
mod tests;
