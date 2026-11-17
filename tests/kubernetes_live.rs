use smol_studio::{
    kubernetes::{Action, Output, execute},
    runtime::Runtime,
};
use std::sync::atomic::AtomicBool;

#[test]
#[ignore = "requires the owned Studio GUI QA cluster and isolated SMOLVM_DATA_DIR"]
fn inspect_owned_cluster_and_export_private_credentials() {
    assert_eq!(
        std::env::var("SMOL_STUDIO_KUBERNETES_LIVE").as_deref(),
        Ok("1")
    );
    assert!(std::env::var_os("SMOLVM_DATA_DIR").is_some());
    let runtime = Runtime {
        executable: std::env::var_os("SMOL_STUDIO_KUBERNETES_TEST_CLI")
            .unwrap()
            .into(),
        state_dir: None,
    };
    let cancel = AtomicBool::new(false);
    let name = "studio-ui-owned".to_owned();
    let output = execute(
        &runtime,
        &Action::Refresh {
            selected: Some(name.clone()),
        },
        &cancel,
    )
    .unwrap();
    let Output::Snapshot {
        clusters,
        details: Some(details),
    } = output
    else {
        panic!("missing cluster snapshot")
    };
    assert!(clusters.iter().any(|c| c.name == name));
    assert!(details.cluster.ready());
    assert!(
        details
            .workloads
            .iter()
            .any(|p| p.namespace == "default" && p.name == "ui-demo" && p.ready == 1)
    );
    assert!(
        details
            .resources
            .iter()
            .any(|r| r.kind == "Ingress" && r.name == "ui-demo")
    );
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.json");
    execute(
        &runtime,
        &Action::Export {
            name: name.clone(),
            path: path.clone(),
        },
        &cancel,
    )
    .unwrap();
    assert!(
        execute(
            &runtime,
            &Action::Export {
                name: name.clone(),
                path: path.clone()
            },
            &cancel
        )
        .is_err()
    );
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(config["current-context"], "smol-studio-ui-owned");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap();
    let response = client
        .get(&details.cluster.endpoints["http"])
        .send()
        .unwrap();
    assert!(response.status().is_success());
    assert!(response.text().unwrap().contains("Welcome to nginx!"));
    let logs = execute(
        &runtime,
        &Action::Logs {
            name,
            workload: Some(("default".into(), "ui-demo".into(), "web".into())),
        },
        &cancel,
    )
    .unwrap();
    let Output::Logs(text) = logs else {
        panic!("missing pod logs")
    };
    assert!(text.contains("GET /"));
}
