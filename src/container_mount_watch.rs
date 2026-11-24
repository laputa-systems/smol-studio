//! Forward host changes only for host bind mounts used by Docker containers.
//! The helper follows the daemon's event connection, including after Studio quits.
use crate::app_gateway::engine::Client;
use fs2::FileExt;
use notify::{
    Event, EventKind, RecursiveMode, Watcher,
    event::{ModifyKind, RenameMode},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

fn lock(socket: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(socket.with_file_name("studio-bind-watch.lock"))
}

pub(crate) fn ensure(
    runtime: &crate::runtime::Runtime,
    socket: &Path,
    stop: &AtomicBool,
) -> Result<(), String> {
    let check = lock(socket).map_err(|e| e.to_string())?;
    match check.try_lock_exclusive() {
        Ok(()) => FileExt::unlock(&check).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
        Err(e) => return Err(e.to_string()),
    }
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    cmd.env("SMOL_STUDIO_CLI", &runtime.executable);
    if let Some(dir) = &runtime.state_dir {
        cmd.env("SMOLVM_DATA_DIR", dir);
    }
    #[cfg(not(test))]
    cmd.arg("--watch-container-mounts").arg(socket);
    #[cfg(test)]
    cmd.args([
        "--ignored",
        "--exact",
        "container_mount_watch::tests::worker",
    ])
    .env("STUDIO_WATCH_TEST_SOCKET", socket);
    let log = fs::File::create(socket.with_file_name("studio-bind-watch.log"))
        .map_err(|e| e.to_string())?;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match check.try_lock_exclusive() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok(());
            }
            Ok(()) => FileExt::unlock(&check).map_err(|e| e.to_string())?,
            Err(e) => return Err(e.to_string()),
        }
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            return Err("The shared VM's file watcher could not start. See studio-bind-watch.log in its machine directory.".into());
        }
        if stop.load(Ordering::Relaxed) || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Shared VM file watcher startup was interrupted.".into());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

#[derive(Deserialize)]
struct Container {
    #[serde(rename = "Mounts", default)]
    mounts: Vec<Mount>,
}
#[derive(Deserialize)]
struct Mount {
    #[serde(rename = "Type")]
    kind: String,
    #[serde(rename = "Source", default)]
    source: PathBuf,
}

struct BindWatches {
    home: PathBuf,
    roots: BTreeSet<PathBuf>,
    watcher: notify::RecommendedWatcher,
}

impl BindWatches {
    async fn refresh(&mut self, client: &Client) -> io::Result<()> {
        let containers: Vec<Container> = client.json("/containers/json?all=false", 8 << 20).await?;
        let desired: BTreeSet<_> = containers
            .into_iter()
            .flat_map(|c| c.mounts)
            .filter(|m| m.kind == "bind")
            .filter_map(|m| m.source.canonicalize().ok())
            .filter(|p| p.starts_with(&self.home))
            .collect();
        for p in self.roots.difference(&desired).cloned().collect::<Vec<_>>() {
            let _ = self.watcher.unwatch(&p);
            self.roots.remove(&p);
        }
        for p in desired.difference(&self.roots).cloned().collect::<Vec<_>>() {
            let mode = if p.is_dir() {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            };
            if let Err(e) = self.watcher.watch(&p, mode) {
                eprintln!("Could not watch a container bind source: {e}");
            } else {
                self.roots.insert(p);
            }
        }
        Ok(())
    }

