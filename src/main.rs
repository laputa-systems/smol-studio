#![cfg_attr(
    all(feature = "gui", target_os = "windows"),
    windows_subsystem = "windows"
)]

#[cfg(feature = "gui")]
mod activity_monitor_ui;
#[cfg(feature = "gui")]
mod app_access_ui;
#[cfg(feature = "gui")]
mod appearance;
#[cfg(feature = "gui")]
mod cloud_ui;
#[cfg(feature = "gui")]
mod command_progress_ui;
#[cfg(feature = "gui")]
mod design;
#[cfg(feature = "gui")]
mod desktop_menu;
#[cfg(feature = "gui")]
mod docker_ui;
#[cfg(feature = "gui")]
mod file_picker;
#[cfg(feature = "gui")]
mod files_ui;
#[cfg(all(feature = "gui", target_os = "linux"))]
mod installation_ui;
#[cfg(feature = "gui")]
mod kubernetes_ui;
#[cfg(feature = "gui")]
mod live_access_ui;
#[cfg(feature = "gui")]
mod live_logs_ui;
#[cfg(feature = "gui")]
mod local_apps_ui;
#[cfg(feature = "gui")]
mod machine_settings_ui;
#[cfg(feature = "gui")]
mod navigation_ui;
#[cfg(feature = "gui")]
mod new_machine_ui;
#[cfg(feature = "gui")]
mod search_ui;
#[cfg(feature = "gui")]
mod terminal_ui;
#[cfg(all(feature = "gui", test))]
mod test_support;
#[cfg(feature = "gui")]
mod ui;
#[cfg(feature = "gui")]
mod usage_ui;
#[cfg(feature = "gui")]
mod visibility;

#[cfg(feature = "gui")]
use eframe::egui;
use smol_studio::runtime::Runtime;

#[cfg(feature = "gui")]
type MainResult = eframe::Result;
#[cfg(not(feature = "gui"))]
type MainResult = Result<(), std::convert::Infallible>;

