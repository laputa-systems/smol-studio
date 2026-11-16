use super::*;

fn identity(account: &str) -> Value {
    json!({"subject":"user", "tenantId":account, "tenantStatus":"active", "scopes":["machine:read","machine:exec"]})
}
fn machine(id: &str) -> Value {
    json!({"id":id,"state":"started","ready":true,"ports":[{"port":3000}]})
}
fn fetch(url: &str) -> std::result::Result<reqwest::blocking::Response, reqwest::Error> {
    let parsed = reqwest::Url::parse(url).unwrap();
    Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .resolve(parsed.host_str().unwrap(), "127.0.0.1:0".parse().unwrap())
        .build()
        .unwrap()
        .get(url)
        .send()
}
fn seed(backend: &Backend, account: &str, id: &str) -> (Resource, String) {
    let resource = Resource::Cloud {
        endpoint: backend.endpoint.clone(),
        account: account.into(),
        id: id.into(),
    };
    let client =
        smol_cloud::blocking::Client::new(Credentials::new(&backend.endpoint, "seed-token"))
            .unwrap()
            .with_tenant(account)
            .unwrap();
    let url = backend
        .apps()
        .unwrap()
        .cloud(&resource, 3000, &client)
        .unwrap();
    (resource, url)
}

#[test]
fn maintenance_rotates_the_actual_tunnel_authorization_and_revocation_disconnects() {
    let root = tempfile::tempdir().unwrap();
    let (endpoint, requests, worker) = crate::cloud::tests::server(vec![
        (200, identity("owner").to_string()),
        (200, machine("machine-owned").to_string()),
        (502, "test rejects WebSocket upgrade".into()),
        (200, json!({"access_token":"rotated-access","refresh_token":"rotated-refresh","expires_in":3600}).to_string()),
        (200, identity("owner").to_string()),
        (200, json!([machine("machine-owned")]).to_string()),
        (502, "test rejects WebSocket upgrade".into()),
        (200, json!({"subject":"user","tenantId":"owner","tenantStatus":"active","scopes":["machine:read"]}).to_string()),
    ]);
    let mut backend = crate::cloud::tests::backend(&endpoint);
    backend.issuer = endpoint;
    backend.transfer_root = root.path().join("transfers");
    let Event::AppOpened { url, .. } = backend
        .open_app(
            AppRequest::Cloud {
                tenant: Some("owner".into()),
                id: "machine-owned".into(),
                guest: 3000,
            },
            true,
        )
        .unwrap()
    else {
        panic!("expected app")
    };
    assert_eq!(fetch(&url).unwrap().status(), 502);
    backend.session.as_mut().unwrap().expires_at = now();
    backend.maintain_cloud_apps();
    assert_eq!(backend.app_status[0].url, url);
    assert!(backend.app_status[0].error.is_none());
    assert_eq!(fetch(&url).unwrap().status(), 502);
    backend.maintain_cloud_apps();
    assert!(
        backend.app_status[0]
            .error
            .as_ref()
            .unwrap()
            .contains("cannot open")
    );
    assert!(
        fetch(&url).is_err(),
        "revoked route must close before contacting upstream"
    );
    worker.join().unwrap();
    let rows: Vec<_> = requests.try_iter().collect();
    assert_eq!(rows.len(), 8);
    assert!(rows[2].starts_with("GET /v1/machines/machine-owned/tunnel/3000 "));
    assert!(
        rows[2]
            .to_ascii_lowercase()
            .contains("authorization: bearer test-access")
    );
    assert!(rows[3].starts_with("POST /oauth/token "));
    assert!(rows[3].contains("refresh_token=test-refresh"));
    assert!(rows[6].starts_with("GET /v1/machines/machine-owned/tunnel/3000 "));
    assert!(
        rows[6]
            .to_ascii_lowercase()
            .contains("authorization: bearer rotated-access")
    );
    assert!(rows[6].to_ascii_lowercase().contains("smol-tenant: owner"));
    let stored = std::fs::read_to_string(root.path().join("app-routes.json")).unwrap();
    assert!(!stored.contains("access"));
    assert!(!stored.contains("refresh"));
    assert!(backend.app_check.unwrap() > Instant::now());
}

