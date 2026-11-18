use super::*;
use std::{path::PathBuf, process::Command};

#[test]
fn offload_signin_keeps_the_environment_and_cancellation_prevents_a_late_review() {
    const CHILD: &str = "SMOL_STUDIO_OFFLOAD_CONNECT_TEST";
    let Some(root) = std::env::var_os(CHILD) else {
        let root = tempfile::tempdir().unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "cloud_ui::transfer::connect_tests::offload_signin_keeps_the_environment_and_cancellation_prevents_a_late_review", "--nocapture"]);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("SMOL") {
                command.env_remove(key);
            }
        }
        let output = command
            .env(CHILD, root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_DATA_HOME", root.path().join("data"))
            .env("XDG_CACHE_HOME", root.path().join("cache"))
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                "unix:path=/nonexistent-studio-offload-bus",
            )
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let root = PathBuf::from(root);
    let runtime = Runtime {
        executable: root.join("unused-cli"),
        state_dir: Some(root),
    };
    let ctx = egui::Context::default();
    // No credential restore or login is requested; only frontend account
    // events are simulated, as in the other cloud UI interaction tests.
    let mut view = CloudView::new(&ctx, runtime.clone());
    view.prepare_move(runtime.clone(), "build-worker".into());
    render(&ctx, &mut view, vec![]);
    let labels = render(&ctx, &mut view, vec![]);
    assert!(labels.iter().any(|(text, _)| text == "Sign in with Smol"));
    assert!(
        labels
            .iter()
            .any(|(text, _)| text == "Move build-worker to cloud")
    );
    assert!(!labels.iter().any(|(text, _)| text == "Pause and move"));

    view.pending = true;
    render(&ctx, &mut view, vec![]);
    assert_eq!(
        view.transfer.connect_source.as_ref().unwrap().1,
        "build-worker"
    );
    view.pending = false;
    view.valid = true;
    view.snapshot.identity = Some(
        serde_json::from_value(serde_json::json!({
            "subject":"test", "tenantId":"team", "tenantStatus":"active", "scopes":["machine:read"]
        }))
        .unwrap(),
    );
    let labels = render(&ctx, &mut view, vec![]);
    assert!(
        view.transfer.connect_source.is_some(),
        "read permission must not start a move review"
    );
    let cancel = labels
        .iter()
        .find(|(text, _)| text == "Cancel")
        .unwrap()
        .1
        .center();
    for pressed in [true, false] {
        render(
            &ctx,
            &mut view,
            vec![
                egui::Event::PointerMoved(cancel),
                egui::Event::PointerButton {
                    pos: cancel,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    assert!(!view.transfer.open);
    assert!(view.transfer.connect_source.is_none());
    view.snapshot
        .identity
        .as_mut()
        .unwrap()
        .scopes
        .push("machine:create".into());
    render(&ctx, &mut view, vec![]);
    assert!(
        !view.pending,
        "late sign-in must not revive a canceled move"
    );

    view.snapshot.identity = None;
    view.prepare_move(runtime, "build-worker".into());
    view.snapshot.identity = Some(serde_json::from_value(serde_json::json!({
        "subject":"test", "tenantId":"team", "tenantStatus":"active", "scopes":["machine:read","machine:create"]
    })).unwrap());
    render(&ctx, &mut view, vec![]);
    assert!(view.pending && view.transfer.busy);
    assert!(view.transfer.connect_source.is_none());
    assert!(
        !view.mutation,
        "sign-in may prepare a review, never pause or move a workload"
    );
    assert!(view.transfer.plan.is_none());
}

fn render(
    ctx: &egui::Context,
    view: &mut CloudView,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    fn collect(shape: &egui::Shape, labels: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(text) => labels.push((
                text.galley.job.text.clone(),
                text.galley.rect.translate(text.pos.to_vec2()),
            )),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, labels);
                }
            }
            _ => {}
        }
    }
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(960.0, 640.0),
            )),
            events,
            ..Default::default()
        },
        |_| view.transfer_dialog(ctx),
    );
    let mut labels = vec![];
    for shape in &output.shapes {
        collect(&shape.shape, &mut labels);
    }
    output.textures_delta.clear();
    labels
}
