//! Verified machine destinations with immediate, owner-controlled revocation.
//! A bounded latest-value feed carries identities without polling or credentials.
use super::AppName;
use crate::app_routes::Resource;
use std::{
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};
use tokio::sync::watch;

#[cfg(unix)]
mod session;
#[cfg(unix)]
pub use session::Session;
#[cfg(unix)]
pub(super) use session::create;

#[derive(Debug)]
pub struct Destination {
    target: smolmachines::TunnelTarget,
    revoked: watch::Receiver<bool>,
}

/// The registry owns this lease; snapshots and clients cannot extend access.
pub struct Lease(watch::Sender<bool>);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.send_replace(true);
    }
}
impl Destination {
    pub fn new(target: smolmachines::TunnelTarget) -> (Arc<Self>, Lease) {
        let (sender, revoked) = watch::channel(false);
        (Arc::new(Self { target, revoked }), Lease(sender))
    }
    pub fn live(&self) -> bool {
        !*self.revoked.borrow() && self.revoked.has_changed().is_ok()
    }
    pub fn disconnected(&self) -> impl Future<Output = ()> + Send + 'static {
        super::routes::cancelled(self.revoked.clone())
    }
    pub async fn connect(&self) -> std::io::Result<smolmachines::TunnelStream> {
        tokio::select! {
            biased;
            _ = self.disconnected() => Err(std::io::ErrorKind::PermissionDenied.into()),
            stream = self.target.connect() => stream.map_err(std::io::Error::other),
        }
    }
}

#[derive(Clone, Debug)]
pub struct App {
    pub name: AppName,
    pub resource: Resource,
    pub guest: u16,
    pub destination: Arc<Destination>,
    pub legacy_url: String,
}
impl App {
    pub fn url(&self) -> String {
        format!("https://{}/", self.name.as_str())
    }
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub apps: Vec<App>,
    pub problem: Option<String>,
}
#[derive(Default)]
struct Publication {
    running: bool,
    state: State,
}
#[derive(Clone)]
pub struct Feed {
    incoming: watch::Sender<Vec<App>>,
    published: Arc<(Mutex<Publication>, Condvar)>,
}
impl Default for Feed {
    fn default() -> Self {
        Self {
            incoming: watch::channel(Vec::new()).0,
            published: Arc::default(),
        }
    }
}
impl Feed {
    pub fn subscribe(&self) -> watch::Receiver<Vec<App>> {
        self.incoming.subscribe()
    }
    pub(crate) fn publish(&self, apps: Vec<App>) {
        let changed = self.incoming.send_if_modified(|previous| {
            if previous.len() == apps.len()
                && previous.iter().zip(&apps).all(|(a, b)| {
                    a.name == b.name
                        && a.resource == b.resource
                        && a.guest == b.guest
                        && a.legacy_url == b.legacy_url
                        && Arc::ptr_eq(&a.destination, &b.destination)
                })
            {
                return false;
            }
            *previous = apps;
            true
        });
        if changed {
            let _guard = self.published.0.lock().unwrap();
            self.published.1.notify_all();
        }
    }
    #[cfg(unix)]
    fn publish_ready(&self, state: State, running: bool) {
        *self.published.0.lock().unwrap() = Publication { state, running };
        self.published.1.notify_all();
    }
    /// Read-only: a UI or agent sees only a published, still-owned HTTPS route.
    pub fn ready_url(&self, legacy_url: &str) -> Option<String> {
        ready_url(&self.published.0.lock().unwrap().state, legacy_url)
    }
    /// Called on the existing app worker after registration, never on the UI
    /// thread. One bounded wait allows initial signing without returning a
    /// not-yet-working HTTPS link. Existing bookmarks remain a valid fallback.
    pub(crate) fn wait_url(&self, legacy_url: &str, timeout: Duration) -> String {
        let publication = self.published.0.lock().unwrap();
        let (publication, _) = self
            .published
            .1
            .wait_timeout_while(publication, timeout, |publication| {
                publication.running
                    && publication.state.problem.is_none()
                    && ready_url(&publication.state, legacy_url).is_none()
                    && self
                        .incoming
                        .borrow()
                        .iter()
                        .any(|app| app.legacy_url == legacy_url && app.destination.live())
            })
            .unwrap();
        ready_url(&publication.state, legacy_url).unwrap_or_else(|| legacy_url.into())
    }
}
fn ready_url(state: &State, legacy_url: &str) -> Option<String> {
    state
        .apps
        .iter()
        .find(|app| app.legacy_url == legacy_url && app.destination.live())
        .map(App::url)
}

pub(crate) fn address(resource: &Resource, guest: u16, id: &str) -> AppName {
    let label = match resource {
        Resource::Local { name, .. } => name,
        Resource::Cloud { id, .. } => id,
    };
    let stem: String = label
        .chars()
        .take(40)
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim_matches('-');
    let stem = if stem.is_empty() { "app" } else { stem };
    AppName::parse(&format!("{stem}-{guest}.{id}.env.{}", super::DOMAIN))
        .expect("normalized name and verified saved app identity")
}
