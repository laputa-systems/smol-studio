use super::Operation;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

const MAX_FRAME: u64 = 4 * 1024 * 1024;
const CALL_TIMEOUT: Duration = Duration::from_secs(900);
fn timeout(operation: &Operation) -> Duration {
    if matches!(
        operation,
        Operation::Kubernetes(super::Kubernetes::Selected {
            action: super::kubernetes::Action::ImportImage,
            ..
        })
    ) {
        // Export and import each permit 30 minutes, plus bounded inventory checks.
        Duration::from_secs(3900)
    } else {
        CALL_TIMEOUT
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    version: u32,
    port: u16,
    token: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    token: String,
    name: String,
    arguments: Value,
}

pub struct Request {
    pub operation: Operation,
    response: mpsc::SyncSender<Result<Value, String>>,
}
impl Request {
    pub fn complete(self, result: Result<Value, String>) {
        let _ = self.response.send(result);
    }
}

/// Exists only for the lifetime of the desktop; idle accept blocks in the OS.
/// The external MCP process is a stdio bridge and never opens an account session.
pub struct Bridge {
    pub requests: mpsc::Receiver<Request>,
    stop: Arc<AtomicBool>,
    address: SocketAddr,
    path: PathBuf,
    token: String,
    thread: Option<thread::JoinHandle<()>>,
}

fn endpoint_path() -> Result<PathBuf, String> {
    Ok(crate::preferences::directory()?.join("agent-session.json"))
}

impl Bridge {
    pub fn start(wake: impl Fn() + Send + 'static) -> Result<Self, String> {
        Self::at(endpoint_path()?, wake)
    }

    fn at(path: PathBuf, wake: impl Fn() + Send + 'static) -> Result<Self, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| e.to_string())?;
        let address = listener.local_addr().map_err(|e| e.to_string())?;
        let mut entropy = [0u8; 32];
        getrandom::fill(&mut entropy).map_err(|e| e.to_string())?;
        let token: String = entropy.iter().map(|b| format!("{b:02x}")).collect();
        let endpoint = Endpoint {
            version: 1,
            port: address.port(),
            token: token.clone(),
        };
        let directory = path
            .parent()
            .ok_or("Cannot locate agent connection directory.")?;
        fs::create_dir_all(directory).map_err(|e| e.to_string())?;
        let mut file = tempfile::NamedTempFile::new_in(directory).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.as_file()
                .set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
        serde_json::to_writer(&mut file, &endpoint).map_err(|e| e.to_string())?;
        file.as_file().sync_all().map_err(|e| e.to_string())?;
        file.persist(&path).map_err(|e| e.to_string())?;
        let (sender, requests) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = thread::spawn(move || {
            for incoming in listener.incoming() {
                if stopped.load(Ordering::Acquire) {
                    break;
                }
                let Ok(mut stream) = incoming else { break };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let result = (|| {
                    let frame = read_frame(&mut BufReader::new(&mut stream))
                        .map_err(|_| "Invalid agent request.")?
                        .ok_or("Empty agent request.")?;
                    let call: Call =
                        serde_json::from_slice(&frame).map_err(|_| "Invalid agent request.")?;
                    if !same_token(&call.token, &endpoint.token) {
                        return Err("Agent authentication failed.".into());
                    }
                    let operation = Operation::parse(&call.name, call.arguments)?;
                    let limit = timeout(&operation);
                    let (response, reply) = mpsc::sync_channel(1);
                    sender
                        .try_send(Request {
                            operation,
                            response,
                        })
                        .map_err(|_| "Studio is busy or closing.")?;
                    wake();
                    let deadline = std::time::Instant::now() + limit;
                    loop {
                        if stopped.load(Ordering::Acquire) {
                            return Err(
                                "Studio closed; inspect the workload before retrying.".into()
                            );
                        }
                        match reply.recv_timeout(Duration::from_millis(100)) {
                            Ok(result) => return result,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("Studio did not finish the request; inspect the workload before retrying.".into()),
                            Err(mpsc::RecvTimeoutError::Timeout) if std::time::Instant::now() >= deadline => return Err("Studio request timed out; inspect the workload before retrying.".into()),
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                        }
                    }
                })();
                let _ = write_frame(&mut stream, &result);
            }
        });
        Ok(Self {
            requests,
            stop,
            address,
            path,
            token,
            thread: Some(thread),
        })
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_millis(100));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if read_endpoint(&self.path).is_ok_and(|e| same_token(&e.token, &self.token)) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn same_token(a: &str, b: &str) -> bool {
    a.len() == 64
        && b.len() == 64
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |difference, (a, b)| difference | (a ^ b))
            == 0
}

fn read_endpoint(path: &Path) -> Result<Endpoint, String> {
    let invalid = || "Open Smol Studio to connect its agent tools.".to_string();
    let metadata = fs::symlink_metadata(path).map_err(|_| invalid())?;
    if !metadata.is_file() || metadata.len() > 4096 {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o077 != 0 || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(invalid());
        }
    }
    let bytes = fs::read(path).map_err(|_| invalid())?;
    let endpoint: Endpoint = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if endpoint.version != 1
        || endpoint.port == 0
        || endpoint.token.len() != 64
        || !endpoint.token.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(invalid());
    }
    Ok(endpoint)
}

