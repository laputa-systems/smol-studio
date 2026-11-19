use super::*;
use crate::{machine_return, model::Operation};

/// The fixture supplies only a disposable loopback control plane and fresh VM
/// directories; no installed account or default runtime state is consulted.
#[test]
#[ignore = "requires SMOL_STUDIO_OWNED_CONTROL_FIXTURE and an isolated real engine/control plane"]
fn live_roundtrip_recovers_idle_pause_and_keeps_one_app_address() {
    let fixture = std::path::PathBuf::from(
        std::env::var_os("SMOL_STUDIO_OWNED_CONTROL_FIXTURE").expect("owned fixture"),
    );
    let owned: Value = serde_json::from_slice(&fs::read(&fixture).unwrap()).unwrap();
    assert_eq!(owned["phase"], "ready");
    let root = std::path::PathBuf::from(owned["root"].as_str().unwrap());
    let endpoint = owned["endpoint"].as_str().unwrap();
    let parsed = reqwest::Url::parse(endpoint).unwrap();
    assert_eq!(parsed.scheme(), "http");
    assert_eq!(parsed.host_str(), Some("127.0.0.1"));
    let name = owned["name"].as_str().unwrap().to_owned();
    assert!(name.starts_with("studio-handoff-"));
    let account = owned["tenant"].as_str().unwrap().to_owned();
    let credentials = Credentials::new(
        endpoint,
        fs::read_to_string(root.join("account-key")).unwrap(),
    );
    let client = smol_cloud::blocking::Client::new(credentials.clone())
        .unwrap()
        .with_tenant(&account)
        .unwrap();
    assert!(client.machines().unwrap().is_empty(), "fresh account only");
    let local = Runtime {
        executable: owned["cli"].as_str().unwrap().into(),
        state_dir: Some(owned["source_root"].as_str().unwrap().into()),
    };
    let destination = Runtime {
        executable: local.executable.clone(),
        state_dir: Some(owned["return_root"].as_str().unwrap().into()),
    };
    assert!(!destination.state_dir.as_ref().unwrap().exists());
    assert!(!root.join("transfers").exists());
    let worker = || {
        let mut b = backend(endpoint);
        b.http = http_client().unwrap();
        b.cli = Some(credentials.clone());
        b.transfer_root = root.join("transfers");
        b
    };
    let mut b = worker();
    let Event::MovePrepared(plan) = b
        .prepare_move(local.clone(), name.clone(), Some(account.clone()))
        .unwrap()
    else {
        panic!("reviewed move")
    };
    assert_eq!(Some(plan.source.created_at), owned["created_at"].as_u64());
    let sample = |runtime: &Runtime, name: &str| {
        String::from_utf8(machine_return::run(runtime, &Operation::Exec { name: name.into(), command: "set -e; cat /proc/sys/kernel/random/boot_id; cat /workspace/transfer-pid; kill -0 $(cat /workspace/transfer-pid); cat /workspace/transfer-counter; cat /workspace/transfer-marker".into() }, Duration::from_secs(20)).unwrap()).unwrap()
    };
    let original = sample(&local, &name);
    fs::write(root.join("original-identity.txt"), &original).unwrap();
    let identity = |text: &str| text.lines().take(2).map(str::to_owned).collect::<Vec<_>>();
    let resource =
        crate::app_routes::Resource::local(&local, &name, plan.source.created_at).unwrap();
    let bookmark = b
        .apps()
        .unwrap()
        .local(
            &resource,
            8080,
            owned["local_port"].as_u64().unwrap() as u16,
            plan.source.pid.unwrap(),
        )
        .unwrap();
    let named = NamedApp::new(b.apps.named_apps());
    let browser = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();
    assert_eq!(
        browser.get(&bookmark).send().unwrap().text().unwrap(),
        "studio-handoff-app"
    );
    named.check(&bookmark);
    struct InterruptAfterCloudStart;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        b.move_machine(*plan, &mut |stage| {
            eprintln!("{stage}");
            if stage == "Verifying saved execution" {
                std::panic::panic_any(InterruptAfterCloudStart);
            }
        })
    }));
    match outcome {
        Err(reason) if reason.is::<InterruptAfterCloudStart>() => {}
        Err(reason) => std::panic::resume_unwind(reason),
        Ok(Ok(Event::MoveFinished(record))) => {
            panic!("move stopped at {}: {:?}", record.stage, record.error)
        }
        Ok(result) => panic!(
            "move did not reach planned interruption: {:?}",
            result.err()
        ),
    }
    let saved = journal(&b.transfer_root);
    let machine = saved
        .machine_id
        .as_deref()
        .expect("durable machine identity");
    let checkpoint = saved.checkpoint_id.as_deref().unwrap();
    let request = saved.restore_request_id.as_deref().unwrap();
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let state = client.machine(machine).unwrap().state;
        if state == "paused" {
            break;
        }
        assert!(
            matches!(state.as_str(), "started" | "pausing"),
            "unexpected cloud state {state}"
        );
        assert!(Instant::now() < deadline, "cloud idle pause deadline");
        thread::sleep(Duration::from_millis(500));
    }
    let paused = client.saved_execution(machine).unwrap();
    assert!(paused.wake_on_request, "idle pauses may wake on traffic");
    let idle_checkpoint = client
        .checkpoint_restore(checkpoint, request)
        .unwrap()
        .paused_checkpoint_id
        .unwrap();
    assert_ne!(idle_checkpoint, checkpoint);
    eprintln!("Cloud idled into a later saved checkpoint; recovering from the durable journal");
    let routes = b.apps.clone();
    b = worker();
    b.apps = routes;
    let moved = finished(
        b.continue_move(&saved.id, &mut |s| eprintln!("{s}"))
            .unwrap(),
    );
    assert!(moved.complete, "{:?}", moved.error);
    let retained = transfer::retained::check_local_start_in(
        &b.transfer_root,
        &local,
        &name,
        &std::sync::atomic::AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(retained.contains(&moved.id), "{retained}");
    assert_eq!(
        browser.get(&bookmark).send().unwrap().text().unwrap(),
        "studio-handoff-app"
    );
    named.check(&bookmark);
    let cloud_sample = client.exec(machine, &smol_cloud::types::Command {
        command: vec!["sh".into(), "-c".into(), "set -e; cat /proc/sys/kernel/random/boot_id; cat /workspace/transfer-pid; kill -0 $(cat /workspace/transfer-pid); before=$(cat /workspace/transfer-counter); sleep 2; after=$(cat /workspace/transfer-counter); test $after -gt $before; cat /workspace/transfer-marker".into()],
        timeout_seconds: Some(20), ..Default::default()
    }, Duration::from_secs(30)).unwrap();
    assert_eq!(cloud_sample.exit_code, Some(0));
    assert_eq!(
        identity(&String::from_utf8(cloud_sample.stdout_bytes()).unwrap()),
        identity(&original)
    );
    let Event::ReturnPrepared(mut plan) = b
        .prepare_return(destination.clone(), machine.into(), Some(account))
        .unwrap()
    else {
        panic!("reviewed return")
    };
    plan.local_name = format!("{name}-back");
    plan.ports[0].host = owned["return_port"].as_u64().unwrap() as u16;
    let returned = match b
        .return_machine(
            *plan,
            &mut |s| eprintln!("{s}"),
            &smol_cloud::blocking::StreamCancel::new(),
        )
        .unwrap()
    {
        Event::ReturnFinished(record) => *record,
        _ => panic!("return result"),
    };
    assert_eq!(
        returned.phase,
        machine_return::Phase::Complete,
        "{:?}",
        returned.error
    );
    let after = sample(&destination, &returned.plan.local_name);
    assert_eq!(identity(&after), identity(&original));
    thread::sleep(Duration::from_millis(2200));
    let later = sample(&destination, &returned.plan.local_name);
    assert!(
        later.lines().nth(2).unwrap().parse::<u64>().unwrap()
            > after.lines().nth(2).unwrap().parse::<u64>().unwrap()
    );
    assert_eq!(
        browser.get(&bookmark).send().unwrap().text().unwrap(),
        "studio-handoff-app"
    );
    named.check(&bookmark);
    let held = client.saved_execution(machine).unwrap();
    assert_eq!(held.state, "paused");
    assert!(
        !held.wake_on_request,
        "return must manually hold the cloud copy"
    );
    let response = browser
        .get(format!("{endpoint}/v1/machines/{machine}/connect/8080"))
        .bearer_auth(credentials.api_key())
        .send()
        .unwrap();
    assert_eq!(response.status().as_u16(), 503);
    assert_eq!(client.machine(machine).unwrap().state, "paused");
    for action in [MachineAction::Start, MachineAction::Resume] {
        let error = b
            .act(Action::Machine {
                tenant: Some(returned.plan.account.clone()),
                id: machine.into(),
                action,
            })
            .err()
            .expect("retained cloud source was started");
        assert!(error.contains(&returned.id), "{error}");
    }
    assert_eq!(client.machine(machine).unwrap().state, "paused");
    transfer::retained::check_local_start_in(
        &b.transfer_root,
        &destination,
        &returned.plan.local_name,
        &std::sync::atomic::AtomicBool::new(false),
    )
    .unwrap();
    named.check(&bookmark);
    fs::write(root.join("proof.json"), serde_json::to_vec_pretty(&json!({"passed":true,"original_identity":identity(&original),"returned_identity":identity(&after),"same_app_url":bookmark,"same_named_app_url":named.address,"idle_checkpoint":idle_checkpoint,"cloud_held":true,"local_source_guarded":true,"cloud_source_guarded":true,"cloud_machine":machine,"return_name":returned.plan.local_name,"move_id":saved.id,"return_id":returned.id})).unwrap()).unwrap();
    eprintln!(
        "Verified original boot and process, advancing counter, stable app URL in both directions, cloud manual hold, and retained-source start guards"
    );
}

