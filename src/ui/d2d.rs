use crate::config::DeviceCategory;
use std::ffi::c_void;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW,
    D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget, ID2D1SolidColorBrush,
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_ROUNDED_RECT, D2D1_SWEEP_DIRECTION_CLOCKWISE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EndPaint,
    SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
    DIB_RGB_COLORS, HBITMAP, HDC, HMONITOR, PAINTSTRUCT,
};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetClientRect, IsWindowVisible, UpdateLayeredWindow, ULW_ALPHA,
};

pub fn debug_log(s: &str) {
    use std::io::Write;
    let p = std::env::temp_dir().join("battery_dock.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{s}");
    }
}

pub struct D2dResources {
    pub factory: ID2D1Factory,
    pub dwrite: IDWriteFactory,
    pub text_11_bold: IDWriteTextFormat,
    pub text_12: IDWriteTextFormat,
    pub text_12_bold: IDWriteTextFormat,
    pub text_13_bold: IDWriteTextFormat,
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

impl D2dResources {
    pub fn new() -> windows::core::Result<Self> {
        unsafe {
            let factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let font_name = to_wide("Segoe UI Variable Text");
            let locale = to_wide("zh-CN");

            let text_12 = dwrite.CreateTextFormat(
                PCWSTR(font_name.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.0,
                PCWSTR(locale.as_ptr()),
            )?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            let ellipsis = dwrite.CreateEllipsisTrimmingSign(&text_12).ok();

            let _ = text_12.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = text_12.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = text_12.SetTrimming(&trimming, ellipsis.as_ref());

            let text_11_bold = dwrite.CreateTextFormat(
                PCWSTR(font_name.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                11.0,
                PCWSTR(locale.as_ptr()),
            )?;
            let _ = text_11_bold.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = text_11_bold.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = text_11_bold.SetTrimming(&trimming, ellipsis.as_ref());

            let text_12_bold = dwrite.CreateTextFormat(
                PCWSTR(font_name.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.0,
                PCWSTR(locale.as_ptr()),
            )?;
            let _ = text_12_bold.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = text_12_bold.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = text_12_bold.SetTrimming(&trimming, ellipsis.as_ref());

            let text_13_bold = dwrite.CreateTextFormat(
                PCWSTR(font_name.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                13.0,
                PCWSTR(locale.as_ptr()),
            )?;
            let _ = text_13_bold.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = text_13_bold.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = text_13_bold.SetTrimming(&trimming, ellipsis.as_ref());

            Ok(Self {
                factory,
                dwrite,
                text_11_bold,
                text_12,
                text_12_bold,
                text_13_bold,
            })
        }
    }
}

pub fn read_hkcu_dword(sub_path: &str, value_name: &str) -> Option<u32> {
    unsafe {
        let sub = to_wide(sub_path);
        let val = to_wide(value_name);
        let mut data: u32 = 0;
        let mut size: u32 = 4;
        let rc = RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut c_void),
            Some(&mut size),
        );
        if rc.is_ok() {
            Some(data)
        } else {
            None
        }
    }
}

pub fn detect_taskbar_registry_flags() -> (Option<u32>, Option<u32>) {
    let path = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced";
    (
        read_hkcu_dword(path, "TaskbarSmallIcons"),
        read_hkcu_dword(path, "TaskbarSi"),
    )
}

pub fn resolve_taskbar_hidden(auto_hide: bool, tray_visible: bool) -> bool {
    auto_hide || !tray_visible
}

pub fn is_taskbar_hidden() -> bool {
    unsafe {
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        let state = SHAppBarMessage(ABM_GETSTATE, &mut abd);
        let auto_hide = (state & ABS_AUTOHIDE as usize) != 0;

        let taskbar_name = to_wide("Shell_TrayWnd");
        let primary_visible = FindWindowW(PCWSTR(taskbar_name.as_ptr()), PCWSTR::null())
            .is_ok_and(|h| !h.is_invalid() && IsWindowVisible(h).as_bool());

        let any_tray_visible = if primary_visible {
            true
        } else {
            let sec_name = to_wide("Shell_SecondaryTrayWnd");
            let mut cur = HWND::default();
            let mut found_visible = false;
            for _ in 0..32 {
                let Ok(next) = FindWindowExW(
                    HWND::default(),
                    cur,
                    PCWSTR(sec_name.as_ptr()),
                    PCWSTR::null(),
                ) else {
                    break;
                };
                if next.is_invalid() || next == cur {
                    break;
                }
                if IsWindowVisible(next).as_bool() {
                    found_visible = true;
                    break;
                }
                cur = next;
            }
            found_visible
        };

        resolve_taskbar_hidden(auto_hide, any_tray_visible)
    }
}

pub fn is_system_dark_taskbar() -> bool {
    unsafe {
        let sub = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let val = to_wide("SystemUsesLightTheme");
        let mut data: u32 = 0;
        let mut size: u32 = 4;
        let rc = RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut c_void),
            Some(&mut size),
        );
        if rc.is_ok() {
            data == 0
        } else {
            true
        }
    }
}

pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

pub fn get_system_accent_color(dark: bool) -> D2D1_COLOR_F {
    unsafe {
        // 1. 优先读取 Win10/11 AccentPalette（32 字节调色板，含深浅主题对应色阶）
        let sub_accent = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent");
        let val_palette = to_wide("AccentPalette");
        let mut palette = [0u8; 32];
        let mut p_size = palette.len() as u32;
        if RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_accent.as_ptr()),
            PCWSTR(val_palette.as_ptr()),
            RRF_RT_REG_BINARY,
            None,
            Some(palette.as_mut_ptr() as *mut c_void),
            Some(&mut p_size),
        )
        .is_ok()
            && p_size >= 20
        {
            let idx = if dark { 4 } else { 16 };
            return rgba(palette[idx], palette[idx + 1], palette[idx + 2], 1.0);
        }

