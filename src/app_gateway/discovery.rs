//! On-demand container/Compose web discovery over the verified Smol socket.
//! Callers trigger refreshes from lifecycle events; this module has no timer,
//! background process, Docker CLI invocation, or published-port dependency.
use super::{
    AppName, DOMAIN,
    certificates::{Issued, Signer},
    engine::{Client, valid_id},
    routes::{Registration, Routes, Target},
};
use http_body_util::Empty;
use hyper::{Request, body::Bytes, header};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io,
    time::Duration,
};
use tokio::task::JoinSet;

#[derive(Deserialize)]
pub(super) struct Record {
    #[serde(rename = "Id")]
    id: String,
    #[serde(rename = "Names")]
    names: Vec<String>,
    #[serde(rename = "State")]
    state: String,
    #[serde(rename = "Labels", default)]
    labels: Option<Labels>,
}
#[derive(Default, Deserialize)]
struct Labels {
    #[serde(rename = "com.docker.compose.project", default)]
    project: String,
    #[serde(rename = "com.docker.compose.service", default)]
    service: String,
    #[serde(rename = "com.docker.compose.oneoff", default)]
    one_off: String,
    #[serde(rename = "dev.smol.app.port", default)]
    port: Option<String>,
}
#[derive(Clone, Debug)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub project: Option<String>,
    pub service: Option<String>,
    /// A service may select its HTTP port with dev.smol.app.port.
    pub port: Option<u16>,
    pub problem: Option<String>,
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
pub(super) fn inventory(records: Vec<Record>) -> io::Result<Vec<Container>> {
    if records.len() > 512 {
        return Err(invalid("Too many containers for app discovery"));
    }
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    let mut containers = Vec::new();
    for record in records {
        if !valid_id(&record.id) || !ids.insert(record.id.clone()) {
            return Err(invalid("Invalid or duplicate container identity"));
        }
        if record.state != "running" {
            continue;
        }
        let name = record
            .names
            .first()
            .map(|n| n.strip_prefix('/').unwrap_or(n))
            .filter(|n| {
                !n.is_empty()
                    && n.len() <= 255
                    && !n.contains('/')
                    && !n.chars().any(char::is_control)
            })
            .ok_or_else(|| invalid("Invalid container name"))?
            .to_owned();
        if !names.insert(name.clone()) {
            return Err(invalid("Duplicate container name"));
        }
        let labels = record.labels.unwrap_or_default();
        let port = labels
            .port
            .map(|p| {
                p.parse::<u16>()
                    .ok()
                    .filter(|p| *p != 0)
                    .ok_or_else(|| invalid("dev.smol.app.port must be a TCP port from 1 to 65535"))
            })
            .transpose();
        let problem = port.as_ref().err().map(ToString::to_string);
        let port = port.unwrap_or(None);
        let compose = !labels.one_off.eq_ignore_ascii_case("true")
            && !labels.project.is_empty()
            && !labels.service.is_empty()
            && labels.project.len() <= 255
            && labels.service.len() <= 255;
        containers.push(Container {
            id: record.id,
            name,
            project: compose.then_some(labels.project),
            service: compose.then_some(labels.service),
            port,
            problem,
        });
    }
    containers.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(containers)
}

/// Preserve readable DNS-safe names. Altered names carry a stable digest so
/// uppercase, underscores, Unicode and truncation cannot silently alias.
fn label(value: &str) -> String {
    let normalized: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let normalized = normalized.trim_matches('-');
    if normalized == value && !normalized.is_empty() && normalized.len() <= 63 {
        return normalized.into();
    }
    let digest = format!("{:x}", Sha256::digest(value.as_bytes()));
    let stem = &normalized[..normalized.len().min(46)];
    format!(
        "{}-{}",
        if stem.is_empty() { "app" } else { stem },
        &digest[..16]
    )
}
pub fn container_address(name: &str) -> AppName {
    AppName::parse(&format!("{}.{}", label(name), DOMAIN)).expect("normalized container address")
}
fn app_name(value: String) -> io::Result<AppName> {
    AppName::parse(&value).map_err(io::Error::other)
}

#[derive(Clone, Debug)]
pub struct App {
    pub name: AppName,
    pub container: String,
    pub started_at: String,
    pub port: u16,
}
impl App {
    pub fn url(&self) -> String {
        format!("https://{}/", self.name.as_str())
    }
}
#[derive(Clone, Default, Debug)]
pub struct Snapshot {
    pub apps: Vec<App>,
    /// Keyed by immutable ID; present these beside the affected workload.
    pub unavailable: BTreeMap<String, String>,
}
impl Snapshot {
    /// Both consumers must use the inspected container generation, never a
    /// reusable name or an address left over from a previous process.
    pub fn container_apps<'a>(
        &'a self,
        details: &'a crate::container_details::ContainerDetails,
    ) -> impl Iterator<Item = &'a App> {
        self.apps.iter().filter(move |app| {
            details.state == "running"
                && !details.started_at.is_empty()
                && app.container == details.id
                && app.started_at == details.started_at
        })
    }
}
struct WebContainer {
    container: Container,
    started_at: String,
    ports: Vec<u16>,
}
fn port_order(port: u16) -> (usize, u16) {
    let preferred = [80, 8080, 3000, 8000, 5173, 5000, 8081, 8888];
    (
        preferred
            .iter()
            .position(|p| *p == port)
            .unwrap_or(preferred.len()),
        port,
    )
}

