use super::{
    Snapshot, Sources,
    file::{Locks, Source},
    private::{self, Store},
    yaml,
};
use crate::runtime::Runtime;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::Write,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use yaml_edit::YamlValue;
use zeroize::Zeroizing;

const OWNER: &str = "studio.smolmachines.com/managed-cluster";
const CHANGED: &str =
    "Host kubeconfig changed during setup. Refresh and choose Use with kubectl again.";
const INVALID: &str =
    "The runtime returned an invalid local-cluster kubeconfig; host contexts were preserved.";

struct Credentials {
    server: String,
    ca: String,
    certificate: String,
    key: Zeroizing<Vec<u8>>,
}
impl Credentials {
    fn parse(bytes: &[u8], name: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        let expected = format!("smol-{name}");
        if value["apiVersion"] != "v1"
            || value["kind"] != "Config"
            || value["current-context"] != expected
        {
            return Err(INVALID.into());
        }
        for field in ["contexts", "users", "clusters"] {
            let rows = value[field].as_array().ok_or(INVALID)?;
            if rows.len() != 1 || rows[0]["name"] != expected {
                return Err(INVALID.into());
            }
        }
        if value["contexts"][0]["context"]["cluster"] != expected
            || value["contexts"][0]["context"]["user"] != expected
        {
            return Err(INVALID.into());
        }
        let cluster = &value["clusters"][0]["cluster"];
        let user = &value["users"][0]["user"];
        let server = cluster["server"].as_str().ok_or(INVALID)?;
        let address = reqwest::Url::parse(server).map_err(|_| INVALID)?;
        if address.scheme() != "https"
            || address.host_str() != Some("127.0.0.1")
            || !address.username().is_empty()
            || address.password().is_some()
            || address.query().is_some()
            || address.fragment().is_some()
            || address.path() != "/"
            || address.port().is_none_or(|p| p == 0)
        {
            return Err(INVALID.into());
        }
        let data = |value: &Value| -> Result<(String, Zeroizing<Vec<u8>>), String> {
            let text = value
                .as_str()
                .filter(|v| !v.is_empty() && v.len() <= 192 * 1024)
                .ok_or(INVALID)?;
            Ok((
                text.into(),
                Zeroizing::new(STANDARD.decode(text).map_err(|_| INVALID)?),
            ))
        };
        let (ca, ca_bytes) = data(&cluster["certificate-authority-data"])?;
        let (certificate, cert_bytes) = data(&user["client-certificate-data"])?;
        let (_, key) = data(&user["client-key-data"])?;
        for bytes in [&ca_bytes, &cert_bytes] {
            let (_, pem) = x509_parser::pem::parse_x509_pem(bytes).map_err(|_| INVALID)?;
            pem.parse_x509().map_err(|_| INVALID)?;
        }
        // Only certificate authentication from the dedicated Smol export is accepted.
        if [
            "exec",
            "auth-provider",
            "token",
            "tokenFile",
            "username",
            "password",
        ]
        .iter()
        .any(|k| user.get(k).is_some())
        {
            return Err(INVALID.into());
        }
        validate_key(&key, &cert_bytes)?;
        Ok(Self {
            server: server.into(),
            ca,
            certificate,
            key,
        })
    }
}

