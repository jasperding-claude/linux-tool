//! Messages between the desktop application and the agent on a CI machine.
//!
//! Both directions carry one JSON object per line. Before its first message
//! the agent prints [`PREAMBLE`], so that the desktop can skip whatever login
//! scripts print. Nothing in the protocol can change the machine.
//!
//! Conventions: times are UTC milliseconds, sizes are bytes, rates are bytes
//! per second, and CPU usage is in cores (1.0 is one busy core). A value that
//! could not be determined is `None`, never zero.

mod line;
mod message;
mod read;

pub use line::{LineReader, LineTooLong, MAX_LINE};
pub use message::*;
pub use read::{AgentReader, InvalidRequest, ReadError, RequestReader, Upgrade, MAX_NOISE};

/// Protocol version spoken by this release.
pub const VERSION: u32 = 1;

/// First line the agent prints, without the line break.
pub const PREAMBLE: &str = "PR-MONITOR-AGENT/1";
