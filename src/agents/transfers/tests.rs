use super::*;
use crate::runtime::Runtime;
fn record() -> TransferRecord {
    TransferRecord::ToCloud(Box::new(crate::machine_transfer::Record::new(
        crate::machine_transfer::Plan {
            runtime: Runtime {
                executable: "/private/cli".into(),
                state_dir: Some("/private/state".into()),
            },
            source: crate::machine_transfer::Source {
                name: "dev".into(),
                created_at: 1,
                pid: Some(2),
                state: "running".into(),
                cpus: 1,
                memory_mib: 512,
                branchable: false,
                mounts: 0,
                image: None,
                port_mappings: vec![],
            },
            account: "t-one".into(),
            account_label: "Team".into(),
            endpoint: "https://private-endpoint.invalid".into(),
            cloud_name: "cloud-dev".into(),
            outbound: false,
        },
    )))
}
#[test]
fn arguments_are_explicit_and_reject_ambiguous_destinations() {
    for value in [
        json!({"name":"dev"}),
        json!({"account":"team","name":"../dev"}),
        json!({"account":"team","name":"dev","destination_name":"bad--name"}),
        json!({"account":"team","name":"dev","endpoint":"https://elsewhere.invalid"}),
    ] {
        assert!(parse("studio_move_to_cloud", value).is_err());
    }
    assert!(parse("studio_move_to_local",json!({"account":"team","id":"m-one","ports":[{"guest":80,"host":8080},{"guest":443,"host":8080}]})).is_err());
    assert!(
        parse(
            "studio_move_to_local",
            json!({"account":"team","id":"m-one","ports":[{"guest":80,"host":0}]})
        )
        .is_err()
    );
    assert!(
        parse(
            "studio_transfer",
            json!({"account":"team","id":"../move-id","action":"continue"})
        )
        .is_err()
    );
    assert!(
        parse(
            "studio_transfer",
            json!({"account":"team","id":"m-id","action":"stop"})
        )
        .is_err()
    );
    assert!(matches!(
        parse(
            "studio_move_to_cloud",
            json!({"account":"team","name":"dev"})
        )
        .unwrap(),
        Transfer::ToCloud {
            outbound: false,
            ..
        }
    ));
}
#[test]
fn agent_history_does_not_export_runtime_paths_or_checkpoint_metadata() {
    let mut record = record();
    let TransferRecord::ToCloud(r) = &mut record else {
        unreachable!()
    };
    r.id = "move-owned".into();
    r.checkpoint_file = Some("/private/saved.checkpoint".into());
    r.boot_id = Some("private-boot-identity".into());
    let output = value(&record);
    assert_eq!(output["account"], "t-one");
    assert_eq!(output["id"], "move-owned");
    for private in [
        "/private",
        "private-endpoint",
        "private-boot-identity",
        "checkpoint_file",
        "runtime",
    ] {
        assert!(!output.to_string().contains(private));
    }
}

#[test]
fn local_backup_agent_action_and_status_distinguish_intent_from_completed_recovery() {
    assert!(matches!(
        parse(
            "studio_transfer",
            json!({"account":"team","id":"move-owned","action":"recover_local_backup"})
        )
        .unwrap(),
        Transfer::Saved {
            action: Action::RecoverLocalBackup,
            ..
        }
    ));
    let mut saved = record();
    let TransferRecord::ToCloud(r) = &mut saved else {
        unreachable!()
    };
    r.recovered_local_backup = true;
    r.kept_local = true;
    r.stage = "Resuming locally".into();
    r.error = Some("Resume reply lost".into());
    assert_eq!(value(&saved)["local_backup_recovery_started"], true);
    assert_eq!(value(&saved)["local_backup_recovered"], false);
    let TransferRecord::ToCloud(r) = &mut saved else {
        unreachable!()
    };
    r.stage = "Running locally".into();
    r.error = None;
    assert_eq!(value(&saved)["local_backup_recovered"], true);
}

#[test]
fn history_diagnostics_cannot_overflow_the_agent_frame() {
    let text = "\u{0001}".repeat(2 * 1024 * 1024);
    let history = History {
        entries: (0..25)
            .map(|i| crate::machine_transfer::HistoryEntry {
                id: format!("move-{i}"),
                record: Err(text.clone()),
            })
            .collect(),
        offset: 0,
        total: 25,
    };
    let response = history_value(&history);
    let envelope = json!({"content":[{"type":"text","text":response.to_string()}]});
    assert!(serde_json::to_vec(&envelope).unwrap().len() < 4 * 1024 * 1024);
    assert!(
        response["transfers"][0]["error"]
            .as_str()
            .unwrap()
            .contains("truncated")
    );
}
