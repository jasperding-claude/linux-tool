use super::*;
use pr_monitor_protocol::{JobUsage, RunnerState::*};
use rustix::param::{clock_ticks_per_second as hz, page_size};
use std::{
    fs,
    os::unix::fs::{symlink, MetadataExt},
    path::PathBuf,
};
use tempfile::TempDir;

struct Fixture {
    _dir: TempDir,
    root: Root,
    config: PathBuf,
    sampler: Sampler,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());
        fs::create_dir(root.path("proc")).unwrap();
        fs::write(root.path("proc/uptime"), "10.00 123.45").unwrap();
        Self {
            _dir: dir,
            config: root.path("config.json"),
            root,
            sampler: Sampler::default(),
        }
    }

    fn process(&self, pid: u32, parent: u32, comm: &str, start: u64, ticks: [u64; 4]) {
        let dir = self.root.path(format!("proc/{pid}"));
        fs::create_dir_all(&dir).unwrap();
        let [u, s, cu, cs] = ticks;
        let stat = format!("{pid} ({comm}) S {parent} 0 0 0 0 0 0 0 0 0 {u} {s} {cu} {cs} 0 0 1 0 {start} 1234 {pid} 0 0\n");
        fs::write(dir.join("stat"), stat).unwrap();
    }

    fn runner(&self, pid: u32, parent: u32, dir: &str, comm: &str) {
        self.process(pid, parent, comm, 2 * hz(), [0; 4]);
        fs::write(
            self.root.path(format!("proc/{pid}/cmdline")),
            format!("{dir}/bin/{comm}\0run\0"),
        )
        .unwrap();
    }

    fn worker(&self, ticks: [u64; 4]) {
        self.runner(3, 2, "/a", "Runner.Worker");
        self.process(3, 2, "Runner.Worker", 2 * hz(), ticks);
    }

    fn remove(&self, pid: u32) {
        fs::remove_dir_all(self.root.path(format!("proc/{pid}"))).unwrap();
    }

    fn sample(&mut self, t: u64) -> Vec<RunnerSample> {
        self.sampler
            .sample(
                &self.root,
                &self.config,
                Duration::from_secs(t),
                20000 - t as i64,
            )
            .0
    }

    fn job(&mut self, t: u64) -> JobUsage {
        self.sample(t)[0].job.unwrap()
    }

    fn scan(&self) -> std::io::Result<()> {
        command(&self.root, &self.config, &["scan".into()])
    }
}

#[test]
fn states_follow_listener_worker_and_orphan_worker() {
    let mut f = Fixture::new();
    fs::write(
        &f.config,
        r#"{"runners":[{"directory":"/a/","name":"linux"}]}"#,
    )
    .unwrap();
    assert_eq!(f.sample(0)[0].state, Some(NotRunning));
    f.runner(2, 1, "/a", "Runner.Listener");
    let idle = f.sample(2);
    assert_eq!(idle.len(), 1);
    assert_eq!(idle[0].state, Some(Idle));
    assert!(idle[0].job.is_none());
    f.worker([0; 4]);
    let started = f.sample(4);
    assert_eq!(started[0].state, Some(Busy));
    // It is older than the previous sample, so its usage has no baseline.
    assert_eq!(started[0].job.unwrap().cpu, None);
    f.remove(2);
    let busy = f.sample(6);
    assert_eq!(busy[0].state, Some(Busy));
    assert_eq!(busy[0].name.as_deref(), Some("linux"));
    f.remove(3);
    assert_eq!(f.sample(8)[0].state, Some(NotRunning));
}

#[test]
fn simultaneous_unregistered_jobs_keep_separate_descendants() {
    let mut f = Fixture::new();
    f.runner(2, 1, "/a", "Runner.Listener");
    f.worker([0; 4]);
    f.process(4, 3, "sh", 30, [0; 4]);
    f.process(5, 4, "test) (me)", 40, [0; 4]);
    f.runner(6, 1, "/b", "Runner.Listener");
    f.runner(7, 6, "/b", "Runner.Worker");
    let r = f.sample(0);
    assert_eq!(r.len(), 2);
    assert!(r.iter().all(|r| !r.registered && r.state == Some(Busy)));
    assert_eq!(r[0].directory, "/a");
    let j = r[0].job.unwrap();
    assert_eq!(j.processes, 3);
    assert_eq!(j.memory, Some(12 * page_size() as u64));
    assert_eq!(j.started_at, Some(12000));
    assert_eq!(j.cpu, None);
    assert_eq!(r[1].job.unwrap().processes, 1);
    f.process(5, 4, "test) (me)", 40, [hz(), hz(), 0, 0]);
    fs::write(f.root.path("proc/uptime"), "12.00").unwrap();
    let r = f.sample(2);
    assert_eq!(r[0].job.unwrap().started_at, Some(12000));
    assert_eq!(r[0].job.unwrap().cpu, Some(1.0));
    assert_eq!(r[1].job.unwrap().cpu, Some(0.0));
}