fn main() -> MainResult {
    #[cfg(unix)]
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("--watch-container-mounts"))
    {
        let args: Vec<_> = std::env::args_os().skip(2).collect();
        let [socket] = args.as_slice() else {
            std::process::exit(2);
        };
        if let Err(error) = smol_studio::container_mount_watch::run(std::path::Path::new(socket)) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--setup-local-apps")) {
        if std::env::args_os().count() != 2 {
            eprintln!("Run smol-studio --setup-local-apps without other arguments.");
            std::process::exit(2);
        }
        if let Err(error) = smol_studio::app_gateway::desktop::setup_local_apps() {
            eprintln!("Local app setup failed: {error}");
            std::process::exit(1);
        }
        println!("Local app addresses are enabled. Open Studio to activate them.");
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--mcp")) {
        if std::env::args_os().count() != 2 {
            eprintln!("Run smol-studio --mcp without other arguments.");
            std::process::exit(2);
        }
        if let Err(error) =
            smol_studio::agents::serve_stdio(std::io::stdin().lock(), std::io::stdout().lock())
        {
            eprintln!("Agent connection ended: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(all(feature = "gui", target_os = "linux"))]
    if let Some(result) = installation_command() {
        if let Err(error) = result {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(all(feature = "gui", target_os = "linux"))]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--install")) {
        if std::env::args_os().count() != 2 {
            eprintln!("Run smol-studio --install without other arguments.");
            std::process::exit(2);
        }
        match smol_studio::linux_install::install_current() {
            Ok(path) => println!(
                "Smol Studio is available in your application menu.\n{}",
                path.display()
            ),
            Err(error) => {
                eprintln!("Could not install Smol Studio: {error}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    let mut runtime = Runtime::discover();
    match smol_studio::preferences::Preferences::load() {
        Ok(p) => {
            if std::env::var_os("SMOL_STUDIO_CLI").is_none()
                && let Some(path) = p.smol_cli
            {
                runtime.executable = path;
            }
        }
        Err(e) => eprintln!("{e}"),
    }
    let mut wait_image = None;
    let mut install_mac = None;
    let mut cluster_build = None;
    let mut prepare_containers = false;
    let mut relaunch = false;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--migrate-orbstack-url") => {
                let input = args.next().and_then(|v| v.into_string().ok());
                let Some(input) = input.filter(|_| std::env::args_os().count() == 3) else {
                    eprintln!("Expected --migrate-orbstack-url URL");
                    std::process::exit(2);
                };
                match smol_studio::app_gateway::bookmark::migrate(&input) {
                    Ok(url) => println!("{url}"),
                    Err(error) => {
                        eprintln!("{error}");
                        std::process::exit(1);
                    }
                }
                return Ok(());
            }
            Some("--install-mac-command") => {
                let Some(name) = args.next().and_then(|v| v.into_string().ok()) else {
                    eprintln!("Expected --install-mac-command VM");
                    std::process::exit(2);
                };
                install_mac = Some(name);
            }
            Some("--wait-for-kubernetes-image") => {
                let cluster = args.next().and_then(|arg| arg.into_string().ok());
                let image = args.next().and_then(|arg| arg.into_string().ok());
                let (Some(cluster), Some(image)) = (cluster, image) else {
                    eprintln!("Expected --wait-for-kubernetes-image CLUSTER IMAGE:TAG");
                    std::process::exit(2);
                };
                wait_image = Some((cluster, image));
            }
            Some("--build-for-kubernetes") => {
                let name = args.next().and_then(|arg| arg.into_string().ok());
                let tag = args.next().and_then(|arg| arg.into_string().ok());
                let (Some(name), Some(tag), Some(folder)) = (name, tag, args.next()) else {
                    eprintln!("Expected --build-for-kubernetes CLUSTER IMAGE:TAG FOLDER");
                    std::process::exit(2);
                };
                cluster_build = Some((name, tag, std::path::PathBuf::from(folder)));
            }
            Some("--prepare-containers") => prepare_containers = true,
            Some("--relaunch") => relaunch = true,
            Some("--cli") => runtime.executable = path_argument(&mut args, "--cli"),
            Some("--help" | "-h") => {
                println!(
                    "Smol Studio\n\nUsage: smol-studio [--cli PATH] [--prepare-containers]\n       smol-studio [--cli PATH] --build-for-kubernetes CLUSTER IMAGE:TAG FOLDER\n       smol-studio [--cli PATH] --wait-for-kubernetes-image CLUSTER IMAGE:TAG\n       smol-studio [--cli PATH] --install-mac-command VM\n       smol-studio --migrate-orbstack-url URL\n       smol-studio --mcp\n\nThe Smol CLI is found beside Studio, on PATH, or through SMOL_STUDIO_CLI."
                );
                #[cfg(feature = "gui")]
                println!(
                    "Agent tools connect to the open desktop through MCP stdio.\nClosing Studio leaves machines running."
                );
                #[cfg(not(feature = "gui"))]
                println!(
                    "\nThis build has no desktop UI; choose an explicit command.\n--mcp forwards tool calls to a separate, already-running Studio desktop."
                );
                #[cfg(all(feature = "gui", target_os = "linux"))]
                println!(
                    "\nInstall or upgrade: smol-studio --install\nList installed versions: smol-studio --installed-versions\nRestore an installed version: smol-studio --restore-version ID"
                );
                #[cfg(target_os = "macos")]
                println!(
                    "\nEnable local HTTPS: quit Studio, then run smol-studio --setup-local-apps.\nmacOS will ask to install the one-shot socket helper and trust local app certificates."
                );
                return Ok(());
            }
            _ => {
                eprintln!("Unknown argument: {}", arg.to_string_lossy());
                std::process::exit(2);
            }
        }
    }
    if let Some((cluster, tag)) = wait_image {
        if install_mac.is_some() || cluster_build.is_some() || prepare_containers || relaunch {
            eprintln!("Choose one Studio operation.");
            std::process::exit(2);
        }
        match smol_studio::kubernetes::wait_for_image(
            &runtime,
            &cluster,
            &tag,
            &std::sync::atomic::AtomicBool::new(false),
        ) {
            Ok(reference) => println!("{reference}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if let Some(name) = install_mac {
        if cluster_build.is_some() || prepare_containers || relaunch {
            eprintln!("Choose one Studio operation.");
            std::process::exit(2);
        }
        if let Err(e) = smol_studio::machine_access::install_mac_command(&runtime, &name) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        println!(
            "Installed /usr/local/bin/mac. Configure the guest SSH host smol-mac for your Mac account."
        );
        return Ok(());
    }
    if let Some((name, tag, folder)) = cluster_build {
        if prepare_containers || relaunch {
            eprintln!("Choose one Studio operation.");
            std::process::exit(2);
        }
        let stop = std::sync::atomic::AtomicBool::new(false);
        if let Err(error) =
            smol_studio::kubernetes::build_for_cluster(&runtime, &name, &tag, &folder, &stop)
        {
            eprintln!("{error}");
            std::process::exit(1);
        }
        println!("Image {tag} is ready in cluster {name}.");
        return Ok(());
    }
    if prepare_containers {
        let stop = std::sync::atomic::AtomicBool::new(false);
        match smol_studio::docker_connection::prepare(&runtime, &stop) {
            Ok(c) if c.state == smol_studio::docker_connection::State::Ready => {
                println!("{}", c.description())
            }
            Ok(c) => {
                eprintln!("{}", c.diagnostics());
                std::process::exit(1);
            }
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    open_desktop(runtime, relaunch)
}

#[cfg(not(feature = "gui"))]
fn open_desktop(_runtime: Runtime, _relaunch: bool) -> MainResult {
    eprintln!("This build has no desktop UI. Run smol-studio --help for available commands.");
    std::process::exit(2);
}

#[cfg(feature = "gui")]
fn open_desktop(runtime: Runtime, relaunch: bool) -> MainResult {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let _instance = loop {
        match smol_studio::preferences::instance_lock() {
            Ok(lock) => break lock,
            Err(_) if relaunch && std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(25))
            }
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
    };
    #[cfg(target_os = "macos")]
    smol_studio::app_gateway::desktop::reserve_before_threads();
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Smol Studio")
            .with_app_id("com.smolmachines.studio")
            .with_inner_size(DEFAULT_WINDOW_SIZE)
            .with_min_inner_size(MIN_WINDOW_SIZE)
            .with_icon(window_icon()),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        setup.power_preference = eframe::wgpu::PowerPreference::LowPower;
    }
    eframe::run_native(
        "Smol Studio",
        options,
        Box::new(move |cc| {
            Ok(Box::new(
                ui::Studio::new(cc, runtime).with_agents(&cc.egui_ctx),
            ))
        }),
    )
}

/// Size the window opens at.
#[cfg(feature = "gui")]
pub(crate) const DEFAULT_WINDOW_SIZE: egui::Vec2 = egui::vec2(1080.0, 720.0);
/// Smallest window the layout tests hold every page to.
#[cfg(feature = "gui")]
pub(crate) const MIN_WINDOW_SIZE: egui::Vec2 = egui::vec2(960.0, 640.0);

/// eframe replaces the macOS application icon with any non-empty icon, so the
/// bundle's `SmolStudio.icns` stays the Dock icon only when this one is empty.
#[cfg(all(feature = "gui", target_os = "macos"))]
fn window_icon() -> egui::IconData {
    egui::IconData::default()
}

#[cfg(all(feature = "gui", not(target_os = "macos")))]
fn window_icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/brand-mark.png"))
        .expect("bundled Studio icon")
}

#[cfg(all(feature = "gui", target_os = "linux"))]
fn installation_command() -> Option<Result<(), String>> {
    use smol_studio::linux_install::{RestoreRequest, installed_versions, restore_version};
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|s| s.to_str()) {
        Some("--installed-versions") => Some((|| {
            if args.len() != 1 {
                return Err("Run smol-studio --installed-versions without other arguments.".into());
            }
            let versions = installed_versions().map_err(|e| e.to_string())?;
            for version in versions.versions {
                println!(
                    "{}  {}{}",
                    version.id,
                    version.version,
                    if version.id == versions.current {
                        "  [selected]"
                    } else {
                        ""
                    }
                );
            }
            for warning in versions.warnings {
                eprintln!("Unavailable version: {warning}");
            }
            Ok(())
        })()),
        Some("--restore-version") => {
            Some((|| {
                if args.len() != 2 {
                    return Err("Run smol-studio --restore-version ID, using an ID from --installed-versions.".into());
                }
                let target = args[1]
                    .to_str()
                    .ok_or("Version ID must be UTF-8")?
                    .to_owned();
                let current = installed_versions().map_err(|e| e.to_string())?.current;
                restore_version(&RestoreRequest { current, target }).map_err(|e| e.to_string())?;
                println!(
                    "Installed version selected. Quit and reopen Studio to use it.\nRunning workloads and saved data are unchanged."
                );
                Ok(())
            })())
        }
        _ => None,
    }
}

fn path_argument(
    args: &mut impl Iterator<Item = std::ffi::OsString>,
    flag: &str,
) -> std::path::PathBuf {
    args.next()
        .filter(|value| !value.is_empty())
        .map(Into::into)
        .unwrap_or_else(|| {
            eprintln!("{flag} needs a path. Run smol-studio --help for usage.");
            std::process::exit(2);
        })
}
