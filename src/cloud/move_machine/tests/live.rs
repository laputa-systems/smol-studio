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
    let browser = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();
    assert_eq!(
        browser.get(&bookmark).send().unwrap().text().unwrap(),
        "studio-handoff-app"
    );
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
    assert_eq!(
        browser.get(&bookmark).send().unwrap().text().unwrap(),
        "studio-handoff-app"
    );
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
    fs::write(root.join("proof.json"), serde_json::to_vec_pretty(&json!({"passed":true,"original_identity":identity(&original),"returned_identity":identity(&after),"same_app_url":bookmark,"idle_checkpoint":idle_checkpoint,"cloud_held":true,"cloud_machine":machine,"return_name":returned.plan.local_name,"move_id":saved.id,"return_id":returned.id})).unwrap()).unwrap();
    eprintln!(
        "Verified original boot and process, advancing counter, stable app URL in both directions, and cloud manual hold"
    );
}
