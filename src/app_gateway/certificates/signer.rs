//! One bounded worker owns the authority; OS credential prompts never block
//! the gateway's async thread or its shutdown. A cancelled request cannot
//! publish routes, and the worker skips remaining names once its receiver exits.
use super::{Authority, Issued, SecretStore};
use crate::app_gateway::AppName;
use std::{
    collections::HashMap,
    io,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::{mpsc, oneshot};

type Certificates = HashMap<AppName, Issued>;
struct Request {
    names: Vec<AppName>,
    retry: u64,
    reply: oneshot::Sender<io::Result<Certificates>>,
}

#[derive(Clone)]
pub struct Signer {
    requests: mpsc::Sender<Request>,
    retry: CredentialRetry,
}

/// A UI retry token does not keep the credential worker or authority alive.
#[derive(Clone, Default)]
pub(in crate::app_gateway) struct CredentialRetry(Arc<AtomicU64>);
impl CredentialRetry {
    pub fn request(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }
}
impl Signer {
    pub fn new<S: SecretStore + Send + 'static>(authority: Authority<S>) -> io::Result<Self> {
        let (requests, mut receive) = mpsc::channel::<Request>(1);
        // Do not join this thread on drop: an OS credential prompt is not
        // cancellable. Closing the channel ends it after that call returns.
        // Callers reuse one signer across connection changes and retries.
        std::thread::Builder::new()
            .name("studio-app-certificates".into())
            .spawn(move || {
                let mut retry = 0;
                let mut denied = None;
                while let Some(request) = receive.blocking_recv() {
                    if request.retry > retry {
                        retry = request.retry;
                        denied = None;
                    }
                    let mut certificates = HashMap::new();
                    let result = (|| {
                        if request.reply.is_closed() {
                            return Err(io::ErrorKind::Interrupted.into());
                        }
                        if let Some(error) = denied {
                            return Err(io::Error::other(error));
                        }
                        let batch = authority.batch().map_err(|error| {
                            // Lifecycle events must not reopen a dismissed OS prompt.
                            // Retain this refusal across reconnects until user retry.
                            denied = Some(error);
                            io::Error::other(error)
                        })?;
                        for name in request.names {
                            if request.reply.is_closed() {
                                // An Allow response to a now-stale request must
                                // not immediately trigger another OS prompt.
                                denied = Some(super::Error::AuthorizationInterrupted);
                                return Err(io::ErrorKind::Interrupted.into());
                            }
                            let certificate = batch.issue(&name).map_err(|error| {
                                denied = Some(error);
                                io::Error::other(error)
                            })?;
                            certificates.insert(name, certificate);
                        }
                        Ok(certificates)
                    })();
                    if matches!(request.reply.send(result), Err(Ok(_))) {
                        denied = Some(super::Error::AuthorizationInterrupted);
                    }
                }
            })?;
        Ok(Self {
            requests,
            retry: CredentialRetry::default(),
        })
    }

    pub(in crate::app_gateway) fn credential_retry(&self) -> CredentialRetry {
        self.retry.clone()
    }

    pub(in crate::app_gateway) async fn issue(
        &self,
        names: Vec<AppName>,
    ) -> io::Result<Certificates> {
        if names.is_empty() {
            return Ok(HashMap::new());
        }
        if names.len() > 512 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Too many app certificates",
            ));
        }
        let (reply, response) = oneshot::channel();
        self.requests
            .send(Request {
                names,
                retry: self.retry.0.load(Ordering::Acquire),
                reply,
            })
            .await
            .map_err(|_| closed())?;
        response.await.map_err(|_| closed())?
    }
}
fn closed() -> io::Error {
    io::Error::other("The local HTTPS certificate worker stopped")
}
