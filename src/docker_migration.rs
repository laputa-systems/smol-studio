//! Reviewed, local desktop container imports. Source objects are never deleted.
//! Containers stay stopped until the user starts them in Smol; interrupted jobs
//! retain their copies and a durable receipt rather than guessing at rollback.
use crate::{command_progress::Progress, docker::docker_command, runtime::capture};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const LABEL: &str = "com.smolmachines.studio.import";
const LIMIT: u64 = 16 * 1024 * 1024;
const QUICK: Duration = Duration::from_secs(60);
const TRANSFER: Duration = Duration::from_secs(3600);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    DockerDesktop,
    OrbStack,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Self::DockerDesktop => "Docker Desktop",
            Self::OrbStack => "OrbStack",
        }
    }

    fn context(self) -> &'static str {
        match self {
            Self::DockerDesktop => "desktop-linux",
            Self::OrbStack => "orbstack",
        }
    }
}

#[derive(Clone, Debug)]
struct Endpoint {
    host: String,
    id: String,
    arch: String,
}
#[derive(Clone)]
pub struct Workload {
    pub id: String,
    pub name: String,
    pub image: String,
    pub project: Option<String>,
    pub running: bool,
    pub volumes: Vec<String>,
    pub binds: usize,
    pub blockers: Vec<String>,
    inspect: Value,
}
impl fmt::Debug for Workload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Workload")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}
#[derive(Clone)]
pub struct Plan {
    source_kind: Source,
    pub workloads: Vec<Workload>,
    source: Endpoint,
    target: Endpoint,
    volumes: BTreeMap<String, Value>,
    networks: BTreeMap<String, Value>,
}
impl fmt::Debug for Plan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plan")
            .field("workloads", &self.workloads)
            .finish_non_exhaustive()
    }
}
#[derive(Clone, Debug)]
pub struct Selection {
    pub plan: Arc<Plan>,
    pub ids: BTreeSet<String>,
}
#[derive(Clone, Debug)]
pub struct Imported {
    pub names: Vec<String>,
    pub receipt: PathBuf,
}

