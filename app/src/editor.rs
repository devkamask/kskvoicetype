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
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::Gdi::ClientToScreen,
        System::{Com::*, Ole::*, Variant::VT_BOOL},
        UI::{Accessibility::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::BOOL,
};
use windows_shared::target::send_text_counted;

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
    Deliver(u64, String, Arc<AtomicBool>),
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
                        let target = element
                            .clone()
                            .and_then(|element| FocusedField::capture(&element))
                            .and_then(|target| check(origin, &invalidated).map(|()| target));
                        let _ = events
                            .send(Event::Located(id, geometry(element.as_ref().ok(), origin)));
                        if debug_log::enabled() {
                            log_located(id, &element, target.as_ref().err().copied());
                        }
                        snapshot = target.ok().map(|target| (id, origin, invalidated, target));
                    }
                    Command::Deliver(id, text, chord_pressed) => {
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
                            stored.is_some_and(|(stored_id, origin, invalidated, target)| {
                                stored_id == id
                                    && automation.as_ref().is_some_and(|automation| {
                                        deliver(
                                            id,
                                            automation,
                                            &target,
                                            origin,
                                            &invalidated,
                                            &chord_pressed,
                                            &text,
                                        )
                                    })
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
        automation.SetConnectionTimeout(250)?;
        automation.SetTransactionTimeout(250)?;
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

fn log_located(
    id: u64,
    element: &Result<IUIAutomationElement, &'static str>,
    refusal: Option<&str>,
) {
    let element = element.as_ref().map_or_else(
        |_| {
            let now = Origin::capture();
            format!(
                "элемента нет, сейчас window={:#x} focus={:#x}",
                now.window,
                now.focus.unwrap_or(0)
            )
        },
        describe,
    );
    match refusal {
        None => debug_log::write(id, format_args!("Locate: поле захвачено; {element}")),
        Some(reason) => debug_log::write(id, format_args!("Locate: отказ, {reason}; {element}")),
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

struct FocusedField {
    element: IUIAutomationElement,
    selection: Option<IUIAutomationTextRange>,
}

impl FocusedField {
    fn capture(element: &IUIAutomationElement) -> Result<Self, &'static str> {
        unsafe {
            if !element
                .CurrentHasKeyboardFocus()
                .map_err(|_| "ошибка HasKeyboardFocus")?
                .as_bool()
            {
                return Err("нет фокуса");
            }
            if !element
                .CurrentIsEnabled()
                .map_err(|_| "ошибка IsEnabled")?
                .as_bool()
            {
                return Err("disabled");
            }
            if element
                .CurrentIsPassword()
                .map_err(|_| "ошибка IsPassword")?
                .as_bool()
            {
                return Err("password");
            }
            // Modern Notepad's RichEdit control can corrupt a Unicode input batch
            // even when SendInput reports success. Leave the phrase in history.
            if element
                .CurrentClassName()
                .is_ok_and(|class| class.to_string() == "RichEditD2DPT")
            {
                return Err("RichEditD2DPT");
            }

            let selection = (|| {
                let pattern: IUIAutomationTextPattern =
                    element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
                let ranges = pattern.GetSelection().ok()?;
                (ranges.Length().ok()? == 1).then(|| ranges.GetElement(0).ok())?
            })();
            match element
                .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .and_then(|value| value.CurrentIsReadOnly())
            {
                Ok(read_only) if read_only.as_bool() => return Err("read-only (ValuePattern)"),
                Ok(_) => {}
                Err(_) => {
                    const UNKNOWN: &str = "не удалось определить editable";
                    let value = selection
                        .as_ref()
                        .and_then(|range| range.GetAttributeValue(UIA_IsReadOnlyAttributeId).ok())
                        .ok_or(UNKNOWN)?;
                    let value = &*value.Anonymous.Anonymous;
                    if value.vt != VT_BOOL {
                        return Err(UNKNOWN);
                    }
                    if value.Anonymous.boolVal.0 != 0 {
                        return Err("read-only (TextPattern)");
                    }
                }
            }
            Ok(Self {
                element: element.clone(),
                selection,
            })
        }
    }

    fn matches(&self, automation: &IUIAutomation, origin: Origin) -> Result<Self, &'static str> {
        let current = Self::capture(&focused_element(Some(automation), origin)?)?;
        unsafe {
            if !automation
                .CompareElements(&self.element, &current.element)
                .map_err(|_| "ошибка CompareElements")?
                .as_bool()
            {
                return Err("элемент другой");
            }
            let same_selection = match (&self.selection, &current.selection) {
                (Some(original), Some(current)) => {
                    [TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End]
                        .into_iter()
                        .all(|end| original.CompareEndpoints(end, current, end) == Ok(0))
                }
                (None, None) => true,
                _ => false,
            };
            if same_selection {
                Ok(current)
            } else {
                Err("selection сдвинулся, появился или исчез")
            }
        }
    }

    fn is_multiline(&self) -> bool {
        unsafe {
            let aria = self.element.CurrentAriaProperties().ok();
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
            self.selection.is_some()
                && self.element.CurrentControlType() == Ok(UIA_DocumentControlTypeId)
        }
    }
}

fn deliver(
    id: u64,
    automation: &IUIAutomation,
    target: &FocusedField,
    origin: Origin,
    invalidated: &AtomicBool,
    chord_pressed: &AtomicBool,
    text: &str,
) -> bool {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let contains_line_break = text.contains('\n');
    let deadline = Instant::now() + Duration::from_millis(1500);
    let input_blocked =
        || chord_pressed.load(Ordering::Acquire) || !modifiers_down(contains_line_break).is_empty();
    let refuse = |reason: fmt::Arguments<'_>| {
        debug_log::write(id, format_args!("Deliver: отказ, {reason}"));
        false
    };
    loop {
        if let Err(reason) = check(origin, invalidated) {
            return refuse(format_args!("{reason}"));
        }
        if input_blocked() {
            // A modifier may briefly remain active after the recording ends.
            // Keep the completed phrase in history if it stays down.
            if Instant::now() >= deadline {
                return refuse(format_args!(
                    "таймаут модификаторов: сочетание={} клавиши={:?}",
                    chord_pressed.load(Ordering::Acquire),
                    modifiers_down(contains_line_break)
                ));
            }
            thread::sleep(Duration::from_millis(10));
            continue;
        }

        let current = match target.matches(automation, origin) {
            Ok(current) => current,
            Err(reason) => {
                if debug_log::enabled() {
                    let focused = unsafe { automation.GetFocusedElement() }.map_or_else(
                        |_| "элемент не получен".into(),
                        |element| describe(&element),
                    );
                    debug_log::write(id, format_args!("Deliver: сейчас в фокусе {focused}"));
                }
                return refuse(format_args!("target.matches: {reason}"));
            }
        };
        if !safe_to_type(&text, !contains_line_break || current.is_multiline()) {
            return refuse(format_args!(
                "safe_to_type=false, переносы строк: {contains_line_break}"
            ));
        }
        if let Err(reason) = check(origin, invalidated) {
            return refuse(format_args!("{reason}"));
        }
        if input_blocked() {
            continue;
        }
        // A partial SendInput may already have reached the editor. Never replay it.
        let (accepted, total) = send_text_counted(&text);
        debug_log::write(
            id,
            format_args!("Deliver: send_text принял {accepted} из {total} событий"),
        );
        return accepted == total;
    }
}

fn modifiers_down(contains_line_break: bool) -> Vec<&'static str> {
    // Unicode packets carry the character itself. Only the Enter key used for
    // line breaks can be reinterpreted by the target while Shift is active.
    [
        (VK_MENU, "Alt"),
        (VK_CONTROL, "Ctrl"),
        (VK_LWIN, "LWin"),
        (VK_RWIN, "RWin"),
    ]
    .into_iter()
    .chain(contains_line_break.then_some((VK_SHIFT, "Shift")))
    .filter(|(key, _)| unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 })
    .map(|(_, name)| name)
    .collect()
}

fn safe_to_type(text: &str, multiline: bool) -> bool {
    // Enter can submit a form. Other control characters can move focus or edit text.
    text.chars()
        .all(|ch| !ch.is_control() || (ch == '\n' && multiline))
}

#[cfg(test)]
mod tests {
    use super::safe_to_type;

    #[test]
    fn only_allows_line_breaks_in_multiline_fields() {
        assert!(safe_to_type("Привет, GitHub 🚀", false));
        assert!(safe_to_type("Первая строка\nВторая строка", true));
        assert!(!safe_to_type("Первая строка\nВторая строка", false));
        assert!(!safe_to_type("Смена\tполя", true));
        assert!(!safe_to_type("NUL\0", true));
    }
}
