//! Turns received bytes into messages.

use crate::{
    line::{LineReader, LineTooLong},
    message::{AgentMessage, Request},
    PREAMBLE, VERSION,
};
use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;

/// Bytes the desktop skips while looking for the preamble.
pub const MAX_NOISE: usize = 64 * 1024;

/// Which side is too old.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upgrade {
    /// The agent on the CI machine.
    Agent,
    /// The desktop application.
    Desktop,
}

/// Why a connection cannot go on.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// The other end does not behave like an agent.
    #[error("the output is not from an agent")]
    NotAnAgent,
    /// The two sides speak different versions.
    #[error("incompatible protocol version {theirs}")]
    Incompatible {
        /// Version of the other side.
        theirs: u32,
    },
    /// A line is too long.
    #[error(transparent)]
    TooLong(#[from] LineTooLong),
    /// A message cannot be understood.
    #[error("malformed message")]
    Malformed,
}

impl ReadError {
    /// Which side must be upgraded, if that is the problem.
    pub fn upgrade(&self) -> Option<Upgrade> {
        match self {
            Self::Incompatible { theirs } if *theirs > VERSION => Some(Upgrade::Desktop),
            Self::Incompatible { .. } => Some(Upgrade::Agent),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Stage {
    /// Looking for the preamble, having skipped this many bytes.
    Noise(usize),
    /// Waiting for the first message.
    Hello,
    Messages,
    /// Nothing that follows can be trusted.
    Failed(ReadError),
}

/// Reads what an agent sends.
#[derive(Debug)]
pub struct AgentReader {
    lines: LineReader,
    stage: Stage,
}

impl Default for AgentReader {
    fn default() -> Self {
        Self {
            lines: LineReader::default(),
            stage: Stage::Noise(0),
        }
    }
}

impl AgentReader {
    /// Adds received bytes. Read all messages before adding more.
    pub fn push(&mut self, bytes: &[u8]) {
        if !matches!(self.stage, Stage::Failed(_)) {
            self.lines.push(bytes);
        }
    }

    /// The next message, or `None` for now. The first one is always
    /// [`AgentMessage::Hello`]. After an error, every call returns that error.
    pub fn next_message(&mut self) -> Result<Option<AgentMessage>, ReadError> {
        let result = self.read();
        if let Err(error) = result {
            self.stage = Stage::Failed(error);
        }
        result
    }

    /// Whether the agent introduced itself.
    pub fn is_connected(&self) -> bool {
        matches!(self.stage, Stage::Messages)
    }

    fn read(&mut self) -> Result<Option<AgentMessage>, ReadError> {
        loop {
            match self.stage {
                Stage::Failed(error) => return Err(error),
                Stage::Noise(skipped) => {
                    let Some(line) = self.lines.next_line().map_err(|_| ReadError::NotAnAgent)?
                    else {
                        if skipped + self.lines.pending() > MAX_NOISE + PREAMBLE.len() {
                            return Err(ReadError::NotAnAgent);
                        }
                        return Ok(None);
                    };
                    let length = line.len() + 1;
                    match find_preamble(line) {
                        Some((noise, version)) if skipped + noise <= MAX_NOISE => {
                            if version != VERSION {
                                return Err(ReadError::Incompatible { theirs: version });
                            }
                            self.stage = Stage::Hello;
                        }
                        _ => self.stage = Stage::Noise(skipped + length),
                    }
                }
                Stage::Hello | Stage::Messages => {
                    let expect_hello = matches!(self.stage, Stage::Hello);
                    let Some(line) = self.lines.next_line()? else {
                        return Ok(None);
                    };
                    let header: Header = parse(line)?;
                    let is_hello = header.kind == "hello";
                    if is_hello != expect_hello {
                        return Err(ReadError::Malformed);
                    }
                    if is_hello {
                        // Checked first: the rest may look different.
                        let theirs = header
                            .protocol
                            .as_u64()
                            .and_then(|version| version.try_into().ok())
                            .ok_or(ReadError::Malformed)?;
                        if theirs != VERSION {
                            return Err(ReadError::Incompatible { theirs });
                        }
                    } else if !AgentMessage::TYPES.contains(&&*header.kind) {
                        continue;
                    }
                    let message = parse(line)?;
                    self.stage = Stage::Messages;
                    return Ok(Some(message));
                }
            }
        }
    }
}

/// Finds a preamble at the end of a line, since the output of a login script
/// may lack a final line break. Returns its position and version.
fn find_preamble(line: &[u8]) -> Option<(usize, u32)> {
    let name = PREAMBLE.trim_end_matches(|c: char| c.is_ascii_digit());
    let digits = line
        .iter()
        .rev()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let (before, version) = line.split_at(line.len() - digits);
    let noise = before.strip_suffix(name.as_bytes())?.len();
    let version = std::str::from_utf8(version).ok()?.parse().ok()?;
    Some((noise, version))
}

/// A request the agent cannot answer. The connection can go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidRequest {
    /// The ID of the request, if it could be read.
    pub request_id: Option<u64>,
}

/// Reads what a desktop application sends.
#[derive(Debug, Default)]
pub struct RequestReader {
    lines: LineReader,
}

impl RequestReader {
    /// Adds received bytes. Read all requests before adding more.
    pub fn push(&mut self, bytes: &[u8]) {
        self.lines.push(bytes);
    }

    /// The next request, or `None` for now. After an error the connection
    /// must be closed.
    pub fn next_request(&mut self) -> Result<Option<Result<Request, InvalidRequest>>, LineTooLong> {
        while let Some(line) = self.lines.next_line()? {
            let Ok(header) = parse::<Header>(line) else {
                return Ok(Some(Err(InvalidRequest { request_id: None })));
            };
            if !Request::TYPES.contains(&&*header.kind) {
                continue;
            }
            let invalid = InvalidRequest {
                request_id: header.request_id.as_u64(),
            };
            return Ok(Some(match parse(line) {
                Ok(Request::GetHistory(request)) if !request.is_valid() => Err(invalid),
                Ok(request) => Ok(request),
                Err(_) => Err(invalid),
            }));
        }
        Ok(None)
    }
}

/// The part of a message that must be understood before the rest.
#[derive(Deserialize)]
struct Header {
    #[serde(rename = "type")]
    kind: String,
    // Unknown messages may use these names for something else.
    #[serde(default)]
    protocol: Value,
    #[serde(default)]
    request_id: Value,
}

fn parse<'a, T: Deserialize<'a>>(line: &'a [u8]) -> Result<T, ReadError> {
    serde_json::from_slice(line).map_err(|_| ReadError::Malformed)
}

#[cfg(test)]
mod tests;
