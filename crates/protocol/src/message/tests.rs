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

const OLD_SAMPLE: &str = r#"{"type":"sample","time":123,"host":{"cpu":{"busy":1.5,"iowait":0.0,"steal":0.0},"memory":null,"load":null,"network":null,"disks":[],"disk_io":null},"runners":[],"processes_restricted":false}"#;
const OLD_HISTORY: &str = r#"{"type":"history","request_id":2,"interval":10000,"host":[{"time":0,"cpu":{"avg":1.5,"max":2.0},"memory":null,"received":null,"sent":null,"read":null,"written":null}],"disks":[],"runners":[]}"#;

#[test]
fn new_desktop_accepts_old_sample_and_history() {
    assert_eq!(crate::VERSION, 1);
    let AgentMessage::Sample(s) = serde_json::from_str(OLD_SAMPLE).unwrap() else {
        panic!()
    };
    assert_eq!(s.host.containers, None);
    assert_eq!(s.host.cpu.unwrap().busy, 1.5);
    let AgentMessage::History(h) = serde_json::from_str(OLD_HISTORY).unwrap() else {
        panic!()
    };
    assert_eq!(h.host[0].container_cpu, None);
    assert_eq!(h.host[0].container_memory, None);
    assert_eq!(h.host[0].cpu.unwrap().max, 2.);
}

#[test]
fn old_desktop_ignores_new_sample_and_history_fields() {
    #[derive(Deserialize, Serialize)]
    struct OldHost {
        cpu: Option<Cpu>,
        memory: Option<Memory>,
        load: Option<Load>,
        network: Option<Network>,
        disks: Option<Vec<Disk>>,
        disk_io: Option<DiskIo>,
    }
    #[derive(Deserialize, Serialize)]
    struct OldPoint {
        time: i64,
        cpu: Option<Stat>,
        memory: Option<Stat>,
        received: Option<Stat>,
        sent: Option<Stat>,
        read: Option<Stat>,
        written: Option<Stat>,
    }
    #[derive(Deserialize, Serialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum OldMessage {
        Sample {
            time: i64,
            host: OldHost,
            runners: Vec<RunnerSample>,
            processes_restricted: bool,
        },
        History {
            request_id: u64,
            interval: u64,
            host: Vec<OldPoint>,
            disks: Vec<DiskHistory>,
            runners: Vec<RunnerHistory>,
        },
    }
    for old in [OLD_SAMPLE, OLD_HISTORY] {
        let mut message: AgentMessage = serde_json::from_str(old).unwrap();
        match &mut message {
            AgentMessage::Sample(s) => {
                s.host.containers = Some(Containers::Ready {
                    count: 1,
                    cpu: Some(1.),
                    memory: 500,
                    items: vec![Container {
                        id: "123456789abc".into(),
                        cpu: Some(1.),
                        memory: 500,
                        processes: 2,
                        possible_job: true,
                    }],
                })
            }
            AgentMessage::History(h) => {
                h.host[0].container_cpu = Some(Stat { avg: 1., max: 2. });
                h.host[0].container_memory = Some(Stat {
                    avg: 500.,
                    max: 600.,
                });
            }
            _ => unreachable!(),
        }
        let line = message.to_line().unwrap();
        assert_eq!(
            serde_json::from_slice::<AgentMessage>(&line).unwrap(),
            message
        );
        let decoded: OldMessage = serde_json::from_slice(&line).unwrap();
        assert_eq!(value(&decoded), serde_json::from_str::<Value>(old).unwrap());
    }
}
