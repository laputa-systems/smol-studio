/// An address is bound to the exact container process that published it.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub container: String,
    pub started_at: String,
    pub url: String,
}
impl Link {
    pub fn primary_for(&self, name: &str) -> bool {
        #[cfg(unix)]
        return self.url
            == format!(
                "https://{}/",
                smol_studio::app_gateway::discovery::container_address(name).as_str()
            );
        #[cfg(not(unix))]
        {
            let _ = name;
            false
        }
    }
}

#[cfg(any(target_os = "macos", all(test, unix)))]
pub(super) fn links(state: &smol_studio::app_gateway::session::State) -> Vec<Link> {
    // A lifecycle scan may be replacing a name, process or selected port. Wait
    // for its published snapshot rather than exposing an address mid-transition.
    if state.refreshing || state.problem.is_some() {
        return vec![];
    }
    let mut generations = std::collections::HashMap::new();
    let mut ambiguous = std::collections::HashSet::new();
    for app in &state.snapshot.apps {
        if !app.started_at.is_empty()
            && let Some(previous) = generations.insert(&app.container, &app.started_at)
            && previous != &app.started_at
        {
            ambiguous.insert(&app.container);
        }
    }
    state
        .snapshot
        .apps
        .iter()
        .filter(|app| !app.started_at.is_empty() && !ambiguous.contains(&app.container))
        .map(|app| Link {
            container: app.container.clone(),
            started_at: app.started_at.clone(),
            url: app.url(),
        })
        .collect()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use smol_studio::app_gateway::{
        AppName,
        discovery::{App, Snapshot},
        session::State,
    };
    use std::sync::Arc;

    #[test]
    fn menu_addresses_follow_published_generations_and_hide_transitional_routes() {
        let app = |generation: &str| App {
            name: AppName::parse("web.smol.localhost").unwrap(),
            container: "a".repeat(64),
            started_at: generation.into(),
            port: 3000,
        };
        let mut state = State {
            snapshot: Arc::new(Snapshot {
                apps: vec![app("first"), app("")],
                ..Snapshot::default()
            }),
            ..State::default()
        };
        let first = links(&state);
        assert_eq!(first.len(), 1);
        assert!(first[0].primary_for("web"));
        assert!(!first[0].primary_for("other"));
        state.refreshing = true;
        assert!(links(&state).is_empty());
        state.refreshing = false;
        state.problem = Some("Gateway disconnected".into());
        assert!(links(&state).is_empty());
        state.problem = None;
        state.snapshot = Arc::new(Snapshot {
            apps: vec![app("second")],
            ..Snapshot::default()
        });
        let second = links(&state);
        assert_ne!(first, second);
        assert_eq!(first[0].url, second[0].url);
        state.snapshot = Arc::new(Snapshot {
            apps: vec![app("first"), app("second")],
            ..Snapshot::default()
        });
        assert!(
            links(&state).is_empty(),
            "ambiguous process identities must not produce a link"
        );
        state.snapshot = Arc::new(Snapshot::default());
        assert!(links(&state).is_empty());
    }
}
