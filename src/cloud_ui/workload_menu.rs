use super::*;
use crate::desktop_menu::model::{Action as MenuAction, Entry, Target, Verb};

impl CloudView {
    pub fn menu_app_entry(
        &self,
        request: smol_studio::app_routes::Request,
        enabled: bool,
    ) -> Entry {
        use smol_studio::app_routes::Request;
        let (guest, subject) = match &request {
            Request::Local { guest, .. } => (*guest, None),
            Request::Cloud { guest, .. } => (
                *guest,
                self.snapshot
                    .identity
                    .as_ref()
                    .map(|identity| identity.subject.clone()),
            ),
        };
        let failed = self
            .app_error
            .as_ref()
            .is_some_and(|(key, _)| key == &request);
        let target = Target::MachineApp { subject, request };
        let mut entry = Entry::notice(&format!("App on port {guest}"));
        let enabled = enabled && !self.pending && !self.modal_open();
        entry.add("Open app", &target, Verb::OpenApp, enabled);
        entry.add("Copy app URL", &target, Verb::CopyApp, enabled);
        if failed {
            entry
                .children
                .push(Entry::notice("App access failed; open Studio for details."));
        }
        entry
    }

    pub fn open_workload_app(&mut self, request: smol_studio::app_routes::Request, copy: bool) {
        if self.pending || self.modal_open() {
            return;
        }
        self.app_error = None;
        self.menu_app_inflight = true;
        self.send(Action::OpenApp {
            request: request.clone(),
            copy,
        });
        if !self.pending {
            self.menu_app_inflight = false;
            self.app_error = Some((
                request.clone(),
                self.error
                    .clone()
                    .unwrap_or_else(|| "Cannot open this app right now.".into()),
            ));
            self.menu_app_failure = Some(request);
        }
    }

    pub fn take_menu_app_failure(&mut self) -> Option<smol_studio::app_routes::Request> {
        let request = self.menu_app_failure.take()?;
        if let smol_studio::app_routes::Request::Cloud { tenant, id, .. } = &request {
            if tenant != &self.tenant {
                return None;
            }
            self.select(id);
            self.tab = Tab::Overview;
        }
        Some(request)
    }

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
                for port in &m.ports {
                    if port.port != 0 {
                        entry.children.push(self.menu_app_entry(
                            smol_studio::app_routes::Request::Cloud {
                                tenant: self.tenant.clone(),
                                id: m.id.clone(),
                                guest: port.port,
                            },
                            ready
                                && m.is_started()
                                && m.is_ready()
                                && identity.allows("machine:exec")
                                && identity.allows("machine:read"),
                        ));
                    }
                }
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

#[cfg(all(test, target_os = "linux"))]
mod tests;
