//! Durable app identities and scoped SDK listeners. The caller verifies the
//! machine's current identity and published port before activating a route.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use smolmachines::Tunnel;
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard},
};

pub(crate) mod local;

type Result<T> = std::result::Result<T, String>;
const MAX_APPS: usize = 128;
const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Local {
        runtime: crate::runtime::Runtime,
        name: String,
        pid: Option<u32>,
        guest: u16,
    },
    Cloud {
        tenant: Option<String>,
        id: String,
        guest: u16,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub request: Request,
    pub url: String,
    pub error: Option<String>,
}

#[derive(Clone)]
pub(crate) struct SavedApp {
    pub resource: Resource,
    pub guest: u16,
    pub url: String,
    pub held: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "location", rename_all = "snake_case")]
pub enum Resource {
    Local {
        state_dir: Option<PathBuf>,
        name: String,
        created_at: u64,
    },
    Cloud {
        endpoint: String,
        account: String,
        id: String,
    },
}
impl Resource {
    pub fn local(runtime: &crate::runtime::Runtime, name: &str, created_at: u64) -> Result<Self> {
        let state_dir = runtime
            .state_dir
            .as_ref()
            .map(fs::canonicalize)
            .transpose()
            .map_err(|_| "Cannot identify the local machine directory.")?;
        Ok(Self::Local {
            state_dir,
            name: name.into(),
            created_at,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Saved {
    id: String,
    port: u16,
    guest: u16,
    resource: Resource,
    hold: Option<String>,
}

#[derive(PartialEq)]
enum Active {
    Local(u16, u32),
    Cloud([u8; 32]),
}

pub struct Registry {
    path: PathBuf,
    saved: Vec<Saved>,
    listeners: HashMap<String, Tunnel>,
    active: HashMap<String, Active>,
}

#[derive(Default)]
struct State {
    registry: Option<Registry>,
    runtime: Option<crate::runtime::Runtime>,
    epoch: u64,
    local_holds: Vec<Resource>,
}
#[derive(Clone, Default)]
pub(crate) struct Shared {
    inner: Arc<Mutex<State>>,
    changed: Arc<Condvar>,
}
pub(crate) struct Guard<'a>(MutexGuard<'a, State>, &'a Condvar);
impl std::ops::Deref for Guard<'_> {
    type Target = Registry;
    fn deref(&self) -> &Registry {
        self.0.registry.as_ref().unwrap()
    }
}
impl std::ops::DerefMut for Guard<'_> {
    fn deref_mut(&mut self) -> &mut Registry {
        self.0.registry.as_mut().unwrap()
    }
}
impl Guard<'_> {
    pub fn local(
        &mut self,
        resource: &Resource,
        guest: u16,
        host: u16,
        pid: u32,
    ) -> Result<String> {
        if self
            .0
            .local_holds
            .iter()
            .any(|scope| same_local_machine(scope, resource))
        {
            return Err(
                "This machine is changing. Its app address will resume after the operation.".into(),
            );
        }
        let registry = self.0.registry.as_mut().unwrap();
        let before = registry.saved.len();
        let result = registry.local(resource, guest, host, pid);
        // A listener may be saved even when activating its route fails. Wake
        // the observer so it can report the failure and retry that address.
        if registry.saved.len() != before {
            self.0.epoch = self.0.epoch.wrapping_add(1);
            self.1.notify_all();
        }
        result
    }
    pub fn hold(&mut self, resource: &Resource, transfer: &str) -> Result<()> {
        self.0.epoch = self.0.epoch.wrapping_add(1);
        self.1.notify_all();
        self.0.registry.as_mut().unwrap().hold(resource, transfer)
    }
    pub fn release(&mut self, resource: &Resource, transfer: &str) -> Result<()> {
        self.0.epoch = self.0.epoch.wrapping_add(1);
        self.1.notify_all();
        self.0
            .registry
            .as_mut()
            .unwrap()
            .release(resource, transfer)
    }
    pub fn hand_off(
        &mut self,
        source: &Resource,
        destination: &Resource,
        transfer: &str,
    ) -> Result<()> {
        self.0.epoch = self.0.epoch.wrapping_add(1);
        self.1.notify_all();
        self.0
            .registry
            .as_mut()
            .unwrap()
            .hand_off(source, destination, transfer)
    }
}

fn same_local_machine(a: &Resource, b: &Resource) -> bool {
    matches!((a, b), (Resource::Local {state_dir: a, name: x, ..}, Resource::Local {state_dir: b, name: y, ..}) if a == b && x == y)
}

/// Kept by the command worker, so hiding the UI cannot release a running
/// operation's routing hold. Dropping a queued/failed command releases it too.
pub struct LocalHold {
    shared: Shared,
    scope: Resource,
}
impl Drop for LocalHold {
    fn drop(&mut self) {
        if let Ok(mut state) = self.shared.inner.lock() {
            if let Some(index) = state
                .local_holds
                .iter()
                .position(|scope| scope == &self.scope)
            {
                state.local_holds.remove(index);
            }
            state.epoch = state.epoch.wrapping_add(1);
            self.shared.changed.notify_all();
        }
    }
}
impl Shared {
    pub fn set_local_runtime(&self, runtime: crate::runtime::Runtime) -> Result<()> {
        let mut state = self
            .inner
            .lock()
            .map_err(|_| "App routing is unavailable.")?;
        if state.runtime.as_ref() != Some(&runtime) {
            state.epoch = state.epoch.wrapping_add(1);
            if let Some(registry) = state.registry.as_mut() {
                registry
                    .suspend_matching(|row, _| matches!(row.resource, Resource::Local { .. }))?;
            }
            state.runtime = Some(runtime);
            self.changed.notify_all();
        }
        Ok(())
    }