        // 2. 回退读取 AccentColorMenu / DWM AccentColor (DWORD: 0xAABBGGRR)
        for (sub_path, val_name) in [
            ("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent", "AccentColorMenu"),
            ("Software\\Microsoft\\Windows\\DWM", "AccentColor"),
        ] {
            let sub = to_wide(sub_path);
            let val = to_wide(val_name);
            let mut abgr: u32 = 0;
            let mut size: u32 = 4;
            if RegGetValueW(
                HKEY_CURRENT_USER,
                PCWSTR(sub.as_ptr()),
                PCWSTR(val.as_ptr()),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut abgr as *mut u32 as *mut c_void),
                Some(&mut size),
            )
            .is_ok()
            {
                let r = (abgr & 0xFF) as u8;
                let g = ((abgr >> 8) & 0xFF) as u8;
                let b = ((abgr >> 16) & 0xFF) as u8;
                return rgba(r, g, b, 1.0);
            }
        }
    }

    if dark {
        rgba(96, 205, 255, 1.0)
    } else {
        rgba(0, 103, 192, 1.0)
    }
}

pub fn accent_foreground_color(accent: D2D1_COLOR_F) -> D2D1_COLOR_F {
    let luminance = 0.299 * accent.r + 0.587 * accent.g + 0.114 * accent.b;
    if luminance >= 0.58 {
        rgba(0, 0, 0, 0.92)
    } else {
        rgba(255, 255, 255, 0.96)
    }
}

pub fn app_accent_color(dark: bool, use_system_accent: bool) -> D2D1_COLOR_F {
    if use_system_accent {
        get_system_accent_color(dark)
    } else if dark {
        rgba(30, 112, 255, 1.0) // Logo 皇家蓝（深色模式适配 #1E70FF）
    } else {
        rgba(0, 88, 250, 1.0) // Logo 皇家蓝（#0058FA）
    }
}

pub fn battery_accent_color(
    pct: Option<u8>,
    _charging: bool,
    online: bool,
    dark: bool,
    use_system_accent: bool,
) -> D2D1_COLOR_F {
    // 离线设备统一使用无彩色深灰/近黑，不以颜色区分电量
    if !online {
        return if dark {
            rgba(110, 110, 110, 0.90)
        } else {
            rgba(58, 58, 58, 0.88)
        };
    }
    if let Some(p) = pct {
        if p <= 15 {
            return if dark {
                rgba(255, 153, 164, 1.0) // 极低电量警示红 #FF99A4
            } else {
                rgba(196, 43, 28, 1.0) // 极低电量警示红 #C42B1C
            };
        }
        if p <= 30 {
            return if dark {
                rgba(252, 225, 0, 1.0) // 较低电量提示黄 #FCE100
            } else {
                rgba(217, 119, 6, 1.0) // 较低电量提示黄 #D97706
            };
        }
    }
    // 电量充足 (> 30%)：跟随应用主题色（系统主题色或 Logo 皇家蓝）
    app_accent_color(dark, use_system_accent)
}

