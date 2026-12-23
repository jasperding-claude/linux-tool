//! Decisions for one destination. Both clocks are in milliseconds.

use super::history::Cache;
use crate::Machine;
use pr_monitor_protocol::{AgentMessage, GetHistory, Hello, ReadError, Sample, Upgrade};
use serde::Serialize;

/// Why the last SSH session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Network or unclassified SSH failure.
    Interrupted,
    /// SSH authentication failed.
    LoginDenied,
    /// SSH could not verify the host.
    UnknownHostKey,
    /// The remote host identification changed.
    ChangedHostKey,
    /// The remote command was not found.
    AgentMissing,
    /// The agent socket is unavailable.
    ServiceStopped,
    /// The login lacks socket permissions.
    SocketDenied,
    /// The agent protocol is older.
    UpgradeAgent,
    /// The desktop protocol is older.
    UpgradeDesktop,
    /// Unexpected protocol output.
    InvalidOutput,
}

impl Reason {
    pub(super) fn exit(code: Option<i32>, stderr: &str, noise: bool) -> Self {
        match code {
            Some(127) => Self::AgentMissing,
            Some(10) => Self::ServiceStopped,
            Some(11) => Self::SocketDenied,
            _ if stderr.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") => Self::ChangedHostKey,
            _ if stderr.contains("Host key verification failed") => Self::UnknownHostKey,
            _ if stderr.contains("Permission denied") => Self::LoginDenied,
            Some(255) => Self::Interrupted,
            _ if noise => Self::InvalidOutput,
            _ => Self::Interrupted,
        }
    }
}

impl From<ReadError> for Reason {
    fn from(error: ReadError) -> Self {
        match error.upgrade() {
            Some(Upgrade::Agent) => Self::UpgradeAgent,
            Some(Upgrade::Desktop) => Self::UpgradeDesktop,
            None => Self::InvalidOutput,
        }
    }
}

/// Current SSH session or scheduled retry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Connection {
    /// Waiting for the first hello.
    Connecting,
    /// The agent introduced itself.
    Connected,
    /// Suspended until a retry or wake.
    Waiting {
        /// Classified failure.
        reason: Reason,
        /// Last 4 KiB of diagnostic text.
        stderr: String,
        /// Next attempt on the desktop clock.
        retry_at: i64,
    },
}

/// One machine_changed payload. All timestamps use the desktop clock.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MachineState {
    /// Identity and editable settings.
    #[serde(flatten)]
    pub machine: Machine,
    /// Increases independently for each machine.
    pub revision: u64,
    /// Final event for a deleted destination.
    pub removed: bool,
    /// SSH status and last failure while waiting.
    pub connection: Connection,
    /// Last successful introduction.
    pub hello: Option<Hello>,
    /// Most recent measurement, including during outages.
    pub sample: Option<Sample>,
    /// Measurement time on the desktop timeline.
    pub last_sample_at: Option<i64>,
    /// No fresh measurement for ten seconds.
    pub stale: bool,
    /// Desktop time minus agent time, in milliseconds.
    pub clock_offset_ms: i64,
    /// The clock difference exceeds thirty seconds.
    pub clock_skewed: bool,
    /// At least one historical point can be displayed.
    pub history_available: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Now {
    pub wall: i64,
    pub mono: i64,
}

pub(super) struct Engine {
    pub state: MachineState,
    pub history: Cache,
    previous: Now,
    last_received: Option<i64>,
    activity: i64,
    connected_at: Option<i64>,
    retry: Option<i64>,
    backoff: i64,
    agent_time: i64,
}

impl Engine {
    pub fn new(machine: Machine, revision: u64, now: Now) -> Self {
        Self {
            state: MachineState {
                machine,
                revision,
                removed: false,
                connection: Connection::Connecting,
                hello: None,
                sample: None,
                last_sample_at: None,
                stale: false,
                clock_offset_ms: 0,
                clock_skewed: false,
                history_available: false,
            },
            previous: now,
            activity: now.mono,
            last_received: None,
            connected_at: None,
            retry: None,
            backoff: 1000,
            history: Cache::default(),
            agent_time: 0,
        }
    }

