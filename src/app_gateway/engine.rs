//! Private container transport through Smol's existing Docker API socket.
//! A route pins both the full container ID and its observed running generation.
use super::proxy::Stream;
use http_body_util::{BodyExt, Empty, Limited};
use hyper::{Request, StatusCode, body::Bytes, header};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, de::DeserializeOwned};
use std::{io, path::PathBuf, time::Duration};

#[derive(Clone)]
pub struct Client {
    socket: PathBuf,
}
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Ports {
    pub id: String,
    pub started_at: String,
    pub ports: Vec<u16>,
    #[serde(default)]
    pub listener_notifications: bool,
}
pub(crate) fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Invalid container app identity",
    )
}
struct Driver(tokio::task::JoinHandle<()>);
impl Drop for Driver {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Owns the HTTP driver and a bounded partial NDJSON record. Dropping a
/// subscription closes the stream; it leaves no detached reconnect task.
pub(crate) struct Events {
    body: hyper::body::Incoming,
    _driver: Driver,
    pending: Bytes,
    line: Vec<u8>,
}
#[derive(Deserialize)]
pub(crate) struct Event {
    #[serde(rename = "Type")]
    kind: String,
    #[serde(rename = "Action")]
    action: String,
    #[serde(rename = "Actor")]
    actor: Actor,
}
#[derive(Deserialize)]
struct Actor {
    #[serde(rename = "ID")]
    id: String,
}
impl Event {
    pub(crate) fn images_changed(&self) -> bool {
        self.kind == "image"
            && matches!(
                self.action.as_str(),
                "create" | "tag" | "untag" | "delete" | "pull" | "load" | "import" | "commit"
            )
    }
    pub(crate) fn mounts_changed(&self) -> bool {
        self.kind == "container"
            && matches!(self.action.as_str(), "create" | "start" | "die" | "destroy")
    }
    pub fn listeners_changed(&self) -> bool {
        self.kind == "smol" && self.action == "app_ports"
    }
    pub fn container(&self) -> Option<&str> {
        (self.kind == "container" && valid_id(&self.actor.id)).then_some(&self.actor.id)
    }
    pub fn withdraw(&self) -> bool {
        matches!(
            self.action.as_str(),
            "start" | "die" | "destroy" | "stop" | "kill" | "pause" | "restart"
        )
    }
}
impl Events {
    pub async fn next(&mut self) -> io::Result<Event> {
        loop {
            if !self.pending.is_empty() {
                let newline = self.pending.iter().position(|b| *b == b'\n');
                let count = newline.map_or(self.pending.len(), |n| n + 1);
                if self.line.len() + count > 64 * 1024 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "App event exceeds limit",
                    ));
                }
                self.line.extend_from_slice(&self.pending.split_to(count));
                if newline.is_some() {
                    let event = serde_json::from_slice(&self.line).map_err(|_| {
                        io::Error::new(io::ErrorKind::InvalidData, "Invalid app lifecycle event")
                    });
                    self.line.clear();
                    return event;
                }
            }
            let frame = self
                .body
                .frame()
                .await
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Local engine event stream closed",
                    )
                })?
                .map_err(io::Error::other)?;
            if let Ok(data) = frame.into_data() {
                self.pending = data;
            }
        }
    }
}

