use super::*;
use crate::model::{NewMachine, SharedFolder};
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
#[ignore = "requires SMOL_STUDIO_FILES_CLI with folder uploads, matching guest and a hypervisor"]
fn live_machine_folder_upload_merges_and_preserves_workload_state() {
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
            self.0
                .execute(&Operation::Delete(self.1.clone()), &stop)
                .expect("owned upload fixture cleanup");
        }
    }
    let source = root.path().join("project 雪");
    std::fs::create_dir_all(source.join("empty")).unwrap();
    let name = "café 雪\nfile";
    std::fs::write(source.join(name), vec![42; 2 * 1024 * 1024 + 7]).unwrap();
    std::fs::set_permissions(source.join(name), std::fs::Permissions::from_mode(0o751)).unwrap();
    std::fs::write(source.join(".hidden"), b"hidden").unwrap();
    std::fs::set_permissions(
        source.join(".hidden"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    symlink(name, source.join("link")).unwrap();
    let many = root.path().join("many");
    std::fs::create_dir(&many).unwrap();
    const FILES: usize = 20_000;
    for index in 0..FILES {
        std::fs::write(many.join(format!("file-{index:05}")), b"cancellation probe").unwrap();
    }
    for (name_vm, image, non_root) in [
        ("upload-bare", "", false),
        ("upload-image", "alpine:3.21", false),
        ("upload-nonroot", "alpine:3.21", true),
    ] {
        eprintln!("Validating {name_vm}: merge, retry, permissions, cancellation and lifecycle");
        let shared = root.path().join(format!("shared-{name_vm}"));
        std::fs::create_dir(&shared).unwrap();
        let create = Operation::Create(NewMachine {
            name: name_vm.into(),
            image: image.into(),
            cpus: 1,
            memory_mib: 512,
            network: !image.is_empty(),
            folders: vec![SharedFolder {
                host: shared.to_str().unwrap().into(),
                guest: "/workspace/cancel-probe".into(),
                read_only: false,
            }],
            ..Default::default()
        });
        if non_root {
            // Provision through the public CLI's embedded engine to exercise
            // the same non-root workload identity used by USER images.
            let mut args = runtime.args(&create).unwrap();
            args.retain(|arg| arg != "--local");
            args.insert(0, "_engine".into());
            args.extend(["--user".into(), "1001:1001".into()]);
            capture(
                &mut runtime.command_args(args).unwrap(),
                Duration::from_secs(60),
                1024 * 1024,
                &stop,
            )
            .unwrap();
        } else {
            runtime.execute(&create, &stop).unwrap();
        }
        let cleanup = Cleanup(runtime.clone(), name_vm.into());
        runtime
            .execute(&Operation::Start(name_vm.into()), &stop)
            .unwrap();
        let prepare = "mkdir -p /workspace/chosen; printf keep > /workspace/chosen/keep; printf old > /workspace/chosen/.hidden";
        if non_root {
            // Alpine's /workspace parent is root-owned. Provision the fixture
            // explicitly as root, then test uploads and app access as user 1001.
            let mut args: Vec<OsString> = [
                "machine", "exec", "--local", "--name", name_vm, "--user", "0", "--", "/bin/sh",
                "-ec",
            ]
            .into_iter()
            .map(Into::into)
            .collect();
            args.push(format!("{prepare}; chown -R 1001:1001 /workspace/chosen").into());
            capture(
                &mut runtime.command_args(args).unwrap(),
                Duration::from_secs(15),
                1024 * 1024,
                &stop,
            )
            .unwrap();
        } else {
            let output = runtime
                .execute(
                    &Operation::Exec {
                        name: name_vm.into(),
                        command: prepare.into(),
                    },
                    &stop,
                )
                .unwrap();
            assert!(
                matches!(&output, Payload::Output {text, ..} if text.contains("Exit status: 0")),
                "fixture preparation failed: {output:?}"
            );
        }
        let upload = |guest: &str| Operation::UploadFolder {
            name: name_vm.into(),
            guest: guest.into(),
            local: source.clone(),
        };
        for attempt in 0..2 {
            runtime
                .execute(&upload("/workspace/chosen"), &stop)
                .unwrap();
            let saved = root.path().join(format!("{name_vm}-{attempt}"));
            runtime
                .execute(
                    &Operation::SaveFolder {
                        name: name_vm.into(),
                        guest: "/workspace/chosen".into(),
                        local: saved.clone(),
                    },
                    &stop,
                )
                .unwrap();
            assert_eq!(
                std::fs::read(saved.join(name)).unwrap(),
                std::fs::read(source.join(name)).unwrap()
            );
            assert_eq!(std::fs::read(saved.join("keep")).unwrap(), b"keep");
            assert_eq!(std::fs::read(saved.join(".hidden")).unwrap(), b"hidden");
            assert_eq!(
                std::fs::read_link(saved.join("link")).unwrap(),
                std::path::Path::new(name)
            );
            assert_eq!(
                saved.join(name).metadata().unwrap().permissions().mode() & 0o777,
                0o751
            );
            assert!(saved.join("empty").is_dir());
            assert!(
                !saved.join("project 雪").exists(),
                "retry nested the source directory"
            );
            if non_root {
                let output = runtime.execute(&Operation::Exec {
                    name: name_vm.into(),
                    command: "id; stat -c '%u:%g %a %n' /workspace/chosen /workspace/chosen/.hidden; test \"$(id -u)\" = 1001 && test -r /workspace/chosen/.hidden && test \"$(stat -c %u /workspace/chosen/.hidden)\" = 1001 && printf updated > /workspace/chosen/.hidden".into(),
                }, &stop).unwrap();
                assert!(
                    matches!(&output, Payload::Output { text, .. } if text.contains("Exit status: 0")),
                    "non-root workload cannot use its upload: {output:?}"
                );
                for mode in [None, Some("--stream"), Some("--interactive")] {
                    for (explicit, expected) in [(None, "1001"), (Some("0"), "0"), (None, "1001")] {
                        let mut args: Vec<OsString> =
                            ["machine", "exec", "--local", "--name", name_vm]
                                .into_iter()
                                .map(Into::into)
                                .collect();
                        if let Some(mode) = mode {
                            args.push(mode.into());
                        }
                        if let Some(user) = explicit {
                            args.extend(["--user".into(), user.into()]);
                        }
                        args.extend(["--".into(), "id".into(), "-u".into()]);
                        let bytes = capture(
                            &mut runtime.command_args(args).unwrap(),
                            Duration::from_secs(15),
                            1024 * 1024,
                            &stop,
                        )
                        .unwrap();
                        assert_eq!(
                            String::from_utf8(bytes).unwrap().trim(),
                            expected,
                            "execution mode {mode:?} did not honor workload identity"
                        );
                    }
                }
            }
        }
        assert!(
            runtime
                .execute(&upload("/workspace/missing-parent/destination"), &stop)
                .is_err()
        );
        let Payload::Files { listing, .. } = runtime
            .execute(
                &Operation::ListFiles {
                    name: name_vm.into(),
                    path: "/workspace".into(),
                },
                &stop,
            )
            .unwrap()
        else {
            panic!("listing");
        };
        assert!(
            !listing
                .entries
                .iter()
                .any(|entry| entry.name == "missing-parent")
        );
        assert!(
            matches!(runtime.execute(&Operation::Refresh, &stop).unwrap(), Payload::Machines(rows) if rows.iter().any(|m| m.name == name_vm && m.state == "running"))
        );
        // Observe real destination files before stopping, proving cancellation
        // reaches active extraction rather than only the host archive producer.
        for close_worker in [false, true] {
            let folder = format!("cancelled-{close_worker}");
            let destination = shared.join(&folder);
            let operation = Operation::UploadFolder {
                name: name_vm.into(),
                guest: format!("/workspace/cancel-probe/{folder}"),
                local: many.clone(),
            };
            let worker = Worker::new(|| {});
            worker.submit(runtime.clone(), operation.clone()).unwrap();
            let signal = worker.transfer_cancellation().unwrap();
            let deadline = Instant::now() + Duration::from_secs(60);
            let count = || std::fs::read_dir(&destination).map_or(0, |entries| entries.count());
            while count() == 0 {
                assert!(Instant::now() < deadline, "extraction never started");
                assert!(
                    worker.responses.try_recv().is_err(),
                    "upload ended before extraction could be cancelled"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            let stopped = Instant::now();
            if close_worker {
                drop(worker);
            } else {
                signal.store(true, Ordering::Release);
                let done = worker
                    .responses
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
                assert!(done.cancelled && done.result.is_err());
            }
            assert!(stopped.elapsed() < Duration::from_secs(5));
            // A subsequent request confirms that the guest released the upload
            // and can accept work again, including its namespace helper path.
            runtime
                .execute(
                    &Operation::ListFiles {
                        name: name_vm.into(),
                        path: "/workspace".into(),
                    },
                    &stop,
                )
                .unwrap();
            let partial = count();
            assert!(
                partial > 0 && partial < FILES,
                "cancel left {partial} files"
            );
            std::thread::sleep(Duration::from_millis(200));
            assert_eq!(count(), partial, "extraction continued after cancellation");
            eprintln!(
                "{name_vm}: close_worker={close_worker}, extraction stopped at {partial}/{FILES} files"
            );
            runtime.execute(&operation, &stop).unwrap();
            assert_eq!(count(), FILES, "retry did not complete the chosen folder");
            assert!(!destination.join("many").exists());
        }
        runtime
            .execute(&Operation::Stop(name_vm.into()), &stop)
            .unwrap();
        assert!(
            runtime
                .execute(&upload("/workspace/chosen"), &stop)
                .is_err()
        );
        assert!(
            matches!(runtime.execute(&Operation::Refresh, &stop).unwrap(), Payload::Machines(rows) if rows.iter().any(|m| m.name == name_vm && m.state == "stopped"))
        );
        drop(cleanup);
    }
    assert!(
        matches!(runtime.execute(&Operation::Refresh, &stop).unwrap(), Payload::Machines(rows) if rows.is_empty())
    );
}
