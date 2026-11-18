use super::*;
use std::fs;

fn config(current: &str) -> String {
    format!(
        "# keep header\napiVersion: v1\nkind: Config\ncurrent-context: {current} # keep selection comment\ncontexts:\n- name: old\n  context: {{cluster: first, user: account}}\n- name: new\n  context: {{cluster: second, namespace: development}}\nusers:\n- name: account\n  user:\n    token: fixture-not-a-real-secret\n    exec:\n      command: must-never-execute-this\nclusters:\n- name: first\n  cluster: {{certificate-authority: relative/ca.pem, server: 'https://cluster.invalid'}}\nx-extension: {{arbitrary: [1, true, 'false']}}\n"
    )
}
fn sources(dir: &std::path::Path, paths: &[&str]) -> Sources {
    Sources::from_environment(
        Some(&std::env::join_paths(paths).unwrap()),
        dir.join("default"),
        dir.into(),
    )
    .unwrap()
}
#[test]
fn switches_only_current_context_and_preserves_comments_and_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config");
    let original = config("old");
    fs::write(&path, &original).unwrap();
    let sources = sources(dir.path(), &["config"]);
    let snapshot = sources.load().unwrap();
    let after = sources.select(&snapshot.selection("new").unwrap()).unwrap();
    assert_eq!(after.current, "new");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        original.replace("current-context: old", "current-context: \"new\"")
    );
    assert!(!dir.path().join("config.lock").exists());
}
#[test]
fn precedence_and_destination_match_client_go() {
    let dir = tempfile::tempdir().unwrap();
    let a = "# preferences\ncontexts:\n- name: new\n  context: {cluster: preferred}\n";
    let b = config("old");
    fs::write(dir.path().join("a"), a).unwrap();
    fs::write(dir.path().join("b"), &b).unwrap();
    let sources = sources(dir.path(), &["missing", "a", "b", "a", ""]);
    assert_eq!(sources.paths.len(), 3);
    let snapshot = sources.load().unwrap();
    assert_eq!(snapshot.current, "old");
    assert_eq!(
        snapshot
            .contexts
            .iter()
            .find(|c| c.name == "new")
            .unwrap()
            .cluster,
        "preferred"
    );
    let after = sources.select(&snapshot.selection("new").unwrap()).unwrap();
    assert_eq!(after.current, "new");
    assert_eq!(fs::read_to_string(dir.path().join("b")).unwrap(), b);
    assert!(!dir.path().join("missing").exists());
}
#[test]
fn external_changes_and_existing_locks_preserve_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config");
    fs::write(&path, config("old")).unwrap();
    let sources = sources(dir.path(), &["config"]);
    let selection = sources.load().unwrap().selection("new").unwrap();
    fs::write(&path, config("new")).unwrap();
    assert!(sources.select(&selection).unwrap_err().contains("changed"));
    fs::write(&path, config("old")).unwrap();
    fs::write(dir.path().join("config.lock"), "owned by other writer").unwrap();
    assert!(sources.select(&selection).unwrap_err().contains("locked"));
    assert_eq!(fs::read_to_string(&path).unwrap(), config("old"));
    assert_eq!(
        fs::read_to_string(dir.path().join("config.lock")).unwrap(),
        "owned by other writer"
    );
}
#[test]
fn yaml_aliases_tags_merges_flow_and_crlf_preserve_other_values() {
    for text in [
        "current-context: &ctx old # keep\nx-other: *ctx\ncontexts: []\n",
        "x-base: &base old\ncurrent-context: *base # keep\nx-other: *base\n",
        "current-context: !!str &ctx old\nx-other: *ctx\n",
        "x-base: &base old\ncurrent-context: &ctx *base\nx-other: *ctx\n",
        "current-context: &ctx old\nx-other: [*ctx, {key: *ctx}]\nx-redefined: &ctx later\nx-later: *ctx\n",
        "x-defaults: &defaults {current-context: old}\n<<: *defaults\ncontexts: []\n",
        "current-context: |-\n  old\ncontexts: []\n",
        "{\"current-context\":\"old\",\"contexts\":[],\"extensions\":{\"quoted\":\"*ctx\"}}\n",
        "# header\r\ncurrent-context: old # keep\r\ncontexts: []\r\n",
    ] {
        let updated = yaml::select(text, "new").unwrap_or_else(|e| panic!("{e}: {text:?}"));
        let (_, value) = yaml::parse(&updated).unwrap();
        assert_eq!(
            yaml::string(value.as_mapping().unwrap().get("current-context")).unwrap(),
            "new"
        );
        if text.contains("# keep") {
            assert!(updated.contains("# keep"));
        }
        if text.contains("\r\n") {
            assert!(!updated.replace("\r\n", "").contains('\n'));
        }
    }
}
#[test]
fn rejects_invalid_documents_without_exposing_config_contents() {
    for text in [
        "[not a mapping]",
        "current-context: old\ncurrent-context: new\n",
        "current-context: *missing\n",
        "x: &x [*x]\n",
        "a: first\n---\na: second\n",
        "private-secret: [broken",
    ] {
        let error = match yaml::parse(text) {
            Err(error) => error,
            Ok(_) => panic!("accepted {text:?}"),
        };
        assert!(!error.contains("private-secret"));
    }
}

