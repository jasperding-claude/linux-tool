use super::*;
use tempfile::TempDir;

fn setup() -> (TempDir, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.json");
    (directory, path)
}

fn sample() -> Config {
    let mut config = Config {
        only_mine: true,
        ..Config::default()
    };
    config.notifications.ci_started = false;
    config.add_repo(RepoId::new("octo", "hello"));
    config.add_repo(RepoId::new("octo", "world"));
    config
}

fn files(directory: &TempDir) -> usize {
    fs::read_dir(directory.path()).unwrap().count()
}

#[test]
fn defaults_apply_without_a_file() {
    let (_directory, path) = setup();
    let (_, config, problem) = ConfigStore::open(path);
    assert_eq!(problem, None);
    assert!(config.repos.is_empty());
    assert!(!config.only_mine);
    for kind in [
        NotificationKind::NewPr,
        NotificationKind::CiStarted,
        NotificationKind::NeedsAttention,
        NotificationKind::CiFailed,
        NotificationKind::CiPassed,
    ] {
        assert!(config.notifications.allows(kind));
    }
}

#[test]
fn settings_survive_a_restart() {
    let (directory, _) = setup();
    let path = directory.path().join("not/yet/there/config.json");
    let (store, _, _) = ConfigStore::open(&path);
    store.save(&Config::default()).unwrap();
    store.save(&sample()).unwrap();
    let (_, config, problem) = ConfigStore::open(&path);
    assert_eq!(problem, None);
    assert_eq!(config, sample());
    assert!(!config.notifications.allows(NotificationKind::CiStarted));
    assert_eq!(
        fs::read_dir(path.parent().unwrap()).unwrap().count(),
        1,
        "no temporary files remain"
    );
}

#[test]
fn file_holds_only_known_fields() {
    let (_directory, path) = setup();
    ConfigStore::open(&path).0.save(&sample()).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "version": 1,
            "auto_add": {"enabled": true, "login": null, "created_after": null},
            "repos": [{"owner": "octo", "name": "hello"}, {"owner": "octo", "name": "world"}],
            "alerts": {"disk_full": true, "disk_percent": 90, "memory_low": true, "runner_stopped": true, "offline": true},
            "only_mine": true,
            "notifications": {"new_pr": true, "ci_started": false, "needs_attention": true,
                "ci_failed": true, "ci_passed": true, "action_failed": true, "action_passed": false},
        }),
        "in particular, there is no place for a token"
    );
}

#[test]
fn missing_fields_get_defaults() {
    let (_directory, path) = setup();
    fs::write(
        &path,
        r#"{"version": 1, "notifications": {"new_pr": false}}"#,
    )
    .unwrap();
    let (_, config, problem) = ConfigStore::open(&path);
    assert_eq!(problem, None);
    assert!(!config.notifications.new_pr);
    assert!(config.notifications.ci_failed);
    assert!(config.notifications.action_failed);
    assert!(!config.notifications.action_passed);
}

#[test]
fn damaged_file_is_backed_up_and_replaced() {
    for content in [
        "",
        "{\"version\": 1, \"repos\"",
        "[]",
        "{}",
        r#"{"version": 0}"#,
        r#"{"version": "1"}"#,
        r#"{"version": 1, "only_mine": "yes"}"#,
        r#"{"version": 1, "repos": [{"owner": "../x", "name": "y"}]}"#,
    ] {
        let (_directory, path) = setup();
        fs::write(&path, content).unwrap();
        let (store, config, problem) = ConfigStore::open(&path);
        assert_eq!(config, Config::default(), "{content}");
        let Some(ConfigProblem::Damaged { backup }) = problem else {
            panic!("{content}: {problem:?}");
        };
        assert_eq!(fs::read_to_string(backup).unwrap(), content);
        store.save(&sample()).unwrap();
        assert_eq!(ConfigStore::open(&path).1, sample());
    }
}

#[test]
fn earlier_backups_are_kept() {
    let (directory, path) = setup();
    for content in ["first", "second"] {
        fs::write(&path, content).unwrap();
        ConfigStore::open(&path);
    }
    let mut contents: Vec<_> = fs::read_dir(directory.path())
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    contents.sort();
    assert_eq!(contents, ["first", "second"]);
}

