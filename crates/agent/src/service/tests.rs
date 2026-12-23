use super::*;
use crate::cli;
use pr_monitor_protocol::*;
use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::{symlink, PermissionsExt},
};
use tokio::{
    io::{duplex, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::oneshot,
    time::timeout,
};

#[tokio::test]
async fn only_stale_sockets_are_removed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agent.sock");
    drop(UnixListener::bind(&path).unwrap());
    let bound = socket::bind(&path).await.unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o660
    );
    assert_eq!(
        socket::bind(&path).await.err().unwrap().kind(),
        ErrorKind::AddrInUse
    );
    UnixStream::connect(&path).await.unwrap();
    fs::remove_file(&path).unwrap();
    fs::write(&path, "keep").unwrap();
    drop(bound);
    assert!(socket::bind(&path).await.is_err());
    assert_eq!(fs::read(&path).unwrap(), b"keep");
    let link = dir.path().join("link");
    symlink(&path, &link).unwrap();
    assert!(socket::bind(&link).await.is_err());
    assert!(link.is_symlink());
}

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let proc = dir.path().join("proc");
    fs::create_dir_all(proc.join("sys/kernel")).unwrap();
    fs::write(proc.join("sys/kernel/hostname"), "builder\n").unwrap();
    fs::write(proc.join("stat"), "cpu 1 2 3 4 5 6 7 8\ncpu0 1\ncpu1 2\n").unwrap();
    fs::write(
        proc.join("meminfo"),
        "MemTotal: 4096 kB\nMemAvailable: 1024 kB\n",
    )
    .unwrap();
    dir
}

async fn with_service<F: Future<Output = ()>>(path: &Path, client: F) {
    let (ready, wait) = oneshot::channel();
    let (stop, done) = oneshot::channel();
    let mut ready = Some(ready);
    let root = Root::new(path.parent().unwrap());
    let config = path.with_extension("json");
    let server = serve(
        path,
        root,
        &config,
        move || {
            if let Some(tx) = ready.take() {
                tx.send(()).unwrap();
            }
            12500
        },
        async { done.await.unwrap() },
    );
    let check = async {
        wait.await.unwrap();
        client.await;
        stop.send(()).unwrap();
    };
    let (result, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(server, check)
    })
    .await
    .unwrap();
    result.unwrap();
    assert!(!path.exists());
}

#[tokio::test]
async fn serve_connect_round_trip() {
    let dir = fixture();
    let path = dir.path().join("agent.sock");
    with_service(&path, async {
        let (mut stdin, input) = duplex(1024);
        let (output, stdout) = duplex(4096);
        let mut lines = BufReader::new(stdout).lines();
        let bridge = cli::connect(&path, input, output);
        let check = async {
            let mut reader = AgentReader::default();
            let first = lines.next_line().await.unwrap().unwrap();
            assert_eq!(first, PREAMBLE);
            reader.push(format!("{first}\n").as_bytes());
            let mut decode = |line: String| {
                reader.push(format!("{line}\n").as_bytes());
                reader.next_message().unwrap().unwrap()
            };
            let AgentMessage::Hello(h) = decode(lines.next_line().await.unwrap().unwrap()) else {
                panic!()
            };
            assert_eq!(h.hostname, "builder");
            assert_eq!(h.cpu_cores, Some(2));
            assert_eq!(h.memory_total, Some(4194304));
            assert_eq!(h.sample_interval, 2000);
            assert_eq!(h.time, 12500);
            assert_ne!(h.start_id, hello(&Root::new(dir.path())).unwrap().start_id);
            let AgentMessage::Sample(s) = decode(lines.next_line().await.unwrap().unwrap()) else {
                panic!()
            };
            assert_eq!(s.host.memory.unwrap().used, 3145728);
            assert!(s.runners.is_empty());
            for max_points in [0, 10] {
                let q = Request::GetHistory(GetHistory {
                    request_id: 17,
                    from: 0,
                    to: 20000,
                    max_points,
                });
                stdin.write_all(&q.to_line().unwrap()).await.unwrap();
            }
            let mut invalid = false;
            loop {
                match decode(lines.next_line().await.unwrap().unwrap()) {
                    AgentMessage::Error(e) => {
                        assert_eq!(
                            e,
                            RequestError {
                                request_id: Some(17),
                                code: ErrorCode::InvalidRequest
                            }
                        );
                        invalid = true;
                    }
                    AgentMessage::History(h) => {
                        assert!(invalid);
                        assert_eq!(h.request_id, 17);
                        assert_eq!(h.host[0].time, 10000);
                        assert_eq!(h.host[0].memory.unwrap().avg, 3145728.);
                        break;
                    }
                    AgentMessage::Sample(_) => {}
                    _ => panic!(),
                }
            }
            stdin.shutdown().await.unwrap();
        };
        let (result, ()) = tokio::join!(bridge, check);
        result.unwrap();
        let status = cli::status(&path).await.unwrap();
        assert!(status.contains("builder") && status.contains("3 / 4 MiB"));
    })
    .await;
}

