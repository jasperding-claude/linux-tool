//! GitHub API client and platform-independent business logic.

/// Name used by the desktop application.
pub const APPLICATION_NAME: &str = "PR Monitor";

mod cache;
mod client;
mod engine;
mod error;
mod logs;
mod model;
mod monitor;
mod notification;
mod pagination;
mod status;

pub use client::{Clock, GitHubClient, RateLimitInfo, SystemClock};
pub use engine::*;
pub use error::GitHubError;
pub use model::*;
pub use monitor::{DataSource, Monitor, MonitorHandle};
pub use notification::*;
pub use status::*;
