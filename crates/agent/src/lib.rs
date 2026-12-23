//! Measures a Linux CI machine for the desktop application.

mod host;
mod root;

pub use host::HostSampler;
pub use root::Root;

use std::time::Duration;

/// Time between two samples.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(2);
