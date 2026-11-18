//! Native navigation and workload actions share Studio’s existing action guards.
#[cfg(target_os = "macos")]
#[path = "desktop_menu/macos.rs"]
mod macos;
#[path = "desktop_menu/model.rs"]
pub mod model;
#[cfg(target_os = "macos")]
pub use macos::DesktopMenu;

pub fn reveal(ctx: &eframe::egui::Context) {
    #[cfg(target_os = "macos")]
    macos::reveal();
    ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Focus);
}

#[cfg(not(target_os = "macos"))]
pub struct DesktopMenu;
#[cfg(not(target_os = "macos"))]
impl DesktopMenu {
    pub fn new(_ctx: &eframe::egui::Context) -> Self {
        Self
    }
    pub fn input(&self, _raw: &mut eframe::egui::RawInput) -> bool {
        false
    }
    pub fn update(&self, _navigation: bool, _docker: bool, _close: bool) {}
    pub fn workloads(&self, _snapshot: model::Snapshot) {}
    pub fn take_workload_refresh(&self) -> bool {
        false
    }
    pub fn take_workload_actions(&self) -> Vec<model::Action> {
        vec![]
    }
}
