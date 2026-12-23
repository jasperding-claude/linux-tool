//! The messages themselves.

use crate::line::{LineTooLong, MAX_LINE};
use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;

/// Allowed values of [`GetHistory::max_points`].
pub const HISTORY_POINTS: RangeInclusive<u32> = 1..=2000;

/// Sent by the agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentMessage {
    /// Always the first message.
    Hello(Hello),
    /// A measurement, sent at the sampling interval.
    Sample(Sample),
    /// Answers [`Request::GetHistory`].
    History(History),
    /// A request could not be answered.
    Error(RequestError),
}

/// Sent by the desktop application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// Asks for past measurements.
    GetHistory(GetHistory),
}

impl AgentMessage {
    pub(crate) const TYPES: [&'static str; 4] = ["hello", "sample", "history", "error"];

    /// Encodes the message, including the line break.
    pub fn to_line(&self) -> Result<Vec<u8>, LineTooLong> {
        to_line(self)
    }
}

impl Request {
    pub(crate) const TYPES: [&'static str; 1] = ["get_history"];

    /// Encodes the request, including the line break.
    pub fn to_line(&self) -> Result<Vec<u8>, LineTooLong> {
        to_line(self)
    }
}

fn to_line(message: &impl Serialize) -> Result<Vec<u8>, LineTooLong> {
    // These types hold nothing that JSON cannot represent, and writing to
    // memory does not fail, so an error can only mean "does not fit".
    let mut line = serde_json::to_vec(message).map_err(|_| LineTooLong)?;
    if line.len() > MAX_LINE {
        return Err(LineTooLong);
    }
    line.push(b'\n');
    Ok(line)
}

/// Introduces the agent and its machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// Protocol version. Other fields are only read if it is [`crate::VERSION`].
    pub protocol: u32,
    /// Release of the agent.
    pub agent_version: String,
    /// Host name of the machine.
    pub hostname: String,
    /// Random for each start of the agent. History is lost when it changes.
    pub start_id: String,
    /// Clock of the machine when this was sent.
    pub time: i64,
    /// Number of CPU cores.
    pub cpu_cores: Option<u32>,
    /// Installed memory.
    pub memory_total: Option<u64>,
    /// Time between samples in milliseconds.
    pub sample_interval: u32,
}

/// The state of the machine at one instant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    /// When it was taken.
    pub time: i64,
    /// The machine as a whole.
    pub host: HostSample,
    /// Every known runner.
    pub runners: Vec<RunnerSample>,
    /// The system hides processes of other users, so runner states are unknown.
    #[serde(default)]
    pub processes_restricted: bool,
}

/// Resources of the whole machine.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostSample {
    /// CPU usage since the previous sample.
    pub cpu: Option<Cpu>,
    /// Memory in use.
    pub memory: Option<Memory>,
    /// Load averages.
    pub load: Option<Load>,
    /// Traffic of all physical interfaces.
    pub network: Option<Network>,
    /// Mounted local file systems.
    pub disks: Option<Vec<Disk>>,
    /// Traffic of all physical disks.
    pub disk_io: Option<DiskIo>,
    /// Absent on agents predating container statistics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub containers: Option<Containers>,
}

/// Container measurements independent of runner process trees.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Containers {
    /// No unified cgroup hierarchy.
    Unsupported,
    /// A successful scan, possibly empty.
    Ready {
        /// Number before truncation.
        count: u32,
        /// Cores across all containers, once all baselines are available.
        cpu: Option<f64>,
        /// Working set across all containers in bytes.
        memory: u64,
        /// Up to 50 containers in descending memory order.
        items: Vec<Container>,
    },
    /// Discovery or measurement failed.
    #[serde(other)]
    Failed,
}

/// One outermost container on the machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Container {
    /// First twelve hexadecimal digits.
    pub id: String,
    /// Cores since the previous measurement.
    pub cpu: Option<f64>,
    /// Working set in bytes.
    pub memory: u64,
    /// Tasks in the cgroup.
    pub processes: u64,
    /// Timing suggests a possible association, never ownership.
    pub possible_job: bool,
}

/// CPU usage in cores.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Cpu {
    /// Doing work.
    pub busy: f64,
    /// Idle while waiting for disks. Not part of `busy`.
    pub iowait: f64,
    /// Taken by the hypervisor. Part of `busy`.
    pub steal: f64,
}

/// Memory in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    /// Not available to new programs.
    pub used: u64,
    /// Usable by the system.
    pub total: u64,
    /// Swap in use.
    pub swap_used: Option<u64>,
    /// Swap space, zero if there is none.
    pub swap_total: Option<u64>,
}

/// Load averages over the last minutes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Load {
    /// One minute.
    pub one: f64,
    /// Five minutes.
    pub five: f64,
    /// Fifteen minutes.
    pub fifteen: f64,
}

