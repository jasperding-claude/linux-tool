//! One SSH process and its pipes. The driver owns the session until it is reaped.

use super::Reason;
use pr_monitor_protocol::{AgentMessage, AgentReader, GetHistory, Request};
use rustix::process::{kill_process_group, Pid, Signal};
use std::{io, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    task::JoinHandle,
    time::timeout,
};

pub(super) struct Session {
    child: Child,
    group: Option<Pid>,
    stdout: ChildStdout,
    stdin: ChildStdin,
    stderr: JoinHandle<String>,
    reader: AgentReader,
    output: bool,
    eof: bool,
    exited: bool,
    code: Option<i32>,
}

impl Session {
    pub fn open(path: &Path, target: &str) -> io::Result<Self> {
        let mut child = Command::new(path)
            .args([
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=2",
                "-o",
                "ControlMaster=no",
                "-o",
                "ClearAllForwardings=yes",
                "-o",
                "ForwardAgent=no",
                "-o",
                "RemoteCommand=none",
                "--",
                target,
                "pr-monitor-agent",
                "connect",
            ])
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()?;
        let stdin = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let stdout = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let stderr = child.stderr.take().ok_or(io::ErrorKind::BrokenPipe)?;
        Ok(Self {
            group: child.id().and_then(|id| Pid::from_raw(id as i32)),
            child,
            stdin,
            stdout,
            stderr: tokio::spawn(tail(stderr)),
            reader: AgentReader::default(),
            output: false,
            eof: false,
            exited: false,
            code: None,
        })
    }

    pub async fn write(&mut self, request: GetHistory) -> io::Result<()> {
        let line = Request::GetHistory(request)
            .to_line()
            .map_err(io::Error::other)?;
        timeout(Duration::from_secs(1), self.stdin.write_all(&line)).await?
    }

    pub async fn next(&mut self) -> Result<AgentMessage, Option<Reason>> {
        let mut buffer = [0; 8192];
        loop {
            if let Some(message) = self
                .reader
                .next_message()
                .map_err(|e| Some(Reason::from(e)))?
            {
                return Ok(message);
            }
            if self.exited && self.eof {
                return Err(None);
            }
            tokio::select! {
                result = self.stdout.read(&mut buffer), if !self.eof => {
                    let n = result.map_err(|_| None)?;
                    self.eof = n == 0;
                    self.output |= n > 0;
                    self.reader.push(&buffer[..n]);
                }
                result = self.child.wait(), if !self.exited => {
                    self.code = result.ok().and_then(|status| status.code());
                    self.exited = true;
                    // A helper may still be holding either pipe open.
                    self.kill_group();
                }
            }
        }
    }

    fn kill_group(&mut self) {
        if let Some(group) = self.group.take() {
            let _ = kill_process_group(group, Signal::KILL);
        }
    }

    pub async fn finish(mut self, reason: Option<Reason>) -> (Reason, String) {
        self.kill_group();
        if !self.exited {
            let _ = self.child.start_kill();
            self.code = self.child.wait().await.ok().and_then(|s| s.code());
        }
        let stderr = timeout(Duration::from_secs(1), &mut self.stderr)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
        let noise = self.output && !self.reader.is_connected();
        (
            reason.unwrap_or_else(|| Reason::exit(self.code, &stderr, noise)),
            stderr,
        )
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.kill_group();
        self.stderr.abort();
    }
}

async fn tail(mut pipe: ChildStderr) -> String {
    const LIMIT: usize = 4096;
    let mut bytes = Vec::new();
    let mut block = [0; LIMIT];
    while let Ok(n) = pipe.read(&mut block).await {
        if n == 0 {
            break;
        }
        bytes.drain(..(bytes.len() + n).saturating_sub(LIMIT));
        bytes.extend_from_slice(&block[..n]);
    }
    let text = String::from_utf8_lossy(&bytes);
    text[text.ceil_char_boundary(text.len().saturating_sub(LIMIT))..].to_owned()
}
