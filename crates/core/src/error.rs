use chrono::{DateTime, Utc};
use thiserror::Error;

/// Errors returned by the GitHub client.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum GitHubError {
    /// The token was rejected by GitHub.
    #[error("unauthorized")]
    Unauthorized,
    /// The request is not allowed.
    #[error("forbidden")]
    Forbidden,
    /// The requested resource does not exist.
    #[error("not found")]
    NotFound,
    /// GitHub asked the caller to wait before trying again.
    #[error("rate limited until {retry_at}")]
    RateLimited { retry_at: DateTime<Utc> },
    /// The request could not reach the server.
    #[error("network error")]
    Network,
    /// The server returned an unexpected error response.
    #[error("server error ({0})")]
    Server(u16),
    /// The response did not have the expected JSON shape.
    #[error("decode error")]
    Decode,
    /// The configured API base URL is invalid.
    #[error("invalid API base URL")]
    InvalidBaseUrl,
    /// The repository owner or name is invalid.
    #[error("invalid repository")]
    InvalidRepository,
    /// The HTTP client could not be constructed.
    #[error("HTTP client build error")]
    ClientBuild,
    /// The request was dropped because its result is no longer wanted.
    #[error("request cancelled")]
    Cancelled,
}
