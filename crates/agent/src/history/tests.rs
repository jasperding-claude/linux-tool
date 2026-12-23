use super::*;
use pr_monitor_protocol::*;

fn sample(time: i64, n: u64) -> Sample {
    let host = HostSample {
        cpu: Some(Cpu {
            busy: n as f64,
            iowait: 0.,
            steal: 0.,
        }),
        memory: Some(Memory {
            used: n + 1,
            total: 100,
            swap_used: None,
            swap_total: None,
        }),
        network: Some(Network {
            received: n + 2,
            sent: n + 3,
        }),
        disk_io: Some(DiskIo {
            read: n + 4,
            written: n + 5,
        }),
        disks: Some(vec![Disk {
            mount: "/".into(),
            space: Some(DiskSpace {
                used: n,
                available: 100 - n,
            }),
        }]),
        load: None,
        containers: None,
    };
    let runners = (0..4)
        .map(|i| RunnerSample {
            directory: format!("/opt/actions-runner-{i}"),
            name: Some(format!("worker-{i}")),
            github_url: None,
            registered: true,
            state: Some(RunnerState::Busy),
            job: Some(JobUsage {
                started_at: None,
                cpu: Some((n + i) as f64),
                memory: Some(n + i),
                processes: 1,
            }),
        })
        .collect();
    Sample {
        time,
        host,
        runners,
        processes_restricted: false,
    }
}

fn request(max_points: u32) -> GetHistory {
    GetHistory {
        request_id: 7,
        from: 0,
        to: i64::MAX,
        max_points,
    }
}

#[test]
fn aggregation_weights_each_metric_and_keeps_peaks_and_last_state() {
    let mut archive = Archive::default();
    archive.record(&sample(2300, 2));
    archive.record(&sample(9999, 8));
    let mut last = sample(10000, 5);
    last.runners[0].job = None;
    last.runners[0].state = Some(RunnerState::Idle);
    archive.record(&last);
    let raw = archive.query(request(2));
    assert_eq!(raw.interval, 10000);
    assert_eq!(raw.host[0].time, 0);
    assert_eq!(raw.host[1].time, 10000);
    assert_eq!(raw.disks[0].points[0].used, Some(0.08));
    assert_eq!(raw.runners[0].points[1].cpu, None);
    assert_eq!(
        archive
            .query(GetHistory {
                from: 1,
                to: 10000,
                ..request(2)
            })
            .host
            .len(),
        0
    );
    archive.record(&sample(12000, 1));
    let mut idle = sample(14000, 4);
    idle.host.cpu = None;
    idle.runners[0].job = None;
    idle.runners[0].state = Some(RunnerState::NotRunning);
    archive.record(&idle);
    let merged = archive.query(request(1));
    assert_eq!(merged.interval, 20000);
    assert_eq!(merged.host.len(), 1);
    let h = merged.host[0];
    let stat = |avg, max| Some(Stat { avg, max });
    assert_eq!(h.cpu, stat(4., 8.));
    assert_eq!(h.memory, stat(5., 9.));
    assert_eq!(h.received, stat(6., 10.));
    assert_eq!(h.sent, stat(7., 11.));
    assert_eq!(h.read, stat(8., 12.));
    assert_eq!(h.written, stat(9., 13.));
    assert_eq!(merged.disks[0].points[0].used, Some(0.04));
    assert_eq!(merged.runners.len(), 4);
    assert_eq!(
        merged.runners[0].points[0],
        RunnerPoint {
            time: 0,
            state: Some(RunnerState::NotRunning),
            cpu: stat(11. / 3., 8.),
            memory_max: Some(8)
        }
    );
    assert_eq!(merged.runners[3].name.as_deref(), Some("worker-3"));
    assert_eq!(merged.runners[3].points[0].cpu, stat(7., 11.));
}

#[test]
fn missing_and_nonfinite_values_do_not_poison_averages() {
    let mut archive = Archive::default();
    let mut bad = sample(0, 7);
    bad.host.cpu.as_mut().unwrap().busy = f64::NAN;
    bad.runners[0].job.as_mut().unwrap().cpu = Some(f64::INFINITY);
    bad.host.disks.as_mut().unwrap()[0].space = Some(DiskSpace {
        used: 0,
        available: 0,
    });
    archive.record(&bad);
    let h = archive.query(request(1));
    assert_eq!(h.host[0].cpu, None);
    assert_eq!(h.runners[0].points[0].cpu, None);
    assert_eq!(h.disks[0].points[0].used, None);
    archive.record(&sample(2000, 3));
    let h = archive.query(request(1));
    assert_eq!(h.host[0].cpu.unwrap().avg, 3.);
    assert_eq!(h.runners[0].points[0].cpu.unwrap().avg, 3.);
}

