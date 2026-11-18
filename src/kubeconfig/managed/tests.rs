use super::*;
use std::{fs, path::PathBuf};

#[cfg(unix)]
mod live;
mod removal;

fn credentials() -> Credentials {
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec!["localhost".into()])
        .unwrap()
        .self_signed(&key)
        .unwrap();
    let pem = |name: &str, bytes: &[u8]| {
        format!(
            "-----BEGIN {name}-----\n{}\n-----END {name}-----\n",
            STANDARD.encode(bytes)
        )
    };
    let cert = STANDARD.encode(pem("CERTIFICATE", cert.der()).as_bytes());
    let value = json!({"apiVersion":"v1","kind":"Config","current-context":"smol-dev",
        "contexts":[{"name":"smol-dev","context":{"cluster":"smol-dev","user":"smol-dev"}}],
        "clusters":[{"name":"smol-dev","cluster":{"server":"https://127.0.0.1:16443","certificate-authority-data":cert}}],
        "users":[{"name":"smol-dev","user":{"client-certificate-data":cert,"client-key-data":STANDARD.encode(pem("PRIVATE KEY",&key.serialize_der()).as_bytes())}}]});
    Credentials::parse(&serde_json::to_vec(&value).unwrap(), "dev").unwrap()
}
struct Fixture {
    _dir: tempfile::TempDir,
    sources: Sources,
    store: Store,
    identity: Identity,
    path: PathBuf,
}
impl Fixture {
    fn new(text: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".kube/config");
        if let Some(text) = text {
            fs::create_dir(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
        }
        let sources = Sources::from_environment(None, path.clone(), dir.path().into()).unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        Self {
            _dir: dir,
            sources,
            store,
            identity: Identity {
                base: "smol-dev".into(),
                id: "1".repeat(64),
            },
            path,
        }
    }
    fn apply(&self, credentials: &Credentials, select: bool) -> Snapshot {
        register(
            &self.sources,
            &self.sources.load().unwrap(),
            &self.store,
            &self.identity,
            credentials,
            select,
            &AtomicBool::new(false),
        )
        .unwrap()
    }
}

#[test]
fn registration_keeps_private_key_out_of_shared_config_and_preserves_comments() {
    let f = Fixture::new(Some(
        "# Host config\napiVersion: v1\nkind: Config\ncurrent-context: prod # chosen\ncontexts:\n- name: prod\n  context: {cluster: production, user: admin}\nusers:\n- name: admin\n  user: {exec: {command: do-not-run}} # untouched\n",
    ));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&f.path, fs::Permissions::from_mode(0o644)).unwrap();
    }
    let credentials = credentials();
    let selected = f.apply(&credentials, true);
    assert_eq!(selected.current, "smol-dev");
    assert_eq!(selected.contexts.len(), 2);
    let text = fs::read_to_string(&f.path).unwrap();
    assert!(
        text.contains("# Host config") && text.contains("# untouched") && text.contains("# chosen")
    );
    assert!(!text.contains("PRIVATE KEY") && !text.contains("client-key-data"));
    let key = f.store.key(&credentials.key).unwrap();
    // Windows backslashes are escaped in YAML; compare the decoded path.
    let (_, config) = yaml::parse(&text).unwrap();
    let users = config.as_mapping().unwrap()["users"].as_sequence().unwrap();
    let user = users
        .iter()
        .find(|user| user.as_mapping().unwrap()["name"].as_str() == Some("smol-dev"))
        .unwrap();
    let referenced_key = user.as_mapping().unwrap()["user"].as_mapping().unwrap()["client-key"]
        .as_str()
        .unwrap();
    assert_eq!(Path::new(referenced_key), key);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&f.path).unwrap().permissions().mode() & 0o777,
            0o644
        );
        assert_eq!(
            fs::metadata(key).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // Re-registration changes the port without stealing another selected context.
    f.sources
        .select(&selected.selection("prod").unwrap())
        .unwrap();
    let mut renewed = credentials;
    renewed.server = "https://127.0.0.1:26443".into();
    let after = f.apply(&renewed, false);
    assert_eq!(after.current, "prod");
    assert_eq!(after.contexts.len(), 2);
    assert!(fs::read_to_string(&f.path).unwrap().contains("26443"));
}

#[test]
fn first_registration_and_unowned_name_collision_are_safe_and_idempotent() {
    for text in [
        None,
        Some(
            "current-context: smol-dev\ncontexts:\n- name: smol-dev\n  context: {cluster: unrelated, user: external}\n",
        ),
    ] {
        let f = Fixture::new(text);
        let credentials = credentials();
        let first = f.apply(&credentials, true);
        let second = f.apply(&credentials, true);
        assert_eq!(first, second);
        assert_eq!(
            second.current,
            if text.is_none() {
                "smol-dev"
            } else {
                "smol-dev-11111111"
            }
        );
        if text.is_some() {
            assert!(fs::read_to_string(&f.path).unwrap().contains("unrelated"));
        }
    }
}

