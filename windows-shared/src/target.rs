use std::mem::size_of;
use windows::Win32::{
    Foundation::{GlobalFree, HWND},
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
    },
    UI::{Accessibility::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::GetForegroundWindow},
};

pub struct Target {
    window: HWND,
    element: IUIAutomationElement,
    range: IUIAutomationTextRange,
    offsets: (usize, usize),
}

impl Target {
    pub fn capture(automation: &IUIAutomation) -> Option<Self> {
        let window = unsafe { GetForegroundWindow() };
        let element = unsafe { automation.GetFocusedElement().ok()? };
        Self::capture_element(window, element)
    }

    pub fn capture_element(window: HWND, element: IUIAutomationElement) -> Option<Self> {
        unsafe {
            if window.is_invalid() {
                return None;
            }
            if !element.CurrentHasKeyboardFocus().ok()?.as_bool()
                || !element.CurrentIsEnabled().ok()?.as_bool()
                || element.CurrentIsPassword().ok()?.as_bool()
            {
                return None;
            }
            let pattern: IUIAutomationTextPattern =
                element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
            let ranges = pattern.GetSelection().ok()?;
            if ranges.Length().ok()? != 1 {
                return None;
            }
            let range = ranges.GetElement(0).ok()?;
            let editable = element
                .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .and_then(|value| value.CurrentIsReadOnly())
                .map(|read_only| !read_only.as_bool())
                .unwrap_or_else(|_| {
                    range
                        .GetAttributeValue(UIA_IsReadOnlyAttributeId)
                        .is_ok_and(|value| {
                            let value = &*value.Anonymous.Anonymous;
                            value.vt == windows::Win32::System::Variant::VT_BOOL
                                && value.Anonymous.boolVal.0 == 0
                        })
                });
            if !editable {
                return None;
            }

            // Text ranges can track live edits. Preserve numeric boundaries as well.
            let prefix = pattern.DocumentRange().ok()?;
            let start = offset(&prefix, &range, TextPatternRangeEndpoint_Start)?;
            let end = offset(&prefix, &range, TextPatternRangeEndpoint_End)?;
            if GetForegroundWindow() != window {
                return None;
            }
            Some(Self {
                window,
                element,
                range,
                offsets: (start, end),
            })
        }
    }

    pub fn matches(&self, automation: &IUIAutomation) -> bool {
        unsafe {
            if GetForegroundWindow() != self.window {
                return false;
            }
            let Some(current) = Self::capture(automation) else {
                return false;
            };
            current.window == self.window
                && automation
                    .CompareElements(&self.element, &current.element)
                    .is_ok_and(|same| same.as_bool())
                && self.offsets == current.offsets
                && [TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End]
                    .into_iter()
                    .all(|end| self.range.CompareEndpoints(end, &current.range, end) == Ok(0))
                && GetForegroundWindow() == self.window
        }
    }

    pub fn still_focused(&self, automation: &IUIAutomation) -> bool {
        unsafe {
            GetForegroundWindow() == self.window
                && automation.GetFocusedElement().is_ok_and(|element| {
                    element
                        .CurrentHasKeyboardFocus()
                        .is_ok_and(|focused| focused.as_bool())
                        && automation
                            .CompareElements(&self.element, &element)
                            .is_ok_and(|same| same.as_bool())
                })
                && GetForegroundWindow() == self.window
        }
    }

    pub fn received(&self, units: &[u16]) -> bool {
        unsafe {
            let check = || -> Option<bool> {
                let pattern: IUIAutomationTextPattern =
                    self.element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
                let ranges = pattern.GetSelection().ok()?;
                if ranges.Length().ok()? != 1 {
                    return Some(false);
                }
                let caret = ranges.GetElement(0).ok()?;
                if caret
                    .CompareEndpoints(
                        TextPatternRangeEndpoint_Start,
                        &caret,
                        TextPatternRangeEndpoint_End,
                    )
                    .ok()?
                    != 0
                {
                    return Some(false);
                }
                let document = pattern.DocumentRange().ok()?;
                let prefix = prefix_text(&document, &caret, TextPatternRangeEndpoint_Start)?;
                let inserted = prefix.get(self.offsets.0..)?;
                Some(normalize_line_breaks(inserted).eq(normalize_line_breaks(units)))
            };
            check().unwrap_or(false)
        }
    }
}

fn normalize_line_breaks(units: &[u16]) -> impl Iterator<Item = u16> + '_ {
    let mut units = units.iter().copied().peekable();
    std::iter::from_fn(move || match units.next()? {
        13 => {
            units.next_if_eq(&10);
            Some(10)
        }
        unit => Some(unit),
    })
}

fn offset(
    prefix: &IUIAutomationTextRange,
    range: &IUIAutomationTextRange,
    endpoint: TextPatternRangeEndpoint,
) -> Option<usize> {
    prefix_text(prefix, range, endpoint).map(|text| text.len())
}

