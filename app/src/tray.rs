use std::mem::size_of;
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, POINT, WPARAM},
        UI::{
            Controls::{LIM_SMALL, LoadIconMetric},
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
    core::{Error, HSTRING, PCWSTR, Result, w},
};

pub const CALLBACK: u32 = WM_APP + 2;
const ICON: usize = 1;
const EXIT: usize = 1;
const FIRST_ENTRY: usize = 2;

pub struct Tray {
    data: NOTIFYICONDATAW,
}

impl Tray {
    pub fn new(window: HWND, instance: HINSTANCE) -> Result<Self> {
        let icon = unsafe { LoadIconMetric(Some(instance), PCWSTR(ICON as _), LIM_SMALL)? };
        let mut tray = Self {
            data: NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: window,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
                uCallbackMessage: CALLBACK,
                hIcon: icon,
                ..Default::default()
            },
        };
        tray.set_tip("Загрузка модели…");
        tray.add()?;
        Ok(tray)
    }

    pub fn add(&self) -> Result<()> {
        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &self.data).as_bool() {
                return Err(Error::from_thread());
            }
            let mut version = self.data;
            version.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            if !Shell_NotifyIconW(NIM_SETVERSION, &version).as_bool() {
                return Err(Error::from_thread());
            }
        }
        Ok(())
    }

    pub fn set_tip(&mut self, status: &str) {
        wide(&mut self.data.szTip, &format!("KskVoiceType · {status}"));
    }

    pub fn status(&mut self, text: &str) {
        self.set_tip(text);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &self.data);
        }
    }

    pub fn notify(&self, message: &str) {
        let mut notification = self.data;
        notification.uFlags = NIF_INFO;
        notification.dwInfoFlags = NIIF_INFO;
        wide(&mut notification.szInfoTitle, "KskVoiceType");
        wide(&mut notification.szInfo, message);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &notification);
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data);
            let _ = DestroyIcon(self.data.hIcon);
        }
    }
}

fn wide(destination: &mut [u16], text: &str) {
    destination.fill(0);
    let end = destination.len() - 1;
    for (slot, unit) in destination[..end].iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
    if (0xd800..=0xdbff).contains(&destination[end - 1]) {
        destination[end - 1] = 0;
    }
}

pub enum Selection {
    Copy(usize),
    Exit,
    Dismissed,
}

pub fn show_menu(
    window: HWND,
    entries: &[String],
    point: POINT,
    history_only: bool,
) -> Result<Selection> {
    unsafe {
        let history = Menu(CreatePopupMenu()?);
        if entries.is_empty() {
            AppendMenuW(history.0, MF_STRING | MF_GRAYED, 0, w!("История пуста"))?;
        }
        for (index, entry) in entries.iter().enumerate() {
            AppendMenuW(
                history.0,
                MF_STRING,
                FIRST_ENTRY + index,
                &HSTRING::from(label(entry)),
            )?;
        }
        let menu = if history_only {
            history
        } else {
            let menu = Menu(CreatePopupMenu()?);
            AppendMenuW(menu.0, MF_POPUP, history.0.0 as usize, w!("История"))?;
            // The parent owns its submenu from this point.
            std::mem::forget(history);
            AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null())?;
            AppendMenuW(menu.0, MF_STRING, EXIT, w!("Выход"))?;
            menu
        };
        let _ = SetForegroundWindow(window);
        let command = TrackPopupMenu(
            menu.0,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            point.x,
            point.y,
            None,
            window,
            None,
        )
        .0 as usize;
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        Ok(match command {
            0 => Selection::Dismissed,
            EXIT => Selection::Exit,
            entry if (FIRST_ENTRY..FIRST_ENTRY + entries.len()).contains(&entry) => {
                Selection::Copy(entry - FIRST_ENTRY)
            }
            _ => Selection::Dismissed,
        })
    }
}

struct Menu(HMENU);

impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

fn label(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut characters = line.chars();
    let mut label: String = characters.by_ref().take(64).collect();
    if characters.next().is_some() {
        label.push('…');
    }
    label.replace('&', "&&")
}