#[test]
fn account_snapshot_restores_saved_urls_but_never_transfer_holds_or_other_accounts() {
    let root = tempfile::tempdir().unwrap();
    let (endpoint, requests, worker) = crate::cloud::tests::server(vec![
        (200, identity("owner").to_string()),
        (200, "[]".into()),
        (
            200,
            json!([machine("ready"), machine("held"), machine("other-account")]).to_string(),
        ),
        (502, "test rejects WebSocket upgrade".into()),
    ]);
    let mut before = crate::cloud::tests::backend(&endpoint);
    before.transfer_root = root.path().join("transfers");
    let (ready_resource, ready) = seed(&before, "owner", "ready");
    let (held_resource, _) = seed(&before, "owner", "held");
    before
        .apps()
        .unwrap()
        .hold(&held_resource, "move-owned")
        .unwrap();
    seed(&before, "another", "other-account");
    drop(before);
    let mut backend = crate::cloud::tests::backend(&endpoint);
    backend.transfer_root = root.path().join("transfers");
    backend.snapshot(Some("owner".into())).unwrap();
    assert_eq!(backend.app_status.len(), 2);
    assert_eq!(backend.app_status[0].url, ready);
    assert!(backend.app_status[0].error.is_none());
    assert!(
        backend.app_status[1]
            .error
            .as_ref()
            .unwrap()
            .contains("transfer")
    );
    assert_eq!(fetch(&ready).unwrap().status(), 502);
    // Unbound saved ports may already belong to unrelated parallel fixtures;
    // do not send requests to them and accidentally consume those fixtures' replies.
    assert_eq!(
        backend.apps().unwrap().bound_apps(),
        vec![(ready_resource, 3000)]
    );
    worker.join().unwrap();
    assert_eq!(requests.try_iter().count(), 4);
    backend.act(Action::Logout).unwrap();
    assert!(fetch(&ready).is_err());
    assert!(backend.app_check.is_none());
    assert!(backend.app_status.is_empty());
}

#[test]
fn stopped_apps_retry_without_changing_their_address_and_empty_accounts_do_not_poll() {
    let root = tempfile::tempdir().unwrap();
    let (endpoint, requests, server) =
        crate::cloud::tests::server(vec![(502, "test rejects WebSocket upgrade".into())]);
    let mut backend = crate::cloud::tests::backend(&endpoint);
    backend.transfer_root = root.path().join("transfers");
    let owner: Identity = serde_json::from_value(identity("owner")).unwrap();
    backend.observe_cloud_apps(&owner, &[]).unwrap();
    assert!(backend.app_check.is_none());
    let (_, url) = seed(&backend, "owner", "ready");
    backend.observe_cloud_apps(&owner, &[]).unwrap();
    assert!(fetch(&url).is_err());
    assert!(
        backend.app_status[0]
            .error
            .as_ref()
            .unwrap()
            .contains("stopped")
    );
    assert!(backend.app_check.is_some());
    backend
        .observe_cloud_apps(&owner, &[serde_json::from_value(machine("ready")).unwrap()])
        .unwrap();
    assert_eq!(backend.app_status[0].url, url);
    assert!(backend.app_status[0].error.is_none());
    // An owned upstream refusal avoids platform-specific closed-port retry timing.
    assert_eq!(fetch(&url).unwrap().status(), 502);
    server.join().unwrap();
    let rows: Vec<_> = requests.try_iter().collect();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].starts_with("GET /v1/machines/ready/tunnel/3000 "));
    backend.select_app_account(Some("another")).unwrap();
    assert!(backend.app_check.is_none());
    assert!(fetch(&url).is_err());
}

#[test]
fn failed_renewal_suspends_traffic_and_successful_retry_keeps_the_saved_url() {
    let root = tempfile::tempdir().unwrap();
    let (endpoint, requests, worker) = crate::cloud::tests::server(vec![
        (503, "private diagnostic must not be shown".into()),
        (
            200,
            json!({"access_token":"recovered-access","expires_in":3600}).to_string(),
        ),
        (200, identity("owner").to_string()),
        (200, json!([machine("ready")]).to_string()),
        (502, "test rejects WebSocket upgrade".into()),
    ]);
    let mut backend = crate::cloud::tests::backend(&endpoint);
    backend.issuer = endpoint;
    backend.transfer_root = root.path().join("transfers");
    let (_, url) = seed(&backend, "owner", "ready");
    let owner: Identity = serde_json::from_value(identity("owner")).unwrap();
    backend
        .observe_cloud_apps(&owner, &[serde_json::from_value(machine("ready")).unwrap()])
        .unwrap();
    backend.session.as_mut().unwrap().expires_at = now();
    backend.maintain_cloud_apps();
    assert!(fetch(&url).is_err());
    assert!(
        backend.app_status[0]
            .error
            .as_ref()
            .unwrap()
            .contains("could not be renewed")
    );
    assert!(
        !backend.app_status[0]
            .error
            .as_ref()
            .unwrap()
            .contains("private diagnostic")
    );
    backend.maintain_cloud_apps();
    assert_eq!(backend.app_status[0].url, url);
    assert!(backend.app_status[0].error.is_none());
    assert_eq!(fetch(&url).unwrap().status(), 502);
    worker.join().unwrap();
    let rows: Vec<_> = requests.try_iter().collect();
    assert_eq!(rows.len(), 5);
    assert!(
        rows[4]
            .to_ascii_lowercase()
            .contains("authorization: bearer recovered-access")
    );
}