    pub fn restart(&mut self, now: Now) {
        self.state.connection = Connection::Connecting;
        self.activity = now.mono;
        self.end_session(now);
        self.retry = None;
    }

    fn end_session(&mut self, now: Now) {
        if self
            .connected_at
            .take()
            .is_some_and(|at| now.mono - at >= 60_000)
        {
            self.backoff = 1000;
        }
    }

    pub fn fail(&mut self, now: Now, reason: Reason, stderr: String, jitter: i64) {
        self.end_session(now);
        let base = match reason {
            Reason::Interrupted => {
                let delay = self.backoff;
                self.backoff = (delay * 2).min(60_000);
                delay
            }
            Reason::ServiceStopped | Reason::SocketDenied => 60_000,
            _ => 300_000,
        };
        let delay = base * (100 + jitter.clamp(-20, 20)) / 100;
        self.retry = Some(now.mono + delay);
        self.state.connection = Connection::Waiting {
            reason,
            stderr,
            retry_at: now.wall + delay,
        };
    }

    // Cap the pause so wake detection still runs when a retry is minutes away.
    pub fn pause_ms(&self, now: Now) -> u64 {
        let mut due = self.retry.unwrap_or(self.activity + 30_000);
        if !self.state.stale && (self.last_received.is_some() || self.retry.is_none()) {
            due = due.min(self.last_received.unwrap_or(self.activity) + 10_000);
        }
        (due - now.mono).clamp(0, 1000) as u64
    }

    // Check before processing buffered input: it may predate a sleep.
    pub fn tick(&mut self, now: Now) -> bool {
        let elapsed = now.mono - self.previous.mono;
        let woke = now.wall - self.previous.wall - elapsed >= 30_000;
        self.previous = now;
        self.history
            .expire(now.wall.saturating_sub(self.state.clock_offset_ms));
        self.state.history_available = self.history.available();
        if self.last_received.is_some_and(|at| now.mono - at >= 10_000)
            || woke
            || self.last_received.is_none()
                && now.mono - self.activity >= 10_000
                && self.retry.is_none()
        {
            self.state.stale = true;
        }
        if woke
            || self
                .retry
                .map_or(now.mono - self.activity >= 30_000, |at| now.mono >= at)
        {
            self.restart(now);
            return true;
        }
        false
    }

    pub fn receive(&mut self, now: Now, message: AgentMessage) -> Option<GetHistory> {
        match message {
            AgentMessage::Hello(mut hello) => {
                self.agent_time = hello.time;
                let same = self
                    .state
                    .hello
                    .as_ref()
                    .is_some_and(|old| old.start_id == hello.start_id);
                self.history.reconnect(same, hello.time);
                let offset = now.wall.saturating_sub(hello.time);
                self.state.clock_offset_ms = offset;
                self.state.clock_skewed = offset.unsigned_abs() > 30_000;
                hello.time = now.wall;
                self.state.hello = Some(hello);
                self.state.connection = Connection::Connected;
                self.connected_at = Some(now.mono);
                self.activity = now.mono;
            }
            AgentMessage::Sample(mut sample) => {
                self.agent_time = sample.time;
                let offset = self.state.clock_offset_ms;
                sample.time = sample.time.saturating_add(offset);
                for job in sample.runners.iter_mut().filter_map(|r| r.job.as_mut()) {
                    job.started_at = job.started_at.map(|time| time.saturating_add(offset));
                }
                self.state.last_sample_at = Some(sample.time);
                self.state.sample = Some(sample);
                self.state.stale = false;
                self.last_received = Some(now.mono);
                self.activity = now.mono;
            }
            AgentMessage::History(result) => {
                if !self.history.accept(result) {
                    return None;
                }
                self.history
                    .expire(now.wall.saturating_sub(self.state.clock_offset_ms));
            }
            AgentMessage::Error(error) => {
                self.history.failed(error.request_id);
                return None;
            }
        }
        self.state.history_available = self.history.available();
        self.history.request(self.agent_time, now.mono)
    }
}

#[cfg(test)]
mod tests;
