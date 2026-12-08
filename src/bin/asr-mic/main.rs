#[cfg(windows)]
mod capture;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    match capture::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("asr-mic requires Windows and WASAPI");
    std::process::ExitCode::FAILURE
}
