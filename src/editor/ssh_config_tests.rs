use super::*;

fn generated(root: &Path, host: &str) -> std::path::PathBuf {
    let path = root.join(format!("{host} config"));
    fs::write(
        &path,
        format!(
            "Host {host}\n  HostName 127.0.0.1\n  User smol\n  IdentityAgent none\n  Port 12345\n"
        ),
    )
    .unwrap();
    path
}

#[test]
fn registering_multiple_environments_preserves_existing_config_and_is_idempotent() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    fs::create_dir(home.join(".ssh")).unwrap();
    let config = home.join(".ssh/config");
    let original = "ServerAliveInterval 47\nHost production\n  User existing-user\n  Port 2200\nHost *\n  ForwardAgent no\n";
    fs::write(&config, original).unwrap();
    let a = generated(home, "one.smol");
    let b = generated(home, "two.smol");
    install(home, &a).unwrap();
    install(home, &b).unwrap();
    let before = fs::read(&config).unwrap();
    install(home, &a).unwrap();
    assert_eq!(fs::read(&config).unwrap(), before);
    assert!(String::from_utf8(before).unwrap().ends_with(original));
    assert_eq!(
        fs::read_to_string(home.join(".ssh/config.smol-studio-backup")).unwrap(),
        original
    );
    for host in ["one.smol", "two.smol", "production", "unrelated"] {
        let result = std::process::Command::new("ssh")
            .arg("-G")
            .arg("-F")
            .arg(&config)
            .arg(host)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let settings = String::from_utf8(result.stdout).unwrap();
        assert!(
            settings
                .lines()
                .any(|line| line == "serveraliveinterval 47"),
            "{host}: {settings}"
        );
        if host.ends_with(".smol") {
            for expected in ["user smol", "port 12345", "identityagent none"] {
                assert!(
                    settings.lines().any(|line| line == expected),
                    "{host}: {settings}"
                );
            }
        } else if host == "production" {
            assert!(settings.lines().any(|line| line == "user existing-user"));
            assert!(settings.lines().any(|line| line == "port 2200"));
        } else {
            assert!(settings.lines().any(|line| line == "port 22"));
        }
    }
}

#[test]
fn edited_blocks_and_unsafe_paths_are_left_alone() {
    assert!(
        update(
            &format!("{BEGIN}\nProxyCommand edited\n{END}\n"),
            "Include \"safe\""
        )
        .is_err()
    );
    assert!(
        update(
            &format!("Host private\n{BEGIN}\n{END}\n"),
            "Include \"safe\""
        )
        .is_err()
    );
    for path in [
        "/tmp/a\nHost *",
        "/tmp/a\"b",
        "/tmp/%h",
        "/tmp/${HOME}",
        "/tmp/*.conf",
    ] {
        assert!(include(Path::new(path)).is_err());
    }
}

#[cfg(unix)]
#[test]
fn dotfiles_symlinks_are_preserved_and_hardlinks_are_rejected() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    fs::create_dir(home.join(".ssh")).unwrap();
    let target = home.join("dotfiles-config");
    fs::write(&target, "Host old\n  User keeper\n").unwrap();
    let link = home.join(".ssh/config");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    install(home, &generated(home, "test.smol")).unwrap();
    assert!(link.symlink_metadata().unwrap().is_symlink());
    assert!(
        fs::read_to_string(&target)
            .unwrap()
            .ends_with("Host old\n  User keeper\n")
    );
    fs::hard_link(&target, home.join("hardlink")).unwrap();
    let before = fs::read(&target).unwrap();
    assert!(install(home, &generated(home, "other.smol")).is_err());
    assert_eq!(fs::read(&target).unwrap(), before);
}
