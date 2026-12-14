use crate::{
    config::{Config, Hotkey},
    ctrl_space, debug_log,
    editor::{self, Geometry, Origin},
    placement,
    recognition::{self, Recording},
    tray::{self, Tray},
};
use asr_wav::mic::StopCapture;
use std::{
    cell::RefCell,
    collections::VecDeque,
    error::Error,
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM,
            LRESULT, POINT, WPARAM,
        },
        Graphics::Gdi::*,
        System::{
            Com::*, LibraryLoader::GetModuleHandleW, RemoteDesktop::*,
            SystemInformation::GetTickCount, Threading::CreateMutexW,
        },
        UI::{Accessibility::*, WindowsAndMessaging::*},
    },
    core::w,
};
use windows_shared::{
    draft::{self, Draft},
    keyboard::{self, Chord, Input, Transition},
    target,
};

const TIMER: usize = 1;
const REPAINT_DRAFT: u32 = WM_APP + 3;
const POSITION_WAIT: Duration = Duration::from_millis(350);
const NOTICE_TIME: Duration = Duration::from_secs(4);
const HISTORY_NOTICE_TIME: Duration = Duration::from_secs(2);
const LISTENING: &str = "Слушаю...";

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

pub enum Event {
    Ready,
    Unavailable(String),
    Located(u64, Geometry),
    AudioReady(u64),
    Preview(u64, String),
    Finished(u64, Result<String, String>),
    Delivered(u64, bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Recording,
    Finishing,
    Delivering,
}

struct Session {
    id: u64,
    phase: Phase,
    stop: StopCapture,
    cancelled: Arc<AtomicBool>,
    invalidated: Arc<AtomicBool>,
    chord_pressed: Arc<AtomicBool>,
    monitor: HMONITOR,
    fallback: Geometry,
    geometry: Option<Geometry>,
    audio_ready: bool,
    started: Instant,
    input_time: u32,
}

impl Session {
    fn mark_audio_ready(&mut self, id: u64) {
        if self.id == id && self.phase == Phase::Recording {
            self.audio_ready = true;
        }
    }

    fn draft_geometry(&self, now: Instant) -> Option<&Geometry> {
        if !self.audio_ready || self.phase != Phase::Recording {
            return None;
        }
        self.geometry.as_ref().or_else(|| {
            (now.duration_since(self.started) >= POSITION_WAIT).then_some(&self.fallback)
        })
    }
}

struct App {
    draft: Draft,
    tray: Tray,
    editor: Sender<editor::Command>,
    recorder: Sender<Recording>,
    events: Receiver<Event>,
    chord: Option<Chord>,
    session: Option<Session>,
    history: VecDeque<String>,
    history_limit: usize,
    ready: bool,
    locked: bool,
    panel_open: bool,
    repaint_pending: bool,
    menu_open: bool,
    hide_at: Option<Instant>,
    sequence: u64,
    title: &'static str,
    text: String,
    taskbar_created: u32,
}

impl App {
    fn input(&mut self, window: HWND, data: LPARAM) {
        if self.locked {
            return;
        }
        match keyboard::read(data) {
            Ok(Input::Key {
                scan,
                device,
                pressed,
            }) if self
                .chord
                .as_ref()
                .is_some_and(|chord| chord.contains(scan)) =>
            {
                let chord = self.chord.as_mut().unwrap();
                let transition = chord.update(scan, device, pressed);
                let held = chord.any_pressed();
                self.chord_changed(window, transition, held, unsafe { GetMessageTime() } as u32);
            }
            Ok(Input::Key { scan, .. })
                if self.chord.is_none() && ctrl_space::raw_chord_key(scan) => {}
            Ok(Input::Key {
                scan,
                device,
                pressed: true,
            }) => {
                // У впрыснутых Unicode-пакетов scan равен самому символу: его не пишем.
                if device == 0 {
                    self.invalidate(format_args!("raw key injected"));
                } else {
                    self.invalidate(format_args!("raw key scan={scan:#x}"));
                }
            }
            Ok(Input::MouseButtons) => self.invalidate(format_args!("mouse button")),
            Ok(_) => {}
            Err(_) => self.cancel(window),
        }
    }

