//! Native application visibility supplements window visibility where AppKit
//! does not deliver an occlusion event when the whole application is hidden.
#[cfg(target_os = "macos")]
#[path = "visibility/macos.rs"]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::Visibility;

#[cfg(not(target_os = "macos"))]
pub struct Visibility;
#[cfg(not(target_os = "macos"))]
impl Visibility {
    pub fn new(_ctx: &eframe::egui::Context) -> Self {
        Self
    }
    pub fn input(&self, _raw: &mut eframe::egui::RawInput) {}
}
