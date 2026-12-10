use std::cell::Cell;
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::Result,
};

pub const MESSAGE: u32 = WM_APP + 4;

#[repr(usize)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Start,
    Stop,
    StopAndRelease,
    Release,
    OrdinarySpace,
}

#[derive(Clone, Copy, Default)]
enum Space {
    #[default]
    Up,
    Forwarded,
    Recording,
    Stopped,
}

impl Space {
    fn key(
        &mut self,
        key: VIRTUAL_KEY,
        pressed: bool,
        enabled: bool,
        down: impl Fn(VIRTUAL_KEY) -> bool,
    ) -> (bool, Option<Event>) {
        match key {
            VK_SPACE => {
                let shortcut = pressed
                    && matches!(self, Self::Up)
                    && enabled
                    && down(VK_CONTROL)
                    && ![VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].into_iter().any(down);
                self.input(pressed, shortcut)
            }
            // Windows hasn't updated the state of the Ctrl being released yet.
            VK_LCONTROL if !pressed => (false, self.control_released(down(VK_RCONTROL))),
            VK_RCONTROL if !pressed => (false, self.control_released(down(VK_LCONTROL))),
            _ => (false, None),
        }
    }

    fn input(&mut self, pressed: bool, shortcut: bool) -> (bool, Option<Event>) {
        use Space::*;
        let (next, suppress, event) = match (*self, pressed) {
            (Up, true) if shortcut => (Recording, true, Some(Event::Start)),
            (Up | Forwarded, true) => (Forwarded, false, Some(Event::OrdinarySpace)),
            (Recording, true) => (Recording, true, None),
            (Stopped, true) => (Stopped, true, None),
            (Recording, false) => (Up, true, Some(Event::StopAndRelease)),
            (Stopped, false) => (Up, true, Some(Event::Release)),
            (Up | Forwarded, false) => (Up, false, None),
        };
        *self = next;
        (suppress, event)
    }

    fn control_released(&mut self, other_control_down: bool) -> Option<Event> {
        if matches!(self, Self::Recording) && !other_control_down {
            *self = Self::Stopped;
            return Some(Event::Stop);
        }
        None
    }
}

#[derive(Clone, Copy, Default)]
struct State {
    window: HWND,
    enabled: bool,
    space: Space,
}

thread_local! {
    static STATE: Cell<State> = Cell::new(State::default());
}

pub struct Hook(HHOOK);

impl Hook {
    pub fn install(window: HWND, instance: HINSTANCE) -> Result<Self> {
        let hook =
            unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), Some(instance), 0)? };
        STATE.set(State {
            window,
            ..State::default()
        });
        Ok(Self(hook))
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        STATE.set(State::default());
        unsafe {
            let _ = UnhookWindowsHookEx(self.0);
        }
    }
}

pub fn enable(enabled: bool) {
    let mut state = STATE.get();
    state.enabled = enabled;
    STATE.set(state);
}

pub fn reset() {
    let mut state = STATE.get();
    state.space = Space::Up;
    STATE.set(state);
}

pub fn raw_chord_key(scan: u16) -> bool {
    matches!(scan, 0x39 | 0x1d | 0x11d)
}

fn down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if !key.flags.contains(LLKHF_INJECTED) && handle(key) {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn handle(key: &KBDLLHOOKSTRUCT) -> bool {
    let mut state = STATE.get();
    let pressed = !key.flags.contains(LLKHF_UP);
    let (suppress, event) =
        state
            .space
            .key(VIRTUAL_KEY(key.vkCode as u16), pressed, state.enabled, down);
    if let Some(event) = event
        && unsafe {
            PostMessageW(
                Some(state.window),
                MESSAGE,
                WPARAM(event as usize),
                LPARAM(key.time as isize),
            )
        }
        .is_err()
        && event == Event::Start
    {
        state.space = Space::Forwarded;
        STATE.set(state);
        return false;
    }
    STATE.set(state);
    suppress
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_dictation_with_space_released_first() {
        for ctrl in [VK_LCONTROL, VK_RCONTROL] {
            let mut space = Space::Up;
            let held = |key| [VK_CONTROL, ctrl].contains(&key);
            for _ in 0..3 {
                assert_eq!(space.key(ctrl, true, true, |_| false), (false, None));
                assert_eq!(
                    space.key(VK_SPACE, true, true, held),
                    (true, Some(Event::Start))
                );
                assert_eq!(space.key(VK_SPACE, true, true, held), (true, None));
                assert_eq!(
                    space.key(VK_SPACE, false, true, held),
                    (true, Some(Event::StopAndRelease))
                );
                assert_eq!(space.key(ctrl, false, true, held), (false, None));
            }
        }
    }

    #[test]
    fn last_control_release_stops_and_space_stays_suppressed_until_key_up() {
        for (first, last) in [(VK_LCONTROL, VK_RCONTROL), (VK_RCONTROL, VK_LCONTROL)] {
            let mut space = Space::Up;
            assert_eq!(
                space.key(VK_SPACE, true, true, |key| key == VK_CONTROL),
                (true, Some(Event::Start))
            );
            assert_eq!(
                space.key(first, false, true, |key| key == last),
                (false, None)
            );
            assert_eq!(
                space.key(last, false, true, |key| key == last),
                (false, Some(Event::Stop))
            );
            assert_eq!(space.key(VK_SPACE, true, true, |_| false), (true, None));
            assert_eq!(
                space.key(VK_SPACE, false, true, |_| false),
                (true, Some(Event::Release))
            );
            assert_eq!(
                space.key(VK_SPACE, true, true, |key| key == VK_CONTROL),
                (true, Some(Event::Start))
            );
        }
    }

    #[test]
    fn forwards_normal_space_and_never_captures_its_autorepeat() {
        let mut space = Space::Up;
        assert_eq!(
            space.input(true, false),
            (false, Some(Event::OrdinarySpace))
        );
        assert_eq!(space.input(true, true), (false, Some(Event::OrdinarySpace)));
        assert_eq!(space.input(false, false), (false, None));
    }

    #[test]
    fn leaves_other_shortcuts_to_windows() {
        let mut space = Space::Up;
        for modifier in [VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN] {
            let held = |key| [VK_CONTROL, modifier].contains(&key);
            assert_eq!(
                space.key(VK_SPACE, true, true, held),
                (false, Some(Event::OrdinarySpace))
            );
            assert_eq!(space.key(VK_SPACE, false, true, held), (false, None));
        }
        assert_eq!(
            space.key(VK_C, true, true, |key| key == VK_CONTROL),
            (false, None)
        );
    }
}
