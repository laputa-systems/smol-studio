use super::*;
use transfer::Continuation;

fn owned(root: &Path, url: &str, stage: &str, machine: bool) -> (Backend, Record) {
    let plan = fixture(root, url);
    fs::copy(root.join("paused.json"), root.join("status.json")).unwrap();
    let mut record = Record::new(plan);
    record.stage = stage.into();
    record.checkpoint_file = Some(root.join("saved.checkpoint"));
    record.checkpoint_id = Some("ckpt-owned".into());
    record.machine_id = machine.then(|| "mach-owned".into());
    record.error = Some("Original request interrupted".into());
    let mut b = backend(url);
    b.transfer_root = root.join("journal");
    Journal::create_in(b.transfer_root.clone(), &mut record).unwrap();
    (b, record)
}
fn machine(state: &str) -> String {
    json!({"id":"mach-owned","name":"cloud-dev","state":state,"ready":state=="started"}).to_string()
}
fn inspected(event: Event) -> transfer::Recovery {
    match event {
        Event::MoveInspected(r) => *r,
        _ => panic!("inspection result missing"),
    }
}

#[test]
fn interrupted_start_uses_the_owned_machine_and_saves_completion() {
    let root = tempfile::tempdir().unwrap();
    let (url, requests, join) = server(vec![
        (200, identity("t-team")),
        (200, machine("stopped")),
        (200, checkpoint().to_string()),
        (204, String::new()),
        (200, machine("started")),
    ]);
    let (mut b, saved) = owned(root.path(), &url, "Starting cloud machine", true);
    let record = finished(b.continue_move(&saved.id, &mut |_| {}).unwrap());
    assert!(record.complete);
    assert!(record.error.is_none());
    assert_eq!(record.machine_id, saved.machine_id);
    assert!(journal(&b.transfer_root).complete);
    join.join().unwrap();
    let rows: Vec<_> = requests.try_iter().collect();
    requests_scoped(&rows);
    assert_eq!(rows.iter().filter(|r| r.starts_with("POST ")).count(), 1);
    assert!(rows[3].starts_with("POST /v1/machines/mach-owned/start?"));
}

#[test]
fn lost_start_reply_observes_readiness_without_repeating_start() {
    let root = tempfile::tempdir().unwrap();
    let (url, requests, join) = server(vec![
        (200, identity("t-team")),
        (200, machine("started")),
        (200, checkpoint().to_string()),
        (200, machine("started")),
    ]);
    let (mut b, record) = owned(root.path(), &url, "Starting cloud machine", true);
    assert!(finished(b.continue_move(&record.id, &mut |_| {}).unwrap()).complete);
    join.join().unwrap();
    let rows: Vec<_> = requests.try_iter().collect();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|r| r.starts_with("GET ")));
    requests_scoped(&rows);
}

#[test]
fn ambiguous_restore_does_not_create_or_adopt_a_machine_by_name() {
    let root = tempfile::tempdir().unwrap();
    let (url, requests, join) = server(vec![
        (200, identity("t-team")),
        (200, checkpoint().to_string()),
    ]);
    let (mut b, record) = owned(root.path(), &url, "Restoring in cloud", false);
    let recovery = inspected(b.continue_move(&record.id, &mut |_| {}).unwrap());
    assert!(recovery.continuation.is_none());
    assert!(recovery.detail.contains("reply was lost"));
    assert!(journal(&b.transfer_root).machine_id.is_none());
    join.join().unwrap();
    let rows: Vec<_> = requests.try_iter().collect();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.starts_with("GET ")));
}

#[test]
fn validated_checkpoint_continues_once_and_records_new_machine_before_start() {
    let root = tempfile::tempdir().unwrap();
    let (url, requests, join) = server(vec![
        (200, identity("t-team")),
        (200, checkpoint().to_string()),
        (200, "[]".into()),
        (201, machine("stopped")),
        (204, String::new()),
        (200, machine("started")),
    ]);
    let (mut b, record) = owned(root.path(), &url, "Validating cloud checkpoint", false);
    let saved = b.transfer_root.clone();
    assert!(
        finished(
            b.continue_move(&record.id, &mut |stage| {
                if stage == "Starting cloud machine" {
                    assert_eq!(journal(&saved).machine_id.as_deref(), Some("mach-owned"));
                }
            })
            .unwrap()
        )
        .complete
    );
    join.join().unwrap();
    let rows: Vec<_> = requests.try_iter().collect();
    assert_eq!(rows.len(), 6);
    requests_scoped(&rows);
    assert!(rows[3].starts_with("POST /v1/checkpoints/ckpt-owned/restore "));
    assert!(rows[3].contains("\"mode\":\"blocked\""));
}

