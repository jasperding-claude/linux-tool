use super::*;
use crate::*;

fn hello() -> AgentMessage {
    AgentMessage::Hello(Hello {
        protocol: VERSION,
        agent_version: "0.1.0".into(),
        hostname: "ci-1".into(),
        start_id: "a1".into(),
        time: 1,
        cpu_cores: Some(8),
        memory_total: Some(1 << 34),
        sample_interval: 2000,
    })
}

fn sample() -> AgentMessage {
    AgentMessage::Sample(Sample {
        time: 1_700_000_000_123,
        host: HostSample {
            cpu: Some(Cpu {
                busy: 3.25,
                iowait: 0.5,
                steal: 0.0,
            }),
            memory: Some(Memory {
                used: 5,
                total: 10,
                swap_used: None,
                swap_total: Some(0),
            }),
            load: Some(Load {
                one: 0.1,
                five: 0.2,
                fifteen: 0.3,
            }),
            network: Some(Network {
                received: 1,
                sent: u64::MAX,
            }),
            disks: Some(vec![Disk {
                mount: "/数据".into(),
                space: Some(DiskSpace {
                    used: 1,
                    available: 2,
                }),
            }]),
            disk_io: None,
            containers: None,
        },
        runners: vec![RunnerSample {
            directory: "/srv/runner".into(),
            name: Some("ci-1".into()),
            github_url: None,
            registered: true,
            state: Some(RunnerState::Busy),
            job: Some(JobUsage {
                started_at: Some(5),
                cpu: Some(1.5),
                memory: None,
                processes: 4,
            }),
        }],
        processes_restricted: true,
    })
}

fn history() -> AgentMessage {
    let stat = Some(Stat { avg: 1.0, max: 2.0 });
    AgentMessage::History(History {
        request_id: 9,
        interval: 10_000,
        host: vec![HostPoint {
            time: 1,
            cpu: stat,
            memory: stat,
            received: None,
            sent: stat,
            read: stat,
            written: None,
            container_cpu: None,
            container_memory: None,
        }],
        disks: vec![DiskHistory {
            mount: "/".into(),
            points: vec![DiskPoint {
                time: 1,
                used: Some(0.5),
            }],
        }],
        runners: vec![RunnerHistory {
            directory: "/srv/runner".into(),
            name: None,
            points: vec![RunnerPoint {
                time: 1,
                state: Some(RunnerState::Idle),
                cpu: stat,
                memory_max: Some(7),
            }],
        }],
    })
}

fn error() -> AgentMessage {
    AgentMessage::Error(RequestError {
        request_id: Some(1),
        code: ErrorCode::Busy,
    })
}

/// Everything an agent sends, starting with the preamble.
fn stream(messages: &[AgentMessage]) -> Vec<u8> {
    let mut bytes = format!("{PREAMBLE}\n").into_bytes();
    for message in messages {
        bytes.extend(message.to_line().unwrap());
    }
    bytes
}

fn read(bytes: &[u8]) -> (Vec<AgentMessage>, Option<ReadError>) {
    let mut reader = AgentReader::default();
    reader.push(bytes);
    let mut messages = Vec::new();
    loop {
        match reader.next_message() {
            Ok(Some(message)) => messages.push(message),
            Ok(None) => return (messages, None),
            Err(error) => return (messages, Some(error)),
        }
    }
}

/// The error for a stream that continues with this text after the greeting.
fn after_hello(text: &str) -> (usize, Option<ReadError>) {
    let mut bytes = stream(&[hello()]);
    bytes.extend(text.as_bytes());
    let (messages, error) = read(&bytes);
    (messages.len() - 1, error)
}

#[test]
fn every_message_arrives_unchanged_in_any_portions() {
    let messages = [hello(), sample(), history(), error()];
    let bytes = stream(&messages);
    for size in [1, 2, 7, 100, bytes.len()] {
        let mut reader = AgentReader::default();
        let mut found = Vec::new();
        for chunk in bytes.chunks(size) {
            reader.push(chunk);
            while let Some(message) = reader.next_message().unwrap() {
                found.push(message);
            }
        }
        assert_eq!(found, messages, "chunks of {size}");
    }
}

