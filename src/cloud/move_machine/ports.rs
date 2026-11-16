use super::*;

pub(super) fn same_ports(machine: &smol_cloud::types::Machine, expected: &[u16]) -> bool {
    machine.ports.len() == expected.len()
        && expected
            .iter()
            .all(|port| machine.ports.iter().any(|actual| actual.port == *port))
}

impl Backend {
    pub(super) fn configure_move_ports(
        &mut self,
        record: &mut Record,
        journal: &Journal,
        report: &mut dyn FnMut(String),
    ) -> Result<()> {
        let ports = record.plan.source.cloud_ports()?;
        if ports.is_empty() {
            return Ok(());
        }
        let id = record
            .machine_id
            .clone()
            .ok_or("Missing cloud machine ID.")?;
        let path = record
            .checkpoint_file
            .as_deref()
            .ok_or("Missing local checkpoint path.")?;
        transfer::ensure_paused(&record.plan, path)?;
        let client = self.transfer_client(&record.plan)?;
        let machine = client.machine(&id).map_err(cloud_error)?;
        if machine.id != id {
            return Err("Cloud returned a different machine identity.".into());
        }
        // A lost PUT reply can be reconciled from current state without another
        // mutation. Never overwrite ports edited after the transfer configured them.
        if !same_ports(&machine, &ports) {
            if record.ports_configured || !machine.ports.is_empty() {
                return Err("The cloud machine's app ports changed. Inspect its configuration before continuing the transfer.".into());
            }
            stage(record, journal, report, "Publishing app ports")?;
            let updated = client.set_ports(&id, &ports).map_err(cloud_error)?;
            if updated.id != id || !same_ports(&updated, &ports) {
                return Err("Cloud did not confirm the reviewed app ports. Check transfer status before continuing.".into());
            }
        }
        record.ports_configured = true;
        journal.save(record)
    }

    pub(super) fn capture_move_app(&mut self, record: &mut Record) -> Result<()> {
        let ports = record.plan.source.cloud_ports()?;
        if ports.is_empty() {
            return Ok(());
        }
        let id = record
            .machine_id
            .as_deref()
            .ok_or("Missing cloud machine ID.")?;
        let machine = self
            .transfer_client(&record.plan)?
            .machine(id)
            .map_err(cloud_error)?;
        if machine.id != id || !same_ports(&machine, &ports) || !machine.is_ready() {
            return Err("The cloud app configuration changed before the move completed. Check status before continuing.".into());
        }
        record.app_url = machine
            .url
            .as_deref()
            .and_then(crate::app_access::Endpoint::cloud)
            .map(|endpoint| endpoint.address);
        Ok(())
    }
}
