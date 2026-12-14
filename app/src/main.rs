#![windows_subsystem = "windows"]

#[cfg(windows)]
mod config;
#[cfg(windows)]
mod ctrl_space;
#[cfg(windows)]
mod debug_log;
#[cfg(windows)]
mod editor;
#[cfg(windows)]
mod placement;
#[cfg(windows)]
mod recognition;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod ui;

#[cfg(windows)]
fn main() {
    if let Err(error) = ui::run() {
        eprintln!("{error}");
        use windows::{
            Win32::UI::WindowsAndMessaging::*,
            core::{HSTRING, w},
        };
        unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(error.to_string()),
                w!("KskVoiceType"),
                MB_ICONERROR,
            );
        }
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("KskVoiceType requires Windows 10 1703 x64 or newer");
    std::process::exit(1);
}