    fn chord_changed(&mut self, window: HWND, transition: Transition, held: bool, time: u32) {
        if let Some(session) = &self.session {
            session.chord_pressed.store(held, Ordering::Release);
        }
        match transition {
            Transition::Start => self.start(window, time),
            Transition::Stop => self.stop(window),
            Transition::None => {}
        }
    }

    fn start(&mut self, window: HWND, input_time: u32) {
        if !self.ready || self.session.is_some() || self.menu_open {
            return;
        }
        let origin = Origin::capture();
        let monitor =
            unsafe { MonitorFromWindow(HWND(origin.window as _), MONITOR_DEFAULTTOPRIMARY) };
        let Ok(stop) = StopCapture::new() else {
            self.tray.notify("Не удалось подготовить остановку записи");
            return;
        };
        self.sequence += 1;
        let id = self.sequence;
        debug_log::write(
            id,
            format_args!(
                "старт: window={:#x} focus={:#x} caret={}",
                origin.window,
                origin.focus.unwrap_or(0),
                origin.caret.is_some()
            ),
        );
        let cancelled = Arc::new(AtomicBool::new(false));
        let invalidated = Arc::new(AtomicBool::new(false));
        if self
            .recorder
            .send(Recording {
                id,
                stop: stop.clone(),
                cancelled: cancelled.clone(),
            })
            .is_err()
        {
            self.tray.status("Распознавание недоступно");
            debug_log::write(id, format_args!("итог: распознавание недоступно"));
            return;
        }
        self.hide(window);
        self.title = "";
        self.text.clear();
        self.tray.status("Запись");
        let mut session = Session {
            id,
            phase: Phase::Recording,
            stop,
            cancelled,
            invalidated: invalidated.clone(),
            chord_pressed: Arc::new(AtomicBool::new(true)),
            monitor,
            fallback: Geometry {
                field: None,
                caret: origin.caret,
            },
            geometry: None,
            audio_ready: false,
            started: Instant::now(),
            input_time,
        };
        if self
            .editor
            .send(editor::Command::Locate(id, origin, invalidated))
            .is_err()
        {
            session.geometry = Some(session.fallback);
        }
        self.session = Some(session);
    }

    fn stop(&mut self, window: HWND) {
        let Some(session) = self
            .session
            .as_mut()
            .filter(|session| session.phase == Phase::Recording)
        else {
            return;
        };
        if let Err(error) = session.stop.signal() {
            self.end_with_error(window, &error.to_string());
            return;
        }
        session.phase = Phase::Finishing;
        self.title = "";
        self.tray
            .status(if session.invalidated.load(Ordering::Acquire) {
                "Сохраняю в историю…"
            } else {
                "Завершение…"
            });
        self.repaint(window);
    }

    fn invalidate(&self, source: fmt::Arguments<'_>) {
        if let Some(session) = &self.session
            && !session.invalidated.swap(true, Ordering::AcqRel)
        {
            debug_log::write(
                session.id,
                format_args!(
                    "инвалидация: {source}, +{} мс от старта, фаза {:?}",
                    session.started.elapsed().as_millis(),
                    session.phase
                ),
            );
        }
    }

    fn cancel(&mut self, window: HWND) {
        if let Some(chord) = &mut self.chord {
            chord.reset();
        }
        if let Some(session) = self.session.take() {
            session.invalidated.store(true, Ordering::Release);
            session.cancelled.store(true, Ordering::Release);
            let _ = session.stop.signal();
            let _ = self.editor.send(editor::Command::Forget(session.id));
            self.tray.status("Готово");
            debug_log::write(session.id, format_args!("итог: сессия отменена"));
        }
        self.hide(window);
    }

    fn paint_draft(&mut self, window: HWND) -> windows::core::Result<()> {
        let phase = self.session.as_ref().map(|session| session.phase);
        self.draft
            .paint_compact(window, self.title, draft_body(&self.text, phase))
    }

    fn open(&mut self, window: HWND, monitor: HMONITOR, geometry: Option<&Geometry>) {
        if !self.panel_open && placement::place(window, monitor, geometry).is_ok() {
            if let Err(error) = self.paint_draft(window) {
                self.tray.notify(&format!("Окно черновика: {error}"));
                return;
            }
            self.panel_open = true;
            unsafe {
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            }
        }
    }

    fn hide(&mut self, window: HWND) {
        self.hide_at = None;
        if self.panel_open {
            self.panel_open = false;
            unsafe {
                let _ = ShowWindow(window, SW_HIDE);
            }
        }
    }

