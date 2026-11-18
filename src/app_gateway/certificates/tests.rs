use super::*;
use std::{
    cell::{Cell, RefCell},
    io::{Cursor, Read, Write},
    rc::Rc,
};

#[derive(Clone, Default)]
struct Memory {
    secret: Rc<RefCell<Option<Zeroizing<Vec<u8>>>>>,
    unavailable: Rc<Cell<bool>>,
    save_failure: Rc<Cell<bool>>,
    writes: Rc<Cell<usize>>,
    reads: Rc<Cell<usize>>,
}
impl SecretStore for Memory {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
        self.reads.set(self.reads.get() + 1);
        if self.unavailable.get() {
            return Err(Error::StoreUnavailable);
        }
        Ok(self.secret.borrow().clone())
    }
    fn save(&self, bytes: &[u8]) -> Result<(), Error> {
        if self.save_failure.get() {
            return Err(Error::StoreUnavailable);
        }
        *self.secret.borrow_mut() = Some(Zeroizing::new(bytes.to_vec()));
        self.writes.set(self.writes.get() + 1);
        Ok(())
    }
}

#[test]
fn one_authorization_covers_probe_and_new_imported_app_addresses() {
    let store = Memory::default();
    // An existing key requires OS authorization; simulate Allow Once succeeding
    // for the first read and refusing any subsequent attempt.
    store.save(&generate().unwrap()).unwrap();
    let authority = Authority::open(Authorized::new(store.clone())).unwrap();
    store.unavailable.set(true);
    let root = authority.certificate_der().to_vec();
    for name in std::iter::once("trust-check.smol.localhost".to_string())
        .chain((0..24).map(|i| format!("imported-{i}.smol.localhost")))
    {
        let name = AppName::parse(&name).unwrap();
        let issued = authority.issue(&name).unwrap();
        handshake(Some(&root), issued, name.as_str()).unwrap();
    }
    assert_eq!(store.reads.get(), 1, "Allow must not lead to more prompts");
    assert_eq!(
        store.writes.get(),
        1,
        "No new persistent secret or ACL edit"
    );
    drop(authority);
    // Closing the authority releases authorization: the next session must ask.
    assert!(matches!(
        Authority::open(Authorized::new(store.clone())),
        Err(Error::StoreUnavailable)
    ));
    assert_eq!(store.reads.get(), 2);
}

#[test]
fn newly_saved_authority_does_not_immediately_read_keychain_again() {
    let store = Memory::default();
    let authority = Authority::open(Authorized::new(store.clone())).unwrap();
    store.unavailable.set(true);
    let name = AppName::parse("trust-check.smol.localhost").unwrap();
    handshake(
        Some(authority.certificate_der()),
        authority.issue(&name).unwrap(),
        name.as_str(),
    )
    .unwrap();
    assert_eq!(store.reads.get(), 1);
    assert_eq!(store.writes.get(), 1);
}

#[test]
fn denied_reads_and_failed_writes_do_not_create_authorization() {
    let store = Memory::default();
    let authorized = Authorized::new(store.clone());
    store.unavailable.set(true);
    assert!(matches!(authorized.load(), Err(Error::StoreUnavailable)));
    store.unavailable.set(false);
    let bytes = generate().unwrap();
    store.save_failure.set(true);
    assert!(matches!(
        authorized.save(&bytes),
        Err(Error::StoreUnavailable)
    ));
    assert!(authorized.load().unwrap().is_none());
    assert_eq!(store.writes.get(), 0);
    store.save_failure.set(false);
    authorized.save(&bytes).unwrap();
    store.unavailable.set(true);
    assert_eq!(
        authorized.load().unwrap().unwrap().as_slice(),
        bytes.as_slice()
    );
    assert_eq!(store.reads.get(), 2);
}

#[derive(Debug)]
struct Fixed(Arc<CertifiedKey>);
impl rustls::server::ResolvesServerCert for Fixed {
    fn resolve(&self, _: rustls::server::ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }
}

