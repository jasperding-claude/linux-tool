use super::*;
use pr_monitor_protocol::JobUsage;
use std::{fs, os::unix::fs::symlink, time::Instant};
use tempfile::TempDir;

fn setup() -> (TempDir, Root, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = Root::new(temp.path());
    let dir = root.path("sys/fs/cgroup");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("cgroup.controllers"), "cpu memory pids").unwrap();
    (temp, root, dir)
}

fn group(path: PathBuf, memory: u64) -> PathBuf {
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("cpu.stat"), "user_usec 10\nusage_usec 500000\n").unwrap();
    fs::write(path.join("memory.current"), format!("{}\n", memory + 40)).unwrap();
    fs::write(path.join("memory.stat"), "anon 30\ninactive_file 40\n").unwrap();
    fs::write(path.join("pids.current"), "7\n").unwrap();
    path
}

fn docker(dir: &Path, n: u64) -> PathBuf {
    group(dir.join(format!("docker-{n:012x}{n:052x}.scope")), n)
}

fn sample(s: &mut Sampler, root: &Root, seconds: u64) -> Containers {
    s.sample(root, Duration::from_secs(seconds), &[], false)
}

fn rows(result: Containers) -> Vec<Container> {
    let Containers::Ready { items, .. } = result else {
        panic!("{result:?}")
    };
    items
}

#[test]
fn recognizes_only_three_container_names_and_reads_working_sets() {
    let (_temp, root, dir) = setup();
    let id = "A".repeat(64);
    group(dir.join(format!("system.slice/docker-{id}.scope")), 3);
    group(
        dir.join(format!("user.slice/libpod-{}.scope", "b".repeat(64))),
        2,
    );
    group(dir.join(format!("ci/docker/{}", "c".repeat(64))), 1);
    for name in [
        id.clone(),
        format!("other-{id}.scope"),
        format!("docker-{id}0.scope"),
        format!("libpod-{}.scope", &id[..63]),
        format!("docker/{}", "g".repeat(64)),
    ] {
        fs::create_dir_all(dir.join(name)).unwrap();
    }
    let items = rows(sample(&mut Sampler::default(), &root, 0));
    assert_eq!(items.len(), 3);
    for (item, (letter, memory)) in items.iter().zip([("A", 3), ("b", 2), ("c", 1)]) {
        assert_eq!(item.id, letter.repeat(12));
        assert_eq!((item.memory, item.processes, item.cpu), (memory, 7, None));
    }
}

#[test]
fn distinguishes_v1_empty_and_failed_reads() {
    let (_temp, root, dir) = setup();
    let mut s = Sampler::default();
    assert!(rows(sample(&mut s, &root, 0)).is_empty());
    let path = docker(&dir, 1);
    fs::write(path.join("pids.current"), "bad").unwrap();
    assert_eq!(sample(&mut s, &root, 10), Containers::Failed);
    fs::remove_file(dir.join("cgroup.controllers")).unwrap();
    assert_eq!(sample(&mut s, &root, 12), Containers::Unsupported);
}

#[test]
fn nested_containers_count_only_once() {
    let (_temp, root, dir) = setup();
    let outer = docker(&dir, 40);
    docker(&outer.join("inner.slice"), 20);
    let result = sample(&mut Sampler::default(), &root, 0);
    assert!(matches!(
        result,
        Containers::Ready {
            count: 1,
            memory: 40,
            ..
        }
    ));
}

#[test]
fn refreshes_counters_each_tick_and_rebases_after_reset() {
    let (_temp, root, dir) = setup();
    let path = docker(&dir, 40);
    let mut s = Sampler::default();
    for (time, usage, cpu) in [
        (0, 0, None),
        (2, 3000000, Some(1.5)),
        (4, 1, None),
        (6, 1000001, Some(0.5)),
    ] {
        fs::write(path.join("cpu.stat"), format!("usage_usec {usage}")).unwrap();
        fs::write(path.join("memory.current"), (time + 39).to_string()).unwrap();
        let result = sample(&mut s, &root, time);
        assert!(matches!(result, Containers::Ready { cpu: total, .. } if total == cpu));
        let item = &rows(result)[0];
        assert_eq!(item.cpu, cpu);
        assert_eq!(item.memory, time.saturating_sub(1));
    }
}

#[test]
fn a_new_container_at_the_same_path_has_no_baseline() {
    let before = Counter {
        inode: 1,
        usage: 0,
        time: Duration::ZERO,
    };
    let after = |inode| Counter {
        inode,
        usage: 2_000_000,
        time: Duration::from_secs(1),
    };
    assert_eq!(after(1).cores(&before), Some(2.));
    assert_eq!(after(2).cores(&before), None);
}