/// Recover a deliberately older local backup only after cloud deletion is
/// confirmed, preserving bookmarks while excluding later cloud-only writes.
#[test]
#[ignore = "requires SMOL_STUDIO_OWNED_CONTROL_FIXTURE and an isolated real engine/control plane"]
fn live_deleted_cloud_recovers_original_local_backup_and_urls() {
    let fixture = std::path::PathBuf::from(
        std::env::var_os("SMOL_STUDIO_OWNED_CONTROL_FIXTURE").expect("owned fixture"),
    );
    let owned: Value = serde_json::from_slice(&fs::read(&fixture).unwrap()).unwrap();
    assert_eq!(owned["phase"], "ready");
    let root = std::path::PathBuf::from(owned["root"].as_str().unwrap());
    let endpoint = owned["endpoint"].as_str().unwrap();
    let parsed = reqwest::Url::parse(endpoint).unwrap();
    assert_eq!(parsed.scheme(), "http");
    assert_eq!(parsed.host_str(), Some("127.0.0.1"));
    let name = owned["name"].as_str().unwrap().to_owned();
    assert!(name.starts_with("studio-handoff-"));
    let account = owned["tenant"].as_str().unwrap().to_owned();
    let credentials = Credentials::new(
        endpoint,
        fs::read_to_string(root.join("account-key")).unwrap(),
    );
    let client = smol_cloud::blocking::Client::new(credentials.clone())
        .unwrap()
        .with_tenant(&account)
        .unwrap();
    assert!(client.machines().unwrap().is_empty(), "fresh account only");
    let local = Runtime {
        executable: owned["cli"].as_str().unwrap().into(),
        state_dir: Some(owned["source_root"].as_str().unwrap().into()),
    };
    assert!(!root.join("transfers").exists());
    let worker = || {
        let mut b = backend(endpoint);
        b.http = http_client().unwrap();
        b.cli = Some(credentials.clone());
        b.transfer_root = root.join("transfers");
        b
    };
    let mut b = worker();
    let Event::MovePrepared(plan) = b
        .prepare_move(local.clone(), name.clone(), Some(account.clone()))
        .unwrap()
    else {
        panic!("reviewed move")
    };
    assert_eq!(Some(plan.source.created_at), owned["created_at"].as_u64());
    let sample = |runtime: &Runtime, name: &str| {
        String::from_utf8(machine_return::run(runtime, &Operation::Exec { name: name.into(), command: "set -e; cat /proc/sys/kernel/random/boot_id; cat /workspace/transfer-pid; kill -0 $(cat /workspace/transfer-pid); cat /workspace/transfer-counter; cat /workspace/transfer-marker".into() }, Duration::from_secs(20)).unwrap()).unwrap()
    };
    let original = sample(&local, &name);
    fs::write(root.join("original-identity.txt"), &original).unwrap();
    let identity = |text: &str| text.lines().take(2).map(str::to_owned).collect::<Vec<_>>();
    let resource =
        crate::app_routes::Resource::local(&local, &name, plan.source.created_at).unwrap();
    let bookmark = b
        .apps()
        .unwrap()
        .local(
            &resource,
            8080,
            owned["local_port"].as_u64().unwrap() as u16,
            plan.source.pid.unwrap(),
        )
        .unwrap();
    let named = NamedApp::new(b.apps.named_apps());
    let browser = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();
    assert_eq!(
        browser.get(&bookmark).send().unwrap().text().unwrap(),
        "studio-handoff-app"
    );
    named.check(&bookmark);

    let moved = finished(
        b.move_machine(*plan, &mut |stage| eprintln!("{stage}"))
            .unwrap(),
    );
    assert!(moved.complete, "{:?}", moved.error);
    let machine = moved.machine_id.as_deref().unwrap();
    assert_eq!(
        browser.get(&bookmark).send().unwrap().text().unwrap(),
        "studio-handoff-app"
    );
    named.check(&bookmark);
    let changed = client.exec(machine, &smol_cloud::types::Command {
        command: vec!["sh".into(), "-c".into(), "set -e; printf later-cloud-work >/workspace/transfer-marker; printf cloud-only >/workspace/cloud-only; sync".into()],
        timeout_seconds: Some(20), ..Default::default()
    }, Duration::from_secs(30)).unwrap();
    assert_eq!(changed.exit_code, Some(0));
    client.delete(machine).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if client
            .deletion_status(machine)
            .is_ok_and(|proof| proof.machine_id == machine && proof.execution_gone)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "cloud execution deletion deadline"
        );
        thread::sleep(Duration::from_millis(250));
    }
    let Event::MoveInspected(review) = b.inspect_move(&moved.id).unwrap() else {
        panic!("backup review")
    };
    assert!(review.can_recover_local_backup, "{}", review.detail);
    assert!(
        review
            .detail
            .contains("changes made later in cloud will not be included")
    );
    let recovered = finished(b.act(Action::RecoverLocalBackup(moved.id.clone())).unwrap());
    assert_eq!(recovered.stage, "Running locally", "{:?}", recovered.error);
    assert!(recovered.error.is_none() && recovered.recovered_local_backup);
    let after = sample(&local, &name);
    assert_eq!(identity(&after), identity(&original));
    assert_eq!(after.lines().last(), Some("studio-handoff-data"));
    machine_return::run(
        &local,
        &Operation::Exec {
            name: name.clone(),
            command: "test ! -e /workspace/cloud-only".into(),
        },
        Duration::from_secs(10),
    )
    .unwrap();
    thread::sleep(Duration::from_millis(2200));
    let later = sample(&local, &name);
    assert!(
        later.lines().nth(2).unwrap().parse::<u64>().unwrap()
            > after.lines().nth(2).unwrap().parse::<u64>().unwrap()
    );
    assert_eq!(
        browser.get(&bookmark).send().unwrap().text().unwrap(),
        "studio-handoff-app"
    );
    named.check(&bookmark);
    assert!(client.machines().unwrap().is_empty());
    transfer::retained::check_local_start_in(
        &b.transfer_root,
        &local,
        &name,
        &std::sync::atomic::AtomicBool::new(false),
    )
    .unwrap();
    fs::write(root.join("proof.json"), serde_json::to_vec_pretty(&json!({
        "passed":true,"original_identity":identity(&original),"recovered_identity":identity(&after),
        "same_app_url":bookmark,"same_named_app_url":named.address,"cloud_machine":machine,
        "move_id":moved.id,"cloud_deletion_confirmed":true,"original_marker_restored":true,
        "later_cloud_file_excluded":true,"counter_advancing":true,"new_vm_created":false
    })).unwrap()).unwrap();
}