    pub fn hold_local(&self, runtime: &crate::runtime::Runtime, name: &str) -> Result<LocalHold> {
        let scope = Resource::local(runtime, name, 0)?;
        let mut state = self
            .inner
            .try_lock()
            .map_err(|_| "App access is updating. Retry this machine action.")?;
        state.epoch = state.epoch.wrapping_add(1);
        if let Some(registry) = state.registry.as_mut() {
            registry.suspend_matching(|row, _| same_local_machine(&row.resource, &scope))?;
        }
        state.local_holds.push(scope.clone());
        self.changed.notify_all();
        Ok(LocalHold {
            shared: self.clone(),
            scope,
        })
    }
    pub fn load(&self, path: PathBuf) -> Result<Guard<'_>> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| "App routing is unavailable.")?;
        if guard.registry.is_none() {
            guard.registry = Some(Registry::load(path)?);
        }
        Ok(Guard(guard, &self.changed))
    }
    pub fn suspend_cloud(&self) -> Result<()> {
        if let Some(registry) = self
            .inner
            .lock()
            .map_err(|_| "App routing is unavailable.")?
            .registry
            .as_mut()
        {
            registry.suspend_cloud()?;
        }
        Ok(())
    }
    pub fn suspend_cloud_machine(&self, endpoint: &str, id: &str) -> Result<()> {
        if let Some(registry) = self
            .inner
            .lock()
            .map_err(|_| "App routing is unavailable.")?
            .registry
            .as_mut()
        {
            registry.suspend_matching(|row, _| matches!(&row.resource, Resource::Cloud { endpoint: e, id: i, .. } if e == endpoint && i == id))?;
        }
        Ok(())
    }
    /// UI lifecycle changes never wait behind cloud I/O or a settings write.
    pub fn suspend_local(&self, runtime: &crate::runtime::Runtime, name: &str) -> Result<()> {
        let mut guard = self
            .inner
            .try_lock()
            .map_err(|_| "App access is updating. Retry this machine action.")?;
        guard.epoch = guard.epoch.wrapping_add(1);
        if let Some(registry) = guard.registry.as_mut() {
            let scope = Resource::local(runtime, name, 0)?;
            registry.suspend_matching(|row, _| matches!((&row.resource, &scope),
                (Resource::Local { state_dir: a, name: x, .. }, Resource::Local { state_dir: b, name: y, .. }) if a == b && x == y))?;
        }
        Ok(())
    }
    pub fn reconcile_local(
        &self,
        runtime: &crate::runtime::Runtime,
        machines: &[crate::model::Machine],
    ) -> Result<()> {
        let mut guard = self
            .inner
            .try_lock()
            .map_err(|_| "App access is updating.")?;
        if let Some(registry) = guard.registry.as_mut() {
            let previous_active = registry.active.len();
            let Resource::Local {
                state_dir: scope, ..
            } = Resource::local(runtime, "", 0)?
            else {
                unreachable!()
            };
            registry.suspend_matching(|row, active| {
                let (
                    Resource::Local {
                        state_dir, name, ..
                    },
                    Active::Local(host, pid),
                ) = (&row.resource, active)
                else {
                    return false;
                };
                state_dir == &scope
                    && !machines.iter().any(|m| {
                        m.name == *name
                            && m.state == "running"
                            && m.pid == Some(*pid)
                            && m.port_mappings
                                .as_deref()
                                .unwrap_or_default()
                                .iter()
                                .any(|p| {
                                    p.host == *host
                                        && p.guest == row.guest
                                        && p.protocol.eq_ignore_ascii_case("tcp")
                                })
                    })
            })?;
            if registry.active.len() != previous_active {
                guard.epoch = guard.epoch.wrapping_add(1);
            }
        }
        Ok(())
    }
}

