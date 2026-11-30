use crate::config::{is_autostart_enabled, set_autostart_enabled, AppConfig, DeviceBattery};
use crate::ui::d2d::{
    battery_accent_color, draw_category_icon, draw_connection_icon, draw_refresh_icon, draw_text,
    enable_win11_acrylic_round, fill_rounded, get_window_dpi_scale, is_system_dark_taskbar, rgba,
    D2dResources,
};
use std::cell::RefCell;
use std::rc::Rc;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1RenderTarget, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    D2D1_RENDER_TARGET_USAGE_NONE,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, FindWindowW, GetCursorPos, GetWindowLongPtrW, GetWindowRect,
    IsWindowVisible, KillTimer, RegisterClassExW, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HWND_TOPMOST, SWP_NOACTIVATE,
    SW_HIDE, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_CREATE, WM_ERASEBKGND, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_REFRESH_ANIM: usize = 2001;

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn paint_d2d_to_hwnd<F>(hwnd: HWND, d2d: &D2dResources, f: F)
where
    F: FnOnce(&ID2D1RenderTarget, f32, f32),
{
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc = RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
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
                    // 全透明清屏，让 Win11 DWM 原生 Acrylic 磨砂背景直接透出！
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

// ======================= 全部外设列表浮窗 (Win11 原生 Acrylic) =======================

struct AllDevicesState {
    hwnd: HWND,
    d2d: Rc<D2dResources>,
    devices: Vec<DeviceBattery>,
    rect_screen: RECT,
    hover_refresh: bool,
    tracking_mouse: bool,
    anim_angle: f32,
    anim_ticks: u8,
    on_refresh: Rc<dyn Fn()>,
}

pub struct AllDevicesFlyout {
    pub hwnd: HWND,
    state: Rc<RefCell<AllDevicesState>>,
}

impl AllDevicesFlyout {
    pub fn new(d2d: Rc<D2dResources>, on_refresh: Rc<dyn Fn()>) -> windows::core::Result<Self> {
        unsafe {
            let hinstance = GetModuleHandleW(None)?;
            let class_name = to_wide("BatteryDockAllDevicesAcrylic");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(all_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let state = Rc::new(RefCell::new(AllDevicesState {
                hwnd: HWND::default(),
                d2d,
                devices: Vec::new(),
                rect_screen: RECT::default(),
                hover_refresh: false,
                tracking_mouse: false,
                anim_angle: 0.0,
                anim_ticks: 0,
                on_refresh,
            }));
            let ptr = Rc::into_raw(state.clone());
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                8,
                600,
                304,
                148,
                None,
                None,
                hinstance,
                Some(ptr as *const _),
            )?;
            state.borrow_mut().hwnd = hwnd;
            enable_win11_acrylic_round(hwnd, is_system_dark_taskbar());
            Ok(Self { hwnd, state })
        }
    }

    pub fn update_devices(&self, devices: &[DeviceBattery]) {
        self.state.borrow_mut().devices = devices.to_vec();
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() {
                let rc = self.state.borrow().rect_screen;
                let pseudo_dock = RECT {
                    left: rc.left,
                    top: rc.bottom + 8,
                    right: rc.right,
                    bottom: rc.bottom + 48,
                };
                self.layout_at(pseudo_dock);
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    pub fn toggle(&self, dock_rect: RECT) {
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            } else {
                enable_win11_acrylic_round(self.hwnd, is_system_dark_taskbar());
                self.layout_at(dock_rect);
                let _ = ShowWindow(self.hwnd, SW_SHOW);
                let _ = SetForegroundWindow(self.hwnd);
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    fn layout_at(&self, dock_rect: RECT) {
        let scale = get_window_dpi_scale(self.hwnd);
        let st = self.state.borrow();
        let w_dip = 304.0_f32;
        let row_h = 36.0_f32;
        let header_h = 34.0_f32;
        let rows = st.devices.len().max(1) as f32;
        let h_dip = header_h + rows * row_h + 6.0;

        let px_w = (w_dip * scale).ceil() as i32;
        let px_h = (h_dip * scale).ceil() as i32;
        let dst_x = dock_rect.left.max(8);
        let dst_y = (dock_rect.top - px_h - (8.0 * scale) as i32).max(8);
        drop(st);

        self.state.borrow_mut().rect_screen = RECT {
            left: dst_x,
            top: dst_y,
            right: dst_x + px_w,
            bottom: dst_y + px_h,
        };
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, dst_x, dst_y, px_w, px_h, SWP_NOACTIVATE);
        }
    }
}

unsafe extern "system" fn all_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return LRESULT(0);
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<AllDevicesState>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state_rc = &*ptr;
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let (d2d, devices, hover_ref, anim_angle, refreshing) = {
                let st = state_rc.borrow();
                (
                    st.d2d.clone(),
                    st.devices.clone(),
                    st.hover_refresh,
                    st.anim_angle,
                    st.anim_ticks > 0,
                )
            };
            let dark = is_system_dark_taskbar();
            paint_d2d_to_hwnd(hwnd, &d2d, |rt, w_dip, _h_dip| {
                let text_col = if dark {
                    rgba(243, 243, 243, 0.95)
                } else {
                    rgba(24, 24, 24, 0.95)
                };
                let sub_col = if dark {
                    rgba(255, 255, 255, 0.56)
                } else {
                    rgba(0, 0, 0, 0.56)
                };
                let hover_col = if dark {
                    rgba(255, 255, 255, 0.09)
                } else {
                    rgba(0, 0, 0, 0.06)
                };
                let track_col = if dark {
                    rgba(255, 255, 255, 0.14)
                } else {
                    rgba(0, 0, 0, 0.12)
                };

                let Ok(txt_b) = rt.CreateSolidColorBrush(&text_col, None) else { return; };
                let Ok(sub_b) = rt.CreateSolidColorBrush(&sub_col, None) else { return; };
                let Ok(hov_b) = rt.CreateSolidColorBrush(&hover_col, None) else { return; };
                let Ok(trk_b) = rt.CreateSolidColorBrush(&track_col, None) else { return; };

                // 顶部「N 个设备 ↻」按钮：支持悬浮高亮 + 点击旋转反馈
                let btn_right = if devices.len() >= 10 { 92.0 } else { 84.0 };
                if hover_ref || refreshing {
                    fill_rounded(rt, 8.0, 5.0, btn_right, 29.0, 4.0, &hov_b);
                }
                let ref_brush = if hover_ref || refreshing { &txt_b } else { &sub_b };
                let count_txt = format!("{} 个设备", devices.len());
                draw_text(
                    rt,
                    &d2d.text_12,
                    &count_txt,
                    D2D_RECT_F { left: 14.0, top: 6.0, right: 64.0, bottom: 28.0 },
                    ref_brush,
                    0,
                );
                let icon_cx = if devices.len() >= 10 { 76.0 } else { 68.0 };
                draw_refresh_icon(rt, icon_cx, 17.5, 4.0, anim_angle, ref_brush);

                if devices.is_empty() {
                    draw_text(
                        rt,
                        &d2d.text_12,
                        "未检测到无线外设",
                        D2D_RECT_F { left: 14.0, top: 36.0, right: w_dip - 14.0, bottom: 66.0 },
                        &sub_b,
                        1,
                    );
                    return;
                }

                let mut y = 34.0_f32;
                for dev in &devices {
                    let is_active = dev.online || dev.percentage.is_some();
                    let icon_b = if is_active { &txt_b } else { &sub_b };

                    draw_category_icon(rt, dev.category, 14.0, y + 10.0, 16.0, icon_b);
                    draw_text(
                        rt,
                        &d2d.text_12,
                        &dev.name,
                        D2D_RECT_F { left: 38.0, top: y + 4.0, right: 174.0, bottom: y + 32.0 },
                        icon_b,
                        0,
                    );
                    draw_connection_icon(rt, &dev.connection, 178.0, y + 12.0, &sub_b);

                    let bar_l = 198.0_f32;
                    let bar_r = 248.0_f32;
                    fill_rounded(rt, bar_l, y + 16.75, bar_r, y + 19.25, 1.25, &trk_b);
                    if let Some(pct) = dev.percentage {
                        let fw = ((bar_r - bar_l) * (pct as f32 / 100.0)).max(2.5);
                        let col = battery_accent_color(Some(pct), dev.charging, dev.online, dark);
                        if let Ok(ab) = rt.CreateSolidColorBrush(&col, None) {
                            fill_rounded(rt, bar_l, y + 16.75, bar_l + fw, y + 19.25, 1.25, &ab);
                        }
                    }

                    let pct_txt = match dev.percentage {
                        Some(p) => if dev.charging { format!("⚡{p}%") } else { format!("{p}%") },
                        None => "--%".to_string(),
                    };
                    draw_text(
                        rt,
                        &d2d.text_12_bold,
                        &pct_txt,
                        D2D_RECT_F { left: 252.0, top: y + 4.0, right: w_dip - 14.0, bottom: y + 32.0 },
                        icon_b,
                        2,
                    );
                    y += 36.0;
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let scale = get_window_dpi_scale(hwnd);
            let lx = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
            let changed = {
                let mut st = state_rc.borrow_mut();
                if !st.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                    st.tracking_mouse = true;
                }
                let btn_right = if st.devices.len() >= 10 { 92.0 } else { 84.0 };
                let over = (8.0..=btn_right).contains(&lx) && (5.0..=29.0).contains(&ly);
                if over != st.hover_refresh {
                    st.hover_refresh = over;
                    true
                } else {
                    false
                }
            };
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let changed = {
                let mut st = state_rc.borrow_mut();
                st.tracking_mouse = false;
                if st.hover_refresh {
                    st.hover_refresh = false;
                    true
                } else {
                    false
                }
            };
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_REFRESH_ANIM {
                let stop = {
                    let mut st = state_rc.borrow_mut();
                    if st.anim_ticks > 0 {
                        st.anim_ticks -= 1;
                        st.anim_angle = (st.anim_angle + 45.0) % 360.0;
                        st.anim_ticks == 0
                    } else {
                        true
                    }
                };
                if stop {
                    let _ = KillTimer(hwnd, TIMER_REFRESH_ANIM);
                    state_rc.borrow_mut().anim_angle = 0.0;
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let scale = get_window_dpi_scale(hwnd);
            let lx = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
            let btn_right = {
                let st = state_rc.borrow();
                if st.devices.len() >= 10 { 92.0 } else { 84.0 }
            };
            if (6.0..=btn_right + 8.0).contains(&lx) && (2.0..=32.0).contains(&ly) {
                let cb = {
                    let mut st = state_rc.borrow_mut();
                    st.anim_ticks = 8; // 8 帧 * 45° = 旋转整整 360° 反馈！
                    st.anim_angle = 45.0;
                    st.on_refresh.clone()
                };
                let _ = SetTimer(hwnd, TIMER_REFRESH_ANIM, 45, None);
                let _ = InvalidateRect(hwnd, None, false);
                cb();
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ======================= 右键托盘弹出的 Win11 原生 Acrylic 设置浮窗 =======================

const INTERVAL_OPTIONS: &[(u64, &str)] = &[
    (15, "15s"),
    (30, "30s"),
    (60, "1m"),
    (120, "2m"),
    (300, "5m"),
];

struct SettingsState {
    hwnd: HWND,
    d2d: Rc<D2dResources>,
    config: Rc<RefCell<AppConfig>>,
    rect_screen: RECT,
    on_config_changed: Rc<dyn Fn()>,
    on_refresh: Rc<dyn Fn()>,
    on_quit: Rc<dyn Fn()>,
}

pub struct SettingsFlyout {
    pub hwnd: HWND,
    state: Rc<RefCell<SettingsState>>,
}

impl SettingsFlyout {
    pub fn new(
        d2d: Rc<D2dResources>,
        config: Rc<RefCell<AppConfig>>,
        on_config_changed: Rc<dyn Fn()>,
        on_refresh: Rc<dyn Fn()>,
        on_quit: Rc<dyn Fn()>,
    ) -> windows::core::Result<Self> {
        unsafe {
            let hinstance = GetModuleHandleW(None)?;
            let class_name = to_wide("BatteryDockSettingsAcrylic");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(settings_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let state = Rc::new(RefCell::new(SettingsState {
                hwnd: HWND::default(),
                d2d,
                config,
                rect_screen: RECT::default(),
                on_config_changed,
                on_refresh,
                on_quit,
            }));
            let ptr = Rc::into_raw(state.clone());
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                1500,
                700,
                268,
                228,
                None,
                None,
                hinstance,
                Some(ptr as *const _),
            )?;
            state.borrow_mut().hwnd = hwnd;
            enable_win11_acrylic_round(hwnd, is_system_dark_taskbar());
            Ok(Self { hwnd, state })
        }
    }

    pub fn show_near_cursor(&self) {
        unsafe {
            enable_win11_acrylic_round(self.hwnd, is_system_dark_taskbar());
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let scale = get_window_dpi_scale(self.hwnd);
            let w_dip = 268.0_f32;
            let h_dip = 228.0_f32;
            let px_w = (w_dip * scale).ceil() as i32;
            let px_h = (h_dip * scale).ceil() as i32;

            let taskbar_name = to_wide("Shell_TrayWnd");
            let mut tray_top = pt.y;
            let mut screen_right = 1920;
            if let Ok(tray) = FindWindowW(PCWSTR(taskbar_name.as_ptr()), PCWSTR::null()) {
                let mut trc = RECT::default();
                if GetWindowRect(tray, &mut trc).is_ok() {
                    tray_top = trc.top;
                    screen_right = trc.right;
                }
            }
            let dst_x = (pt.x - px_w / 2).clamp(8, screen_right - px_w - 8);
            let dst_y = (tray_top - px_h - (8.0 * scale) as i32).max(8);

            self.state.borrow_mut().rect_screen = RECT {
                left: dst_x,
                top: dst_y,
                right: dst_x + px_w,
                bottom: dst_y + px_h,
            };
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, dst_x, dst_y, px_w, px_h, SWP_NOACTIVATE);
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return LRESULT(0);
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<SettingsState>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state_rc = &*ptr;

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let d2d = state_rc.borrow().d2d.clone();
            let cfg = state_rc.borrow().config.borrow().clone();
            let autostart = is_autostart_enabled();
            let dark = is_system_dark_taskbar();
            paint_d2d_to_hwnd(hwnd, &d2d, |rt, w_dip, _h_dip| {
                let border = if dark { rgba(255, 255, 255, 0.08) } else { rgba(0, 0, 0, 0.08) };
                let txt = if dark { rgba(243, 243, 243, 0.95) } else { rgba(24, 24, 24, 0.95) };
                let sub = if dark { rgba(255, 255, 255, 0.65) } else { rgba(0, 0, 0, 0.65) };
                let pill = if dark { rgba(255, 255, 255, 0.09) } else { rgba(0, 0, 0, 0.07) };
                let accent = if dark { rgba(96, 205, 255, 1.0) } else { rgba(0, 103, 192, 1.0) };
                let accent_txt = if dark { rgba(0, 0, 0, 0.95) } else { rgba(255, 255, 255, 0.95) };
                let danger = rgba(255, 153, 164, 1.0);

                let Ok(bd_b) = rt.CreateSolidColorBrush(&border, None) else { return; };
                let Ok(txt_b) = rt.CreateSolidColorBrush(&txt, None) else { return; };
                let Ok(sub_b) = rt.CreateSolidColorBrush(&sub, None) else { return; };
                let Ok(pill_b) = rt.CreateSolidColorBrush(&pill, None) else { return; };
                let Ok(acc_b) = rt.CreateSolidColorBrush(&accent, None) else { return; };
                let Ok(atxt_b) = rt.CreateSolidColorBrush(&accent_txt, None) else { return; };
                let Ok(dng_b) = rt.CreateSolidColorBrush(&danger, None) else { return; };

                draw_text(rt, &d2d.text_13_bold, "外设电量 Dock 设置", D2D_RECT_F { left: 14.0, top: 8.0, right: w_dip - 14.0, bottom: 32.0 }, &txt_b, 0);
                fill_rounded(rt, 12.0, 36.0, w_dip - 12.0, 37.0, 0.5, &bd_b);

                draw_text(rt, &d2d.text_12, "电量检测频率", D2D_RECT_F { left: 14.0, top: 44.0, right: 160.0, bottom: 64.0 }, &sub_b, 0);
                let btn_w = 44.0_f32;
                let gap = 5.0_f32;
                let mut bx = 14.0_f32;
                for &(secs, label) in INTERVAL_OPTIONS {
                    let active = cfg.poll_interval_secs == secs;
                    fill_rounded(rt, bx, 68.0, bx + btn_w, 94.0, 4.0, if active { &acc_b } else { &pill_b });
                    draw_text(
                        rt,
                        if active { &d2d.text_12_bold } else { &d2d.text_12 },
                        label,
                        D2D_RECT_F { left: bx, top: 68.0, right: bx + btn_w, bottom: 94.0 },
                        if active { &atxt_b } else { &txt_b },
                        1,
                    );
                    bx += btn_w + gap;
                }

                let draw_toggle = |y: f32, label: &str, on: bool| {
                    draw_text(rt, &d2d.text_12, label, D2D_RECT_F { left: 14.0, top: y, right: 190.0, bottom: y + 26.0 }, &txt_b, 0);
                    let sw_l = w_dip - 48.0;
                    let sw_r = w_dip - 14.0;
                    fill_rounded(rt, sw_l, y + 4.0, sw_r, y + 22.0, 9.0, if on { &acc_b } else { &pill_b });
                    let kx = if on { sw_r - 15.0 } else { sw_l + 3.0 };
                    fill_rounded(rt, kx, y + 7.0, kx + 12.0, y + 19.0, 6.0, if on { &atxt_b } else { &sub_b });
                };

                draw_toggle(104.0, "同品类合并细线", cfg.merge_same_category);
                draw_toggle(132.0, "隐藏休眠/未连接设备", cfg.hide_sleeping);
                draw_toggle(160.0, "开机自动启动", autostart);

                fill_rounded(rt, 12.0, 190.0, w_dip - 12.0, 191.0, 0.5, &bd_b);
                draw_text(rt, &d2d.text_12, "立即刷新", D2D_RECT_F { left: 14.0, top: 194.0, right: 120.0, bottom: 222.0 }, &sub_b, 0);
                draw_text(rt, &d2d.text_12, "退出程序", D2D_RECT_F { left: 140.0, top: 194.0, right: w_dip - 14.0, bottom: 222.0 }, &dng_b, 2);
            });
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => LRESULT(0),
        WM_LBUTTONUP => {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let scale = get_window_dpi_scale(hwnd);
            let (rx, ry) = {
                let st = state_rc.borrow();
                (
                    (pt.x - st.rect_screen.left) as f32 / scale,
                    (pt.y - st.rect_screen.top) as f32 / scale,
                )
            };

            let mut need_redraw = false;
            if (66.0..=96.0).contains(&ry) {
                let mut bx = 14.0_f32;
                for &(secs, _) in INTERVAL_OPTIONS {
                    if rx >= bx && rx <= bx + 44.0 {
                        let st = state_rc.borrow();
                        st.config.borrow_mut().poll_interval_secs = secs;
                        st.config.borrow().save();
                        (st.on_config_changed)();
                        need_redraw = true;
                        break;
                    }
                    bx += 49.0;
                }
            } else if (104.0..=130.0).contains(&ry) {
                let st = state_rc.borrow();
                {
                    let mut c = st.config.borrow_mut();
                    c.merge_same_category = !c.merge_same_category;
                    c.save();
                }
                (st.on_config_changed)();
                need_redraw = true;
            } else if (132.0..=158.0).contains(&ry) {
                let st = state_rc.borrow();
                {
                    let mut c = st.config.borrow_mut();
                    c.hide_sleeping = !c.hide_sleeping;
                    c.save();
                }
                (st.on_config_changed)();
                need_redraw = true;
            } else if (160.0..=186.0).contains(&ry) {
                set_autostart_enabled(!is_autostart_enabled());
                need_redraw = true;
            } else if ry >= 192.0 {
                if rx < 130.0 {
                    let cb = state_rc.borrow().on_refresh.clone();
                    cb();
                    let _ = ShowWindow(hwnd, SW_HIDE);
                } else {
                    let cb = state_rc.borrow().on_quit.clone();
                    cb();
                }
            }

            if need_redraw {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