pub struct LayeredSurface {
    hdc: HDC,
    hbmp: HBITMAP,
    bits: *mut u8,
    pub width: i32,
    pub height: i32,
}

impl LayeredSurface {
    pub fn new(width: i32, height: i32) -> Option<Self> {
        unsafe {
            let mem_dc = CreateCompatibleDC(None);
            if mem_dc.is_invalid() {
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let hbmp = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            SelectObject(mem_dc, hbmp);
            Some(Self {
                hdc: mem_dc,
                hbmp,
                bits: bits as *mut u8,
                width,
                height,
            })
        }
    }

    pub fn draw_to_hdc<F>(&self, res: &D2dResources, target_hdc: HDC, dpi_scale: f32, f: F)
    where
        F: FnOnce(&ID2D1RenderTarget),
    {
        unsafe {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0 * dpi_scale,
                dpiY: 96.0 * dpi_scale,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: Default::default(),
            };
            let Ok(dc_rt) = res.factory.CreateDCRenderTarget(&props) else {
                return;
            };
            let rc = RECT {
                left: 0,
                top: 0,
                right: self.width,
                bottom: self.height,
            };
            if dc_rt.BindDC(target_hdc, &rc).is_err() {
                return;
            }
            let Ok(rt) = dc_rt.cast::<ID2D1RenderTarget>() else {
                return;
            };
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            f(&rt);
            let _ = rt.EndDraw(None, None);
        }
    }

    pub fn draw_with_d2d<F>(&self, res: &D2dResources, dpi_scale: f32, f: F)
    where
        F: FnOnce(&ID2D1RenderTarget),
    {
        unsafe {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0 * dpi_scale,
                dpiY: 96.0 * dpi_scale,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: Default::default(),
            };
            let dc_rt = match res.factory.CreateDCRenderTarget(&props) {
                Ok(r) => r,
                Err(e) => {
                    debug_log(&format!("CreateDCRenderTarget err: {e:?}"));
                    return;
                }
            };
            let rc = RECT {
                left: 0,
                top: 0,
                right: self.width,
                bottom: self.height,
            };
            if let Err(e) = dc_rt.BindDC(self.hdc, &rc) {
                debug_log(&format!("BindDC err: {e:?}"));
                return;
            }
            let Ok(rt) = dc_rt.cast::<ID2D1RenderTarget>() else {
                debug_log("cast ID2D1RenderTarget failed");
                return;
            };
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            f(&rt);
            if let Err(e) = rt.EndDraw(None, None) {
                debug_log(&format!("EndDraw err: {e:?}"));
            }
        }
    }

    pub fn present(&self, hwnd: HWND, x: i32, y: i32) {
        unsafe {
            let pt_dst = POINT { x, y };
            let size = SIZE {
                cx: self.width,
                cy: self.height,
            };
            let pt_src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let res = UpdateLayeredWindow(
                hwnd,
                None,
                Some(&pt_dst),
                Some(&size),
                self.hdc,
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            if let Err(e) = res {
                debug_log(&format!("UpdateLayeredWindow err: {e:?} dst=({x},{y}) size=({}x{})", self.width, self.height));
            }
        }
    }
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.hbmp);
            let _ = DeleteDC(self.hdc);
        }
    }
}

pub fn draw_text(
    rt: &ID2D1RenderTarget,
    format: &IDWriteTextFormat,
    text: &str,
    rect: D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
    align: u8, // 0=left, 1=center, 2=right
) {
    unsafe {
        let _ = match align {
            1 => format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER),
            2 => format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING),
            _ => format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING),
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        rt.DrawText(
            &wide,
            format,
            &rect,
            brush,
            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

pub fn fill_rounded(
    rt: &ID2D1RenderTarget,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    radius: f32,
    brush: &ID2D1SolidColorBrush,
) {
    unsafe {
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left,
                top,
                right,
                bottom,
            },
            radiusX: radius,
            radiusY: radius,
        };
        rt.FillRoundedRectangle(&rr, brush);
    }
}

pub fn stroke_rounded(
    rt: &ID2D1RenderTarget,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    radius: f32,
    stroke_width: f32,
    brush: &ID2D1SolidColorBrush,
) {
    unsafe {
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left,
                top,
                right,
                bottom,
            },
            radiusX: radius,
            radiusY: radius,
        };
        rt.DrawRoundedRectangle(&rr, brush, stroke_width, None);
    }
}