#[test]
fn additions_of_later_releases_are_ignored() {
    let line = String::from_utf8(sample().to_line().unwrap()).unwrap();
    let extended = line.replacen('{', r#"{"new_field":{"a":[1]},"#, 1);
    let unknown = r#"{"type":"alert","protocol":"x","request_id":[],"level":3}"#;
    let mut bytes = stream(&[hello()]);
    bytes.extend(format!("{unknown}\n{extended}").as_bytes());
    assert_eq!(read(&bytes), (vec![hello(), sample()], None));
}

#[test]
fn output_of_login_scripts_is_skipped() {
    let noise = [
        &b"Welcome!\n\n{\"type\":\"hello\"}\n"[..],
        b"\xff\xfe not text\n",
        b"no line break at the end ",
        b"PR-MONITOR-AGENT/1 is installed\n",
    ];
    for noise in noise {
        let mut bytes = noise.to_vec();
        bytes.extend(stream(&[hello()]));
        assert_eq!(read(&bytes), (vec![hello()], None));
    }
}

#[test]
fn noise_is_limited() {
    let with_noise = |noise: Vec<u8>| {
        let mut bytes = noise;
        bytes.extend(stream(&[hello()]));
        read(&bytes)
    };
    for unit in [&b"x"[..], b"line\n"] {
        let mut noise = unit.repeat(MAX_NOISE / unit.len());
        noise.resize(MAX_NOISE, b'x');
        assert_eq!(with_noise(noise.clone()).1, None);
        noise.push(b'x');
        assert_eq!(with_noise(noise).1, Some(ReadError::NotAnAgent));
    }
}

#[test]
fn endless_output_without_preamble_is_given_up() {
    for chunk in [&b"xxxxxxxxxx"[..], b"some line\n"] {
        let mut reader = AgentReader::default();
        let mut sent = 0;
        let error = loop {
            reader.push(chunk);
            sent += chunk.len();
            match reader.next_message() {
                Ok(message) => assert_eq!(message, None),
                Err(error) => break error,
            }
            assert!(sent < 2 * MAX_NOISE, "must give up");
        };
        assert_eq!(error, ReadError::NotAnAgent);
        assert!(sent > MAX_NOISE);
    }
}

#[test]
fn other_versions_are_named_before_reading_further() {
    for (first_line, theirs, upgrade) in [
        ("PR-MONITOR-AGENT/2\nanything", 2, Upgrade::Desktop),
        (
            "PR-MONITOR-AGENT/1\n{\"type\":\"hello\",\"protocol\":7,\"hostname\":[]}",
            7,
            Upgrade::Desktop,
        ),
        (
            "PR-MONITOR-AGENT/1\n{\"type\":\"hello\",\"protocol\":0}",
            0,
            Upgrade::Agent,
        ),
    ] {
        let (messages, error) = read(format!("{first_line}\n").as_bytes());
        let error = error.unwrap();
        assert_eq!(messages, []);
        assert_eq!(error, ReadError::Incompatible { theirs });
        assert_eq!(error.upgrade(), Some(upgrade));
    }
    assert_eq!(ReadError::Malformed.upgrade(), None);
}

#[test]
fn the_greeting_comes_first_and_once() {
    assert_eq!(
        read(&stream(&[sample()])),
        (vec![], Some(ReadError::Malformed))
    );
    assert_eq!(
        read(&stream(&[hello(), hello()])),
        (vec![hello()], Some(ReadError::Malformed))
    );
    assert_eq!(
        read(format!("{PREAMBLE}\n{{\"type\":\"alert\"}}\n").as_bytes()).1,
        Some(ReadError::Malformed)
    );
}

#[test]
fn connection_state_is_known() {
    let mut reader = AgentReader::default();
    reader.push(format!("{PREAMBLE}\n").as_bytes());
    assert_eq!(reader.next_message(), Ok(None));
    assert!(!reader.is_connected());
    reader.push(&hello().to_line().unwrap());
    reader.next_message().unwrap();
    assert!(reader.is_connected());
}

#[test]
fn malformed_messages_end_the_connection() {
    for text in [
        "nonsense",
        "{}",
        "[]",
        "",
        r#"{"type":"sample"}"#,
        "{\"type\":",
    ] {
        assert_eq!(
            after_hello(&format!("{text}\n")),
            (0, Some(ReadError::Malformed)),
            "{text}"
        );
    }
    let mut bytes = stream(&[hello()]);
    bytes.extend(b"{\"type\":\"alert\xff\"}\n");
    assert_eq!(read(&bytes).1, Some(ReadError::Malformed));
}

#[test]
fn incomplete_lines_wait_for_the_rest() {
    assert_eq!(after_hello(r#"{"type":"sam"#), (0, None));
}

#[test]
fn nothing_is_read_after_an_error() {
    let mut reader = AgentReader::default();
    reader.push(&stream(&[hello()]));
    reader.push(b"nonsense\n");
    reader.next_message().unwrap();
    assert_eq!(reader.next_message(), Err(ReadError::Malformed));
    reader.push(&sample().to_line().unwrap());
    assert_eq!(reader.next_message(), Err(ReadError::Malformed));
}

#[test]
fn long_lines_end_the_connection() {
    let (_, error) = after_hello(&"x".repeat(MAX_LINE + 1));
    assert_eq!(error, Some(ReadError::TooLong(LineTooLong)));

    let mut requests = RequestReader::default();
    requests.push(&vec![b'x'; MAX_LINE + 1]);
    assert_eq!(requests.next_request(), Err(LineTooLong));
}

fn get_history(request_id: u64) -> Request {
    Request::GetHistory(GetHistory {
        request_id,
        from: -5,
        to: 10,
        max_points: 2000,
    })
}

#[test]
fn requests_arrive_unchanged_and_invalid_ones_are_reported() {
    let mut reader = RequestReader::default();
    reader.push(&get_history(1).to_line().unwrap());
    for line in [
        r#"{"type":"restart","request_id":2}"#,
        r#"{"type":"get_history","request_id":3}"#,
        r#"{"type":"get_history","request_id":4,"from":0,"to":10,"max_points":0}"#,
        r#"{"type":"get_history","request_id":"5","from":0,"to":10,"max_points":1}"#,
        "nonsense",
    ] {
        reader.push(format!("{line}\n").as_bytes());
    }
    reader.push(b"\xff\n");
    reader.push(&get_history(6).to_line().unwrap());

    let mut found = Vec::new();
    while let Some(request) = reader.next_request().unwrap() {
        found.push(request);
    }
    let invalid = |request_id| Err(InvalidRequest { request_id });
    assert_eq!(
        found,
        [
            Ok(get_history(1)),
            invalid(Some(3)),
            invalid(Some(4)),
            invalid(None),
            invalid(None),
            invalid(None),
            Ok(get_history(6)),
        ],
        "the unknown request is ignored"
    );
}
