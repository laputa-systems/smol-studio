//! Open an environment in the user's existing VS Code installation.

#[cfg(all(test, target_os = "macos"))]
mod live_test;
mod ssh_config;

use crate::runtime::{self, Runtime};
#[cfg(any(target_os = "macos", windows))]
use std::path::PathBuf;
use std::{process::Command, sync::atomic::AtomicBool, time::Duration};

const LIMIT: u64 = 256 * 1024;

fn code() -> Result<Command, String> {
    #[cfg(target_os = "macos")]
    {
        let home = directories::BaseDirs::new().ok_or("Your home folder could not be found.")?;
        for root in [
            PathBuf::from("/Applications"),
            home.home_dir().join("Applications"),
        ] {
            let path = root.join("Visual Studio Code.app/Contents/Resources/app/bin/code");
            if path.is_file() {
                return Ok(Command::new(path));
            }
        }
    }
    #[cfg(windows)]
    {
        for root in [
            std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Programs")),
            std::env::var_os("ProgramFiles").map(PathBuf::from),
        ]
        .into_iter()
        .flatten()
        {
            let app = root.join("Microsoft VS Code");
            let binary = app.join("Code.exe");
            if binary.is_file() {
                let mut command = Command::new(binary);
                command
                    .env("ELECTRON_RUN_AS_NODE", "1")
                    .arg(app.join("resources/app/out/cli.js"));
                return Ok(command);
            }
        }
        Err("Install Visual Studio Code to open this environment in the editor.".into())
    }
    #[cfg(not(windows))]
    Ok(Command::new(runtime::find_tool("code")))
}

/// Runs on a worker: the UI remains responsive during initial editor setup and boot.
pub fn open(runtime: &Runtime, name: &str, cancel: &AtomicBool) -> Result<(), String> {
    let home = directories::BaseDirs::new().ok_or("Your home folder could not be found.")?;
    open_with(runtime, name, home.home_dir(), code, cancel)
}

fn open_with(
    runtime: &Runtime,
    name: &str,
    home: &std::path::Path,
    mut code: impl FnMut() -> Result<Command, String>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    // SSH may start or resume the machine; apply the same handoff check as
    // explicit lifecycle actions before installing or launching the editor.
    crate::machine_transfer::retained::check_local_start(runtime, name, cancel)?;
    let mut editor = code()?;
    let extensions = runtime::capture(
        editor.arg("--list-extensions"),
        Duration::from_secs(30),
        LIMIT,
        cancel,
    )
    .map_err(|error| format!("Could not open Visual Studio Code: {error}"))?;
    if !String::from_utf8_lossy(&extensions).lines().any(|line| {
        line.trim()
            .eq_ignore_ascii_case("ms-vscode-remote.remote-ssh")
    }) {
        runtime::capture(
            code()?.args(["--install-extension", "ms-vscode-remote.remote-ssh"]),
            Duration::from_secs(180),
            LIMIT,
            cancel,
        )?;
    }

    let mut configure = runtime.command_args(
        ["machine", "ssh-config", "--local", "--name", name]
            .into_iter()
            .map(Into::into)
            .collect(),
    )?;
    let connection: smolmachines::SshConnection = serde_json::from_slice(&runtime::capture(
        &mut configure,
        Duration::from_secs(30),
        LIMIT,
        cancel,
    )?)
    .map_err(|error| format!("The environment's editor connection could not be read: {error}"))?;
    ssh_config::install(home, &connection.config)?;

    // Ask the environment for its actual working directory, including the
    // image's configured user and workdir. This also starts a stopped machine.
    let mut directory = Command::new(runtime::find_tool("ssh"));
    directory.arg("-F").arg(&connection.config).args([
        "-o",
        "BatchMode=yes",
        &connection.host,
        "if [ \"$PWD\" = / ] && [ -d \"$HOME\" ]; then cd \"$HOME\"; fi; pwd",
    ]);
    let directory = runtime::capture(&mut directory, Duration::from_secs(300), LIMIT, cancel)?;
    let directory = String::from_utf8(directory)
        .map_err(|_| "The environment returned an invalid working directory.")?;
    let directory = directory.trim_end_matches(['\n', '\r']);
    crate::files::validate_path(directory)?;

    runtime::capture(
        code()?.args([
            "--new-window",
            "--remote",
            &format!("ssh-remote+{}", connection.host),
            directory,
        ]),
        Duration::from_secs(30),
        LIMIT,
        cancel,
    )?;
    Ok(())
}
