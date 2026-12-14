use std::{mem::size_of, ptr::null_mut};
use windows::{
    Foundation::TypedEventHandler,
    UI::ViewManagement::{UIColorType, UISettings},
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, POINT, RECT, SIZE, WPARAM},
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::{
                AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
                CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
                HBITMAP, HDC, InvalidateRect, SelectObject,
            },
        },
        UI::{
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{
                GetClientRect, PostMessageW, ULW_ALPHA, UpdateLayeredWindow, WM_APP,
            },
        },
    },
    core::{Result, w},
};

pub const WIDTH: i32 = 410;
pub const HEIGHT: i32 = 110;
pub const COMPACT_WIDTH: i32 = 408;
pub const COMPACT_HEIGHT: i32 = 82;
const COMPACT_PADDING_X: f32 = 10.0;
const COMPACT_PADDING_Y: f32 = 6.0;
const COMPACT_BODY_TOP: f32 = 24.0;
const COMPACT_BORDER: f32 = 2.0;
const COMPACT_RADIUS: f32 = 6.0;
pub const THEME_CHANGED: u32 = WM_APP + 1;
pub const COPY: (f32, f32) = (14.0, 150.0);
pub const CLOSE: (f32, f32) = (310.0, 396.0);
pub const BUTTON_TOP: f32 = 72.0;
pub const BUTTON_BOTTOM: f32 = 98.0;

pub struct Draft {
    factory: ID2D1Factory,
    write: IDWriteFactory,
    title: IDWriteTextFormat,
    body: IDWriteTextFormat,
    compact_title: IDWriteTextFormat,
    compact_body: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    compact_surface: Option<LayeredSurface>,
    settings: UISettings,
    theme_token: Option<i64>,
}

impl Draft {
    pub fn new() -> Result<Self> {
        unsafe {
            let factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |weight, size| {
                write.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("ru-RU"),
                )
            };
            Ok(Self {
                factory,
                title: format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0)?,
                body: format(DWRITE_FONT_WEIGHT_NORMAL, 16.0)?,
                compact_title: format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.0)?,
                compact_body: format(DWRITE_FONT_WEIGHT_NORMAL, 13.0)?,
                write,
                target: None,
                compact_surface: None,
                settings: UISettings::new()?,
                theme_token: None,
            })
        }
    }

    pub fn watch_theme(&mut self, window: HWND) -> Result<()> {
        let handle = window.0 as usize;
        self.theme_token = Some(self.settings.ColorValuesChanged(&TypedEventHandler::new(
            move |_, _| {
                unsafe {
                    let _ =
                        PostMessageW(Some(HWND(handle as _)), THEME_CHANGED, WPARAM(0), LPARAM(0));
                }
                Ok(())
            },
        ))?);
        Ok(())
    }

    pub fn resize(&mut self) {
        self.target = None;
        self.compact_surface = None;
    }

    pub fn paint(&mut self, window: HWND, title: &str, text: &str, can_copy: bool) -> Result<()> {
        unsafe {
            let target = match &self.target {
                Some(target) => target,
                None => {
                    let mut client = RECT::default();
                    GetClientRect(window, &mut client)?;
                    let dpi = GetDpiForWindow(window) as f32;
                    self.target.insert(self.factory.CreateHwndRenderTarget(
                        &D2D1_RENDER_TARGET_PROPERTIES {
                            dpiX: dpi,
                            dpiY: dpi,
                            ..Default::default()
                        },
                        &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                            hwnd: window,
                            pixelSize: D2D_SIZE_U {
                                width: client.right as u32,
                                height: client.bottom as u32,
                            },
                            ..Default::default()
                        },
                    )?)
                }
            };
            let background = color(&self.settings, UIColorType::Background)?;
            let foreground = color(&self.settings, UIColorType::Foreground)?;
            let ink = target.CreateSolidColorBrush(&foreground, None)?;
            let outline = target.CreateSolidColorBrush(&foreground, None)?;
            outline.SetOpacity(0.45);
            let size = target.GetSize();
            target.BeginDraw();
            target.Clear(Some(&background));
            target.DrawRectangle(
                &rect(0.5, 0.5, size.width - 0.5, size.height - 0.5),
                &outline,
                1.0,
                None,
            );
            let draw = |text: &str, format: &IDWriteTextFormat, area: D2D_RECT_F| {
                let wide: Vec<_> = text.encode_utf16().collect();
                target.DrawText(
                    &wide,
                    format,
                    &area,
                    &ink,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            };
            draw(title, &self.title, rect(14.0, 9.0, 396.0, 31.0));
            draw(text, &self.body, rect(14.0, 33.0, 396.0, 71.0));
            let button = |(left, right), label| {
                target.DrawRectangle(
                    &rect(left, BUTTON_TOP, right, BUTTON_BOTTOM),
                    &outline,
                    1.0,
                    None,
                );
                draw(
                    label,
                    &self.title,
                    rect(left + 9.0, BUTTON_TOP + 4.0, right, BUTTON_BOTTOM),
                );
            };
            if can_copy {
                button(COPY, "Скопировать итог");
            }
            button(CLOSE, "Закрыть");
            let result = target.EndDraw(None, None);
            if result.is_err() {
                self.target = None;
                let _ = InvalidateRect(Some(window), None, false);
            }
            result
        }
    }

    pub fn paint_compact(&mut self, window: HWND, title: &str, text: &str) -> Result<()> {
        unsafe {
            let mut client = RECT::default();
            GetClientRect(window, &mut client)?;
            let dpi = GetDpiForWindow(window);
            let surface = match &self.compact_surface {
                Some(surface) if surface.client == client && surface.dpi == dpi => surface,
                _ => self
                    .compact_surface
                    .insert(LayeredSurface::new(&self.factory, client, dpi)?),
            };
            let target = &surface.target;
            let mut background = color(&self.settings, UIColorType::Background)?;
            let luminance = 0.2126 * background.r + 0.7152 * background.g + 0.0722 * background.b;
            let edge = if luminance >= 0.5 { 0.0 } else { 1.0 };
            let outline = target.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: edge,
                    g: edge,
                    b: edge,
                    a: 1.0,
                },
                None,
            )?;
            background.a = 0.85;
            let background = target.CreateSolidColorBrush(&background, None)?;
            let foreground = color(&self.settings, UIColorType::Foreground)?;
            let ink = target.CreateSolidColorBrush(&foreground, None)?;
            let size = target.GetSize();
            let body_top = if title.is_empty() {
                COMPACT_PADDING_Y
            } else {
                COMPACT_BODY_TOP
            };
            let area = rect(
                COMPACT_PADDING_X,
                body_top,
                size.width - COMPACT_PADDING_X,
                size.height - COMPACT_PADDING_Y,
            );
            let wide: Vec<_> = text.encode_utf16().collect();
            let layout = self.write.CreateTextLayout(
                &wide,
                &self.compact_body,
                (area.right - area.left).max(1.0),
                f32::MAX,
            )?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            let title: Vec<_> = title.encode_utf16().collect();

            target.BeginDraw();
            target.Clear(None);
            let inset = COMPACT_BORDER / 2.0;
            // Подложка заканчивается на середине линии рамки, чтобы не давать каймы на углах.
            let shape = D2D1_ROUNDED_RECT {
                rect: rect(inset, inset, size.width - inset, size.height - inset),
                radiusX: COMPACT_RADIUS - inset,
                radiusY: COMPACT_RADIUS - inset,
            };
            target.FillRoundedRectangle(&shape, &background);
            target.DrawRoundedRectangle(&shape, &outline, COMPACT_BORDER, None);
            if !title.is_empty() && area.right > area.left && area.bottom > COMPACT_PADDING_Y {
                target.DrawText(
                    &title,
                    &self.compact_title,
                    &rect(
                        area.left,
                        COMPACT_PADDING_Y,
                        area.right,
                        area.top.min(area.bottom),
                    ),
                    &ink,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            if area.right > area.left && area.bottom > area.top {
                target.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED);
                target.DrawTextLayout(
                    windows_numerics::Vector2 {
                        X: area.left,
                        Y: area.top.min(area.bottom - metrics.height),
                    },
                    &layout,
                    &ink,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                target.PopAxisAlignedClip();
            }
            if let Err(error) = target.EndDraw(None, None) {
                self.compact_surface = None;
                return Err(error);
            }
            surface.present(window)
        }
    }
}