#[tokio::test]
async fn ninth_connection_is_closed() {
    let dir = fixture();
    let path = dir.path().join("agent.sock");
    with_service(&path, async {
        let mut clients = Vec::new();
        for _ in 0..8 {
            let mut stream = UnixStream::connect(&path).await.unwrap();
            assert_eq!(stream.read_u8().await.unwrap(), b'P');
            clients.push(stream);
        }
        let mut extra = UnixStream::connect(&path).await.unwrap();
        assert_eq!(extra.read(&mut [0]).await.unwrap(), 0);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn late_ticks_do_not_burst() {
    let dir = fixture();
    let path = dir.path().join("agent.sock");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let config = path.with_extension("json");
    let server = serve(
        &path,
        Root::new(dir.path()),
        &config,
        move || {
            tx.send(Instant::now()).unwrap();
            42
        },
        std::future::pending(),
    );
    let check = async {
        rx.recv().await.unwrap();
        tokio::time::advance(Duration::from_secs(21)).await;
        let late = rx.recv().await.unwrap();
        let next = rx.recv().await.unwrap();
        assert!(next - late >= Duration::from_secs(2));
    };
    tokio::select! {_ = check=>{},result=server=>panic!("{result:?}")}
}

// Signal handlers belong to the process, so isolate them from the test harness.
#[test]
fn termination_signals_clean_up_the_socket() {
    use std::{env, process::Command};
    const CHILD: &str = "PR_MONITOR_TEST_SIGNAL";
    let Ok(kind) = env::var(CHILD) else {
        for kind in ["-TERM", "-INT"] {
            assert!(Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "service::tests::termination_signals_clean_up_the_socket"
                ])
                .env(CHILD, kind)
                .status()
                .unwrap()
                .success());
        }
        return;
    };
    let dir = fixture();
    let path = dir.path().join("agent.sock");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let stop = async {
                while !path.exists() {
                    tokio::task::yield_now().await;
                }
                cli::status(&path).await.unwrap();
                assert!(Command::new("kill")
                    .arg(kind)
                    .arg(std::process::id().to_string())
                    .status()
                    .unwrap()
                    .success());
            };
            let config = path.with_extension("json");
            let server = start(&path, Root::new(dir.path()), &config);
            let (result, ()) =
                timeout(Duration::from_secs(5), async { tokio::join!(server, stop) })
                    .await
                    .unwrap();
            result.unwrap();
            assert!(!path.exists());
        });
}

#[test]
fn numbers_the_protocol_cannot_express_become_unknown() {
    use pr_monitor_protocol::{Cpu, HostSample, JobUsage, Load};
    let mut sample = Sample {
        time: 0,
        host: HostSample {
            cpu: Some(Cpu {
                busy: 1.0,
                iowait: f64::NAN,
                steal: 0.0,
            }),
            load: Some(Load {
                one: 1.0,
                five: 1.0,
                fifteen: f64::INFINITY,
            }),
            ..HostSample::default()
        },
        runners: vec![RunnerSample {
            directory: "/r".into(),
            name: None,
            github_url: None,
            registered: false,
            state: None,
            job: Some(JobUsage {
                started_at: None,
                cpu: Some(f64::NAN),
                memory: Some(1),
                processes: 1,
            }),
        }],
        processes_restricted: false,
    };
    sanitize(&mut sample);
    assert_eq!((sample.host.cpu, sample.host.load), (None, None));
    let job = sample.runners[0].job.unwrap();
    assert_eq!((job.cpu, job.memory), (None, Some(1)));
}

#[tokio::test]
async fn scanned_runner_is_busy_in_status() {
    let dir = fixture();
    let path = dir.path().join("agent.sock");
    let root = Root::new(dir.path());
    fs::write(
        root.path(".runner"),
        r#"{"agentName":"build\u001b[2J\nnode"}"#,
    )
    .unwrap();
    fs::write(root.path("proc/uptime"), "10.00 1.00").unwrap();
    fs::write(root.path("proc/loadavg"), "0.25 0.50 1.00").unwrap();
    for (pid, comm) in [(2, "Runner.Listener"), (3, "Runner.Worker")] {
        let proc = root.path(format!("proc/{pid}"));
        fs::create_dir(&proc).unwrap();
        fs::write(
            proc.join("stat"),
            format!(
                "{pid} ({comm}) S {} 0 0 0 0 0 0 0 0 0 10 1 0 0 0 0 1 0 0 0 128",
                pid - 1
            ),
        )
        .unwrap();
        fs::write(
            proc.join("cmdline"),
            format!("{}/bin/{comm}\0", dir.path().display()),
        )
        .unwrap();
    }
    crate::runner::command(&root, &path.with_extension("json"), &["scan".into()]).unwrap();
    with_service(&path, async {
        let text = cli::status(&path).await.unwrap();
        assert!(text.contains(r"build\u{1b}[2J\nnode"));
        assert!(!text.contains('\x1b'));
        for value in [
            "busy",
            "job CPU unknown",
            "RSS ~",
            "processes 1",
            "elapsed 10s",
            "0.25 0.50 1.00",
        ] {
            assert!(text.contains(value), "{text}");
        }
    })
    .await;
}
