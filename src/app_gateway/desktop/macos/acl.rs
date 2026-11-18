//! Inspect Darwin ACLs without launching a process before socket handoff.
use std::{
    fs::OpenOptions,
    io,
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::Path,
    ptr,
};

// Darwin <sys/acl.h>; these APIs are not exposed by the libc crate.
unsafe extern "C" {
    fn acl_get_fd_np(fd: libc::c_int, kind: libc::c_int) -> *mut libc::c_void;
    fn acl_valid(acl: *mut libc::c_void) -> libc::c_int;
    fn acl_get_entry(
        acl: *mut libc::c_void,
        entry_id: libc::c_int,
        entry: *mut *mut libc::c_void,
    ) -> libc::c_int;
    fn acl_free(acl: *mut libc::c_void) -> libc::c_int;
}

pub(super) fn has_entries(path: &Path) -> io::Result<bool> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    // ACL_TYPE_EXTENDED = 0x100; ACL_FIRST_ENTRY = 0 on Darwin. Unlike the
    // Linux API, Darwin returns 0 on success and EINVAL for an empty valid ACL.
    let acl = unsafe { acl_get_fd_np(file.as_raw_fd(), 0x100) };
    if acl.is_null() {
        let error = io::Error::last_os_error();
        // Darwin reports ENOENT when this valid, already-open file has no ACL;
        // opening first distinguishes that case from a missing path.
        return if error.raw_os_error() == Some(libc::ENOENT) {
            Ok(false)
        } else {
            Err(error)
        };
    }
    let result = if unsafe { acl_valid(acl) } != 0 {
        Err(io::Error::last_os_error())
    } else {
        let mut entry = ptr::null_mut();
        if unsafe { acl_get_entry(acl, 0, &mut entry) } == 0 {
            Ok(true)
        } else {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::EINVAL) {
                Ok(false)
            } else {
                Err(error)
            }
        }
    };
    unsafe { acl_free(acl) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_acl_entries_on_an_owned_file() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(!has_entries(file.path()).unwrap());
        let status = std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone deny delete"])
            .arg(file.path())
            .status()
            .unwrap();
        assert!(status.success());
        let result = has_entries(file.path());
        assert!(
            std::process::Command::new("/bin/chmod")
                .arg("-N")
                .arg(file.path())
                .status()
                .unwrap()
                .success()
        );
        assert!(result.unwrap());
    }
}
