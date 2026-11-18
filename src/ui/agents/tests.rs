use super::*;
use serde_json::Value;
use std::{fs, os::unix::fs::PermissionsExt, process::Command, time::Duration};

fn call(app: &mut Studio, name: &str, arguments: Value) -> Result<Value, String> {
    let name = name.to_owned();
    let request = std::thread::spawn(move || smol_studio::agents::call_desktop(&name, arguments));
    let deadline = Instant::now() + Duration::from_secs(15);
    while !request.is_finished() {
        app.receive();
        app.receive_agents();
        assert!(Instant::now() < deadline, "agent call timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
    request.join().unwrap()
}

#[test]
fn machine_tools_use_desktop_worker_and_report_applied_changes() {
    const CHILD: &str = "SMOL_STUDIO_MACHINE_AGENT_TEST";
    let Some(root) = std::env::var_os(CHILD) else {
        let root = tempfile::tempdir().unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args([
            "--exact",
            "ui::agents::tests::machine_tools_use_desktop_worker_and_report_applied_changes",
            "--nocapture",
        ]);
        for (key, _) in std::env::vars_os() {
            let name = key.to_string_lossy();
            if name.starts_with("SMOL") || name.starts_with("DOCKER_") {
                command.env_remove(key);
            }
        }
        command
            .env(CHILD, root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_DATA_HOME", root.path().join("data"))
            .env("XDG_CACHE_HOME", root.path().join("cache"))
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                "unix:path=/nonexistent-studio-agent-test-bus",
            );
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let root = std::path::PathBuf::from(root);
    let cli = root.join("smol");
    fs::write(&cli, r#"#!/bin/sh
set -eu
d=$SMOLVM_DATA_DIR
case "$*" in
  'machine ls --local --json')
    [ ! -f "$d/fail-refresh" ] || exit 7
    printf '['
    if [ -f "$d/state" ]; then printf '{"name":"agent-vm","state":"%s","cpus":1,"memory_mib":512},' "$(cat "$d/state")"; fi
    printf '{"name":"builder","state":"stopped","cpus":1,"memory_mib":512,"labels":{"smolvm.engine.builder":"owned"}}]\n' ;;
  'machine create --local --name agent-vm '*) echo created > "$d/state" ;;
  'machine start --local --name agent-vm') echo running > "$d/state" ;;
  'machine pause --local --name agent-vm') echo paused > "$d/state" ;;
  'machine resume --local --name agent-vm') echo running > "$d/state" ;;
  'machine stop --local --name agent-vm') echo stopped > "$d/state" ;;
  'machine rm --local --name agent-vm --yes') rm "$d/state"; touch "$d/fail-refresh" ;;
  '_engine machine logs --name agent-vm --tail 200') printf 'machine-log-marker\n' ;;
  'machine exec --local --name agent-vm '*) printf 'command-output-marker\n'; exit 7 ;;
  *) printf 'unexpected fixture operation\n' >&2; exit 3 ;;
esac
"#).unwrap();
    fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
    let runtime = Runtime {
        executable: cli,
        state_dir: Some(root.clone()),
    };
    let ctx = egui::Context::default();
    let mut app =
        Studio::new(&eframe::CreationContext::_new_kittest(ctx.clone()), runtime).with_agents(&ctx);
    assert!(app.agent_error.is_none());
    let listed = call(&mut app, "studio_local_machines", json!({})).unwrap();
    assert_eq!(listed["machines"], json!([]));
    assert!(
        call(
            &mut app,
            "studio_local_machine",
            json!({"name":"builder","action":"delete"})
        )
        .is_err()
    );
    app.settings = true;
    assert!(
        call(&mut app, "studio_local_machines", json!({}))
            .unwrap_err()
            .contains("busy")
    );
    app.settings = false;
    let created = call(
        &mut app,
        "studio_create_local_machine",
        json!({"name":"agent-vm","image":"alpine","cpus":1,"memory_mib":512}),
    )
    .unwrap();
    assert_eq!(created["completed"], true);
    assert_eq!(created["machine"]["state"], "created");
    assert_eq!(app.selected.as_deref(), Some("agent-vm"));
    assert!(
        call(
            &mut app,
            "studio_create_local_machine",
            json!({"name":"agent-vm","image":"alpine"})
        )
        .is_err()
    );
    for (action, state) in [
        ("start", "running"),
        ("pause", "paused"),
        ("resume", "running"),
    ] {
        let result = call(
            &mut app,
            "studio_local_machine",
            json!({"name":"agent-vm","action":action}),
        )
        .unwrap();
        assert_eq!(result["completed"], true);
        assert_eq!(result["machine"]["state"], state);
    }
    assert!(
        call(
            &mut app,
            "studio_local_machine",
            json!({"name":"agent-vm","action":"delete"})
        )
        .is_err()
    );
    let inspected = call(
        &mut app,
        "studio_local_machine",
        json!({"name":"agent-vm","action":"inspect"}),
    )
    .unwrap();
    assert_eq!(inspected["machine"]["state"], "running");
    let logs = call(
        &mut app,
        "studio_local_machine",
        json!({"name":"agent-vm","action":"logs"}),
    )
    .unwrap();
    assert!(
        logs["text"]
            .as_str()
            .unwrap()
            .contains("machine-log-marker")
    );
    let output = call(
        &mut app,
        "studio_local_machine",
        json!({"name":"agent-vm","action":"exec","command":"printf command-output-marker; exit 7"}),
    )
    .unwrap();
    assert!(
        output["text"]
            .as_str()
            .unwrap()
            .contains("command-output-marker")
    );
    assert!(output["text"].as_str().unwrap().contains("Exit status: 7"));
    assert!(app.output.as_ref().unwrap().1.contains("Exit status: 7"));
    let stopped = call(
        &mut app,
        "studio_local_machine",
        json!({"name":"agent-vm","action":"stop"}),
    )
    .unwrap();
    assert_eq!(stopped["machine"]["state"], "stopped");
    let deleted = call(
        &mut app,
        "studio_local_machine",
        json!({"name":"agent-vm","action":"delete"}),
    )
    .unwrap();
    assert_eq!(deleted["completed"], true);
    assert!(
        deleted["inventory_error"].is_string(),
        "Applied delete must not become a retryable error when refresh fails"
    );
    assert!(!root.join("state").exists());
    fs::remove_file(root.join("fail-refresh")).unwrap();
    assert_eq!(
        call(&mut app, "studio_local_machines", json!({})).unwrap()["machines"],
        json!([])
    );
    assert!(app.machine_agent.is_none());
    assert!(app.pending.is_none());
}
