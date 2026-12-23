//! Local commands and the SSH standard-stream bridge.

use crate::service;
use pr_monitor_protocol::{AgentMessage, AgentReader};
use std::{
    ffi::OsString,
    io::{self, ErrorKind},
    path::Path,
    process::ExitCode,
};
use tokio::{
    io::{copy, AsyncRead, AsyncReadExt, AsyncWrite},
    net::UnixStream,
    runtime::Builder,
};

const SOCKET: &str = "/run/pr-monitor-agent/agent.sock";

fn failure(error: io::Error) -> (u8, String) {
    match error.kind() {
        ErrorKind::NotFound | ErrorKind::ConnectionRefused => (10, "service_not_running".into()),
        ErrorKind::PermissionDenied => (11, "permission_denied: join the pr-monitor group".into()),
        _ => (1, error.to_string()),
    }
}

/// Relay standard streams until either side closes.
pub(crate) async fn connect(
    path: &Path,
    mut input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> io::Result<()> {
    let mut stream = UnixStream::connect(path).await?;
    let (mut read, mut write) = stream.split();
    tokio::select! {
        result = copy(&mut input, &mut write) => result.map(|_|()),
        result = copy(&mut read, &mut output) => result.map(|_|()),
    }
}

/// Describe the first sample from the running service.
pub(crate) async fn status(path: &Path) -> io::Result<String> {
    let mut stream = UnixStream::connect(path).await?;
    let mut reader = AgentReader::default();
    let mut buffer = [0; 8192];
    let mut text = String::new();
    loop {
        let n = stream.read(&mut buffer).await?;
        if n == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        reader.push(&buffer[..n]);
        while let Some(message) = reader.next_message().map_err(io::Error::other)? {
            match message {
                AgentMessage::Hello(h) => {
                    text = format!("{} (agent {})", h.hostname, h.agent_version)
                }
                AgentMessage::Sample(s) => {
                    let cpu = s
                        .host
                        .cpu
                        .map_or_else(|| "unknown".into(), |v| format!("{:.2} cores", v.busy));
                    let memory = s.host.memory.map_or_else(
                        || "unknown".into(),
                        |m| format!("{} / {} MiB", m.used >> 20, m.total >> 20),
                    );
                    return Ok(format!(
                        "{text}\nCPU {cpu}, memory {memory}, runners {}",
                        s.runners.len()
                    ));
                }
                _ => {}
            }
        }
    }
}

/// Runs one command with the standard streams of this process.
pub fn run(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    let command = args.next();
    let command = command
        .as_deref()
        .and_then(|s| s.to_str())
        .filter(|_| args.next().is_none());
    let path = Path::new(SOCKET);
    let result = Builder::new_current_thread()
        .enable_all()
        .build()
        .and_then(|runtime| {
            let result = runtime.block_on(async {
                match command {
                    Some("serve") => service::start(path, crate::Root::default()).await,
                    Some("connect") => connect(path, tokio::io::stdin(), tokio::io::stdout()).await,
                    Some("status") => status(path).await.map(|text| println!("{text}")),
                    Some("--version") => {
                        println!("pr-monitor-agent {}", env!("CARGO_PKG_VERSION"));
                        Ok(())
                    }
                    _ => Err(io::Error::new(
                        ErrorKind::InvalidInput,
                        "usage: pr-monitor-agent serve|connect|status|--version",
                    )),
                }
            });
            // The blocking stdin read can outlive the socket.
            runtime.shutdown_background();
            result
        });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let (code, message) = if matches!(command, Some("connect" | "status")) {
                failure(error)
            } else {
                (1, error.to_string())
            };
            eprintln!("{message}");
            code.into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::UnixListener;

    #[tokio::test]
    async fn connect_failures_have_stable_codes_and_no_stdout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.sock");
        for stale in [false, true] {
            if stale {
                drop(UnixListener::bind(&path).unwrap());
            }
            let mut output = Vec::new();
            let err = connect(&path, tokio::io::empty(), &mut output)
                .await
                .unwrap_err();
            assert_eq!(failure(err), (10, "service_not_running".into()));
            assert!(output.is_empty());
        }
        assert_eq!(
            failure(ErrorKind::PermissionDenied.into()),
            (11, "permission_denied: join the pr-monitor group".into())
        );
    }

    #[tokio::test]
    async fn socket_eof_stops_bridge_with_open_stdin() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let (_held, input) = tokio::io::duplex(1);
        let bridge = connect(&path, input, tokio::io::sink());
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            let (result, _) =
                tokio::join!(bridge, async { drop(listener.accept().await.unwrap()) });
            result.unwrap();
        })
        .await
        .unwrap();
    }
}
