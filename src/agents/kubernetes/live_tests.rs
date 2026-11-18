use super::*;

#[test]
#[ignore = "requires SMOL_TEST_KUBE_RUNTIME, a hypervisor and an unused SMOL_TEST_KUBE_AGENT_NAME prefixed studio-agent-probe-"]
fn live_agent_cluster_lifecycle() {
    let runtime = Runtime {
        executable: std::env::var_os("SMOL_TEST_KUBE_RUNTIME")
            .expect("explicit test runtime")
            .into(),
        state_dir: None,
    };
    let name = std::env::var("SMOL_TEST_KUBE_AGENT_NAME").expect("explicit owned fixture name");
    assert!(name.starts_with("studio-agent-probe-"));
    backend::cluster_name(&name).unwrap();
    let cancel = AtomicBool::new(false);
    let baseline = Kubernetes::List.execute(&runtime, &cancel).unwrap();
    assert!(
        baseline["clusters"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["name"] != name),
        "never touch an existing cluster"
    );
    struct Cleanup<'a> {
        runtime: &'a Runtime,
        name: &'a str,
        armed: bool,
    }
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            if self.armed {
                let _ = backend::execute(
                    self.runtime,
                    &backend::Action::Delete(self.name.into()),
                    &AtomicBool::new(false),
                );
            }
        }
    }
    // The caller chooses a unique fixture name and owns cleanup even if create
    // fails after provisioning the VM; the baseline check precedes this guard.
    let mut cleanup = Cleanup {
        runtime: &runtime,
        name: &name,
        armed: true,
    };
    let selected = |action| {
        parse(
            "studio_kubernetes_cluster",
            json!({"name":name,"action":action}),
        )
        .unwrap()
        .execute(&runtime, &cancel)
    };
    let assert_phase = |value: &Value, phase: &str| {
        assert_eq!(value["completed"], true);
        assert!(value["warning"].is_null(), "{value}");
        assert!(value["inventory_error"].is_null(), "{value}");
        assert!(
            value["clusters"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["name"] == name && c["phase"] == phase)
        );
    };
    let create = parse(
        "studio_create_kubernetes_cluster",
        json!({"name":name,"cpus":2,"memory_mib":2048,"storage_gib":4}),
    )
    .unwrap();
    eprintln!("Creating owned agent fixture {name}");
    assert_phase(&create.execute(&runtime, &cancel).unwrap(), "ready");
    assert!(create.execute(&runtime, &cancel).is_err());
    let inspect = selected("inspect").unwrap();
    assert_eq!(inspect["details"]["cluster"]["name"], name);
    assert!(inspect["details"]["resources_error"].is_null(), "{inspect}");
    assert!(!inspect.to_string().contains("client-key"));
    let logs = selected("logs").unwrap();
    assert!(!logs["text"].as_str().unwrap().is_empty());
    eprintln!("Stopping and restarting owned agent fixture");
    assert_phase(&selected("stop").unwrap(), "stopped");
    assert!(selected("host_access").is_err());
    assert_phase(&selected("start").unwrap(), "ready");
    let after = selected("inspect").unwrap();
    assert!(after["details"]["resources_error"].is_null(), "{after}");
    assert_eq!(
        inspect["details"]["cluster"]["endpoints"],
        after["details"]["cluster"]["endpoints"]
    );
    eprintln!("Deleting owned agent fixture");
    let deleted = selected("delete").unwrap();
    assert_eq!(deleted["completed"], true);
    assert!(deleted["warning"].is_null(), "{deleted}");
    assert_eq!(
        Kubernetes::List.execute(&runtime, &cancel).unwrap(),
        baseline
    );
    cleanup.armed = false;
}
