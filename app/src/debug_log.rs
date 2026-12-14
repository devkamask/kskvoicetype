//! Отладочный журнал причин отказа вставки. Текст диктовки и содержимое полей сюда не пишутся.

use std::{env, fmt, fs, io::Write, path::PathBuf, sync::OnceLock};
use windows::Win32::System::SystemInformation::GetLocalTime;

static PATH: OnceLock<PathBuf> = OnceLock::new();

pub fn init(enabled: bool) {
    if enabled && let Some(base) = env::var_os("LOCALAPPDATA") {
        let dir = PathBuf::from(base).join("KskVoiceType");
        if fs::create_dir_all(&dir).is_ok() {
            let _ = PATH.set(dir.join("debug.log"));
        }
    }
}

pub fn enabled() -> bool {
    PATH.get().is_some()
}

/// Дописывает строку. `id` равен 0 для событий вне сессии. Ошибки записи игнорируются.
pub fn write(id: u64, event: fmt::Arguments<'_>) {
    let Some(path) = PATH.get() else {
        return;
    };
    let now = unsafe { GetLocalTime() };
    // Одна запись целой строкой, чтобы строки двух потоков не перемешивались.
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} #{id} {event}\r\n",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond, now.wMilliseconds,
    );
    if let Ok(mut file) = fs::OpenOptions::new().append(true).create(true).open(path) {
        let _ = file.write_all(line.as_bytes());
    }
}
