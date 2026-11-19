use super::*;

fn identity(account: &str) -> String {
    json!({"subject":"user","tenantId":account,"tenantStatus":"active","scopes":["machine:read","machine:exec"]}).to_string()
}

fn machine(id: &str, state: &str, ports: &[u16]) -> String {
    json!({"id":id,"state":state,"ready":state=="started","ports":ports.iter().map(|port|json!({"port":port})).collect::<Vec<_>>(),"idleAction":"pause"}).to_string()
}

fn seed(backend: &mut Backend, id: &str, guest: u16) -> Resource {
    let resource = Resource::Cloud {
        endpoint: backend.endpoint.clone(),
        account: "owner".into(),
        id: id.into(),
    };
    let client =
        smol_cloud::blocking::Client::new(Credentials::new(&backend.endpoint, "test-access"))
            .unwrap()
            .with_tenant("owner")
            .unwrap();
    let url = backend
        .apps()
        .unwrap()
        .cloud(&resource, guest, &client)
        .unwrap();
    backend.remember_cloud_app(
        AppRequest::Cloud {
            tenant: Some("owner".into()),
            id: id.into(),
            guest,
        },
        url,
    );
    resource
}

#[test]
fn a_failed_cloud_app_does_not_disconnect_unrelated_ports_or_environments() {
    for (case, status, response, keep_other_port) in [
        (
            "removed-port",
            200,
            machine("affected", "started", &[4000]),
            true,
        ),
        (
            "idle-paused",
            200,
            machine("affected", "paused", &[3000, 4000]),
            false,
        ),
        ("deleted", 404, "missing".into(), false),
        (
            "wrong-identity",
            200,
            machine("different", "started", &[3000, 4000]),
            false,
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let (endpoint, requests, worker) = crate::cloud::tests::server(vec![
            (200, identity("owner")),
            (status, response),
            (502, "owned fixture rejects WebSocket upgrade".into()),
        ]);
        let mut backend = crate::cloud::tests::backend(&endpoint);
        backend.transfer_root = root.path().join("transfers");
        backend.app_tenant = Some("owner".into());
        backend.app_account = Some("owner".into());
        seed(&mut backend, "affected", 3000);
        seed(&mut backend, "affected", 4000);
        seed(&mut backend, "peer", 3000);
        let feed = backend.apps.named_apps().subscribe();
        let before = feed.borrow().clone();
        assert_eq!(before.len(), 3);
        assert!(
            backend
                .open_app(
                    AppRequest::Cloud {
                        tenant: Some("owner".into()),
                        id: "affected".into(),
                        guest: 3000,
                    },
                    true
                )
                .is_err(),
            "{case}"
        );
        let current = feed.borrow().clone();
        let peer = before
            .iter()
            .find(|app| matches!(&app.resource,Resource::Cloud{id,..} if id=="peer"))
            .unwrap();
        assert!(
            peer.destination.live(),
            "{case}: unrelated environment was disconnected"
        );
        for app in &before {
            let Resource::Cloud { id, .. } = &app.resource else {
                unreachable!()
            };
            let expected_live = id == "peer" || (app.guest == 4000 && keep_other_port);
            assert_eq!(
                app.destination.live(),
                expected_live,
                "{case}: {id}:{}",
                app.guest
            );
            assert_eq!(
                current.iter().any(|row| row.url() == app.url()),
                expected_live,
                "{case}"
            );
            let status = backend
                .app_status
                .iter()
                .find(|row| row.url == app.legacy_url)
                .unwrap();
            assert_eq!(status.error.is_none(), expected_live, "{case}");
        }
        // Exercise the still-owned listener, not just inventory metadata.
        let parsed = reqwest::Url::parse(&peer.legacy_url).unwrap();
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .resolve(parsed.host_str().unwrap(), "127.0.0.1:0".parse().unwrap())
            .build()
            .unwrap();
        assert_eq!(
            client.get(&peer.legacy_url).send().unwrap().status(),
            502,
            "{case}"
        );
        worker.join().unwrap();
        let rows: Vec<_> = requests.try_iter().collect();
        assert_eq!(rows.len(), 3, "{case}");
        assert!(rows[2].starts_with("GET /v1/machines/peer/tunnel/3000 "));
        assert!(
            rows.iter().all(|row| row.starts_with("GET ")),
            "opening must never resume a paused machine"
        );
    }
}

#[test]
fn account_failures_still_revoke_every_saved_cloud_destination() {
    for replies in [
        vec![(200, identity("other"))],
        vec![(200, json!({"subject":"user","tenantId":"owner","tenantStatus":"active","scopes":["machine:read"]}).to_string())],
        vec![(200, identity("owner")), (403, "forbidden".into())],
    ] {
        let root = tempfile::tempdir().unwrap();
        let count = replies.len();
        let (endpoint, requests, worker) = crate::cloud::tests::server(replies);
        let mut backend = crate::cloud::tests::backend(&endpoint);
        backend.transfer_root = root.path().join("transfers");
        backend.app_tenant = Some("owner".into());
        backend.app_account = Some("owner".into());
        seed(&mut backend, "affected", 3000);
        seed(&mut backend, "peer", 3000);
        let feed = backend.apps.named_apps().subscribe();
        let before = feed.borrow().clone();
        assert!(backend.open_app(AppRequest::Cloud {
            tenant:Some("owner".into()), id:"affected".into(), guest:3000,
        }, true).is_err());
        assert!(feed.borrow().is_empty());
        assert!(before.iter().all(|app|!app.destination.live()));
        assert!(backend.app_status.iter().all(|status|status.error.is_some()));
        worker.join().unwrap();
        assert_eq!(requests.try_iter().count(), count);
    }
}

#[test]
fn a_changed_default_account_revokes_old_routes_before_opening_the_new_one() {
    let root = tempfile::tempdir().unwrap();
    let (endpoint, requests, worker) = crate::cloud::tests::server(vec![
        (200, identity("new-owner")),
        (200, machine("new-machine", "started", &[3000])),
    ]);
    let mut backend = crate::cloud::tests::backend(&endpoint);
    backend.transfer_root = root.path().join("transfers");
    backend.app_account = Some("owner".into());
    backend.app_tenant = None;
    seed(&mut backend, "old-machine", 3000);
    let feed = backend.apps.named_apps().subscribe();
    let old = feed.borrow()[0].clone();
    backend
        .open_app(
            AppRequest::Cloud {
                tenant: None,
                id: "new-machine".into(),
                guest: 3000,
            },
            true,
        )
        .unwrap();
    assert!(!old.destination.live());
    let current = feed.borrow().clone();
    assert_eq!(current.len(), 1);
    assert!(
        matches!(&current[0].resource, Resource::Cloud {account,id,..} if account=="new-owner" && id=="new-machine")
    );
    assert_eq!(backend.app_account.as_deref(), Some("new-owner"));
    worker.join().unwrap();
    let rows: Vec<_> = requests.try_iter().collect();
    assert_eq!(rows.len(), 2);
    assert!(rows[1].to_lowercase().contains("smol-tenant: new-owner"));
}

#[test]
fn invalid_app_arguments_do_not_revoke_verified_destinations() {
    let root = tempfile::tempdir().unwrap();
    let mut backend = crate::cloud::tests::backend("http://127.0.0.1:9");
    backend.transfer_root = root.path().join("transfers");
    backend.app_tenant = Some("owner".into());
    backend.app_account = Some("owner".into());
    seed(&mut backend, "ready", 3000);
    let feed = backend.apps.named_apps().subscribe();
    let original = feed.borrow()[0].clone();
    for (tenant, id, guest) in [
        ("owner", "../invalid", 3000),
        ("../invalid", "ready", 3000),
        ("owner", "ready", 0),
    ] {
        assert!(
            backend
                .open_app(
                    AppRequest::Cloud {
                        tenant: Some(tenant.into()),
                        id: id.into(),
                        guest
                    },
                    true
                )
                .is_err()
        );
        assert!(original.destination.live());
        assert_eq!(feed.borrow().len(), 1);
        assert_eq!(backend.app_account.as_deref(), Some("owner"));
    }
}