fn handshake(root: Option<&[u8]>, issued: Issued, name: &str) -> Result<(), rustls::Error> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    if let Some(root) = root {
        roots.add(CertificateDer::from(root.to_vec())).unwrap();
    }
    let client_config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let server_config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(Fixed(issued.key)));
    let mut client =
        rustls::ClientConnection::new(Arc::new(client_config), name.to_owned().try_into().unwrap())
            .unwrap();
    let mut server = rustls::ServerConnection::new(Arc::new(server_config)).unwrap();
    for _ in 0..20 {
        let mut bytes = Vec::new();
        client.write_tls(&mut bytes).unwrap();
        if !bytes.is_empty() {
            server.read_tls(&mut Cursor::new(bytes)).unwrap();
            server.process_new_packets()?;
        }
        let mut bytes = Vec::new();
        server.write_tls(&mut bytes).unwrap();
        if !bytes.is_empty() {
            client.read_tls(&mut Cursor::new(bytes)).unwrap();
            client.process_new_packets()?;
        }
        if !client.is_handshaking() && !server.is_handshaking() {
            client
                .writer()
                .write_all(b"actual TLS application data")
                .unwrap();
            let mut bytes = Vec::new();
            client.write_tls(&mut bytes).unwrap();
            server.read_tls(&mut Cursor::new(bytes)).unwrap();
            server.process_new_packets()?;
            let mut received = [0; 27];
            server.reader().read_exact(&mut received).unwrap();
            assert_eq!(&received, b"actual TLS application data");
            return Ok(());
        }
    }
    panic!("TLS handshake did not finish");
}

#[test]
fn persisted_authority_issues_verified_tls_and_rejects_wrong_name_or_missing_trust() {
    let store = Memory::default();
    let authority = Authority::open(store.clone()).unwrap();
    let original = authority.certificate_der().to_vec();
    drop(authority);
    let authority = Authority::open(store.clone()).unwrap();
    assert_eq!(authority.certificate_der(), original);
    assert_eq!(store.writes.get(), 1);
    let name = AppName::parse("api.project.smol.localhost").unwrap();
    let issued = authority.issue(&name).unwrap();
    let remaining = issued.expires_unix - OffsetDateTime::now_utc().unix_timestamp();
    assert!((29 * 86400..=30 * 86400).contains(&remaining));
    handshake(Some(&original), issued, name.as_str()).unwrap();
    assert!(
        handshake(
            Some(&original),
            authority.issue(&name).unwrap(),
            "other.smol.localhost"
        )
        .is_err()
    );
    assert!(handshake(None, authority.issue(&name).unwrap(), name.as_str()).is_err());
    assert_eq!(
        store.writes.get(),
        1,
        "Issuing leaves must not replace the trusted CA"
    );
}

#[test]
fn locked_corrupt_or_failed_store_never_replaces_authority() {
    let store = Memory::default();
    store.unavailable.set(true);
    assert!(matches!(
        Authority::open(store.clone()),
        Err(Error::StoreUnavailable)
    ));
    assert_eq!(store.writes.get(), 0);
    store.unavailable.set(false);
    store.save_failure.set(true);
    assert!(matches!(
        Authority::open(store.clone()),
        Err(Error::StoreUnavailable)
    ));
    assert!(store.secret.borrow().is_none());
    store.save_failure.set(false);
    *store.secret.borrow_mut() = Some(Zeroizing::new(b"corrupt saved root".to_vec()));
    assert!(matches!(
        Authority::open(store.clone()),
        Err(Error::InvalidSavedAuthority)
    ));
    assert!(store.secret.borrow().as_deref().unwrap().as_slice() == b"corrupt saved root");
    assert_eq!(store.writes.get(), 0);
}

#[test]
fn changed_root_or_mismatched_private_key_is_rejected_without_repairing_the_store() {
    let store = Memory::default();
    let authority = Authority::open(store.clone()).unwrap();
    let original = store.secret.borrow().clone().unwrap();
    let replacement = generate().unwrap();
    *store.secret.borrow_mut() = Some(replacement.clone());
    let name = AppName::parse("web.smol.localhost").unwrap();
    assert!(matches!(
        authority.issue(&name),
        Err(Error::InvalidSavedAuthority)
    ));
    let cert_len = u32::from_be_bytes(original[8..12].try_into().unwrap()) as usize;
    let other_len = u32::from_be_bytes(replacement[8..12].try_into().unwrap()) as usize;
    let mut mismatched = Zeroizing::new(original[..12 + cert_len].to_vec());
    mismatched.extend_from_slice(&replacement[12 + other_len..]);
    *store.secret.borrow_mut() = Some(mismatched);
    assert!(matches!(
        Authority::open(store.clone()),
        Err(Error::InvalidSavedAuthority)
    ));
    assert_eq!(store.writes.get(), 1);
}
