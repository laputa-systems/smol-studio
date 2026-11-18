//! Credential bytes stay in private files; host kubeconfigs receive only paths.
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub(super) fn protect(path: &Path) -> Result<(), String> {
    let metadata = path
        .symlink_metadata()
        .map_err(|_| "Cannot inspect private Kubernetes storage.")?;
    if !metadata.is_file() && !metadata.is_dir() {
        return Err(
            "Private Kubernetes storage must not contain symbolic links or special files.".into(),
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        if metadata.is_file() && metadata.nlink() != 1 {
            return Err(
                "Private Kubernetes credential files must not have additional links.".into(),
            );
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|_| "Cannot open private Kubernetes storage.")?;
        let opened = file
            .metadata()
            .map_err(|_| "Cannot inspect private Kubernetes storage.")?;
        if opened.dev() != metadata.dev()
            || opened.ino() != metadata.ino()
            || (opened.is_file() && opened.nlink() != 1)
        {
            return Err("Private Kubernetes storage changed while opening it.".into());
        }
        crate::config_access::unix::Access::make_private(&file, opened.is_dir())?;
    }
    #[cfg(windows)]
    crate::config_access::windows::make_private(path)?;
    Ok(())
}

pub(super) struct Store {
    root: PathBuf,
}
impl Store {
    pub fn existing_host() -> Result<Option<Self>, String> {
        let path = crate::preferences::directory()?.join("kubernetes-private");
        match fs::symlink_metadata(&path) {
            Ok(_) => Self::open(path).map(Some),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err("Cannot inspect private Kubernetes storage.".into()),
        }
    }
    pub fn host() -> Result<Self, String> {
        Self::open(crate::preferences::directory()?.join("kubernetes-private"))
    }
    pub fn open(root: PathBuf) -> Result<Self, String> {
        let parent = root
            .parent()
            .ok_or("Cannot locate Kubernetes credential storage.")?;
        fs::create_dir_all(parent).map_err(|_| "Cannot create Kubernetes credential storage.")?;
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        match builder.create(&root) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err("Cannot create private Kubernetes credential storage.".into()),
        }
        if !root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err("Private Kubernetes storage is not a regular directory.".into());
        }
        protect(&root)?;
        Ok(Self {
            root: root
                .canonicalize()
                .map_err(|_| "Cannot locate private Kubernetes storage.")?,
        })
    }
    pub fn temporary(&self) -> Result<tempfile::TempDir, String> {
        let directory = tempfile::Builder::new()
            .prefix("export-")
            .tempdir_in(&self.root)
            .map_err(|_| "Cannot prepare a private Kubernetes export.")?;
        protect(directory.path())?;
        Ok(directory)
    }
    pub fn identifier(&self) -> Result<String, String> {
        let destination = self.root.join("installation-id");
        if !destination.exists() {
            let mut bytes = [0u8; 32];
            getrandom::fill(&mut bytes)
                .map_err(|_| "Cannot create a Kubernetes installation identity.")?;
            let mut stage = tempfile::NamedTempFile::new_in(&self.root)
                .map_err(|_| "Cannot save the Kubernetes installation identity.")?;
            protect(stage.path())?;
            stage
                .write_all(&bytes)
                .and_then(|_| stage.as_file().sync_all())
                .map_err(|_| "Cannot save the Kubernetes installation identity.")?;
            match stage.persist_noclobber(&destination) {
                Ok(_) => {}
                Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err("Cannot publish the Kubernetes installation identity.".into()),
            }
        }
        protect(&destination)?;
        let bytes = read(&destination)?;
        if bytes.len() != 32 {
            return Err("The Kubernetes installation identity is invalid; existing contexts were preserved.".into());
        }
        Ok(format!("{:x}", Sha256::digest(&bytes)))
    }
    pub fn key(&self, bytes: &[u8]) -> Result<PathBuf, String> {
        if bytes.is_empty() || bytes.len() > 128 * 1024 {
            return Err("The cluster private key is invalid.".into());
        }
        let destination = self
            .root
            .join(format!("client-key-{:x}.pem", Sha256::digest(bytes)));
        let mut stage = tempfile::NamedTempFile::new_in(&self.root)
            .map_err(|_| "Cannot stage the cluster private key.")?;
        protect(stage.path())?;
        stage
            .write_all(bytes)
            .and_then(|_| stage.as_file().sync_all())
            .map_err(|_| "Cannot save the cluster private key.")?;
        match stage.persist_noclobber(&destination) {
            Ok(_) => {}
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                protect(&destination)?;
                if read(&destination)?.as_slice() != bytes {
                    return Err("The saved cluster private key was changed outside Studio.".into());
                }
            }
            Err(_) => return Err("Cannot publish the private cluster key.".into()),
        }
        Ok(destination)
    }
}

pub(super) fn read(path: &Path) -> Result<Zeroizing<Vec<u8>>, String> {
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= super::file::LIMIT as u64)
    {
        return Err("The runtime did not export a bounded regular kubeconfig file.".into());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|_| "Cannot read the private cluster credentials.")?;
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(super::file::LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read the private cluster credentials.")?;
    if bytes.len() > super::file::LIMIT {
        return Err("The exported kubeconfig is too large.".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protecting_a_hard_link_does_not_change_the_shared_file() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original");
        let alias = dir.path().join("alias");
        fs::write(&original, b"shared data").unwrap();
        fs::hard_link(&original, &alias).unwrap();
        let before = fs::metadata(&original).unwrap().permissions();
        assert!(protect(&alias).is_err());
        assert_eq!(fs::metadata(&original).unwrap().permissions(), before);
        assert_eq!(fs::read(&original).unwrap(), b"shared data");
    }
    #[test]
    fn private_key_is_reused_and_a_modified_or_linked_file_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        let key = store.key(b"fixture private key").unwrap();
        assert_eq!(store.key(b"fixture private key").unwrap(), key);
        fs::write(&key, "external edit").unwrap();
        assert!(store.key(b"fixture private key").is_err());
        assert_eq!(fs::read(&key).unwrap(), b"external edit");
        let stage = store.temporary().unwrap();
        assert!(stage.path().is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            assert_eq!(
                fs::metadata(&key).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(stage.path()).unwrap().permissions().mode() & 0o777,
                0o700
            );
            fs::remove_file(&key).unwrap();
            symlink(dir.path().join("unrelated"), &key).unwrap();
            assert!(store.key(b"fixture private key").is_err());
            assert!(!dir.path().join("unrelated").exists());
        }
    }
}
