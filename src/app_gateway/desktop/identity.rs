use crate::app_gateway::{
    AppName,
    certificates::{Authority, Error, SecretStore, Signer},
};

/// Keep authorization failures across engine reconnects until user retry.
#[derive(Default)]
pub(super) struct Access {
    identity: Option<Identity>,
    denied: Option<String>,
}
impl Access {
    pub fn open<S: SecretStore + Send + 'static>(
        &mut self,
        now: i64,
        open: impl FnOnce() -> Result<Authority<S>, Error>,
    ) -> Result<(), String> {
        if let Some(error) = &self.denied {
            return Err(error.clone());
        }
        let result = if let Some(identity) = &mut self.identity {
            identity.refresh(now, open)
        } else {
            open()
                .map_err(|e| e.to_string())
                .and_then(Identity::new)
                .map(|identity| {
                    self.identity = Some(identity);
                })
        };
        if let Err(error) = &result {
            self.denied = Some(error.clone());
        }
        result
    }
    pub fn current(&self) -> &Identity {
        self.identity.as_ref().expect("identity opened before use")
    }
    pub fn retry(&mut self) {
        self.denied = None;
        if let Some(identity) = &self.identity {
            identity.signer.credential_retry().request();
        }
    }
}

pub(super) struct Identity {
    pub signer: Signer,
    pub ca: Vec<u8>,
    pub probe: Vec<u8>,
    expires: i64,
}
impl Identity {
    pub fn new<S: SecretStore + Send + 'static>(authority: Authority<S>) -> Result<Self, String> {
        let probe = authority.issue(&probe_name()).map_err(|e| e.to_string())?;
        Ok(Self {
            ca: authority.certificate_der().to_vec(),
            signer: Signer::new(authority).map_err(|e| e.to_string())?,
            probe: probe.key.cert[0].to_vec(),
            expires: probe.expires_unix,
        })
    }

    /// Reuse the signer and public probe on ordinary reconnects. Long-running
    /// desktops renew the probe without replacing their trusted root or worker.
    pub fn refresh<S: SecretStore>(
        &mut self,
        now: i64,
        open: impl FnOnce() -> Result<Authority<S>, Error>,
    ) -> Result<(), String> {
        if self.expires > now.saturating_add(24 * 60 * 60) {
            return Ok(());
        }
        let authority = open().map_err(|e| e.to_string())?;
        if authority.certificate_der() != self.ca {
            return Err(Error::InvalidSavedAuthority.to_string());
        }
        let probe = authority.issue(&probe_name()).map_err(|e| e.to_string())?;
        self.probe = probe.key.cert[0].to_vec();
        self.expires = probe.expires_unix;
        Ok(())
    }
}
fn probe_name() -> AppName {
    AppName::parse("trust-check.smol.localhost").unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use zeroize::Zeroizing;

    #[derive(Default, Clone)]
    struct Memory(Arc<Mutex<Option<Zeroizing<Vec<u8>>>>>);
    impl SecretStore for Memory {
        fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn save(&self, bytes: &[u8]) -> Result<(), Error> {
            *self.0.lock().unwrap() = Some(Zeroizing::new(bytes.to_vec()));
            Ok(())
        }
    }
    #[test]
    fn denied_startup_and_renewal_wait_for_explicit_retry() {
        let mut access = Access::default();
        let mut reads = 0;
        for _ in 0..4 {
            assert!(
                access
                    .open::<Memory>(0, || {
                        reads += 1;
                        Err(Error::StoreUnavailable)
                    })
                    .is_err()
            );
        }
        assert_eq!(reads, 1, "engine reconnects must not reopen OS prompts");
        access.retry();
        access
            .open(0, || Authority::open(Memory::default()))
            .unwrap();
        let root = access.current().ca.clone();
        assert!(
            access
                .open::<Memory>(i64::MAX, || Err(Error::StoreUnavailable))
                .is_err()
        );
        assert!(
            access
                .open::<Memory>(0, || panic!("renewal denial was forgotten"))
                .is_err()
        );
        access.retry();
        access
            .open::<Memory>(0, || panic!("fresh identity should be reused"))
            .unwrap();
        assert_eq!(access.current().ca, root);
    }
    #[test]
    fn trust_probe_renews_without_changing_the_root_or_reopening_on_every_retry() {
        let memory = Memory::default();
        let mut identity = Identity::new(Authority::open(memory.clone()).unwrap()).unwrap();
        let original_probe = identity.probe.clone();
        let original_root = identity.ca.clone();
        identity
            .refresh::<Memory>(0, || panic!("fresh probe must not access credentials"))
            .unwrap();
        identity.expires = 0;
        identity.refresh(0, || Authority::open(memory)).unwrap();
        assert_eq!(identity.ca, original_root);
        assert_ne!(identity.probe, original_probe);
        assert!(identity.expires > 24 * 60 * 60);
        // The existing worker continues issuing certificates under that root.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        assert_eq!(
            runtime
                .block_on(identity.signer.issue(vec![probe_name()]))
                .unwrap()
                .len(),
            1
        );
    }
    #[test]
    fn probe_renewal_does_not_silently_replace_a_changed_authority() {
        let mut identity = Identity::new(Authority::open(Memory::default()).unwrap()).unwrap();
        identity.expires = 0;
        let previous = identity.probe.clone();
        assert!(
            identity
                .refresh(0, || Authority::open(Memory::default()))
                .is_err()
        );
        assert_eq!(identity.probe, previous);
    }
}
