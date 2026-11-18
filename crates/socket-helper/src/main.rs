fn main() {
    #[cfg(unix)]
    let result = smol_studio_socket_helper::run();
    #[cfg(not(unix))]
    let result: std::io::Result<()> = Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "This platform does not require the Unix socket helper.",
    ));
    if result.is_err() {
        // Never include caller data, inherited environment or filesystem paths.
        eprintln!("Studio could not reserve its local web ports.");
        std::process::exit(1);
    }
}
