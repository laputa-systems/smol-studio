//! A route belongs to a specific running workload, not merely its display name.
//! Replacing or withdrawing it also revokes already connected clients.
use super::{AppName, certificates::Issued};
use rustls::{ServerConfig, sign::CertifiedKey};
use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    sync::{Arc, RwLock},
};
use tokio::sync::watch;

#[derive(Clone, Debug)]
pub enum Target {
    /// Only already verified local engine endpoints may be registered.
    Loopback(SocketAddr),
    /// The SDK owns local/cloud transport; the gateway retains HTTP identity
    /// and serves every workload on its existing async runtime.
    Machine(Arc<super::machines::Destination>),
    #[cfg(unix)]
    Container {
        socket: std::path::PathBuf,
        id: String,
        started_at: String,
        port: u16,
    },
}

impl PartialEq for Target {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Loopback(a), Self::Loopback(b)) => a == b,
            (Self::Machine(a), Self::Machine(b)) => Arc::ptr_eq(a, b),
            #[cfg(unix)]
            (
                Self::Container {
                    socket: a,
                    id: ai,
                    started_at: ag,
                    port: ap,
                },
                Self::Container {
                    socket: b,
                    id: bi,
                    started_at: bg,
                    port: bp,
                },
            ) => a == b && ai == bi && ag == bg && ap == bp,
            _ => false,
        }
    }
}
impl Eq for Target {}

pub struct Registration {
    pub name: AppName,
    /// Include the immutable container/machine ID and its running generation.
    pub owner: String,
    pub target: Target,
    pub certificate: Issued,
}

pub(crate) struct Route {
    pub name: AppName,
    owner: String,
    pub target: Target,
    pub tls: Arc<ServerConfig>,
    expires_unix: i64,
    revoked: watch::Sender<bool>,
}
impl Route {
    pub fn cancellation(&self) -> watch::Receiver<bool> {
        self.revoked.subscribe()
    }
    pub fn disconnected(&self) -> impl Future<Output = ()> + Send + 'static {
        let revoked = self.cancellation();
        let machine = match &self.target {
            Target::Machine(destination) => Some(destination.disconnected()),
            _ => None,
        };
        async move {
            match machine {
                Some(machine) => tokio::select! {
                    _ = cancelled(revoked) => {},
                    _ = machine => {},
                },
                None => cancelled(revoked).await,
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Source {
    #[default]
    Containers,
    Machines,
}

type Registry = HashMap<(Source, AppName), Arc<Route>>;

#[derive(Default, Clone)]
pub struct Routes {
    registry: Arc<RwLock<Registry>>,
    source: Source,
}

#[derive(Debug)]
struct Fixed(Arc<CertifiedKey>);
impl rustls::server::ResolvesServerCert for Fixed {
    fn resolve(&self, _: rustls::server::ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }
}

impl Routes {
    /// Machine routing shares the same listeners, but its lifecycle is
    /// independent of container discovery and the selected Docker endpoint.
    pub fn machines(&self) -> Self {
        Self {
            registry: self.registry.clone(),
            source: Source::Machines,
        }
    }

    /// Publish a complete verified snapshot atomically. Errors preserve the old
    /// snapshot; a failed inventory must explicitly call `clear` instead.
    pub fn replace(&self, registrations: Vec<Registration>) -> io::Result<()> {
        if registrations.len() > 512 {
            return Err(invalid());
        }
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        let mut next = HashMap::new();
        for registration in registrations {
            let Registration {
                name,
                owner,
                target,
                certificate,
            } = registration;
            let valid_target = match &target {
                Target::Loopback(addr) => addr.ip().is_loopback() && addr.port() != 0,
                Target::Machine(destination) => destination.live(),
                #[cfg(unix)]
                Target::Container {
                    socket,
                    id,
                    started_at,
                    port,
                } => {
                    socket.is_absolute()
                        && super::engine::valid_id(id)
                        && !started_at.is_empty()
                        && started_at.len() <= 64
                        && *port != 0
                }
            };
            if !valid_target
                || owner.is_empty()
                || certificate.expires_unix <= now
                || next.contains_key(&name)
            {
                return Err(invalid());
            }
            let mut tls = ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .map_err(|_| invalid())?
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(Fixed(certificate.key)));
            tls.alpn_protocols = vec![b"http/1.1".to_vec()];
            // Do not cache resumptions across workload replacement.
            tls.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
            let (revoked, _) = watch::channel(false);
            next.insert(
                name.clone(),
                Arc::new(Route {
                    name,
                    owner,
                    target,
                    tls: Arc::new(tls),
                    expires_unix: certificate.expires_unix,
                    revoked,
                }),
            );
        }
        let mut current = self.registry.write().map_err(|_| invalid())?;
        // Reject the entire update before revoking any live connections. A
        // source cannot replace an address already owned by another source.
        if current
            .keys()
            .any(|(source, name)| *source != self.source && next.contains_key(name))
            || current
                .keys()
                .filter(|(source, _)| *source != self.source)
                .count()
                + next.len()
                > 512
        {
            return Err(invalid());
        }
        for ((source, name), old) in current.iter() {
            if *source != self.source {
                continue;
            }
            if let Some(new) = next.get_mut(name)
                && old.owner == new.owner
                && old.target == new.target
                && old.expires_unix == new.expires_unix
            {
                *new = old.clone();
            } else {
                old.revoked.send_replace(true);
            }
        }
        current.retain(|(source, _), _| *source != self.source);
        current.extend(
            next.into_iter()
                .map(|(name, route)| ((self.source, name), route)),
        );
        Ok(())
    }
    pub fn clear(&self) {
        if let Ok(mut current) = self.registry.write() {
            current.retain(|(source, _), route| {
                if *source == self.source {
                    route.revoked.send_replace(true);
                    false
                } else {
                    true
                }
            });
        }
    }
    #[cfg(unix)]
    pub(super) fn withdraw_container(&self, id: &str) {
        if let Ok(mut current) = self.registry.write() {
            current.retain(|(source, _), route| {
                let remove = *source == self.source
                    && matches!(&route.target, Target::Container { id: owner, .. } if owner == id);
                if remove {
                    route.revoked.send_replace(true);
                }
                !remove
            });
        }
    }
    pub(crate) fn get(&self, name: &AppName) -> Option<Arc<Route>> {
        let current = self.registry.read().ok()?;
        let route = current
            .get(&(Source::Containers, name.clone()))
            .or_else(|| current.get(&(Source::Machines, name.clone())))?
            .clone();
        (route.expires_unix > time::OffsetDateTime::now_utc().unix_timestamp()
            && !matches!(&route.target, Target::Machine(destination) if !destination.live()))
        .then_some(route)
    }
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "Invalid local app route")
}

pub(crate) async fn cancelled(mut signal: watch::Receiver<bool>) {
    loop {
        if *signal.borrow_and_update() {
            return;
        }
        if signal.changed().await.is_err() {
            return;
        }
    }
}
