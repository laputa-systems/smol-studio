use super::*;
use crate::app_gateway::certificates::{Authority, Error, SecretStore};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use zeroize::Zeroizing;

#[derive(Clone, Default)]
struct Memory {
    bytes: Arc<Mutex<Option<Zeroizing<Vec<u8>>>>>,
    denied: Arc<AtomicBool>,
    reads: Arc<AtomicUsize>,
}
impl SecretStore for Memory {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.denied.load(Ordering::SeqCst) {
            return Err(Error::StoreUnavailable);
        }
        Ok(self.bytes.lock().unwrap().clone())
    }
    fn save(&self, bytes: &[u8]) -> Result<(), Error> {
        *self.bytes.lock().unwrap() = Some(Zeroizing::new(bytes.to_vec()));
        Ok(())
    }
}
fn app() -> (App, Lease) {
    let (destination, lease) = Destination::new(
        smolmachines::TunnelTarget::local("127.0.0.1:8080".parse().unwrap()).unwrap(),
    );
    (
        App {
            name: AppName::parse("web.machine.smol.localhost").unwrap(),
            resource: Resource::Local {
                state_dir: None,
                name: "web".into(),
                created_at: 1,
            },
            guest: 8080,
            destination,
            legacy_url: "http://saved.localhost:1234/".into(),
        },
        lease,
    )
}
async fn until(session: &mut Session, ready: impl Fn(&State) -> bool) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while !ready(&session.state()) {
            assert!(session.changed().await);
        }
    })
    .await
    .expect("machine publication did not converge");
}

#[tokio::test]
async fn ownership_changes_revoke_old_routes_and_gateway_shutdown_withdraws_published_urls() {
    let (first, first_lease) = app();
    let feed = Feed::default();
    let routes = Routes::default();
    let store = Memory::default();
    let signer = Signer::new(Authority::open(store.clone()).unwrap()).unwrap();
    let (mut session, work) = create(feed.clone(), signer, routes.clone(), || {});
    let task = tokio::spawn(work);
    feed.publish(vec![first.clone()]);
    until(&mut session, |state| state.apps.len() == 1).await;
    let before = routes.get(&first.name).unwrap();
    let reads = store.reads.load(Ordering::SeqCst);
    feed.publish(vec![first.clone()]);
    assert!(
        tokio::time::timeout(Duration::from_millis(25), session.changed())
            .await
            .is_err(),
        "unchanged app inventory woke the gateway"
    );
    assert!(Arc::ptr_eq(&before, &routes.get(&first.name).unwrap()));
    assert_eq!(
        store.reads.load(Ordering::SeqCst),
        reads,
        "unchanged destinations reread credentials"
    );
    assert_eq!(feed.ready_url(&first.legacy_url), Some(first.url()));
    drop(first_lease);
    assert!(routes.get(&first.name).is_none());
    assert!(feed.ready_url(&first.legacy_url).is_none());
    assert!(session.state().apps.is_empty());

    let (second, _second_lease) = app();
    feed.publish(vec![second.clone()]);
    until(&mut session, |state| {
        state
            .apps
            .first()
            .is_some_and(|app| Arc::ptr_eq(&app.destination, &second.destination))
    })
    .await;
    assert!(*before.cancellation().borrow());
    assert_eq!(feed.ready_url(&first.legacy_url), Some(first.url()));
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert!(
        second.destination.live(),
        "gateway shutdown must not stop the environment"
    );
    assert!(routes.get(&first.name).is_none());
    assert!(feed.ready_url(&first.legacy_url).is_none());
    assert_eq!(
        feed.wait_url(&first.legacy_url, Duration::ZERO),
        first.legacy_url
    );
}

#[tokio::test]
async fn denied_credentials_do_not_loop_or_publish_until_an_explicit_retry() {
    let (app, _lease) = app();
    let store = Memory::default();
    let authority = Authority::open(store.clone()).unwrap();
    store.denied.store(true, Ordering::SeqCst);
    let feed = Feed::default();
    feed.publish(vec![app.clone()]);
    let routes = Routes::default();
    let (mut session, work) = create(
        feed.clone(),
        Signer::new(authority).unwrap(),
        routes.clone(),
        || {},
    );
    let task = tokio::spawn(work);
    until(&mut session, |state| state.problem.is_some()).await;
    assert!(routes.get(&app.name).is_none());
    assert!(feed.ready_url(&app.legacy_url).is_none());
    let reads = store.reads.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert_eq!(store.reads.load(Ordering::SeqCst), reads);
    let (changed, _changed_lease) = self::app();
    feed.publish(vec![changed.clone()]);
    assert!(session.changed().await);
    assert_eq!(
        store.reads.load(Ordering::SeqCst),
        reads,
        "a lifecycle update reopened credential access"
    );
    store.denied.store(false, Ordering::SeqCst);
    session.refresh();
    until(&mut session, |state| state.apps.len() == 1).await;
    assert_eq!(feed.ready_url(&app.legacy_url), Some(app.url()));
    task.abort();
    let _ = task.await;
}
