//! Desktop-owned named app routing. Certificate generation does not install
//! trust, open privileged ports, or start an independent service.

pub mod access;
pub mod bookmark;
pub mod certificates;
#[cfg(all(unix, any(target_os = "macos", test)))]
pub mod desktop;
#[cfg(unix)]
pub mod discovery;
#[cfg(unix)]
pub mod engine;
pub mod machines;
pub mod proxy;
pub mod routes;
#[cfg(unix)]
pub mod session;

pub const DOMAIN: &str = "smol.localhost";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AppName(String);

impl AppName {
    /// Only exact names inside Studio's reserved loopback namespace may be
    /// signed. Wildcards, IP addresses and arbitrary external domains are not
    /// accepted, even when supplied by a workload label or TLS ClientHello.
    pub fn parse(value: &str) -> Result<Self, certificates::Error> {
        if value.len() > 253
            || !(value == DOMAIN || value.ends_with(&format!(".{DOMAIN}")))
            || value.split('.').any(|label| {
                label.is_empty()
                    || label.len() > 63
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
        {
            return Err(certificates::Error::InvalidName);
        }
        Ok(Self(value.into()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn certificate_names_cannot_escape_the_local_app_namespace() {
        for name in [
            "smol.localhost",
            "api.project.smol.localhost",
            "web.smol.localhost",
        ] {
            assert!(AppName::parse(name).is_ok());
        }
        for name in [
            "example.com",
            "smol.localhost.example.com",
            "evilmachinesmol.localhost",
            "*.smol.localhost",
            "127.0.0.1",
            "web.smol.localhost:443",
            "web.smol.localhost.",
            "WEB.smol.localhost",
            "-web.smol.localhost",
            "web..smol.localhost",
            "web.smol.localhost\0",
            "user@web.smol.localhost",
            "web/smol.localhost",
        ] {
            assert!(AppName::parse(name).is_err(), "{name}");
        }
    }
}
