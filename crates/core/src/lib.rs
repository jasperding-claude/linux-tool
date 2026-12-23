//! GitHub API client and platform-independent business logic.

/// Name used by the desktop application.
pub const APPLICATION_NAME: &str = "PR Monitor";

mod cache;
mod client;
mod error;
mod logs;
mod model;
mod pagination;
mod status;

pub use client::{Clock, GitHubClient, RateLimitInfo, SystemClock};
pub use error::GitHubError;
pub use model::*;
pub use status::*;