#[test]
fn newer_file_is_never_touched() {
    let (directory, path) = setup();
    let content = r#"{"version": 2, "repos": "a new format"}"#;
    fs::write(&path, content).unwrap();
    let (store, config, problem) = ConfigStore::open(&path);
    assert_eq!(config, Config::default());
    assert_eq!(problem, Some(ConfigProblem::NewerVersion));
    assert!(matches!(
        store.save(&sample()),
        Err(ConfigSaveError::Protected)
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), content);
    assert_eq!(files(&directory), 1);
}

#[test]
fn unreadable_file_is_never_touched() {
    let (_directory, path) = setup();
    // Reading a directory fails for every user, including root.
    fs::create_dir(&path).unwrap();
    let (store, _, problem) = ConfigStore::open(&path);
    assert_eq!(problem, Some(ConfigProblem::Unreadable));
    assert!(matches!(
        store.save(&sample()),
        Err(ConfigSaveError::Protected)
    ));
    assert!(path.is_dir());
}

#[test]
fn failed_save_leaves_nothing_behind() {
    let (directory, path) = setup();
    let (store, _, _) = ConfigStore::open(&path);
    // A directory in the way makes the final rename fail.
    fs::create_dir(&path).unwrap();
    assert!(matches!(store.save(&sample()), Err(ConfigSaveError::Io(_))));
    assert_eq!(files(&directory), 1);
}

#[test]
fn repositories_are_unique_regardless_of_case() {
    let mut config = sample();
    assert!(!config.add_repo(RepoId::new("OCTO", "Hello")));
    assert_eq!(config.repos.len(), 2);
    assert!(config.remove_repo(&RepoId::new("Octo", "HELLO")));
    assert!(!config.remove_repo(&RepoId::new("octo", "hello")));
    assert_eq!(config.repos, [RepoId::new("octo", "world")]);

    let (_directory, path) = setup();
    fs::write(
        &path,
        r#"{"version": 1, "repos": [{"owner": "a", "name": "b"}, {"owner": "A", "name": "B"}]}"#,
    )
    .unwrap();
    assert_eq!(ConfigStore::open(&path).1.repos, [RepoId::new("a", "b")]);
}

#[test]
fn saved_machines_cannot_bypass_target_identity_or_count_checks() {
    let valid = Machine {
        id: "1".into(),
        name: "ci".into(),
        target: "runner@ci".into(),
    };
    let invalid = Machine {
        target: "-oProxyCommand=bad".into(),
        ..valid.clone()
    };
    let too_many = (0..=MAX_MACHINES)
        .map(|i| Machine {
            id: i.to_string(),
            ..valid.clone()
        })
        .collect();
    for list in [vec![invalid], vec![valid.clone(), valid], too_many] {
        let (_dir, path) = setup();
        fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({"version":1,"machines":list})).unwrap(),
        )
        .unwrap();
        let (_, config, problem) = ConfigStore::open(&path);
        assert!(matches!(problem, Some(ConfigProblem::Damaged { .. })));
        assert!(config.machines.is_empty());
    }
}

#[test]
fn settings_from_before_alerts_get_defaults_and_thresholds_are_limited() {
    for (alerts, percent) in [
        ("", 90),
        (r#", "alerts": {"disk_percent": 10}"#, 50),
        (r#", "alerts": {"disk_percent": 100}"#, 99),
    ] {
        let (_directory, path) = setup();
        fs::write(&path, format!(r#"{{"version": 1, "repos": []{alerts}}}"#)).unwrap();
        let (_, config, problem) = ConfigStore::open(&path);
        assert_eq!(problem, None);
        let expected = AlertSettings {
            disk_percent: percent,
            ..AlertSettings::default()
        };
        assert_eq!(config.alerts, expected);
        assert!(expected.disk_full && expected.memory_low);
        assert!(expected.runner_stopped && expected.offline);
    }
}

#[test]
fn old_config_enables_discovery_without_changing_other_settings() {
    let (_directory, path) = setup();
    fs::write(
        &path,
        r#"{"version":1,"only_mine":true,"notifications":{"ci_started":false},
        "repos":[{"owner":"octo","name":"hello"},{"owner":"octo","name":"world"}]}"#,
    )
    .unwrap();
    let (_, config, problem) = ConfigStore::open(path);
    assert_eq!(problem, None);
    assert!(config.auto_add.enabled);
    assert_eq!(config.auto_add.login, None);
    assert_eq!(config.auto_add.created_after, None);
    assert_eq!(config, sample());
}
