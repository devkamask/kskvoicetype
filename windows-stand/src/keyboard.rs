use std::{collections::HashSet, mem::size_of};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM},
        UI::{Input::*, WindowsAndMessaging::*},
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
            RIM_TYPEKEYBOARD => {
                let key = input.data.keyboard;
                Input::Key {
                    scan: key.MakeCode | ((key.Flags & (RI_KEY_E0 | RI_KEY_E1) as u16) << 8),
                    device: input.header.hDevice.0 as usize,
                    pressed: key.Flags & RI_KEY_BREAK as u16 == 0,
                }
            }
            RIM_TYPEMOUSE if input.data.mouse.Anonymous.Anonymous.usButtonFlags != 0 => {
                Input::MouseButtons
            }
            _ => Input::Other,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
