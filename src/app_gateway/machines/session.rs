use super::*;
use crate::app_gateway::{
    certificates::{CredentialRetry, Issued, Signer},
    routes::{Registration, Routes, Target},
};
use std::{collections::HashMap, time::Duration};
use tokio::sync::Notify;

pub struct Session {
    state: watch::Receiver<State>,
    refresh: Arc<Notify>,
    retry: CredentialRetry,
}
impl Session {
    pub fn state(&self) -> State {
        let mut state = self.state.borrow().clone();
        state.apps.retain(|app| app.destination.live());
        state
    }
    pub fn refresh(&self) {
        self.retry.request();
        self.refresh.notify_one();
    }
    pub async fn changed(&mut self) -> bool {
        self.state.changed().await.is_ok()
    }
}

struct Published {
    routes: Routes,
    feed: Feed,
}
impl Drop for Published {
    fn drop(&mut self) {
        self.routes.clear();
        self.feed.publish_ready(State::default(), false);
    }
}

pub(in crate::app_gateway) fn create(
    feed: Feed,
    signer: Signer,
    routes: Routes,
    wake: impl Fn() + Send + Sync + 'static,
) -> (Session, impl Future<Output = ()> + Send + 'static) {
    let mut incoming = feed.subscribe();
    let (outgoing, state) = watch::channel(State::default());
    let refresh = Arc::new(Notify::new());
    let session = Session {
        state,
        refresh: refresh.clone(),
        retry: signer.credential_retry(),
    };
    let published = Published {
        routes: routes.machines(),
        feed,
    };
    let worker = async move {
        published.feed.publish_ready(State::default(), true);
        let mut cache = HashMap::<AppName, Issued>::new();
        loop {
            let mut apps: Vec<_> = incoming
                .borrow_and_update()
                .iter()
                .filter(|app| app.destination.live())
                .cloned()
                .collect();
            let renew = time::OffsetDateTime::now_utc().unix_timestamp() + 86400;
            let mut certificates: HashMap<_, _> = apps
                .iter()
                .filter_map(|app| {
                    cache
                        .get(&app.name)
                        .filter(|cert| cert.expires_unix > renew)
                        .map(|cert| (app.name.clone(), cert.clone()))
                })
                .collect();
            let missing = apps
                .iter()
                .filter(|app| !certificates.contains_key(&app.name))
                .map(|app| app.name.clone())
                .collect();
            let issued = tokio::select! {
                biased;
                changed = incoming.changed() => {
                    if changed.is_err() { break; }
                    continue;
                },
                _ = refresh.notified() => { continue; },
                issued = signer.issue(missing) => issued,
            };
            let mut problem = match issued {
                Ok(issued) => {
                    certificates.extend(issued);
                    None
                }
                Err(error) => Some(error.to_string()),
            };
            // A lease can be revoked while signing without waiting for this
            // worker. Never publish it from a retained snapshot afterward.
            apps.retain(|app| app.destination.live() && certificates.contains_key(&app.name));
            let registrations = apps
                .iter()
                .map(|app| Registration {
                    name: app.name.clone(),
                    owner: app.name.as_str().into(),
                    target: Target::Machine(app.destination.clone()),
                    certificate: certificates.get(&app.name).unwrap().clone(),
                })
                .collect();
            if let Err(error) = published.routes.replace(registrations) {
                published.routes.clear();
                apps.clear();
                problem = Some(error.to_string());
            }
            cache = certificates;
            let state = State { apps, problem };
            published.feed.publish_ready(state.clone(), true);
            outgoing.send_replace(state);
            wake();
            let now = time::OffsetDateTime::now_utc().unix_timestamp();
            let delay = cache
                .values()
                .map(|cert| Duration::from_secs((cert.expires_unix - now - 86400).max(1) as u64))
                .min();
            let renewal = async move {
                if let Some(delay) = delay {
                    tokio::time::sleep(delay).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                changed = incoming.changed() => { if changed.is_err() { break; } },
                _ = refresh.notified() => {},
                _ = renewal => {},
            }
        }
        outgoing.send_replace(State::default());
        wake();
    };
    (session, worker)
}

#[cfg(test)]
mod tests;
