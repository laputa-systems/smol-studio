use eframe::egui;
use smol_studio::runtime::Runtime;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

struct Pending {
    name: String,
    cancel: Arc<AtomicBool>,
    result: mpsc::Receiver<Result<(), String>>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub struct Editor {
    pending: Option<Pending>,
    error: Option<(String, String)>,
}

impl Editor {
    pub fn busy(&self, name: &str) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.name == name)
    }

    pub fn button(&mut self, ui: &mut egui::Ui, runtime: &Runtime, name: &str, enabled: bool) {
        if let Some(pending) = &self.pending {
            match pending.result.try_recv() {
                Ok(result) => {
                    self.error = result.err().map(|error| (pending.name.clone(), error));
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.error = Some((
                        pending.name.clone(),
                        "The editor connection was interrupted. Try opening it again.".into(),
                    ));
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let busy_here = self.pending.as_ref().is_some_and(|p| p.name == name);
        let title = if busy_here {
            "Opening VS Code…"
        } else {
            "Open in VS Code"
        };
        if ui
            .add_enabled(enabled && self.pending.is_none(), egui::Button::new(title))
            .on_hover_text("Open your environment in VS Code; it starts automatically when needed.")
            .clicked()
        {
            self.error = None;
            let (sender, result) = mpsc::channel();
            let cancel = Arc::new(AtomicBool::new(false));
            let stop = cancel.clone();
            let runtime = runtime.clone();
            let machine = name.to_owned();
            let ctx = ui.ctx().clone();
            match std::thread::Builder::new()
                .name("studio-editor".into())
                .spawn(move || {
                    let result = smol_studio::editor::open(&runtime, &machine, &stop);
                    let _ = sender.send(result);
                    ctx.request_repaint();
                }) {
                Ok(_) => {
                    self.pending = Some(Pending {
                        name: name.into(),
                        cancel,
                        result,
                    })
                }
                Err(error) => {
                    self.error = Some((
                        name.into(),
                        format!("Could not start the editor connection: {error}"),
                    ))
                }
            }
        }
    }

    pub fn show_error(&self, ui: &mut egui::Ui, name: &str) {
        if let Some((machine, error)) = &self.error
            && machine == name
        {
            crate::design::error_notice(ui, "Could not open VS Code.", error);
        }
    }
}
