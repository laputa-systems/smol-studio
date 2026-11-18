use super::*;
use crate::desktop_menu::model::{Action as MenuAction, Entry, Target, Verb};

impl CloudView {
    pub fn refresh_workload_menu(&mut self) {
        if self.signed_in() && !self.pending && !self.modal_open() {
            self.refresh();
        }
    }

    pub fn workload_menu(&self, enabled: bool) -> Vec<Entry> {
        let Some(identity) = &self.snapshot.identity else {
            return vec![];
        };
        self.snapshot
            .machines
            .iter()
            .map(|m| {
                let target = Target::Cloud {
                    subject: identity.subject.clone(),
                    tenant: self.tenant.clone(),
                    id: m.id.clone(),
                };
                let mut entry = Entry::new(m.display_name(), "Cloud", &m.state);
                let ready = enabled && self.valid && !self.pending && !self.modal_open();
                entry.add(
                    "Open in Studio",
                    &target,
                    Verb::Open,
                    enabled && !self.pending,
                );
                if matches!(m.state.as_str(), "created" | "stopped" | "error") {
                    entry.add(
                        "Start",
                        &target,
                        Verb::Start,
                        ready && identity.allows("machine:create"),
                    );
                }
                if m.is_started() {
                    entry.add(
                        "Stop",
                        &target,
                        Verb::Stop,
                        ready && identity.allows("machine:create"),
                    );
                }
                if m.state == "paused" {
                    entry.add(
                        "Resume",
                        &target,
                        Verb::Resume,
                        ready && identity.allows("machine:create"),
                    );
                }
                entry.add(
                    "Show logs",
                    &target,
                    Verb::Logs,
                    ready && identity.allows("machine:read"),
                );
                entry.add("Copy machine ID", &target, Verb::Copy, enabled);
                entry
            })
            .collect()
    }

    pub fn workload_menu_action(&mut self, ctx: &egui::Context, action: &MenuAction) {
        let Target::Cloud { id, .. } = &action.target else {
            return;
        };
        if action.verb == Verb::Copy {
            ctx.copy_text(id.clone());
            return;
        }
        self.select(id);
        match action.verb {
            Verb::Start => self.machine(id.clone(), MachineAction::Start),
            Verb::Stop => self.machine(id.clone(), MachineAction::Stop),
            Verb::Resume => self.machine(id.clone(), MachineAction::Resume),
            Verb::Logs => {
                self.tab = Tab::Logs;
                self.machine(id.clone(), MachineAction::Logs);
            }
            _ => {}
        }
    }
}
