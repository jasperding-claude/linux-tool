use super::*;
use crate::machines::{Connection, MachineState, Machines, Reason};
use rustix::process::{test_kill_process, Pid};
use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
use tokio::time::timeout;

type Events = mpsc::UnboundedReceiver<MachineState>;

fn start(setup: &Setup, app: App, script: &str) -> (Machines, Events) {
    let path = setup.path.with_file_name("fake ssh");
    fs::write(
        &path,
        format!("#!/bin/sh\nset -eu\ncd \"$(dirname \"$0\")\"\n{script}\n"),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    let machines = Machines::start(app, path, move |state| {
        let _ = tx.send(state);
    });
    (machines, rx)
}

async fn event(events: &mut Events, ready: impl Fn(&MachineState) -> bool) -> MachineState {
    timeout(Duration::from_secs(5), async {
        loop {
            let state = events.recv().await.unwrap();
            if ready(&state) {
                return state;
            }
        }
    })
    .await
    .unwrap()
}

const HELLO: &str = r#"echo 'PR-MONITOR-AGENT/1'
echo '{"type":"hello","protocol":1,"hostname":"ci","start_id":"a","agent_version":"1","time":86400000,"sample_interval":2000}'"#;

#[tokio::test]
async fn ssh_argv_locale_and_stderr_tail_are_exact() {
    let setup = Setup::new();
    let (machines, mut rx) = start(
        &setup,
        setup.start(),
        r#"
printf '%s\n' "$LC_ALL" "$@" >args
printf '%09000dPermission denied' 0 >&2
exit 255"#,
    );
    machines
        .add_machine("a".into(), "user@ci".into())
        .await
        .unwrap();
    let state = event(&mut rx, |s| {
        matches!(s.connection, Connection::Waiting { .. })
    })
    .await;
    let args = fs::read_to_string(setup.path.with_file_name("args")).unwrap();
    assert_eq!(
        args.lines().collect::<Vec<_>>(),
        [
            "C",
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
            "user@ci",
            "pr-monitor-agent",
            "connect"
        ]
    );
    let Connection::Waiting { reason, stderr, .. } = state.connection else {
        unreachable!()
    };
    assert_eq!(reason, Reason::LoginDenied);
    assert_eq!(stderr.len(), 4096);
    assert!(stderr.ends_with("Permission denied"));
    machines.shutdown().await;
}

#[tokio::test]
async fn unsafe_targets_are_rejected_before_spawn_and_machine_limit_is_enforced() {
    let setup = Setup::new();
    fs::write(&setup.path, r#"{"version":1,"only_mine":true}"#).unwrap();
    let (machines, _) = start(&setup, setup.start(), "exit 10");
    assert!(machines.get_machines().await.is_empty());
    for target in [
        "",
        "-oProxyCommand=bad",
        "a b",
        "a\nb",
        "\tci",
        "a\0",
        "ci\u{7f}",
        "ci\u{a0}",
    ] {
        assert_eq!(
            machines.add_machine("a".into(), target.into()).await,
            Err(AppError::InvalidTarget)
        );
    }
    for i in 0..20 {
        let id = machines
            .add_machine(i.to_string(), "ci".into())
            .await
            .unwrap();
        assert_eq!(
            machines
                .update_machine(id, i.to_string(), "-F".into())
                .await,
            Err(AppError::InvalidTarget)
        );
    }
    assert_eq!(
        machines.add_machine("x".into(), "ci".into()).await,
        Err(AppError::MachineLimit)
    );
    let saved = setup.saved();
    assert!(saved.only_mine);
    assert_eq!(saved.machines.len(), 20);
    assert_ne!(saved.machines[0].id, saved.machines[1].id);
    machines.shutdown().await;
}

#[tokio::test]
async fn noise_is_skipped_but_missing_or_wrong_preamble_is_reported() {
    for (output, expected) in [
        ("echo banner", Reason::InvalidOutput),
        ("printf '%070000d' 0", Reason::InvalidOutput),
        ("echo PR-MONITOR-AGENT/2", Reason::UpgradeDesktop),
        ("echo PR-MONITOR-AGENT/0", Reason::UpgradeAgent),
        ("echo PR-MONITOR-AGENT/1; echo bad", Reason::InvalidOutput),
    ] {
        let setup = Setup::new();
        let (machines, mut rx) = start(&setup, setup.start(), output);
        machines.add_machine("a".into(), "ci".into()).await.unwrap();
        let state = event(&mut rx, |s| {
            matches!(s.connection, Connection::Waiting { .. })
        })
        .await;
        assert!(matches!(state.connection,Connection::Waiting{reason,..} if reason==expected));
        machines.shutdown().await;
    }
    let setup = Setup::new();
    let script = format!("printf 'login banner\\nmore'; {HELLO}\nread -r line");
    let (machines, mut rx) = start(&setup, setup.start(), &script);
    machines.add_machine("a".into(), "ci".into()).await.unwrap();
    event(&mut rx, |s| s.connection == Connection::Connected).await;
    machines.shutdown().await;
}

#[tokio::test]
async fn one_failure_does_not_interrupt_samples_history_or_pr_state() {
    let setup = Setup::new();
    let app = setup.start();
    let before = wait(&app, |s| !s.starting).await;
    let script = r#"
if [ "${19}" = bad ]; then exit 11; fi
HELLO
read -r line
printf '%s' "$line" >request
echo '{"type":"unknown"}'
echo '{"type":"history","request_id":1,"interval":10000,"host":[{"time":100000}],"runners":[],"disks":[]}'
echo '{"type":"sample","time":86402000,"host":{},"runners":[]}'
while read -r line; do :; done"#.replace("HELLO",HELLO);
    let (machines, mut rx) = start(&setup, app.clone(), &script);
    let bad = machines
        .add_machine("broken".into(), "bad".into())
        .await
        .unwrap();
    let good = machines
        .add_machine("works".into(), "ci".into())
        .await
        .unwrap();
    let mut failed = false;
    let mut latest = None;
    let mut revisions = std::collections::HashMap::new();
    while !failed || latest.is_none() {
        let s = event(&mut rx, |_| true).await;
        let rev = revisions.entry(s.machine.id.clone()).or_insert(0);
        assert!(s.revision > *rev);
        *rev = s.revision;
        if s.machine.id == bad {
            failed = matches!(
                s.connection,
                Connection::Waiting {
                    reason: Reason::SocketDenied,
                    ..
                }
            );
        } else if s.sample.is_some() {
            assert_eq!(s.machine.id, good);
            assert!(s.history_available);
            latest = Some(s);
        }
    }
    let state = latest.unwrap();
    let payload = serde_json::to_value(&state).unwrap();
    assert_eq!(payload["id"], good);
    assert!(payload.get("history").is_none());
    assert!(payload.get("monitor").is_none());
    let request: serde_json::Value =
        serde_json::from_slice(&fs::read(setup.path.with_file_name("request")).unwrap()).unwrap();
    assert_eq!(request["type"], "get_history");
    assert_eq!(request["from"], 0);
    let t = state.clock_offset_ms + 100000;
    let history = machines
        .get_machine_history(&good, t, t + 1, 360)
        .await
        .unwrap();
    assert_eq!(history.host[0].time, t);
    machines.retry_machine(&bad).await.unwrap();
    event(&mut rx, |s| {
        s.machine.id == bad && s.connection == Connection::Connecting
    })
    .await;
    event(&mut rx, |s| {
        s.machine.id == bad && matches!(s.connection, Connection::Waiting { .. })
    })
    .await;
    assert_eq!(machines.get_machines().await[1], state);
    assert_eq!(app.state(), before);
    machines.shutdown().await;
}

fn pids(setup: &Setup) -> (i32, i32) {
    let text = fs::read_to_string(setup.path.with_file_name("pids")).unwrap();
    let (a, b) = text.trim().split_once(' ').unwrap();
    (a.parse().unwrap(), b.parse().unwrap())
}

async fn gone((parent, helper): (i32, i32)) {
    assert_eq!(
        test_kill_process(Pid::from_raw(parent).unwrap()),
        Err(rustix::io::Errno::SRCH)
    );
    // A terminated grandchild may briefly await reaping by init.
    let exited = timeout(Duration::from_secs(3), async {
        loop {
            let output = std::process::Command::new("ps")
                .args(["-o", "stat=", "-p", &helper.to_string()])
                .output()
                .unwrap();
            let status = String::from_utf8_lossy(&output.stdout);
            if status.trim().is_empty() || status.trim().starts_with('Z') {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    if exited.is_err() {
        let _ = rustix::process::kill_process(
            Pid::from_raw(helper).unwrap(),
            rustix::process::Signal::KILL,
        );
        panic!("SSH helper still running");
    }
}

#[tokio::test]
async fn rename_preserves_session_retarget_removal_and_exit_reap_the_group() {
    let setup = Setup::new();
    let script =
        format!("mkfifo pipe-$$\ncat <>pipe-$$ >/dev/null &\necho \"$$ $!\" >pids\n{HELLO}\nwhile read -r line; do :; done");
    let (machines, mut rx) = start(&setup, setup.start(), &script);
    let id = machines.add_machine("a".into(), "ci".into()).await.unwrap();
    let connected = event(&mut rx, |s| s.connection == Connection::Connected).await;
    let first = pids(&setup);
    machines
        .update_machine(id.clone(), "renamed".into(), "ci".into())
        .await
        .unwrap();
    assert_eq!(setup.saved().machines[0].id, id);
    assert_eq!(setup.saved().machines[0].name, "renamed");
    assert_eq!(pids(&setup), first);
    machines
        .update_machine(id.clone(), "b".into(), "other".into())
        .await
        .unwrap();
    gone(first).await;
    let second = event(&mut rx, |s| {
        s.machine.target == "other" && s.connection == Connection::Connected
    })
    .await;
    assert!(second.revision > connected.revision);
    let active = pids(&setup);
    machines.remove_machine(&id).await.unwrap();
    gone(active).await;
    assert!(event(&mut rx, |s| s.removed).await.revision > second.revision);
    assert!(setup.saved().machines.is_empty());
    machines.add_machine("z".into(), "ci".into()).await.unwrap();
    event(&mut rx, |s| s.connection == Connection::Connected).await;
    let last = pids(&setup);
    machines.shutdown().await;
    gone(last).await;
}

#[tokio::test]
async fn saved_machine_resumes_from_last_acknowledged_request_over_ssh() {
    let setup = Setup::new();
    fs::write(
        &setup.path,
        r#"{"version":1,"machines":[{"id":"old","name":"a","target":"ci"}]}"#,
    )
    .unwrap();
    let script = r#"
if [ -e first ]; then
    RECONNECTED
    read -r request
    printf '%s' "$request" >second
    echo '{"type":"sample","time":86500000,"host":{},"runners":[]}'
else
    INITIAL
    read -r request
    echo '{"type":"history","request_id":1,"interval":10000,"host":[{"time":1000000}],"disks":[],"runners":[]}'
    read -r request
    printf '%s' "$request" >first
    echo '{"type":"sample","time":86400000,"host":{},"runners":[]}'
fi
while read -r line; do :; done"#.replace("INITIAL",HELLO).replace("RECONNECTED",&HELLO.replace("86400000","86500000"));
    let (machines, mut rx) = start(&setup, setup.start(), &script);
    let first = event(&mut rx, |s| s.sample.is_some()).await;
    assert!(first.history_available);
    machines.retry_machine("old").await.unwrap();
    event(&mut rx, |s| s.connection == Connection::Connecting).await;
    let second = event(&mut rx, |s| {
        s.sample
            .as_ref()
            .is_some_and(|v| v.time - s.clock_offset_ms == 86500000)
    })
    .await;
    assert!(second.history_available);
    let request = |file: &str| -> serde_json::Value {
        serde_json::from_slice(&fs::read(setup.path.with_file_name(file)).unwrap()).unwrap()
    };
    assert_eq!(request("first")["from"], 20_000_000);
    assert_eq!(request("second")["from"], 20_000_000);
    machines.shutdown().await;
}

#[tokio::test]
async fn machines_without_a_name_are_called_like_their_target() {
    let setup = Setup::new();
    let (machines, _rx) = start(&setup, setup.start(), "sleep 60");
    let id = machines
        .add_machine("  ".into(), "user@ci".into())
        .await
        .unwrap();
    assert_eq!(machines.get_machines().await[0].machine.name, "user@ci");
    machines
        .update_machine(id, " Build ".into(), "user@ci".into())
        .await
        .unwrap();
    assert_eq!(machines.get_machines().await[0].machine.name, "Build");
    machines.shutdown().await;
}
