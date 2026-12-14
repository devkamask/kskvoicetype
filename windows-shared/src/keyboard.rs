use std::{collections::HashSet, mem::size_of};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM},
        UI::{
            Input::{KeyboardAndMouse::VK_MENU, *},
            WindowsAndMessaging::*,
        },
    },
    core::Result,
};

pub const SHIFTS: [u16; 2] = [0x2a, 0x36];

#[derive(Debug, PartialEq, Eq)]
pub enum Transition {
    Start,
    Stop,
    None,
}

pub struct Chord {
    keys: Vec<u16>,
    down: HashSet<(u16, usize)>,
}

impl Chord {
    pub fn new(keys: Vec<u16>) -> Self {
        Self {
            keys,
            down: HashSet::new(),
        }
    }

    pub fn contains(&self, scan: u16) -> bool {
        self.keys.contains(&scan)
    }

    pub fn reset(&mut self) {
        self.down.clear();
    }

    fn held(&self) -> bool {
        self.keys
            .iter()
            .all(|key| self.down.iter().any(|(scan, _)| key == scan))
    }

    pub fn update(&mut self, scan: u16, device: usize, pressed: bool) -> Transition {
        if !self.contains(scan) {
            return Transition::None;
        }
        let before = self.held();
        if pressed {
            self.down.insert((scan, device));
        } else {
            self.down.remove(&(scan, device));
        }
        match (before, self.held()) {
            (false, true) => Transition::Start,
            (true, false) => Transition::Stop,
            _ => Transition::None,
        }
    }
}

impl Default for Chord {
    fn default() -> Self {
        Self::new(SHIFTS.to_vec())
    }
}

pub enum Input {
    Key {
        scan: u16,
        device: usize,
        pressed: bool,
    },
    MouseButtons,
    Other,
}

pub fn register(window: HWND) -> Result<()> {
    unsafe {
        RegisterRawInputDevices(
            &[
                RAWINPUTDEVICE {
                    usUsagePage: 1,
                    usUsage: 6,
                    dwFlags: RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
                    hwndTarget: window,
                },
                RAWINPUTDEVICE {
                    usUsagePage: 1,
                    usUsage: 2,
                    dwFlags: RIDEV_INPUTSINK,
                    hwndTarget: window,
                },
            ],
            size_of::<RAWINPUTDEVICE>() as u32,
        )
    }
}

pub fn read(data: LPARAM) -> Result<Input> {
    let mut input = RAWINPUT::default();
    let mut bytes = size_of::<RAWINPUT>() as u32;
    unsafe {
        let read = GetRawInputData(
            HRAWINPUT(data.0 as _),
            RID_INPUT,
            Some((&mut input as *mut RAWINPUT).cast()),
            &mut bytes,
            size_of::<RAWINPUTHEADER>() as u32,
        );
        if read == u32::MAX {
            return Err(windows::core::Error::from_thread());
        }
        Ok(match RID_DEVICE_INFO_TYPE(input.header.dwType) {
            RIM_TYPEKEYBOARD => decode_key(input.data.keyboard, input.header.hDevice.0 as usize),
            RIM_TYPEMOUSE if button_pressed(input.data.mouse.Anonymous.Anonymous.usButtonFlags) => {
                Input::MouseButtons
            }
            _ => Input::Other,
        })
    }
}

// Только нажатия: колесо и отпускание кнопки каретку не переносят.
fn button_pressed(flags: u16) -> bool {
    let presses = RI_MOUSE_BUTTON_1_DOWN
        | RI_MOUSE_BUTTON_2_DOWN
        | RI_MOUSE_BUTTON_3_DOWN
        | RI_MOUSE_BUTTON_4_DOWN
        | RI_MOUSE_BUTTON_5_DOWN;
    u32::from(flags) & presses != 0
}

fn decode_key(key: RAWKEYBOARD, device: usize) -> Input {
    let scan = key.MakeCode | ((key.Flags & (RI_KEY_E0 | RI_KEY_E1) as u16) << 8);
    // Device-less Shift and Left Alt packets were observed alongside the hardware
    // chord. They must neither start a recording nor invalidate its target.
    if device == 0 && (SHIFTS.contains(&scan) || (key.VKey == VK_MENU.0 && scan == 0x38)) {
        return Input::Other;
    }
    Input::Key {
        scan,
        device,
        pressed: key.Flags & RI_KEY_BREAK as u16 == 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_LEFT;

    #[test]
    fn ignores_device_less_chord_modifiers_but_keeps_hardware_input_and_other_keys() {
        let alt = RAWKEYBOARD {
            MakeCode: 0x38,
            VKey: VK_MENU.0,
            ..Default::default()
        };
        assert!(matches!(decode_key(alt, 0), Input::Other));
        assert!(matches!(
            decode_key(alt, 1),
            Input::Key { pressed: true, .. }
        ));

        for scan in SHIFTS {
            let shift = RAWKEYBOARD {
                MakeCode: scan,
                ..Default::default()
            };
            assert!(matches!(decode_key(shift, 0), Input::Other));
            assert!(matches!(
                decode_key(shift, 1),
                Input::Key { pressed: true, .. }
            ));
        }

        let left = RAWKEYBOARD {
            MakeCode: 0x4b,
            Flags: RI_KEY_E0 as u16,
            VKey: VK_LEFT.0,
            ..Default::default()
        };
        assert!(matches!(
            decode_key(left, 0),
            Input::Key { pressed: true, .. }
        ));
    }

    #[test]
    fn counts_only_mouse_button_presses() {
        assert!(button_pressed(RI_MOUSE_BUTTON_1_DOWN as u16));
        assert!(button_pressed(RI_MOUSE_BUTTON_5_DOWN as u16));
        assert!(!button_pressed(RI_MOUSE_BUTTON_1_UP as u16));
        assert!(!button_pressed(RI_MOUSE_WHEEL as u16));
        assert!(!button_pressed(0));
    }

    #[test]
    fn can_start_again_with_the_other_shift_still_down() {
        let [left, right] = SHIFTS;
        let mut chord = Chord::default();
        assert_eq!(chord.update(right, 1, true), Transition::None);
        for _ in 0..2 {
            assert_eq!(chord.update(left, 1, true), Transition::Start);
            assert_eq!(chord.update(left, 1, true), Transition::None);
            assert_eq!(chord.update(left, 1, false), Transition::Stop);
        }
        assert_eq!(chord.update(right, 1, false), Transition::None);
    }
}