/// Exercise the production HTTPS gateway and SDK transport against the real
/// local and cloud VM destinations, using an ephemeral test CA and loopback
/// port instead of changing host trust or competing with an open desktop.
struct NamedApp {
    _gateway: crate::app_gateway::proxy::Gateway,
    feed: crate::app_gateway::machines::Feed,
    browser: reqwest::blocking::Client,
    canonical: String,
    address: String,
}
impl NamedApp {
    fn new(feed: crate::app_gateway::machines::Feed) -> Self {
        use crate::app_gateway::{
            certificates::{Authority, Error, SecretStore, Signer},
            proxy::{Gateway, Listener},
        };
        use zeroize::Zeroizing;
        #[derive(Default)]
        struct Memory(std::sync::Mutex<Option<Zeroizing<Vec<u8>>>>);
        impl SecretStore for Memory {
            fn load(&self) -> std::result::Result<Option<Zeroizing<Vec<u8>>>, Error> {
                Ok(self.0.lock().unwrap().clone())
            }
            fn save(&self, bytes: &[u8]) -> std::result::Result<(), Error> {
                *self.0.lock().unwrap() = Some(Zeroizing::new(bytes.to_vec()));
                Ok(())
            }
        }
        let name = feed.subscribe().borrow()[0].name.clone();
        let authority = Authority::open(Memory::default()).unwrap();
        let certificate = reqwest::Certificate::from_der(authority.certificate_der()).unwrap();
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        let (gateway, _containers, mut machines) = Gateway::start_with_machines(
            vec![Listener { socket, tls: true }],
            None,
            Signer::new(authority).unwrap(),
            feed.clone(),
            || {},
        )
        .unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(5), async {
                    while machines.state().apps.is_empty() {
                        assert!(
                            machines.changed().await,
                            "named gateway stopped before publishing"
                        );
                    }
                })
                .await
                .expect("named gateway publication deadline");
            });
        let browser = reqwest::blocking::Client::builder()
            .no_proxy()
            .add_root_certificate(certificate)
            .resolve(name.as_str(), address)
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap();
        Self {
            _gateway: gateway,
            feed,
            browser,
            canonical: format!("https://{}/", name.as_str()),
            address: format!("https://{}:{}/", name.as_str(), address.port()),
        }
    }
    fn check(&self, bookmark: &str) {
        assert_eq!(
            self.feed.wait_url(bookmark, Duration::from_secs(5)),
            self.canonical
        );
        let response = self.browser.get(&self.address).send().unwrap();
        assert!(
            response.status().is_success(),
            "named app status: {}",
            response.status()
        );
        assert_eq!(response.text().unwrap(), "studio-handoff-app");
    }
}
