//! Measures a Linux CI machine for the desktop application.

mod cli;
mod history;
mod host;
mod root;
mod runner;
mod service;

pub use cli::run;
pub use host::HostSampler;
pub use root::Root;

use std::time::Duration;

/// Time between two samples.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(2);
