use super::*;
use smol_studio::{
    machine_transfer::{self, Plan, Record},
    runtime::Runtime,
};

#[derive(Default)]
pub(super) struct View {
    pub open: bool,
    pub busy: bool,
    pub plan: Option<Plan>,
    pub record: Option<Record>,
    pub stage: String,
    pub error: Option<String>,
}
impl View {
    pub fn restore() -> Self {
        match machine_transfer::latest() {
            Ok(record) => Self {
                open: record.as_ref().is_some_and(|r| !r.complete),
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
        if self.transfer.record.is_some() && ui.button("Last transfer").clicked() {
            self.transfer.open = true;
        }
    }
    pub(super) fn transfer_dialog(&mut self, ctx: &egui::Context) {
        if !self.transfer.open {
            return;
        }
        let mut view = std::mem::take(&mut self.transfer);
        let busy = view.busy;
        let mut open = true;
        let mut begin = false;
        let mut close = false;
        let mut window = egui::Window::new("Move to cloud")
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .default_width(480.0)
            .resizable(false)
            .collapsible(false);
        if !busy {
            window = window.open(&mut open);
        }
        window.show(ctx,|ui| {
            ui.add_space(8.0);
            egui::ScrollArea::vertical().id_salt("transfer-review").max_height((ctx.content_rect().height()-260.0).max(180.0)).show(ui,|ui| {
                let has_record = view.record.is_some();
                let plan=view.plan.as_mut().or_else(|| view.record.as_mut().map(|r| &mut r.plan));
                if let Some(plan)=plan {
                    design::card(ui.ctx()).show(ui,|ui| {
                        ui.set_width(ui.available_width());
                        design::property(ui,"From",&format!("{} · This computer",plan.source.name));
                        design::property(ui,"To",&format!("{} · Smol Cloud",plan.account_label));
                        design::property(ui,"Resources",&format!("{} {} · {}",plan.source.cpus,if plan.source.cpus == 1 {"CPU"} else {"CPUs"},design::memory(plan.source.memory_mib)));
                        ui.add_space(8.0);
                        ui.label(if has_record {"Execution was saved locally. Keep the local copy paused while work runs in the cloud."} else {"The local machine pauses with its execution saved. Work continues in the cloud; the local copy stays paused."});
                    });
                    if !has_record {
                        ui.add_space(12.0);
                        ui.add_enabled_ui(!busy,|ui| {
                            ui.label("Cloud machine name");
                            ui.add(egui::TextEdit::singleline(&mut plan.cloud_name).desired_width(f32::INFINITY));
                            ui.add_space(8.0);
                            ui.checkbox(&mut plan.outbound,"Allow outbound network access in the cloud");
                        });
                        ui.label(RichText::new("Cloud resources are billed to this account. App access uses private cloud URLs; local URLs do not follow the move yet.").size(12.0).color(design::palette(ui).muted));
                        if let Err(error)=machine_transfer::validate_name(&plan.cloud_name) { ui.label(RichText::new(error).color(design::palette(ui).red)); }
                    }
                }
                if busy { ui.add_space(12.0); ui.horizontal(|ui|{ui.spinner();ui.label(&view.stage);}); }
                if let Some(record)=&view.record {
                    ui.add_space(12.0);
                    ui.label(design::heading(if record.complete {"Running in cloud"} else {"Transfer needs attention"},15.0));
                    if !record.complete {
                        ui.label(format!("Last saved step: {}",record.stage));
                        ui.label("Check both machines before resuming locally. A cloud request may have completed even if its reply was lost; retrying the whole move could create a second copy.");
                    }
                    if let Some(id)=&record.machine_id { design::property(ui,"Cloud machine",id); }
                    if let Some(id)=&record.checkpoint_id { design::property(ui,"Saved checkpoint",id); }
                    if let Some(error)=&record.error { ui.push_id("saved-transfer-error", |ui| design::error_notice(ui,if record.complete {"The machine is running in cloud, but its transfer record could not be saved."} else {"Transfer did not finish."},error)); }
                }
                if let Some(error)=&view.error { ui.push_id("transfer-request-error", |ui| design::error_notice(ui,"Cannot move this machine.",error)); }
            });
            ui.add_space(12.0);ui.separator();ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui| {
                    if view.record.is_none() && view.plan.is_some() {
                        let valid=view.plan.as_ref().is_some_and(|p| machine_transfer::validate_name(&p.cloud_name).is_ok());
                        begin=ui.add_enabled(!self.pending && valid,design::primary(ui,"Pause and move")).clicked();
                    }
                    close=ui.add_enabled(!busy,egui::Button::new(if view.record.is_some(){"Done"}else{"Cancel"})).clicked();
                });
            });
        });
        view.open = open && !close;
        self.transfer = view;
        if begin && let Some(plan) = self.transfer.plan.clone() {
            self.transfer.error = None;
            self.transfer.stage = "Preparing move…".into();
            self.send(Action::Move(Box::new(plan)));
        }
    }
}
