use crate::{debug_log, ui::Event};
use std::{
    fmt,
    mem::size_of,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, POINT, RECT},
        Graphics::Gdi::ClientToScreen,
        Security::*,
        System::{Com::*, Ole::*, Threading::*, Variant::VT_BOOL},
        UI::{Accessibility::*, WindowsAndMessaging::*},
    },
    core::BOOL,
};
use windows_shared::target::send_text;

#[derive(Clone, Copy)]
pub struct Origin {
    pub window: usize,
    pub focus: Option<usize>,
    pub caret: Option<RECT>,
}

impl Origin {
    pub fn capture() -> Self {
        let window = unsafe { GetForegroundWindow() };
        let info = foreground_info(window).unwrap_or_default();
        Self {
            window: window.0 as usize,
            focus: (!info.hwndFocus.is_invalid()).then_some(info.hwndFocus.0 as usize),
            caret: (!info.hwndCaret.is_invalid())
                .then(|| {
                    let mut top = POINT {
                        x: info.rcCaret.left,
                        y: info.rcCaret.top,
                    };
                    let mut bottom = POINT {
                        x: info.rcCaret.right,
                        y: info.rcCaret.bottom,
                    };
                    unsafe {
                        (ClientToScreen(info.hwndCaret, &mut top).as_bool()
                            && ClientToScreen(info.hwndCaret, &mut bottom).as_bool())
                        .then_some(RECT {
                            left: top.x,
                            top: top.y,
                            right: bottom.x,
                            bottom: bottom.y,
                        })
                    }
                })
                .flatten(),
        }
    }

    fn matches(self) -> bool {
        let window = HWND(self.window as _);
        self.focus.is_some_and(|focus| {
            foreground_info(window).is_some_and(|info| info.hwndFocus.0 as usize == focus)
        })
    }
}

fn foreground_info(window: HWND) -> Option<GUITHREADINFO> {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        (window == GetForegroundWindow()
            && GetGUIThreadInfo(0, &mut info).is_ok()
            && window == info.hwndActive)
            .then_some(info)
    }
}

#[derive(Clone, Copy)]
pub struct Geometry {
    pub field: Option<RECT>,
    pub caret: Option<RECT>,
}

pub enum Command {
    WarmFocus(usize),
    Locate(u64, Origin, Arc<AtomicBool>),
    Deliver(u64, String),
    Forget(u64),
}

pub fn spawn(events: Sender<Event>) -> std::io::Result<(Sender<Command>, JoinHandle<()>)> {
    let (sender, commands) = mpsc::channel();
    let handle = thread::Builder::new()
        .name("editor-automation".into())
        .spawn(move || {
            let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
            let automation = if initialized { automation().ok() } else { None };
            let mut snapshot = None;
            for command in commands {
                match command {
                    Command::WarmFocus(window) => {
                        if let Some(automation) = automation.as_ref()
                            && unsafe { GetForegroundWindow() } == HWND(window as _)
                        {
                            // The accessibility provider can initialize on the first query.
                            // Only Locate captures the field used for insertion.
                            let _ = unsafe { automation.GetFocusedElement() };
                        }
                    }
                    Command::Locate(id, origin, invalidated) => {
                        let element = focused_element(automation.as_ref(), origin);
                        let _ = events
                            .send(Event::Located(id, geometry(element.as_ref().ok(), origin)));
                        if debug_log::enabled() {
                            log_uia(id, "Locate", &element);
                        }
                        snapshot = Some((id, origin, invalidated, element.ok()));
                    }
                    Command::Deliver(id, text) => {
                        let stored = snapshot.take();
                        match &stored {
                            None => {
                                debug_log::write(id, format_args!("Deliver: отказ, нет снимка"))
                            }
                            Some((stored_id, ..)) if *stored_id != id => debug_log::write(
                                id,
                                format_args!("Deliver: отказ, снимок сессии #{stored_id}"),
                            ),
                            Some(_) => {}
                        }
                        let sent =
                            stored.is_some_and(|(stored_id, origin, invalidated, element)| {
                                stored_id == id
                                    && deliver(
                                        id,
                                        automation.as_ref(),
                                        element.as_ref(),
                                        origin,
                                        &invalidated,
                                        &text,
                                    )
                            });
                        let _ = events.send(Event::Delivered(id, sent));
                    }
                    Command::Forget(id) => {
                        if snapshot
                            .as_ref()
                            .is_some_and(|(stored_id, ..)| *stored_id == id)
                        {
                            snapshot = None;
                        }
                    }
                }
            }
            drop(snapshot);
            drop(automation);
            if initialized {
                unsafe { CoUninitialize() };
            }
        })?;
    Ok((sender, handle))
}

