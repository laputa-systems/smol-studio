//! Lifecycle-driven discovery owned by the desktop gateway's async runtime.
//! A healthy idle connection has no refresh timer; only certificate renewal
//! has a deadline. Transport failures reconnect with bounded backoff.
use super::{
    certificates::{CredentialRetry, Signer},
    discovery::{self, Catalog, Snapshot},
    engine::{Client, Event, Events},
    routes::Routes,
};
use std::{io, sync::Arc, time::Duration};
use tokio::sync::{Notify, watch};

#[derive(Clone, Debug, Default)]
pub struct State {
    pub snapshot: Arc<Snapshot>,
    pub problem: Option<String>,
    pub refreshing: bool,
}

/// A bounded latest-value view for the UI/MCP; no unbounded message queue.
pub struct Session {
    state: watch::Receiver<State>,
    refresh: Arc<Notify>,
    credential_retry: CredentialRetry,
    selection: watch::Sender<Option<Client>>,
}
impl Session {
    pub fn select(&self, client: Option<Client>) {
        self.selection.send_if_modified(|selected| {
            if selected.as_ref().map(Client::socket) == client.as_ref().map(Client::socket) {
                return false;
            }
            *selected = client;
            true
        });
    }
    pub fn state(&self) -> State {
        self.state.borrow().clone()
    }
    pub fn refresh(&self) {
        self.credential_retry.request();
        self.refresh.notify_one();
    }
    pub async fn changed(&mut self) -> bool {
        self.state.changed().await.is_ok()
    }
}

#[cfg(test)]
pub(super) fn create(
    client: Client,
    signer: Signer,
    routes: Routes,
    wake: impl Fn() + Send + Sync + 'static,
) -> (Session, impl Future<Output = ()> + Send + 'static) {
    create_dynamic(Some(client), signer, routes, wake)
}

pub(super) fn create_dynamic(
    client: Option<Client>,
    signer: Signer,
    routes: Routes,
    wake: impl Fn() + Send + Sync + 'static,
) -> (Session, impl Future<Output = ()> + Send + 'static) {
    let (state, receiver) = watch::channel(State::default());
    let (selection, mut selected) = watch::channel(client);
    let refresh = Arc::new(Notify::new());
    let session = Session {
        state: receiver,
        refresh: refresh.clone(),
        credential_retry: signer.credential_retry(),
        selection: selection.clone(),
    };
    let worker = async move {
        // Observers may be dropped while the desktop still owns the gateway.
        let _selection = selection;
        let mut catalog = Catalog::new(signer, routes.clone());
        loop {
            let client = selected.borrow_and_update().clone();
            let discovery = async {
                let Some(client) = client else {
                    std::future::pending::<()>().await;
                    return;
                };
                let mut backoff = Duration::from_secs(1);
                loop {
                    let result = match client.events().await {
                        Ok(mut events) => {
                            connected(
                                &client,
                                &mut events,
                                &mut catalog,
                                &routes,
                                &state,
                                &refresh,
                                &wake,
                                &mut backoff,
                            )
                            .await
                        }
                        Err(error) => Err(error),
                    };
                    catalog.clear();
                    state.send_replace(State {
                        problem: result.err().map(|e| e.to_string()),
                        ..State::default()
                    });
                    wake();
                    tokio::select! {
                        _ = tokio::time::sleep(backoff) => {},
                        _ = refresh.notified() => {},
                    }
                    backoff = (backoff * 2).min(Duration::from_secs(30));
                }
            };
            tokio::select! {
                biased;
                _ = selected.changed() => {},
                _ = discovery => {},
            }
            catalog.clear();
            state.send_replace(State::default());
            wake();
        }
    };
    (session, worker)
}

fn event(event: Event, routes: &Routes, state: &watch::Sender<State>, wake: &impl Fn()) -> bool {
    if event.listeners_changed() {
        return true;
    }
    let Some(id) = event.container() else {
        return false;
    };
    if event.withdraw() {
        // Close old streams as soon as the event arrives, even if a slow
        // unrelated app is still being probed by the inventory scan.
        routes.withdraw_container(id);
        let previous = state.borrow().clone();
        let mut snapshot = (*previous.snapshot).clone();
        snapshot.apps.retain(|app| app.container != id);
        snapshot.unavailable.remove(id);
        state.send_replace(State {
            snapshot: Arc::new(snapshot),
            refreshing: true,
            ..previous
        });
        wake();
    }
    true
}

#[allow(clippy::too_many_arguments)]
async fn connected(
    client: &Client,
    events: &mut Events,
    catalog: &mut Catalog,
    routes: &Routes,
    state: &watch::Sender<State>,
    refresh: &Notify,
    wake: &(impl Fn() + Sync),
    backoff: &mut Duration,
) -> io::Result<()> {
    loop {
        let previous = state.borrow().clone();
        state.send_replace(State {
            refreshing: true,
            ..previous
        });
        wake();
        let mut listeners_changed = false;
        let result = {
            let scan = async {
                let mut snapshot = discovery::discover(client).await?;
                let certificates = catalog.prepare(&mut snapshot).await?;
                Ok((snapshot, certificates))
            };
            tokio::pin!(scan);
            loop {
                tokio::select! {
                    // An already queued stop must win over a completed scan.
                    biased;
                    next = events.next() => {
                        let next = next?;
                        if next.listeners_changed() {
                            // Preserve progress during unrelated listener churn.
                            // Container identity changes still cancel this scan.
                            listeners_changed = true;
                        } else if event(next, routes, state, wake) {
                            break None;
                        }
                    },
                    _ = refresh.notified() => { break None; },
                    result = &mut scan => { break Some(result); },
                }
            }
        };
        let Some(result) = result else {
            // The scan overlapped a lifecycle change. Never publish it, even
            // briefly; subscribe stays live while the replacement scan runs.
            continue;
        };
        let result = result.and_then(|(snapshot, certificates)| {
            catalog
                .publish(client, &snapshot, certificates)
                .map(|()| snapshot)
        });
        match result {
            Ok(snapshot) => {
                *backoff = Duration::from_secs(1);
                state.send_replace(State {
                    snapshot: Arc::new(snapshot),
                    ..State::default()
                });
            }
            Err(error) => {
                catalog.clear();
                state.send_replace(State {
                    problem: Some(error.to_string()),
                    ..State::default()
                });
            }
        }
        wake();
        if listeners_changed {
            continue;
        }
        let renewal_after = catalog.renewal_after();
        let renewal = async move {
            match renewal_after {
                Some(delay) => tokio::time::sleep(delay).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::pin!(renewal);
        loop {
            tokio::select! {
                next = events.next() => { if event(next?, routes, state, wake) { break; } },
                _ = refresh.notified() => { break; },
                _ = &mut renewal => { break; },
            }
        }
    }
}
