use super::*;
use pr_monitor_protocol::RunnerState;
use serde_json::json;

fn add(cache: &mut Cache, times: &[i64]) {
    let q = GetHistory {
        request_id: cache.next_id,
        from: 0,
        to: DAY,
        max_points: 2000,
    };
    cache.next_id += 1;
    cache.pending = Some((q, 0));
    let mut result = History {
        request_id: q.request_id,
        interval: 10000,
        host: vec![],
        disks: vec![],
        runners: vec![],
    };
    let mut disk = DiskHistory {
        mount: "/".into(),
        points: vec![],
    };
    let mut runner = RunnerHistory {
        directory: "ci".into(),
        name: None,
        points: vec![],
    };
    for &time in times {
        let i = time / BUCKET;
        let stat = Stat {
            avg: i as f64,
            max: 100. - i as f64,
        };
        result
            .host
            .push(serde_json::from_value(json!({"time":time,"cpu":stat})).unwrap());
        disk.points.push(DiskPoint {
            time,
            used: Some(i as f64 / 10.),
        });
        runner.points.push(RunnerPoint {
            time,
            state: Some(if i == 0 {
                RunnerState::Busy
            } else {
                RunnerState::Idle
            }),
            cpu: Some(stat),
            memory_max: Some(100u64.saturating_sub(i as u64)),
        });
    }
    result.disks.push(disk);
    result.runners.push(runner);
    assert!(cache.accept(result));
}

#[test]
fn merges_across_requests_and_keeps_last_disk_and_state() {
    let mut c = Cache::default();
    add(&mut c, &[0]);
    add(&mut c, &[10000, 20000, 30000]);
    let h = c.range(0, 40000, 0, 2);
    assert_eq!(h.interval, 20000);
    assert_eq!(h.host.len(), 2);
    assert_eq!(
        h.host[0].cpu,
        Some(Stat {
            avg: 0.5,
            max: 100.
        })
    );
    assert_eq!(h.host[0].memory, None);
    assert_eq!(h.disks[0].points[0].used, Some(0.1));
    let r = h.runners[0].points[0];
    assert_eq!(r.state, Some(RunnerState::Idle));
    assert_eq!(r.cpu, h.host[0].cpu);
    assert_eq!(r.memory_max, Some(100));
}

#[test]
fn aligns_on_desktop_clock_and_excludes_end() {
    let mut c = Cache::default();
    add(&mut c, &[0, 10000, 20000, 30000, 40000]);
    let h = c.range(20000, 60000, 23000, 2);
    assert_eq!(
        h.host.iter().map(|p| p.time).collect::<Vec<_>>(),
        [20000, 40000]
    );
    assert_eq!(h.host[1].cpu.unwrap().avg, 2.5);
    assert_eq!(h.disks[0].points[1].time, 40000);
    assert_eq!(h.runners[0].points[1].time, 40000);
    assert!(c.range(0, 60000, 0, 0).host.is_empty());
}

#[test]
fn leaves_a_break_even_for_a_gap_inside_one_bucket() {
    let mut c = Cache::default();
    add(
        &mut c,
        &[0, 10000, 20000, 30000, 50000, 60000, 70000, 80000],
    );
    let h = c.range(0, 90000, 0, 3);
    assert_eq!(
        h.host.iter().map(|p| p.time).collect::<Vec<_>>(),
        [0, 60000]
    );
    assert_eq!(h.disks[0].points.len(), 2);
    assert_eq!(h.runners[0].points.len(), 2);
}

#[test]
fn overlapping_requests_keep_one_point_per_timestamp() {
    let mut c = Cache::default();
    add(&mut c, &[10000, 20000]);
    c.host[0].cpu = None;
    add(&mut c, &[0, 10000]);
    assert_eq!(c.host.len(), 3);
    assert_eq!(c.disks["/"].len(), 3);
    assert_eq!(c.runners["ci"].1.len(), 3);
    let h = c.range(0, 30000, 0, 10);
    assert_eq!(h.host[1].cpu.unwrap().avg, 1.);
    assert_eq!(
        h.host.iter().map(|p| p.time).collect::<Vec<_>>(),
        [0, 10000, 20000]
    );
    assert_eq!(h.disks[0].points.len(), 3);
    assert_eq!(h.runners[0].points.len(), 3);
}

#[test]
fn full_day_returns_360_points_per_series() {
    let mut c = Cache::default();
    for i in 0..8640 {
        add(&mut c, &[i * BUCKET]);
    }
    assert_eq!(c.host.len(), 8640);
    let h = c.range(0, DAY, 0, 360);
    assert_eq!(h.interval, 240000);
    assert_eq!(h.host.len(), 360);
    assert_eq!(h.disks[0].points.len(), 360);
    assert_eq!(h.runners[0].points.len(), 360);
    c.expire(2 * DAY);
    assert!(!c.available());
}

#[test]
fn missing_last_slot_does_not_hide_the_next_full_bucket() {
    let mut c = Cache::default();
    add(&mut c, &[0, 10000, 20000, 40000, 50000]);
    let h = c.range(0, 60000, 0, 3);
    assert_eq!(
        h.host.iter().map(|p| p.time).collect::<Vec<_>>(),
        [0, 40000]
    );
}

#[test]
fn retries_coarse_agent_pages_without_advancing() {
    let mut c = Cache::default();
    let page = c.request(DAY, 0).unwrap();
    assert!(c.accept(History {
        request_id: page.request_id,
        interval: 20000,
        host: vec![],
        disks: vec![],
        runners: vec![],
    }));
    let retry = c.request(DAY, 1).unwrap();
    assert_eq!(page.from, retry.from);
    assert!(retry.to < page.to);
}

#[test]
fn job_host_and_runner_share_half_open_desktop_window() {
    let mut cache = Cache::default();
    add(&mut cache, &[0, 10000, 20000, 30000]);
    let h = cache.range(13000, 33000, 3000, 360);
    assert_eq!(
        h.host.iter().map(|p| p.time).collect::<Vec<_>>(),
        [13000, 23000]
    );
    assert_eq!(
        h.runners[0]
            .points
            .iter()
            .map(|p| p.time)
            .collect::<Vec<_>>(),
        [13000, 23000]
    );
}

#[test]
fn cached_container_totals_merge_across_pages_and_skip_missing_values() {
    let mut cache = Cache {
        page_size: Some(20000),
        ..Cache::default()
    };
    for (id, host) in [
        (
            1,
            json!([{"time":0}, {"time":10000,"container_cpu":{"avg":1.0,"max":5.0},"container_memory":{"avg":10.0,"max":20.0}}]),
        ),
        (
            2,
            json!([{"time":20000,"container_cpu":{"avg":3.0,"max":4.0},"container_memory":{"avg":20.0,"max":40.0}}]),
        ),
    ] {
        let q = cache.request(DAY, 0).unwrap();
        assert_eq!(q.request_id, id);
        assert!(cache.accept(
            serde_json::from_value(json!({
                "request_id": id, "interval":10000, "host":host, "disks":[], "runners":[]
            }))
            .unwrap()
        ));
    }
    let h = cache.range(0, 30000, 0, 1);
    assert_eq!(h.host[0].container_cpu, Some(Stat { avg: 2., max: 5. }));
    assert_eq!(
        h.host[0].container_memory,
        Some(Stat { avg: 15., max: 40. })
    );
}
