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
                    text = format!(
                        "{} (agent {})",
                        escape(&h.hostname),
                        escape(&h.agent_version)
                    )
                }
                AgentMessage::Sample(s) => {
                    return Ok(describe(text, s));
                }
                _ => {}
            }
        }
    }
}

/// Keep terminal control sequences out of local command output.
pub(crate) fn escape(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        if ch.is_control() {
            out.extend(ch.escape_default());
        } else {
            out.push(ch);
        }
    }
    out
}

fn describe(text: String, s: pr_monitor_protocol::Sample) -> String {
    use pr_monitor_protocol::RunnerState;
    let cpu = |v: Option<f64>| v.map_or_else(|| "unknown".into(), |v| format!("{v:.2} cores"));
    let memory = s.host.memory.map_or_else(
        || "unknown".into(),
        |m| format!("{} / {} MiB", m.used >> 20, m.total >> 20),
    );
    let load = s.host.load.map_or_else(
        || "unknown".into(),
        |v| format!("{:.2} {:.2} {:.2}", v.one, v.five, v.fifteen),
    );
    let mut lines = vec![
        text,
        format!(
            "CPU {}, memory {memory}, load (1/5/15 min) {load}",
            cpu(s.host.cpu.map(|c| c.busy))
        ),
    ];
    match s.host.disks {
        None => lines.push("disks unknown".into()),
        Some(disks) if disks.is_empty() => lines.push("no local disks".into()),
        Some(disks) => {
            for d in disks {
                let space = d.space.map_or_else(
                    || "unknown".into(),
                    |v| {
                        format!(
                            "{} MiB used, {} MiB available",
                            v.used >> 20,
                            v.available >> 20
                        )
                    },
                );
                lines.push(format!("disk {} {space}", escape(&d.mount)));
            }
        }
    }
    if s.processes_restricted {
        lines.push(
            "hidepid restricts process visibility, missing runners have unknown state".into(),
        );
    }
    lines.push(format!(
        "runners {} (local processes only, idle does not imply connected, containers excluded)",
        s.runners.len()
    ));
    for r in s.runners {
        let state = match r.state {
            Some(RunnerState::Busy) => "busy",
            Some(RunnerState::Idle) => "idle",
            Some(RunnerState::NotRunning) => "not_running",
            _ => "unknown",
        };
        let label = if r.registered {
            r.name.as_deref().unwrap_or("unnamed")
        } else {
            "unregistered"
        };
        lines.push(format!(
            "  {} ({}) {state}",
            escape(label),
            escape(&r.directory)
        ));
        if let Some(j) = r.job {
            let rss = j.memory.map_or_else(
                || "unknown".into(),
                |b| format!("~{:.2} MiB", b as f64 / 1048576.),
            );
            let age = j.started_at.map_or_else(
                || "unknown".into(),
                |t| format!("{}s", s.time.saturating_sub(t).max(0) / 1000),
            );
            lines.push(format!(
                "    job CPU {}, RSS {rss}, processes {}, elapsed {age}",
                cpu(j.cpu),
                j.processes
            ));
        }
    }
    lines.join("\n")
}

/// Runs one command with the standard streams of this process.
pub fn run(args: impl Iterator<Item = OsString>) -> ExitCode {
    let mut args: Vec<_> = args.collect();
    let mut config = OsString::from("/etc/pr-monitor-agent/config.json");
    let custom = args.iter().position(|s| s == "--config");
    if let Some(i) = custom {
        if i + 1 >= args.len() {
            eprintln!("--config requires a path");
            return ExitCode::FAILURE;
        }
        config = args.remove(i + 1);
        args.remove(i);
    }
    let config = Path::new(&config);
    let command = args.first().and_then(|s| s.to_str()).filter(|cmd| {
        *cmd == "runner" || (args.len() == 1 && (custom.is_none() || *cmd == "serve"))
    });
    let path = Path::new(SOCKET);
    let result = Builder::new_current_thread()
        .enable_all()
        .build()
        .and_then(|runtime| {
            let result = runtime.block_on(async {
                match command {
                    Some("serve") => service::start(path, crate::Root::default(), config).await,
                    Some("runner") => {
                        crate::runner::command(&crate::Root::default(), config, &args[1..])
                    }
                    Some("connect") => connect(path, tokio::io::stdin(), tokio::io::stdout()).await,
                    Some("status") => status(path).await.map(|text| println!("{text}")),
                    Some("--version") => {
                        println!("pr-monitor-agent {}", env!("CARGO_PKG_VERSION"));
                        Ok(())
                    }
                    _ => Err(io::Error::new(
                        ErrorKind::InvalidInput,
                        "usage: pr-monitor-agent serve|runner [--config PATH]|connect|status|--version",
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
            eprintln!("{}", escape(&message));
            code.into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::UnixListener;

    #[test]
    fn status_shows_hidden_processes_and_escapes_disk_names() {
        use pr_monitor_protocol::{Disk, DiskSpace, HostSample, Sample};
        let text = describe(
            "host".into(),
            Sample {
                time: 0,
                host: HostSample {
                    disks: Some(vec![Disk {
                        mount: "/disk\u{9b}\r".into(),
                        space: Some(DiskSpace {
                            used: 1 << 20,
                            available: 2 << 20,
                        }),
                    }]),
                    ..Default::default()
                },
                runners: vec![],
                processes_restricted: true,
            },
        );
        assert!(text.contains("hidepid"));
        assert!(text.contains(r"disk /disk\u{9b}\r 1 MiB used, 2 MiB available"));
    }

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
