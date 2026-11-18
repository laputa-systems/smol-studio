use super::*;

impl Backend {
    pub(in crate::cloud) fn remove_move_upload(&mut self, id: &str) -> Result<Event> {
        let (journal, mut record) = Journal::load(self.transfer_root.clone(), id)?;
        if !record.can_remove_upload() {
            return Err("This transfer may have restored a cloud machine; inspect its resources before cleanup.".into());
        }
        if self.endpoint != record.plan.endpoint {
            return Err(
                "Sign in at the original cloud endpoint before removing this upload.".into(),
            );
        }
        let identity: Identity =
            decode(&self.request(Method::GET, "/v1/me", Some(&record.plan.account), None)?)?;
        if identity.tenant_id.as_deref() != Some(&record.plan.account)
            || !identity.allows("machine:read")
            || !identity.allows("machine:delete")
        {
            return Err(
                "This sign-in cannot remove uploads in the transfer's original account.".into(),
            );
        }
        self.announce_transfer(
            transfer::TransferRecord::ToCloud(Box::new(record.clone())),
            "Removing saved upload",
        );
        let result = self.remove_owned_upload(&record);
        match result {
            Ok(()) => {
                record.upload_removed = true;
                record.stopped = true;
                record.error = None;
            }
            Err(e) => record.error = Some(e),
        }
        journal.save(&record)?;
        Ok(Event::MoveFinished(Box::new(record)))
    }

    fn remove_owned_upload(&mut self, record: &Record) -> Result<()> {
        let id = record
            .checkpoint_id
            .as_deref()
            .ok_or("No cloud upload ID was saved.")?;
        let client = self.transfer_client(&record.plan)?;
        match client.get_checkpoint(id) {
            Err(e) if e.status() == Some(404) => return Ok(()),
            Err(e) => return Err(cloud_error(e)),
            Ok(c) if c.id != id => {
                return Err("Cloud returned a different checkpoint identity.".into());
            }
            Ok(_) => {}
        }
        match client.delete_checkpoint(id) {
            Ok(()) => {}
            Err(e) if e.status() == Some(404) => {}
            Err(e) => return Err(cloud_error(e)),
        }
        match client.get_checkpoint(id) {
            Err(e) if e.status() == Some(404) => Ok(()),
            Err(e) => Err(cloud_error(e)),
            Ok(_) => {
                Err("The cloud upload still exists. Check status before retrying removal.".into())
            }
        }
    }
}
