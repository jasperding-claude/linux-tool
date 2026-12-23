use super::*;
use pr_monitor_protocol::{ErrorCode, History, RequestError};
use serde_json::json;

fn time(ms: i64) -> Now {
    Now { wall: ms, mono: ms }
}
fn engine() -> Engine {
    Engine::new(
        Machine {
            id: "a".into(),
            name: "ci".into(),
            target: "ci".into(),
        },
        1,
        time(0),
    )
}

fn hello(id: &str, stamp: i64) -> AgentMessage {
    AgentMessage::Hello(Hello {
        protocol: 1,
        agent_version: "1".into(),
        hostname: "ci".into(),
        start_id: id.into(),
        time: stamp,
        cpu_cores: None,
        memory_total: None,
        sample_interval: 2000,
    })
}

fn sample(stamp: i64) -> AgentMessage {
    serde_json::from_value(json!({"type":"sample","time":stamp,"host":{},
        "runners":[{"directory":"ci","registered":false,"job":{"started_at":stamp-50,"processes":1}}]})).unwrap()
}

fn history(id: u64, stamp: i64) -> AgentMessage {
    let result: History = serde_json::from_value(json!({"request_id":id,"interval":10000,
        "host":[{"time":stamp}],"disks":[{"mount":"/","points":[{"time":stamp}]}],
        "runners":[{"directory":"ci","points":[{"time":stamp}]}]}))
    .unwrap();
    AgentMessage::History(result)
}

fn deadline(engine: &Engine) -> i64 {
    let Connection::Waiting { retry_at, .. } = engine.state.connection else {
        panic!("not waiting")
    };
    retry_at
}

#[test]
fn failures_select_reason_and_retry_interval() {
    use Reason::*;
    for (code, text, expected, delay) in [
        (255, "No route", Interrupted, 1000),
        (2, "other", Interrupted, 1000),
        (
            255,
            "ssh: Permission denied (publickey)",
            LoginDenied,
            300_000,
        ),
        (
            255,
            "Host key verification failed.",
            UnknownHostKey,
            300_000,
        ),
        (
            255,
            "REMOTE HOST IDENTIFICATION HAS CHANGED!\nHost key verification failed.",
            ChangedHostKey,
            300_000,
        ),
        (127, "", AgentMissing, 300_000),
        (10, "", ServiceStopped, 60_000),
        (11, "Permission denied", SocketDenied, 60_000),
    ] {
        let reason = Reason::exit(Some(code), text, false);
        assert_eq!(reason, expected);
        let mut e = engine();
        e.fail(time(123), reason, text.into(), 0);
        assert_eq!(deadline(&e), 123 + delay);
        assert_eq!(e.pause_ms(time(122 + delay)), 1);
        assert!(!e.tick(time(122 + delay)));
        assert!(e.tick(time(123 + delay)));
    }
    for (error, expected) in [
        (ReadError::Incompatible { theirs: 0 }, UpgradeAgent),
        (ReadError::Incompatible { theirs: 2 }, UpgradeDesktop),
        (ReadError::NotAnAgent, InvalidOutput),
        (ReadError::Malformed, InvalidOutput),
        (
            ReadError::TooLong(pr_monitor_protocol::LineTooLong),
            InvalidOutput,
        ),
    ] {
        assert_eq!(Reason::from(error), expected);
        let mut e = engine();
        e.fail(time(0), error.into(), String::new(), 0);
        assert_eq!(deadline(&e), 300_000);
    }
}

#[test]
fn jitter_covers_both_limits_for_every_delay() {
    for (reason, base) in [
        (Reason::Interrupted, 1000),
        (Reason::SocketDenied, 60_000),
        (Reason::LoginDenied, 300_000),
    ] {
        for jitter in -25..=25 {
            let mut e = engine();
            e.fail(time(0), reason, String::new(), jitter);
            assert_eq!(deadline(&e), base + base * jitter.clamp(-20, 20) / 100);
        }
    }
}

#[test]
fn backoff_doubles_caps_and_resets_after_a_stable_minute() {
    let mut e = engine();
    for delay in [1, 2, 4, 8, 16, 32, 60, 60] {
        e.fail(time(0), Reason::Interrupted, String::new(), 0);
        assert_eq!(deadline(&e), delay * 1000);
    }
    for (duration, delay) in [(59_999, 60_000), (60_000, 1000)] {
        e.restart(time(0));
        e.receive(time(0), hello("a", 0));
        e.fail(time(duration), Reason::Interrupted, String::new(), 0);
        assert_eq!(deadline(&e), duration + delay);
    }
}