    fn repaint(&mut self, window: HWND) {
        if self.panel_open && !self.repaint_pending {
            self.repaint_pending =
                unsafe { PostMessageW(Some(window), REPAINT_DRAFT, WPARAM(0), LPARAM(0)).is_ok() };
        }
    }

    fn tick(&mut self, window: HWND) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Ready => {
                    self.ready = true;
                    ctrl_space::enable(!self.locked && self.chord.is_none());
                    self.tray.status("Готово");
                }
                Event::Unavailable(error) => {
                    self.tray.status("Ошибка загрузки модели");
                    self.tray.notify(&error);
                    // Keep the detailed reason available even when Windows hides notifications.
                    self.text = error;
                    self.title = "Ошибка загрузки модели";
                    self.open(window, primary_monitor(), None);
                }
                Event::Located(id, geometry) => {
                    if let Some(session) = self.session.as_mut().filter(|session| session.id == id)
                    {
                        session.geometry = Some(geometry);
                    }
                }
                Event::AudioReady(id) => {
                    if let Some(session) = &mut self.session {
                        session.mark_audio_ready(id);
                    }
                }
                Event::Preview(id, text) if self.is_recognizing(id) && !text.trim().is_empty() => {
                    self.text = text;
                    self.repaint(window);
                }
                Event::Finished(id, result) if self.is_recognizing(id) => {
                    self.finish(window, id, result)
                }
                Event::Delivered(id, sent) if self.is_current(id) => {
                    self.delivery_done(window, sent)
                }
                _ => {}
            }
        }

        if !self.panel_open
            && let Some(session) = &self.session
            && let Some(geometry) = session.draft_geometry(Instant::now()).copied()
        {
            self.open(window, session.monitor, Some(&geometry));
        }
        if self
            .hide_at
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.hide(window);
        }
    }

    fn is_current(&self, id: u64) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.id == id)
    }

    fn is_recognizing(&self, id: u64) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.id == id && session.phase != Phase::Delivering)
    }

    fn finish(&mut self, window: HWND, id: u64, result: Result<String, String>) {
        let text = match result {
            Err(error) => return self.end_with_error(window, &error),
            Ok(text) if text.trim().is_empty() => {
                let _ = self.editor.send(editor::Command::Forget(id));
                self.session = None;
                self.tray.status("Готово");
                self.hide(window);
                debug_log::write(id, format_args!("итог: пусто"));
                return;
            }
            Ok(text) => text,
        };
        save_history(&mut self.history, self.history_limit, text.clone());
        debug_log::write(
            id,
            format_args!("распознано символов: {}", text.chars().count()),
        );
        self.text.clone_from(&text);
        let session = self.session.as_mut().unwrap();
        session.phase = Phase::Delivering;
        if session.invalidated.load(Ordering::Acquire) {
            debug_log::write(id, format_args!("Deliver не запрошен: invalidated"));
            let _ = self.editor.send(editor::Command::Forget(id));
            self.delivery_done(window, false);
        } else if self
            .editor
            .send(editor::Command::Deliver(
                id,
                text,
                session.chord_pressed.clone(),
            ))
            .is_err()
        {
            debug_log::write(
                id,
                format_args!("Deliver не запрошен: поток редактора закрыт"),
            );
            self.delivery_done(window, false);
        }
        self.repaint(window);
    }

    fn delivery_done(&mut self, window: HWND, sent: bool) {
        let session = self.session.take().unwrap();
        debug_log::write(
            session.id,
            format_args!(
                "итог: {}",
                if sent {
                    "вставлено"
                } else {
                    "в историю"
                }
            ),
        );
        if sent {
            self.tray.status("Готово");
            self.hide(window);
        } else {
            self.title = "Текст в истории";
            self.tray.status(self.title);
            self.tray.notify(self.title);
            if session.audio_ready {
                self.open(window, session.monitor, None);
            }
            self.hide_at = Some(Instant::now() + HISTORY_NOTICE_TIME);
            self.repaint(window);
        }
    }

    fn end_with_error(&mut self, window: HWND, error: &str) {
        if let Some(session) = self.session.take() {
            session.cancelled.store(true, Ordering::Release);
            session.invalidated.store(true, Ordering::Release);
            let _ = session.stop.signal();
            let _ = self.editor.send(editor::Command::Forget(session.id));
            debug_log::write(session.id, format_args!("итог: ошибка диктовки"));
        }
        self.title = "Ошибка диктовки";
        self.text = error.to_owned();
        self.tray.status(self.title);
        if self.panel_open {
            self.hide_at = Some(Instant::now() + NOTICE_TIME);
            self.repaint(window);
        } else {
            self.tray.notify(error);
        }
    }
}