#[test]
fn no_op_does_not_require_a_write_and_empty_first_file_accepts_selection() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a"), "# empty file\n").unwrap();
    fs::write(dir.path().join("b"), config("old")).unwrap();
    let sources = sources(dir.path(), &["a", "b"]);
    let snapshot = sources.load().unwrap();
    fs::write(dir.path().join("b.lock"), "held").unwrap();
    assert_eq!(
        sources.select(&snapshot.selection("old").unwrap()).unwrap(),
        snapshot
    );
    fs::remove_file(dir.path().join("b.lock")).unwrap();
    assert_eq!(
        sources
            .select(&snapshot.selection("new").unwrap())
            .unwrap()
            .current,
        "new"
    );
    assert!(
        fs::read_to_string(dir.path().join("a"))
            .unwrap()
            .contains("# empty file")
    );
}

#[test]
fn nested_aliases_are_bounded_and_context_names_are_quoted_safely() {
    let mut text = "a: &a [one, two]\n".to_owned();
    for i in 0..20 {
        let previous = if i == 0 {
            "a".into()
        } else {
            format!("a{}", i - 1)
        };
        text += &format!("a{i}: &a{i} [*{previous}, *{previous}, *{previous}]\n");
    }
    assert!(yaml::parse(&text).is_err());
    let repeated = format!(
        "large: &large {}\naliases: [{}]\n",
        "a".repeat(500_000),
        ["*large"; 12].join(", ")
    );
    assert!(yaml::parse(&repeated).is_err());
    for name in [
        "false",
        "on",
        "42",
        "a: b",
        "*anchor",
        "quoted\"name",
        "☁ development",
    ] {
        let result = yaml::select("current-context: old\n", name).unwrap();
        let (_, value) = yaml::parse(&result).unwrap();
        assert_eq!(
            yaml::string(value.as_mapping().unwrap().get("current-context")).unwrap(),
            name
        );
    }
}