fn value<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}
fn empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !b,
        Value::Number(n) => n.as_i64() == Some(0),
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
    }
}
fn command(endpoint: &Endpoint) -> Command {
    let mut cmd = docker_command();
    // Pin the reviewed local socket. Never switch the user's current context.
    cmd.env_remove("DOCKER_TLS_VERIFY")
        .env_remove("DOCKER_CERT_PATH")
        .env_remove("DOCKER_API_VERSION");
    cmd.args(["--host", &endpoint.host]);
    cmd
}
fn call(endpoint: &Endpoint, args: &[&str], stop: &AtomicBool) -> Result<Vec<u8>, String> {
    capture(command(endpoint).args(args), QUICK, LIMIT, stop)
}
fn json_call(endpoint: &Endpoint, args: &[&str], stop: &AtomicBool) -> Result<Value, String> {
    serde_json::from_slice(&call(endpoint, args, stop)?)
        .map_err(|_| "Docker returned invalid migration metadata.".into())
}
fn one(endpoint: &Endpoint, kind: &str, name: &str, stop: &AtomicBool) -> Result<Value, String> {
    let v = json_call(endpoint, &[kind, "inspect", name], stop)?;
    v.as_array()
        .filter(|a| a.len() == 1)
        .map(|a| a[0].clone())
        .ok_or_else(|| "Docker returned an ambiguous object.".into())
}
fn local_endpoint(host: &str) -> bool {
    if cfg!(unix) {
        host.strip_prefix("unix://")
            .is_some_and(|p| Path::new(p).is_absolute())
    } else {
        host.starts_with("npipe:////./pipe/") && !host.contains(['\n', '\r', '\0'])
    }
}
fn endpoint(context: &str, source: Option<Source>, stop: &AtomicBool) -> Result<Endpoint, String> {
    let bytes = capture(
        docker_command().args(["context", "inspect", context]),
        QUICK,
        LIMIT,
        stop,
    )
    .map_err(|_| {
        if let Some(source) = source {
            format!(
                "Start {} with Linux containers, then scan again.",
                source.name()
            )
        } else {
            "Set up the Smol Docker connection first.".into()
        }
    })?;
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| "Invalid Docker context.")?;
    let host = v[0]["Endpoints"]["docker"]["Host"]
        .as_str()
        .ok_or("Docker context has no local endpoint.")?;
    if !local_endpoint(host) {
        return Err(
            "Migration requires a local Docker socket; remote contexts are not imported.".into(),
        );
    }
    let mut endpoint = Endpoint {
        host: host.into(),
        id: String::new(),
        arch: String::new(),
    };
    let info = json_call(&endpoint, &["info", "--format", "{{json .}}"], stop).map_err(|_| {
        if let Some(source) = source {
            format!(
                "Start {} with Linux containers, then scan again.",
                source.name()
            )
        } else {
            "Smol's Docker connection is unavailable.".into()
        }
    })?;
    if value(&info, "OSType") != "linux" {
        return Err("Only Linux containers can be imported.".into());
    }
    if let Some(source) = source {
        let os = value(&info, "OperatingSystem");
        let matches = match source {
            Source::OrbStack => os == "OrbStack",
            Source::DockerDesktop => os.contains("Docker Desktop"),
        };
        if !matches {
            return Err(format!(
                "The {context} context does not identify itself as {}.",
                source.name()
            ));
        }
    } else {
        let version = json_call(
            &endpoint,
            &["version", "--format", "{{json .Server}}"],
            stop,
        )?;
        if !value(&version["Platform"], "Name").starts_with("smolvm")
            && !crate::shared_containers::Identity::load()?
                .is_some_and(|id| id.matches(host, value(&info, "ID")))
        {
            return Err("The smol context does not point to Smol.".into());
        }
    }
    endpoint.id = value(&info, "ID").into();
    endpoint.arch = value(&info, "Architecture").into();
    if endpoint.id.is_empty() {
        return Err("The engine returned no identity; migration cannot be pinned safely.".into());
    }
    Ok(endpoint)
}
fn containers(endpoint: &Endpoint, stop: &AtomicBool) -> Result<Vec<Value>, String> {
    let ids = call(endpoint, &["ps", "-aq", "--no-trunc"], stop)?;
    let mut rows = Vec::new();
    for id in String::from_utf8_lossy(&ids).lines() {
        crate::docker::validate_container_id(id)?;
        rows.push(one(endpoint, "container", id, stop)?);
    }
    Ok(rows)
}
fn names(
    endpoint: &Endpoint,
    kind: &str,
    format: &str,
    stop: &AtomicBool,
) -> Result<BTreeSet<String>, String> {
    Ok(
        String::from_utf8_lossy(&call(endpoint, &[kind, "ls", "--format", format], stop)?)
            .lines()
            .map(str::to_owned)
            .collect(),
    )
}
fn mounts(v: &Value) -> impl Iterator<Item = &Value> {
    v["Mounts"].as_array().into_iter().flatten()
}
fn custom_networks(v: &Value) -> Vec<String> {
    v["NetworkSettings"]["Networks"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .filter(|n| !matches!(n.as_str(), "bridge" | "none" | "host"))
        .cloned()
        .collect()
}
fn volume_names(v: &Value) -> Vec<String> {
    mounts(v)
        .filter(|m| value(m, "Type") == "volume")
        .map(|m| value(m, "Name").to_owned())
        .collect()
}

pub fn scan(stop: &AtomicBool) -> Result<Plan, String> {
    scan_source(Source::DockerDesktop, stop)
}

pub fn scan_source(source_kind: Source, stop: &AtomicBool) -> Result<Plan, String> {
    let source = endpoint(source_kind.context(), Some(source_kind), stop)?;
    let target = endpoint("smol", None, stop)?;
    if source.id == target.id || source.host == target.host {
        return Err("Source and destination must be different engines.".into());
    }
    if source.arch != target.arch {
        return Err("Source and destination CPU architectures differ; this migration requires matching architectures.".into());
    }
    let existing: BTreeSet<_> = containers(&target, stop)?
        .iter()
        .map(|v| value(v, "Name").trim_start_matches('/').to_owned())
        .collect();
    let target_volumes = names(&target, "volume", "{{.Name}}", stop)?;
    let target_networks = names(&target, "network", "{{.Name}}", stop)?;
    let mut networks = BTreeMap::new();
    let mut volumes = BTreeMap::new();
    let mut workloads = Vec::new();
    for inspect in containers(&source, stop)? {
        let name = value(&inspect, "Name").trim_start_matches('/').to_owned();
        let mut blockers = unsupported(&inspect);
        if existing.contains(&name) {
            blockers.push("A container with this name already exists in Smol.".into());
        }
        let attached = volume_names(&inspect);
        for name in &attached {
            if target_volumes.contains(name) {
                blockers.push(format!(
                    "Volume {name} already exists in Smol; it will not be overwritten."
                ));
            }
            if !volumes.contains_key(name) {
                volumes.insert(name.clone(), one(&source, "volume", name, stop)?);
            }
            let v = &volumes[name];
            if value(v, "Driver") != "local" || !empty(&v["Options"]) {
                blockers.push(format!(
                    "Volume {name} uses driver settings that cannot be transferred."
                ));
            }
        }
        for name in custom_networks(&inspect) {
            if target_networks.contains(&name) {
                blockers.push(format!("Network {name} already exists in Smol."));
            }
            if !networks.contains_key(&name) {
                networks.insert(name.clone(), one(&source, "network", &name, stop)?);
            }
            let n = &networks[&name];
            if value(n, "Driver") != "bridge"
                || value(n, "Scope") != "local"
                || n["Options"].as_object().is_some_and(|o| {
                    o.iter().any(|(k, v)| {
                        !matches!(
                            (k.as_str(), v.as_str()),
                            ("com.docker.network.enable_ipv4", Some("true"))
                                | ("com.docker.network.enable_ipv6", Some("false"))
                        )
                    })
                })
                || n["EnableIPv6"] == true
                || n["Ingress"] == true
                || !matches!(value(&n["IPAM"], "Driver"), "" | "default")
                || !empty(&n["IPAM"]["Options"])
            {
                blockers.push(format!(
                    "Network {name} has driver or IPv6 settings that require manual migration."
                ));
            }
            if n["IPAM"]["Config"]
                .as_array()
                .is_some_and(|a| a.iter().any(|c| !empty(&c["AuxiliaryAddresses"])))
            {
                blockers.push(format!(
                    "Network {name} reserves addresses; migrate it manually."
                ));
            }
        }
        let project = inspect["Config"]["Labels"]["com.docker.compose.project"]
            .as_str()
            .map(str::to_owned);
        workloads.push(Workload {
            id: value(&inspect, "Id").into(),
            name,
            image: value(&inspect["Config"], "Image").into(),
            project,
            running: inspect["State"]["Running"] == true,
            volumes: attached,
            binds: mounts(&inspect)
                .filter(|m| value(m, "Type") == "bind")
                .count(),
            blockers,
            inspect,
        });
    }
    workloads.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Plan {
        source_kind,
        source,
        target,
        workloads,
        volumes,
        networks,
    })
}

