#[cfg(target_os = "macos")]
mod macos;

fn main() -> std::process::ExitCode {
    #[cfg(target_os = "macos")]
    match macos::run() {
        Ok(()) => return std::process::ExitCode::SUCCESS,
        Err(error) => eprintln!("Vifrost: {error}"),
    }

    #[cfg(not(target_os = "macos"))]
    eprintln!("client-macos requires macOS");

    std::process::ExitCode::FAILURE
}
