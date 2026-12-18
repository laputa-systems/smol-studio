#![cfg(all(target_os = "linux", not(feature = "gui")))]

use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn headless_binary_dispatches_container_setup_without_a_display() {
    let root = tempfile::tempdir().unwrap();
    let studio = root.path().join("smol-studio");
    fs::copy(env!("CARGO_BIN_EXE_smol-studio"), &studio).unwrap();
    let docker = root.path().join("docker/bin/docker");
    fs::create_dir_all(docker.parent().unwrap()).unwrap();
    // Stop at the first Docker call, before any engine or VM can be started.
    fs::write(
        &docker,
        "#!/bin/sh\n[ \"$#:$1:$2:$3:$4\" = '4:context:ls:--format:{{json .}}' ] || exit 77\necho HEADLESS_DOCKER_PROBE >&2\nexit 42\n",
    )
    .unwrap();
    fs::set_permissions(docker, fs::Permissions::from_mode(0o700)).unwrap();

    let run = |args: &[&str]| {
        Command::new(&studio)
            .env_clear()
            .env("HOME", root.path())
            .env("PATH", "/usr/bin:/bin")
            .args(args)
            .output()
            .unwrap()
    };
    let help = run(&["--help"]);
    assert!(help.status.success());
    let help = String::from_utf8(help.stdout).unwrap();
    assert!(help.contains("--prepare-containers"));
    assert!(
        help.contains("--mcp forwards tool calls to a separate, already-running Studio desktop")
    );
    assert!(!help.contains("Install or upgrade:"));

    let desktop = run(&[]);
    assert_eq!(desktop.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&desktop.stderr).contains("no desktop UI"));

    let prepare = run(&["--prepare-containers"]);
    assert_eq!(prepare.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&prepare.stderr).contains("HEADLESS_DOCKER_PROBE"),
        "{}",
        String::from_utf8_lossy(&prepare.stderr)
    );
}
