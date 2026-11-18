//! Reuse one successful local-HTTPS authorization while its authority is alive.
//! macOS "Allow Once" authorizes one read, not all reads in this process: asking
//! again for the probe and every imported app turns one setup into a prompt loop.
//! Only this CA secret is retained, in zeroizing memory; no permissions change
//! and no new persistent copy. A new authority reads the store again. Errors are
//! not cached here: Access and Signer retain their explicit-retry denial gates.
use super::{Error, SecretStore};
use std::sync::Mutex;
use zeroize::Zeroizing;

pub(super) struct Authorized<S> {
    store: S,
    secret: Mutex<Option<Zeroizing<Vec<u8>>>>,
}
impl<S> Authorized<S> {
    pub fn new(store: S) -> Self {
        Self {
            store,
            secret: Mutex::new(None),
        }
    }
}
impl<S: SecretStore> SecretStore for Authorized<S> {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
        let mut secret = self.secret.lock().map_err(|_| Error::StoreUnavailable)?;
        if secret.is_none() {
            *secret = self.store.load()?;
        }
        Ok(secret.clone())
    }

    fn save(&self, bytes: &[u8]) -> Result<(), Error> {
        let mut secret = self.secret.lock().map_err(|_| Error::StoreUnavailable)?;
        self.store.save(bytes)?;
        *secret = Some(Zeroizing::new(bytes.to_vec()));
        Ok(())
    }
}
