use super::*;
use serde_json::{Value, json};
use smol_studio::{
    agents::{
        Operation, Request, Transfer,
        transfers::{self, Action as TransferAction},
    },
    machine_transfer::TransferRecord,
    runtime::Runtime,
};

pub(super) struct Pending {
    request: Request,
    runtime: Runtime,
    stage: Stage,
}
enum Stage {
    Resolve,
    Prepare,
    Load,
    Run,
}
pub(super) struct Active {
    record: TransferRecord,
    stage: String,
    running: bool,
    stopping: bool,
    cancellable: bool,
    agent: bool,
    error: Option<String>,
    upload_progress: Option<(u64, u64)>,
}
impl Active {
    fn value(&self) -> Value {
        let mut value = transfers::value(&self.record);
        value["running"] = json!(self.running);
        value["stage"] = json!(self.stage);
        value["stop_requested"] = json!(self.stopping);
        value["can_stop"] = json!(self.running && self.cancellable && !self.stopping);
        if self.running
            && let Some((bytes, total)) = self.upload_progress
        {
            value["bytes_transferred"] = json!(bytes);
            value["total_bytes"] = json!(total);
        }
        if self.running {
            value["completed"] = json!(false);
            value["stopped"] = json!(false);
            value["error"] = Value::Null;
            value["can_keep_local"] = json!(false);
            value["can_remove_upload"] = json!(false);
        }
        if let Some(error) = &self.error {
            value["operation_error"] = json!(transfers::diagnostic(error));
        }
        value
    }
}
impl CloudView {
    pub(super) fn transfer_agent_progress_active(&self) -> bool {
        self.transfer_agent
            .as_ref()
            .is_some_and(|p| !p.request.operation.is_observation())
            || self
                .active_transfer
                .as_ref()
                .is_some_and(|a| a.running && a.agent)
    }
    pub(super) fn transfer_agent_active(&self) -> bool {
        self.transfer_agent.is_some()
            || self
                .active_transfer
                .as_ref()
                .is_some_and(|a| a.running && a.agent)
    }
    /// Status and cancellation for the current durable ID must remain available
    /// while the normal mutation guard is holding all other operations.
    pub fn agent_transfer_control(&mut self, request: Request) -> Option<Request> {
        let Operation::Transfer(Transfer::Saved {
            account,
            id,
            action,
        }) = &request.operation
        else {
            return Some(request);
        };
        if !matches!(action, TransferAction::Inspect | TransferAction::Stop) {
            return Some(request);
        }
        let Some(active) = self
            .active_transfer
            .as_mut()
            .filter(|a| transfers::identity(&a.record) == (id.as_str(), account.as_str()))
        else {
            if *action == TransferAction::Stop {
                request.complete(Err(
                    "No active transfer matches this account and ID; inspect the saved transfer."
                        .into(),
                ));
                return None;
            }
            return Some(request);
        };
        if *action == TransferAction::Stop {
            if active.running && !active.cancellable {
                request.complete(Err("This recovery step cannot be interrupted safely; inspect it until it finishes.".into()));
                return None;
            }
            if active.running {
                self.worker.stop_transfer_upload();
                active.stopping = true;
                match active.record {
                    TransferRecord::ToCloud(_) => self.transfer.stop_requested = true,
                    TransferRecord::ToLocal(_) => self.returning.stop_requested = true,
                }
            }
        }
        request.complete(Ok(active.value()));
        None
    }
    pub fn agent_modal_blocks(&self, operation: &Operation) -> bool {
        if !self.modal_open() {
            return false;
        }
        if self.create.is_some() || self.delete.is_some() || self.account_open {
            return true;
        }
        match operation {
            Operation::Transfer(
                Transfer::List { .. }
                | Transfer::Saved {
                    action: TransferAction::Inspect,
                    ..
                },
            ) => false,
            Operation::Transfer(Transfer::Saved { .. }) => {
                self.transfer.plan.is_some() || self.returning.plan.is_some()
            }
            _ => true,
        }
    }

