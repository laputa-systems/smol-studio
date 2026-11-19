use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

const BEGIN: &str = "# BEGIN SMOL STUDIO SSH";
const END: &str = "# END SMOL STUDIO SSH";

#[cfg(test)]
#[path = "ssh_config_tests.rs"]
mod tests;

fn include(path: &Path) -> Result<String, String> {
    let path = path
        .to_str()
        .ok_or("The SSH configuration path must be valid Unicode.")?;
    if path.contains(['\0', '\n', '\r', '"', '%', '$', '*', '?', '[', ']']) {
        return Err("The SSH configuration path contains unsupported characters.".into());
    }
    #[cfg(windows)]
    let path = path.replace('\\', "/");
    #[cfg(not(windows))]
    if path.contains('\\') {
        return Err("The SSH configuration path contains unsupported characters.".into());
    }
    Ok(format!("Include \"{path}\""))
}

fn update(before: &str, addition: &str) -> Result<String, String> {
    let mut includes = std::collections::BTreeSet::new();
    let rest = if before.contains(BEGIN) || before.contains(END) {
        if !before.starts_with(BEGIN)
            || before.matches(BEGIN).count() != 1
            || before.matches(END).count() != 1
        {
            return Err(
                "The Smol SSH configuration block was edited; its contents have been preserved."
                    .into(),
            );
        }
        let (block, rest) = before.split_once(END).unwrap();
        for line in block.lines().skip(1) {
            if line == "Host *" {
                continue;
            }
            if !line.starts_with("Include \"") || !line.ends_with('"') {
                return Err("The Smol SSH configuration block was edited; its contents have been preserved.".into());
            }
            includes.insert(line.to_owned());
        }
        rest.strip_prefix('\n').unwrap_or(rest)
    } else {
        before
    };
    includes.insert(addition.to_owned());
    // Reset Host after the includes so the user's original leading directives
    // still apply globally, rather than to the last generated machine alias.
    Ok(format!(
        "{BEGIN}\n{}\nHost *\n{END}\n{rest}",
        includes.into_iter().collect::<Vec<_>>().join("\n")
    ))
}

pub(super) fn install(home: &Path, generated: &Path) -> Result<(), String> {
    let addition = include(generated)?;
    if !generated.is_absolute() || !generated.is_file() {
        return Err("The environment's SSH configuration is missing.".into());
    }
    let ssh = home.join(".ssh");
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    match builder.create(&ssh) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && ssh.is_dir() => {}
        Err(error) => return Err(error.to_string()),
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = options
        .open(ssh.join(".smol-studio.lock"))
        .map_err(|e| e.to_string())?;
    let _lock = crate::shell_tools::LockedFile::new(
        lock,
        "Another editor connection is being prepared; try again.",
    )?;
    let entry = ssh.join("config");
    // Follow a user's dotfiles symlink without replacing the symlink itself.
    let path = match fs::symlink_metadata(&entry) {
        Ok(_) => entry.canonicalize().map_err(|e| e.to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => entry.clone(),
        Err(e) => return Err(e.to_string()),
    };
    let metadata = match fs::symlink_metadata(&path) {
        Ok(m) => Some(m),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    let mut before = String::new();
    if let Some(metadata) = &metadata {
        if !metadata.is_file() || metadata.len() > 1024 * 1024 {
            return Err(
                "The SSH configuration cannot be updated safely; it has been preserved.".into(),
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.uid() != unsafe { libc::getuid() } || metadata.nlink() != 1 {
                return Err(
                    "The SSH configuration must be owned by you and cannot be a hard link.".into(),
                );
            }
        }
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        options
            .open(&path)
            .map_err(|e| e.to_string())?
            .take(1024 * 1024 + 1)
            .read_to_string(&mut before)
            .map_err(|e| e.to_string())?;
        if before.len() > 1024 * 1024 {
            return Err("The SSH configuration is too large to update safely.".into());
        }
    }
    let after = update(&before, &addition)?;
    if after == before {
        return Ok(());
    }
    let parent = path
        .parent()
        .ok_or("Missing SSH configuration directory.")?;
    let mut stage = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    stage
        .write_all(after.as_bytes())
        .map_err(|e| e.to_string())?;
    if let Some(metadata) = &metadata {
        stage
            .as_file()
            .set_permissions(metadata.permissions())
            .map_err(|e| e.to_string())?;
    }
    stage.as_file().sync_all().map_err(|e| e.to_string())?;
    if metadata.is_some() {
        if entry.canonicalize().map_err(|e| e.to_string())? != path
            || fs::read_to_string(&path).map_err(|e| e.to_string())? != before
        {
            return Err(
                "The SSH configuration changed while preparing the editor; try again.".into(),
            );
        }
        let backup = parent.join("config.smol-studio-backup");
        if !backup.try_exists().map_err(|e| e.to_string())? {
            let mut saved = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
            saved
                .write_all(before.as_bytes())
                .map_err(|e| e.to_string())?;
            saved.as_file().sync_all().map_err(|e| e.to_string())?;
            saved.persist_noclobber(backup).map_err(|e| e.to_string())?;
        }
        stage.persist(path).map_err(|e| e.to_string())?;
    } else {
        stage.persist_noclobber(path).map_err(|e| e.to_string())?;
    }
    Ok(())
}