pub fn draw_category_icon(
    rt: &ID2D1RenderTarget,
    cat: DeviceCategory,
    x: f32,
    y: f32,
    size: f32,
    brush: &ID2D1SolidColorBrush,
) {
    unsafe {
        let s = size / 16.0;
        let stroke = 1.35 * s;
        match cat {
            DeviceCategory::Mouse => {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x + 4.0 * s,
                        top: y + 1.5 * s,
                        right: x + 12.0 * s,
                        bottom: y + 14.5 * s,
                    },
                    radiusX: 4.0 * s,
                    radiusY: 4.0 * s,
                };
                rt.DrawRoundedRectangle(&rr, brush, stroke, None);
                rt.DrawLine(
                    D2D_POINT_2F {
                        x: x + 8.0 * s,
                        y: y + 4.2 * s,
                    },
                    D2D_POINT_2F {
                        x: x + 8.0 * s,
                        y: y + 6.8 * s,
                    },
                    brush,
                    stroke,
                    None,
                );
            }
            DeviceCategory::Headset => {
                // 精致弧形头梁 + 线条耳罩
                if let Ok(factory) = rt.GetFactory() {
                    if let Ok(path) = factory.CreatePathGeometry() {
                        if let Ok(sink) = path.Open() {
                            sink.BeginFigure(
                                D2D_POINT_2F { x: x + 2.5 * s, y: y + 9.5 * s },
                                D2D1_FIGURE_BEGIN_HOLLOW,
                            );
                            sink.AddArc(&D2D1_ARC_SEGMENT {
                                point: D2D_POINT_2F { x: x + 13.5 * s, y: y + 9.5 * s },
                                size: D2D_SIZE_F { width: 5.5 * s, height: 6.2 * s },
                                rotationAngle: 0.0,
                                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                                arcSize: D2D1_ARC_SIZE_SMALL,
                            });
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                            let _ = sink.Close();
                            rt.DrawGeometry(&path, brush, stroke, None);
                        }
                    }
                }
                let ear_l = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x + 2.0 * s,
                        top: y + 8.5 * s,
                        right: x + 4.8 * s,
                        bottom: y + 13.8 * s,
                    },
                    radiusX: 1.4 * s,
                    radiusY: 1.4 * s,
                };
                let ear_r = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x + 11.2 * s,
                        top: y + 8.5 * s,
                        right: x + 14.0 * s,
                        bottom: y + 13.8 * s,
                    },
                    radiusX: 1.4 * s,
                    radiusY: 1.4 * s,
                };
                rt.DrawRoundedRectangle(&ear_l, brush, stroke, None);
                rt.DrawRoundedRectangle(&ear_r, brush, stroke, None);
            }
            DeviceCategory::Gamepad => {
                let body = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x + 1.5 * s,
                        top: y + 4.2 * s,
                        right: x + 14.5 * s,
                        bottom: y + 12.2 * s,
                    },
                    radiusX: 3.6 * s,
                    radiusY: 3.6 * s,
                };
                rt.DrawRoundedRectangle(&body, brush, stroke, None);
                // 十字键
                rt.DrawLine(
                    D2D_POINT_2F { x: x + 4.2 * s, y: y + 8.2 * s },
                    D2D_POINT_2F { x: x + 6.8 * s, y: y + 8.2 * s },
                    brush,
                    1.2 * s,
                    None,
                );
                rt.DrawLine(
                    D2D_POINT_2F { x: x + 5.5 * s, y: y + 6.9 * s },
                    D2D_POINT_2F { x: x + 5.5 * s, y: y + 9.5 * s },
                    brush,
                    1.2 * s,
                    None,
                );
                // 右侧按键点
                let dot1 = D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: x + 10.6 * s, y: y + 7.4 * s },
                    radiusX: 0.9 * s,
                    radiusY: 0.9 * s,
                };
                let dot2 = D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: x + 11.8 * s, y: y + 9.0 * s },
                    radiusX: 0.9 * s,
                    radiusY: 0.9 * s,
                };
                rt.FillEllipse(&dot1, brush);
                rt.FillEllipse(&dot2, brush);
            }
            DeviceCategory::Keyboard => {
                let kb = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x + 1.5 * s,
                        top: y + 4.0 * s,
                        right: x + 14.5 * s,
                        bottom: y + 12.0 * s,
                    },
                    radiusX: 1.8 * s,
                    radiusY: 1.8 * s,
                };
                rt.DrawRoundedRectangle(&kb, brush, stroke, None);
                rt.DrawLine(
                    D2D_POINT_2F { x: x + 4.0 * s, y: y + 7.0 * s },
                    D2D_POINT_2F { x: x + 12.0 * s, y: y + 7.0 * s },
                    brush,
                    1.1 * s,
                    None,
                );
                rt.DrawLine(
                    D2D_POINT_2F { x: x + 5.0 * s, y: y + 9.6 * s },
                    D2D_POINT_2F { x: x + 11.0 * s, y: y + 9.6 * s },
                    brush,
                    1.1 * s,
                    None,
                );
            }
        }
    }
}