fn prefix_text(
    prefix: &IUIAutomationTextRange,
    range: &IUIAutomationTextRange,
    endpoint: TextPatternRangeEndpoint,
) -> Option<windows::core::BSTR> {
    // Bound work for large or virtualized documents. A truncated prefix is ambiguous.
    const LIMIT: i32 = 65_536;
    unsafe {
        prefix
            .MoveEndpointByRange(TextPatternRangeEndpoint_End, range, endpoint)
            .ok()?;
        let text = prefix.GetText(LIMIT).ok()?;
        (text.len() < LIMIT as usize).then_some(text)
    }
}

pub fn send_unit(unit: u16) -> u32 {
    let events = unicode_events(unit);
    unsafe { SendInput(&events, size_of::<INPUT>() as i32) }
}

fn unicode_events(unit: u16) -> [INPUT; 2] {
    [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP].map(|flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wScan: unit,
                dwFlags: flags,
                ..Default::default()
            },
        },
    })
}

const MODIFIERS: [(VIRTUAL_KEY, &str); 8] = [
    (VK_LCONTROL, "LCtrl"),
    (VK_RCONTROL, "RCtrl"),
    (VK_LSHIFT, "LShift"),
    (VK_RSHIFT, "RShift"),
    (VK_LMENU, "LAlt"),
    (VK_RMENU, "RAlt"),
    (VK_LWIN, "LWin"),
    (VK_RWIN, "RWin"),
];
// Виртуальная клавиша без назначения: одиночное отпускание Alt или Win открыло бы меню.
const MASK: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

pub struct Sent {
    pub accepted: usize,
    pub total: usize,
    /// Модификаторы, отпущенные перед текстом.
    pub released: Vec<&'static str>,
}

/// Отпускает зажатые модификаторы и набирает текст одним вызовом `SendInput`.
pub fn send_text(text: &str) -> Sent {
    let (held, released): (Vec<_>, Vec<_>) = MODIFIERS
        .into_iter()
        .filter(|(key, _)| unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 })
        .unzip();
    let events = input_events(text, &held);
    let accepted = unsafe { SendInput(&events, size_of::<INPUT>() as i32) };
    Sent {
        accepted: accepted as usize,
        total: events.len(),
        released,
    }
}

fn input_events(text: &str, held: &[VIRTUAL_KEY]) -> Vec<INPUT> {
    let mut events = Vec::new();
    if held
        .iter()
        .any(|key| [VK_LMENU, VK_RMENU, VK_LWIN, VK_RWIN].contains(key))
    {
        events.extend([key_event(MASK, false), key_event(MASK, true)]);
    }
    events.extend(held.iter().map(|&key| key_event(key, true)));
    for unit in text.encode_utf16() {
        events.extend(match unit {
            // Chromium-based editors ignore Unicode packets for line breaks.
            10 => [false, true].map(|up| key_event(VK_RETURN, up)),
            unit => unicode_events(unit),
        });
    }
    events
}

fn key_event(key: VIRTUAL_KEY, up: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    if [VK_RCONTROL, VK_RMENU, VK_LWIN, VK_RWIN].contains(&key) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

pub fn copy(window: HWND, text: &str) -> windows::core::Result<()> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Ole::CF_UNICODETEXT;

    let units: Vec<_> = text.encode_utf16().chain([0]).collect();
    unsafe {
        OpenClipboard(Some(window))?;
        let result = (|| {
            let memory = GlobalAlloc(GMEM_MOVEABLE, units.len() * size_of::<u16>())?;
            let result = (|| {
                let destination = GlobalLock(memory).cast::<u16>();
                if destination.is_null() {
                    return Err(windows::core::Error::from_thread());
                }
                destination.copy_from_nonoverlapping(units.as_ptr(), units.len());
                // Unlocking the last lock returns zero even on success.
                let _ = GlobalUnlock(memory);
                EmptyClipboard()?;
                SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memory.0)))?;
                Ok(())
            })();
            if result.is_err() {
                let _ = GlobalFree(Some(memory));
            }
            result
        })();
        let _ = CloseClipboard();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(text: &str, held: &[VIRTUAL_KEY]) -> Vec<(u16, u16, bool)> {
        input_events(text, held)
            .iter()
            .map(|event| {
                let key = unsafe { event.Anonymous.ki };
                (key.wVk.0, key.wScan, key.dwFlags.contains(KEYEVENTF_KEYUP))
            })
            .collect()
    }

    #[test]
    fn releases_held_modifiers_before_the_text_and_masks_alt_and_win() {
        let text = [(0, u16::from(b'a'), false), (0, u16::from(b'a'), true)];
        let up = |key: VIRTUAL_KEY| (key.0, 0, true);
        let mask = [(MASK.0, 0, false), up(MASK)];

        assert_eq!(keys("a", &[]), text);
        assert_eq!(
            keys("a", &[VK_LCONTROL]),
            [&[up(VK_LCONTROL)][..], &text].concat()
        );
        for key in [VK_LMENU, VK_RWIN] {
            assert_eq!(
                keys("a", &[VK_LCONTROL, key]),
                [&mask[..], &[up(VK_LCONTROL), up(key)], &text].concat()
            );
        }
    }
}
