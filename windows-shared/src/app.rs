use std::{
    cell::RefCell,
    mem::size_of,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Gdi::*,
        System::{Com::*, LibraryLoader::GetModuleHandleW, RemoteDesktop::*},
        UI::{Accessibility::*, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::{Error, Result, w},
};

use crate::{
    draft::{self, Draft},
    target::{self, Target},
};
use windows_shared::keyboard::{self, Chord as Shifts, Input, Transition};

const FINAL: &str = "Проверь pull request в GitHub.";
const HYPOTHESES: &[&str] = &[
    "Проверь…",
    "Проверь full request…",
    "Проверь pull request в GitHub",
];
const TIMER: usize = 1;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

struct Session {
    started: Instant,
    target: Option<Target>,
    hypothesis: usize,
}

struct Delivery {
    target: Target,
    units: Vec<u16>,
    sent: usize,
    last_send: Instant,
    interrupted: bool,
}

struct App {
    shifts: Shifts,
    draft: Draft,
    automation: IUIAutomation,
    session: Option<Session>,
    delivery: Option<Delivery>,
    last: Option<&'static str>,
    status: &'static str,
    locked: bool,
}

impl App {
    fn raw_input(&mut self, window: HWND, data: LPARAM) {
        if self.locked {
            return;
        }
        match keyboard::read(data) {
            Ok(Input::Key {
                scan,
                device,
                pressed,
            }) if self.shifts.contains(scan) => match self.shifts.update(scan, device, pressed) {
                Transition::Start => self.start(window),
                Transition::Stop => self.finish(window),
                Transition::None => {}
            },
            Ok(Input::Key { pressed: true, .. } | Input::MouseButtons) => self.invalidate_target(),
            Ok(_) => {}
            Err(_) => self.cancel(window),
        }
    }

    fn start(&mut self, window: HWND) {
        if self.delivery.is_some() {
            return;
        }
        // Other modifiers can turn injected Unicode into editor commands.
        let modifiers_up = [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
            .into_iter()
            .all(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) >= 0 });
        let target = modifiers_up
            .then(|| Target::capture(&self.automation))
            .flatten();
        if unsafe { SetTimer(Some(window), TIMER, 100, None) } == 0 {
            self.status = "Не удалось запустить таймер";
        } else {
            self.session = Some(Session {
                started: Instant::now(),
                target,
                hypothesis: 0,
            });
        }
        repaint(window);
    }

    fn invalidate_target(&mut self) {
        if let Some(session) = &mut self.session {
            session.target = None;
        }
        if let Some(delivery) = &mut self.delivery {
            delivery.interrupted = true;
        }
    }

    fn tick(&mut self, window: HWND) {
        if self.delivery.is_some() {
            self.deliver(window);
            return;
        }
        let Some(session) = &mut self.session else {
            return;
        };
        if session
            .target
            .as_ref()
            .is_some_and(|target| !target.matches(&self.automation))
        {
            session.target = None;
        }
        let index = (session.started.elapsed().as_millis() / 650) as usize;
        let hypothesis = index.min(HYPOTHESES.len() - 1);
        if session.hypothesis != hypothesis {
            session.hypothesis = hypothesis;
            repaint(window);
        }
    }

    fn finish(&mut self, window: HWND) {
        let Some(session) = self.session.take() else {
            return;
        };
        unsafe {
            let _ = KillTimer(Some(window), TIMER);
        }
        self.last = Some(FINAL);
        if let Some(target) = session
            .target
            .filter(|target| target.matches(&self.automation))
        {
            if unsafe { SetTimer(Some(window), TIMER, 25, None) } == 0 {
                self.status = "Не удалось начать ввод · скопируй итог";
            } else {
                self.status = "Ввод текста…";
                self.delivery = Some(Delivery {
                    target,
                    units: FINAL.encode_utf16().collect(),
                    sent: 0,
                    last_send: Instant::now(),
                    interrupted: false,
                });
                self.deliver(window);
            }
        } else {
            self.status = "Позиция не подтверждена · скопируй итог";
        }
        repaint(window);
    }

    fn deliver(&mut self, window: HWND) {
        let Some(delivery) = self.delivery.as_mut() else {
            return;
        };
        let status = if delivery.interrupted || !delivery.target.still_focused(&self.automation) {
            "Цель ввода потеряна · скопируй итог"
        } else if delivery.sent > 0 && !delivery.target.received(&delivery.units[..delivery.sent]) {
            // A WinUI editor can process VK_PACKET asynchronously. Wait for the
            // previous character before sending another one, without retrying it.
            if delivery.last_send.elapsed() < Duration::from_millis(250) {
                return;
            }
            "Редактор не подтвердил ввод · скопируй итог"
        } else if delivery.sent == delivery.units.len() {
            "Текст введён"
        } else if !delivery.target.still_focused(&self.automation) {
            "Цель ввода потеряна · скопируй итог"
        } else {
            match target::send_unit(delivery.units[delivery.sent]) {
                2 => {
                    delivery.sent += 1;
                    delivery.last_send = Instant::now();
                    return;
                }
                0 if delivery.sent == 0 => "Windows отклонила ввод · скопируй итог",
                _ => "Ввод прерван · скопируй итог",
            }
        };
        self.delivery = None;
        unsafe {
            let _ = KillTimer(Some(window), TIMER);
        }
        self.status = status;
        repaint(window);
    }

    fn cancel(&mut self, window: HWND) {
        self.shifts = Shifts::default();
        let delivery = self.delivery.take();
        if self.session.take().is_some() || delivery.is_some() {
            unsafe {
                let _ = KillTimer(Some(window), TIMER);
            }
            self.status = "Сессия отменена";
            repaint(window);
        }
    }

    fn click(&mut self, window: HWND, point: LPARAM) -> bool {
        let dpi = unsafe { GetDpiForWindow(window) } as f32;
        let x = f32::from(point.0 as i16) * 96.0 / dpi;
        let y = f32::from((point.0 >> 16) as i16) * 96.0 / dpi;
        if !(draft::BUTTON_TOP..draft::BUTTON_BOTTOM).contains(&y) {
            return false;
        }
        if (draft::CLOSE.0..draft::CLOSE.1).contains(&x) {
            return true;
        }
        if self.session.is_none()
            && self.delivery.is_none()
            && (draft::COPY.0..draft::COPY.1).contains(&x)
            && let Some(text) = self.last
        {
            self.status = if target::copy(window, text).is_ok() {
                "Итог скопирован"
            } else {
                "Ошибка буфера обмена · повтори копирование"
            };
            repaint(window);
        }
        false
    }
}

