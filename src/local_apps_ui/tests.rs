use super::*;
use smol_studio::app_gateway::{
    AppName,
    discovery::{App, Snapshot},
    session::State,
};
use std::sync::Arc;

fn details() -> ContainerDetails {
    ContainerDetails::parse(&serde_json::to_vec(&serde_json::json!({
        "Id": "a".repeat(64), "Name": "/customer-preview-with-a-very-long-project-name-0123456789",
        "State": {"Status":"running", "StartedAt":"current-generation"},
        "Config": {"Image":"alpine", "Labels":{}}, "NetworkSettings":{"Ports":{}},
    })).unwrap()).unwrap()
}
fn state(details: &ContainerDetails) -> State {
    let current = App {
        name: smol_studio::app_gateway::discovery::container_address(&details.name),
        container: details.id.clone(),
        started_at: details.started_at.clone(),
        port: 8080,
    };
    State {
        snapshot: Arc::new(Snapshot {
            apps: vec![
                App {
                    name: AppName::parse("stale.smol.localhost").unwrap(),
                    started_at: "old-generation".into(),
                    ..current.clone()
                },
                current,
            ],
            ..Default::default()
        }),
        ..Default::default()
    }
}
pub(super) fn frame(
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    mut render: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(420.0, 600.0),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            egui::Frame::new().inner_margin(16).show(ui, |ui| {
                render(ui);
            });
        },
    );
    output.textures_delta.clear();
    output
}
pub(super) fn label(output: &egui::FullOutput, wanted: &str) -> Option<egui::Rect> {
    fn find(shape: &egui::Shape, wanted: &str) -> Option<egui::Rect> {
        match shape {
            egui::Shape::Text(text) if text.galley.job.text == wanted => {
                Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, wanted)),
            _ => None,
        }
    }
    output
        .shapes
        .iter()
        .find_map(|s| find(&s.shape, wanted).filter(|r| s.clip_rect.contains_rect(*r)))
}
pub(super) fn click(pos: egui::Pos2) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}
pub(super) fn context() -> egui::Context {
    let ctx = egui::Context::default();
    design::theme(&ctx);
    ctx.all_styles_mut(|s| s.animation_time = 0.0);
    ctx
}
#[test]
fn unavailable_certificate_retries_only_after_the_user_clicks() {
    let ctx = context();
    let details = details();
    let mut state = state(&details);
    Arc::make_mut(&mut state.snapshot)
        .unavailable
        .insert(details.id.clone(), "Credential access was denied.".into());
    let mut action = None;
    let mut render = |ui: &mut egui::Ui| {
        action = app_card(
            ui,
            &details,
            &[],
            Status {
                phase: &Phase::Ready,
                session: Some(&state),
                error: None,
                restarting: false,
            },
        );
    };
    frame(&ctx, vec![], &mut render);
    let output = frame(&ctx, vec![], &mut render);
    let button = label(&output, "Retry addresses").unwrap().center();
    assert!(action.is_none());
    frame(&ctx, click(button), |ui| {
        action = app_card(
            ui,
            &details,
            &[],
            Status {
                phase: &Phase::Ready,
                session: Some(&state),
                error: None,
                restarting: false,
            },
        );
    });
    assert_eq!(action, Some(Action::Refresh));
}
#[test]
fn narrow_app_card_keeps_open_and_copy_reachable_and_uses_the_current_generation() {
    let ctx = context();
    let details = details();
    let state = state(&details);
    let render = |ui: &mut egui::Ui| {
        app_card(
            ui,
            &details,
            &[],
            Status {
                phase: &Phase::Ready,
                session: Some(&state),
                error: None,
                restarting: false,
            },
        );
    };
    frame(&ctx, vec![], render);
    let output = frame(&ctx, vec![], render);
    assert!(label(&output, "Other addresses (1)").is_none());
    let copy = label(&output, "Copy URL")
        .expect("copy button visible at narrow width")
        .center();
    let open = label(&output, "Open app")
        .expect("open button visible at narrow width")
        .center();
    let expected = state.snapshot.apps[1].url();
    let copied = frame(&ctx, click(copy), render);
    assert!(
        copied
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyText(value) if value == &expected))
    );
    let opened = frame(&ctx, click(open), render);
    assert!(
        opened
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::OpenUrl(value) if value.url == expected))
    );
}
#[test]
fn paused_containers_do_not_offer_a_stale_app_link() {
    let ctx = context();
    let mut details = details();
    let state = state(&details);
    details.state = "paused".into();
    let render = |ui: &mut egui::Ui| {
        app_card(
            ui,
            &details,
            &[],
            Status {
                phase: &Phase::Ready,
                session: Some(&state),
                error: None,
                restarting: false,
            },
        );
    };
    frame(&ctx, vec![], render);
    let output = frame(&ctx, vec![], render);
    assert!(label(&output, "Resume this container to open its apps.").is_some());
    assert!(label(&output, "Open app").is_none());
}
fn view() -> View {
    View {
        controller: None,
        error: None,
        setup_open: false,
        restart: false,
        restart_consumed: false,
    }
}
#[test]
fn cancelling_the_setup_dialog_releases_its_guard_without_requesting_restart() {
    let ctx = context();
    let mut view = view();
    view.setup_open = true;
    assert!(view.modal_open());
    frame(&ctx, vec![], |ui| view.setup_dialog(ui.ctx()));
    let output = frame(&ctx, vec![], |ui| view.setup_dialog(ui.ctx()));
    let pos = label(&output, "Cancel").unwrap().center();
    frame(&ctx, click(pos), |ui| view.setup_dialog(ui.ctx()));
    assert!(!view.modal_open());
    assert!(!view.restart_requested());
}
#[test]
fn failed_restart_has_a_visible_retry_action() {
    let ctx = context();
    let mut view = view();
    view.restart = true;
    view.restart_consumed = true;
    view.restart_failed("Launch failed".into());
    assert!(!view.restart_requested());
    let details = details();
    let render = |ui: &mut egui::Ui| {
        app_card(
            ui,
            &details,
            &[],
            Status {
                phase: &Phase::RestartRequired,
                session: None,
                error: view.error.as_deref(),
                restarting: view.restart,
            },
        );
    };
    frame(&ctx, vec![], render);
    let output = frame(&ctx, vec![], render);
    let pos = label(&output, "Restart Studio").unwrap().center();
    let mut action = None;
    frame(&ctx, click(pos), |ui| {
        action = app_card(
            ui,
            &details,
            &[],
            Status {
                phase: &Phase::RestartRequired,
                session: None,
                error: view.error.as_deref(),
                restarting: view.restart,
            },
        );
    });
    assert_eq!(action, Some(Action::Restart));
}

#[test]
fn escape_cancels_setup_without_starting_it() {
    let ctx = context();
    let mut view = view();
    view.setup_open = true;
    frame(&ctx, vec![], |ui| view.setup_dialog(ui.ctx()));
    frame(
        &ctx,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        |ui| view.setup_dialog(ui.ctx()),
    );
    assert!(!view.modal_open());
    assert!(!view.setting_up());
    assert!(!view.restart_requested());
}
