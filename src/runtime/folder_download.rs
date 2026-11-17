use super::*;
use std::{
    fs::File,
    io,
    path::{Component, Path},
};

pub(super) fn download(
    runtime: &Runtime,
    name: &str,
    guest: &str,
    local: &Path,
    shutdown: &AtomicBool,
) -> Result<(), String> {
    crate::container_files::folder_download::download_with(local, shutdown, |payload| {
        let archive = payload.with_file_name("archive.tar");
        let mut command = runtime.command(&Operation::SaveFolder {
            name: name.into(),
            guest: guest.into(),
            local: archive.clone(),
        })?;
        capture(
            &mut command,
            Duration::from_secs(600),
            ERROR_LIMIT,
            shutdown,
        )?;
        extract(&archive, payload, shutdown).map_err(|e| format!("Cannot save this folder: {e}"))
    })
}

struct Interruptible<'a> {
    file: File,
    stop: &'a AtomicBool,
}
impl Read for Interruptible<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.stop.load(Ordering::Acquire) {
            return Err(io::Error::other("Folder download stopped."));
        }
        self.file.read(buffer)
    }
}
impl Seek for Interruptible<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        if self.stop.load(Ordering::Acquire) {
            return Err(io::Error::other("Folder download stopped."));
        }
        self.file.seek(position)
    }
}

fn relative(path: &Path) -> bool {
    path.components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
}

fn extract(archive: &Path, destination: &Path, stop: &AtomicBool) -> io::Result<()> {
    let file = File::open(archive)?;
    const LIMIT: u64 = 4 << 30;
    if !file.metadata()?.is_file() || file.metadata()?.len() > LIMIT {
        return Err(io::Error::other("Folder archives support up to 4 GiB."));
    }
    let mut archive = tar::Archive::new(Interruptible { file, stop });
    // Validate headers with seeks, without reading every file twice. This also
    // caps sparse expansion and rejects unsafe names rather than silently omitting them.
    let mut bytes = 0u64;
    for (index, entry) in archive.entries_with_seek()?.enumerate() {
        let entry = entry?;
        let kind = entry.header().entry_type();
        if index >= 100_000
            || !relative(&entry.path()?)
            || !(kind.is_file()
                || kind.is_dir()
                || kind.is_symlink()
                || kind.is_hard_link()
                || kind.is_gnu_sparse())
        {
            return Err(io::Error::other(
                "The folder archive contains unsupported entries or too many files.",
            ));
        }
        if kind.is_hard_link() && !entry.link_name()?.is_some_and(|path| relative(&path)) {
            return Err(io::Error::other(
                "The folder archive contains an invalid hard link.",
            ));
        }
        bytes = bytes
            .checked_add(entry.size())
            .filter(|size| *size <= LIMIT)
            .ok_or_else(|| {
                io::Error::other("Folder downloads support up to 4 GiB of file contents.")
            })?;
    }
    let mut reader = archive.into_inner();
    reader.seek(SeekFrom::Start(0))?;
    let mut archive = tar::Archive::new(reader);
    // tar delays directory permissions until children are written and rejects
    // writes through symlinks that escape this private destination.
    archive.unpack(destination)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn folder_copy_preserves_names_links_modes_and_rejects_existing_destination() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        std::fs::create_dir_all(source.join("empty")).unwrap();
        let file = source.join("café 雪\nfile");
        std::fs::write(&file, b"contents").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o751)).unwrap();
        symlink("café 雪\nfile", source.join("link")).unwrap();
        std::fs::set_permissions(source.join("empty"), std::fs::Permissions::from_mode(0o500))
            .unwrap();
        let path = root.path().join("archive.tar");
        let mut builder = tar::Builder::new(File::create(&path).unwrap());
        builder.follow_symlinks(false);
        builder.append_dir_all(".", &source).unwrap();
        builder.finish().unwrap();
        drop(builder);
        let destination = root.path().join("saved");
        let stop = AtomicBool::new(false);
        crate::container_files::folder_download::download_with(&destination, &stop, |payload| {
            extract(&path, payload, &stop).map_err(|e| e.to_string())
        })
        .unwrap();
        assert_eq!(
            std::fs::read(destination.join("café 雪\nfile")).unwrap(),
            b"contents"
        );
        assert_eq!(
            std::fs::read_link(destination.join("link")).unwrap(),
            Path::new("café 雪\nfile")
        );
        assert_eq!(
            destination
                .join("café 雪\nfile")
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o751
        );
        assert_eq!(
            destination
                .join("empty")
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o500
        );
        assert!(
            crate::container_files::folder_download::download_with(
                &destination,
                &stop,
                |_| panic!("must reject before copying")
            )
            .is_err()
        );
        stop.store(true, Ordering::Release);
        let cancelled = root.path().join("cancelled");
        assert!(
            crate::container_files::folder_download::download_with(&cancelled, &stop, |payload| {
                extract(&path, payload, &stop).map_err(|e| e.to_string())
            })
            .is_err()
        );
        assert!(!cancelled.exists());
        assert!(!std::fs::read_dir(root.path()).unwrap().flatten().any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".smol-download-")
        }));
    }

    #[test]
    fn traversal_headers_are_rejected_before_extraction() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("bad.tar");
        let mut header = tar::Header::new_gnu();
        header.set_size(0);
        header.set_mode(0o644);
        header.as_mut_bytes()[..9].copy_from_slice(b"../escape");
        header.set_cksum();
        let mut bytes = header.as_bytes().to_vec();
        bytes.resize(2048, 0);
        std::fs::write(&archive, bytes).unwrap();
        let destination = root.path().join("saved");
        assert!(extract(&archive, &destination, &AtomicBool::new(false)).is_err());
        assert!(!destination.exists());
        assert!(!root.path().join("escape").exists());
    }

    #[test]
    fn archive_cannot_write_through_an_external_symlink() {
        let root = tempfile::tempdir().unwrap();
        let outside = root.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), b"original").unwrap();
        let archive = root.path().join("bad.tar");
        let mut builder = tar::Builder::new(File::create(&archive).unwrap());
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_size(0);
        link.set_mode(0o777);
        builder.append_link(&mut link, "link", &outside).unwrap();
        let mut file = tar::Header::new_gnu();
        file.set_size(7);
        file.set_mode(0o644);
        file.set_cksum();
        builder
            .append_data(&mut file, "link/keep", &b"changed"[..])
            .unwrap();
        builder.finish().unwrap();
        drop(builder);
        let stop = AtomicBool::new(false);
        let destination = root.path().join("saved");
        assert!(
            crate::container_files::folder_download::download_with(
                &destination,
                &stop,
                |payload| extract(&archive, payload, &stop).map_err(|e| e.to_string())
            )
            .is_err()
        );
        assert!(!destination.exists());
        assert_eq!(std::fs::read(outside.join("keep")).unwrap(), b"original");
    }
}

#[cfg(all(test, unix))]
#[path = "folder_download_live_tests.rs"]
mod live_tests;