#[test]
fn stale_review_cancellation_and_external_auth_changes_preserve_host_files() {
    let f = Fixture::new(Some("# before\n"));
    let credentials = credentials();
    let reviewed = f.sources.load().unwrap();
    fs::write(&f.path, "# edited\n").unwrap();
    assert!(
        register(
            &f.sources,
            &reviewed,
            &f.store,
            &f.identity,
            &credentials,
            true,
            &AtomicBool::new(false)
        )
        .is_err()
    );
    let reviewed = f.sources.load().unwrap();
    assert!(
        register(
            &f.sources,
            &reviewed,
            &f.store,
            &f.identity,
            &credentials,
            true,
            &AtomicBool::new(true)
        )
        .is_err()
    );
    assert_eq!(fs::read_to_string(&f.path).unwrap(), "# edited\n");
    f.apply(&credentials, true);
    let text = fs::read_to_string(&f.path).unwrap();
    let (file, _) = yaml::parse(&text).unwrap();
    let user = file
        .document()
        .unwrap()
        .get("users")
        .unwrap()
        .as_sequence()
        .unwrap()
        .get(0)
        .unwrap();
    user.as_mapping()
        .unwrap()
        .get("user")
        .unwrap()
        .as_mapping()
        .unwrap()
        .set("exec", json_to_yaml(json!({"command":"external-auth"})));
    fs::write(&f.path, file.to_string()).unwrap();
    let before = fs::read(&f.path).unwrap();
    assert!(
        register(
            &f.sources,
            &f.sources.load().unwrap(),
            &f.store,
            &f.identity,
            &credentials,
            true,
            &AtomicBool::new(false)
        )
        .is_err()
    );
    assert_eq!(fs::read(&f.path).unwrap(), before);
}
fn json_to_yaml(value: Value) -> YamlValue {
    from_json(value).unwrap()
}

#[test]
fn registration_detaches_shared_lists_without_changing_their_other_uses() {
    let text = "contexts: &list\n- name: prod # keep this\n  context: &body {cluster: p, user: u}\nx-list: *list # keep alias comment\nx-body: *body\ncurrent-context: prod\n";
    let f = Fixture::new(Some(text));
    let original = yaml::parse(text).unwrap().1;
    f.apply(&credentials(), true);
    let output = fs::read_to_string(&f.path).unwrap();
    let actual = yaml::parse(&output).unwrap().1;
    for field in ["x-list", "x-body"] {
        let mut before = original.as_mapping().unwrap()[field].clone();
        let mut after = actual.as_mapping().unwrap()[field].clone();
        // Presentation differences do not change the original referenced values.
        super::super::yaml::normalize(&mut before);
        super::super::yaml::normalize(&mut after);
        assert_eq!(before, after);
    }
    assert!(output.contains("# keep this") && output.contains("# keep alias comment"));
}

#[test]
fn registration_preserves_shared_tags_merges_and_redefined_anchors() {
    for text in [
        "contexts: &list [{name: prod, context: &body {cluster: &name p, user: u}}]\nx-copy: *list\nx-name: *name\nx-again: &name later\nx-later: *name\n",
        "contexts: &list !!seq [{name: prod, context: {cluster: p, user: u}}]\nx-copy: *list\n",
        "x-base: &base {cluster: p, user: u}\ncontexts: &list [{name: prod, context: {<<: *base, namespace: development}}]\nx-copy: *list\n",
        "# CRLF\r\ncontexts: [] # keep\r\ncurrent-context: ''\r\n",
        "{\"contexts\":[],\"users\":null,\"current-context\":\"\"}\n",
    ] {
        let f = Fixture::new(Some(text));
        f.apply(&credentials(), true);
        assert_eq!(f.sources.load().unwrap().current, "smol-dev");
    }
}

#[test]
#[ignore = "requires SMOL_TEST_KUBECTL; reads only disposable kubeconfigs and never contacts a cluster"]
fn official_kubectl_reads_registered_host_access() {
    let executable = std::env::var_os("SMOL_TEST_KUBECTL").expect("official kubectl path");
    let f = Fixture::new(None);
    f.apply(&credentials(), true);
    let output = std::process::Command::new(executable)
        .arg("--kubeconfig")
        .arg(&f.path)
        .args(["config", "view", "--raw", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let config: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(config["current-context"], "smol-dev");
    assert_eq!(
        config["clusters"][0]["cluster"]["server"],
        "https://127.0.0.1:16443"
    );
    assert!(
        config["users"][0]["user"]["client-key"]
            .as_str()
            .is_some_and(|p| Path::new(p).is_file())
    );
    assert!(config["users"][0]["user"].get("client-key-data").is_none());
}