fn draft_body(text: &str, phase: Option<Phase>) -> &str {
    match (text, phase) {
        ("", Some(Phase::Recording)) => LISTENING,
        ("", Some(Phase::Finishing)) => "Завершение…",
        _ => text,
    }
}

fn save_history(history: &mut VecDeque<String>, limit: usize, text: String) {
    history.push_front(text);
    history.truncate(limit);
}

pub fn run() -> Result<(), Box<dyn Error>> {
    unsafe {
        let handle = CreateMutexW(None, false, w!("Local\\KskVoiceType"))?;
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        let _instance_lock = InstanceLock(handle);
        if exists {
            return Err("KskVoiceType уже запущен".into());
        }
        let config = Config::load()?;
        debug_log::init(config.debug_log);
        debug_log::write(
            0,
            format_args!("запуск версии {}", env!("CARGO_PKG_VERSION")),
        );
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let result = run_window(config);
        CoUninitialize();
        result
    }
}

struct InstanceLock(HANDLE);
impl Drop for InstanceLock {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn run_window(config: Config) -> Result<(), Box<dyn Error>> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let window = create_window(instance)?;
        let result = run_app(window, instance, config);
        if IsWindow(Some(window)).as_bool() {
            let _ = DestroyWindow(window);
        }
        result
    }
}

