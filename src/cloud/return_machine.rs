use super::move_machine::cloud_error;
use super::*;
use crate::{
    machine_return::{self as returning, Checkpoint, Journal, Phase, Plan, Record},
    model::Operation,
};

impl Backend {
    pub(super) fn check_retained_cloud_start(
        &mut self,
        tenant: Option<&str>,
        id: &str,
    ) -> Result<()> {
        let records = crate::machine_transfer::retained::cloud_sources(
            &self.transfer_root,
            &self.endpoint,
            tenant,
            id,
        )?;
        if records.is_empty() {
            return Ok(());
        }
        let identity: Identity = decode(&self.request(Method::GET, "/v1/me", tenant, None)?)?;
        let account = identity
            .tenant_id
            .ok_or("Cannot verify this machine's account.")?;
        if tenant.is_some_and(|tenant| tenant != account) {
            return Err(
                "Cloud returned a different account. Refresh before starting the machine.".into(),
            );
        }
        let records: Vec<_> = records
            .into_iter()
            .filter(|r| r.plan.account == account)
            .collect();
        if records.is_empty() {
            return Ok(());
        }
        let value: Value = decode(&self.request(
            Method::GET,
            &format!("/v1/machines/{}", segment(id)?),
            Some(&account),
            None,
        )?)?;
        if value["id"].as_str() != Some(id) || value["createdAt"].as_str().is_none() {
            return Err(
                "Cannot verify the retained cloud machine. Open Transfers before starting it."
                    .into(),
            );
        }
        if let Some(record) = records
            .iter()
            .find(|r| value["createdAt"].as_str() == Some(&r.plan.source.created_at))
        {
            return Err(format!(
                "This is the cloud copy retained by transfer {} to {} on this computer. Starting it could run an older copy alongside your local work. Open Transfers to continue an unfinished return, or use Move to cloud on the local environment to offload its latest work.",
                record.id, record.plan.local_name,
            ));
        }
        Ok(())
    }