/// A valid HTTP response is sufficient, including authentication, redirect and
/// error responses. HEAD never follows a redirect or consumes a response body.
async fn is_http(client: &Client, id: &str, generation: &str, port: u16, name: &str) -> bool {
    tokio::time::timeout(Duration::from_secs(2), async {
        let stream = client.connect(id, generation, port).await?;
        let (mut sender, connection) = hyper::client::conn::http1::Builder::new()
            .max_buf_size(16 * 1024)
            .handshake(TokioIo::new(stream))
            .await
            .map_err(io::Error::other)?;
        let request = Request::builder()
            .method("HEAD")
            .uri("/")
            .header(header::HOST, name)
            .header(header::CONNECTION, "close")
            .header(header::USER_AGENT, "Smol-Studio-App-Discovery")
            .body(Empty::<Bytes>::new())
            .map_err(io::Error::other)?;
        // Drive exactly this request without spawning a task which could
        // survive its timeout or cancellation.
        tokio::pin!(connection);
        let response = sender.send_request(request);
        tokio::pin!(response);
        let result = tokio::select! {
            result = &mut response => result,
            // Connection: close may complete the driver in the same poll
            // that delivers the response. Still consume that response.
            _ = &mut connection => response.await,
        };
        result.map(|_| ()).map_err(io::Error::other)
    })
    .await
    .is_ok_and(|r| r.is_ok())
}
async fn web_container(client: Client, container: Container) -> io::Result<WebContainer> {
    if let Some(problem) = &container.problem {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, problem.clone()));
    }
    let inventory = client.ports(&container.id).await?;
    if !inventory.listener_notifications {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Restart this container with the updated runtime to enable automatic app addresses",
        ));
    }
    let mut ports = inventory.ports;
    if let Some(port) = container.port {
        if !ports.contains(&port) {
            return Err(invalid("The selected app port is not listening"));
        }
        ports = vec![port];
    }
    ports.sort_by_key(|p| port_order(*p));
    let host = format!("{}.{}", label(&container.name), DOMAIN);
    let mut confirmed = Vec::new();
    // Four container scans run concurrently, with one probe per container.
    // This stays below the guest's app stream budget even for shared VMs.
    for port in ports {
        if is_http(&client, &container.id, &inventory.started_at, port, &host).await {
            confirmed.push(port);
        }
    }
    if container.port.is_some() && confirmed.is_empty() {
        return Err(invalid("The selected app port did not answer HTTP"));
    }
    Ok(WebContainer {
        container,
        started_at: inventory.started_at,
        ports: confirmed,
    })
}

/// Resolve real listeners, not image EXPOSE declarations or host bindings.
/// At most four scans are live and each container has a finite discovery budget.
/// Cancellation drops the JoinSet and closes all its probes.
pub async fn discover(client: &Client) -> io::Result<Snapshot> {
    tokio::time::timeout(Duration::from_secs(60), discover_snapshot(client))
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "App inventory timed out; refresh to retry",
            )
        })?
}
async fn discover_snapshot(client: &Client) -> io::Result<Snapshot> {
    let containers = client.containers().await?;
    let mut pending = containers.into_iter();
    let mut tasks = JoinSet::new();
    let mut snapshot = Snapshot::default();
    let mut web = Vec::new();
    loop {
        while tasks.len() < 4 {
            let Some(container) = pending.next() else {
                break;
            };
            let client = client.clone();
            tasks.spawn(async move {
                let id = container.id.clone();
                let result =
                    tokio::time::timeout(Duration::from_secs(20), web_container(client, container))
                        .await
                        .unwrap_or_else(|_| {
                            Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                "App discovery timed out; refresh to retry",
                            ))
                        });
                (id, result)
            });
        }
        let Some(result) = tasks.join_next().await else {
            break;
        };
        let (id, result) = result.map_err(io::Error::other)?;
        match result {
            Ok(container) => web.push(container),
            Err(error) => {
                snapshot.unavailable.insert(id, error.to_string());
            }
        }
    }
    plan(web, &mut snapshot)?;
    Ok(snapshot)
}
fn plan(mut containers: Vec<WebContainer>, snapshot: &mut Snapshot) -> io::Result<()> {
    containers.sort_by(|a, b| a.container.id.cmp(&b.container.id));
    let mut candidates: BTreeMap<String, Vec<App>> = BTreeMap::new();
    // A service alias selects a deterministic healthy replica; each replica
    // keeps its own address. A later snapshot can select a surviving replica.
    let mut services = HashSet::new();
    for web in containers {
        let Some(&primary) = web.ports.first() else {
            continue;
        };
        let c = &web.container;
        let base = format!("{}.{}", label(&c.name), DOMAIN);
        let mut add = |name: String, port| -> io::Result<()> {
            candidates.entry(name.clone()).or_default().push(App {
                name: app_name(name)?,
                container: c.id.clone(),
                started_at: web.started_at.clone(),
                port,
            });
            Ok(())
        };
        add(base.clone(), primary)?;
        for &port in &web.ports {
            add(format!("p{port}.{base}"), port)?;
        }
        if let (Some(project), Some(service)) = (&c.project, &c.service) {
            let name = format!("{}.{}.{}", label(service), label(project), DOMAIN);
            if services.insert((project.clone(), service.clone())) {
                add(name.clone(), primary)?;
                for &port in &web.ports {
                    add(format!("p{port}.{name}"), port)?;
                }
            }
        }
    }
    for (name, apps) in candidates {
        if apps.len() != 1 {
            for app in apps {
                snapshot.unavailable.insert(
                    app.container,
                    format!("App address {name} conflicts with another workload"),
                );
            }
        } else {
            snapshot.apps.extend(apps);
        }
    }
    if snapshot.apps.len() > 512 {
        return Err(invalid("Too many local app addresses"));
    }
    Ok(())
}

