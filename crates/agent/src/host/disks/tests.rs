use super::*;
use std::fs;
use tempfile::TempDir;

fn mounts(lines: &[&str]) -> Vec<String> {
    local_mounts(lines.join("\n").as_bytes())
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn only_local_file_systems_are_listed() {
    assert_eq!(
        mounts(&[
            "22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw",
            "23 22 0:21 / /proc rw - proc proc rw",
            "24 22 0:22 / /run rw,nosuid shared:5 master:2 - tmpfs tmpfs rw",
            "25 22 8:17 / /data rw - xfs /dev/mapper/data rw",
            "26 22 0:40 / /nfs rw - nfs4 server:/export rw",
            "27 22 0:41 / /share rw - cifs //server/share rw",
            "28 22 8:33 / /ntfs rw - fuseblk /dev/sdc1 rw",
            "29 22 0:42 / /sshfs rw - fuse.sshfs host:/ rw",
            "30 22 7:3 / /snap/core/1 ro - squashfs /dev/loop3 ro",
            "31 22 0:50 / /var/lib/docker/overlay2/x/merged rw - overlay overlay rw",
            "32 22 0:5 / /dev rw - devtmpfs /dev/fake rw",
        ]),
        ["/", "/data"]
    );
}

#[test]
fn each_file_system_is_listed_once_at_its_main_mount() {
    let lines = [
        "22 1 8:1 /home /srv rw - ext4 /dev/sda1 rw",
        "23 1 8:1 / /mnt/long rw - ext4 /dev/sda1 rw",
        "24 1 8:1 /var/x /a rw - ext4 /dev/sda1 rw",
        "25 1 8:1 / /mnt/longer rw - ext4 /dev/sda1 rw",
    ];
    assert_eq!(mounts(&lines), ["/mnt/long"], "whole beats partial");
    let reversed: Vec<_> = lines.into_iter().rev().collect();
    assert_eq!(mounts(&reversed), ["/mnt/long"], "in any order");
}

#[test]
fn volumes_that_share_space_are_listed_once() {
    assert_eq!(
        mounts(&[
            "22 1 0:30 /@ / rw - btrfs /dev/sda2 rw,subvol=/@",
            "23 1 0:31 /@home /home rw - btrfs /dev/sda2 rw,subvol=/@home",
            "24 1 0:40 / /tank rw - zfs tank rw",
            "25 1 0:41 / /tank/ci/work rw - zfs tank/ci/work rw",
            "26 1 0:42 / /fast rw - zfs fast/data rw",
        ]),
        ["/", "/fast", "/tank"]
    );
}

#[test]
fn covered_mounts_are_left_out() {
    assert_eq!(
        mounts(&[
            "22 1 8:1 / /data rw - ext4 /dev/sda1 rw",
            "23 1 8:2 / /data rw - ext4 /dev/sda2 rw",
            "24 1 8:3 / /hidden rw - ext4 /dev/sda3 rw",
            "25 1 0:30 / /hidden rw - tmpfs tmpfs rw",
        ]),
        ["/data"]
    );
}

#[test]
fn special_characters_and_broken_lines() {
    assert_eq!(
        mounts(&[
            r"22 1 8:1 / /my\040disk\134040 rw - ext4 /dev/sda1 rw",
            "",
            "23 1 8:2",
            "24 1 8:2 / /no-separator rw ext4 /dev/sda2 rw",
            r"25 1 8:3 / /odd\9 rw - ext4 /dev/sda3 rw",
            r"26 1 8:4 / /end\ rw - ext4 /dev/sda4 rw",
        ]),
        [r"/end\", r"/my disk\040", r"/odd\9"]
    );
}

/// Records questions and answers only when told to.
#[derive(Default)]
struct FakeProbe {
    started: Vec<PathBuf>,
    answers: Vec<(PathBuf, Option<DiskSpace>)>,
}

impl Probe for FakeProbe {
    fn start(&mut self, mount: &Path) {
        self.started.push(mount.to_owned());
    }
    fn finished(&mut self) -> Vec<(PathBuf, Option<DiskSpace>)> {
        std::mem::take(&mut self.answers)
    }
}

struct Setup {
    directory: TempDir,
    disks: Disks<FakeProbe>,
}

impl Setup {
    fn new(paths: &[&str]) -> Self {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir_all(directory.path().join("proc/self")).unwrap();
        let setup = Self {
            directory,
            disks: Disks::new(FakeProbe::default()),
        };
        setup.mount(paths);
        setup
    }

    fn mount(&self, paths: &[&str]) {
        let lines: String = paths
            .iter()
            .enumerate()
            .map(|(index, path)| format!("1 1 8:{index} / {path} rw - ext4 /dev/sda rw\n"))
            .collect();
        fs::write(self.directory.path().join("proc/self/mountinfo"), lines).unwrap();
    }

    fn answer(&mut self, mount: &str, used: Option<u64>) {
        let space = used.map(|used| DiskSpace { used, available: 1 });
        self.disks.probe.answers.push((mount.into(), space));
    }

    /// Used bytes by mount.
    fn sample(&mut self, seconds: u64) -> Vec<(String, Option<u64>)> {
        self.disks
            .sample(
                Duration::from_secs(seconds),
                &Root::new(self.directory.path()),
            )
            .unwrap()
            .into_iter()
            .map(|disk| (disk.mount, disk.space.map(|space| space.used)))
            .collect()
    }
}

fn used(values: &[(&str, Option<u64>)]) -> Vec<(String, Option<u64>)> {
    values
        .iter()
        .map(|(mount, used)| ((*mount).to_owned(), *used))
        .collect()
}

#[test]
fn space_is_refreshed_every_thirty_seconds() {
    let mut setup = Setup::new(&["/"]);
    assert_eq!(setup.sample(0), used(&[("/", None)]));
    setup.answer("/", Some(5));
    for second in [2, 4, 28] {
        assert_eq!(setup.sample(second), used(&[("/", Some(5))]));
    }
    assert_eq!(setup.disks.probe.started.len(), 1);
    assert_eq!(
        setup.sample(30),
        used(&[("/", Some(5))]),
        "until the answer"
    );
    assert_eq!(setup.disks.probe.started.len(), 2);
    setup.answer("/", Some(6));
    assert_eq!(setup.sample(32), used(&[("/", Some(6))]));
}

#[test]
fn a_stuck_file_system_becomes_unknown_and_is_not_asked_again() {
    let mut setup = Setup::new(&["/", "/bad"]);
    setup.sample(0);
    setup.answer("/", Some(1));
    setup.answer("/bad", Some(2));
    setup.sample(2);
    setup.sample(30);
    setup.answer("/", Some(3));
    assert_eq!(setup.sample(34), used(&[("/", Some(3)), ("/bad", Some(2))]));
    assert_eq!(setup.sample(35), used(&[("/", Some(3)), ("/bad", None)]));

    // Not even after the mount went away for a while.
    setup.mount(&["/"]);
    setup.sample(60);
    setup.answer("/", Some(4));
    setup.mount(&["/", "/bad"]);
    setup.sample(90);
    let asked = |setup: &Setup| {
        let started = &setup.disks.probe.started;
        started.iter().filter(|path| **path == *"/bad").count()
    };
    assert_eq!(asked(&setup), 2);

    setup.answer("/bad", Some(9));
    assert_eq!(setup.sample(92)[1], ("/bad".into(), Some(9)));
    setup.sample(120);
    assert_eq!(asked(&setup), 3);
}

#[test]
fn a_failing_file_system_is_unknown() {
    let mut setup = Setup::new(&["/"]);
    setup.sample(0);
    setup.answer("/", Some(5));
    setup.sample(30);
    setup.answer("/", None);
    assert_eq!(setup.sample(32), used(&[("/", None)]));
}

#[test]
fn mounts_come_and_go() {
    let mut setup = Setup::new(&["/", "/usb"]);
    setup.sample(0);
    setup.answer("/usb", Some(5));
    setup.mount(&["/"]);
    assert_eq!(setup.sample(2), used(&[("/", None), ("/usb", Some(5))]));
    assert_eq!(setup.sample(30), used(&[("/", None)]));

    fs::remove_file(setup.directory.path().join("proc/self/mountinfo")).unwrap();
    let root = Root::new(setup.directory.path());
    assert_eq!(setup.disks.sample(Duration::from_secs(60), &root), None);
}

#[test]
fn real_file_systems_answer() {
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("missing");
    let mut probe = ThreadProbe::default();
    probe.start(directory.path());
    probe.start(&missing);
    let mut answers: Vec<_> = (0..2)
        .map(|_| {
            probe
                .receiver
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
        })
        .collect();
    answers.sort_by_key(|(path, _)| path.as_os_str().len());
    assert!(answers[0].1.is_some_and(|space| space.used > 0));
    assert_eq!(answers[1], (missing, None));
}