#[test]
fn continue_rechecks_local_state_instead_of_using_stale_inspection() {
    let root = tempfile::tempdir().unwrap();
    let (url, requests, join) = server(vec![
        (200, identity("t-team")),
        (200, machine("stopped")),
        (200, checkpoint().to_string()),
        (200, identity("t-team")),
        (200, machine("stopped")),
        (200, checkpoint().to_string()),
    ]);
    let (mut b, record) = owned(root.path(), &url, "Starting cloud machine", true);
    assert_eq!(
        inspected(b.inspect_move(&record.id).unwrap()).continuation,
        Some(Continuation::Start)
    );
    // A live process contradicts the stale DB state even if the saved path matches.
    let path = root.path().join("status.json");
    let mut status: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    status["pid"] = 99.into();
    status["running"] = true.into();
    fs::write(path, status.to_string()).unwrap();
    let recovery = inspected(b.continue_move(&record.id, &mut |_| {}).unwrap());
    assert!(recovery.continuation.is_none());
    assert!(recovery.detail.contains("changed or resumed"));
    assert!(!journal(&b.transfer_root).complete);
    join.join().unwrap();
    assert!(requests.try_iter().all(|r| r.starts_with("GET ")));
}

#[test]
fn account_change_cannot_recover_another_accounts_saved_resources() {
    let root = tempfile::tempdir().unwrap();
    let (url, requests, join) = server(vec![(200, identity("another-account"))]);
    let (mut b, record) = owned(root.path(), &url, "Starting cloud machine", true);
    assert!(
        b.continue_move(&record.id, &mut |_| {})
            .err()
            .unwrap()
            .contains("original account")
    );
    join.join().unwrap();
    assert_eq!(requests.try_iter().count(), 1);
}

#[test]
fn local_resume_during_cloud_start_is_reported_without_destroying_either_copy() {
    let root = tempfile::tempdir().unwrap();
    let (url, requests, join) = server(vec![
        (200, identity("t-team")),
        (200, machine("stopped")),
        (200, checkpoint().to_string()),
        (204, String::new()),
        (200, machine("started")),
    ]);
    let (mut b, record) = owned(root.path(), &url, "Starting cloud machine", true);
    let result = finished(
        b.continue_move(&record.id, &mut |stage| {
            if stage == "Checking cloud readiness" {
                let path = root.path().join("status.json");
                let mut status: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                status["running"] = true.into();
                fs::write(path, status.to_string()).unwrap();
            }
        })
        .unwrap(),
    );
    assert!(!result.complete);
    assert!(result.error.unwrap().contains("changed or resumed"));
    assert_eq!(
        journal(&b.transfer_root).machine_id.as_deref(),
        Some("mach-owned")
    );
    join.join().unwrap();
    let rows: Vec<_> = requests.try_iter().collect();
    assert_eq!(rows.len(), 5);
    assert!(rows.iter().all(|r| !r.starts_with("DELETE ")));
    assert!(
        !fs::read_to_string(root.path().join("commands"))
            .unwrap()
            .contains("resume")
    );
}

#[test]
fn recovery_loads_legacy_identity_and_refuses_path_or_record_mismatch() {
    let root = tempfile::tempdir().unwrap();
    let (b, record) = owned(
        root.path(),
        "http://127.0.0.1:9",
        "Starting cloud machine",
        true,
    );
    let path = b.transfer_root.join(&record.id).join("record.json");
    let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    value.as_object_mut().unwrap().remove("id");
    fs::write(&path, value.to_string()).unwrap();
    let (_, loaded) = Journal::load(b.transfer_root.clone(), &record.id).unwrap();
    assert_eq!(loaded.id, record.id);
    assert!(Journal::load(b.transfer_root.clone(), "../outside").is_err());
    value["id"] = "move-another".into();
    fs::write(&path, value.to_string()).unwrap();
    assert!(Journal::load(b.transfer_root, &record.id).is_err());
}

#[test]
fn history_and_open_work_signed_out_and_reload_the_selected_record() {
    let root = tempfile::tempdir().unwrap();
    let (mut b, original) = owned(
        root.path(),
        "http://127.0.0.1:9",
        "Starting cloud machine",
        true,
    );
    let mut newer = Record::new(original.plan.clone());
    newer.plan.account = "another-account".into();
    Journal::create_in(b.transfer_root.clone(), &mut newer).unwrap();
    let commands_before = fs::read(root.path().join("commands")).unwrap();
    b.session = None;
    b.cli = None;
    let history = match b.act(Action::ListMoves(0)).unwrap() {
        Event::MovesListed(h) => h,
        _ => panic!("history missing"),
    };
    assert_eq!(history.total, 2);
    assert!(history.entries.iter().any(|e| e.id == original.id));
    // Opening a row must load the current journal, not the list's cached record.
    let (journal, mut changed) = Journal::load(b.transfer_root.clone(), &original.id).unwrap();
    changed.error = Some("Changed after history was read".into());
    journal.save(&changed).unwrap();
    let loaded = match b.act(Action::LoadMove(original.id.clone())).unwrap() {
        Event::MoveLoaded(r) => r,
        _ => panic!("selected transfer missing"),
    };
    assert_eq!(loaded.id, original.id);
    assert_eq!(loaded.plan.account, "t-team");
    assert_eq!(
        loaded.error.as_deref(),
        Some("Changed after history was read")
    );
    assert_eq!(
        fs::read(root.path().join("commands")).unwrap(),
        commands_before
    );
    assert_eq!(super::journal(&b.transfer_root).id, newer.id);
}
