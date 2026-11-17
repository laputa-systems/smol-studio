use eframe::egui;
use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationDidHideNotification, NSApplicationDidUnhideNotification,
};
use objc2_foundation::{
    MainThreadMarker, NSNotification, NSNotificationCenter, NSObject, NSObjectProtocol,
};

define_class!(
    // SAFETY: NSObject has no subclass invariants; AppKit notifications and
    // egui input are handled on the application's main thread.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = egui::Context]
    struct VisibilityObserver;
    unsafe impl NSObjectProtocol for VisibilityObserver {}
    impl VisibilityObserver {
        #[unsafe(method(studioVisibilityChanged:))]
        fn changed(&self, _notification: &NSNotification) {
            self.ivars().request_repaint();
        }
    }
);

pub struct Visibility {
    observer: Retained<VisibilityObserver>,
    center: Retained<NSNotificationCenter>,
    app: Retained<NSApplication>,
}

impl Visibility {
    pub fn new(ctx: &egui::Context) -> Self {
        let mtm =
            MainThreadMarker::new().expect("Studio initializes visibility on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        let observer = VisibilityObserver::alloc(mtm).set_ivars(ctx.clone());
        // SAFETY: Initialize our NSObject subclass and register its correctly
        // typed notification selector. Retain the observer until unregistering.
        let observer: Retained<VisibilityObserver> = unsafe { msg_send![super(observer), init] };
        let center = NSNotificationCenter::defaultCenter();
        unsafe {
            for name in [
                NSApplicationDidHideNotification,
                NSApplicationDidUnhideNotification,
            ] {
                center.addObserver_selector_name_object(
                    &observer,
                    sel!(studioVisibilityChanged:),
                    Some(name),
                    Some(&app),
                );
            }
        }
        Self {
            observer,
            center,
            app,
        }
    }

    pub fn input(&self, raw: &mut egui::RawInput) {
        if self.app.isHidden() {
            // This only modifies this input frame. On unhide the framework's
            // own window occlusion state takes effect again, including unknown.
            for viewport in raw.viewports.values_mut() {
                viewport.occluded = Some(true);
            }
        }
    }
}

impl Drop for Visibility {
    fn drop(&mut self) {
        // SAFETY: The retained observer is still alive and registered here.
        unsafe { self.center.removeObserver(&self.observer) };
    }
}
