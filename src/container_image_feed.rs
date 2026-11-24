//! Publish tagged images from the shared Docker socket to the managed K3s archive feed.
use crate::{
    command_progress::Progress,
    runtime::{Runtime, capture},
};
use notify::{RecursiveMode, Watcher};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

#[derive(Deserialize)]
struct Feed {
    path: PathBuf,
    consumers: usize,
}

fn locate(runtime: &Runtime, cancel: &AtomicBool) -> Result<Feed, String> {
    let bytes = capture(
        &mut runtime.engine_command(&["machine", "image-feed"])?,
        Duration::from_secs(60),
        1 << 20,
        cancel,
    )?;
    let feed: Feed = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if !feed.path.is_absolute()
        || feed.path.file_name().is_none_or(|n| n != "image-feed")
        || feed.path.canonicalize().ok().as_ref() != Some(&feed.path)
    {
        return Err("Invalid managed Kubernetes image directory.".into());
    }
    Ok(feed)
}

fn archive_name(id: &str, tags: &BTreeSet<String>) -> String {
    let mut hash = Sha256::new();
    hash.update(id);
    for tag in tags {
        hash.update([0]);
        hash.update(tag);
    }
    format!("studio-docker-{:x}.tar", hash.finalize())
}

fn owned(name: &str) -> bool {
    name.strip_prefix("studio-docker-")
        .and_then(|s| s.strip_suffix(".tar"))
        .is_some_and(crate::app_gateway::engine::valid_id)
}

pub(crate) fn tagged_images(
    endpoint: &str,
    cancel: &AtomicBool,
) -> Result<BTreeMap<String, BTreeSet<String>>, String> {
    let mut inventory = BTreeMap::<String, BTreeSet<String>>::new();
    let data = capture(
        crate::docker_cli::command().args([
            "--host",
            endpoint,
            "image",
            "ls",
            "--no-trunc",
            "--format",
            "{{json .}}",
        ]),
        Duration::from_secs(30),
        8 << 20,
        cancel,
    )?;
    #[derive(Deserialize)]
    struct Row {
        #[serde(rename = "ID")]
        id: String,
        #[serde(rename = "Repository")]
        repo: String,
        #[serde(rename = "Tag")]
        tag: String,
    }
    for line in data.split(|b| *b == b'\n').filter(|s| !s.is_empty()) {
        let row: Row = serde_json::from_slice(line).map_err(|e| e.to_string())?;
        if row.repo == "<none>" || row.tag == "<none>" {
            continue;
        }
        crate::storage::validate_image_id(&row.id)?;
        let tag = format!("{}:{}", row.repo, row.tag);
        crate::storage::validate_reference(&tag)?;
        inventory.entry(row.id).or_default().insert(tag);
    }
    Ok(inventory)
}

fn sync(feed: Feed, socket: &Path, cancel: &AtomicBool) -> Result<(), String> {
    let endpoint = format!("unix://{}", socket.display());
    let inventory = if feed.consumers == 0 {
        BTreeMap::new()
    } else {
        tagged_images(&endpoint, cancel)?
    };
    let desired: BTreeMap<_, _> = inventory
        .into_iter()
        .map(|(id, tags)| (archive_name(&id, &tags), (id, tags)))
        .collect();
    for entry in fs::read_dir(&feed.path).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if let Some(name) = entry.file_name().to_str()
            && owned(name)
            && !desired.contains_key(name)
        {
            fs::remove_file(entry.path()).map_err(|e| e.to_string())?;
        }
    }
    let mut failures = Vec::new();
    for (name, (id, tags)) in desired {
        let path = feed.path.join(name);
        if path.is_file() {
            continue;
        }
        if cancel.load(Ordering::Acquire) {
            return Err("Image publication stopped.".into());
        }
        let publish = || -> Result<(), String> {
            // Keep partial archives outside the directory watched by Kubernetes.
            let mut tmp = tempfile::NamedTempFile::new_in(feed.path.parent().unwrap())
                .map_err(|e| e.to_string())?;
            let mut cmd = crate::docker_cli::command();
            cmd.args(["--host", &endpoint, "image", "save"]).args(&tags);
            Progress::new(|| {}).capture_to_file(
                cmd,
                tmp.reopen().map_err(|e| e.to_string())?,
                Duration::from_secs(1800),
                cancel,
            )?;
            crate::image_archive::verify_export(
                tmp.as_file_mut(),
                &id,
                &tags.into_iter().collect::<Vec<_>>(),
            )?;
            tmp.persist(path).map_err(|e| e.to_string())?;
            Ok(())
        };
        if let Err(error) = publish() {
            failures.push(format!("{id}: {error}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

pub(crate) struct Publisher {
    wake: mpsc::SyncSender<()>,
    cancel: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Publisher {
    pub fn start(socket: PathBuf, runtime: Runtime) -> Self {
        let (wake, rx) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let trigger = wake.clone();
        let worker = thread::spawn(move || {
            let mut watcher = None;
            let mut retry = None;
            loop {
                if let Some(delay) = retry {
                    let _ = rx.recv_timeout(delay);
                } else if rx.recv().is_err() {
                    break;
                }
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let result = (|| {
                    let feed = locate(&runtime, &stop)?;
                    if watcher.is_none() {
                        let sender = trigger.clone();
                        let mut events = notify::recommended_watcher(
                            move |event: notify::Result<notify::Event>| {
                                if event.is_ok_and(|e| {
                                    e.paths.iter().any(|p| {
                                        p.file_name().is_some_and(|n| {
                                            n.to_string_lossy().starts_with(".smol-probe-")
                                        })
                                    })
                                }) {
                                    let _ = sender.try_send(());
                                }
                            },
                        )
                        .map_err(|e| e.to_string())?;
                        events
                            .watch(&feed.path, RecursiveMode::NonRecursive)
                            .map_err(|e| e.to_string())?;
                        watcher = Some(events);
                        // Re-read after subscribing to include clusters started during setup.
                        return sync(locate(&runtime, &stop)?, &socket, &stop);
                    }
                    sync(feed, &socket, &stop)
                })();
                retry = match result {
                    Ok(()) => None,
                    Err(error) => {
                        eprintln!("Kubernetes image publication: {error}");
                        // Older engines without an image feed can still run containers.
                        if watcher.is_none() {
                            None
                        } else {
                            Some(Duration::from_secs(60))
                        }
                    }
                };
            }
        });
        let publisher = Self {
            wake,
            cancel,
            worker: Some(worker),
        };
        publisher.changed();
        publisher
    }
    pub fn changed(&self) {
        let _ = self.wake.try_send(());
    }
}
impl Drop for Publisher {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.changed();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