pub fn draw_chevron_up(
    rt: &ID2D1RenderTarget,
    cx: f32,
    cy: f32,
    brush: &ID2D1SolidColorBrush,
) {
    unsafe {
        rt.DrawLine(
            D2D_POINT_2F { x: cx - 4.0, y: cy + 2.0 },
            D2D_POINT_2F { x: cx, y: cy - 2.0 },
            brush,
            1.4,
            None,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: cx, y: cy - 2.0 },
            D2D_POINT_2F { x: cx + 4.0, y: cy + 2.0 },
            brush,
            1.4,
            None,
        );
    }
}

pub fn draw_gear_icon(
    rt: &ID2D1RenderTarget,
    cx: f32,
    cy: f32,
    brush: &ID2D1SolidColorBrush,
) {
    unsafe {
        let inner = D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: cx, y: cy },
            radiusX: 1.9,
            radiusY: 1.9,
        };
        let outer = D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: cx, y: cy },
            radiusX: 4.2,
            radiusY: 4.2,
        };
        rt.DrawEllipse(&inner, brush, 1.2, None);
        rt.DrawEllipse(&outer, brush, 1.2, None);
        for i in 0..8 {
            let ang = (i as f32) * std::f32::consts::FRAC_PI_4;
            let cos = ang.cos();
            let sin = ang.sin();
            rt.DrawLine(
                D2D_POINT_2F {
                    x: cx + 4.3 * cos,
                    y: cy + 4.3 * sin,
                },
                D2D_POINT_2F {
                    x: cx + 6.0 * cos,
                    y: cy + 6.0 * sin,
                },
                brush,
                1.5,
                None,
            );
        }
    }
}

pub fn draw_back_icon(
    rt: &ID2D1RenderTarget,
    cx: f32,
    cy: f32,
    brush: &ID2D1SolidColorBrush,
) {
    unsafe {
        rt.DrawLine(
            D2D_POINT_2F { x: cx - 4.5, y: cy },
            D2D_POINT_2F { x: cx + 4.5, y: cy },
            brush,
            1.35,
            None,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: cx - 4.5, y: cy },
            D2D_POINT_2F { x: cx - 1.0, y: cy - 3.5 },
            brush,
            1.35,
            None,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: cx - 4.5, y: cy },
            D2D_POINT_2F { x: cx - 1.0, y: cy + 3.5 },
            brush,
            1.35,
            None,
        );
    }
}