#[test]
fn full_day_with_four_runners_evicts_oldest_bucket() {
    let mut archive = Archive::default();
    let mut s = sample(0, 8);
    for time in (0..86_400_000).step_by(2000) {
        s.time = time;
        archive.record(&s);
    }
    assert_eq!(archive.0.len(), 8640);
    assert_eq!(archive.0.front().unwrap().time, 0);
    eprintln!(
        "bucket {} runner {} disk {} slots {}",
        size_of::<Bucket>(),
        size_of::<Runner>(),
        size_of::<(String, Option<f64>)>(),
        archive.0.capacity()
    );
    s.time = 86_400_000;
    archive.record(&s);
    assert_eq!(archive.0.len(), 8640);
    assert_eq!(archive.0.front().unwrap().time, 10000);
    assert_eq!(archive.0.back().unwrap().runners.len(), 4);
    assert!(archive.answer(request(2000)).is_ok());
}

fn times(h: History) -> Vec<i64> {
    h.host.iter().map(|p| p.time).collect()
}

#[test]
fn gaps_survive_downsampling() {
    let mut archive = Archive::default();
    for t in [0, 1, 2, 8, 9] {
        archive.record(&sample(t * STEP, t as u64));
    }
    let h = archive.query(request(3));
    assert_eq!(h.host.last().unwrap().cpu.unwrap().avg, 8.5);
    assert_eq!(times(h), [0, 20000, 80000]);
    assert_eq!(times(archive.query(request(1))), [80000]);
}

#[test]
fn clock_jumps_remove_future_and_expired_points() {
    let mut archive = Archive::default();
    for t in [0, 1, 4, 5, 1, 1, 2] {
        archive.record(&sample(t * STEP, 1));
    }
    assert_eq!(times(archive.query(request(20))), [0, 10000, 20000]);
    archive.record(&sample(2 * DAY, 3));
    assert_eq!(times(archive.query(request(20))), [2 * DAY]);
}

#[test]
fn oversized_history_is_reaggregated_to_fit() {
    let mut archive = Archive::default();
    let mut s = sample(0, 1);
    s.runners = (0..40)
        .map(|i| {
            let mut r = s.runners[0].clone();
            r.directory = i.to_string();
            r
        })
        .collect();
    for i in 0..1600 {
        s.time = i * STEP;
        archive.record(&s);
    }
    let line = archive.answer(request(1600)).unwrap();
    assert!(line.len() <= MAX_LINE + 1);
    let mut reader = LineReader::default();
    reader.push(&line);
    let text = std::str::from_utf8(reader.next_line().unwrap().unwrap()).unwrap();
    assert!(text.contains("\"interval\":20000"));
    assert!(text.contains("\"time\":15980000"));
}

#[test]
fn container_totals_merge_without_individual_ids_or_empty_points() {
    let mut archive = Archive::default();
    for (time, count, cpu, memory) in [
        (0, 0, Some(0.), 0),
        (10000, 1, None, 5),
        (12000, 1, Some(3.), 10),
        (20000, 1, Some(1.), 3),
    ] {
        let mut s = sample(time, 1);
        s.host.containers = Some(Containers::Ready {
            count,
            cpu,
            memory,
            items: (0..count)
                .map(|_| Container {
                    id: "abcdef123456".into(),
                    cpu,
                    memory,
                    processes: 1,
                    possible_job: false,
                })
                .collect(),
        });
        archive.record(&s);
    }
    let raw = archive.query(request(3));
    assert_eq!(raw.host[0].container_cpu, None);
    assert_eq!(raw.host[0].container_memory, None);
    assert_eq!(
        raw.host[1].container_memory,
        Some(Stat { avg: 7.5, max: 10. })
    );
    let line = archive.answer(request(1)).unwrap();
    assert!(!std::str::from_utf8(&line).unwrap().contains("abcdef123456"));
    let AgentMessage::History(h) = serde_json::from_slice(&line).unwrap() else {
        panic!()
    };
    assert_eq!(h.host[0].container_cpu, Some(Stat { avg: 2., max: 3. }));
    assert_eq!(h.host[0].container_memory, Some(Stat { avg: 6., max: 10. }));
}
