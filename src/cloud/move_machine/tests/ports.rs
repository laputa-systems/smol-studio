use super::*;

fn with_ports(root: &Path, url: &str) -> Plan {
    let mut plan = fixture(root, url);
    for name in ["status.json", "paused.json"] {
        let path = root.join(name);
        let mut status: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        status["ports"] = json!(2);
        status["port_mappings"] = json!([
            {"host":18080,"guest":8080,"protocol":"tcp"},
            {"host":18081,"guest":8080,"protocol":"tcp"}
        ]);
        fs::write(path, status.to_string()).unwrap();
    }
    plan.source = transfer::source(&plan.runtime, "dev").unwrap();
    plan
}
fn app(state: &str, ports: &[u16]) -> String {
    json!({"id":"mach-owned","idleAction":"pause","state":state,"ready":state=="started",
        "ports":ports.iter().map(|p| json!({"port":p,"hostPort":20000})).collect::<Vec<_>>(),
        "url":"https://app.example.test/"})
    .to_string()
}

#[test]
fn move_preserves_guest_ports_and_records_a_browser_url_after_readiness() {
    let root = tempfile::tempdir().unwrap();
    let (objects, _, object_join) = server(vec![(200, String::new())]);
    let (url, requests, join) = server(vec![
        (200, identity("t-team")),
        format_supported(),
        (200, "[]".into()),
        (201, upload(&objects)),
        (200, checkpoint().to_string()),
        (201, app("stopped", &[])),
        (200, app("stopped", &[])),
        (200, app("stopped", &[8080])),
        (200, app("started", &[8080])),
        (200, app("started", &[8080])),
        (200, execution()),
        (200, app("started", &[8080])),
        (200, json!({"subject":"test","tenantId":"t-team","tenantStatus":"active","scopes":["machine:read","machine:exec"]}).to_string()),
    ]);
    let plan = with_ports(root.path(), &url);
    let mut b = backend(&url);
    b.transfer_root = root.path().join("journal");
    let saved = b.transfer_root.clone();
    let source = crate::app_routes::Resource::local(&plan.runtime, "dev", 42).unwrap();
    let private_url = b.apps().unwrap().local(&source, 8080, 18080, 17).unwrap();
    let apps = b.apps.clone();
    let addresses = b.transfer_root.with_file_name("app-routes.json");
    let record = finished(
        b.move_machine(plan, &mut |stage| {
            if stage == "Uploading saved execution" || stage == "Starting cloud machine" {
                let mut routes = apps.load(addresses.clone()).unwrap();
                assert!(routes.saved_apps()[0].held);
                assert!(routes.local(&source, 8080, 18080, 17).is_err());
            }
            if stage == "Publishing app ports" {
                assert_eq!(journal(&saved).machine_id.as_deref(), Some("mach-owned"));
            }
        })
        .unwrap(),
    );
    assert!(record.complete, "{:?}", record.error);
    assert!(record.ports_configured);
    assert_eq!(record.app_url.as_deref(), Some("https://app.example.test/"));
    assert_eq!(journal(&saved).app_url, record.app_url);
    let routes = b.apps().unwrap().saved_apps();
    assert_eq!(routes.len(), 1);
    assert_eq!(routes[0].url, private_url);
    assert!(!routes[0].held);
    assert!(
        matches!(&routes[0].resource, crate::app_routes::Resource::Cloud { account, id, .. }
        if account == "t-team" && id == "mach-owned")
    );
    assert_eq!(b.app_status[0].url, private_url);
    assert!(
        b.app_check.is_some(),
        "transferred app must also renew in the background"
    );
    join.join().unwrap();
    object_join.join().unwrap();
    let rows: Vec<_> = requests.try_iter().collect();
    requests_scoped(&rows);
    assert!(rows[7].starts_with("PUT /v1/machines/mach-owned/ports "));
    assert_eq!(
        serde_json::from_str::<Value>(rows[7].split("\r\n\r\n").nth(1).unwrap()).unwrap(),
        json!({"ports":[{"port":8080}]})
    );
    assert!(rows[8].starts_with("POST /v1/checkpoints/ckpt-owned/restores/"));
    assert!(
        rows[8]
            .split("\r\n")
            .next()
            .unwrap()
            .ends_with("/start HTTP/1.1")
    );
}

