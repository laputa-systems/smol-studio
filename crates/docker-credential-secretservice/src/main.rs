#[cfg(target_os = "linux")]
mod linux;

fn main() -> std::process::ExitCode {
    #[cfg(target_os = "linux")]
    if let Err(message) = linux::run() {
        // Docker's helper protocol consumes errors on stdout, including its
        // exact credentials-not-found sentinel. Never print input or secrets.
        println!("{message}");
        return std::process::ExitCode::FAILURE;
    }
    #[cfg(not(target_os = "linux"))]
    {
        println!("This credential helper requires Linux Secret Service.");
        return std::process::ExitCode::FAILURE;
    }
    #[cfg(target_os = "linux")]
    std::process::ExitCode::SUCCESS
}