#[allow(dead_code)]
pub fn draw_refresh_icon(
    rt: &ID2D1RenderTarget,
    cx: f32,
    cy: f32,
    r: f32,
    angle_deg: f32,
    brush: &ID2D1SolidColorBrush,
) {
    unsafe {
        let rad_offset = angle_deg.to_radians();
        // 顺时针画 270° 圆弧：从 -135° (左上) 到 +135° (左下)？
        // 标准顺时针刷新图标：从 45° (右下) 顺时针画 275° 到 -40° (右上)，箭头在 -40° 顺时针切线方向
        let a_start = 0.65_f32 + rad_offset; // ~37° (右下)
        let a_end = -0.65_f32 + rad_offset;  // ~-37° (右上，顺时针跨过 285°)
        let sx = cx + r * a_start.cos();
        let sy = cy + r * a_start.sin();
        let ex = cx + r * a_end.cos();
        let ey = cy + r * a_end.sin();

        if let Ok(factory) = rt.GetFactory() {
            if let Ok(path) = factory.CreatePathGeometry() {
                if let Ok(sink) = path.Open() {
                    sink.BeginFigure(D2D_POINT_2F { x: sx, y: sy }, D2D1_FIGURE_BEGIN_HOLLOW);
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: D2D_POINT_2F { x: ex, y: ey },
                        size: D2D_SIZE_F { width: r, height: r },
                        rotationAngle: 0.0,
                        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                        arcSize: windows::Win32::Graphics::Direct2D::D2D1_ARC_SIZE_LARGE,
                    });
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    let _ = sink.Close();
                    rt.DrawGeometry(&path, brush, 1.2, None);
                }
            }
        }

        // 在终点 (ex, ey) 按顺时针切线方向画 V 形箭头
        // 顺时针切线方向角 = a_end + PI/2
        let tangent = a_end + std::f32::consts::FRAC_PI_2;
        let wing1 = tangent + std::f32::consts::PI - 0.65;
        let wing2 = tangent + std::f32::consts::PI + 0.65;
        let arm = 2.6_f32;
        rt.DrawLine(
            D2D_POINT_2F { x: ex, y: ey },
            D2D_POINT_2F {
                x: ex + arm * wing1.cos(),
                y: ey + arm * wing1.sin(),
            },
            brush,
            1.2,
            None,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: ex, y: ey },
            D2D_POINT_2F {
                x: ex + arm * wing2.cos(),
                y: ey + arm * wing2.sin(),
            },
            brush,
            1.2,
            None,
        );
    }
}

pub fn draw_connection_icon(
    rt: &ID2D1RenderTarget,
    conn: &str,
    x: f32,
    y: f32,
    brush: &ID2D1SolidColorBrush,
) {
    unsafe {
        if conn.contains("蓝牙") {
            // 蓝牙经典几何折线 (10x12)
            let cx = x + 5.0;
            rt.DrawLine(D2D_POINT_2F { x: cx, y: y + 1.0 }, D2D_POINT_2F { x: cx, y: y + 11.0 }, brush, 1.1, None);
            rt.DrawLine(D2D_POINT_2F { x: cx, y: y + 1.0 }, D2D_POINT_2F { x: cx + 3.0, y: y + 3.5 }, brush, 1.1, None);
            rt.DrawLine(D2D_POINT_2F { x: cx + 3.0, y: y + 3.5 }, D2D_POINT_2F { x: cx - 2.5, y: y + 8.0 }, brush, 1.1, None);
            rt.DrawLine(D2D_POINT_2F { x: cx, y: y + 11.0 }, D2D_POINT_2F { x: cx + 3.0, y: y + 8.5 }, brush, 1.1, None);
            rt.DrawLine(D2D_POINT_2F { x: cx + 3.0, y: y + 8.5 }, D2D_POINT_2F { x: cx - 2.5, y: y + 4.0 }, brush, 1.1, None);
        } else if conn.contains("有线") {
            // USB 有线小插头
            let body = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: x + 2.5, top: y + 4.0, right: x + 7.5, bottom: y + 9.0 },
                radiusX: 1.0,
                radiusY: 1.0,
            };
            rt.DrawRoundedRectangle(&body, brush, 1.1, None);
            rt.DrawLine(D2D_POINT_2F { x: x + 4.0, y: y + 1.5 }, D2D_POINT_2F { x: x + 4.0, y: y + 4.0 }, brush, 1.1, None);
            rt.DrawLine(D2D_POINT_2F { x: x + 6.0, y: y + 1.5 }, D2D_POINT_2F { x: x + 6.0, y: y + 4.0 }, brush, 1.1, None);
            rt.DrawLine(D2D_POINT_2F { x: x + 5.0, y: y + 9.0 }, D2D_POINT_2F { x: x + 5.0, y: y + 11.5 }, brush, 1.1, None);
        } else {
            // 2.4G 无线信号波纹 (两条弧线 + 中心点)
            let cx = x + 5.0;
            let cy = y + 9.5;
            let dot = D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: 1.0,
                radiusY: 1.0,
            };
            rt.FillEllipse(&dot, brush);
            if let Ok(factory) = rt.GetFactory() {
                for r in [3.2_f32, 5.8_f32] {
                    if let Ok(path) = factory.CreatePathGeometry() {
                        if let Ok(sink) = path.Open() {
                            let dx = r * 0.72;
                            let dy = r * 0.69;
                            sink.BeginFigure(
                                D2D_POINT_2F { x: cx - dx, y: cy - dy },
                                D2D1_FIGURE_BEGIN_HOLLOW,
                            );
                            sink.AddArc(&D2D1_ARC_SEGMENT {
                                point: D2D_POINT_2F { x: cx + dx, y: cy - dy },
                                size: D2D_SIZE_F { width: r, height: r },
                                rotationAngle: 0.0,
                                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                                arcSize: D2D1_ARC_SIZE_SMALL,
                            });
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                            let _ = sink.Close();
                            rt.DrawGeometry(&path, brush, 1.1, None);
                        }
                    }
                }
            }
        }
    }
}

