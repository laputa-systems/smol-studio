use super::*;

/// The fixture is an unmodified ARM Linux checkpoint containing two pinned
/// counter processes and an HTTP app; the control API is isolated and simulated.
#[test]
#[ignore = "requires the owned ARM Linux checkpoint and packaged native CLI via SMOL_STUDIO_RETURN_CHECKPOINT and SMOL_STUDIO_SETTINGS_CLI"]
fn arm_linux_execution_returns_through_the_packaged_macos_cli() {
    let artifact = std::path::PathBuf::from(
        std::env::var_os("SMOL_STUDIO_RETURN_CHECKPOINT").expect("owned ARM checkpoint"),
    );
    assert_eq!(
        returning::digest(&artifact).unwrap(),
        "5221f765a42336ddc0aec6399189ec35be625cbc9a04366a911cbdb0830e811f"
    );
    let mut source = machine();
    source["resources"] = json!({"cpus":2,"memoryMb":768});
    let server = Server::with_machine(fs::read(artifact).unwrap(), source);
    let root = tempfile::Builder::new()
        .prefix("ss-arm-return-")
        .tempdir_in("/tmp")
        .unwrap();
    let runtime = Runtime {
        executable: std::env::var_os("SMOL_STUDIO_SETTINGS_CLI")
            .expect("packaged CLI")
            .into(),
        state_dir: Some(root.path().join("state")),
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut backend = backend(&server.url);
    backend.transfer_root = root.path().join("transfers");
    let Event::ReturnPrepared(mut plan) = backend
        .prepare_return(runtime.clone(), "mach-work".into(), Some("team".into()))
        .unwrap()
    else {
        panic!("return review");
    };
    assert_eq!(plan.source.arch, "arm64");
    assert_eq!(server.count("POST "), 0, "review must not pause execution");
    plan.ports[0].host = port;
    let error = backend
        .return_machine(
            (*plan).clone(),
            &mut |_| {},
            &smol_cloud::blocking::StreamCancel::new(),
        )
        .err()
        .unwrap();
    assert!(error.contains(&port.to_string()), "{error}");
    assert_eq!(
        server.count("POST "),
        0,
        "an occupied port must not pause the source"
    );
    assert!(!backend.transfer_root.exists());
    drop(listener);
    eprintln!("Occupied local port rejected before cloud pause; retrying after releasing it");
    let client = backend.return_client(&plan).unwrap();
    let bookmark = backend
        .apps()
        .unwrap()
        .cloud(
            &crate::app_routes::Resource::Cloud {
                endpoint: plan.endpoint.clone(),
                account: plan.account.clone(),
                id: plan.source.id.clone(),
            },
            8080,
            &client,
        )
        .unwrap();
    struct Cleanup(Runtime);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = returning::run(
                &self.0,
                &Operation::Stop("work-local".into()),
                Duration::from_secs(30),
            );
            let _ = returning::run(
                &self.0,
                &Operation::Delete("work-local".into()),
                Duration::from_secs(30),
            );
        }
    }
    let cleanup = Cleanup(runtime.clone());
    let result = record(
        backend
            .return_machine(
                *plan,
                &mut |stage| eprintln!("{stage}"),
                &smol_cloud::blocking::StreamCancel::new(),
            )
            .unwrap(),
    );
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(result.phase, Phase::Complete);
    let sample = || {
        String::from_utf8(returning::run(&runtime, &Operation::Exec {
        name: "work-local".into(),
        command: "set -eu; for cpu in 0 1; do pid=$(cat /workspace/pid-$cpu); kill -0 $pid; echo $pid; cat /workspace/counter-$cpu; done; kill -0 $(cat /workspace/http-pid)".into(),
    }, Duration::from_secs(20)).unwrap()).unwrap().split_whitespace().map(|s| s.parse::<u64>().unwrap()).collect::<Vec<_>>()
    };
    let before = sample();
    thread::sleep(Duration::from_secs(2));
    let after = sample();
    assert_eq!(before.len(), 4);
    assert_eq!(after.len(), 4);
    assert_eq!(
        [before[0], before[2]],
        [64, 65],
        "original Linux process identities"
    );
    assert_eq!([after[0], after[2]], [64, 65]);
    assert!(after[1] > before[1] && after[3] > before[3]);
    let Event::AppOpened { url, .. } = backend
        .open_app(
            crate::app_routes::Request::Local {
                runtime: runtime.clone(),
                name: "work-local".into(),
                pid: result.local_pid,
                guest: 8080,
            },
            true,
        )
        .unwrap()
    else {
        panic!("returned app address");
    };
    assert_eq!(
        url, bookmark,
        "the saved cloud app address follows its local execution"
    );
    let browser = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();
    assert_eq!(
        browser.get(&url).send().unwrap().text().unwrap(),
        "studio-arm-multicpu"
    );
    eprintln!(
        "Linux processes 64 and 65 preserved; both counters advancing; returned app served at {url}"
    );
    drop(backend);
    drop(cleanup);
    let inventory = returning::run(&runtime, &Operation::Refresh, Duration::from_secs(20)).unwrap();
    assert!(crate::model::parse_machines(&inventory).unwrap().is_empty());
    eprintln!("owned native return inventory empty");
}
