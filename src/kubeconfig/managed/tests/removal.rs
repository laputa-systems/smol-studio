use super::super::removal::remove;
use super::*;

const ORIGINAL: &str = "# retain host settings\ncurrent-context: prod\ncontexts:\n- name: prod\n  context: {cluster: production, user: external}\nusers:\n- name: external\n  user: {exec: {command: never-run}} # keep plugin\n";

fn multi(f: &mut Fixture, second: &str) -> PathBuf {
    let path = f.path.with_file_name("second");
    fs::write(&path, second).unwrap();
    f.sources = Sources::from_environment(
        Some(&std::env::join_paths([&f.path, &path]).unwrap()),
        f.path.clone(),
        f._dir.path().into(),
    )
    .unwrap();
    path
}

#[test]
fn cleanup_removes_all_owned_copies_without_switching_to_another_context() {
    let mut f = Fixture::new(Some(ORIGINAL));
    f.apply(&credentials(), true);
    let original = fs::read_to_string(&f.path).unwrap();
    let second = multi(&mut f, &original);
    let after = remove(&f.sources, &f.identity, &AtomicBool::new(false))
        .unwrap()
        .unwrap();
    assert_eq!(after.current, "smol-dev");
    assert!(after.selection("smol-dev").is_none());
    assert_eq!(after.contexts.len(), 1);
    assert_eq!(after.contexts[0].name, "prod");
    for path in [&f.path, &second] {
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains("# keep plugin") && text.contains("# retain host settings"));
        let (_, value) = yaml::parse(&text).unwrap();
        assert!(
            value.as_mapping().unwrap()["clusters"]
                .as_sequence()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            value.as_mapping().unwrap()["users"]
                .as_sequence()
                .unwrap()
                .len(),
            1
        );
    }
    assert!(
        remove(&f.sources, &f.identity, &AtomicBool::new(false))
            .unwrap()
            .is_none()
    );
}

#[test]
fn cleanup_keeps_parents_referenced_by_an_unmanaged_context_and_shared_alias_values() {
    let f = Fixture::new(Some(ORIGINAL));
    f.apply(&credentials(), true);
    let (file, _) = yaml::parse(&fs::read_to_string(&f.path).unwrap()).unwrap();
    file.document().unwrap().get("contexts").unwrap().as_sequence().unwrap().push(from_json(json!({"name":"custom","context":{"cluster":"smol-dev","user":"smol-dev","namespace":"development"}})).unwrap());
    let text = format!(
        "{}\nx-backup: *saved # preserve the old values\n",
        file.to_string()
            .replacen("contexts:", "contexts: &saved", 1)
    );
    fs::write(&f.path, &text).unwrap();
    remove(&f.sources, &f.identity, &AtomicBool::new(false)).unwrap();
    let output = fs::read_to_string(&f.path).unwrap();
    let (_, value) = yaml::parse(&output).unwrap();
    let map = value.as_mapping().unwrap();
    assert_eq!(map["clusters"].as_sequence().unwrap().len(), 1);
    assert_eq!(map["users"].as_sequence().unwrap().len(), 2);
    assert_eq!(map["contexts"].as_sequence().unwrap().len(), 2);
    assert_eq!(map["x-backup"].as_sequence().unwrap().len(), 3);
    assert!(output.contains("# preserve the old values"));
}

#[test]
fn cleanup_does_not_expose_a_different_shadowed_active_context() {
    let mut f = Fixture::new(Some(ORIGINAL));
    f.apply(&credentials(), true);
    let original = fs::read(&f.path).unwrap();
    let shadow = "contexts:\n- name: smol-dev\n  context: {cluster: production}\n";
    let second = multi(&mut f, shadow);
    assert!(
        remove(&f.sources, &f.identity, &AtomicBool::new(false))
            .unwrap_err()
            .contains("shadows")
    );
    assert_eq!(fs::read(&f.path).unwrap(), original);
    assert_eq!(fs::read_to_string(&second).unwrap(), shadow);
    // Once another context is explicitly selected, cleanup does not change it.
    let snapshot = f.sources.load().unwrap();
    f.sources
        .select(&snapshot.selection("prod").unwrap())
        .unwrap();
    let after = remove(&f.sources, &f.identity, &AtomicBool::new(false))
        .unwrap()
        .unwrap();
    assert_eq!(after.current, "prod");
    assert_eq!(
        after
            .contexts
            .iter()
            .find(|c| c.name == "smol-dev")
            .unwrap()
            .cluster,
        "production"
    );
}

#[test]
fn cancelled_or_locked_cleanup_preserves_all_host_files() {
    let mut f = Fixture::new(Some(ORIGINAL));
    f.apply(&credentials(), true);
    let original = fs::read_to_string(&f.path).unwrap();
    let second = multi(&mut f, &original);
    assert!(remove(&f.sources, &f.identity, &AtomicBool::new(true)).is_err());
    let lock = second.with_file_name("second.lock");
    fs::write(&lock, b"other writer").unwrap();
    assert!(remove(&f.sources, &f.identity, &AtomicBool::new(false)).is_err());
    for path in [&f.path, &second] {
        assert_eq!(fs::read_to_string(path).unwrap(), original);
    }
    assert_eq!(fs::read(lock).unwrap(), b"other writer");
}

#[cfg(unix)]
#[test]
fn read_only_later_config_fails_before_publishing_any_cleanup() {
    use std::os::unix::fs::PermissionsExt;
    let mut f = Fixture::new(Some(ORIGINAL));
    f.apply(&credentials(), true);
    let original = fs::read_to_string(&f.path).unwrap();
    let second = multi(&mut f, &original);
    fs::set_permissions(&second, fs::Permissions::from_mode(0o400)).unwrap();
    assert!(remove(&f.sources, &f.identity, &AtomicBool::new(false)).is_err());
    for path in [&f.path, &second] {
        assert_eq!(fs::read_to_string(path).unwrap(), original);
    }
}

#[cfg(unix)]
#[test]
fn cleanup_handles_directory_aliases_and_distinct_hard_links() {
    for directory_alias in [true, false] {
        let mut f = Fixture::new(Some(ORIGINAL));
        f.apply(&credentials(), true);
        let second = if directory_alias {
            let alias = f._dir.path().join("alias");
            std::os::unix::fs::symlink(f.path.parent().unwrap(), &alias).unwrap();
            alias.join(f.path.file_name().unwrap())
        } else {
            let path = f.path.with_file_name("hard-link");
            fs::hard_link(&f.path, &path).unwrap();
            path
        };
        f.sources = Sources::from_environment(
            Some(&std::env::join_paths([&f.path, &second]).unwrap()),
            f.path.clone(),
            f._dir.path().into(),
        )
        .unwrap();
        let after = remove(&f.sources, &f.identity, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        assert!(after.selection("smol-dev").is_none());
        assert_eq!(after.current, "smol-dev");
        assert_eq!(fs::read(&f.path).unwrap(), fs::read(&second).unwrap());
        assert!(
            remove(&f.sources, &f.identity, &AtomicBool::new(false))
                .unwrap()
                .is_none()
        );
    }
}