unsafe fn create_window(instance: HINSTANCE) -> windows::core::Result<HWND> {
    unsafe {
        let class = w!("KskVoiceType");
        if RegisterClassW(&WNDCLASSW {
            hInstance: instance,
            lpszClassName: class,
            lpfnWndProc: Some(window_proc),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        }) == 0
        {
            return Err(windows::core::Error::from_thread());
        }
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class,
            w!("KskVoiceType"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

fn run_app(window: HWND, instance: HINSTANCE, config: Config) -> Result<(), Box<dyn Error>> {
    keyboard::register(window).map_err(|error| format!("Raw Input: {error}"))?;
    let (chord, keyboard_hook) = match config.hotkey {
        Hotkey::CtrlSpace => (
            None,
            Some(
                ctrl_space::Hook::install(window, instance)
                    .map_err(|error| format!("Ctrl+Space: {error}"))?,
            ),
        ),
        Hotkey::Custom(keys) => (Some(Chord::new(keys)), None),
    };
    unsafe {
        WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION)
            .map_err(|error| format!("Уведомления о блокировке Windows: {error}"))?;
    }
    let mut draft = Draft::new()?;
    draft.watch_theme(window)?;
    let tray = Tray::new(window, instance).map_err(|error| format!("Значок трея: {error}"))?;
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    let foreground = event_hook(EVENT_SYSTEM_FOREGROUND)?;
    let focus = event_hook(EVENT_OBJECT_FOCUS)?;
    let (sender, events) = mpsc::channel();
    let (recorder, recognition_worker) = recognition::spawn(sender.clone())?;
    let (editor, editor_worker) = editor::spawn(sender)?;
    let _ = editor.send(editor::Command::WarmFocus(
        unsafe { GetForegroundWindow() }.0 as usize,
    ));
    APP.with(|cell| {
        cell.replace(Some(App {
            draft,
            tray,
            editor,
            recorder,
            events,
            chord,
            session: None,
            history: VecDeque::new(),
            history_limit: config.history_limit,
            ready: false,
            locked: false,
            panel_open: false,
            repaint_pending: false,
            menu_open: false,
            hide_at: None,
            sequence: 0,
            title: "",
            text: String::new(),
            taskbar_created,
        }))
    });
    let result = message_loop(window);
    APP.with(|cell| {
        if let Some(mut app) = cell.take() {
            app.cancel(window);
        }
    });
    drop((foreground, focus, keyboard_hook));
    let _ = recognition_worker.join();
    let _ = editor_worker.join();
    result
}

fn message_loop(window: HWND) -> Result<(), Box<dyn Error>> {
    unsafe {
        if SetTimer(Some(window), TIMER, 25, None) == 0 {
            return Err(windows::core::Error::from_thread().into());
        }
        loop {
            let mut message = MSG::default();
            match GetMessageW(&mut message, None, 0, 0).0 {
                -1 => return Err(windows::core::Error::from_thread().into()),
                0 => return Ok(()),
                _ => {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
    }
}

struct Hook(HWINEVENTHOOK);
impl Drop for Hook {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWinEvent(self.0);
        }
    }
}

fn event_hook(event: u32) -> windows::core::Result<Hook> {
    let hook = unsafe {
        SetWinEventHook(
            event,
            event,
            None,
            Some(focus_changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };
    if hook.is_invalid() {
        Err(windows::core::Error::from_thread())
    } else {
        Ok(Hook(hook))
    }
}

unsafe extern "system" fn focus_changed(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _: i32,
    _: i32,
    _: u32,
    time: u32,
) {
    let now = unsafe { GetTickCount() };
    APP.with(|cell| {
        if let Ok(app) = cell.try_borrow()
            && let Some(app) = app.as_ref()
        {
            if let Some(session) = app.session.as_ref()
                && now.wrapping_sub(time) <= now.wrapping_sub(session.input_time)
            {
                let kind = if event == EVENT_SYSTEM_FOREGROUND {
                    "foreground"
                } else {
                    "focus event"
                };
                app.invalidate(format_args!(
                    "{kind} event={event:#x} hwnd={:#x}",
                    hwnd.0 as usize
                ));
            }
            if event == EVENT_SYSTEM_FOREGROUND {
                let _ = app.editor.send(editor::Command::WarmFocus(hwnd.0 as usize));
            }
        }
    });
}

fn primary_monitor() -> HMONITOR {
    unsafe { MonitorFromWindow(HWND::default(), MONITOR_DEFAULTTOPRIMARY) }
}

fn open_menu(window: HWND, point: POINT) {
    let entries = APP.with(|cell| {
        let mut app = cell.try_borrow_mut().ok()?;
        let app = app.as_mut()?;
        if app.menu_open {
            return None;
        }
        app.invalidate(format_args!("меню трея"));
        app.menu_open = true;
        Some(app.history.iter().cloned().collect::<Vec<_>>())
    });
    let Some(entries) = entries else {
        return;
    };
    let selection = tray::show_menu(window, &entries, point);
    APP.with(|cell| {
        if let Some(app) = cell.borrow_mut().as_mut() {
            app.menu_open = false;
            match selection {
                Ok(tray::Selection::Copy(index)) => {
                    let message = if target::copy(window, &entries[index]).is_ok() {
                        "Текст скопирован"
                    } else {
                        "Буфер обмена недоступен. Повтори выбор записи."
                    };
                    app.tray.notify(message);
                }
                Err(ref error) => app.tray.notify(&error.to_string()),
                _ => {}
            }
        }
    });
    if matches!(selection, Ok(tray::Selection::Exit)) {
        unsafe {
            let _ = DestroyWindow(window);
        }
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
            WM_NCHITTEST => return LRESULT(HTTRANSPARENT as isize),
            WM_ERASEBKGND => return LRESULT(1),
            WM_DESTROY => {
                APP.with(|cell| {
                    if let Ok(mut state) = cell.try_borrow_mut()
                        && let Some(mut app) = state.take()
                    {
                        app.cancel(window);
                    }
                });
                let _ = KillTimer(Some(window), TIMER);
                let _ = WTSUnRegisterSessionNotification(window);
                PostQuitMessage(0);
                return LRESULT(0);
            }
            tray::CALLBACK if lparam.0 as u16 as u32 == WM_CONTEXTMENU => {
                let mut point = POINT {
                    x: wparam.0 as i16 as i32,
                    y: (wparam.0 >> 16) as i16 as i32,
                };
                if point.x == -1 && point.y == -1 {
                    let _ = GetCursorPos(&mut point);
                }
                open_menu(window, point);
                return LRESULT(0);
            }
            _ => {}
        }
        let handled = APP.with(|cell| {
            let Ok(mut state) = cell.try_borrow_mut() else {
                return false;
            };
            let Some(app) = state.as_mut() else {
                return false;
            };
            match message {
                WM_INPUT => app.input(window, lparam),
                ctrl_space::MESSAGE if !app.locked && app.chord.is_none() => {
                    use ctrl_space::Event::*;
                    let (transition, held) = match wparam.0 {
                        value if value == Start as usize => (Transition::Start, true),
                        value if value == Stop as usize => (Transition::Stop, true),
                        value if value == StopAndRelease as usize => (Transition::Stop, false),
                        value if value == Release as usize => (Transition::None, false),
                        value if value == OrdinarySpace as usize => {
                            app.invalidate(format_args!("обычный пробел"));
                            return true;
                        }
                        _ => return false,
                    };
                    app.chord_changed(window, transition, held, lparam.0 as u32);
                    return true;
                }
                WM_INPUT_DEVICE_CHANGE if wparam.0 as u32 == GIDC_REMOVAL => {
                    ctrl_space::reset();
                    app.cancel(window);
                }
                WM_WTSSESSION_CHANGE
                    if matches!(wparam.0 as u32, WTS_SESSION_LOCK | WTS_SESSION_UNLOCK) =>
                {
                    app.locked = wparam.0 as u32 == WTS_SESSION_LOCK;
                    ctrl_space::enable(!app.locked && app.ready && app.chord.is_none());
                    ctrl_space::reset();
                    app.cancel(window);
                }
                WM_TIMER if wparam.0 == TIMER => app.tick(window),
                WM_SETTINGCHANGE
                | WM_SYSCOLORCHANGE
                | draft::THEME_CHANGED
                | WM_SIZE
                | WM_DPICHANGED => app.repaint(window),
                REPAINT_DRAFT => {
                    app.repaint_pending = false;
                    if app.panel_open {
                        let _ = app.paint_draft(window);
                    }
                    return true;
                }
                created if created != 0 && created == app.taskbar_created => {
                    let _ = app.tray.add();
                }
                _ => {}
            }
            false
        });
        if handled {
            LRESULT(0)
        } else {
            DefWindowProcW(window, message, wparam, lparam)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_shows_the_transcript_or_the_current_recording_status() {
        assert_eq!(draft_body("", Some(Phase::Recording)), LISTENING);
        assert_eq!(draft_body("", Some(Phase::Finishing)), "Завершение…");
        for phase in [Phase::Recording, Phase::Finishing, Phase::Delivering] {
            assert_eq!(draft_body("Привет", Some(phase)), "Привет");
        }
        assert_eq!(draft_body("", None), "");
    }

    #[test]
    fn draft_waits_for_audio_from_the_current_held_session() {
        let started = Instant::now();
        let mut session = Session {
            id: 2,
            phase: Phase::Recording,
            stop: StopCapture::new().unwrap(),
            cancelled: Arc::default(),
            invalidated: Arc::default(),
            chord_pressed: Arc::new(AtomicBool::new(true)),
            monitor: HMONITOR::default(),
            fallback: Geometry {
                field: None,
                caret: None,
            },
            geometry: None,
            audio_ready: false,
            started,
            input_time: 0,
        };
        let deadline = started + POSITION_WAIT;
        session.mark_audio_ready(1);
        assert!(session.draft_geometry(deadline).is_none());

        session.mark_audio_ready(2);
        assert!(session.draft_geometry(started).is_none());
        assert!(std::ptr::eq(
            session.draft_geometry(deadline).unwrap(),
            &session.fallback
        ));
        session.geometry = Some(session.fallback);
        assert!(std::ptr::eq(
            session.draft_geometry(started).unwrap(),
            session.geometry.as_ref().unwrap()
        ));

        session.phase = Phase::Finishing;
        assert!(session.draft_geometry(deadline).is_none());
        session.audio_ready = false;
        session.mark_audio_ready(2);
        assert!(!session.audio_ready);
    }

    #[test]
    fn history_keeps_the_latest_full_entries_in_order() {
        for limit in [2, 5] {
            let mut history = VecDeque::new();
            for number in 1..=6 {
                save_history(
                    &mut history,
                    limit,
                    format!("Фраза {number}\nВторая строка"),
                );
            }
            let expected: VecDeque<_> = (7 - limit..=6)
                .rev()
                .map(|number| format!("Фраза {number}\nВторая строка"))
                .collect();
            assert_eq!(history, expected);
        }
    }
}