impl Client {
    /// The caller obtains this path from Studio's verified local Smol context.
    pub fn new(socket: PathBuf) -> io::Result<Self> {
        if !socket.is_absolute() {
            return Err(invalid());
        }
        Ok(Self { socket })
    }
    pub fn socket(&self) -> &std::path::Path {
        &self.socket
    }
    /// Subscribe before taking the first inventory snapshot. Reconnects take
    /// a fresh snapshot instead of relying on retained event history.
    pub(crate) async fn events(&self) -> io::Result<Events> {
        self.subscribe("/events?smol_apps=true&filters=%7B%22type%22%3A%5B%22container%22%5D%7D")
            .await
    }
    pub(crate) async fn workspace_events(&self) -> io::Result<Events> {
        self.subscribe("/events?filters=%7B%22type%22%3A%5B%22container%22%2C%22image%22%5D%7D")
            .await
    }
    async fn subscribe(&self, uri: &str) -> io::Result<Events> {
        tokio::time::timeout(Duration::from_secs(6), async {
            let request = Request::builder()
                .uri(uri)
                .header(header::HOST, "smol.local")
                .body(Empty::new())
                .map_err(io::Error::other)?;
            let (response, driver) = self.request(request).await?;
            check_status(response.status(), StatusCode::OK)?;
            Ok(Events {
                body: response.into_body(),
                _driver: driver,
                pending: Bytes::new(),
                line: Vec::new(),
            })
        })
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "Local engine event subscription timed out",
            )
        })?
    }
    /// Only app-relevant fields are retained; inspect (and its environment
    /// variables, mounts and command) is not needed for service discovery.
    pub async fn containers(&self) -> io::Result<Vec<super::discovery::Container>> {
        let records: Vec<super::discovery::Record> = self
            .json("/containers/json?all=false", 4 * 1024 * 1024)
            .await?;
        super::discovery::inventory(records)
    }
    pub(crate) async fn json<T: DeserializeOwned>(&self, uri: &str, limit: usize) -> io::Result<T> {
        tokio::time::timeout(Duration::from_secs(6), async {
            let request = Request::builder()
                .uri(uri)
                .header(header::HOST, "smol.local")
                .body(Empty::new())
                .map_err(io::Error::other)?;
            let (response, _driver) = self.request(request).await?;
            check_status(response.status(), StatusCode::OK)?;
            let bytes = Limited::new(response.into_body(), limit)
                .collect()
                .await
                .map_err(io::Error::other)?
                .to_bytes();
            serde_json::from_slice(&bytes)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid app inventory"))
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "App discovery timed out"))?
    }
    async fn request(
        &self,
        request: Request<Empty<Bytes>>,
    ) -> io::Result<(hyper::Response<hyper::body::Incoming>, Driver)> {
        let stream = tokio::net::UnixStream::connect(&self.socket).await?;
        let (mut sender, connection) = hyper::client::conn::http1::Builder::new()
            .max_buf_size(64 * 1024)
            .handshake(TokioIo::new(stream))
            .await
            .map_err(io::Error::other)?;
        let driver = Driver(tokio::spawn(async move {
            let _ = connection.with_upgrades().await;
        }));
        let response = sender
            .send_request(request)
            .await
            .map_err(io::Error::other)?;
        Ok((response, driver))
    }
    pub async fn ports(&self, id: &str) -> io::Result<Ports> {
        if !valid_id(id) {
            return Err(invalid());
        }
        tokio::time::timeout(Duration::from_secs(6), async {
            let request = Request::builder()
                .uri(format!("/containers/{id}/smol/ports"))
                .header(header::HOST, "smol.local")
                .body(Empty::new())
                .map_err(io::Error::other)?;
            let (response, _driver) = self.request(request).await?;
            check_status(response.status(), StatusCode::OK)?;
            let bytes = Limited::new(response.into_body(), 64 * 1024)
                .collect()
                .await
                .map_err(io::Error::other)?
                .to_bytes();
            let ports: Ports = serde_json::from_slice(&bytes).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "Invalid app port inventory")
            })?;
            if ports.id != id
                || ports.started_at.is_empty()
                || ports.started_at.len() > 64
                || ports.ports.len() > 4096
                || ports.ports.contains(&0)
                || ports.ports.windows(2).any(|w| w[0] >= w[1])
            {
                return Err(invalid());
            }
            Ok(ports)
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "App discovery timed out"))?
    }
    pub(crate) async fn connect(
        &self,
        id: &str,
        started_at: &str,
        port: u16,
    ) -> io::Result<Box<dyn Stream>> {
        if !valid_id(id) || started_at.is_empty() || started_at.len() > 64 || port == 0 {
            return Err(invalid());
        }
        tokio::time::timeout(Duration::from_secs(6), async {
            let mut url = reqwest::Url::parse("http://smol.local/").expect("static URL");
            url.set_path(&format!("/containers/{id}/smol/ports/{port}/connect"));
            url.query_pairs_mut().append_pair("started_at", started_at);
            let uri = format!("{}?{}", url.path(), url.query().unwrap());
            let request = Request::builder()
                .method("POST")
                .uri(uri)
                .header(header::HOST, "smol.local")
                .header(header::CONNECTION, "upgrade")
                .header(header::UPGRADE, "tcp")
                .body(Empty::new())
                .map_err(io::Error::other)?;
            let (mut response, _driver) = self.request(request).await?;
            check_status(response.status(), StatusCode::SWITCHING_PROTOCOLS)?;
            let has_upgrade = response
                .headers()
                .get_all(header::CONNECTION)
                .iter()
                .filter_map(|h| h.to_str().ok())
                .flat_map(|h| h.split(','))
                .any(|h| h.trim().eq_ignore_ascii_case("upgrade"));
            if !has_upgrade
                || response
                    .headers()
                    .get(header::UPGRADE)
                    .and_then(|h| h.to_str().ok())
                    != Some("tcp")
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Invalid app connection upgrade",
                ));
            }
            let stream = hyper::upgrade::on(&mut response)
                .await
                .map_err(io::Error::other)?;
            Ok(Box::new(TokioIo::new(stream)) as Box<dyn Stream>)
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "App connection timed out"))?
    }
}
fn check_status(status: StatusCode, expected: StatusCode) -> io::Result<()> {
    if status == expected {
        return Ok(());
    }
    let (kind, message) = match status {
        StatusCode::NOT_IMPLEMENTED | StatusCode::NOT_FOUND => (
            io::ErrorKind::Unsupported,
            "Update the local runtime and restart this container for private app access",
        ),
        StatusCode::CONFLICT => (
            io::ErrorKind::NotConnected,
            "The container stopped or restarted; refresh its app address",
        ),
        _ => (
            io::ErrorKind::ConnectionRefused,
            "The engine could not open this container app",
        ),
    };
    Err(io::Error::new(kind, message))
}