// A conservative allow-list: never silently drop a non-default Docker setting.
fn unsupported(v: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    if v["Config"]["Labels"]["io.kubernetes.pod.name"].is_string() {
        errors.push(
            "Kubernetes manages this container. Deploy its workload to a cluster instead.".into(),
        );
    }
    if v["State"]["Paused"] == true
        || v["State"]["Restarting"] == true
        || v["State"]["Dead"] == true
    {
        errors.push("Unpause or repair this container before importing it.".into());
    }
    if let Err(e) = crate::docker::validate_container_name(value(v, "Name").trim_start_matches('/'))
    {
        errors.push(e);
    }
    if v["Config"]["StdinOnce"] == true || v["Config"]["NetworkDisabled"] == true {
        errors.push(
            "One-shot stdin or disabled-network image settings need manual migration.".into(),
        );
    }
    let host = &v["HostConfig"];
    let supported = [
        "Binds",
        "Mounts",
        "PortBindings",
        "RestartPolicy",
        "NetworkMode",
        "ReadonlyRootfs",
        "ShmSize",
        "Memory",
        "NanoCpus",
        "CpuPeriod",
        "CpuQuota",
        "Dns",
        "DnsOptions",
        "DnsSearch",
        "ExtraHosts",
        "Init",
    ];
    for (k, x) in host.as_object().into_iter().flatten() {
        if supported.contains(&k.as_str()) || empty(x) {
            continue;
        }
        let default = match k.as_str() {
            "Runtime" => x == "runc",
            "IpcMode" | "CgroupnsMode" => x == "private",
            "ConsoleSize" => x == &json!([0, 0]),
            "LogConfig" => {
                matches!(value(x, "Type"), "local" | "json-file")
                    && (empty(&x["Config"])
                        || x["Config"].as_object().is_some_and(|opts| {
                            opts.iter().all(|(k, v)| {
                                matches!(k.as_str(), "max-size" | "max-file" | "compress")
                                    && v.is_string()
                            })
                        }))
            }
            "MaskedPaths" => x.as_array().is_some_and(|a| {
                a.iter().all(|p| {
                    [
                        "/proc/acpi",
                        "/proc/asound",
                        "/proc/interrupts",
                        "/proc/kcore",
                        "/proc/keys",
                        "/proc/latency_stats",
                        "/proc/sched_debug",
                        "/proc/scsi",
                        "/proc/timer_list",
                        "/proc/timer_stats",
                        "/sys/devices/virtual/powercap",
                        "/sys/firmware",
                    ]
                    .iter()
                    .any(|s| p == s)
                })
            }),
            "ReadonlyPaths" => {
                x == &json!([
                    "/proc/bus",
                    "/proc/fs",
                    "/proc/irq",
                    "/proc/sys",
                    "/proc/sysrq-trigger"
                ])
            }
            _ => false,
        };
        if !default {
            errors.push(format!("Unsupported Docker setting: {k}."));
        }
    }
    let mode = value(host, "NetworkMode");
    if mode == "host" || mode.starts_with("container:") {
        errors.push("Host and shared container networks require manual migration.".into());
    }
    if v["NetworkSettings"]["Networks"]
        .as_object()
        .is_some_and(|n| n.len() > 1)
    {
        errors.push("Multiple networks cannot be imported yet.".into());
    }
    for endpoint in v["NetworkSettings"]["Networks"]
        .as_object()
        .into_iter()
        .flat_map(|n| n.values())
    {
        for key in ["IPAMConfig", "Links", "DriverOpts"] {
            if !empty(&endpoint[key]) {
                errors.push(format!("Network {key} requires manual migration."));
            }
        }
    }
    for m in mounts(v) {
        let dst = value(m, "Destination");
        if !dst.starts_with('/') || dst == "/" || dst.split('/').any(|p| p == "..") {
            errors.push("An unsupported mount destination needs review.".into());
        }
        match value(m, "Type") {
            "volume" => {
                if m["RW"] != true {
                    errors
                        .push("Read-only volumes cannot be restored by this importer yet.".into());
                }
            }
            "bind" => {
                if !Path::new(value(m, "Source")).is_absolute()
                    || !Path::new(value(m, "Source")).exists()
                {
                    errors.push("A bind mount is not accessible on this host.".into());
                }
                if !matches!(value(m, "Propagation"), "" | "rprivate") {
                    errors.push("Shared mount propagation cannot be transferred.".into());
                }
            }
            _ => errors.push("Only local volumes and host bind mounts are supported.".into()),
        }
    }
    for m in host["Mounts"].as_array().into_iter().flatten() {
        if !empty(&m["VolumeOptions"]["Subpath"]) || !empty(&m["BindOptions"]) {
            errors.push("Mount subpaths or bind options need manual migration.".into());
        }
    }
    if host["ReadonlyRootfs"] == true && !volume_names(v).is_empty() {
        errors.push("Volumes on a read-only container need manual migration.".into());
    }
    errors
}
impl Selection {
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.ids.is_empty() {
            problems.push("Select at least one container.".into());
        }
        if self
            .ids
            .iter()
            .any(|id| !self.plan.workloads.iter().any(|w| &w.id == id))
        {
            problems.push("A selected container is missing; scan again.".into());
        }
        let selected: Vec<_> = self
            .plan
            .workloads
            .iter()
            .filter(|w| self.ids.contains(&w.id))
            .collect();
        let volumes: BTreeSet<_> = selected.iter().flat_map(|w| &w.volumes).collect();
        for w in &self.plan.workloads {
            if self.ids.contains(&w.id) {
                problems.extend(w.blockers.iter().map(|e| format!("{}: {e}", w.name)));
            } else if selected.iter().any(|chosen| {
                chosen.project.is_some() && chosen.project == w.project
                    || custom_networks(&chosen.inspect)
                        .iter()
                        .any(|n| custom_networks(&w.inspect).contains(n))
            }) {
                problems.push(format!(
                    "Select {} too: it belongs to the same Compose project or network.",
                    w.name
                ));
            } else if w.running && w.volumes.iter().any(|v| volumes.contains(v)) {
                problems.push(format!(
                    "Select {} too: it is running and shares a selected volume.",
                    w.name
                ));
            }
        }
        problems
    }
}
fn fingerprint(v: &Value) -> Value {
    json!({"Id":v["Id"],"Name":v["Name"],"Networks":v["NetworkSettings"]["Networks"],"Config":v["Config"],"HostConfig":v["HostConfig"],"Mounts":v["Mounts"],"Created":v["Created"]})
}
fn csv(v: &str) -> String {
    format!("\"{}\"", v.replace('"', "\"\""))
}
fn create_args(w: &Workload, tag: &str, job: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "container",
        "create",
        "--pull",
        "never",
        "--name",
        &w.name,
        "--label",
        &format!("{LABEL}={job}"),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let c = &w.inspect["Config"];
    let h = &w.inspect["HostConfig"];
    if let Some(driver) = h["LogConfig"]["Type"].as_str().filter(|s| !s.is_empty()) {
        args.extend(["--log-driver".into(), driver.into()]);
        for (key, value) in h["LogConfig"]["Config"].as_object().into_iter().flatten() {
            args.extend([
                "--log-opt".into(),
                format!("{key}={}", value.as_str().unwrap_or_default()),
            ]);
        }
    }
    for (key, flag) in [("Hostname", "--hostname"), ("Domainname", "--domainname")] {
        if !empty(&c[key]) {
            args.extend([flag.into(), value(c, key).into()]);
        }
    }
    for (key, flag) in [("Tty", "--tty"), ("OpenStdin", "--interactive")] {
        if c[key] == true {
            args.push(flag.into());
        }
    }
    for (key, flag) in [("ReadonlyRootfs", "--read-only"), ("Init", "--init")] {
        if h[key] == true {
            args.push(flag.into());
        }
    }
    for (key, flag) in [
        ("ShmSize", "--shm-size"),
        ("Memory", "--memory"),
        ("CpuPeriod", "--cpu-period"),
        ("CpuQuota", "--cpu-quota"),
    ] {
        if !empty(&h[key]) {
            args.extend([flag.into(), h[key].to_string()]);
        }
    }
    if let Some(n) = h["NanoCpus"].as_u64().filter(|n| *n > 0) {
        args.extend([
            "--cpus".into(),
            format!("{}.{:09}", n / 1_000_000_000, n % 1_000_000_000),
        ]);
    }
    for (key, flag) in [
        ("Dns", "--dns"),
        ("DnsOptions", "--dns-option"),
        ("DnsSearch", "--dns-search"),
        ("ExtraHosts", "--add-host"),
    ] {
        for x in h[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            args.extend([flag.into(), x.into()]);
        }
    }
    let restart = value(&h["RestartPolicy"], "Name");
    if !restart.is_empty() {
        let max = h["RestartPolicy"]["MaximumRetryCount"]
            .as_u64()
            .unwrap_or(0);
        args.extend([
            "--restart".into(),
            if restart == "on-failure" && max > 0 {
                format!("on-failure:{max}")
            } else {
                restart.into()
            },
        ]);
    }
    let custom = custom_networks(&w.inspect);
    let network = custom
        .first()
        .map(String::as_str)
        .unwrap_or_else(|| value(h, "NetworkMode"));
    args.extend([
        "--network".into(),
        if network == "default" || network.is_empty() {
            "bridge"
        } else {
            network
        }
        .into(),
    ]);
    if !matches!(network, "bridge" | "default" | "none" | "") {
        for alias in w.inspect["NetworkSettings"]["Networks"][network]["Aliases"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            args.extend(["--network-alias".into(), alias.into()]);
        }
    }
    for key in ["StopSignal", "StopTimeout"] {
        if !w.inspect["Config"][key].is_null() {
            args.extend([
                if key == "StopSignal" {
                    "--stop-signal"
                } else {
                    "--stop-timeout"
                }
                .into(),
                w.inspect["Config"][key]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| w.inspect["Config"][key].to_string()),
            ]);
        }
    }
    for (port, bindings) in h["PortBindings"].as_object().into_iter().flatten() {
        for binding in bindings.as_array().into_iter().flatten() {
            let ip = value(binding, "HostIp");
            let ip = if ip.contains(':') {
                format!("[{ip}]")
            } else {
                ip.into()
            };
            args.extend([
                "--publish".into(),
                format!("{ip}:{}:{port}", value(binding, "HostPort")),
            ]);
        }
    }
    for m in mounts(&w.inspect) {
        let kind = value(m, "Type");
        let source = value(m, if kind == "volume" { "Name" } else { "Source" });
        args.extend([
            "--mount".into(),
            format!(
                "type={kind},{},{},{}",
                csv(&format!("source={source}")),
                csv(&format!("target={}", value(m, "Destination"))),
                if kind == "volume" {
                    "volume-nocopy"
                } else if m["RW"] == true {
                    "readonly=false"
                } else {
                    "readonly"
                }
            ),
        ]);
    }
    args.push(tag.into());
    args
}
fn journal_dir() -> Result<PathBuf, String> {
    let base = directories::ProjectDirs::from("com", "Smol Machines", "Smol Studio")
        .ok_or("Cannot locate Studio's data directory.")?;
    let dir = base.data_local_dir().join("docker-imports");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}