struct LayeredSurface {
    target: ID2D1DCRenderTarget,
    bitmap: HBITMAP,
    dc: HDC,
    client: RECT,
    dpi: u32,
}

impl LayeredSurface {
    fn new(factory: &ID2D1Factory, client: RECT, dpi: u32) -> Result<Self> {
        unsafe {
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi as f32,
                dpiY: dpi as f32,
                ..Default::default()
            })?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(windows::core::Error::from_thread());
            }
            let mut surface = Self {
                target,
                bitmap: HBITMAP::default(),
                dc,
                client,
                dpi,
            };
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: client.right,
                    biHeight: -client.bottom,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels = null_mut();
            surface.bitmap =
                CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut pixels, None, 0)?;
            if SelectObject(dc, surface.bitmap.into()).is_invalid() {
                return Err(windows::core::Error::from_thread());
            }
            surface.target.BindDC(dc, &client)?;
            surface
                .target
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            Ok(surface)
        }
    }

    fn present(&self, window: HWND) -> Result<()> {
        unsafe {
            UpdateLayeredWindow(
                window,
                None,
                None,
                Some(&SIZE {
                    cx: self.client.right,
                    cy: self.client.bottom,
                }),
                Some(self.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                }),
                ULW_ALPHA,
            )
        }
    }
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
        }
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        if let Some(token) = self.theme_token {
            let _ = self.settings.RemoveColorValuesChanged(token);
        }
    }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

fn color(settings: &UISettings, kind: UIColorType) -> Result<D2D1_COLOR_F> {
    let color = settings.GetColorValue(kind)?;
    Ok(D2D1_COLOR_F {
        r: f32::from(color.R) / 255.0,
        g: f32::from(color.G) / 255.0,
        b: f32::from(color.B) / 255.0,
        a: 1.0,
    })
}
