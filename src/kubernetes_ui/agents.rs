use super::*;
use serde_json::Value;
use smol_studio::agents::{Operation, Request};

pub(super) struct Pending {
    runtime: Runtime,
    request: Option<Request>,
    receiver: mpsc::Receiver<Result<Value, String>>,
    cancel: Arc<AtomicBool>,
    mutating: bool,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(request) = self.request.take() {
            request.complete(Err(
                "Kubernetes agent operation stopped; inspect the cluster before retrying.".into(),
            ));
        }
    }
}

impl KubernetesView {
    pub fn agent_active(&self) -> bool {
        self.agent.is_some()
    }
    pub fn agent_progress_active(&self) -> bool {
        self.agent.as_ref().is_some_and(|a| a.mutating)
    }

    pub fn stop_agent(&mut self) {
        if let Some(pending) = &self.agent {
            pending.cancel.store(true, Ordering::Release);
            if pending.mutating {
                self.activity = "Stopping Kubernetes operation…".into();
            }
        }
    }

    pub fn submit_agent(&mut self, ctx: &egui::Context, runtime: &Runtime, request: Request) {
        if !self.foreground_available() || self.modal_open() || self.host_contexts.mutating() {
            request.complete(Err("Studio is busy with another Kubernetes operation or dialog; retry when it finishes.".into()));
            return;
        }
        let Operation::Kubernetes(operation) = &request.operation else {
            request.complete(Err("Unexpected Kubernetes agent operation.".into()));
            return;
        };
        let operation = operation.clone();
        // Reuse the normal runtime reset and cancel only an existing observer.
        self.logic(ctx, runtime, false);
        self.pending = None;
        let mutating = !operation.is_observation();
        if mutating {
            self.valid = false;
            self.error = None;
            self.refresh_error = false;
            self.activity = operation.label();
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker_runtime = runtime.clone();
        let repaint = ctx.clone();
        self.agent = Some(Pending {
            runtime: runtime.clone(),
            request: Some(request),
            receiver,
            cancel,
            mutating,
        });
        std::thread::spawn(move || {
            let result = operation.execute(&worker_runtime, &worker_cancel);
            let _ = sender.send(result);
            repaint.request_repaint();
        });
    }

    pub(super) fn poll_agent(&mut self, ctx: &egui::Context, runtime: &Runtime) {
        if self.agent.as_ref().is_some_and(|a| a.runtime != *runtime) {
            self.agent = None;
            return;
        }
        let result = self
            .agent
            .as_ref()
            .and_then(|a| match a.receiver.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(
                    "The Kubernetes agent worker stopped; inspect the cluster before retrying."
                        .into(),
                )),
                Err(mpsc::TryRecvError::Empty) => None,
            });
        let Some(result) = result else {
            return;
        };
        let mut pending = self.agent.take().unwrap();
        if pending.mutating {
            self.last_refresh = None;
            self.error = match &result {
                Err(error) => Some(error.clone()),
                Ok(value) => value["warning"]
                    .as_str()
                    .or_else(|| value["inventory_error"].as_str())
                    .map(str::to_owned),
            };
            self.activity = if result.is_ok() {
                "Kubernetes agent operation finished"
            } else {
                "Kubernetes agent operation needs attention"
            }
            .into();
            self.host_contexts.refresh(ctx);
        }
        pending.request.take().unwrap().complete(result);
    }
}
