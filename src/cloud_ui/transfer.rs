use super::*;
use smol_studio::{
    machine_transfer::{self, History, Plan, Record, Recovery},
    runtime::Runtime,
};

#[derive(Default)]
pub(super) struct View {
    pub open: bool,
    pub busy: bool,
    pub plan: Option<Plan>,
    pub record: Option<Record>,
    pub recovery: Option<Recovery>,
    pub stage: String,
    pub error: Option<String>,
    pub history_open: bool,
    pub history: Option<History>,
    pub stop_requested: bool,
    pub confirm_remove: bool,
    revealed_error: Option<String>,
}
impl View {
    pub fn restore() -> Self {
        match machine_transfer::latest() {
            Ok(record) => Self {
                open: record.as_ref().is_some_and(|r| {
                    !r.complete && !(r.kept_local && r.stage == "Running locally")
                }),
                record,
                ..Self::default()
            },
            Err(error) => Self {
                open: true,
                error: Some(format!("Cannot read the last transfer: {error}")),
                ..Self::default()
            },
        }
    }
}
impl CloudView {
    pub fn prepare_move(&mut self, runtime: Runtime, name: String) {
        if !self.can_create() {
            return;
        }
        self.transfer = View {
            open: true,
            stage: "Checking source and destination…".into(),
            ..View::default()
        };
        self.send(Action::PrepareMove {
            runtime,
            name,
            tenant: self.tenant.clone(),
        });
    }
    pub fn transfer_status_button(&mut self, ui: &mut egui::Ui) {
        if ui
            .add_enabled(!self.pending, egui::Button::new("Transfers"))
            .clicked()
        {
            self.transfer.open = true;
            self.show_transfer_history(0);
        }
    }
    pub(super) fn show_transfer_history(&mut self, offset: usize) {
        self.transfer.history_open = true;
        self.transfer.error = None;
        self.transfer.stage = "Loading saved transfers…".into();
        self.send(Action::ListMoves(offset));
    }
    pub(super) fn transfer_dialog(&mut self, ctx: &egui::Context) {
        if !self.transfer.open {
            return;
        }
        let mut view = std::mem::take(&mut self.transfer);
        let mut open = true;
        let mut begin = false;
        let mut close = false;
        let mut recovery_action = None;
        let mut history_page = None;
        let mut stop = false;
        let error = (!view.busy)
            .then(|| {
                view.error
                    .as_ref()
                    .or_else(|| view.record.as_ref().and_then(|r| r.error.as_ref()))
            })
            .flatten()
            .cloned();
        let reveal_error = error.is_some() && view.revealed_error != error;
        view.revealed_error = error;
        let mut window = egui::Window::new(if view.history_open {
            "Transfers"
        } else if view.record.as_ref().is_some_and(|r| r.kept_local) {
            "Local recovery"
        } else {
            "Move to cloud"
        })
        .id(egui::Id::unique("machine-transfer"))
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .default_width(480.0)
        .resizable(false)
        .collapsible(false);
        if !view.busy {
            window = window.open(&mut open);
        }
        window.show(ctx, |ui| {
            ui.add_space(8.0);
            egui::ScrollArea::vertical()
                .id_salt((
                    "transfer-review",
                    view.history_open,
                    view.history.as_ref().map(|h| h.offset),
                    view.record.as_ref().map(|r| r.id.clone()),
                ))
                .max_height((ctx.content_rect().height() - 260.0).max(180.0))
                .show(ui, |ui| {
                    if view.history_open {
                        if let Some(history) = &view.history
                            && let Some(id) = draw_history(ui, history, !self.pending)
                        {
                            recovery_action = Some(Action::LoadMove(id));
                        }
                    } else {
                        let has_record = view.record.is_some();
                        let kept_local = view.record.as_ref().is_some_and(|r| r.kept_local);
                        if let Some(plan) = view
                            .plan
                            .as_mut()
                            .or_else(|| view.record.as_mut().map(|r| &mut r.plan))
                        {
                            draw_plan(ui, plan, has_record, view.busy, kept_local);
                        }
                        if let Some(record) = &view.record {
                            draw_record(ui, record);
                            if reveal_error && record.error.is_some() {
                                ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
                            }
                            if record.can_remove_upload() && !view.busy {
                                ui.add_space(8.0);
                                if view.confirm_remove {
                                    design::card(ui.ctx()).show(ui, |ui| {
                                        ui.label("Remove this saved cloud upload?");
                                        ui.label("Its cloud checkpoint will be deleted. The local machine will not be changed.");
                                        ui.horizontal(|ui| {
                                            if ui.add_enabled(!self.pending && self.signed_in(), egui::Button::new("Remove upload")).clicked() {
                                                recovery_action = Some(Action::RemoveMoveUpload(record.id.clone()));
                                            }
                                            if ui.button("Keep upload").clicked() { view.confirm_remove = false; }
                                        });
                                    });
                                } else if ui.add_enabled(!self.pending && self.signed_in(), egui::Button::new("Remove upload…")).clicked() {
                                    view.confirm_remove = true;
                                }
                            }
                        }
                        if let Some(recovery) = &view.recovery {
                            draw_recovery(ui, recovery);
                        }
                    }
                    if view.busy {
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(if view.stop_requested {
                                "Stopping upload…"
                            } else {
                                &view.stage
                            });
                        });
                    }
                    if let Some(error) = &view.error {
                        ui.push_id("transfer-request-error", |ui| {
                            design::error_notice(
                                ui,
                                if view.history_open {
                                    "Cannot load saved transfers."
                                } else {
                                    "Cannot complete this transfer request."
                                },
                                error,
                            )
                        });
                        if reveal_error {
                            ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
                        }
                    }
                });
            ui.add_space(12.0);
            ui.separator();
            ui.add_space(8.0);
            if !view.history_open && !view.busy && let Some(record) = &view.record {
                let keep_local = record.can_keep_local() && !(record.kept_local && record.stage == "Running locally" && record.error.is_none());
                let continue_cloud = view.recovery.as_ref().is_some_and(|r| r.continuation.is_some());
                if keep_local || continue_cloud {
                    ui.horizontal(|ui| {
                        if keep_local && ui.add_enabled(!self.pending, egui::Button::new("Keep running locally"))
                            .on_hover_text("Abandon this cloud move, resume the original machine and restore its app addresses. Any cloud upload is kept for separate cleanup.")
                            .clicked() {
                            recovery_action = Some(Action::KeepMoveLocal(record.id.clone()));
                        }
                        if continue_cloud && ui.add_enabled(!self.pending && self.signed_in(), design::primary(ui, "Continue in cloud")).clicked() {
                            recovery_action = Some(Action::ContinueMove(record.id.clone()));
                        }
                    });
                    ui.add_space(8.0);
                }
            }
            ui.horizontal(|ui| {
                if !view.history_open
                    && view.plan.is_none()
                    && ui
                        .add_enabled(!self.pending, egui::Button::new("All transfers"))
                        .clicked()
                {
                    history_page = Some(0);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if view.busy && view.stage == "Uploading saved execution" {
                        stop = ui
                            .add_enabled(!view.stop_requested, egui::Button::new("Stop upload"))
                            .clicked();
                        return;
                    }
                    if view.history_open {
                        close = ui
                            .add_enabled(!view.busy, egui::Button::new("Done"))
                            .clicked();
                        if ui
                            .add_enabled(!self.pending, egui::Button::new("Refresh"))
                            .clicked()
                        {
                            history_page = Some(0);
                        }
                        if let Some(history) = &view.history {
                            if ui
                                .add_enabled(
                                    !self.pending && history.next().is_some(),
                                    egui::Button::new("Next"),
                                )
                                .clicked()
                            {
                                history_page = history.next();
                            }
                            if ui
                                .add_enabled(
                                    !self.pending && history.previous().is_some(),
                                    egui::Button::new("Previous"),
                                )
                                .clicked()
                            {
                                history_page = history.previous();
                            }
                        }
                        return;
                    }
                    if view.record.is_none() && view.plan.is_some() {
                        let valid = view.plan.as_ref().is_some_and(|p| {
                            machine_transfer::validate_name(&p.cloud_name).is_ok()
                        });
                        begin = ui
                            .add_enabled(
                                !self.pending && valid,
                                design::primary(ui, "Pause and move"),
                            )
                            .clicked();
                    }
                    if let Some(record) = &view.record {
                        let enabled = !self.pending && self.signed_in() && !record.id.is_empty();
                        if ui
                            .add_enabled(enabled, egui::Button::new("Check status"))
                            .on_disabled_hover_text(
                                "Connect a cloud account in Machines, then reopen this transfer.",
                            )
                            .clicked()
                        {
                            recovery_action = Some(Action::InspectMove(record.id.clone()));
                        }
                    }
                    close = ui
                        .add_enabled(
                            !view.busy,
                            egui::Button::new(if view.record.is_some() {
                                "Done"
                            } else {
                                "Cancel"
                            }),
                        )
                        .clicked();
                });
            });
        });
        view.open = open && !close;
        if stop {
            view.stop_requested = true;
            self.worker.stop_transfer_upload();
        }
        self.transfer = view;
        if let Some(offset) = history_page {
            self.show_transfer_history(offset);
        } else if let Some(action) = recovery_action {
            self.transfer.error = None;
            self.transfer.stage = "Checking the saved transfer…".into();
            self.send(action);
        } else if begin && let Some(plan) = self.transfer.plan.clone() {
            self.transfer.error = None;
            self.transfer.stage = "Preparing move…".into();
            self.send(Action::Move(Box::new(plan)));
        }
    }
}