#[test]
fn waking_reconnects_active_and_waiting_sessions_immediately() {
    for waiting in [false, true] {
        let mut e = engine();
        e.receive(time(0), hello("a", 0));
        if waiting {
            e.fail(time(0), Reason::AgentMissing, String::new(), 0);
        }
        assert!(!e.tick(Now {
            wall: 30_000,
            mono: 1
        }));
        assert!(e.tick(Now {
            wall: 60_001,
            mono: 2
        }));
        assert_eq!(e.state.connection, Connection::Connecting);
        assert!(e.state.stale);
    }
}

#[test]
fn silence_marks_stale_then_reconnects_without_losing_sample() {
    let mut e = engine();
    e.receive(time(0), hello("a", 0));
    e.receive(time(2000), sample(2000));
    assert!(!e.tick(time(11_999)));
    assert!(!e.state.stale);
    assert!(!e.tick(time(12_000)));
    assert!(e.state.stale);
    assert!(!e.tick(time(31_999)));
    assert!(e.tick(time(32_000)));
    assert_eq!(e.state.connection, Connection::Connecting);
    assert_eq!(e.state.sample.as_ref().unwrap().time, 2000);
    e.receive(time(32_000), hello("a", 32_000));
    e.receive(time(33_000), sample(33_000));
    assert!(!e.state.stale);
    e.fail(time(33_000), Reason::LoginDenied, String::new(), 0);
    assert!(!e.tick(time(43_000)));
    assert!(e.state.stale);
}

#[test]
fn reconnect_fills_only_confirmed_gap_and_new_start_fetches_a_day() {
    let mut e = engine();
    let day = 86_400_000;
    let mut q = e.receive(time(day), hello("a", day)).unwrap();
    assert_eq!(q.from, 0);
    loop {
        assert!(q.is_valid());
        assert!(q.to - q.from <= 20_000_000);
        let Some(next) = e.receive(time(day), history(q.request_id, q.to - 10_000)) else {
            break;
        };
        assert_eq!(next.from, q.to);
        q = next;
    }
    assert_eq!(q.to, day);
    assert!(e.state.history_available);
    e.restart(time(day + 70_000));
    let gap = e
        .receive(time(day + 70_000), hello("a", day + 70_000))
        .unwrap();
    assert_eq!((gap.from, gap.to), (day, day + 70_000));
    assert!(e
        .receive(time(day + 70_000), history(q.request_id, day))
        .is_none());
    e.restart(time(day + 80_000));
    let retry = e
        .receive(time(day + 80_000), hello("a", day + 80_000))
        .unwrap();
    assert_eq!(retry.from, day);
    e.receive(time(day + 80_000), history(retry.request_id, day));
    assert!(e
        .receive(time(day + 89_999), sample(day + 89_999))
        .is_none());
    let live = e.receive(time(day + 90_000), sample(day + 90_000)).unwrap();
    assert_eq!((live.from, live.to), (day + 80_000, day + 90_000));
    e.receive(
        time(day + 90_000),
        AgentMessage::Error(RequestError {
            request_id: Some(live.request_id),
            code: ErrorCode::Busy,
        }),
    );
    assert_eq!(
        e.receive(time(day + 92_000), sample(day + 92_000))
            .unwrap()
            .from,
        live.from
    );
    e.restart(time(day + 100_000));
    assert_eq!(
        e.receive(time(day + 100_000), hello("b", day + 100_000))
            .unwrap()
            .from,
        100_000
    );
    assert!(!e.state.history_available);
}

#[test]
fn all_times_use_desktop_clock_and_history_expires_offline() {
    for offset in [-30_001, -30_000, 30_000, 30_001] {
        let mut e = engine();
        let now = time(86_400_000 + offset);
        let q = e.receive(now, hello("a", 86_400_000)).unwrap();
        assert_eq!(e.state.clock_skewed, offset.abs() > 30_000);
        assert_eq!(e.state.hello.as_ref().unwrap().time, now.wall);
        e.receive(now, sample(86_400_000));
        assert_eq!(e.state.last_sample_at, Some(now.wall));
        assert_eq!(
            e.state.sample.as_ref().unwrap().runners[0]
                .job
                .unwrap()
                .started_at,
            Some(now.wall - 50)
        );
        e.receive(now, history(q.request_id, 0));
        let before = e.history.range(offset - 1, offset, offset, 360);
        assert!(before.host.is_empty() && before.disks.is_empty() && before.runners.is_empty());
        let result = e.history.range(offset, offset + 1, offset, 360);
        assert_eq!(result.host[0].time, offset);
        assert_eq!(result.disks[0].points[0].time, offset);
        assert_eq!(result.runners[0].points[0].time, offset);
        e.fail(now, Reason::LoginDenied, String::new(), 0);
        e.tick(time(now.wall + 1));
        assert!(!e.state.history_available);
    }
}
