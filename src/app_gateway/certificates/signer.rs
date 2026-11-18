//! One bounded worker owns the authority; OS credential prompts never block
//! the gateway's async thread or its shutdown. A cancelled request cannot
//! publish routes, and the worker skips remaining names once its receiver exits.
use super::{Authority, Issued, SecretStore};
use crate::app_gateway::AppName;
use std::{collections::HashMap, io};
use tokio::sync::{mpsc, oneshot};

type Certificates = HashMap<AppName, Issued>;
struct Request {
    names: Vec<AppName>,
    reply: oneshot::Sender<io::Result<Certificates>>,
}

#[derive(Clone)]
pub struct Signer {
    requests: mpsc::Sender<Request>,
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
                while let Some(request) = receive.blocking_recv() {
                    let mut certificates = HashMap::new();
                    let result = (|| {
                        if request.reply.is_closed() {
                            return Err(io::ErrorKind::Interrupted.into());
                        }
                        let batch = authority.batch().map_err(io::Error::other)?;
                        for name in request.names {
                            if request.reply.is_closed() {
                                return Err(io::ErrorKind::Interrupted.into());
                            }
                            let certificate = batch.issue(&name).map_err(io::Error::other)?;
                            certificates.insert(name, certificate);
                        }
                        Ok(certificates)
                    })();
                    let _ = request.reply.send(result);
                }
            })?;
        Ok(Self { requests })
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
            .send(Request { names, reply })
            .await
            .map_err(|_| closed())?;
        response.await.map_err(|_| closed())?
    }
}
fn closed() -> io::Error {
    io::Error::other("The local HTTPS certificate worker stopped")
}