    pub fn submit_transfer_agent(&mut self, runtime: &Runtime, request: Request) {
        if self.pending
            || self.agent_active()
            || self.agent_modal_blocks(&request.operation)
            || self.device.is_some()
        {
            request.complete(Err("Studio is busy; inspect or stop the current transfer, or wait for the operation to finish.".into()));
            return;
        }
        let Operation::Transfer(operation) = &request.operation else {
            request.complete(Err("Unexpected transfer operation.".into()));
            return;
        };
        let (stage, action) = match operation {
            Transfer::List { offset } => (Stage::Load, Action::ListMoves(*offset)),
            Transfer::Saved { id, .. } => (Stage::Load, Action::LoadMove(id.clone())),
            _ => (
                Stage::Resolve,
                Action::Refresh {
                    tenant: self.tenant.clone(),
                },
            ),
        };
        self.transfer_agent = Some(Pending {
            request,
            runtime: runtime.clone(),
            stage,
        });
        self.send_transfer_agent(action);
    }
    fn send_transfer_agent(&mut self, action: Action) {
        self.send(action);
        if !self.pending
            && let Some(pending) = self.transfer_agent.take()
        {
            pending
                .request
                .complete(Err(self.error.clone().unwrap_or_else(|| {
                    "Studio could not start the transfer operation.".into()
                })));
        }
    }
    pub(super) fn transfer_started(&mut self, record: TransferRecord, stage: &str) {
        let continuing_cloud = matches!(self.transfer_agent.as_ref().map(|p|&p.request.operation),Some(Operation::Transfer(Transfer::Saved{action:TransferAction::Continue,id,..})) if id.starts_with("move-"));
        // Existing cloud recovery does not expose a safe cancellation boundary;
        // initial upload and return operations already own cancellable tokens.
        let cancellable = match &record {
            TransferRecord::ToCloud(_) => !continuing_cloud && self.worker.transfer_can_stop(),
            TransferRecord::ToLocal(_) => self.worker.transfer_can_stop(),
        };
        let stage = stage.to_owned();
        let mut active = Active {
            record,
            stage,
            running: true,
            stopping: false,
            cancellable,
            agent: false,
            error: None,
            upload_progress: None,
        };
        if let Some(pending) = self.transfer_agent.take() {
            let Operation::Transfer(operation) = &pending.request.operation else {
                unreachable!()
            };
            let matches = matches!(pending.stage, Stage::Run)
                && operation.account() == Some(transfers::identity(&active.record).1)
                && match (operation, &active.record) {
                    (
                        Transfer::ToCloud {
                            name, destination, ..
                        },
                        TransferRecord::ToCloud(r),
                    ) => {
                        &r.plan.source.name == name
                            && &r.plan.cloud_name == destination
                            && r.plan.runtime == pending.runtime
                    }
                    (
                        Transfer::ToLocal {
                            id, destination, ..
                        },
                        TransferRecord::ToLocal(r),
                    ) => {
                        &r.plan.source.id == id
                            && destination.as_ref().is_none_or(|n| n == &r.plan.local_name)
                            && r.plan.runtime == pending.runtime
                    }
                    (Transfer::Saved { id, .. }, record) => id == transfers::identity(record).0,
                    _ => false,
                };
            if !matches {
                pending.request.complete(Err("The transfer did not match the requested source, destination or account; inspect transfer history before retrying.".into()));
            } else {
                active.agent = true;
                pending.request.complete(Ok(active.value()));
            }
        }
        self.active_transfer = Some(active);
    }
    pub(super) fn transfer_progress(&mut self, stage: &str) {
        if let Some(active) = &mut self.active_transfer
            && active.running
        {
            active.stage = stage.into();
            active.upload_progress = None;
        }
    }
    pub(super) fn transfer_upload_progress(&mut self, bytes: u64, total: u64) {
        if let Some(active) = &mut self.active_transfer
            && active.running
            && matches!(active.record, TransferRecord::ToCloud(_))
        {
            active.upload_progress = Some((bytes, total));
        }
    }
    pub(super) fn observe_transfer_event(&mut self, event: &Event) {
        let record = match event {
            Event::MoveFinished(r) => Some(TransferRecord::ToCloud(r.clone())),
            Event::ReturnFinished(r) => Some(TransferRecord::ToLocal(r.clone())),
            Event::MoveInspected(r) => Some(TransferRecord::ToCloud(Box::new(r.record.clone()))),
            _ => None,
        };
        if let Some(record) = record {
            let same = self
                .active_transfer
                .as_ref()
                .is_some_and(|a| transfers::identity(&a.record) == transfers::identity(&record));
            if same {
                let active = self.active_transfer.as_mut().unwrap();
                active.running = false;
                active.stage = transfers::value(&record)["stage"]
                    .as_str()
                    .unwrap_or("Finished")
                    .into();
                active.record = record;
            }
        } else if let Event::Error(error) = event
            && let Some(active) = &mut self.active_transfer
            && active.running
        {
            active.running = false;
            active.error = Some(error.clone());
        }
    }
    pub(super) fn finish_transfer_agent(&mut self, event: Event) -> Option<Event> {
        let Some(mut pending) = self.transfer_agent.take() else {
            return Some(event);
        };
        let Operation::Transfer(operation) = &pending.request.operation else {
            unreachable!()
        };
        match (&pending.stage, event) {
            (Stage::Resolve, Event::Snapshot { tenant, snapshot }) => {
                let result = (|| {
                    if tenant != self.tenant
                        || snapshot
                            .identity
                            .as_ref()
                            .and_then(|i| i.tenant_id.as_deref())
                            != operation.account()
                    {
                        return Err(
                            "Studio's selected account changed; list cloud machines again."
                                .to_owned(),
                        );
                    }
                    smol_studio::agents::Cloud::List.prepare(&snapshot)?;
                    Ok(match operation {
                        Transfer::ToCloud { account, name, .. } => Action::PrepareMove {
                            runtime: pending.runtime.clone(),
                            name: name.clone(),
                            tenant: Some(account.clone()),
                        },
                        Transfer::ToLocal { account, id, .. } => {
                            if !snapshot.machines.iter().any(|m| &m.id == id) {
                                return Err("The machine is not in the selected account.".into());
                            }
                            Action::PrepareReturn {
                                runtime: pending.runtime.clone(),
                                id: id.clone(),
                                tenant: Some(account.clone()),
                            }
                        }
                        _ => return Err("Unexpected transfer preparation.".into()),
                    })
                })();
                self.apply_agent_snapshot(*snapshot);
                match result {
                    Ok(action) => {
                        pending.stage = Stage::Prepare;
                        self.transfer_agent = Some(pending);
                        self.send_transfer_agent(action);
                    }
                    Err(error) => pending.request.complete(Err(error)),
                }
                None
            }
            (Stage::Prepare, Event::MovePrepared(mut plan)) => {
                let Transfer::ToCloud {
                    account,
                    name,
                    destination,
                    outbound,
                } = operation
                else {
                    pending
                        .request
                        .complete(Err("Unexpected move plan.".into()));
                    return None;
                };
                if &plan.account != account
                    || &plan.source.name != name
                    || plan.runtime != pending.runtime
                {
                    pending.request.complete(Err(
                        "The source, runtime or destination account changed.".into(),
                    ));
                    return None;
                }
                plan.cloud_name = destination.clone();
                plan.outbound = *outbound;
                pending.stage = Stage::Run;
                self.transfer_agent = Some(pending);
                self.send_transfer_agent(Action::Move(plan));
                None
            }
            (Stage::Prepare, Event::ReturnPrepared(mut plan)) => {
                let Transfer::ToLocal {
                    account,
                    id,
                    destination,
                    ports,
                } = operation
                else {
                    pending
                        .request
                        .complete(Err("Unexpected return plan.".into()));
                    return None;
                };
                if &plan.account != account
                    || &plan.source.id != id
                    || plan.runtime != pending.runtime
                {
                    pending
                        .request
                        .complete(Err("The source account, machine or runtime changed.".into()));
                    return None;
                }
                if let Some(name) = destination {
                    plan.local_name = name.clone();
                }
                for mapping in ports {
                    let Some(port) = plan.ports.iter_mut().find(|p| p.guest == mapping.guest)
                    else {
                        pending.request.complete(Err(
                            "A requested guest port is not published by the cloud machine.".into(),
                        ));
                        return None;
                    };
                    port.host = mapping.host;
                }
                if let Err(error) = plan.validate() {
                    pending.request.complete(Err(error));
                    return None;
                }
                pending.stage = Stage::Run;
                self.transfer_agent = Some(pending);
                self.send_transfer_agent(Action::Return(plan));
                None
            }
            (Stage::Load, Event::MovesListed(history)) => {
                pending
                    .request
                    .complete(Ok(transfers::history_value(&history)));
                None
            }
            (Stage::Load, Event::MoveLoaded(record)) => {
                self.transfer_agent_loaded(pending, TransferRecord::ToCloud(record));
                None
            }
            (Stage::Load, Event::ReturnLoaded(record)) => {
                self.transfer_agent_loaded(pending, TransferRecord::ToLocal(record));
                None
            }
            (
                Stage::Run,
                event @ (Event::MoveFinished(_)
                | Event::ReturnFinished(_)
                | Event::MoveInspected(_)),
            ) => {
                let record = match &event {
                    Event::MoveFinished(r) => TransferRecord::ToCloud(r.clone()),
                    Event::ReturnFinished(r) => TransferRecord::ToLocal(r.clone()),
                    Event::MoveInspected(r) => TransferRecord::ToCloud(Box::new(r.record.clone())),
                    _ => unreachable!(),
                };
                let mut value = transfers::value(&record);
                value["running"] = json!(false);
                value["action_finished"] = json!(true);
                pending.request.complete(Ok(value));
                Some(event)
            }
            (_, Event::Error(error)) => {
                pending.request.complete(Err(error.clone()));
                Some(Event::Error(error))
            }
            _ => {
                pending.request.complete(Err("Unexpected transfer worker response; inspect transfer history before retrying.".into()));
                None
            }
        }
    }
    fn transfer_agent_loaded(&mut self, mut pending: Pending, record: TransferRecord) {
        let Operation::Transfer(Transfer::Saved {
            account,
            id,
            action,
        }) = &pending.request.operation
        else {
            pending
                .request
                .complete(Err("Unexpected saved transfer.".into()));
            return;
        };
        if transfers::identity(&record) != (id.as_str(), account.as_str()) {
            pending.request.complete(Err(
                "The saved transfer does not match the requested account and ID.".into(),
            ));
            return;
        }
        let next = match action {
            TransferAction::Inspect => {
                let mut value = transfers::value(&record);
                value["running"] = json!(false);
                value["observation"] = json!("saved journal");
                pending.request.complete(Ok(value));
                return;
            }
            TransferAction::Continue => match &record {
                TransferRecord::ToCloud(_) => Action::ContinueMove(id.clone()),
                TransferRecord::ToLocal(_) => Action::ContinueReturn(id.clone()),
            },
            TransferAction::KeepLocal => match &record {
                TransferRecord::ToCloud(r) if r.can_keep_local() => {
                    Action::KeepMoveLocal(id.clone())
                }
                _ => {
                    pending.request.complete(Err(
                        "This transfer cannot be kept local at its current step.".into(),
                    ));
                    return;
                }
            },
            TransferAction::RecoverLocalBackup => match &record {
                TransferRecord::ToCloud(r) if r.has_local_backup() => {
                    Action::RecoverLocalBackup(id.clone())
                }
                _ => {
                    pending.request.complete(Err(
                        "This transfer has no original local backup eligible for recovery.".into(),
                    ));
                    return;
                }
            },
            TransferAction::RemoveUpload => match &record {
                TransferRecord::ToCloud(r) if r.can_remove_upload() => {
                    Action::RemoveMoveUpload(id.clone())
                }
                _ => {
                    pending
                        .request
                        .complete(Err("This transfer has no removable unused upload.".into()));
                    return;
                }
            },
            TransferAction::Stop => {
                pending.request.complete(Err(
                    "This saved transfer is not currently running in Studio.".into(),
                ));
                return;
            }
        };
        let visible = self.transfer.open || self.returning.open;
        match &record {
            TransferRecord::ToCloud(r) => {
                self.transfer.record = Some((**r).clone());
                self.transfer.plan = None;
                self.transfer.recovery = None;
                self.transfer.open = visible;
                self.returning.open = false;
            }
            TransferRecord::ToLocal(r) => {
                self.returning.record = Some((**r).clone());
                self.returning.plan = None;
                self.returning.open = visible;
                self.transfer.open = false;
            }
        }
        pending.stage = Stage::Run;
        self.transfer_agent = Some(pending);
        self.send_transfer_agent(next);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
