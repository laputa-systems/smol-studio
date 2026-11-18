//! Manual native integration: an explicitly owned cluster, private kubeconfig,
//! and the packaged client; never the user's default host configuration.
use super::*;

#[test]
#[ignore = "requires a pre-created studio-host-probe cluster, SMOL_TEST_KUBE_RUNTIME, SMOL_TEST_KUBE_CLUSTER and SMOL_TEST_KUBECTL; restarts only that owned fixture"]
fn managed_host_tools_survive_native_cluster_restart() {
    let name = std::env::var("SMOL_TEST_KUBE_CLUSTER").expect("owned cluster name");
    assert!(name.starts_with("studio-host-probe-"));
    crate::kubernetes::cluster_name(&name).unwrap();
    let runtime = Runtime {
        executable: std::env::var_os("SMOL_TEST_KUBE_RUNTIME")
            .expect("fixture runtime")
            .into(),
        state_dir: None,
    };
    let kubectl = PathBuf::from(std::env::var_os("SMOL_TEST_KUBECTL").expect("packaged kubectl"));
    let stop = AtomicBool::new(false);
    let mut fixture = Fixture::new(Some(
        "current-context: prod\ncontexts:\n- name: prod\n  context: {cluster: never-contact-this-placeholder}\n",
    ));
    fixture.identity = Identity::local(&fixture.store, &runtime, &name).unwrap();
    let credentials = export(&runtime, &name, &fixture.store, &stop).unwrap();
    let selected = fixture.apply(&credentials, true);
    let context = selected.current.clone();
    let client = |args: &[&str]| {
        let mut command = std::process::Command::new(&kubectl);
        command
            .arg("--kubeconfig")
            .arg(&fixture.path)
            .args(["--context", &context, "--request-timeout=15s"])
            .args(args);
        crate::runtime::capture(&mut command, Duration::from_secs(30), 1024 * 1024, &stop).unwrap()
    };
    assert_eq!(client(&["get", "--raw=/readyz"]), b"ok");
    let namespace = format!("studio-host-proof-{}", std::process::id());
    client(&["create", "namespace", &namespace]);
    eprintln!("Host TLS and namespace creation verified");
    fixture
        .sources
        .select(&selected.selection("prod").unwrap())
        .unwrap();
    for verb in ["stop", "start"] {
        let mut command = runtime
            .command_args(
                ["kubernetes", verb, &name]
                    .into_iter()
                    .map(Into::into)
                    .collect(),
            )
            .unwrap();
        crate::runtime::capture(&mut command, Duration::from_secs(420), 1024 * 1024, &stop)
            .unwrap();
        eprintln!("Owned cluster {verb} completed");
    }
    // The public CLI persists explicitly reserved ports, so users can restart
    // through the CLI while Studio is closed and keep the existing connection.
    assert_eq!(client(&["get", "--raw=/readyz"]), b"ok");
    let renewed = export(&runtime, &name, &fixture.store, &stop).unwrap();
    assert_eq!(renewed.server, credentials.server);
    let updated = fixture.apply(&renewed, false);
    assert_eq!(
        updated.current, "prod",
        "restart must not steal the host context"
    );
    let value: Value =
        serde_json::from_slice(&client(&["get", "namespace", &namespace, "-o", "json"])).unwrap();
    assert_eq!(value["metadata"]["name"], namespace);
    client(&[
        "delete",
        "namespace",
        &namespace,
        "--wait=true",
        "--timeout=15s",
    ]);
    eprintln!("Host access survived external CLI restart and preserved the selected context");
}
