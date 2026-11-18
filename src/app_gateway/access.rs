//! Read-only app-address projection shared by desktop and agent consumers.
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Waiting,
    Starting,
    SetupRequired,
    RestartRequired,
    Unsupported,
    Failed,
    Discovering,
    Ready,
    NoWebApp,
    ContainerStopped,
    ContainerPaused,
}

#[derive(Debug, Serialize)]
pub struct Address {
    pub url: String,
    pub container_port: u16,
    pub primary: bool,
}

#[derive(Debug, Serialize)]
pub struct Access {
    pub status: Status,
    pub urls: Vec<Address>,
    pub refreshing: bool,
    pub message: Option<String>,
}
impl Access {
    pub fn unavailable(status: Status, message: impl Into<String>) -> Self {
        Self {
            status,
            urls: Vec::new(),
            refreshing: false,
            message: Some(message.into()),
        }
    }

    #[cfg(unix)]
    pub fn from_session(
        details: &crate::container_details::ContainerDetails,
        state: Option<&super::session::State>,
    ) -> Self {
        if details.state != "running" {
            return if details.state == "paused" {
                Self::unavailable(
                    Status::ContainerPaused,
                    "Resume this container to open its apps.",
                )
            } else {
                Self::unavailable(
                    Status::ContainerStopped,
                    "Start this container to open its apps.",
                )
            };
        }
        let Some(state) = state else {
            return Self::unavailable(Status::Discovering, "Loading app addresses.");
        };
        if let Some(problem) = &state.problem {
            return Self::unavailable(Status::Failed, problem);
        }
        let primary = super::discovery::container_address(&details.name);
        let mut urls: Vec<_> = state
            .snapshot
            .container_apps(details)
            .map(|app| Address {
                url: app.url(),
                container_port: app.port,
                primary: app.name == primary,
            })
            .collect();
        urls.sort_by(|a, b| b.primary.cmp(&a.primary).then(a.url.cmp(&b.url)));
        let problem = state.snapshot.unavailable.get(&details.id).cloned();
        let status = if !urls.is_empty() {
            Status::Ready
        } else if problem.is_some() {
            Status::Failed
        } else if state.refreshing {
            Status::Discovering
        } else {
            Status::NoWebApp
        };
        Self {
            status,
            urls,
            refreshing: state.refreshing,
            message: problem,
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