fn save_receipt(dir: &Path, receipt: &Value) -> Result<(), String> {
    let mut f = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(&mut f, receipt).map_err(|e| e.to_string())?;
    f.as_file().sync_all().map_err(|e| e.to_string())?;
    f.persist(dir.join("receipt.json"))
        .map_err(|e| e.to_string())?;
    Ok(())
}
fn unchanged(endpoint: &Endpoint, stop: &AtomicBool) -> Result<(), String> {
    let info = json_call(endpoint, &["info", "--format", "{{json .}}"], stop)?;
    if value(&info, "ID") != endpoint.id {
        return Err("The engine identity changed; scan again.".into());
    }
    Ok(())
}
pub fn apply(
    selection: &Selection,
    progress: &Progress,
    stop: &AtomicBool,
) -> Result<Imported, String> {
    let problems = selection.problems();
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    let plan = &selection.plan;
    unchanged(&plan.source, stop)?;
    unchanged(&plan.target, stop)?;
    let _lease = ImportLease::new(&plan.target)?;
    let fresh = scan_source(plan.source_kind, stop)?;
    if fresh.source.host != plan.source.host
        || fresh.target.host != plan.target.host
        || fresh.source.id != plan.source.id
        || fresh.target.id != plan.target.id
    {
        return Err("Docker connections changed; scan again.".into());
    }
    let fresh_selection = Selection {
        plan: Arc::new(fresh),
        ids: selection.ids.clone(),
    };
    let problems = fresh_selection.problems();
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    let selected: Vec<_> = plan
        .workloads
        .iter()
        .filter(|w| selection.ids.contains(&w.id))
        .collect();
    for w in &selected {
        let now = fresh_selection
            .plan
            .workloads
            .iter()
            .find(|n| n.id == w.id)
            .ok_or("Container disappeared; scan again.")?;
        if fingerprint(&w.inspect) != fingerprint(&now.inspect) || w.running != now.running {
            return Err(format!("{} changed; scan again.", w.name));
        }
    }
    for w in &selected {
        for name in &w.volumes {
            if plan.volumes.get(name) != fresh_selection.plan.volumes.get(name) {
                return Err(format!("Volume {name} changed; scan again."));
            }
        }
    }
    let parent = journal_dir()?;
    let jobdir = tempfile::Builder::new()
        .prefix("import-")
        .tempdir_in(parent)
        .map_err(|e| e.to_string())?
        .keep();
    let job = jobdir.file_name().unwrap().to_string_lossy().into_owned();
    let mut receipt = json!({"source":plan.source.host,"source_id":plan.source.id,"target":plan.target.host,"target_id":plan.target.id,"stage":"reviewed","containers":selected.iter().map(|w|json!({"source_id":w.id,"name":w.name,"was_running":w.running})).collect::<Vec<_>>(),"target_ids":[],"volumes":[],"images":[],"planned_volumes":selected.iter().flat_map(|w|w.volumes.iter()).collect::<BTreeSet<_>>(),"planned_networks":selected.iter().flat_map(|w|custom_networks(&w.inspect)).collect::<BTreeSet<_>>()});
    save_receipt(&jobdir, &receipt)?;
    let result = (|| {
        // Record intent before every mutation. Receipts contain identities, not env values.
        receipt["stage"] = json!("stopping originals");
        save_receipt(&jobdir, &receipt)?;
        for w in &selected {
            if w.running {
                call(&plan.source, &["stop", "--timeout", "30", &w.id], stop)?;
            }
        }
        for w in &selected {
            if one(&plan.source, "container", &w.id, stop)?["State"]["Running"] == true {
                return Err("A source container restarted; no data was copied.".into());
            }
        }
        let selected_networks: BTreeSet<_> = selected
            .iter()
            .flat_map(|w| custom_networks(&w.inspect))
            .collect();
        for name in selected_networks {
            let network = &plan.networks[&name];
            receipt["stage"] = json!(format!("create network {name}"));
            save_receipt(&jobdir, &receipt)?;
            let mut args: Vec<String> = vec![
                "network".into(),
                "create".into(),
                "--driver".into(),
                "bridge".into(),
                "--label".into(),
                format!("{LABEL}={job}"),
            ];
            for (k, v) in network["Labels"].as_object().into_iter().flatten() {
                if k != LABEL {
                    args.extend([
                        "--label".into(),
                        format!("{k}={}", v.as_str().unwrap_or("")),
                    ]);
                }
            }
            if network["Internal"] == true {
                args.push("--internal".into());
            }
            if network["Attachable"] == true {
                args.push("--attachable".into());
            }
            // Allocate an unused subnet on Smol. Static IPs were rejected during review.
            args.push(name.clone());
            call(
                &plan.target,
                &args.iter().map(String::as_str).collect::<Vec<_>>(),
                stop,
            )?;
            if one(&plan.target, "network", &name, stop)?["Labels"][LABEL] != job {
                return Err("Network ownership changed during import.".into());
            }
        }
        let mut copied = BTreeSet::new();
        for (index, w) in selected.iter().enumerate() {
            if stop.load(Ordering::Acquire) {
                return Err("Import stopped.".into());
            }
            receipt["stage"] = json!(format!("snapshot {}", w.name));
            save_receipt(&jobdir, &receipt)?;
            let tag = format!("smol-import/{}:{index}", job.to_ascii_lowercase());
            receipt["images"].as_array_mut().unwrap().push(json!(tag));
            save_receipt(&jobdir, &receipt)?;
            let image = capture(
                command(&plan.source).args(["commit", &w.id, &tag]),
                TRANSFER,
                LIMIT,
                stop,
            )?;
            let image = String::from_utf8_lossy(&image).trim().to_owned();
            crate::storage::validate_image_id(&image)?;
            let archive = tempfile::tempfile_in(&jobdir).map_err(|e| e.to_string())?;
            let mut cmd = command(&plan.source);
            cmd.args(["image", "save", &tag]);
            progress.capture_to_file(
                cmd,
                archive.try_clone().map_err(|e| e.to_string())?,
                TRANSFER,
                stop,
            )?;
            let mut archive = archive;
            // Containerd-backed engines can report the manifest ID. Classic stores
            // report the config ID. Pin both identities across the transfer.
            let config_id = saved_config_id(&mut archive, &tag)?;
            if value(&one(&plan.source, "image", &tag, stop)?, "Id") != image {
                return Err("The source snapshot tag changed during export.".into());
            }
            archive
                .seek(SeekFrom::Start(0))
                .map_err(|e| e.to_string())?;
            let mut cmd = command(&plan.target);
            cmd.args(["image", "load"]);
            progress.capture_with_input(cmd, Stdio::from(archive), TRANSFER, stop)?;
            let loaded = one(&plan.target, "image", &tag, stop)?;
            let loaded_id = value(&loaded, "Id");
            if loaded_id != config_id && loaded_id != image {
                return Err("Imported image identity did not match its snapshot.".into());
            }
            for name in &w.volumes {
                if copied.contains(name) {
                    continue;
                }
                // Docker's volume-create is idempotent. Verify our label after creation
                // to catch a concurrent user-created volume before writing its data.
                let mut args = vec![
                    "volume".into(),
                    "create".into(),
                    "--label".into(),
                    format!("{LABEL}={job}"),
                ];
                for (k, v) in plan.volumes[name]["Labels"]
                    .as_object()
                    .into_iter()
                    .flatten()
                {
                    if k != LABEL && k != "com.docker.volume.anonymous" {
                        args.extend([
                            "--label".into(),
                            format!("{k}={}", v.as_str().unwrap_or("")),
                        ]);
                    }
                }
                args.push(name.clone());
                call(
                    &plan.target,
                    &args.iter().map(String::as_str).collect::<Vec<_>>(),
                    stop,
                )?;
                if one(&plan.target, "volume", name, stop)?["Labels"][LABEL] != job {
                    return Err(format!(
                        "Volume {name} was created by another operation; nothing was copied into it."
                    ));
                }
                receipt["volumes"].as_array_mut().unwrap().push(json!(name));
                save_receipt(&jobdir, &receipt)?;
            }
            let args = create_args(w, &tag, &job);
            let id = call(
                &plan.target,
                &args.iter().map(String::as_str).collect::<Vec<_>>(),
                stop,
            )?;
            let id = String::from_utf8_lossy(&id).trim().to_owned();
            crate::docker::validate_container_id(&id)?;
            receipt["target_ids"]
                .as_array_mut()
                .unwrap()
                .push(json!(id));
            receipt["stage"] = json!(format!("copy volumes for {}", w.name));
            save_receipt(&jobdir, &receipt)?;
            for m in mounts(&w.inspect).filter(|m| value(m, "Type") == "volume") {
                let name = value(m, "Name");
                if copied.contains(name) {
                    continue;
                }
                let dst = value(m, "Destination");
                let archive = tempfile::tempfile_in(&jobdir).map_err(|e| e.to_string())?;
                let mut cmd = command(&plan.source);
                cmd.args(["cp", "-a", &format!("{}:{dst}", w.id), "-"]);
                progress.capture_to_file(
                    cmd,
                    archive.try_clone().map_err(|e| e.to_string())?,
                    TRANSFER,
                    stop,
                )?;
                let expected =
                    archive_fingerprint(archive.try_clone().map_err(|e| e.to_string())?, stop)?;
                let mut archive = archive;
                archive
                    .seek(SeekFrom::Start(0))
                    .map_err(|e| e.to_string())?;
                let mut cmd = command(&plan.target);
                let parent = dst
                    .rsplit_once('/')
                    .map(|(p, _)| if p.is_empty() { "/" } else { p })
                    .ok_or("Invalid mount destination.")?;
                cmd.args(["cp", "-a", "-", &format!("{id}:{parent}")]);
                progress.capture_with_input(cmd, Stdio::from(archive), TRANSFER, stop)?;
                let verify = tempfile::tempfile_in(&jobdir).map_err(|e| e.to_string())?;
                let mut cmd = command(&plan.target);
                cmd.args(["cp", "-a", &format!("{id}:{dst}"), "-"]);
                progress.capture_to_file(
                    cmd,
                    verify.try_clone().map_err(|e| e.to_string())?,
                    TRANSFER,
                    stop,
                )?;
                if archive_fingerprint(verify, stop)? != expected {
                    return Err(format!(
                        "Volume {name} verification failed. Both copies were retained; do not start the imported container."
                    ));
                }
                copied.insert(name.to_owned());
            }
            // Remove only our temporary source tag. Keep all original containers/images.
            call(&plan.source, &["image", "rm", &tag], stop)?;
        }
        let volume_set: BTreeSet<_> = selected.iter().flat_map(|w| w.volumes.iter()).collect();
        for v in containers(&plan.source, stop)? {
            if v["State"]["Running"] == true
                && (selection.ids.contains(value(&v, "Id"))
                    || volume_names(&v).iter().any(|n| volume_set.contains(n)))
            {
                return Err("A source container started during import. The copy cannot be considered consistent; keep it stopped and review both copies.".into());
            }
        }
        receipt["stage"] = json!("complete; imported containers are stopped");
        save_receipt(&jobdir, &receipt)?;
        Ok(Imported {
            names: selected.iter().map(|w| w.name.clone()).collect(),
            receipt: jobdir.join("receipt.json"),
        })
    })();
    result.map_err(|error:String| {
        // No destructive rollback: a user may have started a destination via another client.
        receipt["interrupted"]=json!(true); let _=save_receipt(&jobdir,&receipt);
        format!("{error}\nOriginal containers and volumes were retained. Originals may be stopped; imported copies may be incomplete. Review them before starting either copy. Recovery receipt: {}",jobdir.join("receipt.json").display())
    })
}