#[test]
fn short_lived_children_are_counted_and_negative_totals_clamped() {
    let mut f = Fixture::new();
    f.worker([0; 4]);
    f.job(0);
    f.worker([0, 0, hz(), 2 * hz()]);
    assert_eq!(f.job(2).cpu, Some(1.5));
    f.worker([0; 4]);
    assert_eq!(f.job(4).cpu, Some(0.));
}

#[test]
fn wait_transfers_only_new_cpu_even_after_a_zombie_sample() {
    let mut f = Fixture::new();
    f.worker([0; 4]);
    f.process(4, 3, "compiler", 5, [hz(), 0, hz(), 0]);
    f.job(0);
    f.process(4, 3, "compiler", 5, [2 * hz(), 0, hz(), 0]);
    let path = f.root.path("proc/4/stat");
    fs::write(
        &path,
        fs::read_to_string(&path).unwrap().replace(" S ", " Z "),
    )
    .unwrap();
    let j = f.job(2);
    assert_eq!((j.processes, j.cpu), (1, Some(0.5)));
    f.remove(4);
    f.worker([hz(), 0, 3 * hz(), 0]);
    assert_eq!(f.job(4).cpu, Some(0.5));
}

#[test]
fn parent_exits_before_adopted_child_and_pid_is_reused() {
    let mut f = Fixture::new();
    f.worker([0; 4]);
    f.process(4, 3, "shell", 9, [hz(), 0, 0, 0]);
    f.process(5, 4, "build", 10, [3 * hz(), 0, 0, 0]);
    f.job(0);
    f.remove(4);
    f.worker([0, 0, 2 * hz(), 0]);
    f.process(5, 1, "build", 10, [4 * hz(), 0, 0, 0]);
    f.process(6, 5, "sub", 11 * hz(), [hz(), 0, 0, 0]);
    let j = f.job(2);
    assert_eq!((j.processes, j.cpu), (3, Some(1.5)));
    f.process(5, 1, "other", 12 * hz(), [hz(), 0, 0, 0]);
    f.remove(6);
    f.worker([hz(), 0, 2 * hz(), 0]);
    let j = f.job(4);
    assert_eq!((j.processes, j.cpu), (1, Some(0.5)));
}

#[test]
fn older_arrivals_need_a_baseline_and_worker_reuse_ends_adoption() {
    let mut f = Fixture::new();
    f.worker([0; 4]);
    f.job(0);
    f.process(4, 3, "old", 10 * hz(), [hz(), 0, 0, 0]);
    assert_eq!(f.job(2).cpu, Some(0.));
    f.process(4, 1, "old", 10 * hz(), [2 * hz(), 0, 0, 0]);
    assert_eq!(f.job(4).cpu, Some(0.5));
    f.process(3, 2, "Runner.Worker", 11 * hz(), [2 * hz(), 0, 0, 0]);
    let j = f.job(6);
    assert_eq!((j.processes, j.cpu), (1, Some(1.)));
    assert_ne!(j.started_at, Some(12000));
}

#[test]
fn disappearing_processes_and_relative_paths_do_not_spoil_scan() {
    let mut f = Fixture::new();
    f.scan().unwrap();
    f.process(2, 1, "Runner.Listener", 5, [0; 4]);
    fs::create_dir(f.root.path("proc/3")).unwrap();
    f.runner(4, 1, "relative", "Runner.Listener");
    let dir = f.root.path("ci");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join(".runner"), r#"{"agentName":"CI"}"#).unwrap();
    f.runner(5, 1, dir.to_str().unwrap(), "Runner.Listener");
    fs::write(
        f.root.path("proc/5/cmdline"),
        format!("{}/bin.2.1/Runner.Listener\0", dir.display()),
    )
    .unwrap();
    f.runner(
        6,
        1,
        f.root.path("missing").to_str().unwrap(),
        "Runner.Listener",
    );
    f.scan().unwrap();
    let r = f.sample(0);
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].directory, dir.to_str().unwrap());
    assert_eq!(r[0].name.as_deref(), Some("CI"));
    assert_eq!(r[1].name, None);
    assert!(r.iter().all(|r| r.state == Some(Idle) && r.registered));
}