impl Registry {
    pub fn load(path: PathBuf) -> Result<Self> {
        let saved: Vec<Saved> = match fs::File::open(&path) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(MAX_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| "Cannot read saved app addresses.")?;
                if bytes.len() as u64 > MAX_BYTES {
                    return Err("Saved app addresses exceed the size limit.".into());
                }
                serde_json::from_slice(&bytes)
                    .map_err(|_| "Saved app addresses are invalid; they were not replaced.")?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(_) => return Err("Cannot read saved app addresses.".into()),
        };
        if saved.len() > MAX_APPS
            || saved.iter().enumerate().any(|(index, row)| {
                row.id.len() != 32
                    || !row
                        .id
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    || row.port == 0
                    || row.guest == 0
                    || saved[..index].iter().any(|other| {
                        other.id == row.id
                            || other.port == row.port
                            || (other.resource == row.resource && other.guest == row.guest)
                    })
            })
        {
            return Err("Saved app addresses contain invalid or conflicting identities.".into());
        }
        // Loading never connects to a stored destination or spends credentials.
        Ok(Self {
            path,
            saved,
            listeners: HashMap::new(),
            active: HashMap::new(),
        })
    }

    fn save(&self) -> Result<()> {
        let parent = self.path.parent().ok_or("Cannot locate app settings.")?;
        fs::create_dir_all(parent).map_err(|_| "Cannot create the app settings directory.")?;
        let mut file =
            tempfile::NamedTempFile::new_in(parent).map_err(|_| "Cannot save app addresses.")?;
        let bytes =
            serde_json::to_vec_pretty(&self.saved).map_err(|_| "Cannot encode app addresses.")?;
        file.write_all(&bytes)
            .map_err(|_| "Cannot save app addresses.")?;
        file.as_file()
            .sync_all()
            .map_err(|_| "Cannot save app addresses.")?;
        file.persist(&self.path)
            .map_err(|_| "Cannot replace saved app addresses.")?;
        Ok(())
    }

    fn listener(&mut self, resource: &Resource, guest: u16) -> Result<String> {
        if guest == 0 {
            return Err("Choose a published app port.".into());
        }
        let existing = self
            .saved
            .iter()
            .find(|row| &row.resource == resource && row.guest == guest)
            .cloned();
        let row = if let Some(row) = existing {
            if row.hold.is_some() {
                return Err("This app is paused for a machine transfer. Finish or recover the transfer first.".into());
            }
            row
        } else {
            if self.saved.len() >= MAX_APPS {
                return Err("The saved app address limit has been reached.".into());
            }
            let mut random = [0u8; 16];
            getrandom::fill(&mut random).map_err(|_| "Cannot allocate an app identity.")?;
            let id: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
            let listener = Tunnel::bind_http(0, &format!("smol-{id}"))
                .map_err(|_| "Cannot reserve an app address.")?;
            let row = Saved {
                id: id.clone(),
                port: listener.address().port(),
                guest,
                resource: resource.clone(),
                hold: None,
            };
            self.saved.push(row.clone());
            if let Err(error) = self.save() {
                self.saved.pop();
                return Err(error);
            }
            self.listeners.insert(id, listener);
            row
        };
        if !self.listeners.contains_key(&row.id) {
            let listener = Tunnel::bind_http(row.port, &format!("smol-{}", row.id))
                .map_err(|_| format!("The saved app port {} is busy. Close its other listener and retry; the app URL was not changed.", row.port))?;
            self.listeners.insert(row.id.clone(), listener);
        }
        Ok(row.id)
    }

    pub fn local(
        &mut self,
        resource: &Resource,
        guest: u16,
        host: u16,
        pid: u32,
    ) -> Result<String> {
        if !matches!(resource, Resource::Local { .. }) || host == 0 {
            return Err("Verify the local app's published TCP port before opening it.".into());
        }
        let id = self.listener(resource, guest)?;
        let listener = self.listeners.get_mut(&id).unwrap();
        if self.active.get(&id) != Some(&Active::Local(host, pid)) {
            listener
                .route_local(([127, 0, 0, 1], host).into())
                .map_err(|e| e.to_string())?;
            self.active.insert(id, Active::Local(host, pid));
        }
        Ok(listener.browser_url().unwrap().into())
    }

    pub fn cloud(
        &mut self,
        resource: &Resource,
        guest: u16,
        client: &smol_cloud::blocking::Client,
    ) -> Result<String> {
        let Resource::Cloud {
            endpoint,
            account,
            id,
        } = resource
        else {
            return Err("Verify the cloud app's identity before opening it.".into());
        };
        if client.credentials().base_url() != endpoint || client.tenant() != Some(account.as_str())
        {
            self.suspend_cloud()?;
            return Err("The app's cloud account changed; its address remains suspended.".into());
        }
        let key = self.listener(resource, guest)?;
        let fingerprint = Sha256::digest(client.credentials().api_key().as_bytes()).into();
        let listener = self.listeners.get_mut(&key).unwrap();
        if self.active.get(&key) != Some(&Active::Cloud(fingerprint)) {
            listener
                .route_cloud(client, id, guest)
                .map_err(|e| e.to_string())?;
            self.active.insert(key, Active::Cloud(fingerprint));
        }
        Ok(listener.browser_url().unwrap().into())
    }

    /// Disconnect cloud apps before switching credentials or selected account.
    pub fn suspend_cloud(&mut self) -> Result<()> {
        for row in &self.saved {
            if matches!(row.resource, Resource::Cloud { .. })
                && let Some(tunnel) = self.listeners.get_mut(&row.id)
            {
                self.active.remove(&row.id);
                tunnel.suspend().map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    /// Persist the hold before pausing a transfer source, including across restart.
    pub fn hold(&mut self, source: &Resource, transfer: &str) -> Result<()> {
        let old = self.saved.clone();
        let mut changed = false;
        for row in &mut self.saved {
            if &row.resource == source {
                if let Some(tunnel) = self.listeners.get_mut(&row.id) {
                    self.active.remove(&row.id);
                    tunnel.suspend().map_err(|e| e.to_string())?;
                }
                if row.hold.as_deref().is_some_and(|id| id != transfer) {
                    self.saved = old;
                    return Err("This app belongs to another unfinished transfer.".into());
                }
                row.hold = Some(transfer.into());
                changed = true;
            }
        }
        if changed && let Err(error) = self.save() {
            self.saved = old;
            return Err(error);
        }
        Ok(())
    }

    /// Release an abandoned transfer only after its source ownership has been
    /// verified. Idempotent after a lost reply; never release another transfer.
    /// Activation still requires a fresh running-machine/port check.
    pub fn release(&mut self, source: &Resource, transfer: &str) -> Result<()> {
        if self.saved.iter().any(|row| {
            &row.resource == source && row.hold.as_deref().is_some_and(|id| id != transfer)
        }) {
            return Err("This app belongs to another unfinished transfer.".into());
        }
        let old = self.saved.clone();
        let mut changed = false;
        for row in &mut self.saved {
            if &row.resource == source && row.hold.is_some() {
                row.hold = None;
                changed = true;
            }
        }
        if changed && let Err(error) = self.save() {
            self.saved = old;
            return Err(error);
        }
        Ok(())
    }

    /// The caller must verify completed transfer ownership before this step.
    /// Listeners stay suspended until the destination is separately activated.
    pub fn hand_off(
        &mut self,
        source: &Resource,
        destination: &Resource,
        transfer: &str,
    ) -> Result<()> {
        if self
            .saved
            .iter()
            .any(|row| &row.resource == source && row.hold.as_deref() != Some(transfer))
        {
            return Err("App routing does not match this transfer.".into());
        }
        if self.saved.iter().any(|row| {
            &row.resource == source
                && self
                    .saved
                    .iter()
                    .any(|other| &other.resource == destination && other.guest == row.guest)
        }) {
            return Err("The destination already owns an app address for this port; both saved addresses were kept.".into());
        }
        let old = self.saved.clone();
        let mut changed = false;
        for row in &mut self.saved {
            if &row.resource == source {
                row.resource = destination.clone();
                row.hold = None;
                changed = true;
            }
        }
        if changed && let Err(error) = self.save() {
            self.saved = old;
            return Err(error);
        }
        Ok(())
    }

    pub fn ports(&self, resource: &Resource) -> Vec<u16> {
        self.saved
            .iter()
            .filter(|row| &row.resource == resource)
            .map(|row| row.guest)
            .collect()
    }

    pub(crate) fn saved_apps(&self) -> Vec<SavedApp> {
        self.saved
            .iter()
            .map(|row| SavedApp {
                resource: row.resource.clone(),
                guest: row.guest,
                url: format!("http://smol-{}.localhost:{}/", row.id, row.port),
                held: row.hold.is_some(),
            })
            .collect()
    }

    pub(crate) fn suspend_app(&mut self, resource: &Resource, guest: u16) -> Result<()> {
        self.suspend_matching(|row, _| &row.resource == resource && row.guest == guest)
    }

    #[cfg(test)]
    pub(crate) fn bound_apps(&self) -> Vec<(Resource, u16)> {
        self.saved
            .iter()
            .filter(|row| self.listeners.contains_key(&row.id))
            .map(|row| (row.resource.clone(), row.guest))
            .collect()
    }

    fn suspend_matching(&mut self, matches: impl Fn(&Saved, &Active) -> bool) -> Result<()> {
        for row in &self.saved {
            if self
                .active
                .get(&row.id)
                .is_some_and(|active| matches(row, active))
            {
                self.active.remove(&row.id);
                if let Some(listener) = self.listeners.get_mut(&row.id) {
                    listener.suspend().map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::TcpListener,
        sync::atomic::{AtomicBool, Ordering},
        time::Duration,
    };

    pub(super) struct App {
        pub(super) port: u16,
        stop: Arc<AtomicBool>,
        worker: Option<std::thread::JoinHandle<()>>,
    }
    impl App {
        pub(super) fn start() -> Self {
            let server = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = server.local_addr().unwrap().port();
            server.set_nonblocking(true).unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = stop.clone();
            let worker = std::thread::spawn(move || {
                while !stopped.load(Ordering::SeqCst) {
                    match server.accept() {
                        Ok((mut stream, _)) => {
                            // Accepted sockets inherit nonblocking mode on Windows
                            // and macOS; the fixture reads a complete HTTP request.
                            stream.set_nonblocking(false).unwrap();
                            stream
                                .set_read_timeout(Some(Duration::from_secs(1)))
                                .unwrap();
                            let mut bytes = Vec::new();
                            while !bytes.ends_with(b"\r\n\r\n") && bytes.len() < 32768 {
                                let mut byte = [0];
                                if stream.read_exact(&mut byte).is_err() {
                                    break;
                                }
                                bytes.push(byte[0]);
                            }
                            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\napp");
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(2))
                        }
                        Err(e) => panic!("{e}"),
                    }
                }
            });
            Self {
                port,
                stop,
                worker: Some(worker),
            }
        }
    }
    impl Drop for App {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            self.worker.take().unwrap().join().unwrap();
        }
    }
    pub(super) fn fetch(url: &str) -> std::result::Result<String, reqwest::Error> {
        let parsed = reqwest::Url::parse(url).unwrap();
        reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .resolve(parsed.host_str().unwrap(), "127.0.0.1:0".parse().unwrap())
            .build()
            .unwrap()
            .get(url)
            .send()?
            .text()
    }
    fn local(name: &str, created_at: u64) -> Resource {
        Resource::Local {
            state_dir: None,
            name: name.into(),
            created_at,
        }
    }
    fn cloud() -> Resource {
        Resource::Cloud {
            endpoint: "https://cloud.example.invalid".into(),
            account: "owner".into(),
            id: "machine-owned".into(),
        }
    }

    #[test]
    fn saved_address_survives_restart_and_port_collision_without_fallback() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("apps.json");
        let app = App::start();
        let source = local("dev", 1);
        let mut registry = Registry::load(path.clone()).unwrap();
        let url = registry.local(&source, 3000, app.port, 42).unwrap();
        assert_eq!(fetch(&url).unwrap(), "app");
        assert_eq!(registry.local(&source, 3000, app.port, 42).unwrap(), url);
        let saved = fs::read(&path).unwrap();
        // Keep the old listener alive while loading the saved registry: closing
        // and rebinding here races unrelated ephemeral-port allocations in the
        // parallel test suite. The collision itself must already be held.
        let id = registry.saved[0].id.clone();
        let occupied = registry.listeners.remove(&id).unwrap();
        drop(registry);
        let mut registry = Registry::load(path.clone()).unwrap();
        assert!(
            registry
                .local(&source, 3000, app.port, 42)
                .unwrap_err()
                .contains("busy")
        );
        assert_eq!(fs::read(&path).unwrap(), saved);
        drop(occupied);
        // A concurrent PTY fork can retain the old socket until the child
        // reaches exec, even after Tunnel::drop has joined its worker. Retry
        // only this saved address, as the app's route maintenance does.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            match registry.local(&source, 3000, app.port, 42) {
                Ok(reopened) => {
                    assert_eq!(reopened, url);
                    break;
                }
                Err(error) => {
                    assert!(
                        error.contains("busy") && std::time::Instant::now() < deadline,
                        "{error}"
                    );
                    assert_eq!(fs::read(&path).unwrap(), saved);
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
        assert_eq!(fs::read(&path).unwrap(), saved);
        assert_eq!(fetch(&url).unwrap(), "app");
    }

    #[test]
    fn transfer_hold_survives_restart_and_handoff_preserves_the_browser_identity() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("apps.json");
        let app = App::start();
        let source = local("dev", 1);
        let mut registry = Registry::load(path.clone()).unwrap();
        let url = registry.local(&source, 3000, app.port, 42).unwrap();
        registry.hold(&source, "move-owned").unwrap();
        assert!(fetch(&url).is_err());
        drop(registry);
        let mut registry = Registry::load(path.clone()).unwrap();
        assert!(
            registry
                .local(&source, 3000, app.port, 42)
                .unwrap_err()
                .contains("paused")
        );
        assert!(registry.hand_off(&source, &cloud(), "move-wrong").is_err());
        registry.hand_off(&source, &cloud(), "move-owned").unwrap();
        let client = smol_cloud::blocking::Client::new(smol_cloud::Credentials::new(
            "https://cloud.example.invalid",
            "test-secret",
        ))
        .unwrap()
        .with_tenant("owner")
        .unwrap();
        assert_eq!(registry.cloud(&cloud(), 3000, &client).unwrap(), url);
        let wrong = client.clone().with_tenant("other-account").unwrap();
        assert!(registry.cloud(&cloud(), 3000, &wrong).is_err());
        assert!(fetch(&url).is_err());
        registry.hold(&cloud(), "return-owned").unwrap();
        let returned = local("dev-returned", 2);
        registry
            .hand_off(&cloud(), &returned, "return-owned")
            .unwrap();
        assert_eq!(registry.local(&returned, 3000, app.port, 43).unwrap(), url);
        assert_eq!(fetch(&url).unwrap(), "app");
        // Reusing the old local source never steals the returned app's name.
        let other = registry.local(&source, 3000, app.port, 42).unwrap();
        assert_ne!(other, url);
        drop(registry);
        Registry::load(path).unwrap();
    }

    #[test]
    fn local_lifecycle_disconnects_even_if_another_server_keeps_the_port_open() {
        let root = tempfile::tempdir().unwrap();
        let shared = Shared::default();
        let runtime = crate::runtime::Runtime {
            executable: "unused-cli".into(),
            state_dir: None,
        };
        let app = App::start();
        let url = shared
            .load(root.path().join("apps.json"))
            .unwrap()
            .local(&local("dev", 1), 3000, app.port, 42)
            .unwrap();
        assert_eq!(fetch(&url).unwrap(), "app");
        let rows = crate::model::parse_machines(serde_json::json!([{"name":"dev", "state":"running", "cpus":1,"memory_mib":512,"pid":43,"port_mappings":[{"host":app.port,"guest":3000,"protocol":"tcp"}]}]).to_string().as_bytes()).unwrap();
        shared.reconcile_local(&runtime, &rows).unwrap();
        assert!(fetch(&url).is_err());
        shared
            .load(root.path().join("apps.json"))
            .unwrap()
            .local(&local("dev", 1), 3000, app.port, 43)
            .unwrap();
        assert_eq!(fetch(&url).unwrap(), "app");
        shared.suspend_local(&runtime, "dev").unwrap();
        assert!(fetch(&url).is_err());
    }

    #[test]
    fn corrupt_storage_and_failed_saves_never_replace_saved_addresses() {
        let root = tempfile::tempdir().unwrap();
        let broken = root.path().join("broken.json");
        fs::write(&broken, b"not json").unwrap();
        assert!(Registry::load(broken.clone()).is_err());
        assert_eq!(fs::read(broken).unwrap(), b"not json");
        let path = root.path().join("unwritable/apps.json");
        let mut registry = Registry::load(path.clone()).unwrap();
        fs::write(path.parent().unwrap(), b"occupied").unwrap();
        let app = App::start();
        assert!(
            registry
                .local(&local("dev", 1), 3000, app.port, 42)
                .is_err()
        );
        assert!(registry.saved.is_empty());
        assert!(registry.listeners.is_empty());
        fs::remove_file(path.parent().unwrap()).unwrap();
        let url = registry
            .local(&local("dev", 1), 3000, app.port, 42)
            .unwrap();
        assert_eq!(fetch(&url).unwrap(), "app");
    }
}
