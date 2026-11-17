use dbus_secret_service::{EncryptionType, Error, SecretService};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, io::Read};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

const MISSING: &str = "credentials not found in native keychain";
const STORE_ERROR: &str = "Cannot access the Secret Service credential store. Install or unlock your desktop keyring and try again; no credentials were saved to a file.";
const SCHEMA: &str = "io.docker.Credentials";
const LIMIT: u64 = 1024 * 1024;

#[derive(Deserialize, Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "PascalCase")]
struct Credentials {
    #[serde(default, rename = "ServerURL")]
    server_url: String,
    username: String,
    secret: String,
}

fn absent_service(error: &Error) -> bool {
    matches!(error, Error::Dbus(error)
        if error.name() == Some("org.freedesktop.DBus.Error.ServiceUnknown"))
}

fn attributes(server: &str) -> HashMap<&str, &str> {
    HashMap::from([
        ("xdg:schema", SCHEMA),
        ("docker_cli", "1"),
        ("server", server),
    ])
}

pub fn run() -> Result<(), &'static str> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if matches!(args.as_slice(), [action] if ["version", "--version", "-v"].contains(&action.as_str()))
    {
        println!(
            "smol-docker-credential-secretservice {}",
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    }
    let action = match args.as_slice() {
        [action] if ["get", "store", "erase", "list"].contains(&action.as_str()) => action.as_str(),
        _ => return Err("Usage: docker-credential-secretservice <get|store|erase|list>"),
    };
    let mut input = Zeroizing::new(String::new());
    if action != "list" {
        std::io::stdin()
            .take(LIMIT + 1)
            .read_to_string(&mut input)
            .map_err(|_| "Cannot read credential request.")?;
        if input.len() as u64 > LIMIT {
            return Err("Credential request is too large.");
        }
    }
    let credentials: Option<Credentials> = if action == "store" {
        let credentials: Credentials =
            serde_json::from_str(&input).map_err(|_| "Invalid credential request.")?;
        if credentials.server_url.is_empty() || credentials.username.is_empty() {
            return Err("Credential request requires a server and username.");
        }
        Some(credentials)
    } else {
        None
    };
    let server = input.trim();
    if ["get", "erase"].contains(&action) && server.is_empty() {
        return Err("Credential request requires a server.");
    }
    // Only the initial, typed missing-service error means no store exists.
    // A locked store, denied access, timeout, broken bus or later service loss
    // must never be mistaken for an anonymous registry account.
    let service = match SecretService::connect_with_max_prompt_timeout(EncryptionType::Dh, 25) {
        Ok(service) => service,
        Err(error) if action == "get" && absent_service(&error) => return Err(MISSING),
        Err(_) => return Err(STORE_ERROR),
    };
    match action {
        "get" => {
            let items = service
                .search_items(attributes(server))
                .map_err(|_| STORE_ERROR)?;
            let item = items
                .unlocked
                .first()
                .or_else(|| items.locked.first())
                .ok_or(MISSING)?;
            item.ensure_unlocked().map_err(|_| STORE_ERROR)?;
            let attrs = item.get_attributes().map_err(|_| STORE_ERROR)?;
            let secret = Zeroizing::new(item.get_secret().map_err(|_| STORE_ERROR)?);
            let credentials = Credentials {
                server_url: server.into(),
                username: attrs.get("username").ok_or(STORE_ERROR)?.clone(),
                secret: std::str::from_utf8(&secret)
                    .map_err(|_| STORE_ERROR)?
                    .into(),
            };
            serde_json::to_writer(std::io::stdout().lock(), &credentials)
                .map_err(|_| "Cannot return registry credentials.")?;
        }
        "store" => {
            let credentials = credentials.as_ref().unwrap();
            let collection = match service.get_default_collection() {
                Ok(collection) => collection,
                Err(Error::NoResult) => service
                    .create_collection("Login", "default")
                    .map_err(|_| STORE_ERROR)?,
                Err(_) => return Err(STORE_ERROR),
            };
            collection.ensure_unlocked().map_err(|_| STORE_ERROR)?;
            let previous = service
                .search_items(attributes(&credentials.server_url))
                .map_err(|_| STORE_ERROR)?;
            let mut attrs = attributes(&credentials.server_url);
            attrs.insert("label", "Docker Credentials");
            attrs.insert("username", &credentials.username);
            let saved = collection
                .create_item(
                    &format!("Registry credentials for {}", credentials.server_url),
                    attrs,
                    credentials.secret.as_bytes(),
                    true,
                    "text/plain",
                )
                .map_err(|_| STORE_ERROR)?;
            // Replace the registry account even if its username changed; only
            // remove old items after the new secret was securely stored.
            for item in previous.unlocked.iter().chain(previous.locked.iter()) {
                if item.path != saved.path {
                    item.delete().map_err(|_| STORE_ERROR)?;
                }
            }
        }
        "erase" => {
            let items = service
                .search_items(attributes(server))
                .map_err(|_| STORE_ERROR)?;
            for item in items.unlocked.iter().chain(items.locked.iter()) {
                item.delete().map_err(|_| STORE_ERROR)?;
            }
        }
        "list" => {
            let items = service
                .search_items(HashMap::from([("xdg:schema", SCHEMA), ("docker_cli", "1")]))
                .map_err(|_| STORE_ERROR)?;
            let mut accounts = std::collections::BTreeMap::new();
            for item in items.unlocked.iter().chain(items.locked.iter()) {
                let attrs = item.get_attributes().map_err(|_| STORE_ERROR)?;
                let server = attrs.get("server").ok_or(STORE_ERROR)?.clone();
                let username = attrs.get("username").ok_or(STORE_ERROR)?.clone();
                accounts.insert(server, username);
            }
            serde_json::to_writer(std::io::stdout().lock(), &accounts)
                .map_err(|_| "Cannot return registry accounts.")?;
        }
        _ => unreachable!(),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_service_allows_anonymous_lookup() {
        for (name, missing) in [
            ("ServiceUnknown", true),
            ("AccessDenied", false),
            ("NoReply", false),
            ("Disconnected", false),
            ("NameHasNoOwner", false),
        ] {
            let error = Error::Dbus(dbus::Error::new_custom(
                format!("org.freedesktop.DBus.Error.{name}"),
                "private diagnostic",
            ));
            assert_eq!(absent_service(&error), missing);
        }
        for error in [
            Error::Locked,
            Error::Prompt,
            Error::NoResult,
            Error::Unavailable,
        ] {
            assert!(!absent_service(&error));
        }
    }
}
