use std::{
    io,
    mem::{self, size_of},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::net::UnixStream,
    },
    time::{Duration, Instant},
};

const COUNT: usize = 4;
const CHANNEL: RawFd = 3;
const VERSION: u8 = 2;

fn addresses() -> [SocketAddr; COUNT] {
    [
        (IpAddr::V4(Ipv4Addr::LOCALHOST), 80).into(),
        (IpAddr::V4(Ipv4Addr::LOCALHOST), 443).into(),
        (IpAddr::V6(Ipv6Addr::LOCALHOST), 80).into(),
        (IpAddr::V6(Ipv6Addr::LOCALHOST), 443).into(),
    ]
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid web socket handoff")
}
fn syscall(result: libc::c_int) -> io::Result<()> {
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Entry point for the installed one-shot helper. No elevated operation can be
/// selected by input: the entire root operation is binding these four sockets.
pub fn run() -> io::Result<()> {
    if std::env::args_os().len() != 1 {
        return Err(invalid());
    }
    // A setuid installation retains the invoking user as the real UID. Refuse
    // an interactive root invocation: there must be an unprivileged recipient.
    let uid = unsafe { libc::getuid() };
    let gid = unsafe { libc::getgid() };
    if uid == 0 || unsafe { libc::geteuid() } != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let channel = checked_channel(CHANNEL, uid)?;
    channel.set_write_timeout(Some(Duration::from_secs(2)))?;
    let listeners = bind(addresses())?;
    // Do not handle any protocol data while privileged. No request is read.
    unsafe {
        syscall(libc::setgroups(0, std::ptr::null()))?;
        syscall(libc::setgid(gid))?;
        syscall(libc::setuid(uid))?;
        if libc::geteuid() != uid || libc::getegid() != gid || libc::setuid(0) == 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    send(&channel, &listeners)?;
    // Darwin must adopt the listeners before their creator exits. This is a
    // bounded acknowledgment after permanently dropping privileges, not an RPC.
    await_receipt(&channel, Duration::from_secs(5))
}

fn checked_channel(fd: RawFd, uid: libc::uid_t) -> io::Result<UnixStream> {
    let mut address: libc::sockaddr_storage = unsafe { mem::zeroed() };
    let mut length = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    unsafe {
        syscall(libc::getpeername(
            fd,
            (&mut address as *mut libc::sockaddr_storage).cast(),
            &mut length,
        ))?;
    }
    if address.ss_family as libc::c_int != libc::AF_UNIX
        || socket_option(fd, libc::SO_TYPE)? != libc::SOCK_STREAM
    {
        return Err(invalid());
    }
    #[cfg(target_os = "linux")]
    {
        let mut peer: libc::ucred = unsafe { mem::zeroed() };
        let mut size = size_of::<libc::ucred>() as libc::socklen_t;
        unsafe {
            syscall(libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut peer as *mut libc::ucred).cast(),
                &mut size,
            ))?;
        }
        if peer.uid != uid {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut peer_uid = 0;
        let mut peer_gid = 0;
        unsafe {
            syscall(libc::getpeereid(fd, &mut peer_uid, &mut peer_gid))?;
        }
        if peer_uid != uid {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    // Ownership of inherited fd 3 transfers to this short-lived helper.
    Ok(unsafe { UnixStream::from_raw_fd(fd) })
}

fn socket_option(fd: RawFd, option: libc::c_int) -> io::Result<libc::c_int> {
    let mut value = 0;
    let mut size = size_of::<libc::c_int>() as libc::socklen_t;
    unsafe {
        syscall(libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            option,
            (&mut value as *mut libc::c_int).cast(),
            &mut size,
        ))?;
    }
    if size as usize != size_of::<libc::c_int>() {
        return Err(invalid());
    }
    Ok(value)
}

fn is_listener(fd: RawFd) -> io::Result<bool> {
    #[cfg(target_os = "macos")]
    {
        // Darwin defines SO_ACCEPTCONN but getsockopt rejects it. Read the
        // public TCP_CONNECTION_INFO state (TCPS_LISTEN in netinet/tcp_fsm.h).
        let mut info: libc::tcp_connection_info = unsafe { mem::zeroed() };
        let mut size = size_of::<libc::tcp_connection_info>() as libc::socklen_t;
        unsafe {
            syscall(libc::getsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_CONNECTION_INFO,
                (&mut info as *mut libc::tcp_connection_info).cast(),
                &mut size,
            ))?;
        }
        // Only the first byte is required; older macOS releases may return a
        // shorter version of this extensible structure.
        Ok(size >= 1 && info.tcpi_state == 1)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(socket_option(fd, libc::SO_ACCEPTCONN)? == 1)
    }
}

fn bind(addresses: [SocketAddr; COUNT]) -> io::Result<[TcpListener; COUNT]> {
    let mut listeners = Vec::with_capacity(COUNT);
    for address in addresses {
        let socket = socket2::Socket::new(
            socket2::Domain::for_address(address),
            socket2::Type::STREAM,
            Some(socket2::Protocol::TCP),
        )?;
        // Allow a clean restart while old accepted connections are in TIME_WAIT,
        // but never share a live listener with another process (no REUSEPORT).
        socket.set_reuse_address(true)?;
        if address.is_ipv6() {
            socket.set_only_v6(true)?;
        }
        socket.bind(&address.into())?;
        socket.listen(128)?;
        socket.set_nonblocking(true)?;
        listeners.push(TcpListener::from(socket));
    }
    // If any bind failed, all earlier listeners have already been closed.
    listeners.try_into().map_err(|_| invalid())
}

fn await_receipt(channel: &UnixStream, timeout: Duration) -> io::Result<()> {
    let mut byte = 0u8;
    let mut vector = libc::iovec {
        iov_base: (&mut byte as *mut u8).cast(),
        iov_len: 1,
    };
    let mut message: libc::msghdr = unsafe { mem::zeroed() };
    message.msg_iov = &mut vector;
    message.msg_iovlen = 1;
    // No control buffer: any unsolicited rights are closed by the kernel.
    let read = receive_message(channel, &mut message, libc::MSG_DONTWAIT, timeout)?;
    if read != 1 || byte != VERSION || message.msg_flags & libc::MSG_CTRUNC != 0 {
        return Err(invalid());
    }
    Ok(())
}

fn control_buffer(count: usize) -> Vec<usize> {
    let bytes = unsafe { libc::CMSG_SPACE((count * size_of::<RawFd>()) as _) } as usize;
    vec![0; bytes.div_ceil(size_of::<usize>())]
}
fn send(channel: &UnixStream, listeners: &[TcpListener; COUNT]) -> io::Result<()> {
    send_fds(
        channel,
        &listeners.each_ref().map(AsRawFd::as_raw_fd),
        VERSION,
    )
}
fn send_fds(channel: &UnixStream, fds: &[RawFd], mut byte: u8) -> io::Result<()> {
    let mut vector = libc::iovec {
        iov_base: (&mut byte as *mut u8).cast(),
        iov_len: 1,
    };
    let mut control = control_buffer(fds.len());
    let mut message: libc::msghdr = unsafe { mem::zeroed() };
    message.msg_iov = &mut vector;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    // Allocation is usize-aligned, but Darwin aligns cmsghdr to four bytes.
    // Its kernel rejects extra allocation padding as a second control record.
    message.msg_controllen = unsafe { libc::CMSG_SPACE(std::mem::size_of_val(fds) as _) } as _;
    unsafe {
        let header = libc::CMSG_FIRSTHDR(&message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(std::mem::size_of_val(fds) as _) as _;
        let data = libc::CMSG_DATA(header).cast::<RawFd>();
        for (index, fd) in fds.iter().enumerate() {
            data.add(index).write_unaligned(*fd);
        }
        #[cfg(target_os = "linux")]
        let flags = libc::MSG_NOSIGNAL;
        #[cfg(not(target_os = "linux"))]
        let flags = 0;
        if libc::sendmsg(channel.as_raw_fd(), &message, flags) != 1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Receive the fixed four loopback listeners. Call during single-threaded
/// application startup: macOS lacks atomic close-on-exec for received rights.
/// Every descriptor is validated and marked close-on-exec before being returned.
pub fn receive(channel: &UnixStream) -> io::Result<[TcpListener; COUNT]> {
    receive_expected(channel, addresses())
}
fn receive_expected(
    channel: &UnixStream,
    expected: [SocketAddr; COUNT],
) -> io::Result<[TcpListener; COUNT]> {
    let mut byte = 0;
    let mut vector = libc::iovec {
        iov_base: (&mut byte as *mut u8).cast(),
        iov_len: 1,
    };
    // Room for extra descriptors so a malformed message can be rejected and
    // every delivered descriptor closed. The kernel closes truncated rights.
    let mut control = control_buffer(COUNT * 2);
    let mut message: libc::msghdr = unsafe { mem::zeroed() };
    message.msg_iov = &mut vector;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    let capacity = unsafe { libc::CMSG_SPACE((COUNT * 2 * size_of::<RawFd>()) as _) } as usize;
    message.msg_controllen = capacity as _;
    #[cfg(target_os = "linux")]
    let flags = libc::MSG_CMSG_CLOEXEC | libc::MSG_DONTWAIT;
    #[cfg(not(target_os = "linux"))]
    let flags = libc::MSG_DONTWAIT;
    let read = receive_message(channel, &mut message, flags, Duration::from_secs(5))?;
    let mut descriptors = Vec::new();
    let mut malformed = message.msg_controllen as usize > capacity;
    unsafe {
        let end = message.msg_control as usize + (message.msg_controllen as usize).min(capacity);
        let mut header = libc::CMSG_FIRSTHDR(&message);
        while !header.is_null() {
            if header as usize + size_of::<libc::cmsghdr>() > end {
                malformed = true;
                break;
            }
            let length = (*header).cmsg_len as usize;
            let prefix = libc::CMSG_LEN(0) as usize;
            if length < prefix {
                malformed = true;
                break;
            }
            let available = end - header as usize;
            malformed |= length > available;
            if (*header).cmsg_level == libc::SOL_SOCKET && (*header).cmsg_type == libc::SCM_RIGHTS {
                let payload = length.min(available).saturating_sub(prefix);
                malformed |= !payload.is_multiple_of(size_of::<RawFd>());
                let data = libc::CMSG_DATA(header).cast::<RawFd>();
                for index in 0..payload / size_of::<RawFd>() {
                    descriptors.push(OwnedFd::from_raw_fd(data.add(index).read_unaligned()));
                }
            }
            if malformed {
                break;
            }
            header = libc::CMSG_NXTHDR(&message, header);
        }
    }
    if malformed
        || read != 1
        || byte != VERSION
        || message.msg_flags & libc::MSG_CTRUNC != 0
        || descriptors.len() != COUNT
    {
        return Err(invalid());
    }
    let mut listeners = Vec::with_capacity(COUNT);
    for (fd, address) in descriptors.into_iter().zip(expected) {
        unsafe {
            syscall(libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC))?;
        }
        if socket_option(fd.as_raw_fd(), libc::SO_TYPE)? != libc::SOCK_STREAM
            || !is_listener(fd.as_raw_fd())?
        {
            return Err(invalid());
        }
        let listener = TcpListener::from(fd);
        if listener.local_addr()? != address {
            return Err(invalid());
        }
        listener.set_nonblocking(true)?;
        listeners.push(listener);
    }
    let listeners = listeners.try_into().map_err(|_| invalid())?;
    let acknowledgment = [VERSION];
    let sent = unsafe {
        libc::send(
            channel.as_raw_fd(),
            acknowledgment.as_ptr().cast(),
            acknowledgment.len(),
            libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
        )
    };
    if sent != 1 {
        return Err(io::Error::last_os_error());
    }
    Ok(listeners)
}

fn receive_message(
    channel: &UnixStream,
    message: &mut libc::msghdr,
    flags: libc::c_int,
    timeout: Duration,
) -> io::Result<isize> {
    // Darwin rejects SO_RCVTIMEO changes after the sender exits, even when its
    // message and rights are still queued. Poll without changing socket options.
    let deadline = Instant::now() + timeout;
    let capacity = message.msg_controllen;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Socket handoff timed out",
            ));
        }
        let mut ready = libc::pollfd {
            fd: channel.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let millis = remaining
            .as_millis()
            .saturating_add(1)
            .min(i32::MAX as u128) as i32;
        let polled = unsafe { libc::poll(&mut ready, 1, millis) };
        if polled < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if polled == 0 {
            continue;
        }
        if ready.revents & libc::POLLNVAL != 0 {
            return Err(io::Error::from_raw_os_error(libc::EBADF));
        }
        message.msg_controllen = capacity;
        message.msg_flags = 0;
        let read = unsafe { libc::recvmsg(channel.as_raw_fd(), message, flags) };
        if read >= 0 {
            return Ok(read);
        }
        let error = io::Error::last_os_error();
        if !matches!(
            error.kind(),
            io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
        ) {
            return Err(error);
        }
    }
}

#[cfg(test)]
mod tests;
