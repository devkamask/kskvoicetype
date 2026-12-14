#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
use windows_shared::{draft, target};

fn main() {
    if let Err(error) = app::run() {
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
    }
}
