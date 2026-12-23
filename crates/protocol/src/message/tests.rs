use super::*;
use serde_json::{json, Value};

fn value(message: &impl Serialize) -> Value {
    serde_json::to_value(message).unwrap()
}

#[test]
fn messages_have_a_stable_form() {
    let hello = AgentMessage::Hello(Hello {
        protocol: 1,
        agent_version: "0.1.0".into(),
        hostname: "ci-1".into(),
        start_id: "a1".into(),
        time: 1_700_000_000_000,
        cpu_cores: Some(8),
        memory_total: None,
        sample_interval: 2000,
    });
    assert_eq!(
        value(&hello),
        json!({"type": "hello", "protocol": 1, "agent_version": "0.1.0", "hostname": "ci-1",
            "start_id": "a1", "time": 1_700_000_000_000_i64, "cpu_cores": 8,
            "memory_total": null, "sample_interval": 2000})
    );
    let request = Request::GetHistory(GetHistory {
        request_id: 3,
        from: 1,
        to: 2,
        max_points: 100,
    });
    assert_eq!(
        value(&request),
        json!({"type": "get_history", "request_id": 3, "from": 1, "to": 2, "max_points": 100})
    );
    let error = AgentMessage::Error(RequestError {
        request_id: None,
        code: ErrorCode::InvalidRequest,
    });
    assert_eq!(
        value(&error),
        json!({"type": "error", "request_id": null, "code": "invalid_request"})
    );
    assert_eq!(value(&RunnerState::NotRunning), json!("not_running"));
}

#[test]
fn missing_values_are_null_and_never_zero() {
    let host = value(&HostSample::default());
    for (name, value) in host.as_object().unwrap() {
        assert!(value.is_null(), "{name}");
    }
}

#[test]
fn fields_a_release_does_not_send_are_unknown() {
    let host: HostSample = serde_json::from_value(json!({"new_metric": 1})).unwrap();
    assert_eq!(host, HostSample::default());
}

#[test]
fn values_of_later_releases_do_not_break_messages() {
    let state: RunnerState = serde_json::from_value(json!("updating")).unwrap();
    assert_eq!(state, RunnerState::Unknown);
    let code: ErrorCode = serde_json::from_value(json!("too_old")).unwrap();
    assert_eq!(code, ErrorCode::Unknown);
}

#[test]
fn history_requests_are_checked() {
    let request = |from, to, max_points| GetHistory {
        request_id: 1,
        from,
        to,
        max_points,
    };
    assert!(request(1, 2, 1).is_valid());
    assert!(request(1, 2, 2000).is_valid());
    assert!(!request(1, 2, 0).is_valid());
    assert!(!request(1, 2, 2001).is_valid());
    assert!(!request(2, 2, 10).is_valid());
    assert!(!request(3, 2, 10).is_valid());
}

#[test]
fn text_never_breaks_a_line() {
    let line = AgentMessage::Sample(Sample {
        time: 0,
        host: HostSample {
            disks: Some(vec![Disk {
                mount: "/mnt/a\nb\r\"".into(),
                space: None,
            }]),
            ..HostSample::default()
        },
        runners: Vec::new(),
        processes_restricted: false,
    })
    .to_line()
    .unwrap();
    assert_eq!(line.iter().filter(|byte| **byte == b'\n').count(), 1);
    assert_eq!(line.last(), Some(&b'\n'));
}

#[test]
fn messages_that_the_other_side_would_refuse_are_not_encoded() {
    let with_mount = |length| {
        AgentMessage::History(History {
            request_id: 1,
            interval: 10_000,
            host: Vec::new(),
            disks: vec![DiskHistory {
                mount: "x".repeat(length),
                points: Vec::new(),
            }],
            runners: Vec::new(),
        })
        .to_line()
    };
    let overhead = with_mount(0).unwrap().len() - 1;
    assert_eq!(with_mount(MAX_LINE - overhead).unwrap().len(), MAX_LINE + 1);
    assert_eq!(with_mount(MAX_LINE - overhead + 1), Err(LineTooLong));
}
