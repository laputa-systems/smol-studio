use super::*;
use smol_studio::agents::{Bridge, call_desktop};
use std::{process::Command, thread};

fn request(bridge: &Bridge, action: &str) -> (Request, thread::JoinHandle<Result<Value, String>>) {
    let args = match action {
        "create" => json!({"account":"t-one","name":"app","image":"alpine"}),
        "exec" => json!({"account":"t-one","id":"m-one","action":action,"command":"exit 7"}),
        "app_url" => json!({"account":"t-one","id":"m-one","action":action,"port":8080}),
        _ => json!({"account":"t-one","id":"m-one","action":action}),
    };
    let tool = if action == "create" {
        "studio_create_cloud_machine"
    } else {
        "studio_cloud_machine"
    };
    let call = thread::spawn(move || call_desktop(tool, args));
    (
        bridge
            .requests
            .recv_timeout(Duration::from_secs(5))
            .unwrap(),
        call,
    )
}
fn pending(request: Request, stage: Stage) -> Pending {
    Pending {
        request,
        stage,
        created: None,
    }
}
fn snapshot(account: &str) -> Snapshot {
    Snapshot { identity:Some(serde_json::from_value(json!({"subject":"test","tenantId":account,"tenantStatus":"active","scopes":["machine:read","machine:create"]})).unwrap()),machines:vec![serde_json::from_value(json!({"id":"m-one","state":"created"})).unwrap()],..Default::default() }
}

#[test]
fn cloud_agent_events_preserve_completion_and_private_url_delivery() {
    const CHILD: &str = "SMOL_STUDIO_CLOUD_AGENT_EVENT_TEST";
    let Some(root) = std::env::var_os(CHILD) else {
        let root = tempfile::tempdir().unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact","cloud_ui::agents::tests::cloud_agent_events_preserve_completion_and_private_url_delivery","--nocapture"]);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("SMOL") {
                command.env_remove(key);
            }
        }
        command
            .env(CHILD, root.path())
            .env("XDG_CONFIG_HOME", root.path().join("config"))
            .env("XDG_DATA_HOME", root.path().join("data"))
            .env("XDG_CACHE_HOME", root.path().join("cache"))
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                "unix:path=/nonexistent-studio-agent-test-bus",
            );
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let root = std::path::PathBuf::from(root);
    let ctx = egui::Context::default();
    // No restore/login is requested; the real worker has no credentials, and
    // event transitions are injected independently of the HTTP worker test.
    let mut view = CloudView::new(
        &ctx,
        smol_studio::runtime::Runtime {
            executable: "/bin/false".into(),
            state_dir: Some(root),
        },
    );
    let bridge = Bridge::start(|| {}).unwrap();

    let (req, reply) = request(&bridge, "create");
    view.agent = Some(pending(req, Stage::Run));
    view.finish_agent(Event::Created {
        tenant: Some("t-one".into()),
        id: "m-one".into(),
    });
    assert!(view.agent_active());
    assert!(!reply.is_finished());
    view.pending = false;
    view.finish_agent(Event::Error("inventory temporarily unavailable".into()));
    let value = reply.join().unwrap().unwrap();
    assert_eq!(value["completed"], true);
    assert_eq!(value["created_id"], "m-one");
    assert!(
        value["inventory_error"]
            .as_str()
            .unwrap()
            .contains("temporarily")
    );
    assert!(!view.agent_active());
    assert!(!view.valid);

    let (req, reply) = request(&bridge, "delete");
    view.agent = Some(pending(req, Stage::Observe));
    view.finish_agent(Event::Snapshot {
        tenant: Some("t-other".into()),
        snapshot: Box::new(snapshot("t-other")),
    });
    let value = reply.join().unwrap().unwrap();
    assert_eq!(value["completed"], true);
    assert!(
        value["inventory_error"]
            .as_str()
            .unwrap()
            .contains("different account")
    );
    assert!(view.snapshot.identity.is_none());

    let (req, reply) = request(&bridge, "exec");
    view.agent = Some(pending(req, Stage::Run));
    view.finish_agent(Event::CommandFinished {
        tenant: Some("t-one".into()),
        id: "m-one".into(),
        result: Ok(smol_cloud::types::CommandOutput {
            exit_code: Some(7),
            stdout: Some("output".into()),
            stderr: Some("error".into()),
            ..Default::default()
        }),
    });
    let value = reply.join().unwrap().unwrap();
    assert_eq!(value["exit_code"], 7);
    assert_eq!(value["stdout"], "output");
    assert_eq!(value["account"], "t-one");

    let (req, reply) = request(&bridge, "app_url");
    view.agent = Some(pending(req, Stage::Run));
    let url = "http://127.0.0.1:33333";
    let mut output = ctx.run_ui(Default::default(), |_| {
        view.finish_agent(Event::AppOpened {
            request: smol_studio::app_routes::Request::Cloud {
                tenant: Some("t-one".into()),
                id: "m-one".into(),
                guest: 8080,
            },
            url: url.into(),
            copy: true,
        });
    });
    output.textures_delta.clear();
    let value = reply.join().unwrap().unwrap();
    assert_eq!(value["url"], url);
    assert_eq!(view.app_links.len(), 1);
    assert!(
        output.platform_output.commands.is_empty(),
        "agent URL must not modify clipboard or open browser"
    );

    let (req, reply) = request(&bridge, "logs");
    view.agent = Some(pending(req, Stage::Run));
    view.finish_agent(Event::Output {
        kind: OutputKind::Logs,
        tenant: Some("t-other".into()),
        id: "m-one".into(),
        text: "wrong-account-output".into(),
    });
    assert!(reply.join().unwrap().unwrap_err().contains("did not match"));

    let (req, reply) = request(&bridge, "inspect");
    view.agent = Some(pending(req, Stage::Resolve));
    view.finish_agent(Event::Snapshot {
        tenant: None,
        snapshot: Box::new(snapshot("t-one")),
    });
    let value = reply.join().unwrap().unwrap();
    assert_eq!(value["machine"]["id"], "m-one");
    assert!(view.valid);

    let (req, reply) = request(&bridge, "delete");
    view.pending = true;
    view.submit_agent(req);
    assert!(reply.join().unwrap().unwrap_err().contains("busy"));
}

#[test]
fn command_text_keeps_utf8_and_fits_the_mcp_envelope() {
    let input = "\u{0001}".repeat(500_000);
    let (text, truncated) = bounded_text(&input);
    assert!(truncated);
    let value = json!({"stdout":text,"stderr":text,"exit_code":7});
    let envelope = json!({"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":value.to_string()}]}});
    assert!(serde_json::to_vec(&envelope).unwrap().len() < 4 * 1024 * 1024);
    let (text, truncated) = bounded_text(&"🦀".repeat(100_000));
    assert!(truncated);
    assert!(text.ends_with('🦀'));
}
