use super::*;
use std::{fs, path::Path};
use tempfile::TempDir;

const FILES: [(&str, &str, &str); 6] = [
    (
        "proc/stat",
        "cpu  0 0 0 0 0 0 0 0 0 0\ncpu0 0\n",
        "cpu  50 0 0 50 0 0 0 0 0 0\ncpu0 0\n",
    ),
    (
        "proc/meminfo",
        "MemTotal: 10 kB\nMemAvailable: 4 kB\n",
        "MemTotal: 10 kB\nMemAvailable: 5 kB\n",
    ),
    ("proc/loadavg", "1 2 3 1/1 1\n", "1 2 3 1/1 1\n"),
    (
        "proc/net/dev",
        "eth0: 0 0 0 0 0 0 0 0 0 0\n",
        "eth0: 20 0 0 0 0 0 0 0 40 0\n",
    ),
    (
        "proc/diskstats",
        "8 0 sda 0 0 0 0 0 0 0 0\n",
        "8 0 sda 0 0 2 0 0 0 4 0\n",
    ),
    (
        "proc/self/mountinfo",
        "1 1 8:1 / /nonexistent-mount rw - ext4 /dev/sda1 rw\n",
        "",
    ),
];

fn write(root: &Path, second: bool) {
    for (path, before, after) in FILES {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, if second { after } else { before }).unwrap();
    }
}

fn setup() -> (TempDir, HostSampler) {
    let directory = tempfile::tempdir().unwrap();
    for path in ["sys/class/net/eth0", "sys/block/sda"] {
        fs::create_dir_all(directory.path().join(path)).unwrap();
    }
    write(directory.path(), false);
    let sampler = HostSampler::new(Root::new(directory.path()));
    (directory, sampler)
}

const START: Duration = Duration::from_secs(100);

#[test]
fn rates_need_two_samples_and_the_rest_does_not() {
    let (directory, mut sampler) = setup();
    let first = sampler.sample(START);
    assert_eq!(first.cpu, None);
    assert_eq!(first.network, None);
    assert_eq!(first.disk_io, None);
    assert_eq!(first.memory.unwrap().used, 6 * 1024);
    assert_eq!(first.load.unwrap().fifteen, 3.0);
    assert_eq!(first.disks.unwrap()[0].mount, "/nonexistent-mount");

    write(directory.path(), true);
    let second = sampler.sample(START + crate::SAMPLE_INTERVAL);
    assert_eq!(second.cpu.unwrap().busy, 0.5);
    assert_eq!(
        second.network,
        Some(Network {
            received: 10,
            sent: 20
        })
    );
    assert_eq!(
        second.disk_io,
        Some(DiskIo {
            read: 512,
            written: 1024
        })
    );
}

#[test]
fn each_source_fails_alone() {
    for (broken, _, _) in FILES {
        for content in [None, Some("\u{0}garbage : \n\n x y z")] {
            let (directory, mut sampler) = setup();
            let path = directory.path().join(broken);
            match content {
                Some(content) => fs::write(&path, content).unwrap(),
                None => fs::remove_file(&path).unwrap(),
            }
            sampler.sample(START);
            write(directory.path(), true);
            match content {
                Some(content) => fs::write(&path, content).unwrap(),
                None => fs::remove_file(&path).unwrap(),
            }
            let sample = sampler.sample(START + crate::SAMPLE_INTERVAL * 20);
            let known = [
                ("proc/stat", sample.cpu.is_some()),
                ("proc/meminfo", sample.memory.is_some()),
                ("proc/loadavg", sample.load.is_some()),
                ("proc/net/dev", sample.network.is_some()),
                ("proc/diskstats", sample.disk_io.is_some()),
            ];
            for (source, known) in known {
                assert_eq!(known, source != broken, "{source} without {broken}");
            }
            let expected = broken == "proc/self/mountinfo" && content.is_none();
            assert_eq!(sample.disks.is_none(), expected, "disks without {broken}");
        }
    }
}

#[test]
fn nothing_at_all_is_survivable() {
    let mut sampler = HostSampler::new(Root::new("/nonexistent"));
    for second in 0..3 {
        assert_eq!(
            sampler.sample(Duration::from_secs(second)),
            HostSample {
                containers: Some(pr_monitor_protocol::Containers::Failed),
                ..HostSample::default()
            }
        );
    }
}