fn automation() -> windows::core::Result<IUIAutomation> {
    unsafe {
        let automation: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        automation.SetConnectionTimeout(2000)?;
        automation.SetTransactionTimeout(2000)?;
        Ok(automation.into())
    }
}

fn focused_element(
    automation: Option<&IUIAutomation>,
    origin: Origin,
) -> Result<IUIAutomationElement, &'static str> {
    let automation = automation.ok_or("UI Automation недоступна")?;
    if !origin.matches() {
        return Err("origin.matches()=false");
    }
    unsafe {
        let element = automation
            .GetFocusedElement()
            .map_err(|_| "элемент не получен")?;
        if !element
            .CurrentHasKeyboardFocus()
            .map_err(|_| "ошибка HasKeyboardFocus")?
            .as_bool()
        {
            return Err("HasKeyboardFocus=false");
        }
        Ok(element)
    }
}

// Только признаки элемента: имя и значение поля в журнал не попадают.
fn describe(element: &IUIAutomationElement) -> String {
    unsafe {
        let class = element
            .CurrentClassName()
            .map_or_else(|_| "?".into(), |class| class.to_string());
        let control = element.CurrentControlType().map_or(0, |control| control.0);
        let selection = element
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            .and_then(|pattern| pattern.GetSelection())
            .and_then(|ranges| ranges.Length())
            .map_or_else(|_| "нет".into(), |length| length.to_string());
        format!("ClassName={class:?} ControlType={control} selection={selection}")
    }
}

fn log_uia(id: u64, step: &str, element: &Result<IUIAutomationElement, &'static str>) {
    match element {
        Ok(element) => debug_log::write(
            id,
            format_args!("{step}: UIA ответил; {}", describe(element)),
        ),
        Err(reason) => {
            let now = Origin::capture();
            debug_log::write(
                id,
                format_args!(
                    "{step}: UIA не ответил, {reason}; сейчас window={:#x} focus={:#x}",
                    now.window,
                    now.focus.unwrap_or(0)
                ),
            )
        }
    }
}

fn geometry(element: Option<&IUIAutomationElement>, origin: Origin) -> Geometry {
    let field = element
        .and_then(|element| unsafe { element.CurrentBoundingRectangle().ok() })
        .filter(|rect| rect.right > rect.left && rect.bottom > rect.top);
    let caret = origin
        .caret
        .filter(|rect| rect.bottom > rect.top)
        .or_else(|| element.and_then(caret_rectangle));
    Geometry { field, caret }
}

fn caret_rectangle(element: &IUIAutomationElement) -> Option<RECT> {
    unsafe {
        let active_caret = || {
            let pattern: IUIAutomationTextPattern2 =
                element.GetCurrentPatternAs(UIA_TextPattern2Id).ok()?;
            let mut active = BOOL(0);
            let caret = pattern.GetCaretRange(&mut active).ok()?;
            active.as_bool().then_some(caret)
        };
        let caret = active_caret().or_else(|| {
            let pattern: IUIAutomationTextPattern =
                element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
            let selection = pattern.GetSelection().ok()?;
            if selection.Length().ok()? != 1 {
                return None;
            }
            let range = selection.GetElement(0).ok()?;
            (range
                .CompareEndpoints(
                    TextPatternRangeEndpoint_Start,
                    &range,
                    TextPatternRangeEndpoint_End,
                )
                .ok()?
                == 0)
                .then_some(range)
        })?;
        range_rectangle(&caret).or_else(|| {
            // A degenerate range can have no bounds. Expand to its visual line.
            caret.ExpandToEnclosingUnit(TextUnit_Line).ok()?;
            range_rectangle(&caret)
        })
    }
}