fn validate_key(pem: &[u8], certificate: &[u8]) -> Result<(), String> {
    use rustls::pki_types::{
        PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer,
    };
    let text = std::str::from_utf8(pem).map_err(|_| INVALID)?;
    let mut key = None;
    for label in ["PRIVATE KEY", "RSA PRIVATE KEY", "EC PRIVATE KEY"] {
        if let Some(data) = text
            .trim()
            .strip_prefix(&format!("-----BEGIN {label}-----"))
            .and_then(|s| s.strip_suffix(&format!("-----END {label}-----")))
        {
            let body = Zeroizing::new(
                data.chars()
                    .filter(|c| !c.is_ascii_whitespace())
                    .collect::<String>(),
            );
            let bytes = STANDARD.decode(body.as_bytes()).map_err(|_| INVALID)?;
            key = Some(match label {
                "PRIVATE KEY" => PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(bytes)),
                "RSA PRIVATE KEY" => PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(bytes)),
                _ => PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(bytes)),
            });
            break;
        }
    }
    let signing = rustls::crypto::ring::sign::any_supported_type(&key.ok_or(INVALID)?)
        .map_err(|_| INVALID)?;
    let (_, pem) = x509_parser::pem::parse_x509_pem(certificate).map_err(|_| INVALID)?;
    let cert = pem.parse_x509().map_err(|_| INVALID)?;
    if signing
        .public_key()
        .is_none_or(|public| public.as_ref() != cert.public_key().raw)
    {
        return Err(INVALID.into());
    }
    Ok(())
}

#[derive(Clone)]
struct Identity {
    base: String,
    id: String,
}
impl Identity {
    fn local(store: &Store, runtime: &Runtime, name: &str) -> Result<Self, String> {
        crate::kubernetes::cluster_name(name)?;
        let resource = crate::app_routes::Resource::local(runtime, name, 0)?;
        let data = serde_json::to_vec(&(store.identifier()?, resource))
            .map_err(|_| "Cannot identify the local cluster.")?;
        Ok(Self {
            base: format!("smol-{name}"),
            id: format!("{:x}", Sha256::digest(data)),
        })
    }
    fn marker(&self) -> Value {
        json!({"name":OWNER,"extension":{"version":1,"owner":self.id}})
    }
    fn owns(&self, value: &YamlValue) -> bool {
        value
            .as_mapping()
            .and_then(|m| m.get("extensions"))
            .and_then(YamlValue::as_sequence)
            .is_some_and(|items| {
                items.iter().any(|item| {
                    let Some(map) = item.as_mapping() else {
                        return false;
                    };
                    yaml::string(map.get("name")).ok() == Some(OWNER)
                        && map
                            .get("extension")
                            .and_then(YamlValue::as_mapping)
                            .and_then(|v| v.get("version"))
                            .and_then(YamlValue::to_i64)
                            == Some(1)
                        && map
                            .get("extension")
                            .and_then(YamlValue::as_mapping)
                            .and_then(|v| v.get("owner"))
                            .and_then(YamlValue::as_str)
                            == Some(self.id.as_str())
                })
            })
    }
}
type Entries = BTreeMap<(String, String), YamlValue>;
fn entries(files: &[Source]) -> Result<Entries, String> {
    let mut result = BTreeMap::new();
    for file in files {
        let (_, value) = yaml::parse(&file.text)?;
        for kind in ["contexts", "clusters", "users"] {
            if let Some(items) = value
                .as_mapping()
                .unwrap()
                .get(kind)
                .and_then(YamlValue::as_sequence)
            {
                for item in items {
                    let item = item.as_mapping().ok_or(INVALID)?;
                    let name = yaml::string(item.get("name"))?;
                    result
                        .entry((kind.into(), name.into()))
                        .or_insert_with(|| YamlValue::Mapping(item.clone()));
                }
            }
        }
    }
    Ok(result)
}
fn body<'a>(entry: &'a YamlValue, kind: &str) -> Option<&'a YamlValue> {
    entry.as_mapping()?.get(match kind {
        "contexts" => "context",
        "clusters" => "cluster",
        _ => "user",
    })
}
fn choose_name(entries: &Entries, identity: &Identity) -> Result<String, String> {
    let candidates = [
        identity.base.clone(),
        format!("{}-{}", identity.base, &identity.id[..8]),
    ];
    for wanted in [true, false] {
        for name in &candidates {
            let present: Vec<_> = ["contexts", "clusters", "users"]
                .into_iter()
                .filter_map(|kind| {
                    entries
                        .get(&(kind.into(), name.clone()))
                        .map(|value| (kind, value))
                })
                .collect();
            if wanted
                && !present.is_empty()
                && present
                    .iter()
                    .all(|(kind, value)| body(value, kind).is_some_and(|v| identity.owns(v)))
                || !wanted && present.is_empty()
            {
                return Ok(name.clone());
            }
        }
    }
    Err("The cluster's host context names are already used by other configurations; those entries were preserved.".into())
}
fn from_json(value: Value) -> Result<YamlValue, String> {
    let text = serde_json::to_string(&value).map_err(|_| INVALID)?;
    Ok(yaml::parse(&text)?.1)
}

