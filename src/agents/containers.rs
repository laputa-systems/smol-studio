use crate::{app_gateway::access::Access, container_details::ContainerDetails};
use serde_json::{Value, json};

/// A bounded projection of the existing sanitized inspect model and the
/// desktop-owned gateway. No independent discovery or setup worker is started.
pub fn inspect(details: &ContainerDetails, apps: Access) -> Value {
    json!({"id":details.id,"name":details.name,"image":details.image,"state":details.state,
        "started_at":details.started_at,
        "health":details.health,"exit_code":details.exit_code,"error":details.error,"oom_killed":details.oom_killed,
        "project":details.project,"service":details.service,
        "ports":details.ports.iter().map(|p|json!({"container":p.container,"host_ip":p.host_ip,"host_port":p.host_port,
            "url":(details.state == "running").then(||p.browser_url()).flatten()})).collect::<Vec<_>>(),
        "app_access": apps})
}