fn range_rectangle(range: &IUIAutomationTextRange) -> Option<RECT> {
    unsafe {
        let array = range.GetBoundingRectangles().ok()?;
        if array.is_null() {
            return None;
        }
        let bounds = (|| {
            let first = SafeArrayGetLBound(array, 1).ok()?;
            let last = SafeArrayGetUBound(array, 1).ok()?;
            if last.checked_sub(first)? < 3 {
                return None;
            }
            let mut values = [0.0_f64; 4];
            for (index, value) in (first..).zip(&mut values) {
                SafeArrayGetElement(array, &index, (value as *mut f64).cast()).ok()?;
            }
            let [x, y, width, height] = values;
            if !values.iter().all(|value| value.is_finite()) || width < 0.0 || height <= 0.0 {
                return None;
            }
            Some(RECT {
                left: x.floor() as i32,
                top: y.floor() as i32,
                right: (x + width).ceil() as i32,
                bottom: (y + height).ceil() as i32,
            })
        })();
        let _ = SafeArrayDestroy(array);
        bounds
    }
}

fn check(origin: Origin, invalidated: &AtomicBool) -> Result<(), &'static str> {
    if invalidated.load(Ordering::Acquire) {
        Err("invalidated")
    } else if !origin.matches() {
        Err("origin.matches()=false")
    } else {
        Ok(())
    }
}

// Отказ только по явному ответу UI Automation. Ошибка запроса вставку не блокирует.
fn blocked(element: &IUIAutomationElement) -> Option<&'static str> {
    unsafe {
        if element
            .CurrentIsPassword()
            .is_ok_and(|password| password.as_bool())
        {
            return Some("поле пароля");
        }
        // Modern Notepad's RichEdit control can corrupt a Unicode input batch
        // even when SendInput reports success. Leave the phrase in history.
        if element
            .CurrentClassName()
            .is_ok_and(|class| class.to_string() == "RichEditD2DPT")
        {
            return Some("RichEditD2DPT");
        }
        match element
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .and_then(|value| value.CurrentIsReadOnly())
        {
            Ok(read_only) => read_only
                .as_bool()
                .then_some("только для чтения (ValuePattern)"),
            Err(_) => {
                let value = selection(element)?
                    .GetAttributeValue(UIA_IsReadOnlyAttributeId)
                    .ok()?;
                let value = &*value.Anonymous.Anonymous;
                (value.vt == VT_BOOL && value.Anonymous.boolVal.0 != 0)
                    .then_some("только для чтения (TextPattern)")
            }
        }
    }
}

fn selection(element: &IUIAutomationElement) -> Option<IUIAutomationTextRange> {
    unsafe {
        let pattern: IUIAutomationTextPattern =
            element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
        let ranges = pattern.GetSelection().ok()?;
        (ranges.Length().ok()? == 1).then(|| ranges.GetElement(0).ok())?
    }
}

fn is_multiline(element: &IUIAutomationElement) -> bool {
    unsafe {
        let aria = element.CurrentAriaProperties().ok();
        if let Some(multiline) = aria.as_ref().and_then(|properties| {
            properties
                .to_string()
                .split(';')
                .find_map(|property| match property {
                    "multiline=true" => Some(true),
                    "multiline=false" => Some(false),
                    _ => None,
                })
        }) {
            return multiline;
        }
        element.CurrentControlType() == Ok(UIA_DocumentControlTypeId)
            && selection(element).is_some()
    }
}

