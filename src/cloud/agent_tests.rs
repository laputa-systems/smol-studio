use super::*;
use crate::agents::{Cloud, Operation};

fn next(worker: &CloudWorker) -> Event {
    worker
        .events
        .recv_timeout(Duration::from_secs(5))
        .expect("worker response")
}

#[test]
fn agent_controls_use_the_account_worker_and_preserve_nonzero_command_status() {
    let identity = json!({"subject":"test-user","tenantId":"t-one","tenantStatus":"active","scopes":["machine:read","machine:create","machine:exec","machine:delete"]});
    let steps = [
        (
            "create",
            "stopped",
            201,
            json!({"id":"m-one","state":"created"}).to_string(),
        ),
        ("start", "created", 204, String::new()),
        (
            "exec",
            "started",
            200,
            json!({"exitCode":7,"stdout":"command-marker","stderr":"error-marker"}).to_string(),
        ),
        (
            "logs",
            "started",
            200,
            "data: {\"message\":\"log-marker\"}\n\n".into(),
        ),
        ("stop", "started", 204, String::new()),
        ("delete", "stopped", 204, String::new()),
    ];
    let mut replies = vec![];
    for (action, state, status, body) in &steps {
        let machines = if *action == "create" {
            json!([])
        } else {
            json!([{"id":"m-one","name":"agent-cloud","state":state,"ready":true}])
        };
        replies.extend([
            (200, identity.to_string()),
            (200, "[]".into()),
            (200, machines.to_string()),
            (*status, body.clone()),
        ]);
    }
    let (endpoint, requests, server) = tests::server(replies);
    let worker = CloudWorker::with_backend(|| {}, move || Ok(tests::backend(&endpoint)));
    for (action, _, _, _) in steps {
        // Initial discovery can be personal; all operations must pin the account
        // returned by that fresh authenticated snapshot.
        worker.submit(Action::Refresh { tenant: None }).unwrap();
        let Event::Snapshot { snapshot, .. } = next(&worker) else {
            panic!("snapshot expected")
        };
        let args = match action {
            "create" => {
                json!({"account":"t-one","name":"agent-cloud","image":"alpine:3.22","ports":[8080]})
            }
            "exec" => json!({"account":"t-one","id":"m-one","action":"exec","command":"exit 7"}),
            _ => json!({"account":"t-one","id":"m-one","action":action}),
        };
        let Operation::Cloud(operation) = Operation::parse(
            if action == "create" {
                "studio_create_cloud_machine"
            } else {
                "studio_cloud_machine"
            },
            args,
        )
        .unwrap() else {
            panic!("cloud tool expected")
        };
        assert!(
            Cloud::List
                .inventory(&snapshot, None)
                .get("account")
                .is_some()
        );
        worker
            .submit(operation.prepare(&snapshot).unwrap().unwrap())
            .unwrap();
        match (action, next(&worker)) {
            ("create", Event::Created { tenant, id }) => {
                assert_eq!(tenant.as_deref(), Some("t-one"));
                assert_eq!(id, "m-one");
            }
            ("exec", Event::CommandFinished { tenant, id, result }) => {
                assert_eq!(tenant.as_deref(), Some("t-one"));
                assert_eq!(id, "m-one");
                let output = result.unwrap();
                assert_eq!(output.exit_code, Some(7));
                assert_eq!(output.stdout.as_deref(), Some("command-marker"));
            }
            ("logs", Event::Output { text, .. }) => assert!(text.contains("log-marker")),
            ("start" | "stop" | "delete", Event::Completed) => {}
            _ => panic!("unexpected worker response"),
        }
    }
    server.join().unwrap();
    let requests: Vec<_> = requests.try_iter().collect();
    assert_eq!(requests.len(), 24);
    for request in requests.iter().skip(3).step_by(4) {
        assert!(request.to_lowercase().contains("smol-tenant: t-one\r\n"));
    }
    assert!(requests[7].starts_with("POST /v1/machines/m-one/start?waitReady=true "));
    assert!(requests[11].contains("\"command\":[\"/bin/sh\",\"-lc\",\"exit 7\"]"));
    assert!(requests[23].starts_with("DELETE /v1/machines/m-one "));
}
