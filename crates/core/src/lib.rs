//! GitHub API client and platform-independent business logic.

/// Name used by the desktop application.
pub const APPLICATION_NAME: &str = "PR Monitor";

mod action_notifications;
mod app;
mod auto_add;
mod cache;
mod client;
mod config;
mod engine;
mod error;
mod links;
mod logs;
pub mod machines;
mod model;
mod monitor;
mod notification;
mod pagination;
mod repo_input;
mod status;
mod token_store;

pub use app::*;
pub use auto_add::*;
pub use client::{Clock, GitHubClient, RateLimitInfo, SystemClock};
pub use config::*;
pub use engine::*;
pub use error::GitHubError;
pub use links::github_link;
pub use model::*;
pub use monitor::{DataSource, Monitor, MonitorHandle};
pub use notification::*;
pub use repo_input::InvalidRepo;
pub use status::*;
pub use token_store::*;