#[test]
fn hidepid_respects_proc_super_options_and_exemptions() {
    let mut f = Fixture::new();
    fs::write(&f.config, r#"{"runners":[{"directory":"/a"}]}"#).unwrap();
    f.runner(2, 1, "/b", "Runner.Listener");
    fs::create_dir(f.root.path("proc/self")).unwrap();
    let mount = f.root.path("proc/self/mountinfo");
    let identity = |root, groups| process::Identity { root, groups };
    f.sampler.identity = identity(false, vec![24]);
    for option in ["1", "2", "invisible", "noaccess", "ptraceable"] {
        let line = format!("10 2 0:3 / /proc rw shared:5 - proc proc rw,hidepid={option},gid=23");
        fs::write(&mount, line.replace("/proc", "/other")).unwrap();
        assert!(!f.sampler.identity.restricted(&f.root));
        fs::write(&mount, &line).unwrap();
        assert!(f.sampler.identity.restricted(&f.root));
        assert!(!identity(true, vec![]).restricted(&f.root));
        assert!(!identity(false, vec![23]).restricted(&f.root));
    }
    let (r, hidden) = f.sampler.sample(&f.root, &f.config, Duration::ZERO, 0);
    fs::write(
        &mount,
        "1 2 0:3 / /proc rw,hidepid=2 - proc proc rw,hidepid=0",
    )
    .unwrap();
    assert!(!f.sampler.identity.restricted(&f.root));
    assert!(hidden);
    assert_eq!(r[0].state, None);
    assert_eq!(r[1].state, Some(Idle));
}

#[test]
fn add_updates_and_remove_reload_atomically_without_resolving_links() {
    let mut f = Fixture::new();
    let dir = f.root.path("install");
    let link = f.root.path("link");
    fs::create_dir(&dir).unwrap();
    symlink(&dir, &link).unwrap();
    let file = dir.join(".runner");
    fs::write(
        &file,
        "\u{feff}{\"AgEnTnAmE\":\"one\",\"GITHUBURL\":\"org\"}",
    )
    .unwrap();
    let run = |op: &str| {
        crate::run(
            [
                "runner".into(),
                op.into(),
                format!("{}/", link.display()).into(),
                "--config".into(),
                f.config.clone().into(),
            ]
            .into_iter(),
        )
    };
    assert_eq!(run("add"), std::process::ExitCode::SUCCESS);
    let before = fs::metadata(&f.config).unwrap();
    assert_eq!(before.mode() & 0o777, 0o644);
    let r = f.sampler.sample(&f.root, &f.config, Duration::ZERO, 0).0;
    assert_eq!(r[0].directory, link.to_str().unwrap());
    assert_eq!(r[0].name.as_deref(), Some("one"));
    assert_eq!(r[0].github_url.as_deref(), Some("org"));
    fs::write(&file, r#"{"agentName":"two"}"#).unwrap();
    assert_eq!(run("add"), std::process::ExitCode::SUCCESS);
    assert_ne!(fs::metadata(&f.config).unwrap().ino(), before.ino());
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&f.config).unwrap()).unwrap();
    assert_eq!(saved["runners"].as_array().unwrap().len(), 1);
    let r = f
        .sampler
        .sample(&f.root, &f.config, Duration::from_secs(2), 0)
        .0;
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].name.as_deref(), Some("two"));
    assert_eq!(r[0].github_url, None);
    command(&f.root, &f.config, &["list".into()]).unwrap();
    assert_eq!(run("remove"), std::process::ExitCode::SUCCESS);
    assert!(f.sample(4).is_empty());
}

#[test]
fn damaged_config_is_never_overwritten_and_last_good_data_survives() {
    let mut f = Fixture::new();
    fs::write(&f.config, "{").unwrap();
    assert!(f.sample(0).is_empty());
    fs::write(
        &f.config,
        r#"{"extra":true,"runners":[{"directory":"/a","future":42}]}"#,
    )
    .unwrap();
    assert_eq!(f.sample(2).len(), 1);
    fs::write(&f.config, "broken").unwrap();
    assert_eq!(f.sample(4).len(), 1);
    assert_eq!(f.sample(6).len(), 1);
    assert!(command(&f.root, &f.config, &["remove".into(), "/a".into()]).is_err());
    assert_eq!(fs::read(&f.config).unwrap(), b"broken");
    fs::remove_file(&f.config).unwrap();
    assert!(f.sample(8).is_empty());
}