    fn return_client(&mut self, plan: &Plan) -> Result<smol_cloud::blocking::Client> {
        if self.endpoint != plan.endpoint {
            return Err(
                "Sign in at the original cloud endpoint before returning this machine.".into(),
            );
        }
        let credentials = match &self.cli {
            Some(cli) => cli.clone(),
            None => Credentials::new(self.endpoint.clone(), self.token(false)?),
        };
        smol_cloud::blocking::Client::new(credentials)
            .and_then(|c| c.with_tenant(&plan.account))
            .map_err(cloud_error)
    }
    fn return_access(&mut self, account: Option<&str>) -> Result<Identity> {
        let identity: Identity = decode(&self.request(Method::GET, "/v1/me", account, None)?)?;
        if account.is_some_and(|a| identity.tenant_id.as_deref() != Some(a))
            || !identity.allows("machine:read")
            || !identity.allows("machine:create")
        {
            return Err("This account does not allow returning this machine.".into());
        }
        Ok(identity)
    }
    pub(super) fn prepare_return(
        &mut self,
        runtime: crate::runtime::Runtime,
        id: String,
        tenant: Option<String>,
    ) -> Result<Event> {
        self.check_retained_cloud_start(tenant.as_deref(), &id)?;
        if id.is_empty()
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        {
            return Err("Invalid cloud machine identity.".into());
        }
        let identity = self.return_access(tenant.as_deref())?;
        let account = identity
            .tenant_id
            .clone()
            .ok_or("This sign-in has no source account.")?;
        let value: Value = decode(&self.request(
            Method::GET,
            &format!("/v1/machines/{id}"),
            Some(&account),
            None,
        )?)?;
        if !matches!(value["state"].as_str(), Some("started" | "paused")) {
            return Err(
                "The cloud machine must be running or paused to return its saved execution.".into(),
            );
        }
        let source = returning::Source::read(&value, &id)?;
        let mut plan = Plan {
            runtime,
            ports: source
                .ports
                .iter()
                .map(|&port| crate::model::MachinePort {
                    guest: port,
                    host: port,
                    protocol: "tcp".into(),
                })
                .collect(),
            local_name: format!("{}-local", source.name.chars().take(48).collect::<String>()),
            source,
            account,
            account_label: identity.label().into(),
            endpoint: self.endpoint.clone(),
        };
        plan.validate()?;
        // A missing route or missing wake-policy field must fail before pause.
        let saved = self
            .return_client(&plan)?
            .saved_execution(&id)
            .map_err(cloud_error)?;
        if saved.machine_id != id {
            return Err("Cloud returned a different pause identity.".into());
        }
        let bytes = crate::runtime::capture(
            plan.runtime
                .command(&Operation::ImportCheckpoint {
                    name: plan.local_name.clone(),
                    path: std::env::temp_dir().join("checkpoint"),
                    transfer_id: "return-review".into(),
                    ports: plan.ports.clone(),
                })?
                .arg("--help"),
            Duration::from_secs(15),
            64 * 1024,
            &std::sync::atomic::AtomicBool::new(false),
        )?;
        if !String::from_utf8_lossy(&bytes).contains("--from") {
            return Err("Update the Smol CLI to import saved execution.".into());
        }
        plan.ports = returning::ports::suggest(&plan.source.ports)?;
        Ok(Event::ReturnPrepared(Box::new(plan)))
    }
    pub(super) fn return_machine(
        &mut self,
        plan: Plan,
        report: &mut dyn FnMut(String),
        cancel: &smol_cloud::blocking::StreamCancel,
    ) -> Result<Event> {
        plan.validate()?;
        self.check_retained_cloud_start(Some(&plan.account), &plan.source.id)?;
        self.return_access(Some(&plan.account))?;
        let client = self.return_client(&plan)?;
        check_source(&client, &plan)?;
        let saved = client
            .saved_execution(&plan.source.id)
            .map_err(cloud_error)?;
        if saved.machine_id != plan.source.id
            || !matches!(saved.state.as_str(), "started" | "paused")
        {
            return Err("The cloud machine changed after review.".into());
        }
        check_local_destination(&plan)?;
        let mut record = Record::new(plan);
        let journal = Journal::create(&self.transfer_root, &mut record)?;
        self.announce_transfer(
            crate::machine_transfer::TransferRecord::ToLocal(Box::new(record.clone())),
            "Preparing return",
        );
        let result = (|| {
            check_cancel(cancel)?;
            self.hold_return_apps(&record)?;
            stage(&mut record, &journal, report, Phase::Pausing)?;
            // Reasserting pause also holds an already idle-paused machine.
            client.pause(&record.plan.source.id).map_err(cloud_error)?;
            let saved = client
                .saved_execution(&record.plan.source.id)
                .map_err(cloud_error)?;
            if saved.machine_id != record.plan.source.id
                || saved.state != "paused"
                || saved.wake_on_request
            {
                return Err("Cloud did not confirm that this execution is held paused.".into());
            }
            let checkpoint = saved.checkpoint.ok_or(
                "Cloud has not linked the saved execution; inspect the source before retrying.",
            )?;
            if checkpoint.machine_id != record.plan.source.id
                || checkpoint.arch != record.plan.source.arch
            {
                return Err(
                    "Cloud returned a checkpoint for a different machine or architecture.".into(),
                );
            }
            record.checkpoint = Some(Checkpoint::from(&checkpoint));
            stage(&mut record, &journal, report, Phase::Waiting)?;
            self.return_stages(&mut record, &journal, report, cancel)
        })();
        finish(record, &journal, result, cancel)
    }
    pub(super) fn continue_return(
        &mut self,
        id: &str,
        report: &mut dyn FnMut(String),
        cancel: &smol_cloud::blocking::StreamCancel,
    ) -> Result<Event> {
        let (journal, mut record) = Journal::load(&self.transfer_root, id)?;
        record.plan.validate()?;
        self.return_access(Some(&record.plan.account))?;
        record.stopped = false;
        record.error = None;
        self.announce_transfer(
            crate::machine_transfer::TransferRecord::ToLocal(Box::new(record.clone())),
            "Checking return recovery",
        );
        let result = self.return_stages(&mut record, &journal, report, cancel);
        finish(record, &journal, result, cancel)
    }
    fn return_stages(
        &mut self,
        record: &mut Record,
        journal: &Journal,
        report: &mut dyn FnMut(String),
        cancel: &smol_cloud::blocking::StreamCancel,
    ) -> Result<()> {
        if record.phase == Phase::Complete {
            return Ok(());
        }
        let client = self.return_client(&record.plan)?;
        check_source(&client, &record.plan)?;
        self.hold_return_apps(record)?;
        check_cancel(cancel)?;
        if matches!(record.phase, Phase::Reviewed | Phase::Pausing) {
            return Err("The pause result was not saved. Inspect the cloud machine before starting another return; this request will not be replayed.".into());
        }
        if record.phase == Phase::Waiting {
            let deadline = Instant::now() + Duration::from_secs(1800);
            loop {
                check_cancel(cancel)?;
                let checkpoint = held_checkpoint(&client, record)?;
                match checkpoint.status.as_str() {
                    "available" if checkpoint.size_bytes > 0 => {
                        record.checkpoint = Some(Checkpoint::from(&checkpoint));
                        journal.save(record)?;
                        break;
                    }
                    "failed" | "deleting" => return Err("The cloud checkpoint could not be prepared. The source is still available for inspection.".into()),
                    _ if Instant::now() < deadline => thread::sleep(Duration::from_millis(250)),
                    _ => return Err("The checkpoint is still uploading. Continue this return later.".into()),
                }
            }
            stage(record, journal, report, Phase::Downloading)?;
        }
        if record.phase == Phase::Downloading {
            let checkpoint = held_checkpoint(&client, record)?;
            if journal.artifact().exists() {
                // A complete file can precede its journal update after a crash.
                // Without the saved hash, leave it for inspection, not overwrite.
                return Err("A downloaded file exists without a verified journal entry. Inspect this transfer before continuing.".into());
            }
            let mut last_progress = Instant::now();
            client
                .download_checkpoint_cancellable(
                    &checkpoint,
                    &journal.artifact(),
                    &mut |bytes, total| {
                        if bytes == total || last_progress.elapsed() >= Duration::from_millis(250) {
                            report(format!(
                                "Downloading saved execution · {:.1} / {:.1} MiB",
                                bytes as f64 / 1_048_576.0,
                                total as f64 / 1_048_576.0
                            ));
                            last_progress = Instant::now();
                        }
                    },
                    cancel,
                )
                .map_err(cloud_error)?;
            record.sha256 = Some(returning::digest(&journal.artifact())?);
            stage(record, journal, report, Phase::Downloaded)?;
        }
        check_cancel(cancel)?;
        held_checkpoint(&client, record)?;
        if record.phase == Phase::Downloaded {
            verify_artifact(record, journal)?;
            check_local_destination(&record.plan)?;
            stage(record, journal, report, Phase::Importing)?;
            returning::run(
                &record.plan.runtime,
                &Operation::ImportCheckpoint {
                    name: record.plan.local_name.clone(),
                    path: journal.artifact(),
                    transfer_id: record.id.clone(),
                    ports: record.plan.ports.clone(),
                },
                Duration::from_secs(1800),
            )?;
        }
        if record.phase == Phase::Importing {
            // A lost create reply may be observed, never blindly repeated.
            let local = returning::local_record(&record.plan)?;
            record.local_created_at = Some(returning::owned(record, &local)?);
            if local["state"] != "created" {
                return Err(
                    "The imported machine changed state. Inspect it before continuing.".into(),
                );
            }
            stage(record, journal, report, Phase::Imported)?;
        }
        if record.phase == Phase::Imported {
            check_cancel(cancel)?;
            held_checkpoint(&client, record)?;
            let local = returning::local_record(&record.plan)?;
            returning::owned(record, &local)?;
            if local["state"] != "created" {
                return Err("The local machine changed before its first start.".into());
            }
            // Leave the durable phase at Imported if another app has claimed
            // a reviewed port, so continuing can retry without another import.
            returning::ports::check(&record.plan.ports)?;
            stage(record, journal, report, Phase::Starting)?;
            returning::run(
                &record.plan.runtime,
                &Operation::Start(record.plan.local_name.clone()),
                Duration::from_secs(600),
            )?;
            let local = returning::local_record(&record.plan)?;
            returning::owned(record, &local)?;
            record.local_pid = local["pid"]
                .as_u64()
                .and_then(|p| u32::try_from(p).ok())
                .filter(|p| *p > 0);
            if local["state"] != "running" || record.local_pid.is_none() {
                return Err("The local start did not confirm a running machine.".into());
            }
            record.boot_id = Some(execution_sample(record)?.0);
            stage(record, journal, report, Phase::Verifying)?;
        }
        if record.phase == Phase::Starting {
            return Err("The local start reply was not saved. Inspect the local machine; this transfer will not start it a second time.".into());
        }
        if record.phase == Phase::Verifying {
            verify_local(record)?;
            verify_clock(record)?;
            verify_local(record)?;
            held_checkpoint(&client, record)?;
            self.finish_return_apps(record)?;
            stage(record, journal, report, Phase::Complete)?;
        }
        Ok(())
    }
}
fn check_source(client: &smol_cloud::blocking::Client, plan: &Plan) -> Result<()> {
    let current = client
        .machine_record(&plan.source.id)
        .map_err(cloud_error)?;
    if returning::Source::read(&current, &plan.source.id)? != plan.source {
        return Err("The cloud machine changed after review. Review its return again.".into());
    }
    Ok(())
}
fn check_local_destination(plan: &Plan) -> Result<()> {
    let bytes = returning::run(&plan.runtime, &Operation::Refresh, Duration::from_secs(20))?;
    let machines = crate::model::parse_machines(&bytes)?;
    if machines.iter().any(|m| m.name == plan.local_name) {
        return Err("A local machine already uses this name. Choose another name.".into());
    }
    returning::ports::check(&plan.ports)
}
fn held_checkpoint(
    client: &smol_cloud::blocking::Client,
    record: &Record,
) -> Result<smol_cloud::types::Checkpoint> {
    let saved = client
        .saved_execution(&record.plan.source.id)
        .map_err(cloud_error)?;
    if saved.machine_id != record.plan.source.id || saved.state != "paused" || saved.wake_on_request
    {
        return Err(
            "The cloud source is no longer held paused. Inspect both machines before continuing."
                .into(),
        );
    }
    let actual = saved
        .checkpoint
        .ok_or("The cloud source no longer has its saved execution.")?;
    let expected = record
        .checkpoint
        .as_ref()
        .ok_or("No checkpoint identity was saved.")?;
    if actual.machine_id != record.plan.source.id
        || actual.id != expected.id
        || actual.created_at != expected.created_at
        || actual.arch != expected.arch
        || (expected.size_bytes != 0 && actual.size_bytes != expected.size_bytes)
    {
        return Err("The cloud source points to a different saved execution.".into());
    }
    Ok(actual)
}
fn verify_artifact(record: &Record, journal: &Journal) -> Result<()> {
    let expected = record
        .sha256
        .as_ref()
        .ok_or("No download digest was saved.")?;
    if &returning::digest(&journal.artifact())? != expected {
        return Err("The downloaded execution changed. It will not be imported.".into());
    }
    Ok(())
}
fn verify_local(record: &Record) -> Result<()> {
    let local = returning::local_record(&record.plan)?;
    returning::owned(record, &local)?;
    if local["state"] != "running"
        || record.local_pid.is_none()
        || local["pid"].as_u64() != record.local_pid.map(u64::from)
    {
        return Err(
            "The local execution changed during verification. Inspect it before continuing.".into(),
        );
    }
    Ok(())
}
fn execution_sample(record: &Record) -> Result<(String, f64)> {
    let bytes = returning::run(
        &record.plan.runtime,
        &Operation::Exec {
            name: record.plan.local_name.clone(),
            command: "cat /proc/sys/kernel/random/boot_id; cat /proc/uptime".into(),
        },
        Duration::from_secs(20),
    )?;
    let text =
        std::str::from_utf8(&bytes).map_err(|_| "Cannot read restored execution identity.")?;
    let mut fields = text.split_whitespace();
    let boot = fields
        .next()
        .filter(|s| s.len() == 36 && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        .ok_or("Cannot read restored boot identity.")?;
    let time = fields
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite() && *n >= 0.0)
        .ok_or("Cannot verify the restored machine's clock.")?;
    Ok((boot.into(), time))
}
fn verify_clock(record: &Record) -> Result<()> {
    let expected = record
        .boot_id
        .as_deref()
        .ok_or("No restored boot identity was saved; inspect the local machine.")?;
    let (first_boot, first) = execution_sample(record)?;
    if first_boot != expected {
        return Err("The local machine rebooted after restore. This return cannot be reported as preserved execution.".into());
    }
    thread::sleep(Duration::from_millis(1100));
    let (second_boot, second) = execution_sample(record)?;
    if second_boot != expected {
        return Err("The local machine rebooted during verification.".into());
    }
    if second - first < 0.5 {
        return Err("The restored clock is not advancing. This runtime needs the checkpoint clock fix before this return can complete.".into());
    }
    Ok(())
}

fn check_cancel(cancel: &smol_cloud::blocking::StreamCancel) -> Result<()> {
    if cancel.is_cancelled() {
        Err("Return stopped; saved execution and machine identities have been kept.".into())
    } else {
        Ok(())
    }
}
fn stage(
    record: &mut Record,
    journal: &Journal,
    report: &mut dyn FnMut(String),
    phase: Phase,
) -> Result<()> {
    record.phase = phase;
    journal.save(record)?;
    report(phase.label().into());
    Ok(())
}
fn finish(
    mut record: Record,
    journal: &Journal,
    result: Result<()>,
    cancel: &smol_cloud::blocking::StreamCancel,
) -> Result<Event> {
    if let Err(error) = result {
        record.error = Some(error);
        record.stopped = cancel.is_cancelled();
    }
    if let Err(error) = journal.save(&record) {
        record.error = Some(format!(
            "{} Could not save transfer status: {error}",
            record.error.as_deref().unwrap_or("")
        ));
    }
    Ok(Event::ReturnFinished(Box::new(record)))
}

#[cfg(all(
    test,
    any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64")
    )
))]
mod tests;
