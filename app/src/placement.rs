use crate::editor::Geometry;
use std::mem::size_of;
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::*,
    UI::{HiDpi::*, WindowsAndMessaging::*},
};
use windows_shared::draft::{COMPACT_HEIGHT, COMPACT_WIDTH};

pub fn place(
    window: HWND,
    fallback: HMONITOR,
    geometry: Option<&Geometry>,
) -> windows::core::Result<()> {
    unsafe {
        let anchor = geometry.and_then(anchor);
        let anchor_monitor = anchor.map(|rect| MonitorFromRect(&rect, MONITOR_DEFAULTTONULL));
        let monitor = anchor_monitor
            .filter(|monitor| !monitor.is_invalid())
            .unwrap_or(fallback);
        let anchor = anchor.filter(|_| anchor_monitor == Some(monitor));
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info).ok()?;
        // The panel is hidden when positioned. Move a one-pixel window to the
        // selected monitor before asking Windows for its per-window DPI.
        SetWindowPos(
            window,
            None,
            info.rcWork.left,
            info.rcWork.top,
            1,
            1,
            SWP_NOACTIVATE | SWP_NOZORDER,
        )?;
        let dpi = GetDpiForWindow(window);
        let rect = position(info.rcWork, anchor, dpi as i32);
        SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOACTIVATE,
        )?;
        Ok(())
    }
}

fn anchor(geometry: &Geometry) -> Option<RECT> {
    let field = geometry.field;
    if let Some(caret) = geometry.caret.filter(|caret| {
        field.is_none_or(|field| {
            caret.left >= field.left
                && caret.left <= field.right
                && caret.top >= field.top
                && caret.top < field.bottom
        })
    }) {
        // If the editor spans several text lines, favor the line the user is on.
        if field.is_none_or(|field| field.bottom - field.top > 3 * (caret.bottom - caret.top)) {
            // A native caret may be zero pixels wide.
            return Some(RECT {
                right: caret.right.max(caret.left + 1),
                ..caret
            });
        }
    }
    field
}

fn position(work: RECT, anchor: Option<RECT>, dpi: i32) -> RECT {
    let scale = |dip| (dip * dpi + 48) / 96;
    let width = scale(COMPACT_WIDTH).min(work.right - work.left);
    let height = scale(COMPACT_HEIGHT).min(work.bottom - work.top);
    let gap = scale(16);
    let (left, top) = if let Some(anchor) = anchor {
        let above = anchor.top - gap - work.top;
        let below = work.bottom - anchor.bottom - gap;
        let top = if above >= height || (below < height && above >= below) {
            anchor.top - gap - height
        } else {
            anchor.bottom + gap
        };
        (anchor.left, top)
    } else {
        (work.right - width - gap, work.bottom - height - gap)
    };
    let left = left.clamp(work.left, work.right - width);
    let top = top.clamp(work.top, work.bottom - height);
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_negative_coordinates_right_edge_and_dpi() {
        let work = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        let field = RECT {
            left: -170,
            top: 20,
            right: -60,
            bottom: 50,
        };
        let popup = position(work, Some(field), 144);
        assert_eq!(
            (popup.left, popup.top, popup.right, popup.bottom),
            (-612, 74, 0, 197)
        );
        let field = RECT {
            top: 980,
            bottom: 1010,
            ..field
        };
        assert_eq!(position(work, Some(field), 144).bottom, 956);
    }

    #[test]
    fn keeps_fallback_inside_small_work_area() {
        let work = RECT {
            left: 100,
            top: 20,
            right: 400,
            bottom: 100,
        };
        assert_eq!(position(work, None, 96), work);
    }
}