pub fn run() -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let result = run_window();
        APP.with(|app| app.borrow_mut().take());
        CoUninitialize();
        result
    }
}

unsafe fn run_window() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let automation: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        automation.SetConnectionTimeout(250)?;
        automation.SetTransactionTimeout(250)?;
        let state = App {
            shifts: Shifts::default(),
            draft: Draft::new()?,
            automation: automation.into(),
            session: None,
            delivery: None,
            last: None,
            status: "Готово",
            locked: false,
        };
        APP.with(|app| app.replace(Some(state)));

        let instance = GetModuleHandleW(None)?.into();
        let class = w!("KskVoiceTypeWindowsStand");
        if RegisterClassW(&WNDCLASSW {
            hInstance: instance,
            lpszClassName: class,
            lpfnWndProc: Some(window_proc),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        }) == 0
        {
            return Err(Error::from_thread());
        }
        let window = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_APPWINDOW,
            class,
            w!("KskVoiceType · Windows stand"),
            WS_POPUP,
            0,
            0,
            draft::WIDTH,
            draft::HEIGHT,
            None,
            None,
            Some(instance),
            None,
        )?;
        let result = message_loop(window);
        if IsWindow(Some(window)).as_bool() {
            let _ = DestroyWindow(window);
        }
        result
    }
}

