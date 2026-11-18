use super::*;
use crate::{
    machine_settings::{Protocol, Settings},
    model::Operation,
    runtime::Runtime,
};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

const PERIOD: Duration = Duration::from_secs(5);
const STATUS_TIMEOUT: Duration = Duration::from_secs(2);
const HELD: &str = "This app is paused for a machine operation or transfer.";

pub(crate) struct Observer {
    shared: Shared,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Observer {
    pub fn new(
        shared: Shared,
        path: PathBuf,
        runtime: Runtime,
        stop: Arc<AtomicBool>,
        publish: impl Fn(Vec<Status>, Option<String>) + Send + 'static,
    ) -> Self {
        let worker_shared = shared.clone();
        let worker_stop = stop.clone();
        let thread = thread::spawn(move || {
            if let Err(error) = worker_shared.initialize_local_runtime(runtime) {
                publish(Vec::new(), Some(error));
                return;
            }
            let mut observations = Observations::default();
            let mut previous = (Vec::new(), None);
            while !worker_stop.load(Ordering::Acquire) {
                let (wait, error) = match observations.step(&worker_shared, &path, &worker_stop) {
                    Ok(wait) => (Some(wait), None),
                    Err(error) => {
                        worker_shared.suspend_local_routes();
                        for (_, status) in &mut observations.rows {
                            status.error = Some(error.clone());
                        }
                        (None, Some(error))
                    }
                };
                let update = (
                    observations
                        .rows
                        .iter()
                        .map(|(_, status)| status.clone())
                        .collect(),
                    error,
                );
                if update != previous {
                    publish(update.0.clone(), update.1.clone());
                    previous = update;
                }
                let Ok(state) = worker_shared.inner.lock() else {
                    break;
                };
                if worker_stop.load(Ordering::Acquire) {
                    break;
                }
                // A registration or transfer may have happened after the
                // observation released the mutex. Never lose that notification.
                if wait.as_ref().is_some_and(|wait| wait.epoch != state.epoch) {
                    continue;
                }
                match wait.map_or(Some(PERIOD), |wait| wait.timeout) {
                    Some(timeout) => {
                        let _ = worker_shared.changed.wait_timeout(state, timeout);
                    }
                    None => {
                        // No saved local apps: sleep until registration,
                        // a runtime/ownership change, or shutdown wakes us.
                        drop(worker_shared.changed.wait(state));
                    }
                }
            }
            worker_shared.close_local();
        });
        Self {
            shared,
            stop,
            thread: Some(thread),
        }
    }
}
impl Drop for Observer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.shared.wake_local();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Shared {
    fn initialize_local_runtime(&self, runtime: Runtime) -> Result<()> {
        let mut state = self
            .inner
            .lock()
            .map_err(|_| "App routing is unavailable.")?;
        if state.runtime.is_none() {
            state.runtime = Some(runtime);
        }
        Ok(())
    }

    fn suspend_local_routes(&self) {
        if let Ok(mut state) = self.inner.lock() {
            state.epoch = state.epoch.wrapping_add(1);
            if let Some(registry) = state.registry.as_mut() {
                let _ = registry
                    .suspend_matching(|row, _| matches!(row.resource, Resource::Local { .. }));
            }
        }
    }
    pub fn wake_local(&self) {
        // Take the wait mutex so shutdown cannot notify between a worker's
        // stop check and its atomic release-and-wait operation.
        if let Ok(_state) = self.inner.lock() {
            self.changed.notify_all();
        }
    }