fn draw_history(ui: &mut egui::Ui, history: &History, enabled: bool) -> Option<String> {
    let mut selected = None;
    if history.total == 0 {
        ui.label(design::heading("No transfers yet", 15.0));
        ui.label("Move machines between this computer and the cloud from Machines. Saved transfers will appear here.");
        return None;
    }
    ui.label(format!(
        "{}–{} of {} transfers · Most recently updated first",
        history.offset + 1,
        history.offset + history.entries.len(),
        history.total
    ));
    ui.label(
        RichText::new(
            "Saved history from this computer. Check status to see where work is running now.",
        )
        .size(12.0)
        .color(design::palette(ui).muted),
    );
    ui.add_space(8.0);
    for entry in &history.entries {
        ui.push_id(&entry.id, |ui| {
            design::card(ui.ctx()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                match &entry.record {
                    Ok(record) => {
                        use smol_studio::machine_transfer::TransferRecord;
                        let (name, direction, destination, complete, status) = match record {
                            TransferRecord::ToCloud(r) => (
                                &r.plan.source.name,
                                "This computer → Cloud",
                                r.plan.account_label.as_str(),
                                r.complete,
                                r.stage.as_str(),
                            ),
                            TransferRecord::ToLocal(r) => (
                                &r.plan.source.name,
                                "Cloud → This computer",
                                r.plan.local_name.as_str(),
                                r.phase == smol_studio::machine_return::Phase::Complete,
                                r.phase.label(),
                            ),
                        };
                        ui.horizontal(|ui| {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.add_enabled(enabled, egui::Button::new("Open")).clicked()
                                    {
                                        selected = Some(entry.id.clone());
                                    }
                                    ui.with_layout(
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(design::heading(name, 14.0))
                                                    .wrap(),
                                            );
                                        },
                                    );
                                },
                            );
                        });
                        ui.label(format!("{direction} · {destination}"));
                        ui.label(match record {
                            TransferRecord::ToCloud(r) if r.kept_local => "Kept locally",
                            TransferRecord::ToCloud(r) if r.upload_removed => {
                                "Cloud upload removed"
                            }
                            TransferRecord::ToCloud(r) if r.stopped => "Transfer stopped",
                            TransferRecord::ToLocal(r) if r.stopped => "Transfer stopped",
                            _ if complete => "Transfer completed",
                            _ => "Needs attention",
                        });
                        if !complete {
                            ui.label(format!("Last saved step: {status}"));
                        }
                        ui.label(
                            RichText::new(&entry.id)
                                .size(11.0)
                                .color(design::palette(ui).muted),
                        );
                    }
                    Err(error) => {
                        ui.label(&entry.id);
                        design::error_notice(ui, "This transfer record could not be read.", error);
                    }
                }
            });
        });
        ui.add_space(8.0);
    }
    selected
}

