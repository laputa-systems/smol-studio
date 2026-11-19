use super::*;
use crate::app_routes::{Resource, Shared, local::Observer};
use std::sync::{Arc, atomic::AtomicBool};

#[test]
fn rejected_pause_preserves_the_http_bookmark_across_studio_restart() {
    let root = tempfile::tempdir().unwrap();
    let (upstream, app_requests, app_server) = server(vec![
        (200, "before-move".into()),
        (200, "after-restart".into()),
    ]);
    let host = reqwest::Url::parse(&upstream).unwrap().port().unwrap();
    let (url, requests, join) = server(vec![
        (200, identity("t-team")),
        format_supported(),
        (200, "[]".into()),
    ]);
    let mut plan = fixture(root.path(), &url);
    let mut profile: Value =
        serde_json::from_slice(&fs::read(root.path().join("status.json")).unwrap()).unwrap();
    profile["network"] = json!(false);
    profile["shared_folders"] = json!([]);
    profile["ports"] = json!(1);
    profile["port_mappings"] = json!([{"host":host,"guest":8080,"protocol":"tcp"}]);
    fs::write(root.path().join("status.json"), profile.to_string()).unwrap();
    plan.source = transfer::source(&plan.runtime, "dev").unwrap();
    fs::write(root.path().join("reject-pause"), b"").unwrap();
    let mut b = backend(&url);
    b.transfer_root = root.path().join("journal");
    let source = Resource::local(&plan.runtime, "dev", 42).unwrap();
    let bookmark = b.apps().unwrap().local(&source, 8080, host, 17).unwrap();
    let parsed = reqwest::Url::parse(&bookmark).unwrap();
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .resolve(parsed.host_str().unwrap(), "127.0.0.1:0".parse().unwrap())
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    assert_eq!(
        client.get(&bookmark).send().unwrap().text().unwrap(),
        "before-move"
    );
    let result = finished(b.move_machine(plan, &mut |_| {}).unwrap());
    assert!(
        result
            .error
            .as_deref()
            .unwrap()
            .contains("SSH agent forwarding")
    );
    assert!(!b.apps().unwrap().saved_apps()[0].held);
    // The failed pre-allocation journal cannot later start a cloud copy.
    let Event::MoveInspected(recovery) = b.continue_move(&result.id, &mut |_| {}).unwrap() else {
        panic!("failed pause must not continue the transfer")
    };
    assert!(recovery.continuation.is_none());
    let addresses = b.transfer_root.with_file_name("app-routes.json");
    drop(b);
    let (tx, rx) = mpsc::channel();
    let observer = Observer::new(
        Shared::default(),
        addresses,
        result.plan.runtime,
        Arc::new(AtomicBool::new(false)),
        move |rows, error| {
            let _ = tx.send((rows, error));
        },
    );
    let (rows, error) = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(error.is_none(), "{error:?}");
    assert_eq!(rows.len(), 1);
    assert!(rows[0].error.is_none(), "{:?}", rows[0].error);
    assert_eq!(rows[0].url, bookmark);
    assert_eq!(
        client.get(&bookmark).send().unwrap().text().unwrap(),
        "after-restart"
    );
    drop(observer);
    app_server.join().unwrap();
    assert_eq!(app_requests.try_iter().count(), 2);
    join.join().unwrap();
    let requests: Vec<_> = requests.try_iter().collect();
    assert_eq!(requests.len(), 3);
    assert!(requests.iter().all(|r| is_read_request(r)));
    let commands = fs::read_to_string(root.path().join("commands")).unwrap();
    assert!(commands.lines().all(|c| matches!(
        c,
        "status" | "ls" | "exec" | "pause" | "checkpoint-requirements"
    )));
    assert_eq!(commands.lines().filter(|c| *c == "pause").count(), 1);
}

#[test]
fn ambiguous_pause_or_changed_source_keeps_apps_held_without_starting_or_resuming() {
    for case in [
        "paused",
        "replaced",
        "pid",
        "boot",
        "unreachable",
        "changed-after-exec",
    ] {
        let root = tempfile::tempdir().unwrap();
        let (url, requests, join) = server(vec![
            (200, identity("t-team")),
            format_supported(),
            (200, "[]".into()),
        ]);
        let plan = fixture(root.path(), &url);
        let mut profile: Value =
            serde_json::from_slice(&fs::read(root.path().join("status.json")).unwrap()).unwrap();
        fs::write(root.path().join("reject-pause"), b"").unwrap();
        match case {
            "paused" => {
                fs::copy(
                    root.path().join("paused.json"),
                    root.path().join("after-rejected-pause.json"),
                )
                .unwrap();
            }
            "replaced" | "pid" | "changed-after-exec" => {
                profile[if case == "replaced" {
                    "created_at"
                } else {
                    "pid"
                }] = json!(99);
                let name = if case == "changed-after-exec" {
                    "change-after-recovery-read.json"
                } else {
                    "after-rejected-pause.json"
                };
                fs::write(root.path().join(name), profile.to_string()).unwrap();
            }
            "boot" => fs::write(
                root.path().join("after-rejected-boot-id"),
                "b955535e-9d45-45ee-a374-6940361c7074",
            )
            .unwrap(),
            "unreachable" => fs::write(root.path().join("reject-identity-read"), b"").unwrap(),
            _ => unreachable!(),
        }
        let mut b = backend(&url);
        b.transfer_root = root.path().join("journal");
        let source = Resource::local(&plan.runtime, "dev", 42).unwrap();
        b.apps().unwrap().local(&source, 8080, 9, 17).unwrap();
        let result = finished(b.move_machine(plan, &mut |_| {}).unwrap());
        let error = result.error.as_deref().unwrap();
        assert!(error.contains("SSH agent forwarding"), "{case}: {error}");
        assert!(error.contains("remain suspended"), "{case}: {error}");
        assert!(b.apps().unwrap().saved_apps()[0].held, "{case}");
        assert_eq!(journal(&b.transfer_root).error, result.error);
        assert!(result.checkpoint_id.is_none());
        assert!(result.machine_id.is_none());
        join.join().unwrap();
        assert_eq!(requests.try_iter().count(), 3);
        let commands = fs::read_to_string(root.path().join("commands")).unwrap();
        assert!(
            commands
                .lines()
                .all(|c| matches!(c, "status" | "exec" | "pause" | "checkpoint-requirements")),
            "{case}: {commands}"
        );
        assert_eq!(commands.lines().filter(|c| *c == "pause").count(), 1);
    }
}