pub fn call_desktop(name: &str, arguments: Value) -> Result<Value, String> {
    call_at(&endpoint_path()?, name, arguments)
}

fn call_at(path: &Path, name: &str, arguments: Value) -> Result<Value, String> {
    let operation = Operation::parse(name, arguments.clone())?;
    let endpoint = read_endpoint(path)?;
    // No hostname or remote address is ever accepted from the descriptor.
    let address = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, endpoint.port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
        .map_err(|_| "Open Smol Studio to connect its agent tools.")?;
    stream
        .set_read_timeout(Some(timeout(&operation) + Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| e.to_string())?;
    write_frame(
        &mut stream,
        &Call {
            token: endpoint.token,
            name: name.into(),
            arguments,
        },
    )
    .map_err(|_| "Could not send the Studio request.")?;
    let response = read_frame(&mut BufReader::new(stream))
        .map_err(|_| "Studio connection ended; inspect the workload before retrying.")?
        .ok_or("Studio connection closed before completion.")?;
    serde_json::from_slice::<Result<Value, String>>(&response)
        .map_err(|_| "Invalid Studio response.")?
}

pub fn configuration() -> Result<String, String> {
    let command = std::env::current_exe().map_err(|e| e.to_string())?;
    serde_json::to_string_pretty(
        &json!({"mcpServers":{"smol-studio":{"command":command,"args":["--mcp"]}}}),
    )
    .map_err(|e| e.to_string())
}

fn read_frame(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    Read::take(reader, MAX_FRAME + 1).read_until(b'\n', &mut bytes)?;
    if bytes.is_empty() {
        return Ok(None);
    }
    if bytes.len() as u64 > MAX_FRAME || bytes.last() != Some(&b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid message size or delimiter.",
        ));
    }
    Ok(Some(bytes))
}

fn write_frame(writer: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() as u64 >= MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Response too large.",
        ));
    }
    writer.write_all(&bytes)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

/// Newline-delimited MCP stdio; stdout contains protocol messages only.
pub fn serve_stdio(reader: impl BufRead, writer: impl Write) -> io::Result<()> {
    serve_with(reader, writer, call_desktop)
}

fn serve_with(
    mut reader: impl BufRead,
    mut writer: impl Write,
    mut call: impl FnMut(&str, Value) -> Result<Value, String>,
) -> io::Result<()> {
    let mut initialized = false;
    let mut ready = false;
    while let Some(bytes) = read_frame(&mut reader)? {
        let request: Value = match serde_json::from_slice(&bytes) {
            Ok(request) => request,
            Err(_) => {
                write_frame(&mut writer, &error(Value::Null, -32700, "Parse error"))?;
                continue;
            }
        };
        let id = request.get("id").cloned();
        let valid_id = id
            .as_ref()
            .is_none_or(|id| id.is_string() || id.as_i64().is_some() || id.as_u64().is_some());
        let Some(method) = request
            .get("method")
            .and_then(Value::as_str)
            .filter(|_| request["jsonrpc"] == "2.0" && valid_id)
        else {
            write_frame(&mut writer, &error(Value::Null, -32600, "Invalid request"))?;
            continue;
        };
        let Some(id) = id else {
            if initialized && method == "notifications/initialized" {
                ready = true;
            }
            // Notifications never execute tools, even with a tools/call method.
            continue;
        };
        let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
        let response = match method {
            "initialize" if !initialized => {
                if !params["protocolVersion"].is_string()
                    || !params["capabilities"].is_object()
                    || !params["clientInfo"]["name"].is_string()
                    || !params["clientInfo"]["version"].is_string()
                {
                    error(id, -32602, "Invalid initialization parameters")
                } else {
                    initialized = true;
                    let version = params["protocolVersion"].as_str().unwrap();
                    let version = if ["2025-11-25", "2025-06-18", "2025-03-26"].contains(&version) {
                        version
                    } else {
                        "2025-11-25"
                    };
                    result(
                        id,
                        json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"smol-studio","version":env!("CARGO_PKG_VERSION")},"instructions":"Control projects, containers and local or cloud Linux machines through Smol Studio; the desktop must be open. Tools use its selected runtime and signed-in account and preserve the global Docker context. Cloud actions require the account and exact machine IDs returned by studio_cloud_machines."}),
                    )
                }
            }
            "ping" => result(id, json!({})),
            _ if !ready => error(id, -32002, "Initialize the MCP session first"),
            "tools/list" => {
                if params.get("cursor").is_some() {
                    error(id, -32602, "Invalid cursor")
                } else {
                    result(id, super::tools())
                }
            }
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or("");
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match Operation::parse(name, arguments.clone()) {
                    Err(message) => error(id, -32602, &message),
                    Ok(_) => {
                        let (is_error, text) = match call(name, arguments) {
                            Ok(value) => (false, value.to_string()),
                            Err(message) => (true, message),
                        };
                        result(
                            id,
                            json!({"content":[{"type":"text","text":text}],"isError":is_error}),
                        )
                    }
                }
            }
            _ => error(id, -32601, "Method not found"),
        };
        write_frame(&mut writer, &response)?;
    }
    Ok(())
}