fn updates(
    existing: &Entries,
    identity: &Identity,
    name: &str,
    credentials: &Credentials,
    key: &Path,
) -> Result<Entries, String> {
    let key = key
        .to_str()
        .ok_or("The private key path cannot be represented in kubeconfig.")?;
    let mut result = BTreeMap::new();
    for (kind, noun, changes) in [
        (
            "clusters",
            "cluster",
            json!({"server":credentials.server,"certificate-authority-data":credentials.ca}),
        ),
        (
            "users",
            "user",
            json!({"client-certificate-data":credentials.certificate,"client-key":key}),
        ),
        ("contexts", "context", json!({"cluster":name,"user":name})),
    ] {
        let mut entry = if let Some(entry) = existing.get(&(kind.into(), name.into())) {
            entry.clone()
        } else {
            from_json(json!({"name":name,(noun):{"extensions":[identity.marker()]}}))?
        };
        let target = entry
            .as_mapping_mut()
            .and_then(|m| m.get_mut(noun))
            .and_then(YamlValue::as_mapping_mut)
            .ok_or(INVALID)?;
        if kind == "users"
            && [
                "exec",
                "auth-provider",
                "token",
                "tokenFile",
                "username",
                "password",
                "client-key-data",
            ]
            .iter()
            .any(|k| target.contains_key(*k))
        {
            return Err(
                "The managed Kubernetes sign-in was changed outside Studio; it was preserved."
                    .into(),
            );
        }
        let values = from_json(changes)?;
        target.extend(values.as_mapping().unwrap().clone());
        // The dedicated export always embeds its CA and client certificate.
        if kind == "clusters" {
            target.remove("certificate-authority");
            target.remove("insecure-skip-tls-verify");
        }
        if kind == "users" {
            target.remove("client-certificate");
        }
        result.insert((kind.into(), name.into()), entry);
    }
    Ok(result)
}

fn register(
    sources: &Sources,
    reviewed: &Snapshot,
    store: &Store,
    identity: &Identity,
    credentials: &Credentials,
    select: bool,
    cancel: &AtomicBool,
) -> Result<Snapshot, String> {
    if sources != &reviewed.sources {
        return Err(CHANGED.into());
    }
    let files = sources.read()?;
    if sources.snapshot(&files)?.revision != reviewed.revision {
        return Err(CHANGED.into());
    }
    let existing = entries(&files)?;
    let name = choose_name(&existing, identity)?;
    let _locks = Locks::acquire(&sources.paths, &files)?;
    let key = store.key(&credentials.key)?;
    let updates = updates(&existing, identity, &name, credentials, &key)?;
    let destination = files.first();
    let text = yaml::register(
        destination
            .map(|f| f.text.as_str())
            .unwrap_or("apiVersion: v1\nkind: Config\n"),
        &updates,
        select.then_some(name.as_str()),
    )?;
    let stage = if let Some(destination) = destination {
        destination.stage(&text)?
    } else {
        let path = sources
            .paths
            .last()
            .ok_or("No kubeconfig destination is configured.")?;
        let mut stage = tempfile::NamedTempFile::new_in(path.parent().ok_or(INVALID)?)
            .map_err(|_| "Cannot stage the host kubeconfig.")?;
        private::protect(stage.path())?;
        stage
            .write_all(text.as_bytes())
            .and_then(|_| stage.as_file().sync_all())
            .map_err(|_| "Cannot write the host kubeconfig.")?;
        stage
    };
    if cancel.load(Ordering::Acquire) {
        return Err("Kubernetes host setup stopped; host contexts were preserved.".into());
    }
    if sources.load()?.revision != reviewed.revision {
        return Err(CHANGED.into());
    }
    if let Some(destination) = destination {
        destination.replace(stage)?;
    } else {
        stage
            .persist_noclobber(sources.paths.last().unwrap())
            .map_err(|_| CHANGED)?;
    }
    sources.load()
}