pub fn get_window_dpi_scale(hwnd: HWND) -> f32 {
    unsafe {
        let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd);
        if dpi == 0 {
            1.0
        } else {
            dpi as f32 / 96.0
        }
    }
}

pub fn get_monitor_dpi_scale(mon: HMONITOR) -> f32 {
    unsafe {
        let mut dpi_x: u32 = 0;
        let mut dpi_y: u32 = 0;
        if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok() && dpi_x > 0 {
            dpi_x as f32 / 96.0
        } else {
            1.0
        }
    }
}

pub fn enable_win11_acrylic_round(hwnd: HWND, dark: bool) {
    use windows::Win32::Graphics::Dwm::{
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    };
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::Win32::UI::Controls::MARGINS;

    #[repr(C)]
    struct AccentPolicy {
        accent_state: u32,
        accent_flags: u32,
        gradient_color: u32, // ABGR
        animation_id: u32,
    }
    #[repr(C)]
    struct WindowCompositionAttribData {
        attrib: u32,
        pv_data: *mut c_void,
        cb_data: usize,
    }

    unsafe {
        let dark_val: i32 = if dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const _ as *const c_void,
            std::mem::size_of_val(&dark_val) as u32,
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const c_void,
            std::mem::size_of_val(&corner) as u32,
        );
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

        // 使用 WCA_ACCENT_POLICY (19) + ACCENT_ENABLE_ACRYLICBLURBEHIND (4) 实现高通透毛玻璃
        let user32_name: Vec<u16> = "user32.dll\0".encode_utf16().collect();
        if let Ok(hmod) = GetModuleHandleW(PCWSTR(user32_name.as_ptr())) {
            if let Some(proc_addr) = GetProcAddress(hmod, windows::core::s!("SetWindowCompositionAttribute")) {
                type SetWcaFn = unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32;
                let set_wca: SetWcaFn = std::mem::transmute(proc_addr);
                // ABGR: 深蓝灰 #181E26 + ~52% 不透明度 (0x85)
                let grad = if dark { 0x85_261E18u32 } else { 0x99_FAF6F2u32 };
                let mut policy = AccentPolicy {
                    accent_state: 4, // ACCENT_ENABLE_ACRYLICBLURBEHIND
                    accent_flags: 2,
                    gradient_color: grad,
                    animation_id: 0,
                };
                let mut data = WindowCompositionAttribData {
                    attrib: 19, // WCA_ACCENT_POLICY
                    pv_data: &mut policy as *mut _ as *mut c_void,
                    cb_data: std::mem::size_of::<AccentPolicy>(),
                };
                let _ = set_wca(hwnd, &mut data);
            }
        }
    }
}

pub fn measure_text_width(
    d2d: &D2dResources,
    format: &IDWriteTextFormat,
    text: &str,
    max_width: f32,
) -> f32 {
    unsafe {
        let wide: Vec<u16> = text.encode_utf16().collect();
        if let Ok(layout) = d2d.dwrite.CreateTextLayout(&wide, format, max_width, 32.0) {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_ok() {
                return metrics.widthIncludingTrailingWhitespace;
            }
        }
        (text.chars().count() as f32) * 8.0
    }
}