/// Retain leaf certificates across refreshes, so unchanged workloads keep
/// their open streams and discovering an app never signs on a TLS request.
pub struct Catalog {
    signer: Signer,
    routes: Routes,
    certificates: HashMap<AppName, Issued>,
}
impl Drop for Catalog {
    fn drop(&mut self) {
        self.routes.clear();
    }
}
impl Catalog {
    pub fn new(signer: Signer, routes: Routes) -> Self {
        Self {
            signer,
            routes,
            certificates: HashMap::new(),
        }
    }
    pub async fn refresh(&mut self, client: &Client) -> io::Result<Snapshot> {
        let result = match discover(client).await {
            Ok(mut snapshot) => match self.prepare(&mut snapshot).await {
                Ok(certificates) => self
                    .publish(client, &snapshot, certificates)
                    .map(|()| snapshot),
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        };
        if result.is_err() {
            self.routes.clear();
        }
        result
    }
    pub fn clear(&mut self) {
        self.routes.clear();
        // A transport reconnect revokes destinations, not valid certificates.
        // Keep the bounded leaf cache so it cannot reopen credential prompts;
        // the next fresh inventory still controls every published route.
    }
    /// Prepare certificates without changing routes or the retained cache.
    /// Dropping this future discards its result even if a credential call is
    /// still blocked on the OS worker. Only publish may commit a snapshot.
    pub(super) async fn prepare(
        &self,
        snapshot: &mut Snapshot,
    ) -> io::Result<HashMap<AppName, Issued>> {
        let renewal = time::OffsetDateTime::now_utc().unix_timestamp() + 86400;
        let mut certificates = HashMap::new();
        let mut missing = Vec::new();
        for app in &snapshot.apps {
            match self
                .certificates
                .get(&app.name)
                .filter(|c| c.expires_unix > renewal)
            {
                Some(certificate) => {
                    certificates.insert(app.name.clone(), certificate.clone());
                }
                None => missing.push(app.name.clone()),
            }
        }
        match self.signer.issue(missing).await {
            Ok(issued) => certificates.extend(issued),
            Err(error) => {
                // A locked store must not disconnect healthy apps whose leaf
                // certificates remain valid. Omit only addresses we cannot sign.
                snapshot.apps.retain(|app| {
                    let ready = certificates.contains_key(&app.name);
                    if !ready {
                        snapshot
                            .unavailable
                            .entry(app.container.clone())
                            .or_insert_with(|| error.to_string());
                    }
                    ready
                });
            }
        }
        Ok(certificates)
    }

    pub(super) fn publish(
        &mut self,
        client: &Client,
        snapshot: &Snapshot,
        certificates: HashMap<AppName, Issued>,
    ) -> io::Result<()> {
        let mut registrations = Vec::new();
        for app in &snapshot.apps {
            let certificate = certificates
                .get(&app.name)
                .ok_or_else(|| invalid("App certificate missing"))?
                .clone();
            registrations.push(Registration {
                name: app.name.clone(),
                owner: format!("{}:{}", app.container, app.started_at),
                target: Target::Container {
                    socket: client.socket().to_owned(),
                    id: app.container.clone(),
                    started_at: app.started_at.clone(),
                    port: app.port,
                },
                certificate,
            });
        }
        self.routes.replace(registrations)?;
        self.certificates = certificates;
        Ok(())
    }

    pub(super) fn renewal_after(&self) -> Option<Duration> {
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        self.certificates
            .values()
            .map(|c| Duration::from_secs((c.expires_unix - now - 86400).max(1) as u64))
            .min()
    }
}

#[cfg(test)]
mod tests;
