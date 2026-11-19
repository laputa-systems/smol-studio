use super::*;
use smol_studio::agents::{Bridge, call_desktop};
use std::{io::Write, net::TcpStream, process::Command, thread};
fn record(runtime: Runtime, id: &str) -> TransferRecord {
    let mut r = smol_studio::machine_transfer::Record::new(smol_studio::machine_transfer::Plan {
        runtime,
        source: smol_studio::machine_transfer::Source {
            name: "dev".into(),
            created_at: 1,
            pid: Some(7),
            state: "running".into(),
            cpus: 1,
            memory_mib: 512,
            branchable: false,
            mounts: 0,
            image: None,
            port_mappings: vec![],
        },
        account: "team".into(),
        account_label: "Team".into(),
        endpoint: "https://unused.invalid".into(),
        cloud_name: "dev".into(),
        outbound: false,
    });
    r.id = id.into();
    TransferRecord::ToCloud(Box::new(r))
}
fn request(
    bridge: &Bridge,
    name: &'static str,
    args: Value,
) -> (Request, thread::JoinHandle<Result<Value, String>>) {
    let call = thread::spawn(move || call_desktop(name, args));
    (
        bridge
            .requests
            .recv_timeout(Duration::from_secs(5))
            .unwrap(),
        call,
    )
}
fn control(
    bridge: &Bridge,
    view: &mut CloudView,
    account: &str,
    id: &str,
    action: &str,
) -> Result<Value, String> {
    let (request, reply) = request(
        bridge,
        "studio_transfer",
        json!({"account":account,"id":id,"action":action}),
    );
    if let Some(request) = view.agent_transfer_control(request) {
        request.complete(Err("busy".into()));
    }
    reply.join().unwrap()
}
#[test]
fn transfer_id_releases_the_bridge_for_status_stop_and_disconnected_clients() {
    const CHILD: &str = "SMOL_STUDIO_TRANSFER_AGENT_EVENT_TEST";
    let Some(root) = std::env::var_os(CHILD) else {
        let root = tempfile::tempdir().unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact","cloud_ui::agent_transfers::tests::transfer_id_releases_the_bridge_for_status_stop_and_disconnected_clients","--nocapture"]);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("SMOL") {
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
    let runtime = Runtime {
        executable: "/bin/false".into(),
        state_dir: Some(std::path::PathBuf::from(root)),
    };
    let ctx = egui::Context::default();
    let mut view = CloudView::new(&ctx, runtime.clone());
    let bridge = Bridge::start(|| {}).unwrap();
    // Event routing uses the real authenticated bridge; the cloud worker has
    // no restored session and is separately tested with its HTTP fixture.
    view.transfer.open = true;
    let inspect = Operation::parse(
        "studio_transfer",
        json!({"account":"team","id":"move-owned","action":"inspect"}),
    )
    .unwrap();
    let recover = Operation::parse(
        "studio_transfer",
        json!({"account":"team","id":"move-owned","action":"continue"}),
    )
    .unwrap();
    assert!(!view.agent_modal_blocks(&inspect));
    assert!(!view.agent_modal_blocks(&recover));
    view.account_open = true;
    assert!(view.agent_modal_blocks(&recover));
    view.account_open = false;
    view.transfer.open = false;
    let active = record(runtime.clone(), "move-owned");
    let TransferRecord::ToCloud(r) = &active else {
        unreachable!()
    };
    view.worker
        .submit(Action::Move(Box::new(r.plan.clone())))
        .unwrap();
    let (request, reply) = request(
        &bridge,
        "studio_move_to_cloud",
        json!({"account":"team","name":"dev"}),
    );
    view.transfer_agent = Some(Pending {
        request,
        runtime: runtime.clone(),
        stage: Stage::Run,
    });
    view.pending = true;
    view.mutation = true;
    assert!(!reply.is_finished());
    view.transfer_started(active, "Preparing move to cloud");
    let started = reply.join().unwrap().unwrap();
    assert_eq!(started["id"], "move-owned");
    assert_eq!(started["running"], true);
    assert_eq!(started["completed"], false);
    view.transfer_progress("Uploading saved execution");
    view.transfer_upload_progress(1_048_576, 2_097_152);
    view.account_open = true;
    let status = control(&bridge, &mut view, "team", "move-owned", "inspect").unwrap();
    assert_eq!(status["stage"], "Uploading saved execution");
    assert_eq!(status["bytes_transferred"], 1_048_576);
    assert_eq!(status["total_bytes"], 2_097_152);
    assert_eq!(status["can_keep_local"], false);
    assert!(control(&bridge, &mut view, "other", "move-owned", "stop").is_err());
    assert!(!view.active_transfer.as_ref().unwrap().stopping);
    let stopped = control(&bridge, &mut view, "team", "move-owned", "stop").unwrap();
    assert_eq!(stopped["running"], true);
    assert_eq!(stopped["stop_requested"], true);
    assert_eq!(stopped["stopped"], false);
    let TransferRecord::ToCloud(mut saved) = view.active_transfer.as_ref().unwrap().record.clone()
    else {
        unreachable!()
    };
    saved.stopped = true;
    saved.stage = "Uploading saved execution".into();
    view.observe_transfer_event(&Event::MoveFinished(saved));
    let stopped = control(&bridge, &mut view, "team", "move-owned", "inspect").unwrap();
    assert_eq!(stopped["running"], false);
    assert_eq!(stopped["stopped"], true);
    assert!(stopped.get("bytes_transferred").is_none());

    let path = directories::ProjectDirs::from("com", "smolmachines", "studio")
        .unwrap()
        .config_dir()
        .join("agent-session.json");
    let endpoint: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let mut disconnected =
        TcpStream::connect(("127.0.0.1", endpoint["port"].as_u64().unwrap() as u16)).unwrap();
    writeln!(disconnected,"{}",json!({"token":endpoint["token"],"name":"studio_move_to_cloud","arguments":{"account":"team","name":"dev"}})).unwrap();
    let request = bridge
        .requests
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    drop(disconnected);
    view.transfer_agent = Some(Pending {
        request,
        runtime: runtime.clone(),
        stage: Stage::Run,
    });
    view.transfer_started(
        record(runtime.clone(), "move-disconnected"),
        "Preparing move to cloud",
    );
    let status = control(&bridge, &mut view, "team", "move-disconnected", "inspect").unwrap();
    assert_eq!(status["running"], true);
    assert_eq!(status["id"], "move-disconnected");
    assert!(
        view.transfer_agent_active(),
        "client disconnect must not abandon desktop ownership"
    );
    view.active_transfer.as_mut().unwrap().cancellable = false;
    assert!(
        control(&bridge, &mut view, "team", "move-disconnected", "stop")
            .unwrap_err()
            .contains("cannot be interrupted")
    );
    let mut old = record(runtime.clone(), "move-recovery");
    let TransferRecord::ToCloud(saved) = &mut old else {
        unreachable!()
    };
    saved.stopped = true;
    saved.error = Some("Previous upload failed".into());
    view.worker
        .submit(Action::KeepMoveLocal("move-recovery".into()))
        .unwrap();
    let (request, reply) = self::request(
        &bridge,
        "studio_transfer",
        json!({"account":"team","id":"move-recovery","action":"keep_local"}),
    );
    view.transfer_agent = Some(Pending {
        request,
        runtime,
        stage: Stage::Run,
    });
    view.transfer_started(old, "Checking local recovery");
    let running = reply.join().unwrap().unwrap();
    assert_eq!(running["running"], true);
    assert_eq!(running["stopped"], false);
    assert_eq!(running["error"], Value::Null);
    assert_eq!(running["stage"], "Checking local recovery");
    assert_eq!(running["can_stop"], false);
}
