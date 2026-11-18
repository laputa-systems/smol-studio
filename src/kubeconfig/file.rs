#[cfg(unix)]
use crate::config_access::unix;
#[cfg(windows)]
use crate::config_access::windows;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub(super) const LIMIT: usize = 1024 * 1024;
pub(super) struct Source {
    pub path: PathBuf,
    pub target: PathBuf,
    pub text: Zeroizing<String>,
    permissions: fs::Permissions,
    #[cfg(unix)]
    access: unix::Access,
    #[cfg(windows)]
    access: Vec<u8>,
}

impl Source {
    pub fn read(path: &Path) -> Result<Option<Self>, String> {
        let target = match path.canonicalize() {
            Ok(path) => path,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // A dangling symlink is not an absent configuration file.
                if fs::symlink_metadata(path).is_ok() {
                    return Err("A kubeconfig link has no readable target.".into());
                }
                return Ok(None);
            }
            Err(_) => return Err("A kubeconfig file could not be opened.".into()),
        };
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // A substituted FIFO must not hang a read, and a substituted final
            // symlink must not redirect it after canonicalization.
            options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
        }
        let file = options
            .open(&target)
            .map_err(|_| "Cannot read a kubeconfig file.")?;
        let metadata = file
            .metadata()
            .map_err(|_| "Cannot inspect a kubeconfig file.")?;
        if !metadata.is_file() || metadata.len() > LIMIT as u64 {
            return Err("Kubeconfig must be a regular file no larger than 1 MiB.".into());
        }
        #[cfg(unix)]
        let access = unix::Access::read(&file)?;
        #[cfg(windows)]
        let access = windows::access(&target)?;
        let mut bytes = Zeroizing::new(Vec::new());
        file.take(LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Cannot read a kubeconfig file.")?;
        if bytes.len() > LIMIT {
            return Err("Kubeconfig grew while being read; refresh and try again.".into());
        }
        let text = Zeroizing::new(
            std::str::from_utf8(&bytes)
                .map_err(|_| "Kubeconfig must contain valid UTF-8.")?
                .to_owned(),
        );
        Ok(Some(Self {
            path: path.into(),
            target,
            text,
            permissions: metadata.permissions(),
            access,
        }))
    }

    pub fn fingerprint(&self, hash: &mut Sha256) {
        // Include file access rules, so a previously displayed choice cannot
        // silently overwrite an external permission or symlink change.
        for value in [
            format!("{:?}", self.path),
            format!("{:?}", self.target),
            format!("{:?}", self.permissions),
            format!("{:?}", self.access),
        ] {
            hash.update(value.len().to_le_bytes());
            hash.update(value.as_bytes());
        }
        hash.update(Sha256::digest(self.text.as_bytes()));
    }

    pub fn stage(&self, text: &str) -> Result<tempfile::NamedTempFile, String> {
        if self.permissions.readonly() {
            return Err(
                "The destination kubeconfig is read-only; its context was not changed.".into(),
            );
        }
        let mut stage = tempfile::NamedTempFile::new_in(self.target.parent().unwrap())
            .map_err(|_| "Cannot stage the kubeconfig update.")?;
        #[cfg(unix)]
        self.access.apply(stage.as_file(), &self.permissions)?;
        #[cfg(not(unix))]
        stage
            .as_file()
            .set_permissions(self.permissions.clone())
            .map_err(|_| "Cannot preserve kubeconfig permissions.")?;
        #[cfg(windows)]
        windows::protect_stage(stage.path(), &self.access)?;
        stage
            .write_all(text.as_bytes())
            .and_then(|_| stage.as_file().sync_all())
            .map_err(|_| "Cannot write the staged kubeconfig update.")?;
        Ok(stage)
    }

    pub fn replace(&self, stage: tempfile::NamedTempFile) -> Result<(), String> {
        #[cfg(windows)]
        windows::replace(stage, &self.target)?;
        #[cfg(not(windows))]
        stage
            .persist(&self.target)
            .map_err(|_| "Cannot replace kubeconfig; the original was preserved.")?;
        Ok(())
    }
}

pub(super) struct Locks(Vec<(PathBuf, File)>);
impl Locks {
    pub fn acquire(paths: &[PathBuf], sources: &[Source]) -> Result<Self, String> {
        let mut names = paths.to_vec();
        // Lock canonical targets too, so two paths through a symlink cannot
        // race one another; lexical paths remain compatible with client-go.
        names.extend(sources.iter().map(|s| s.target.clone()));
        // macOS commonly exposes the same parent as /var and /private/var.
        // Canonicalize parents before sorting/acquiring locks, otherwise a
        // single writer can conflict with its own lock through a directory link.
        let mut names = names
            .into_iter()
            .map(|path| {
                let parent = path
                    .parent()
                    .ok_or("Cannot resolve a kubeconfig lock directory.")?;
                fs::create_dir_all(parent)
                    .map_err(|_| "Cannot create a kubeconfig lock directory.")?;
                let parent = parent
                    .canonicalize()
                    .map_err(|_| "Cannot resolve a kubeconfig lock directory.")?;
                Ok(parent.join(path.file_name().ok_or("Invalid kubeconfig filename.")?))
            })
            .collect::<Result<Vec<_>, String>>()?;
        names.sort();
        names.dedup();
        let mut locks = Self(Vec::new());
        for path in names {
            let mut name = path.into_os_string();
            name.push(".lock");
            let path = PathBuf::from(name);
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let file = match options.open(&path) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists
                    && locks.0.iter().any(|(_, owned)| owns_lock(&path, owned)) => continue,
                Err(_) => return Err("Kubeconfig is locked or not writable. Finish the other update, then refresh and try again.".into()),
            };
            locks.0.push((path, file));
        }
        Ok(locks)
    }
}
impl Drop for Locks {
    fn drop(&mut self) {
        for (path, file) in self.0.drain(..).rev() {
            let owned = owns_lock(&path, &file);
            drop(file);
            if owned {
                let _ = fs::remove_file(path);
            }
        }
    }
}

// Different filename casing can refer to the same lock on Windows and macOS.
// Compare the kernel file identity, never assume a filesystem is case-insensitive
// and never remove a lock another writer substituted while ours was held.
fn owns_lock(path: &Path, owned: &File) -> bool {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let Ok(other) = options.open(path) else {
        return false;
    };
    identity(owned).is_some_and(|id| Some(id) == identity(&other))
}
#[cfg(unix)]
fn identity(file: &File) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata().ok()?;
    metadata
        .is_file()
        .then_some((metadata.dev(), metadata.ino()))
}
#[cfg(windows)]
fn identity(file: &File) -> Option<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // The handle is live and Windows writes the complete structure on success.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return None;
    }
    // Success above initialized every field.
    let info = unsafe { info.assume_init() };
    Some((
        u64::from(info.dwVolumeSerialNumber),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lock_identity_recognizes_aliases_and_does_not_remove_a_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config");
        let locks = Locks::acquire(&[path], &[]).unwrap();
        let lock = dir.path().join("config.lock");
        let alias = dir.path().join("alias.lock");
        fs::hard_link(&lock, &alias).unwrap();
        assert!(owns_lock(&alias, &locks.0[0].1));
        fs::rename(&lock, dir.path().join("previous.lock")).unwrap();
        fs::write(&lock, "another writer").unwrap();
        assert!(!owns_lock(&lock, &locks.0[0].1));
        drop(locks);
        assert_eq!(fs::read_to_string(&lock).unwrap(), "another writer");
    }
}