unsafe fn message_loop(window: HWND) -> Result<()> {
    unsafe {
        keyboard::register(window)?;
        WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION)?;
        APP.with(|app| app.borrow_mut().as_mut().unwrap().draft.watch_theme(window))?;
        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info).ok()?;
        let area = info.rcWork;
        // First move onto the intended monitor so Windows supplies its DPI.
        SetWindowPos(
            window,
            None,
            area.left + 20,
            area.top + 20,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE,
        )?;
        let dpi = GetDpiForWindow(window) as i32;
        let width = draft::WIDTH * dpi / 96;
        let height = draft::HEIGHT * dpi / 96;
        SetWindowPos(
            window,
            None,
            area.right - width - 16,
            area.bottom - height - 16,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER,
        )?;

        let hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(foreground_event),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        if hook.is_invalid() {
            return Err(Error::from_thread());
        }
        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        let result = loop {
            let mut msg = MSG::default();
            match GetMessageW(&mut msg, None, 0, 0).0 {
                -1 => break Err(Error::from_thread()),
                0 => break Ok(()),
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        };
        let _ = UnhookWinEvent(hook);
        result
    }
}

unsafe extern "system" fn foreground_event(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut()
            && let Some(app) = app.as_mut()
        {
            app.invalidate_target();
        }
    });
}

fn repaint(window: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(window), None, false);
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match message {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => return LRESULT(1),
            WM_DESTROY => {
                let _ = WTSUnRegisterSessionNotification(window);
                PostQuitMessage(0);
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                let rect = &*(lparam.0 as *const windows::Win32::Foundation::RECT);
                let _ = SetWindowPos(
                    window,
                    None,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            _ => {}
        }
        let close = APP.with(|app| {
            let Ok(mut app) = app.try_borrow_mut() else {
                return false;
            };
            let Some(app) = app.as_mut() else {
                return false;
            };
            match message {
                WM_INPUT => app.raw_input(window, lparam),
                WM_INPUT_DEVICE_CHANGE if wparam.0 as u32 == GIDC_REMOVAL => app.cancel(window),
                WM_WTSSESSION_CHANGE
                    if matches!(wparam.0 as u32, WTS_SESSION_LOCK | WTS_SESSION_UNLOCK) =>
                {
                    app.locked = wparam.0 as u32 == WTS_SESSION_LOCK;
                    app.cancel(window);
                }
                WM_TIMER if wparam.0 == TIMER => app.tick(window),
                WM_LBUTTONUP => return app.click(window, lparam),
                WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | draft::THEME_CHANGED => repaint(window),
                WM_SIZE | WM_DPICHANGED => {
                    app.draft.resize();
                    repaint(window);
                }
                WM_PAINT => {
                    let mut paint = PAINTSTRUCT::default();
                    BeginPaint(window, &mut paint);
                    let (title, text, copy) = match &app.session {
                        Some(session) => ("Черновик", HYPOTHESES[session.hypothesis], false),
                        None => (
                            app.status,
                            app.last.unwrap_or("Удерживай левый и правый Shift"),
                            app.last.is_some() && app.delivery.is_none(),
                        ),
                    };
                    let _ = app.draft.paint(window, title, text, copy);
                    let _ = EndPaint(window, &paint);
                }
                _ => {}
            }
            false
        });
        if close {
            let _ = DestroyWindow(window);
        }
        if message == WM_PAINT {
            return LRESULT(0);
        }
        // DefWindowProc must see WM_INPUT so Windows can release its input data.
        DefWindowProcW(window, message, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_on_second_shift_and_stops_on_first_release() {
        for (first, second) in [(0x2a, 0x36), (0x36, 0x2a)] {
            for (released, remaining) in [(first, second), (second, first)] {
                let mut shifts = Shifts::default();
                assert_eq!(shifts.update(first, 1, true), Transition::None);
                assert_eq!(shifts.update(second, 1, true), Transition::Start);
                assert_eq!(shifts.update(second, 1, true), Transition::None);
                assert_eq!(shifts.update(released, 1, false), Transition::Stop);
                assert_eq!(shifts.update(remaining, 1, true), Transition::None);
                assert_eq!(shifts.update(remaining, 1, false), Transition::None);
            }
        }
    }
}
