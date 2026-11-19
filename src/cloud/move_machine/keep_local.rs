use super::*;
use crate::{app_routes::Resource, model::Operation, runtime::capture};
use std::sync::atomic::AtomicBool;

impl Backend {
    pub(in crate::cloud) fn keep_move_local(&mut self, id: &str) -> Result<Event> {
        // Only the durable pre-restore stages prove that cloud execution was
        // never requested. A missing machine ID alone is not that proof.
        let (journal, mut record) = Journal::load(self.transfer_root.clone(), id)?;
        if record.recovered_local_backup {
            return self.recover_local_backup(id);
        }
        if !record.can_keep_local() {
            return Err(
                "A cloud restore may already exist. Inspect both copies before resuming locally."
                    .into(),
            );
        }
        self.announce_transfer(
            transfer::TransferRecord::ToCloud(Box::new(record.clone())),
            "Checking local recovery",
        );
        let result = self.keep_local_stages(&journal, &mut record);
        if let Err(error) = result {
            record.error = Some(error);
            if let Err(save) = journal.save(&record) {
                record.error = Some(format!(
                    "{}\nCould not save recovery: {save}",
                    record.error.as_deref().unwrap()
                ));
            }
        }
        Ok(Event::MoveFinished(Box::new(record)))
    }

    pub(super) fn keep_local_stages(
        &mut self,
        journal: &Journal,
        record: &mut Record,
    ) -> Result<()> {
        let hold = self
            .apps
            .hold_local(&record.plan.runtime, &record.plan.source.name)?;
        self.hold_move_apps(record)?;
        if record.recovered_local_backup {
            self.hold_backup_apps(record)?;
        }
        let running = local_state(record)?;
        record.kept_local = true;
        record.stopped = true;
        record.error = None;
        record.stage = "Resuming locally".into();
        // Persist the terminal cloud decision BEFORE any local mutation. A
        // crash at any later point must not make cloud continuation possible.
        journal.save(record)?;
        if !running {
            capture(
                &mut record
                    .plan
                    .runtime
                    .command(&Operation::Resume(record.plan.source.name.clone()))?,
                Duration::from_secs(1800),
                1024 * 1024,
                &AtomicBool::new(false),
            )?;
        }
        if !local_state(record)? {
            return Err("The original machine is still paused. Retry Keep running locally after checking its status.".into());
        }
        let source = Resource::local(
            &record.plan.runtime,
            &record.plan.source.name,
            record.plan.source.created_at,
        )?;
        if record.recovered_local_backup {
            super::local_backup::verify_backup_execution(record)?;
            self.finish_backup_apps(record, &source)?;
        }
        self.apps()?.release(&source, &record.id)?;
        drop(hold);
        if record.recovered_local_backup {
            self.activate_backup_apps(record, &source)?;
        }
        record.stage = "Running locally".into();
        journal.save(record)
    }
}

/// A retry observes a successful resume whose reply was lost. Never substitute
/// a cold start or a machine that merely reuses the original name.
pub(super) fn local_state(record: &mut Record) -> Result<bool> {
    let bytes = capture(
        &mut record
            .plan
            .runtime
            .command(&Operation::ReadSettings(record.plan.source.name.clone()))?,
        Duration::from_secs(20),
        4 * 1024 * 1024,
        &AtomicBool::new(false),
    )?;
    let status: Value = decode(&bytes)?;
    if status["name"].as_str() != Some(&record.plan.source.name)
        || status["created_at"].as_u64() != Some(record.plan.source.created_at)
    {
        return Err("The original local machine was replaced or removed. Its saved app addresses were kept suspended.".into());
    }
    if status["state"].as_str() == Some("running")
        && status["running"].as_bool() == Some(true)
        && status["pid"]
            .as_u64()
            .is_some_and(|pid| pid > 0 && u32::try_from(pid).is_ok())
    {
        return Ok(true);
    }
    let checkpoint = status["paused_checkpoint"]
        .as_str()
        .map(std::path::PathBuf::from);
    if status["state"].as_str() == Some("paused")
        && status["running"].as_bool() == Some(false)
        && status.get("pid").is_some_and(Value::is_null)
        && let Some(checkpoint) = checkpoint
        && checkpoint.is_absolute()
        && checkpoint.is_file()
        && record
            .checkpoint_file
            .as_ref()
            .is_none_or(|saved| saved == &checkpoint)
    {
        // Pause may have succeeded before its reply/path reached the journal.
        record.checkpoint_file = Some(checkpoint);
        return Ok(false);
    }
    Err("The original machine is neither running nor paused at its saved checkpoint. Inspect it before retrying; recovery will not cold-start it.".into())
}