pub(crate) fn use_cluster(
    runtime: &Runtime,
    name: &str,
    cancel: &AtomicBool,
) -> Result<Snapshot, String> {
    let sources = Sources::host()?;
    let reviewed = sources.load()?;
    let store = Store::host()?;
    let identity = Identity::local(&store, runtime, name)?;
    let credentials = export(runtime, name, &store, cancel)?;
    // Explicit host setup also makes the bundled client available in new
    // terminals; existing user-managed binaries and profiles remain protected.
    let bundle = crate::docker_cli::bundled_directory()
        .ok_or("This Studio installation is missing its bundled Kubernetes client.")?;
    let home = directories::BaseDirs::new().ok_or("Cannot locate your terminal tools.")?;
    if cancel.load(Ordering::Acquire) {
        return Err("Kubernetes host setup stopped.".into());
    }
    crate::shell_tools::install_kubectl(&bundle, home.home_dir())?;
    register(
        &sources,
        &reviewed,
        &store,
        &identity,
        &credentials,
        true,
        cancel,
    )
}

// Starting an already registered cluster can change its forwarded API port.
// Repair only entries owned by this installation, without selecting a context.
pub(crate) fn refresh_cluster(
    runtime: &Runtime,
    name: &str,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let Some(store) = Store::existing_host()? else {
        return Ok(());
    };
    let identity = Identity::local(&store, runtime, name)?;
    let sources = Sources::host()?;
    let reviewed = sources.load()?;
    let existing = entries(&sources.read()?)?;
    if !existing
        .iter()
        .any(|((kind, _), value)| body(value, kind).is_some_and(|b| identity.owns(b)))
    {
        return Ok(());
    }
    let name_in_config = choose_name(&existing, &identity)?;
    if !existing.iter().any(|((kind, name), value)| {
        name == &name_in_config && body(value, kind).is_some_and(|b| identity.owns(b))
    }) {
        return Err("The registered cluster entries were changed outside Studio; choose Use with kubectl to review host access.".into());
    }
    let credentials = export(runtime, name, &store, cancel)?;
    register(
        &sources,
        &reviewed,
        &store,
        &identity,
        &credentials,
        false,
        cancel,
    )?;
    Ok(())
}

fn export(
    runtime: &Runtime,
    name: &str,
    store: &Store,
    cancel: &AtomicBool,
) -> Result<Credentials, String> {
    let before = crate::kubernetes::ready_cluster(runtime, name, cancel)?;
    let directory = store.temporary()?;
    let export = directory.path().join("config.json");
    let mut command = runtime.command_args(
        ["kubernetes", "kubeconfig", name, "--output"]
            .into_iter()
            .map(Into::into)
            .chain(Some(export.as_os_str().to_owned()))
            .collect(),
    )?;
    crate::runtime::capture(&mut command, Duration::from_secs(30), 64 * 1024, cancel)
        .map_err(|_| "The runtime could not export this cluster's credentials. Check that the cluster is ready and try again.")?;
    let credentials = Credentials::parse(&private::read(&export)?, name)?;
    let after = crate::kubernetes::ready_cluster(runtime, name, cancel)?;
    let endpoint = before
        .endpoints
        .get("api")
        .and_then(|s| reqwest::Url::parse(s).ok());
    if before != after || endpoint != reqwest::Url::parse(&credentials.server).ok() {
        return Err("The cluster changed during setup; host contexts were preserved. Refresh and try again.".into());
    }
    Ok(credentials)
}

#[cfg(test)]
mod tests;

mod removal;
pub(crate) use removal::remove_cluster;
