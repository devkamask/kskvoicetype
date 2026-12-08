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
        Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, WPARAM},
        Graphics::Gdi::ClientToScreen,
        System::{
            Com::*,
            Ole::*,
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
        UI::{
            Accessibility::*, Controls::EM_REPLACESEL, Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, PWSTR},
};
use windows_stand::target::{Target, send_text};

const CHUNK_CHARS: usize = 64;

#[derive(Clone, Copy)]
pub struct Origin {
    pub window: usize,
    focus: Option<usize>,
    pub caret: Option<RECT>,
}

impl Origin {
    pub fn capture() -> Self {
        let window = unsafe { GetForegroundWindow() };
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let valid = unsafe { GetGUIThreadInfo(0, &mut info).is_ok() && info.hwndActive == window };
        Self {
            window: window.0 as usize,
            focus: valid
                .then_some(info.hwndFocus.0 as usize)
                .filter(|focus| *focus != 0),
            caret: (valid && !info.hwndCaret.is_invalid())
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
        let current = Self::capture();
        self.window != 0
            && self.window == current.window
            && self.focus.is_some()
            && self.focus == current.focus
    }
}

pub struct Geometry {
    pub field: Option<RECT>,
    pub caret: Option<RECT>,
}

pub enum Command {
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
                    Command::Locate(id, origin, invalidated) => {
                        let element = focused_element(automation.as_ref(), origin);
                        let target = element
                            .as_ref()
                            .filter(|_| valid(origin, &invalidated))
                            .and_then(|element| {
                                Target::capture_element(HWND(origin.window as _), element.clone())
                            });
                        let _ = events.send(Event::Located(id, geometry(element.as_ref(), origin)));
                        snapshot = target.map(|target| (id, origin, invalidated, target));
                    }
                    Command::Deliver(id, text) => {
                        let sent = snapshot.take().is_some_and(
                            |(stored_id, origin, invalidated, target)| {
                                stored_id == id
                                    && automation.as_ref().is_some_and(|automation| {
                                        deliver(automation, &target, origin, &invalidated, &text)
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
    !invalidated.load(Ordering::Acquire)
        && origin.matches()
        && [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
            .into_iter()
            .all(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) >= 0 })
}

fn deliver(
    automation: &IUIAutomation,
    target: &Target,
    origin: Origin,
    invalidated: &AtomicBool,
    text: &str,
) -> bool {
    if !valid(origin, invalidated) || !target.matches(automation) {
        return false;
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let rich_edit = target
        .rich_edit_window()
        .filter(|window| Some(window.0 as usize) == origin.focus);
    // Enter can submit a single-line field. Only send it to a confirmed multiline editor.
    if text.contains('\0') || (text.contains('\n') && rich_edit.is_none() && !target.is_multiline())
    {
        return false;
    }
    let can_send = || target.still_focused(automation) && valid(origin, invalidated);
    if is_vscode(HWND(origin.window as _)) {
        // Monaco can expose the initial selection through UIA without updating
        // its document range after each Unicode packet.
        return can_send() && send_text(&text);
    }
    // Notepad's RichEdit drops or duplicates Unicode packets in a batch.
    // Keep the original per-character pacing for other unverified providers.
    let chunk_chars = if rich_edit.is_some() || target.is_chromium() {
        CHUNK_CHARS
    } else {
        1
    };
    send_chunks(
        &text,
        chunk_chars,
        |chunk| {
            can_send()
                && rich_edit.map_or_else(
                    || send_text(chunk),
                    |window| replace_rich_edit(window, chunk),
                )
        },
        |prefix| {
            let deadline = Instant::now() + Duration::from_millis(300);
            loop {
                if !can_send() {
                    return false;
                }
                if target.received(prefix) {
                    return true;
                }
                if Instant::now() >= deadline {
                    return false;
                }
                thread::sleep(Duration::from_millis(10));
            }
        },
    )
}

fn send_chunks(
    text: &str,
    chunk_chars: usize,
    mut send: impl FnMut(&str) -> bool,
    mut confirm: impl FnMut(&[u16]) -> bool,
) -> bool {
    let mut prefix = Vec::with_capacity(text.len());
    let mut remaining = text;
    while !remaining.is_empty() {
        let end = remaining
            .char_indices()
            .nth(chunk_chars)
            .map_or(remaining.len(), |(index, _)| index);
        let (chunk, rest) = remaining.split_at(end);
        if !send(chunk) {
            return false;
        }
        prefix.extend(chunk.encode_utf16());
        // Confirm this chunk before sending the next one. A failed or partial
        // SendInput must never replay events that may already be in the editor.
        if !confirm(&prefix) {
            return false;
        }
        remaining = rest;
    }
    true
}

fn replace_rich_edit(window: HWND, text: &str) -> bool {
    let text: Vec<_> = text
        .encode_utf16()
        .map(|unit| if unit == 10 { 13 } else { unit })
        .chain([0])
        .collect();
    unsafe {
        SendMessageTimeoutW(
            window,
            EM_REPLACESEL,
            WPARAM(1), // Keep undo available in the editor.
            LPARAM(text.as_ptr() as isize),
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            300,
            None,
        )
        .0 != 0
    }
}

fn is_vscode(window: HWND) -> bool {
    let mut id = 0;
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut id));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else {
            return false;
        };
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(process);
        if result.is_err() {
            return false;
        }
    }
    let path = String::from_utf16_lossy(&path[..length as usize]);
    path.rsplit('\\').next().is_some_and(|name| {
        name.eq_ignore_ascii_case("Code.exe") || name.eq_ignore_ascii_case("Code - Insiders.exe")
    })
}

#[cfg(test)]
mod tests {
    use super::send_chunks;

    #[test]
    fn stops_after_partially_sent_chunk_without_replaying_it() {
        let mut output = String::new();
        let mut confirmed = Vec::new();
        assert!(!send_chunks(
            "a🚀bcde",
            2,
            |chunk| {
                if chunk == "bc" {
                    output.push('b');
                    return false;
                }
                output.push_str(chunk);
                true
            },
            |prefix| {
                confirmed = prefix.to_vec();
                true
            },
        ));
        assert_eq!(output, "a🚀b");
        assert_eq!(String::from_utf16(&confirmed).unwrap(), "a🚀");
    }

    #[test]
    fn stops_after_losing_the_target_before_confirmation() {
        let mut sent = Vec::new();
        assert!(!send_chunks(
            "abcdef",
            2,
            |chunk| {
                sent.push(chunk.to_owned());
                true
            },
            |_| false,
        ));
        assert_eq!(sent, ["ab"]);
    }
}
