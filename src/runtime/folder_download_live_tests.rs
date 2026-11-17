use super::*;

#[test]
#[ignore = "requires SMOL_STUDIO_FILES_CLI with machine files archive, a hypervisor and Alpine access"]
fn live_machine_folders_preserve_files_and_cancel_cleanly() {
    use crate::{model::NewMachine, runtime::Worker};
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir_in("/tmp").unwrap();
    let runtime = Runtime {
        executable: std::env::var_os("SMOL_STUDIO_FILES_CLI").unwrap().into(),
        state_dir: Some(root.path().join("state")),
    };
    let stop = AtomicBool::new(false);
    struct Cleanup(Runtime, String);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let stop = AtomicBool::new(false);
            let _ = self.0.execute(&Operation::Stop(self.1.clone()), &stop);
            if let Err(error) = self.0.execute(&Operation::Delete(self.1.clone()), &stop) {
                panic!("Owned folder fixture cleanup failed: {error}");
            }
        }
    }
    for (name, image) in [("folder-bare", ""), ("folder-image", "alpine:3.21")] {
        runtime
            .execute(
                &Operation::Create(NewMachine {
                    name: name.into(),
                    image: image.into(),
                    cpus: 1,
                    memory_mib: 512,
                    network: !image.is_empty(),
                    ..Default::default()
                }),
                &stop,
            )
            .unwrap();
        let cleanup = Cleanup(runtime.clone(), name.into());
        runtime
            .execute(&Operation::Start(name.into()), &stop)
            .unwrap();
        let execute = |command: &str| {
            let Payload::Output { text, .. } = runtime
                .execute(
                    &Operation::Exec {
                        name: name.into(),
                        command: command.into(),
                    },
                    &stop,
                )
                .unwrap()
            else {
                panic!("guest output");
            };
            assert!(text.contains("Exit status: 0"), "{text}");
        };
        execute(
            "mkdir -p /workspace/tree/empty /workspace/tree/readonly; printf contents > '/workspace/tree/café 雪\nfile'; chmod 751 '/workspace/tree/café 雪\nfile'; ln -s 'café 雪\nfile' /workspace/tree/link; printf hidden > /workspace/tree/.hidden; chmod 500 /workspace/tree/readonly",
        );
        let local = root.path().join(format!("{name}-downloads"));
        std::fs::create_dir(&local).unwrap();
        let destination = local.join("saved");
        let operation = |guest: &str, destination: &Path| Operation::SaveFolder {
            name: name.into(),
            guest: guest.into(),
            local: destination.into(),
        };
        runtime
            .execute(&operation("/workspace/tree", &destination), &stop)
            .unwrap();
        assert_eq!(
            std::fs::read(destination.join("café 雪\nfile")).unwrap(),
            b"contents"
        );
        assert_eq!(
            std::fs::read(destination.join(".hidden")).unwrap(),
            b"hidden"
        );
        assert!(destination.join("empty").is_dir());
        assert_eq!(
            std::fs::read_link(destination.join("link")).unwrap(),
            Path::new("café 雪\nfile")
        );
        assert_eq!(
            destination
                .join("café 雪\nfile")
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o751
        );
        assert_eq!(
            destination
                .join("readonly")
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o500
        );
        assert!(
            runtime
                .execute(&operation("/workspace/tree", &destination), &stop)
                .is_err()
        );
        for guest in ["/workspace/missing", "/workspace/tree/.hidden"] {
            assert!(
                runtime
                    .execute(&operation(guest, &local.join("failed")), &stop)
                    .is_err()
            );
            assert!(!local.join("failed").exists());
        }
        execute(
            "mkdir /workspace/large; dd if=/dev/zero of=/workspace/large/data bs=1048576 count=128 2>/dev/null",
        );
        let worker = Worker::new(|| {});
        worker
            .submit(
                runtime.clone(),
                operation("/workspace/large", &local.join("cancelled")),
            )
            .unwrap();
        let signal = worker.transfer_cancellation().unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let mut pending = vec![local.clone()];
            let mut streaming = false;
            while let Some(path) = pending.pop() {
                for entry in std::fs::read_dir(path).unwrap().flatten() {
                    if entry.path() == destination {
                        continue;
                    }
                    if entry.file_type().unwrap().is_dir() {
                        pending.push(entry.path());
                    } else if entry.metadata().unwrap().len() > 0 {
                        streaming = true;
                    }
                }
            }
            if streaming {
                break;
            }
            assert!(Instant::now() < deadline, "archive did not start streaming");
            assert!(
                worker.responses.try_recv().is_err(),
                "download finished before cancellation could be observed"
            );
            thread::sleep(Duration::from_millis(1));
        }
        signal.store(true, Ordering::Release);
        let done = worker
            .responses
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        assert!(done.cancelled && done.result.is_err());
        assert!(!local.join("cancelled").exists());
        assert_eq!(std::fs::read_dir(&local).unwrap().count(), 1);
        worker
            .submit(
                runtime.clone(),
                operation("/workspace/tree", &local.join("retry")),
            )
            .unwrap();
        let done = worker
            .responses
            .recv_timeout(Duration::from_secs(30))
            .unwrap();
        assert!(!done.cancelled && done.result.is_ok());
        assert_eq!(
            std::fs::read(local.join("retry/.hidden")).unwrap(),
            b"hidden"
        );
        assert!(
            matches!(runtime.execute(&Operation::Refresh, &stop).unwrap(), Payload::Machines(rows) if rows.iter().any(|m| m.name == name && m.state == "running"))
        );
        drop(worker);
        drop(cleanup);
    }
    assert!(
        matches!(runtime.execute(&Operation::Refresh, &stop).unwrap(), Payload::Machines(rows) if rows.is_empty())
    );
}
