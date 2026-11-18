//! A short-lived binder, not a server: only loopback TCP ports 80 and 443,
//! no caller-selected addresses, files, commands or configuration. The installed
//! helper hands four listeners to its caller over inherited Unix socket fd 3,
//! after permanently dropping privilege, and exits. Studio owns their lifetime.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{receive, run};