#[test]
#[ignore = "requires SMOL_TEST_KUBECTL pointing to an official kubectl binary; only disposable fixtures are used"]
fn compare_owned_configs_with_kubectl() {
    use std::process::Command;
    let binary = std::env::var_os("SMOL_TEST_KUBECTL").expect("set the oracle binary path");
    let fixtures = [
        ("# first file\n".to_owned(), config("old")),
        ("contexts:\n- name: new\n  context: {cluster: preferred}\n".to_owned(), config("old")),
        (config("&selected old") + "x-alias: *selected\n", config("new")),
        (config("old").replace('\n', "\r\n"), "".into()),
        ("{\"apiVersion\":\"v1\",\"kind\":\"Config\",\"current-context\":\"old\",\"contexts\":[{\"name\":\"new\",\"context\":{\"cluster\":\"cluster\"}},{\"name\":\"old\",\"context\":{}}]}".into(), "".into()),
    ];
    for (a, b) in fixtures {
        let dir = tempfile::tempdir().unwrap();
        for (name, contents) in [("a", &a), ("b", &b)] {
            fs::write(dir.path().join(name), contents).unwrap();
        }
        let source = sources(dir.path(), &["missing", "a", "b"]);
        let env = std::env::join_paths(&source.paths).unwrap();
        let view = || {
            let output = Command::new(&binary)
                .args(["config", "view", "--raw", "-o", "json"])
                .env("KUBECONFIG", &env)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "kubectl rejected owned fixture: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
        };
        let before = source.load().unwrap();
        let kubectl_before = view();
        assert_eq!(
            before.current,
            kubectl_before["current-context"]
                .as_str()
                .unwrap_or_default()
        );
        let names = kubectl_before["contexts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap().to_owned())
            .collect::<BTreeSet<_>>();
        assert_eq!(
            before
                .contexts
                .iter()
                .map(|c| c.name.clone())
                .collect::<BTreeSet<_>>(),
            names
        );
        source.select(&before.selection("new").unwrap()).unwrap();
        let studio_after = view();
        assert_eq!(studio_after["current-context"], "new");
        fs::write(dir.path().join("a"), &a).unwrap();
        fs::write(dir.path().join("b"), &b).unwrap();
        let output = Command::new(&binary)
            .args(["config", "use-context", "new"])
            .env("KUBECONFIG", &env)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(studio_after, view());
        assert_eq!(fs::read_to_string(dir.path().join("b")).unwrap(), b);
    }
}
#[cfg(unix)]
#[test]
fn preserves_symlinks_and_private_mode_and_rejects_retargeting() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target");
    let link = dir.path().join("config");
    fs::write(&target, config("old")).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    let before = fs::metadata(&target).unwrap();
    symlink(&target, &link).unwrap();
    let sources = sources(dir.path(), &["config"]);
    let snapshot = sources.load().unwrap();
    sources.select(&snapshot.selection("new").unwrap()).unwrap();
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    let after = fs::metadata(&target).unwrap();
    assert_eq!(after.mode(), before.mode());
    assert_eq!((after.uid(), after.gid()), (before.uid(), before.gid()));
    let selection = sources.load().unwrap().selection("old").unwrap();
    fs::write(dir.path().join("other"), config("new")).unwrap();
    fs::remove_file(&link).unwrap();
    symlink(dir.path().join("other"), &link).unwrap();
    assert!(sources.select(&selection).unwrap_err().contains("changed"));
}

#[cfg(unix)]
#[test]
fn directory_aliases_do_not_conflict_with_our_own_locks() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("real")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("real"), dir.path().join("alias")).unwrap();
    fs::write(dir.path().join("real/config"), config("old")).unwrap();
    let source = sources(dir.path(), &["alias/config", "real/config"]);
    let snapshot = source.load().unwrap();
    assert_eq!(
        source
            .select(&snapshot.selection("new").unwrap())
            .unwrap()
            .current,
        "new"
    );
    assert!(!dir.path().join("real/config.lock").exists());
}

#[cfg(unix)]
#[test]
fn permission_changes_and_read_only_files_are_not_overwritten() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config");
    fs::write(&path, config("old")).unwrap();
    let source = sources(dir.path(), &["config"]);
    let selection = source.load().unwrap().selection("new").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    assert!(source.select(&selection).unwrap_err().contains("changed"));
    let snapshot = source.load().unwrap();
    assert!(source.select(&snapshot.selection("old").unwrap()).is_ok());
    assert!(
        source
            .select(&snapshot.selection("new").unwrap())
            .unwrap_err()
            .contains("read-only")
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), config("old"));
}

#[test]
fn filename_case_aliases_do_not_conflict_on_case_insensitive_filesystems() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config"), config("old")).unwrap();
    let source = sources(dir.path(), &["config", "CONFIG"]);
    let snapshot = source.load().unwrap();
    assert_eq!(
        source
            .select(&snapshot.selection("new").unwrap())
            .unwrap()
            .current,
        "new"
    );
    assert!(!dir.path().join("config.lock").exists());
    assert!(!dir.path().join("CONFIG.lock").exists());
}
