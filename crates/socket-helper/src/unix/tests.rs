use super::*;
use std::{
    io::{Read, Write},
    net::TcpStream,
    os::{fd::IntoRawFd, unix::process::CommandExt},
    process::{Command, Stdio},
};

// These tests fork and pass descriptors, matching the single-threaded startup
// contract; do not let another fixture fork while testing listener release.
static PROCESS_FIXTURE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn accept_ready(listener: &TcpListener) -> TcpStream {
    let mut ready = libc::pollfd {
        fd: listener.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    assert_eq!(unsafe { libc::poll(&mut ready, 1, 2000) }, 1);
    let stream = listener.accept().unwrap().0;
    // macOS inherits the listener's nonblocking flag; Linux does not.
    stream.set_nonblocking(false).unwrap();
    stream
}

fn ephemeral() -> [SocketAddr; COUNT] {
    [SocketAddr::from((Ipv4Addr::LOCALHOST, 0)); COUNT]
}

#[test]
fn listeners_survive_sender_process_exit_and_are_close_on_exec() {
    let _fixture = PROCESS_FIXTURE.lock().unwrap_or_else(|e| e.into_inner());
    const CHILD: &str = "SMOL_SOCKET_HANDOFF_TEST";
    if std::env::var_os(CHILD).is_some() {
        let mut channel = unsafe { UnixStream::from_raw_fd(CHANNEL) };
        channel
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let listeners = bind(ephemeral()).unwrap();
        // Only the test announces OS-allocated ports. The installed executable
        // has no configurable ports and sends only the fixed protocol marker.
        for listener in &listeners {
            channel
                .write_all(&listener.local_addr().unwrap().port().to_be_bytes())
                .unwrap();
        }
        send(&channel, &listeners).unwrap();
        return;
    }
    let (mut channel, peer) = UnixStream::pair().unwrap();
    channel
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let peer_fd = peer.as_raw_fd();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "unix::tests::listeners_survive_sender_process_exit_and_are_close_on_exec",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    unsafe {
        command.pre_exec(move || {
            syscall(libc::dup2(peer_fd, CHANNEL))?;
            syscall(libc::fcntl(CHANNEL, libc::F_SETFD, 0))
        });
    }
    let child = command.spawn().unwrap();
    drop(peer);
    let mut expected = ephemeral();
    for address in &mut expected {
        let mut port = [0; 2];
        channel.read_exact(&mut port).unwrap();
        address.set_port(u16::from_be_bytes(port));
    }
    let listeners = receive_expected(&channel, expected).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for listener in listeners {
        assert_ne!(
            unsafe { libc::fcntl(listener.as_raw_fd(), libc::F_GETFD) } & libc::FD_CLOEXEC,
            0
        );
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client.write_all(b"x").unwrap();
        let mut accepted = accept_ready(&listener);
        accepted
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut byte = [0];
        accepted.read_exact(&mut byte).unwrap();
        assert_eq!(byte, *b"x");
    }
}

#[test]
fn rejects_unexpected_ports_and_non_loopback_addresses() {
    let _fixture = PROCESS_FIXTURE.lock().unwrap_or_else(|e| e.into_inner());
    let listeners = bind(ephemeral()).unwrap();
    let (channel, peer) = UnixStream::pair().unwrap();
    send(&peer, &listeners).unwrap();
    assert!(receive(&channel).is_err()); // These are not 80/443.
    let wildcard: [TcpListener; COUNT] = (0..COUNT)
        .map(|_| TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let expected = wildcard
        .each_ref()
        .map(|l| SocketAddr::from((Ipv4Addr::LOCALHOST, l.local_addr().unwrap().port())));
    let (channel, peer) = UnixStream::pair().unwrap();
    send(&peer, &wildcard).unwrap();
    assert!(receive_expected(&channel, expected).is_err());
}

#[test]
fn rejects_files_and_connected_sockets_in_place_of_listeners() {
    let _fixture = PROCESS_FIXTURE.lock().unwrap_or_else(|e| e.into_inner());
    let file = tempfile::tempfile().unwrap();
    let (channel, peer) = UnixStream::pair().unwrap();
    send_fds(&peer, &[file.as_raw_fd(); COUNT], VERSION).unwrap();
    assert!(receive(&channel).is_err());
    let (channel, peer) = UnixStream::pair().unwrap();
    let (a, _b) = UnixStream::pair().unwrap();
    send_fds(&peer, &[a.as_raw_fd(); COUNT], VERSION).unwrap();
    assert!(receive(&channel).is_err());
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let accepted = accept_ready(&listener);
    let (channel, peer) = UnixStream::pair().unwrap();
    send_fds(&peer, &[accepted.as_raw_fd(); COUNT], VERSION).unwrap();
    assert!(receive_expected(&channel, [accepted.local_addr().unwrap(); COUNT]).is_err());
    let bound = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
    bound
        .bind(&SocketAddr::from((Ipv4Addr::LOCALHOST, 0)).into())
        .unwrap();
    let (channel, peer) = UnixStream::pair().unwrap();
    send_fds(&peer, &[bound.as_raw_fd(); COUNT], VERSION).unwrap();
    assert!(
        receive_expected(
            &channel,
            [bound.local_addr().unwrap().as_socket().unwrap(); COUNT]
        )
        .is_err()
    );
}

#[test]
fn receives_ipv4_and_ipv6_loopback_listeners() {
    let _fixture = PROCESS_FIXTURE.lock().unwrap_or_else(|e| e.into_inner());
    let listeners = bind([
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        SocketAddr::from((Ipv6Addr::LOCALHOST, 0)),
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        SocketAddr::from((Ipv6Addr::LOCALHOST, 0)),
    ])
    .unwrap();
    let expected = listeners.each_ref().map(|l| l.local_addr().unwrap());
    let (channel, peer) = UnixStream::pair().unwrap();
    send(&peer, &listeners).unwrap();
    let received = receive_expected(&channel, expected).unwrap();
    drop(listeners);
    for listener in received {
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client.write_all(b"x").unwrap();
        let mut accepted = accept_ready(&listener);
        accepted
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut byte = [0];
        accepted.read_exact(&mut byte).unwrap();
        assert_eq!(&byte, b"x");
    }
}

#[test]
fn rejects_malformed_and_truncated_rights_and_peer_disconnect() {
    let _fixture = PROCESS_FIXTURE.lock().unwrap_or_else(|e| e.into_inner());
    let listeners = bind(ephemeral()).unwrap();
    let expected = listeners.each_ref().map(|l| l.local_addr().unwrap());
    for (count, version) in [(3, VERSION), (6, VERSION), (20, VERSION), (4, VERSION + 1)] {
        let (channel, peer) = UnixStream::pair().unwrap();
        send_fds(&peer, &vec![listeners[0].as_raw_fd(); count], version).unwrap();
        assert!(receive_expected(&channel, expected).is_err());
    }
    let (channel, peer) = UnixStream::pair().unwrap();
    drop(peer);
    assert!(receive(&channel).is_err());
}

#[test]
fn inherited_channel_must_be_a_connected_unix_socket_of_the_invoking_user() {
    let _fixture = PROCESS_FIXTURE.lock().unwrap_or_else(|e| e.into_inner());
    let (channel, peer) = UnixStream::pair().unwrap();
    let own = unsafe { libc::getuid() };
    assert!(checked_channel(channel.as_raw_fd(), own.wrapping_add(1)).is_err());
    let fd = channel.into_raw_fd();
    let mut checked = checked_channel(fd, own).unwrap();
    (&peer).write_all(b"x").unwrap();
    let mut byte = [0];
    checked.read_exact(&mut byte).unwrap();
    assert_eq!(byte, *b"x");
    let file = tempfile::tempfile().unwrap();
    assert!(checked_channel(file.as_raw_fd(), own).is_err());
}

#[test]
fn does_not_share_an_occupied_listener_and_rebinds_after_shutdown() {
    let _fixture = PROCESS_FIXTURE.lock().unwrap_or_else(|e| e.into_inner());
    let listeners = bind(ephemeral()).unwrap();
    let addresses = listeners
        .each_ref()
        .map(|listener| listener.local_addr().unwrap());
    assert!(bind(addresses).is_err());
    let mut client = TcpStream::connect(addresses[0]).unwrap();
    let mut accepted = accept_ready(&listeners[0]);
    accepted.write_all(b"x").unwrap();
    accepted.shutdown(std::net::Shutdown::Both).unwrap();
    drop(accepted);
    let mut bytes = Vec::new();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    client.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"x");
    drop(client);
    drop(listeners);
    let rebound = bind(addresses).unwrap();
    assert_eq!(
        rebound
            .each_ref()
            .map(|listener| listener.local_addr().unwrap()),
        addresses
    );
}
