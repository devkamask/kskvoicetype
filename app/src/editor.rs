use crate::ui::Event;
use std::{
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
use windows_shared::target::send_text;

#[derive(Clone, Copy)]
pub struct Origin {
    pub window: usize,
    focus: Option<usize>,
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
                            .as_ref()
                            .and_then(FocusedField::capture)
                            .filter(|_| valid(origin, &invalidated));
                        let _ = events.send(Event::Located(id, geometry(element.as_ref(), origin)));
                        snapshot = target.map(|target| (id, origin, invalidated, target));
                    }
                    Command::Deliver(id, text, chord_pressed) => {
                        let sent = snapshot.take().is_some_and(
                            |(stored_id, origin, invalidated, target)| {
                                stored_id == id
                                    && automation.as_ref().is_some_and(|automation| {
                                        deliver(
                                            automation,
                                            &target,
                                            origin,
                                            &invalidated,
                                            &chord_pressed,
                                            &text,
                                        )
                                    })
                            },
                        );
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
) -> Option<IUIAutomationElement> {
    automation
        .filter(|_| origin.matches())
        .and_then(|automation| unsafe {
            let element = automation.GetFocusedElement().ok()?;
            element
                .CurrentHasKeyboardFocus()
                .ok()?
                .as_bool()
                .then_some(element)
        })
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

fn valid(origin: Origin, invalidated: &AtomicBool) -> bool {
    !invalidated.load(Ordering::Acquire) && origin.matches()
}

struct FocusedField {
    element: IUIAutomationElement,
    selection: Option<IUIAutomationTextRange>,
}

impl FocusedField {
    fn capture(element: &IUIAutomationElement) -> Option<Self> {
        unsafe {
            if !element.CurrentHasKeyboardFocus().ok()?.as_bool()
                || !element.CurrentIsEnabled().ok()?.as_bool()
                || element.CurrentIsPassword().ok()?.as_bool()
            {
                return None;
            }
            // Modern Notepad's RichEdit control can corrupt a Unicode input batch
            // even when SendInput reports success. Leave the phrase in history.
            if element
                .CurrentClassName()
                .is_ok_and(|class| class.to_string() == "RichEditD2DPT")
            {
                return None;
            }

            let selection = (|| {
                let pattern: IUIAutomationTextPattern =
                    element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
                let ranges = pattern.GetSelection().ok()?;
                (ranges.Length().ok()? == 1).then(|| ranges.GetElement(0).ok())?
            })();
            let editable = element
                .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .and_then(|value| value.CurrentIsReadOnly())
                .map(|read_only| !read_only.as_bool())
                .unwrap_or_else(|_| {
                    selection.as_ref().is_some_and(|range| {
                        range
                            .GetAttributeValue(UIA_IsReadOnlyAttributeId)
                            .is_ok_and(|value| {
                                let value = &*value.Anonymous.Anonymous;
                                value.vt == VT_BOOL && value.Anonymous.boolVal.0 == 0
                            })
                    })
                });
            editable.then(|| Self {
                element: element.clone(),
                selection,
            })
        }
    }

    fn matches(&self, automation: &IUIAutomation, origin: Origin) -> Option<Self> {
        let current = Self::capture(&focused_element(Some(automation), origin)?)?;
        unsafe {
            if !automation
                .CompareElements(&self.element, &current.element)
                .ok()?
                .as_bool()
            {
                return None;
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
            same_selection.then_some(current)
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
        || chord_pressed.load(Ordering::Acquire) || modifiers_down(contains_line_break);
    loop {
        if !valid(origin, invalidated) {
            return false;
        }
        if input_blocked() {
            // A modifier may briefly remain active after the recording ends.
            // Keep the completed phrase in history if it stays down.
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(10));
            continue;
        }

        let Some(current) = target.matches(automation, origin) else {
            return false;
        };
        if !safe_to_type(&text, !contains_line_break || current.is_multiline())
            || !valid(origin, invalidated)
        {
            return false;
        }
        if input_blocked() {
            continue;
        }
        // A partial SendInput may already have reached the editor. Never replay it.
        return send_text(&text);
    }
}

fn modifiers_down(contains_line_break: bool) -> bool {
    // Unicode packets carry the character itself. Only the Enter key used for
    // line breaks can be reinterpreted by the target while Shift is active.
    [VK_MENU, VK_CONTROL, VK_LWIN, VK_RWIN]
        .into_iter()
        .chain(contains_line_break.then_some(VK_SHIFT))
        .any(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 })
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
