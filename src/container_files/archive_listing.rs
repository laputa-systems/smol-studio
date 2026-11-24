//! Docker's archive API works with stopped containers and images without a shell.
use crate::files::{Entry, Listing};
use std::{
    io::Read,
    path::{Component, Path},
    sync::atomic::AtomicBool,
    time::Duration,
};

pub(super) fn list(
    socket: &Path,
    id: &str,
    path: &str,
    stop: &AtomicBool,
) -> Result<Listing, String> {
    let mut host = std::ffi::OsString::from("unix://");
    host.push(socket);
    let mut command = crate::docker::docker_command();
    command
        .arg("--host")
        .arg(host)
        .arg("cp")
        .arg(format!("{id}:{}/.", path.trim_end_matches('/')))
        .arg("-");
    // For a shell-less container Docker sends the folder contents along with
    // the metadata. Bound the fallback and never extract them onto the host.
    let data = crate::runtime::capture(&mut command, Duration::from_secs(60), 64 << 20, stop)?;
    parse(&data[..], path)
}

fn parse(reader: impl Read, path: &str) -> Result<Listing, String> {
    let mut listing = Listing {
        path: path.into(),
        entries: Vec::new(),
    };
    for entry in tar::Archive::new(reader)
        .entries()
        .map_err(|e| e.to_string())?
    {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.path().map_err(|e| e.to_string())?;
        let mut parts = name.components().filter(|c| *c != Component::CurDir);
        let Some(Component::Normal(child)) = parts.next() else {
            continue;
        };
        if parts.next().is_some() {
            continue;
        }
        let ty = entry.header().entry_type();
        let kind = if ty.is_dir() {
            "dir"
        } else if ty.is_file() || ty.is_hard_link() {
            "file"
        } else if ty.is_symlink() {
            "symlink"
        } else {
            "other"
        };
        listing.entries.push(Entry {
            name: child
                .to_str()
                .ok_or("A filename is not valid UTF-8.")?
                .into(),
            kind: kind.into(),
            size: entry.size(),
        });
    }
    listing.validated()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_direct_children_from_docker_copy() {
        let mut tar = tar::Builder::new(Vec::new());
        for (name, ty) in [
            ("./", tar::EntryType::Directory),
            ("./project/", tar::EntryType::Directory),
            ("./project/nested", tar::EntryType::Regular),
            ("./file with spaces", tar::EntryType::Regular),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(ty);
            header.set_mode(0o755);
            header.set_size(0);
            tar.append_data(&mut header, name, io::empty()).unwrap();
        }
        let bytes = tar.into_inner().unwrap();
        let result = parse(&bytes[..], "/work").unwrap();
        assert_eq!(result.path, "/work");
        let names: Vec<_> = result
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.kind.as_str()))
            .collect();
        assert_eq!(names, [("project", "dir"), ("file with spaces", "file")]);
    }
    use std::io;
}