#[test]
fn occupied_saved_port_is_reported_without_replacement_and_other_endpoint_is_not_bound() {
    let root = tempfile::tempdir().unwrap();
    let mut before = crate::cloud::tests::backend("http://127.0.0.1:1");
    before.transfer_root = root.path().join("transfers");
    let (_, url) = seed(&before, "owner", "ready");
    let saved = std::fs::read(root.path().join("app-routes.json")).unwrap();
    drop(before);
    let port = reqwest::Url::parse(&url).unwrap().port().unwrap();
    let occupied = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    let mut backend = crate::cloud::tests::backend("http://127.0.0.1:1");
    backend.transfer_root = root.path().join("transfers");
    let owner: Identity = serde_json::from_value(identity("owner")).unwrap();
    let machines = [serde_json::from_value(machine("ready")).unwrap()];
    backend.observe_cloud_apps(&owner, &machines).unwrap();
    assert!(
        backend.app_status[0]
            .error
            .as_ref()
            .unwrap()
            .contains("busy")
    );
    assert_eq!(
        std::fs::read(root.path().join("app-routes.json")).unwrap(),
        saved
    );
    drop(occupied);
    // A parallel fixture can briefly acquire the released ephemeral port.
    // Maintenance retries the same address; test that recovery without assuming
    // the first observation after close owns the port on every platform.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        backend.observe_cloud_apps(&owner, &machines).unwrap();
        assert_eq!(backend.app_status[0].url, url);
        let Some(error) = &backend.app_status[0].error else {
            break;
        };
        assert!(
            error.contains("busy") && Instant::now() < deadline,
            "{error}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    backend.reset_cloud_apps().unwrap();
    backend.endpoint = "http://127.0.0.1:2".into();
    backend.observe_cloud_apps(&owner, &machines).unwrap();
    assert!(backend.app_status.is_empty());
    assert!(backend.app_check.is_none());
    assert!(fetch(&url).is_err());
}

#[test]
fn worker_restores_without_ui_actions_and_shutdown_closes_its_listener() {
    let root = tempfile::tempdir().unwrap();
    let (endpoint, requests, server) = crate::cloud::tests::server(vec![
        (200, identity("owner").to_string()),
        (200, json!([machine("ready")]).to_string()),
        (502, "test rejects WebSocket upgrade".into()),
    ]);
    let mut before = crate::cloud::tests::backend(&endpoint);
    before.transfer_root = root.path().join("transfers");
    let (_, url) = seed(&before, "owner", "ready");
    drop(before);
    let mut backend = crate::cloud::tests::backend(&endpoint);
    backend.transfer_root = root.path().join("transfers");
    backend.app_account = Some("owner".into());
    backend.app_tenant = Some("owner".into());
    backend.app_check = Some(Instant::now());
    let worker = CloudWorker::with_backend(|| {}, move || Ok(backend));
    let Event::CloudApps(statuses) = worker.events.recv_timeout(Duration::from_secs(3)).unwrap()
    else {
        panic!("background check must not impersonate a command response")
    };
    assert_eq!(statuses[0].url, url);
    assert!(statuses[0].error.is_none());
    assert_eq!(fetch(&url).unwrap().status(), 502);
    server.join().unwrap();
    assert_eq!(requests.try_iter().count(), 3);
    let address = std::net::SocketAddr::from((
        [127, 0, 0, 1],
        reqwest::Url::parse(&url).unwrap().port().unwrap(),
    ));
    let mut established = std::net::TcpStream::connect(address).unwrap();
    established
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    drop(worker);
    match std::io::Read::read(&mut established, &mut [0u8; 1]) {
        Ok(0) => {}
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
        result => panic!("worker did not close its established connection: {result:?}"),
    }
}