fn result(id: Value, value: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":value})
}
fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_authenticates_and_keeps_desktop_as_operation_owner() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.json");
        let bridge = Bridge::at(path.clone(), || {}).unwrap();
        let wrong = Call {
            token: "0".repeat(64),
            name: "studio_projects".into(),
            arguments: json!({}),
        };
        let mut stream = TcpStream::connect(bridge.address).unwrap();
        write_frame(&mut stream, &wrong).unwrap();
        let response = read_frame(&mut BufReader::new(stream)).unwrap().unwrap();
        let response: Result<Value, String> = serde_json::from_slice(&response).unwrap();
        assert!(response.unwrap_err().contains("authentication"));
        assert!(bridge.requests.try_recv().is_err());
        let client_path = path.clone();
        let client = thread::spawn(move || call_at(&client_path, "studio_projects", json!({})));
        let request = bridge
            .requests
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        assert!(matches!(request.operation, Operation::Projects));
        request.complete(Ok(json!({"projects":[{"name":"desktop-owned"}]})));
        assert_eq!(
            client.join().unwrap().unwrap()["projects"][0]["name"],
            "desktop-owned"
        );
        drop(bridge);
        assert!(!path.exists());
        assert!(call_at(&path, "studio_projects", json!({})).is_err());
    }

    #[test]
    fn stdio_negotiates_and_never_executes_notifications_or_invalid_tools() {
        let messages = [
            json!({"jsonrpc":"2.0","id":0,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","method":"tools/call","params":{"name":"studio_run_project","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":"list","method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"studio_projects","arguments":{"endpoint":"other"}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"studio_projects","arguments":{}}}),
        ];
        let input = messages
            .into_iter()
            .map(|v| format!("{v}\n"))
            .collect::<String>();
        let mut output = Vec::new();
        let mut calls = 0;
        serve_with(input.as_bytes(), &mut output, |_, _| {
            calls += 1;
            Err("Expected backend failure".into())
        })
        .unwrap();
        let output: Vec<Value> = output
            .split(|b| *b == b'\n')
            .filter(|b| !b.is_empty())
            .map(|b| serde_json::from_slice(b).unwrap())
            .collect();
        assert_eq!(calls, 1);
        assert_eq!(output.len(), 5);
        assert_eq!(output[0]["error"]["code"], -32002);
        assert_eq!(output[1]["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(output[2]["result"]["tools"].as_array().unwrap().len(), 19);
        assert_eq!(output[3]["error"]["code"], -32602);
        assert_eq!(output[4]["result"]["isError"], true);
    }

    #[test]
    fn framing_rejects_unterminated_and_oversized_input() {
        assert!(read_frame(&mut &b"{}"[..]).is_err());
        let oversized = vec![b'x'; MAX_FRAME as usize + 1];
        assert!(read_frame(&mut oversized.as_slice()).is_err());
    }

    #[test]
    fn closing_desktop_unblocks_a_pending_client_without_claiming_completion() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.json");
        let bridge = Bridge::at(path.clone(), || {}).unwrap();
        let client = thread::spawn(move || call_at(&path, "studio_projects", json!({})));
        let pending = bridge
            .requests
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        drop(bridge);
        let error = client.join().unwrap().unwrap_err();
        assert!(error.contains("closed") && error.contains("before retrying"));
        pending.complete(Ok(json!({"projects":[]})));
    }

    #[test]
    fn an_old_bridge_does_not_remove_a_new_desktop_session() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.json");
        let first = Bridge::at(path.clone(), || {}).unwrap();
        let second = Bridge::at(path.clone(), || {}).unwrap();
        drop(first);
        let saved = read_endpoint(&path).unwrap();
        assert!(same_token(&saved.token, &second.token));
        drop(second);
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn desktop_session_must_be_owned_private_and_not_a_symlink() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.json");
        let bridge = Bridge::at(path.clone(), || {}).unwrap();
        let link = directory.path().join("link.json");
        symlink(&path, &link).unwrap();
        assert!(read_endpoint(&link).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_endpoint(&path).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(read_endpoint(&path).is_ok());
        drop(bridge);
    }
}