    fn close_local(&self) {
        if let Ok(mut state) = self.inner.lock()
            && let Some(registry) = state.registry.as_mut()
        {
            for row in &registry.saved {
                if matches!(row.resource, Resource::Local { .. }) {
                    registry.active.remove(&row.id);
                    registry.named.remove(&row.id);
                    registry.listeners.remove(&row.id);
                }
            }
            registry.publish_named();
        }
    }
}

#[cfg(all(test, unix))]
mod tests;

#[derive(Default)]
struct Observations {
    cursor: usize,
    rows: Vec<(Resource, Status)>,
}
struct Wait {
    epoch: u64,
    timeout: Option<Duration>,
}

struct Observation {
    runtime: Runtime,
    resource: Resource,
    epoch: u64,
    apps: Vec<SavedApp>,
    held: bool,
}
impl Observations {
    fn step(&mut self, shared: &Shared, path: &std::path::Path, stop: &AtomicBool) -> Result<Wait> {
        let mut state = shared.load(path.to_path_buf())?;
        let epoch = state.0.epoch;
        let Some(runtime) = state.0.runtime.clone() else {
            return Ok(Wait {
                epoch,
                timeout: None,
            });
        };
        let Resource::Local {
            state_dir: scope, ..
        } = Resource::local(&runtime, "", 0)?
        else {
            unreachable!()
        };
        let all_saved = state.saved_apps();
        let has_saved_local_apps = all_saved
            .iter()
            .any(|app| matches!(app.resource, Resource::Local { .. }));
        // Holds change through the shared registry and wake this observer.
        // Include other scopes: an unheld bookmark may become selected after
        // an external symlink change, which still needs periodic discovery.
        let all_local_held = all_saved
            .iter()
            .filter(|app| matches!(app.resource, Resource::Local { .. }))
            .all(|app| {
                app.held
                    || state
                        .0
                        .local_holds
                        .iter()
                        .any(|hold| same_local_machine(hold, &app.resource))
            });
        let saved: Vec<_> = all_saved.into_iter().filter(|app| {
            matches!(&app.resource, Resource::Local {state_dir, ..} if state_dir == &scope)
        }).collect();
        self.rows.retain(|(resource, status)| {
            saved.iter().any(|app| {
                &app.resource == resource
                    && app.url == status.url
                    && matches!(&status.request, Request::Local {runtime: r,..} if r == &runtime)
            })
        });
        let mut resources = Vec::new();
        for app in &saved {
            if !resources.contains(&app.resource) {
                resources.push(app.resource.clone());
            }
        }
        if resources.is_empty() {
            return Ok(Wait {
                epoch,
                // A custom path (or one of its ancestors) can be redirected
                // to another saved scope without an in-app settings change.
                // Keep reconciliation while any local bookmark may reappear.
                timeout: (has_saved_local_apps && !all_local_held).then_some(PERIOD),
            });
        }
        if all_local_held {
            // Publish every held address in one update, then sleep until a
            // release, registration, runtime change or shutdown signals us.
            let pending: Vec<_> = resources
                .into_iter()
                .map(|resource| Observation {
                    runtime: runtime.clone(),
                    held: state
                        .0
                        .local_holds
                        .iter()
                        .any(|hold| same_local_machine(hold, &resource)),
                    apps: saved
                        .iter()
                        .filter(|app| app.resource == resource)
                        .cloned()
                        .collect(),
                    resource,
                    epoch,
                })
                .collect();
            drop(state);
            for observation in pending {
                self.apply(shared, path, observation, Err(HELD.into()), stop)?;
            }
            return Ok(Wait {
                epoch,
                timeout: None,
            });
        }
        self.cursor %= resources.len();
        let resource = resources[self.cursor].clone();
        self.cursor += 1;
        let held = state
            .0
            .local_holds
            .iter()
            .any(|hold| same_local_machine(hold, &resource));
        let apps: Vec<_> = saved
            .into_iter()
            .filter(|app| app.resource == resource)
            .collect();
        let observation = Observation {
            runtime,
            resource,
            epoch: state.0.epoch,
            held,
            apps,
        };
        // Suspend held addresses without asking a paused VM to do any work.
        if held || observation.apps.iter().all(|app| app.held) {
            for app in &observation.apps {
                state.suspend_app(&app.resource, app.guest)?;
            }
        }
        drop(state);
        let checked = if held || observation.apps.iter().all(|app| app.held) {
            Err(HELD.into())
        } else {
            read_status(&observation.runtime, &observation.resource, stop)
        };
        self.apply(shared, path, observation, checked, stop)?;
        // One read verifies every saved port on a machine; rotate machines so
        // a slow or unavailable CLI cannot monopolize the observer indefinitely.
        Ok(Wait {
            epoch,
            timeout: Some((PERIOD / resources.len() as u32).max(Duration::from_millis(100))),
        })
    }

    fn apply(
        &mut self,
        shared: &Shared,
        path: &std::path::Path,
        observation: Observation,
        checked: Result<(Settings, Option<u32>)>,
        stop: &AtomicBool,
    ) -> Result<()> {
        let mut state = shared.load(path.to_path_buf())?;
        if stop.load(Ordering::Acquire)
            || state.0.epoch != observation.epoch
            || state.0.runtime.as_ref() != Some(&observation.runtime)
        {
            return Ok(());
        }
        self.rows
            .retain(|(resource, _)| resource != &observation.resource);
        let Resource::Local {
            name, created_at, ..
        } = &observation.resource
        else {
            unreachable!()
        };
        for app in observation.apps {
            // A transfer can change address ownership while status is in flight.
            let still_owned = state.saved_apps().into_iter().any(|current| {
                current.resource == app.resource
                    && current.guest == app.guest
                    && current.url == app.url
                    && current.held == app.held
            });
            if !still_owned {
                continue;
            }
            if checked
                .as_ref()
                .is_ok_and(|(settings, _)| settings.created_at != *created_at)
            {
                state.suspend_app(&app.resource, app.guest)?;
                continue; // Never show or adopt the old address on a replacement VM.
            }
            let pid = checked.as_ref().ok().and_then(|(_, pid)| *pid);
            let result = (|| {
                if app.held || observation.held {
                    return Err(HELD.into());
                }
                let (settings, pid) = checked.as_ref().map_err(Clone::clone)?;
                let pid = pid
                    .filter(|pid| *pid != 0)
                    .ok_or("Start or resume this machine to use its app.")?;
                if settings.state != "running" {
                    return Err("Start or resume this machine to use its app.".into());
                }
                let port = settings
                    .port_mappings
                    .iter()
                    .find(|port| {
                        port.guest == app.guest && port.host != 0 && port.protocol == Protocol::Tcp
                    })
                    .ok_or("This app port is no longer published by the machine.")?;
                state
                    .local(&app.resource, app.guest, port.host, pid)
                    .map(|_| ())
            })();
            if result.is_err() {
                state.suspend_app(&app.resource, app.guest)?;
            }
            self.rows.push((
                app.resource,
                Status {
                    request: Request::Local {
                        runtime: observation.runtime.clone(),
                        name: name.clone(),
                        pid,
                        guest: app.guest,
                    },
                    url: app.url,
                    error: result.err(),
                },
            ));
        }
        self.rows.sort_by(|(_, a), (_, b)| a.url.cmp(&b.url));
        Ok(())
    }
}

fn read_status(
    runtime: &Runtime,
    resource: &Resource,
    stop: &AtomicBool,
) -> Result<(Settings, Option<u32>)> {
    let Resource::Local { name, .. } = resource else {
        unreachable!()
    };
    let bytes = crate::runtime::capture(
        &mut runtime.command(&Operation::ReadSettings(name.clone()))?,
        STATUS_TIMEOUT,
        4 * 1024 * 1024,
        stop,
    )?;
    let settings = Settings::parse(&bytes, name)?;
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| "Cannot read the machine process identity.")?;
    let pid = value["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok());
    Ok((settings, pid))
}