// A connection belongs to this operation, not a background service. Keeping
// it open prevents an idle engine exit while Docker Desktop snapshots an image.
struct ImportLease(std::process::Child);
impl ImportLease {
    fn new(endpoint: &Endpoint) -> Result<Self, String> {
        command(endpoint)
            .args(["events", "--filter", "type=container"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(Self)
            .map_err(|e| format!("Cannot hold the import connection: {e}"))
    }
}
impl Drop for ImportLease {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn saved_config_id(file: &mut File, tag: &str) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut manifest = None;
    for entry in tar::Archive::new(&mut *file)
        .entries_with_seek()
        .map_err(|e| e.to_string())?
    {
        let mut entry = entry.map_err(|e| e.to_string())?;
        if entry.path().map_err(|e| e.to_string())?.as_ref() == Path::new("manifest.json") {
            if manifest.is_some() || entry.size() > 1024 * 1024 {
                return Err("Invalid snapshot manifest.".into());
            }
            let mut data = Vec::new();
            entry.read_to_end(&mut data).map_err(|e| e.to_string())?;
            manifest = Some(
                serde_json::from_slice::<Value>(&data).map_err(|_| "Invalid snapshot manifest.")?,
            );
        }
    }
    let manifest = manifest.ok_or("Snapshot manifest missing.")?;
    let docs = manifest
        .as_array()
        .filter(|a| a.len() == 1)
        .ok_or("Snapshot must contain exactly one image.")?;
    let config = docs[0]["Config"]
        .as_str()
        .ok_or("Snapshot config missing.")?;
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut id = None;
    for entry in tar::Archive::new(&mut *file)
        .entries_with_seek()
        .map_err(|e| e.to_string())?
    {
        let mut entry = entry.map_err(|e| e.to_string())?;
        if entry.path().map_err(|e| e.to_string())?.as_ref() == Path::new(config) {
            if id.is_some() || entry.size() > 16 * 1024 * 1024 {
                return Err("Invalid snapshot configuration.".into());
            }
            let mut data = Vec::new();
            entry.read_to_end(&mut data).map_err(|e| e.to_string())?;
            id = Some(format!("sha256:{:x}", Sha256::digest(&data)));
        }
    }
    let id = id.ok_or("Snapshot configuration missing.")?;
    crate::image_archive::verify_export(file, &id, &[tag.to_owned()])?;
    Ok(id)
}

// Verify contents, numeric ownership, mode and links without loading file data
// into memory. Reject special files; these need an application-specific backup.
type VolumeFingerprint = BTreeMap<PathBuf, (u32, u64, u64, Vec<u8>)>;
fn archive_fingerprint(mut file: File, stop: &AtomicBool) -> Result<VolumeFingerprint, String> {
    use sha2::{Digest, Sha256};
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut archive = tar::Archive::new(file);
    let mut entries = BTreeMap::new();
    let mut links = BTreeMap::new();
    let mut regular = BTreeSet::new();
    for entry in archive.entries().map_err(|e| e.to_string())? {
        if stop.load(Ordering::Acquire) {
            return Err("Import stopped.".into());
        }
        let mut e = entry.map_err(|e| e.to_string())?;
        let path = e
            .path()
            .map_err(|e| e.to_string())?
            .components()
            .filter(|c| *c != std::path::Component::CurDir)
            .collect::<PathBuf>();
        if path.is_absolute()
            || path
                .components()
                .any(|c| c == std::path::Component::ParentDir)
        {
            return Err("Volume archive contains an unsafe path.".into());
        }
        let header = e.header();
        let kind = header.entry_type();
        let meta = (
            header.mode().map_err(|e| e.to_string())? & 0o7777,
            header.uid().map_err(|e| e.to_string())?,
            header.gid().map_err(|e| e.to_string())?,
        );
        let mut digest = Sha256::new();
        if kind.is_file() {
            regular.insert(path.clone());
            digest.update(b"file:");
            let mut buf = [0u8; 65536];
            loop {
                if stop.load(Ordering::Acquire) {
                    return Err("Import stopped.".into());
                }
                let n = e.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                digest.update(&buf[..n]);
            }
        } else if kind.is_symlink() {
            digest.update(b"symlink:");
            digest.update(e.link_name_bytes().ok_or("Missing symlink target.")?);
        } else if kind.is_dir() {
            digest.update(b"directory");
        } else if kind.is_hard_link() {
            let target = e
                .link_name()
                .map_err(|e| e.to_string())?
                .ok_or("Missing hardlink target.")?
                .components()
                .filter(|c| *c != std::path::Component::CurDir)
                .collect::<PathBuf>();
            links.insert(path.clone(), target);
        } else {
            return Err(
                "This volume contains special files; use an application-specific backup.".into(),
            );
        }
        if entries
            .insert(path, (meta.0, meta.1, meta.2, digest.finalize().to_vec()))
            .is_some()
        {
            return Err("Volume archive contains duplicate entries.".into());
        }
        if entries.len() > 1_000_000 {
            return Err(
                "Volume has more than one million entries; use an application-specific backup."
                    .into(),
            );
        }
    }
    let mut groups = BTreeMap::<PathBuf, BTreeSet<PathBuf>>::new();
    for (path, target) in &links {
        let mut root = target;
        let mut visited = BTreeSet::from([path]);
        while let Some(next) = links.get(root) {
            if stop.load(Ordering::Acquire) {
                return Err("Import stopped.".into());
            }
            if !visited.insert(root) {
                return Err("Cyclic volume hardlink.".into());
            }
            root = next;
        }
        if !regular.contains(root) {
            return Err("Unresolved volume hardlink.".into());
        }
        let group = groups.entry(root.clone()).or_default();
        group.insert(root.clone());
        group.insert(path.clone());
    }
    // Smol's archive encoder emits each hard-linked name as a regular file.
    // Compare logical files here; live migration tests check inode preservation.
    for (root, group) in groups {
        let content = entries[&root].3.clone();
        for path in group {
            entries.get_mut(&path).unwrap().3 = content.clone();
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a local source engine and an isolated smol context with caller-owned fixtures"]
    fn import_owned_desktop_fixture() {
        let name = std::env::var("STUDIO_MIGRATION_FIXTURE").expect("set an owned container name");
        assert!(name.starts_with("studio-migration-"));
        let stop = AtomicBool::new(false);
        let source = match std::env::var("STUDIO_MIGRATION_SOURCE").as_deref() {
            Ok("orbstack") => Source::OrbStack,
            Ok("desktop-linux") | Err(std::env::VarError::NotPresent) => Source::DockerDesktop,
            _ => panic!("unknown migration source"),
        };
        let plan = scan_source(source, &stop).expect("scan");
        let names: Vec<_> = name.split(',').map(str::to_owned).collect();
        let mut ids = BTreeSet::new();
        for name in &names {
            assert!(name.starts_with("studio-migration-"));
            let w = plan
                .workloads
                .iter()
                .find(|w| &w.name == name)
                .expect("fixture found");
            assert!(w.blockers.is_empty(), "{:?}", w.blockers);
            ids.insert(w.id.clone());
        }
        let imported = apply(
            &Selection {
                plan: Arc::new(plan),
                ids,
            },
            &Progress::new(|| {}),
            &stop,
        )
        .expect("import");
        assert_eq!(
            imported.names.into_iter().collect::<BTreeSet<_>>(),
            names.into_iter().collect()
        );
        println!("Receipt: {}", imported.receipt.display());
    }
    fn sample() -> Value {
        json!({"Id":"abc123", "Name":"/database","Config":{"Image":"postgres:16"},"HostConfig":{"NetworkMode":"bridge","Runtime":"runc","IpcMode":"private","CgroupnsMode":"private","ConsoleSize":[0,0],"LogConfig":{"Type":"local","Config":{}}},"State":{"Running":true},"Mounts":[{"Type":"volume","Name":"database","Destination":"/data","RW":true}]})
    }
    #[test]
    fn rejects_features_instead_of_silently_dropping_them() {
        let mut v = sample();
        assert!(unsupported(&v).is_empty());
        for key in ["Privileged", "AutoRemove", "PublishAllPorts"] {
            v["HostConfig"][key] = json!(true);
            assert!(unsupported(&v).iter().any(|e| e.contains(key)));
            v["HostConfig"][key] = json!(false);
        }
        v["HostConfig"]["NetworkMode"] = json!("host");
        assert!(!unsupported(&v).is_empty());
        v["HostConfig"]["NetworkMode"] = json!("bridge");
        v["HostConfig"]["NewDockerFeature"] = json!({"enabled":true});
        assert!(!unsupported(&v).is_empty());
    }
    #[test]
    fn shared_running_volume_users_must_be_selected() {
        let w = Workload {
            id: "abc123".into(),
            name: "db".into(),
            image: "postgres".into(),
            project: None,
            running: true,
            volumes: vec!["data".into()],
            binds: 0,
            blockers: vec![],
            inspect: sample(),
        };
        let mut other = w.clone();
        other.id = "def456".into();
        other.name = "worker".into();
        let ep = Endpoint {
            host: "unix:///tmp/socket".into(),
            id: "engine".into(),
            arch: "aarch64".into(),
        };
        let mut selection = Selection {
            plan: Arc::new(Plan {
                source_kind: Source::DockerDesktop,
                workloads: vec![w, other],
                source: ep.clone(),
                target: ep,
                volumes: BTreeMap::new(),
                networks: BTreeMap::new(),
            }),
            ids: BTreeSet::from(["abc123".into()]),
        };
        assert!(selection.problems().iter().any(|p| p.contains("worker")));
        selection.ids.insert("def456".into());
        assert!(selection.problems().is_empty());
    }
    #[test]
    fn create_preserves_arguments_without_shell_interpolation() {
        let mut v = sample();
        v["Config"]["Hostname"] = json!("db");
        v["HostConfig"]["NanoCpus"] = json!(1_500_000_000u64);
        v["HostConfig"]["LogConfig"] =
            json!({"Type":"json-file","Config":{"max-file":"5","max-size":"20m"}});
        assert!(unsupported(&v).is_empty());
        v["HostConfig"]["PortBindings"] =
            json!({"5432/tcp":[{"HostIp":"127.0.0.1","HostPort":"55432"}]});
        let w = Workload {
            id: "abc123".into(),
            name: "db".into(),
            image: "postgres".into(),
            project: None,
            running: false,
            volumes: vec!["database".into()],
            binds: 0,
            blockers: vec![],
            inspect: v,
        };
        let args = create_args(&w, "smol-import/job:0", "job");
        assert!(args.windows(2).any(|a| a == ["--cpus", "1.500000000"]));
        assert!(args.windows(2).any(|a| a == ["--log-driver", "json-file"]));
        assert!(args.windows(2).any(|a| a == ["--log-opt", "max-file=5"]));
        assert!(args.windows(2).any(|a| a == ["--log-opt", "max-size=20m"]));
        assert!(
            args.windows(2)
                .any(|a| a == ["--publish", "127.0.0.1:55432:5432/tcp"])
        );
        assert!(args.iter().any(|a| a.contains("volume-nocopy")));
        assert_eq!(args.last().unwrap(), "smol-import/job:0");
    }
    #[test]
    fn saved_image_identity_uses_configuration_bytes() {
        use sha2::{Digest, Sha256};
        let config = br#"{"architecture":"arm64","config":{"Cmd":["true"]}}"#;
        let expected = format!("sha256:{:x}", Sha256::digest(config));
        let mut tar = tar::Builder::new(tempfile::tempfile().unwrap());
        let manifest=serde_json::to_vec(&json!([{"Config":"blobs/sha256/config","Layers":["layer.tar"],"RepoTags":["smol-import/fixture:0"]}])).unwrap();
        for (name, bytes) in [
            ("manifest.json", manifest.as_slice()),
            ("blobs/sha256/config", config.as_slice()),
            ("layer.tar", b"".as_slice()),
        ] {
            let mut h = tar::Header::new_gnu();
            h.set_mode(0o600);
            h.set_size(bytes.len() as u64);
            h.set_cksum();
            tar.append_data(&mut h, name, bytes).unwrap();
        }
        let mut file = tar.into_inner().unwrap();
        assert_eq!(
            saved_config_id(&mut file, "smol-import/fixture:0").unwrap(),
            expected
        );
        assert!(saved_config_id(&mut file, "different-tag:0").is_err());
    }
    #[test]
    fn verification_normalizes_hardlink_archive_encoding() {
        fn archive(reverse: bool, linked: bool) -> File {
            let mut a = tar::Builder::new(tempfile::tempfile().unwrap());
            let (first, second) = if reverse { ("b", "a") } else { ("a", "b") };
            let mut h = tar::Header::new_gnu();
            h.set_mode(0o600);
            h.set_uid(999);
            h.set_gid(999);
            h.set_size(4);
            h.set_cksum();
            a.append_data(&mut h, first, &b"data"[..]).unwrap();
            if linked {
                h.set_entry_type(tar::EntryType::Link);
                h.set_size(0);
                h.set_link_name(first).unwrap();
                h.set_cksum();
                a.append_data(&mut h, second, std::io::empty()).unwrap();
            } else {
                a.append_data(&mut h, second, &b"data"[..]).unwrap();
            }
            a.into_inner().unwrap()
        }
        let stop = AtomicBool::new(false);
        let linked = archive_fingerprint(archive(false, true), &stop).unwrap();
        assert_eq!(
            linked,
            archive_fingerprint(archive(true, true), &stop).unwrap()
        );
        assert_eq!(
            linked,
            archive_fingerprint(archive(false, false), &stop).unwrap()
        );
    }
    #[test]
    fn volume_verification_checks_ownership_and_contents() {
        fn archive(uid: u64, body: &[u8]) -> File {
            let file = tempfile::tempfile().unwrap();
            let mut a = tar::Builder::new(file);
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(0o600);
            h.set_uid(uid);
            h.set_gid(999);
            h.set_cksum();
            a.append_data(&mut h, "./db/data", body).unwrap();
            a.into_inner().unwrap()
        }
        let stop = AtomicBool::new(false);
        let original = archive_fingerprint(archive(999, b"database"), &stop).unwrap();
        assert_eq!(
            original,
            archive_fingerprint(archive(999, b"database"), &stop).unwrap()
        );
        assert_ne!(
            original,
            archive_fingerprint(archive(0, b"database"), &stop).unwrap()
        );
        assert_ne!(
            original,
            archive_fingerprint(archive(999, b"changed"), &stop).unwrap()
        );
    }
}