#[test]
fn registration_rejects_oversized_and_non_regular_metadata() {
    let f = Fixture::new();
    let path = f.root.path(".runner");
    let add = || command(&f.root, &f.config, &["add".into(), f.root.path("").into()]);
    let mut json = br#"{"agentName":"a"}"#.to_vec();
    json.resize(65536, b' ');
    fs::write(&path, &json).unwrap();
    add().unwrap();
    json.push(b' ');
    fs::write(&path, json).unwrap();
    assert!(add().is_err());
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(add().is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn credentials_and_unrelated_cmdlines_are_never_opened() {
    use rustix::fs::inotify::*;
    use std::mem::MaybeUninit;
    let mut f = Fixture::new();
    let dir = f.root.path("install");
    fs::create_dir(&dir).unwrap();
    f.runner(3, 1, dir.to_str().unwrap(), "Runner.Listener");
    f.runner(4, 1, "/other", "other");
    let file = dir.join(".runner");
    let credentials = [dir.join(".credentials"), dir.join(".credentials_rsaparams")];
    for p in &credentials {
        fs::write(p, "{}").unwrap();
    }
    let watch = init(CreateFlags::NONBLOCK).unwrap();
    for p in &credentials {
        add_watch(&watch, p, WatchFlags::OPEN).unwrap();
    }
    add_watch(&watch, f.root.path("proc/4/cmdline"), WatchFlags::OPEN).unwrap();
    fs::write(&file, r#"{"agentName":"x"}"#).unwrap();
    f.scan().unwrap();
    f.sample(0);
    fs::remove_file(&file).unwrap();
    for p in &credentials {
        symlink(p, &file).unwrap();
        f.scan().unwrap();
        assert!(command(&f.root, p, &["list".into()]).is_err());
        fs::remove_file(&file).unwrap();
        fs::hard_link(p, &file).unwrap();
        f.scan().unwrap();
        fs::remove_file(&file).unwrap();
    }
    let mut buffer = [MaybeUninit::uninit(); 1024];
    assert_eq!(
        Reader::new(watch, &mut buffer).next().unwrap_err(),
        rustix::io::Errno::WOULDBLOCK
    );
}

#[cfg(target_os = "linux")]
#[test]
fn real_proc_identifies_a_running_worker() {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let path = bin.join("Runner.Worker");
    // Unlike some versions of cat, a shell runs under any name.
    fs::copy("/bin/sh", &path).unwrap();
    let mut child = Command::new(path)
        .args(["-c", "echo x; read -r _"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // Wait for exec to finish publishing the new comm and cmdline.
    child.stdout.as_mut().unwrap().read_exact(&mut [0]).unwrap();
    let result = Table::read(&Root::default());
    let pid = child.id();
    // Closing its input ends the shell.
    child.wait().unwrap();
    assert_eq!(
        result.unwrap().workers[dir.path().to_str().unwrap()].pid,
        pid
    );
}

#[test]
fn reload_detects_each_of_mtime_inode_and_length() {
    use std::time::UNIX_EPOCH;
    let mut f = Fixture::new();
    let write = |path: &Path, name: &str, seconds| {
        fs::write(
            path,
            format!(r#"{{"runners":[{{"directory":"/{name}"}}]}}"#),
        )
        .unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    };
    write(&f.config, "a", 1);
    assert_eq!(f.sample(0)[0].directory, "/a");
    write(&f.config, "b", 2);
    assert_eq!(f.sample(2)[0].directory, "/b");
    write(&f.config, "cc", 2);
    assert_eq!(f.sample(4)[0].directory, "/cc");
    let other = f.root.path("other");
    write(&other, "dd", 2);
    fs::rename(other, &f.config).unwrap();
    assert_eq!(f.sample(6)[0].directory, "/dd");
}

#[test]
fn scan_reports_proc_and_config_failures() {
    let f = Fixture::new();
    fs::remove_dir_all(f.root.path("proc")).unwrap();
    assert!(f.scan().is_err());
    fs::create_dir(f.root.path("proc")).unwrap();
    fs::create_dir(&f.config).unwrap();
    assert!(f.scan().is_err());
}

#[test]
fn live_child_waited_between_samples_contributes_only_its_final_delta() {
    let mut f = Fixture::new();
    f.worker([hz(), 0, 0, 0]);
    f.process(4, 3, "compiler", 8, [3 * hz(), hz(), 0, 0]);
    f.job(0);
    f.remove(4);
    f.worker([hz(), 0, 4 * hz(), hz()]);
    assert_eq!(f.job(2).cpu, Some(0.5));
}