fn draw_plan(ui: &mut egui::Ui, plan: &mut Plan, recorded: bool, busy: bool, kept_local: bool) {
    design::card(ui.ctx()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        design::property(ui, "From", &format!("{} · This computer", plan.source.name));
        design::property(ui, "To", &format!("{} · Smol Cloud", plan.account_label));
        if !recorded {
            design::property(ui, "When cloud idles", "Save memory and pause");
        }
        let cpu = if plan.source.cpus == 1 { "CPU" } else { "CPUs" };
        design::property(ui, "Resources", &format!("{} {cpu} · {}", plan.source.cpus, design::memory(plan.source.memory_mib)));
        if let Ok(ports) = plan.source.cloud_ports()
            && !ports.is_empty()
        {
            let ports = ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
            design::property(ui, "App ports", &format!("{ports} · TCP"));
        }
        ui.add_space(8.0);
        let explanation = if kept_local {
            "This move will not create or start a cloud machine."
        } else if recorded {
            "Keep the local copy paused during cloud work."
        } else {
            "The local machine pauses with its execution saved. Work continues in the cloud; the local copy stays paused."
        };
        ui.add(egui::Label::new(explanation).wrap());
    });
    if !recorded {
        ui.add_space(12.0);
        ui.add_enabled_ui(!busy, |ui| {
            ui.label("Cloud machine name");
            ui.add(egui::TextEdit::singleline(&mut plan.cloud_name).desired_width(f32::INFINITY));
            ui.add_space(8.0);
            ui.checkbox(
                &mut plan.outbound,
                "Allow outbound network access in the cloud",
            );
        });
        ui.label(RichText::new("Cloud resources are billed to this account. Saved Studio app URLs reconnect after the cloud machine is ready. Direct localhost port mappings stop while the local copy is paused.").size(12.0).color(design::palette(ui).muted));
        if let Err(error) = machine_transfer::validate_name(&plan.cloud_name) {
            ui.label(RichText::new(error).color(design::palette(ui).red));
        }
    }
}
fn draw_record(ui: &mut egui::Ui, record: &Record) {
    ui.add_space(12.0);
    ui.label(design::heading(
        if record.kept_local {
            "Kept locally"
        } else if record.upload_removed {
            "Cloud upload removed"
        } else if record.complete {
            "Move completed"
        } else if record.stopped {
            "Transfer stopped"
        } else {
            "Transfer needs attention"
        },
        15.0,
    ));
    if !record.complete {
        ui.label(format!("Last saved step: {}", record.stage));
    }
    if record.kept_local {
        ui.label(
            "This cloud move was abandoned. The original machine and its app addresses stay local.",
        );
        if record.checkpoint_id.is_some() && !record.upload_removed {
            ui.label("The saved cloud upload remains available for removal.");
        }
    } else if record.upload_removed {
        ui.label("The local saved execution was kept. Choose Keep running locally to resume it and restore its app addresses.");
    } else if record.stopped {
        ui.label("Saved resources are retained. Check status before continuing or removing the cloud upload.");
    }
    if record.complete && !record.plan.source.port_mappings.is_empty() {
        ui.add_space(12.0);
        let endpoints: Vec<_> = record
            .app_url
            .as_deref()
            .and_then(smol_studio::app_access::Endpoint::cloud)
            .into_iter()
            .collect();
        crate::app_access_ui::show(
            ui,
            "Smol Cloud",
            true,
            &endpoints,
            "Cloud has not provided a browser URL. Open the machine in Machines to check app access.",
        );
        ui.label(
            RichText::new(
                "Private apps may ask you to sign in with this cloud account in your browser.",
            )
            .size(12.0)
            .color(design::palette(ui).muted),
        );
    }
    if let Some(id) = &record.machine_id {
        design::property(ui, "Cloud machine", id);
    }
    if let Some(id) = &record.checkpoint_id {
        design::property(ui, "Saved checkpoint", id);
    }
    if let Some(error) = &record.error {
        let title = if record.kept_local {
            "Local recovery needs attention."
        } else if record.complete {
            "The machine reached cloud readiness, but its transfer record could not be saved."
        } else {
            "Transfer did not finish."
        };
        ui.push_id("saved-transfer-error", |ui| {
            design::error_notice(ui, title, error)
        });
    }
}
fn draw_recovery(ui: &mut egui::Ui, recovery: &Recovery) {
    ui.add_space(12.0);
    ui.label(design::heading("Current status", 15.0));
    design::card(ui.ctx()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        design::property(ui, "Local machine", &recovery.local);
        design::property(ui, "Cloud machine", &recovery.cloud);
        design::property(ui, "Cloud checkpoint", &recovery.checkpoint);
        ui.add_space(8.0);
        ui.label(&recovery.detail);
    });
}