/// Network traffic in bytes per second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Network {
    /// Received.
    pub received: u64,
    /// Sent.
    pub sent: u64,
}

/// Disk traffic in bytes per second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskIo {
    /// Read.
    pub read: u64,
    /// Written.
    pub written: u64,
}

/// One mounted file system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    /// Where it is mounted.
    pub mount: String,
    /// Its space, if the file system answered.
    pub space: Option<DiskSpace>,
}

/// Space of a file system in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskSpace {
    /// Occupied.
    pub used: u64,
    /// Free for ordinary users.
    pub available: u64,
}

/// One self-hosted runner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunnerSample {
    /// Installation directory, which identifies the runner on its machine.
    pub directory: String,
    /// Name on GitHub, if the runner is registered with the agent.
    pub name: Option<String>,
    /// Repository, organization or enterprise it belongs to.
    pub github_url: Option<String>,
    /// Whether it was registered with the agent, or merely found running.
    pub registered: bool,
    /// What it is doing, or `None` if that cannot be seen.
    pub state: Option<RunnerState>,
    /// Resources of the current job, only while busy.
    pub job: Option<JobUsage>,
}

/// What a runner is doing, judged by its processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunnerState {
    /// No runner process.
    NotRunning,
    /// Running without a job. It may still be unable to reach GitHub.
    Idle,
    /// Running a job.
    Busy,
    /// A state added by a later release.
    #[serde(other)]
    Unknown,
}

/// Resources used by the processes of a job. Containers are not included.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct JobUsage {
    /// When the job started.
    pub started_at: Option<i64>,
    /// CPU usage in cores since the previous sample.
    pub cpu: Option<f64>,
    /// Resident memory. Shared memory is counted more than once.
    pub memory: Option<u64>,
    /// Number of processes.
    pub processes: u32,
}

/// Asks for the points between two times.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetHistory {
    /// Repeated in the answer.
    pub request_id: u64,
    /// First instant wanted.
    pub from: i64,
    /// First instant no longer wanted.
    pub to: i64,
    /// The agent merges points to stay within this number.
    pub max_points: u32,
}

impl GetHistory {
    /// Whether the agent can answer this.
    pub fn is_valid(&self) -> bool {
        self.from < self.to && HISTORY_POINTS.contains(&self.max_points)
    }
}

/// Past measurements in chronological order. Times without data are missing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct History {
    /// From the request.
    pub request_id: u64,
    /// Length of time that each point covers, in milliseconds.
    pub interval: u64,
    /// The machine as a whole.
    pub host: Vec<HostPoint>,
    /// Usage of each file system.
    pub disks: Vec<DiskHistory>,
    /// Each runner seen in this period.
    pub runners: Vec<RunnerHistory>,
}

/// Average and highest value within a point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Stat {
    /// Average.
    pub avg: f64,
    /// Highest.
    pub max: f64,
}

/// The machine during one point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HostPoint {
    /// Start of the point.
    pub time: i64,
    /// Busy CPU in cores.
    pub cpu: Option<Stat>,
    /// Used memory.
    pub memory: Option<Stat>,
    /// Bytes received per second.
    pub received: Option<Stat>,
    /// Bytes sent per second.
    pub sent: Option<Stat>,
    /// Bytes read from disks per second.
    pub read: Option<Stat>,
    /// Bytes written to disks per second.
    pub written: Option<Stat>,
    /// Total container cores while containers were present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_cpu: Option<Stat>,
    /// Total container working set in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_memory: Option<Stat>,
}

/// Usage of one file system over time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiskHistory {
    /// Where it is mounted.
    pub mount: String,
    /// Usage over time.
    pub points: Vec<DiskPoint>,
}

/// A file system at the end of one point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DiskPoint {
    /// Start of the point.
    pub time: i64,
    /// Used share between 0 and 1.
    pub used: Option<f64>,
}

/// One runner over time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunnerHistory {
    /// Installation directory, as in [`RunnerSample::directory`].
    pub directory: String,
    /// Name on GitHub, if known.
    pub name: Option<String>,
    /// State and usage over time.
    pub points: Vec<RunnerPoint>,
}

/// A runner during one point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RunnerPoint {
    /// Start of the point.
    pub time: i64,
    /// What it was doing.
    pub state: Option<RunnerState>,
    /// CPU usage of its job in cores.
    pub cpu: Option<Stat>,
    /// Highest resident memory of its job.
    pub memory_max: Option<u64>,
}

/// Why a request was not answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestError {
    /// From the request, or `None` if it could not be read.
    pub request_id: Option<u64>,
    /// What went wrong.
    pub code: ErrorCode,
}

/// Kinds of [`RequestError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The request makes no sense.
    InvalidRequest,
    /// The agent has too much to do.
    Busy,
    /// An error added by a later release.
    #[serde(other)]
    Unknown,
}

#[cfg(test)]
mod tests;
