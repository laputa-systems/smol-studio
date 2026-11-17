use super::*;
use crate::model::NewMachine;

struct Agent(std::process::Child);
impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn checked(command: &mut Command) {
    let output = command.stdin(Stdio::null()).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "requires SMOL_STUDIO_SETUP_CLI, a hypervisor, network and OpenSSH tools; uses only a disposable key and agent"]
fn first_start_setup_and_ssh_agent_survive_restart() {
    const CHILD: &str = "SMOL_STUDIO_SETUP_CHILD";
    let Some(root) = std::env::var_os(CHILD) else {
        let root = tempfile::Builder::new()
            .prefix("sss-")
            .tempdir_in("/tmp")
            .unwrap();
        let socket = root.path().join("agent.sock");
        let mut agent = Agent(
            Command::new("ssh-agent")
                .args(["-D", "-a"])
                .arg(&socket)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while !socket.exists() {
            assert!(agent.0.try_wait().unwrap().is_none(), "Owned agent exited");
            assert!(Instant::now() < deadline, "Owned agent did not start");
            thread::sleep(Duration::from_millis(20));
        }
        checked(
            Command::new("ssh-keygen")
                .args([
                    "-q",
                    "-t",
                    "ed25519",
                    "-N",
                    "",
                    "-C",
                    "studio-owned-test",
                    "-f",
                ])
                .arg(root.path().join("key")),
        );
        checked(
            Command::new("ssh-add")
                .arg(root.path().join("key"))
                .env("SSH_AUTH_SOCK", &socket),
        );
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "runtime::setup_live_tests::first_start_setup_and_ssh_agent_survive_restart",
                "--ignored",
                "--nocapture",
            ])
            .env(CHILD, root.path())
            .env("SMOLVM_CONFIG", root.path().join("config.toml"))
            .env("SSH_AUTH_SOCK", socket)
            .output()
            .unwrap();
        if !output.status.success() {
            let preserved = root.keep();
            panic!(
                "Owned state preserved at {}: {}\n{}",
                preserved.display(),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        print!("{}", String::from_utf8_lossy(&output.stdout));
        return;
    };
    let root = PathBuf::from(root);
    let runtime = Runtime {
        executable: std::env::var_os("SMOL_STUDIO_SETUP_CLI")
            .expect("SMOL_STUDIO_SETUP_CLI")
            .into(),
        state_dir: Some(root.join("state")),
    };
    let stop = AtomicBool::new(false);
    assert!(
        matches!(runtime.execute(&Operation::Refresh, &stop).unwrap(), Payload::Machines(ref m) if m.is_empty())
    );
    let init = r#"set -eu
apk add --no-scripts openssh-client
mkdir -p /workspace
printf '%s\n' first-start >> /workspace/studio-setup-runs
cat > /workspace/studio-setup-literal <<'SMOL_EOF'
$HOME "quoted" \\backslash
SMOL_EOF
"#;
    for (name, image) in [
        ("setup-bare-owned", ""),
        ("setup-image-owned", "alpine:3.21"),
    ] {
        let exec = |command: &str| -> Result<String, String> {
            let Payload::Output { text, .. } = runtime.execute(
                &Operation::Exec {
                    name: name.into(),
                    command: command.into(),
                },
                &stop,
            )?
            else {
                return Err("Expected command output".into());
            };
            if !text.trim_end().ends_with("Exit status: 0") {
                return Err(format!("{name}: {command}: {text}"));
            }
            Ok(text)
        };
        let result = (|| -> Result<(), String> {
            runtime.execute(
                &Operation::Create(NewMachine {
                    name: name.into(),
                    image: image.into(),
                    cpus: 1,
                    memory_mib: 512,
                    network: true,
                    ssh_agent: true,
                    init_script: init.into(),
                    ..Default::default()
                }),
                &stop,
            )?;
            for cycle in 0..2 {
                runtime.execute(&Operation::Start(name.into()), &stop)?;
                // Starting an already-running machine must not repeat setup.
                runtime.execute(&Operation::Start(name.into()), &stop)?;
                exec("test \"$(cat /workspace/studio-setup-runs)\" = first-start")?;
                let literal = exec("cat /workspace/studio-setup-literal")?;
                if !literal.contains("$HOME \"quoted\" \\\\backslash") {
                    return Err("First-start script text changed before reaching the guest".into());
                }
                runtime.execute(
                    &Operation::TransferFile {
                        name: name.into(),
                        guest: "/workspace/studio-owned-key.pub".into(),
                        local: root.join("key.pub"),
                        upload: true,
                    },
                    &stop,
                )?;
                // OpenSSH asks the forwarded agent to sign and verifies the result
                // against our disposable public key; no host keys are accessed.
                exec("test -S \"$SSH_AUTH_SOCK\" && ssh-add -T /workspace/studio-owned-key.pub")?;
                runtime.execute(&Operation::Stop(name.into()), &stop)?;
                println!("{name}: start {cycle}, one-time setup and SSH signing passed");
            }
            Ok(())
        })();
        let cleanup = runtime.execute(&Operation::Delete(name.into()), &stop);
        assert!(cleanup.is_ok(), "Owned fixture cleanup failed: {cleanup:?}");
        result.unwrap();
    }
    let name = "setup-retry-owned";
    let result = (|| -> Result<(), String> {
        runtime.execute(
            &Operation::Create(NewMachine {
                name: name.into(),
                cpus: 1,
                memory_mib: 256,
                init_script: "set -eu\nmkdir -p /workspace\nif [ ! -f /workspace/attempted ]; then touch /workspace/attempted; exit 23; fi\nprintf '%s\\n' ready >> /workspace/completed\n".into(),
                ..Default::default()
            }),
            &stop,
        )?;
        match runtime.execute(&Operation::Start(name.into()), &stop) {
            Err(error) if error.contains("23") => {}
            other => return Err(format!("Expected first-start failure, got {other:?}")),
        }
        for _ in 0..2 {
            runtime.execute(&Operation::Start(name.into()), &stop)?;
            let output = runtime.execute(
                &Operation::Exec {
                    name: name.into(),
                    command: "test \"$(cat /workspace/completed)\" = ready".into(),
                },
                &stop,
            )?;
            if !matches!(output, Payload::Output { ref text, .. } if text.trim_end().ends_with("Exit status: 0"))
            {
                return Err(format!(
                    "Failed initialization did not recover once: {output:?}"
                ));
            }
            runtime.execute(&Operation::Stop(name.into()), &stop)?;
        }
        println!("{name}: failed setup retried successfully, then skipped after restart");
        runtime.execute(&Operation::Start(name.into()), &stop)?;
        let owned_pid = || -> Result<u32, String> {
            let Payload::Machines(machines) = runtime.execute(&Operation::Refresh, &stop)? else {
                return Err("Expected owned machine inventory".into());
            };
            machines
                .iter()
                .find(|m| m.name == name)
                .and_then(|m| m.pid)
                .filter(|pid| *pid > 1 && *pid != std::process::id())
                .ok_or_else(|| "Owned machine has no live PID".into())
        };
        let stalled_pid = owned_pid()?;
        // Freeze only this fixture's VMM: its PID stays alive but its guest can
        // no longer respond. The CLI must reach the shared recovery probe.
        let frozen = Command::new("kill")
            .args(["-STOP", &stalled_pid.to_string()])
            .status()
            .map_err(|e| e.to_string())?;
        if !frozen.success() {
            return Err("Could not suspend the owned VMM".into());
        }
        runtime.execute(&Operation::Start(name.into()), &stop)?;
        if owned_pid()? == stalled_pid {
            return Err("Start incorrectly accepted an unresponsive guest as running".into());
        }
        let output = runtime.execute(
            &Operation::Exec {
                name: name.into(),
                command: "test \"$(cat /workspace/completed)\" = ready".into(),
            },
            &stop,
        )?;
        if !matches!(output, Payload::Output { ref text, .. } if text.trim_end().ends_with("Exit status: 0"))
        {
            return Err(format!("Recovered guest lost completed setup: {output:?}"));
        }
        runtime.execute(&Operation::Stop(name.into()), &stop)?;
        println!("{name}: unresponsive guest replaced and completed setup preserved");
        Ok(())
    })();
    let cleanup = runtime.execute(&Operation::Delete(name.into()), &stop);
    assert!(cleanup.is_ok(), "Owned fixture cleanup failed: {cleanup:?}");
    result.unwrap();
    assert!(
        matches!(runtime.execute(&Operation::Refresh, &stop).unwrap(), Payload::Machines(ref m) if m.is_empty())
    );
}
