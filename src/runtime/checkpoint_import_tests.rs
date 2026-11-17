use super::*;
use crate::model::MachinePort;

#[test]
fn checkpoint_import_requires_owned_identity_and_valid_port_bindings() {
    let root = tempfile::tempdir().unwrap();
    let runtime = Runtime::discover();
    let mut operation = Operation::ImportCheckpoint {
        name: "returned-work".into(),
        path: root.path().join("saved execution.smolcheckpoint"),
        transfer_id: "return-owned".into(),
        ports: vec![MachinePort {
            host: 18080,
            guest: 8080,
            protocol: "tcp".into(),
        }],
    };
    assert!(operation.is_mutation());
    assert!(runtime.args(&operation).is_ok());
    if let Operation::ImportCheckpoint { ports, .. } = &mut operation {
        ports.push(ports[0].clone());
    }
    assert!(runtime.args(&operation).unwrap_err().contains("unique"));
    if let Operation::ImportCheckpoint {
        ports, transfer_id, ..
    } = &mut operation
    {
        ports.clear();
        *transfer_id = "return-owned/another".into();
    }
    assert!(runtime.args(&operation).unwrap_err().contains("identity"));
}

#[test]
#[ignore = "imports an owned saved cloud fixture with a validated local runtime; needs SMOL_STUDIO_RETURN_CHECKPOINT and SMOL_STUDIO_SETTINGS_CLI"]
fn live_checkpoint_import_preserves_execution_and_transfer_ownership() {
    let checkpoint =
        PathBuf::from(std::env::var_os("SMOL_STUDIO_RETURN_CHECKPOINT").expect("fixture path"));
    assert!(checkpoint.is_file());
    let root = tempfile::Builder::new()
        .prefix("ss-return-")
        .tempdir_in("/tmp")
        .unwrap();
    let runtime = Runtime {
        executable: std::env::var_os("SMOL_STUDIO_SETTINGS_CLI")
            .expect("public CLI")
            .into(),
        state_dir: Some(root.path().join("state")),
    };
    let name = "studio-return-import-owned".to_string();
    let transfer_id = "return-live-import";
    let port: u16 = std::env::var("SMOL_STUDIO_RETURN_PORT")
        .expect("reviewed host port")
        .parse()
        .unwrap();
    let operation = Operation::ImportCheckpoint {
        name: name.clone(),
        path: checkpoint,
        transfer_id: transfer_id.into(),
        ports: vec![MachinePort {
            host: port,
            guest: 8080,
            protocol: "tcp".into(),
        }],
    };
    let stopped = AtomicBool::new(false);
    let read = || -> serde_json::Value {
        serde_json::from_slice(
            &capture(
                &mut runtime
                    .command(&Operation::ReadSettings(name.clone()))
                    .unwrap(),
                Duration::from_secs(20),
                64 * 1024,
                &stopped,
            )
            .unwrap(),
        )
        .unwrap()
    };
    struct Cleanup(Runtime, String);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let stopped = AtomicBool::new(false);
            let _ = self.0.execute(&Operation::Stop(self.1.clone()), &stopped);
            let _ = self.0.execute(&Operation::Delete(self.1.clone()), &stopped);
        }
    }
    // The private data root is fresh; this guard can only affect the test's VM.
    let cleanup = Cleanup(runtime.clone(), name.clone());
    runtime.execute(&operation, &stopped).unwrap();
    let created = read();
    assert_eq!(created["state"], "created");
    assert_eq!(created["labels"]["smol.studio.transfer"], transfer_id);
    assert_eq!(
        created["port_mappings"],
        serde_json::json!([
            {"host":port,"guest":8080,"protocol":"tcp"}
        ])
    );
    assert!(
        runtime.execute(&operation, &stopped).is_err(),
        "import never replaces an existing machine"
    );
    assert_eq!(read()["created_at"], created["created_at"]);
    runtime
        .execute(&Operation::Start(name.clone()), &stopped)
        .unwrap();
    let command = "set -e; cat /workspace/move-proof; echo; cat /workspace/move-pid; kill -0 \"$(cat /workspace/move-pid)\"; cat /workspace/move-counter; echo; cat /proc/uptime";
    let sample = || {
        let bytes = capture(
            &mut runtime
                .command(&Operation::Exec {
                    name: name.clone(),
                    command: command.into(),
                })
                .unwrap(),
            Duration::from_secs(30),
            64 * 1024,
            &stopped,
        )
        .unwrap();
        let output = String::from_utf8(bytes).unwrap();
        println!("{output}");
        assert!(output.contains("studio-move-disk"));
        let uptime: f64 = output
            .lines()
            .last()
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let lines: Vec<_> = output.lines().filter(|s| !s.is_empty()).collect();
        let pid: u32 = lines[1].parse().unwrap();
        let counter: u64 = lines[2].parse().unwrap();
        (uptime, pid, counter)
    };
    let before = sample();
    std::thread::sleep(Duration::from_secs(2));
    let after = sample();
    assert!(
        after.0 > before.0 + 0.5 && after.0 < before.0 + 10.0,
        "guest monotonic clock must advance normally: {before:?} -> {after:?}"
    );
    assert_eq!(before.1, 474, "original captured background process");
    assert_eq!(after.1, before.1);
    assert!(
        after.2 > before.2,
        "captured background loop must keep running"
    );
    assert_eq!(read()["labels"]["smol.studio.transfer"], transfer_id);
    runtime
        .execute(&Operation::Stop(name.clone()), &stopped)
        .unwrap();
    runtime.execute(&Operation::Delete(name), &stopped).unwrap();
    let Payload::Machines(inventory) = runtime.execute(&Operation::Refresh, &stopped).unwrap()
    else {
        panic!("inventory");
    };
    assert!(inventory.is_empty());
    drop(cleanup);
}