#[test]
fn vanished_group_does_not_hide_survivors_or_keep_its_baseline() {
    let (_temp, root, dir) = setup();
    let path = docker(&dir, 5);
    docker(&dir, 9);
    let mut s = Sampler::default();
    assert_eq!(rows(sample(&mut s, &root, 0)).len(), 2);
    let opened = File::open(&path).unwrap();
    let base = File::open(&dir).unwrap();
    let name = path.strip_prefix(&dir).unwrap();
    let live = || read_live(&base, name, &opened, "000000000005", Duration::ZERO, None);
    fs::remove_file(path.join("cpu.stat")).unwrap();
    assert!(live().is_err());
    fs::remove_dir_all(&path).unwrap();
    assert!(live().unwrap().is_none());
    // A new container may already use the same path.
    fs::create_dir(&path).unwrap();
    assert!(live().unwrap().is_none());
    fs::remove_dir(&path).unwrap();
    let left = rows(sample(&mut s, &root, 2));
    assert_eq!(left.len(), 1);
    assert_eq!((left[0].memory, left[0].cpu), (9, Some(0.)));
    docker(&dir, 5);
    assert_eq!(rows(sample(&mut s, &root, 4))[1].cpu, None);
}

#[test]
fn top_fifty_keep_totals_for_every_container() {
    let (_temp, root, dir) = setup();
    let mut s = Sampler::default();
    for n in 1..=53 {
        docker(&dir, n);
    }
    sample(&mut s, &root, 0);
    for n in 1..=53 {
        fs::write(
            dir.join(format!("docker-{n:012x}{n:052x}.scope/cpu.stat")),
            "usage_usec 10500000",
        )
        .unwrap();
    }
    let Containers::Ready {
        count,
        memory,
        cpu,
        items,
    } = sample(&mut s, &root, 10)
    else {
        panic!()
    };
    assert_eq!((count, memory, cpu), (53, 1431, Some(53.)));
    assert_eq!(
        items.iter().map(|item| item.memory).collect::<Vec<_>>(),
        (4..=53).rev().collect::<Vec<_>>()
    );
}

#[test]
fn hint_requires_one_visible_busy_runner_and_strictly_later_ctime() {
    let (_temp, root, dir) = setup();
    let meta = docker(&dir, 10).metadata().unwrap();
    let created = meta.ctime() * 1000 + meta.ctime_nsec() / 1_000_000;
    let runner = |state, started_at| RunnerSample {
        directory: "ci".into(),
        registered: true,
        name: None,
        github_url: None,
        state,
        job: (state == Some(RunnerState::Busy)).then_some(JobUsage {
            started_at,
            cpu: None,
            memory: None,
            processes: 1,
        }),
    };
    let busy = |time| runner(Some(RunnerState::Busy), time);
    let before = busy(Some(created - 1));
    let idle = runner(Some(RunnerState::Idle), None);
    let mut s = Sampler::default();
    let mut hint = |runners: &[RunnerSample], restricted| {
        rows(s.sample(&root, Duration::from_secs(8), runners, restricted))[0].possible_job
    };
    assert!(hint(&[before.clone(), idle.clone()], false));
    assert!(!hint(&[idle], false));
    assert!(!hint(&[before.clone(), busy(None)], false));
    assert!(!hint(&[busy(None)], false));
    assert!(!hint(&[busy(Some(created))], false));
    assert!(!hint(&[busy(Some(created + 1))], false));
    assert!(!hint(&[before.clone(), runner(None, None)], false));
    assert!(!hint(&[before], true));
}

#[test]
fn never_follows_links_even_after_discovery() {
    let (temp, root, dir) = setup();
    let mut s = Sampler::default();
    let outside = temp.path().join("outside");
    docker(&outside, 1);
    symlink(&outside, dir.join("link")).unwrap();
    let parent = dir.join("slice");
    let path = docker(&parent, 1);
    assert_eq!(rows(sample(&mut s, &root, 0)).len(), 1);
    fs::rename(path.join("cpu.stat"), path.join("target")).unwrap();
    symlink("target", path.join("cpu.stat")).unwrap();
    assert_eq!(sample(&mut s, &root, 2), Containers::Failed);
    fs::remove_dir_all(&parent).unwrap();
    symlink(&outside, parent).unwrap();
    assert_eq!(sample(&mut s, &root, 4), Containers::Failed);
}

#[test]
fn times_discovery_and_cached_samples_in_a_large_tree() {
    let (_temp, root, dir) = setup();
    for n in 0..5000 {
        fs::create_dir(dir.join(n.to_string())).unwrap();
    }
    for n in 0..100 {
        docker(&dir, n);
    }
    let mut s = Sampler::default();
    for time in [0, 2, 4, 6, 8, 10] {
        let start = Instant::now();
        let result = sample(&mut s, &root, time);
        eprintln!("t={time}: {:?}", start.elapsed());
        let Containers::Ready { count, .. } = result else {
            panic!()
        };
        assert_eq!(count, if time == 10 { 101 } else { 100 });
        if time == 0 {
            docker(&dir, 100);
        }
    }
}
