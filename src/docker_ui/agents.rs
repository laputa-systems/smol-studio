use super::*;
use serde_json::json;
use smol_studio::agents::Request;

pub(super) struct Pending {
    request: Request,
    preparing: bool,
    applied: Option<(String, Option<String>)>,
}

impl DockerView {
    pub fn agent_active(&self) -> bool {
        self.agent.is_some()
    }
    pub(super) fn agent_observing(&self) -> bool {
        self.agent
            .as_ref()
            .is_some_and(|p| p.request.operation.is_observation())
    }
    pub fn agent_progress_active(&self) -> bool {
        self.agent_active() && !self.agent_observing()
    }

    pub fn submit_agent(&mut self, runtime: &Runtime, request: Request) {
        if self.pending.is_some() || self.agent.is_some() || self.modal_open() {
            request.complete(Err(
                "Studio is busy with another container operation; retry when it finishes.".into(),
            ));
            return;
        }
        match self.worker.submit(runtime.clone(), Action::Prepare) {
            Ok(()) => {
                self.pending = Some(Action::Prepare);
                self.agent = Some(Pending {
                    request,
                    preparing: true,
                    applied: None,
                });
                if self.agent_progress_active() {
                    self.activity = "Agent is preparing local workloads…".into();
                }
            }
            Err(error) => request.complete(Err(error)),
        }
    }

    pub(super) fn finish_agent(&mut self, runtime: &Runtime, result: Result<Output, String>) {
        let Some(mut pending) = self.agent.take() else {
            return;
        };
        if pending.preparing {
            match result {
                Ok(Output::Connection(connection))
                    if connection.state == smol_studio::docker_connection::State::Ready =>
                {
                    self.connection = Some(connection);
                    self.connection_error = None;
                    self.update_app_addresses();
                    let Some(action) = pending.request.operation.action() else {
                        pending
                            .request
                            .complete(Err("This operation belongs to the machine worker.".into()));
                        return;
                    };
                    match self.worker.submit(runtime.clone(), action.clone()) {
                        Ok(()) => {
                            self.pending = Some(action);
                            pending.preparing = false;
                            self.agent = Some(pending);
                        }
                        Err(error) => pending.request.complete(Err(error)),
                    }
                }
                Ok(Output::Connection(connection)) => {
                    pending.request.complete(Err(connection.diagnostics()))
                }
                Err(error) => pending.request.complete(Err(error)),
                _ => pending.request.complete(Err(
                    "Local workload preparation returned an unexpected result.".into(),
                )),
            }
            return;
        }
        if let Ok(Output::ComposeApplied { name, warning }) = &result {
            // Report the effective Compose name and the resulting inventory;
            // do not infer success from an accepted or queued command.
            if self
                .worker
                .submit(runtime.clone(), Action::Projects)
                .is_ok()
            {
                self.pending = Some(Action::Projects);
                pending.applied = Some((name.clone(), warning.clone()));
                self.agent = Some(pending);
                return;
            }
        }
        let response = match result {
            Ok(Output::Projects(projects, warning)) => {
                let values: Vec<_> = projects.iter().map(project_value).collect();
                self.projects = projects;
                self.projects_valid = true;
                let mut response = json!({"projects":values,"warning":warning});
                if let Some((name, warning)) = pending.applied {
                    response["applied"] = json!(true);
                    response["name"] = json!(name);
                    response["apply_warning"] = json!(warning);
                    self.project_selected = Some(name);
                }
                Ok(response)
            }
            Ok(Output::ComposeApplied { name, warning }) => Ok(
                json!({"applied":true,"name":name,"warning":warning,"inventory_warning":"Refresh project inventory to inspect its containers."}),
            ),
            Ok(Output::Text(text)) => Ok(json!({"text":text})),
            Ok(Output::Details(details)) => {
                self.update_app_addresses();
                let apps = self.local_apps.agent_access(&details);
                Ok(smol_studio::agents::container_inspect(&details, apps))
            }
            Ok(Output::Completed) => Ok(json!({"completed":true})),
            Err(error) if pending.applied.is_some() => {
                let (name, warning) = pending.applied.unwrap();
                Ok(json!({"applied":true,"name":name,"warning":warning,"inventory_error":error}))
            }
            Err(error) => Err(error),
            _ => Err("Studio returned an unexpected operation result.".into()),
        };
        if !pending.request.operation.is_observation() {
            self.activity = if response.is_ok() {
                "Agent operation finished."
            } else {
                "Agent operation failed."
            }
            .into();
            self.valid = false;
            self.projects_valid = false;
        }
        pending.request.complete(response);
    }
}

fn project_value(project: &smol_studio::compose::Project) -> Value {
    json!({"name":project.name,"state":project.state(),"source":project.source,
        "containers":project.containers.iter().map(|c|json!({"id":c.id,"name":c.name,"service":c.service,"image":c.image,"state":c.state})).collect::<Vec<_>>()})
}