// Уровень целостности процесса. None, если Windows его не отдала.
fn integrity_level(process: HANDLE) -> Option<u32> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        // u64 даёт выравнивание TOKEN_MANDATORY_LABEL; метка с SID помещается с запасом.
        let mut buffer = [0_u64; 16];
        let mut length = 0;
        let read = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(buffer.as_mut_ptr().cast()),
            size_of_val(&buffer) as u32,
            &mut length,
        );
        let _ = CloseHandle(token);
        read.ok()?;
        let sid = (*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let count = *GetSidSubAuthorityCount(sid);
        Some(*GetSidSubAuthority(sid, u32::from(count.checked_sub(1)?)))
    }
}

// UIPI молча отбрасывает ввод в процесс с уровнем выше нашего: SendInput об этом не сообщает.
fn elevated(window: usize) -> bool {
    unsafe {
        let mut process_id = 0;
        GetWindowThreadProcessId(HWND(window as _), Some(&mut process_id));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) else {
            return false;
        };
        let target = integrity_level(process);
        let _ = CloseHandle(process);
        target
            .zip(integrity_level(GetCurrentProcess()))
            .is_some_and(|(target, own)| target > own)
    }
}

fn deliver(
    id: u64,
    automation: Option<&IUIAutomation>,
    original: Option<&IUIAutomationElement>,
    origin: Origin,
    invalidated: &AtomicBool,
    text: &str,
) -> bool {
    let refuse = |reason: fmt::Arguments<'_>| {
        debug_log::write(id, format_args!("Deliver: отказ, {reason}"));
        false
    };
    if let Err(reason) = check(origin, invalidated) {
        return refuse(format_args!("{reason}"));
    }
    let current = focused_element(automation, origin);
    if debug_log::enabled() {
        log_uia(id, "Deliver", &current);
    }
    let current = current.ok();
    if let (Some(automation), Some(original), Some(current)) = (automation, original, &current) {
        match unsafe { automation.CompareElements(original, current) } {
            Ok(same) if !same.as_bool() => return refuse(format_args!("элемент другой")),
            Ok(_) => {}
            Err(_) => debug_log::write(id, format_args!("Deliver: UIA не сравнил элементы")),
        }
    }
    if let Some(reason) = [original, current.as_ref()]
        .into_iter()
        .flatten()
        .find_map(blocked)
    {
        return refuse(format_args!("{reason}"));
    }
    if elevated(origin.window) {
        return refuse(format_args!("окно с повышенными правами"));
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    // Без ответа UIA поле считается однострочным: Enter может отправить форму.
    let multiline = text.contains('\n') && current.as_ref().or(original).is_some_and(is_multiline);
    let text = safe_to_type(&text, multiline);
    if let Err(reason) = check(origin, invalidated) {
        return refuse(format_args!("{reason}"));
    }
    // A partial SendInput may already have reached the editor. Never replay it.
    let sent = send_text(&text);
    debug_log::write(
        id,
        format_args!(
            "Deliver: send_text принял {} из {} событий, отпущены модификаторы {:?}",
            sent.accepted, sent.total, sent.released
        ),
    );
    sent.accepted == sent.total
}

// Enter can submit a form. Other control characters can move focus or edit text.
fn safe_to_type(text: &str, multiline: bool) -> String {
    text.chars()
        .filter_map(|ch| match ch {
            '\n' if multiline => Some('\n'),
            '\n' => Some(' '),
            ch => (!ch.is_control()).then_some(ch),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::safe_to_type;

    #[test]
    fn flattens_line_breaks_outside_multiline_fields_and_drops_control_characters() {
        assert_eq!(
            safe_to_type("Привет, GitHub 🚀", false),
            "Привет, GitHub 🚀"
        );
        assert_eq!(safe_to_type("Первая\nВторая", true), "Первая\nВторая");
        assert_eq!(safe_to_type("Первая\nВторая", false), "Первая Вторая");
        assert_eq!(safe_to_type("Смена\tполя\0", true), "Сменаполя");
    }
}