    fn collect(&self, event: Event, pending: &mut BTreeMap<PathBuf, u32>) {
        let mask = match event.kind {
            EventKind::Access(_) => return,
            EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(RenameMode::From)) => 0x200,
            EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_)) => 0x106,
            _ => 0x6,
        };
        for path in event.paths {
            if !self.roots.iter().any(|root| path.starts_with(root)) {
                continue;
            }
            let Ok(relative) = path.strip_prefix(&self.home) else {
                continue;
            };
            let guest = Path::new("/run/smolvm/virtiofs/smolvm0").join(relative);
            let Some(name) = guest.to_str() else { continue };
            if name.contains('\n') {
                continue;
            }
            if mask == 0x200 || !path.exists() {
                // The removed inode may already be gone when the guest resolves it.
                pending.insert(guest.clone(), 0x200);
                if let Some(parent) = guest.parent() {
                    pending.insert(parent.into(), 0x40000002);
                }
            } else {
                pending.insert(guest, mask | if path.is_dir() { 0x40000000 } else { 0 });
            }
        }
    }
}

fn notify_guest(socket: &Path, pending: &BTreeMap<PathBuf, u32>) -> io::Result<()> {
    // Smol's FsNotify request is length-prefixed JSON on the machine agent socket.
    let mut stream = UnixStream::connect(socket.with_file_name("agent.sock"))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let events: Vec<_> = pending
        .iter()
        .map(|(path, mask)| serde_json::json!({"path":path,"mask":mask}))
        .collect();
    for chunk in events.chunks(128) {
        let body = serde_json::to_vec(&serde_json::json!({"method":"fs_notify","events":chunk}))?;
        stream.write_all(&(body.len() as u32).to_be_bytes())?;
        stream.write_all(&body)?;
        let mut size = [0; 4];
        stream.read_exact(&mut size)?;
        let size = u32::from_be_bytes(size) as usize;
        if size > 65536 {
            return Err(io::Error::other(
                "Invalid filesystem notification response size",
            ));
        }
        let mut data = vec![0; size];
        stream.read_exact(&mut data)?;
        let value: serde_json::Value = serde_json::from_slice(&data)?;
        if value["status"] != "ok" || value["data"]["supported"] != true {
            return Err(io::Error::other(
                "Guest filesystem notifications unavailable",
            ));
        }
    }
    Ok(())
}

async fn watch_mounts(socket: &Path) -> io::Result<()> {
    let client = Client::new(socket.to_owned())?;
    let mut events = client.workspace_events().await?;
    let (tx, mut rx) = tokio::sync::mpsc::channel::<notify::Result<Event>>(256);
    let home = directories::BaseDirs::new()
        .ok_or_else(|| io::Error::other("Missing home directory"))?
        .home_dir()
        .canonicalize()?;
    let mut watches = BindWatches {
        home,
        roots: BTreeSet::new(),
        watcher: notify::recommended_watcher(move |event| {
            let _ = tx.blocking_send(event);
        })
        .map_err(io::Error::other)?,
    };
    watches.refresh(&client).await?;
    let ready = lock(socket)?;
    match ready.try_lock_exclusive() {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
        Err(e) => return Err(e),
    }
    let publisher = crate::container_image_feed::Publisher::start(
        socket.to_owned(),
        crate::runtime::Runtime::discover(),
    );
    let result: io::Result<()> = async {
        loop {
            tokio::select! {
                event = events.next() => {
                    let event = event?;
                    if event.images_changed() { publisher.changed(); }
                    if event.mounts_changed() {
                        watches.refresh(&client).await?;
                    }
                }
                Some(change) = rx.recv() => {
                    let mut pending = BTreeMap::new();
                    for change in std::iter::once(change).chain(std::iter::from_fn(|| rx.try_recv().ok())).take(256) {
                        match change {
                            Ok(event) => watches.collect(event, &mut pending),
                            Err(error) => eprintln!("Container bind watch: {error}"),
                        }
                    }
                    if !pending.is_empty() {
                        notify_guest(socket, &pending)?;
                    }
                }
            }
        }
    }.await;
    rx.close();
    result
}

pub fn run(socket: &Path) -> io::Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(watch_mounts(socket))
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "child of the shared VM integration test"]
    fn worker() {
        super::run(&std::path::PathBuf::from(
            std::env::var_os("STUDIO_WATCH_TEST_SOCKET").unwrap(),
        ))
        .unwrap();
    }
}
