//! Translate OrbStack container and Compose URLs to Studio's local HTTPS routes.
use super::{AppName, DOMAIN};
use reqwest::Url;

pub fn migrate(input: &str) -> Result<Url, String> {
    let mut url = Url::parse(input).map_err(|e| e.to_string())?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Enter a local HTTP or HTTPS bookmark without credentials.".into());
    }
    let prefix = url
        .host_str()
        .and_then(|host| host.strip_suffix(".orb.local"))
        .ok_or("Expected container.orb.local or service.project.orb.local.")?;
    if prefix.split('.').count() > 2 {
        return Err("Expected a container name or a Compose service and project.".into());
    }
    let base = format!("{prefix}.{DOMAIN}");
    let name = match url.port() {
        Some(port) if port != 0 => format!("p{port}.{base}"),
        Some(_) => return Err("Enter a port from 1 to 65535.".into()),
        None => base,
    };
    let name = AppName::parse(&name)
        .map_err(|_| "Use the address shown under App access for this service.")?;
    url.set_port(None).map_err(|_| "Invalid port.")?;
    url.set_host(Some(name.as_str()))
        .map_err(|e| e.to_string())?;
    url.set_scheme("https").map_err(|_| "Invalid scheme.")?;
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_the_bookmark_target_and_selects_the_gateway_port_route() {
        assert_eq!(
            migrate("http://api.dev.orb.local:8080/v1/a%2Fb?q=x#top")
                .unwrap()
                .as_str(),
            "https://p8080.api.dev.smol.localhost/v1/a%2Fb?q=x#top"
        );
        assert_eq!(
            migrate("https://app.orb.local/").unwrap().host_str(),
            Some("app.smol.localhost")
        );
        for bad in [
            "http://user@app.orb.local",
            "https://app.orb.local.example",
            "https://a.b.c.orb.local",
            "file://app.orb.local",
            "http://_.orb.local",
        ] {
            assert!(migrate(bad).is_err(), "{bad}");
        }
    }
}