pub fn paint_d2d_to_hwnd<F>(hwnd: HWND, d2d: &D2dResources, f: F)
where
    F: FnOnce(&ID2D1RenderTarget, f32, f32),
{
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let scale = get_window_dpi_scale(hwnd);
        let w_dip = (rc.right - rc.left) as f32 / scale;
        let h_dip = (rc.bottom - rc.top) as f32 / scale;

        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0 * scale,
            dpiY: 96.0 * scale,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: Default::default(),
        };

        if let Ok(dc_rt) = d2d.factory.CreateDCRenderTarget(&props) {
            if dc_rt.BindDC(hdc, &rc).is_ok() {
                if let Ok(rt) = dc_rt.cast::<ID2D1RenderTarget>() {
                    rt.BeginDraw();
                    rt.Clear(Some(&D2D1_COLOR_F {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.0,
                    }));
                    f(&rt, w_dip, h_dip);
                    let _ = rt.EndDraw(None, None);
                }
            }
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(a: D2D1_COLOR_F, b: D2D1_COLOR_F) -> bool {
        (a.r - b.r).abs() < 1e-4
            && (a.g - b.g).abs() < 1e-4
            && (a.b - b.b).abs() < 1e-4
            && (a.a - b.a).abs() < 1e-4
    }

    #[test]
    fn offline_devices_always_use_neutral_dark_grey() {
        for pct in [None, Some(5), Some(50), Some(100)] {
            for charging in [false, true] {
                for use_accent in [false, true] {
                    assert!(approx_eq(
                        battery_accent_color(pct, charging, false, false, use_accent),
                        rgba(58, 58, 58, 0.88)
                    ));
                    assert!(approx_eq(
                        battery_accent_color(pct, charging, false, true, use_accent),
                        rgba(110, 110, 110, 0.90)
                    ));
                }
            }
        }
    }

    #[test]
    fn app_accent_color_switches_between_system_accent_and_logo_royal_blue() {
        let light_blue = app_accent_color(false, false);
        let dark_blue = app_accent_color(true, false);
        assert!(approx_eq(light_blue, rgba(0, 88, 250, 1.0)));
        assert!(approx_eq(dark_blue, rgba(30, 112, 255, 1.0)));
        assert!(approx_eq(accent_foreground_color(light_blue), rgba(255, 255, 255, 0.96)));
        assert!(approx_eq(accent_foreground_color(dark_blue), rgba(255, 255, 255, 0.96)));

        assert!(approx_eq(app_accent_color(false, true), get_system_accent_color(false)));
        assert!(approx_eq(app_accent_color(true, true), get_system_accent_color(true)));
    }

    #[test]
    fn online_battery_colors_distinguish_healthy_low_and_critical() {
        // 充足电量 (>30%，关闭系统主题色) -> Logo 皇家蓝
        for (pct, charging) in [(31, false), (70, false), (100, false), (55, true), (100, true)] {
            assert!(approx_eq(
                battery_accent_color(Some(pct), charging, true, false, false),
                app_accent_color(false, false)
            ));
            assert!(approx_eq(
                battery_accent_color(Some(pct), charging, true, true, false),
                app_accent_color(true, false)
            ));
        }

        // 充足电量 (>30%，开启系统主题色) -> 跟随 Windows 系统主题色
        for (pct, charging) in [(31, false), (70, false), (100, true)] {
            assert!(approx_eq(
                battery_accent_color(Some(pct), charging, true, false, true),
                get_system_accent_color(false)
            ));
            assert!(approx_eq(
                battery_accent_color(Some(pct), charging, true, true, true),
                get_system_accent_color(true)
            ));
        }

        // 较低电量 (16..=30%) -> 琥珀黄
        for (pct, charging) in [(16, false), (30, false), (25, true)] {
            for use_accent in [false, true] {
                assert!(approx_eq(
                    battery_accent_color(Some(pct), charging, true, false, use_accent),
                    rgba(217, 119, 6, 1.0)
                ));
                assert!(approx_eq(
                    battery_accent_color(Some(pct), charging, true, true, use_accent),
                    rgba(252, 225, 0, 1.0)
                ));
            }
        }

        // 极低电量 (<=15%) -> 警示红
        for (pct, charging) in [(0, false), (15, false), (10, true)] {
            for use_accent in [false, true] {
                assert!(approx_eq(
                    battery_accent_color(Some(pct), charging, true, false, use_accent),
                    rgba(196, 43, 28, 1.0)
                ));
                assert!(approx_eq(
                    battery_accent_color(Some(pct), charging, true, true, use_accent),
                    rgba(255, 153, 164, 1.0)
                ));
            }
        }
    }

    #[test]
    fn resolve_taskbar_hidden_checks_autohide_and_tray_visibility() {
        assert!(!resolve_taskbar_hidden(false, true));
        assert!(resolve_taskbar_hidden(true, true));
        assert!(resolve_taskbar_hidden(false, false));
        assert!(resolve_taskbar_hidden(true, false));
    }
}