#[test]
fn failed_port_publication_retains_ownership_without_starting() {
    let root = tempfile::tempdir().unwrap();
    let (objects, _, object_join) = server(vec![(200, String::new())]);
    let (url, requests, join) = server(vec![
        (200, identity("t-team")),
        format_supported(),
        (200, "[]".into()),
        (201, upload(&objects)),
        (200, checkpoint().to_string()),
        (201, app("stopped", &[])),
        (200, app("stopped", &[])),
        (403, "no access".into()),
    ]);
    let plan = with_ports(root.path(), &url);
    let mut b = backend(&url);
    b.transfer_root = root.path().join("journal");
    let record = finished(b.move_machine(plan, &mut |_| {}).unwrap());
    assert!(!record.complete);
    assert!(!record.ports_configured);
    assert!(record.error.is_some());
    assert_eq!(record.stage, "Publishing app ports");
    assert_eq!(
        journal(&b.transfer_root).machine_id.as_deref(),
        Some("mach-owned")
    );
    transfer::ensure_paused(&record.plan, record.checkpoint_file.as_deref().unwrap()).unwrap();
    join.join().unwrap();
    object_join.join().unwrap();
    assert!(!requests.try_iter().any(|row| row.contains("/start ")));
}

fn interrupted(root: &Path, url: &str, configured: bool) -> (Backend, Record) {
    let plan = with_ports(root, url);
    fs::copy(root.join("paused.json"), root.join("status.json")).unwrap();
    let mut record = Record::new(plan);
    record.boot_id = Some(BOOT.into());
    record.stage = "Publishing app ports".into();
    record.checkpoint_file = Some(root.join("saved.checkpoint"));
    record.checkpoint_id = Some("ckpt-owned".into());
    record.machine_id = Some("mach-owned".into());
    record.restore_request_id = Some("restore-owned".into());
    record.ports_configured = configured;
    let mut b = backend(url);
    b.transfer_root = root.join("journal");
    Journal::create_in(b.transfer_root.clone(), &mut record).unwrap();
    (b, record)
}

#[test]
fn lost_port_update_reply_is_reconciled_without_republishing() {
    let root = tempfile::tempdir().unwrap();
    let (url, requests, join) = server(vec![
        (200, identity("t-team")),
        (200, super::recovery::receipt(Some("ckpt-owned"))),
        (200, app("stopped", &[8080])),
        (200, checkpoint().to_string()),
        (200, app("stopped", &[8080])),
        (200, app("started", &[8080])),
        (200, app("started", &[8080])),
        (200, execution()),
        (200, app("started", &[8080])),
    ]);
    let (mut b, record) = interrupted(root.path(), &url, false);
    let recovered = finished(b.continue_move(&record.id, &mut |_| {}).unwrap());
    assert!(recovered.complete, "{:?}", recovered.error);
    assert!(recovered.ports_configured);
    assert_eq!(recovered.machine_id, record.machine_id);
    join.join().unwrap();
    let rows: Vec<_> = requests.try_iter().collect();
    requests_scoped(&rows);
    assert!(
        !rows
            .iter()
            .any(|r| r.starts_with("PUT ") || r.contains("/restore "))
    );
}

#[test]
fn recovery_does_not_overwrite_removed_or_edited_ports() {
    for ports in [vec![], vec![9090]] {
        let root = tempfile::tempdir().unwrap();
        let (url, requests, join) = server(vec![
            (200, identity("t-team")),
            (200, super::recovery::receipt(Some("ckpt-owned"))),
            (200, app("stopped", &[8080])),
            (200, checkpoint().to_string()),
            (200, app("stopped", &ports)),
        ]);
        let (mut b, record) = interrupted(root.path(), &url, true);
        let recovered = finished(b.continue_move(&record.id, &mut |_| {}).unwrap());
        assert!(!recovered.complete);
        assert!(recovered.error.unwrap().contains("ports changed"));
        join.join().unwrap();
        assert!(requests.try_iter().all(|r| r.starts_with("GET ")));
    }
}

#[test]
fn inspection_disables_continuation_when_the_cloud_ports_changed() {
    let root = tempfile::tempdir().unwrap();
    let (url, requests, join) = server(vec![
        (200, identity("t-team")),
        (200, super::recovery::receipt(Some("ckpt-owned"))),
        (200, app("stopped", &[9090])),
        (200, checkpoint().to_string()),
    ]);
    let (mut b, record) = interrupted(root.path(), &url, true);
    let Event::MoveInspected(recovery) = b.inspect_move(&record.id).unwrap() else {
        panic!("missing inspection")
    };
    assert!(recovery.continuation.is_none());
    assert!(recovery.detail.contains("ports changed"));
    join.join().unwrap();
    assert!(requests.try_iter().all(|r| r.starts_with("GET ")));
}

#[test]
fn transfer_journal_never_retains_a_token_bearing_app_link() {
    let root = tempfile::tempdir().unwrap();
    let mut response: Value = serde_json::from_str(&app("started", &[8080])).unwrap();
    response["url"] = json!("https://app.example.test/?token=must-not-persist");
    let (url, _, join) = server(vec![(200, response.to_string())]);
    let (mut b, mut record) = interrupted(root.path(), &url, true);
    b.capture_move_app(&mut record).unwrap();
    assert!(record.app_url.is_none());
    assert!(
        !serde_json::to_string(&record)
            .unwrap()
            .contains("must-not-persist")
    );
    join.join().unwrap();
}
