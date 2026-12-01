use crate::config::{is_autostart_enabled, set_autostart_enabled, AppConfig, DeviceBattery};
use crate::ui::d2d::{
    accent_foreground_color, battery_accent_color, draw_back_icon, draw_category_icon,
    draw_connection_icon, draw_gear_icon, draw_text, enable_win11_acrylic_round, fill_rounded,
    get_system_accent_color, get_window_dpi_scale, is_system_dark_taskbar, rgba, D2dResources,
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

const FLYOUT_W_DIP: f32 = 316.0;
const HEADER_H_DIP: f32 = 38.0;
const ROW_H_DIP: f32 = 36.0;
const FOOTER_H_DIP: f32 = 30.0;

struct FlyoutLayout {
    w_dip: f32,
    online_count: usize,
    btn_right: f32,
    text_right: f32,
    online_y: f32,
    divider_y: Option<f32>,
    offline_y: f32,
    footer_rect: Option<D2D_RECT_F>,
    total_h: f32,
}

impl FlyoutLayout {
    fn compute(online_count: usize, offline_count: usize, show_offline: bool, refreshing: bool) -> Self {
        let base_right = if online_count >= 10 { 76.0_f32 } else { 68.0_f32 };
        let btn_right = if refreshing { base_right + 16.0 } else { base_right };
        let text_right = btn_right + 12.0;

        let online_y = HEADER_H_DIP;
        let mut y = online_y;
        let mut divider_y = None;
        let mut offline_y = y;
        let mut footer_rect = None;

        if online_count == 0 && offline_count == 0 {
            y += ROW_H_DIP;
        } else {
            if online_count > 0 {
                y += (online_count as f32) * ROW_H_DIP;
            } else if !show_offline {
                y += 32.0;
            }

            if show_offline && offline_count > 0 {
                if online_count > 0 {
                    divider_y = Some(y + 4.0);
                    y += 8.0;
                }
                offline_y = y;
                y += (offline_count as f32) * ROW_H_DIP;
            }

            if offline_count > 0 {
                let fy = y;
                footer_rect = Some(D2D_RECT_F {
                    left: (FLYOUT_W_DIP - 140.0) / 2.0,
                    top: fy + 3.0,
                    right: (FLYOUT_W_DIP + 140.0) / 2.0,
                    bottom: fy + 27.0,
                });
                y += FOOTER_H_DIP;
            }
        }

        Self {
            w_dip: FLYOUT_W_DIP,
            online_count,
            btn_right,
            text_right,
            online_y,
            divider_y,
            offline_y,
            footer_rect,
            total_h: y + 6.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FlyoutPage {
    Devices,
    Settings,
}

struct AllDevicesState {
    hwnd: HWND,
    d2d: Rc<D2dResources>,
    config: Rc<RefCell<AppConfig>>,
    devices: Vec<DeviceBattery>,
    rect_screen: RECT,
    anchor_dock_rect: RECT,
    page: FlyoutPage,
    show_offline: bool,
    hover_refresh: bool,
    hover_settings: bool,
    hover_back: bool,
    hover_offline_toggle: bool,
    tracking_mouse: bool,
    anim_step: u8,
    refreshing: bool,
    refresh_done: bool,
    min_anim_ticks: u8,
    max_anim_ticks: u8,
    on_config_changed: Rc<dyn Fn()>,
    on_refresh: Rc<dyn Fn()>,
}

pub struct AllDevicesFlyout {
    pub hwnd: HWND,
    state: Rc<RefCell<AllDevicesState>>,
}

fn layout_at_hwnd(hwnd: HWND, state_rc: &RefCell<AllDevicesState>, dock_rect: RECT) {
    let scale = get_window_dpi_scale(hwnd);
    let (w_dip, h_dip) = {
        let st = state_rc.borrow();
        match st.page {
            FlyoutPage::Settings => (FLYOUT_W_DIP, 206.0_f32),
            FlyoutPage::Devices => {
                let online_count = st.devices.iter().filter(|d| d.online).count();
                let offline_count = st.devices.len() - online_count;
                let layout =
                    FlyoutLayout::compute(online_count, offline_count, st.show_offline, st.refreshing);
                (layout.w_dip, layout.total_h)
            }
        }
    };

    let px_w = (w_dip * scale).ceil() as i32;
    let px_h = (h_dip * scale).ceil() as i32;
    let dst_x = dock_rect.left.max(8);
    let dst_y = (dock_rect.top - px_h - (8.0 * scale) as i32).max(8);

    state_rc.borrow_mut().rect_screen = RECT {
        left: dst_x,
        top: dst_y,
        right: dst_x + px_w,
        bottom: dst_y + px_h,
    };
    unsafe {
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, dst_x, dst_y, px_w, px_h, SWP_NOACTIVATE);
    }
}

fn start_refresh_hwnd(hwnd: HWND, state_rc: &RefCell<AllDevicesState>) {
    let cb = {
        let mut st = state_rc.borrow_mut();
        st.refreshing = true;
        st.refresh_done = false;
        st.anim_step = 1;
        st.min_anim_ticks = 3;
        st.max_anim_ticks = 12;
        st.on_refresh.clone()
    };
    unsafe {
        let _ = SetTimer(hwnd, TIMER_REFRESH_ANIM, 240, None);
        let _ = InvalidateRect(hwnd, None, false);
    }
    cb();
}

fn hide_all_flyout_hwnd(hwnd: HWND, state_rc: &RefCell<AllDevicesState>) {
    unsafe {
        let _ = KillTimer(hwnd, TIMER_REFRESH_ANIM);
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    let mut st = state_rc.borrow_mut();
    st.refreshing = false;
    st.refresh_done = false;
    st.min_anim_ticks = 0;
    st.max_anim_ticks = 0;
    st.anim_step = 0;
    st.page = FlyoutPage::Devices;
    st.show_offline = false;
    st.hover_refresh = false;
    st.hover_settings = false;
    st.hover_back = false;
    st.hover_offline_toggle = false;
}

impl AllDevicesFlyout {
    pub fn new(
        d2d: Rc<D2dResources>,
        config: Rc<RefCell<AppConfig>>,
        on_config_changed: Rc<dyn Fn()>,
        on_refresh: Rc<dyn Fn()>,
    ) -> windows::core::Result<Self> {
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
                config,
                devices: Vec::new(),
                rect_screen: RECT::default(),
                anchor_dock_rect: RECT::default(),
                page: FlyoutPage::Devices,
                show_offline: false,
                hover_refresh: false,
                hover_settings: false,
                hover_back: false,
                hover_offline_toggle: false,
                tracking_mouse: false,
                anim_step: 0,
                refreshing: false,
                refresh_done: false,
                min_anim_ticks: 0,
                max_anim_ticks: 0,
                on_config_changed,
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
                316,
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
        let (changed, visible, anchor) = {
            let mut st = self.state.borrow_mut();
            let changed = st.devices != devices;
            if changed {
                st.devices = devices.to_vec();
            }
            if st.refreshing {
                st.refresh_done = true;
            }
            let visible = unsafe { IsWindowVisible(self.hwnd).as_bool() };
            (changed && st.page == FlyoutPage::Devices, visible, st.anchor_dock_rect)
        };
        if changed && visible {
            layout_at_hwnd(self.hwnd, &self.state, anchor);
            unsafe {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    pub fn show(&self, dock_rect: RECT) {
        unsafe {
            enable_win11_acrylic_round(self.hwnd, is_system_dark_taskbar());
            {
                let mut st = self.state.borrow_mut();
                st.page = FlyoutPage::Devices;
                st.show_offline = false;
                st.hover_refresh = false;
                st.hover_settings = false;
                st.hover_back = false;
                st.hover_offline_toggle = false;
                st.anchor_dock_rect = dock_rect;
            }
            layout_at_hwnd(self.hwnd, &self.state, dock_rect);
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            start_refresh_hwnd(self.hwnd, &self.state);
        }
    }

    pub fn toggle(&self, dock_rect: RECT) {
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() {
                hide_all_flyout_hwnd(self.hwnd, &self.state);
            } else {
                self.show(dock_rect);
            }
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
            let (
                d2d,
                cfg,
                devices,
                page,
                show_offline,
                hover_ref,
                hover_set,
                hover_back,
                hover_off_toggle,
                anim_step,
                refreshing,
            ) = {
                let st = state_rc.borrow();
                let cfg = st.config.borrow().clone();
                (
                    st.d2d.clone(),
                    cfg,
                    st.devices.clone(),
                    st.page,
                    st.show_offline,
                    st.hover_refresh,
                    st.hover_settings,
                    st.hover_back,
                    st.hover_offline_toggle,
                    st.anim_step,
                    st.refreshing,
                )
            };
            let dark = is_system_dark_taskbar();
            let autostart = if page == FlyoutPage::Settings {
                is_autostart_enabled()
            } else {
                false
            };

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
                let div_col = if dark {
                    rgba(255, 255, 255, 0.08)
                } else {
                    rgba(0, 0, 0, 0.08)
                };

                let Ok(txt_b) = rt.CreateSolidColorBrush(&text_col, None) else { return; };
                let Ok(sub_b) = rt.CreateSolidColorBrush(&sub_col, None) else { return; };
                let Ok(hov_b) = rt.CreateSolidColorBrush(&hover_col, None) else { return; };
                let Ok(trk_b) = rt.CreateSolidColorBrush(&track_col, None) else { return; };
                let Ok(div_b) = rt.CreateSolidColorBrush(&div_col, None) else { return; };

                if page == FlyoutPage::Settings {
                    let accent = get_system_accent_color(dark);
                    let accent_fg = accent_foreground_color(accent);
                    let Ok(acc_b) = rt.CreateSolidColorBrush(&accent, None) else { return; };
                    let Ok(afg_b) = rt.CreateSolidColorBrush(&accent_fg, None) else { return; };

                    // 左上角返回按钮 + 设置标题
                    if hover_back {
                        fill_rounded(rt, 8.0, 8.0, 32.0, 32.0, 4.0, &hov_b);
                    }
                    draw_back_icon(rt, 20.0, 20.0, if hover_back { &txt_b } else { &sub_b });
                    draw_text(
                        rt,
                        &d2d.text_13_bold,
                        "设置",
                        D2D_RECT_F {
                            left: 38.0,
                            top: 10.0,
                            right: w_dip - 14.0,
                            bottom: 30.0,
                        },
                        &txt_b,
                        0,
                    );
                    fill_rounded(rt, 14.0, 39.0, w_dip - 14.0, 40.0, 0.5, &div_b);

                    draw_text(
                        rt,
                        &d2d.text_12,
                        "电量检测频率",
                        D2D_RECT_F {
                            left: 14.0,
                            top: 46.0,
                            right: 160.0,
                            bottom: 66.0,
                        },
                        &sub_b,
                        0,
                    );
                    let btn_w = 52.0_f32;
                    let gap = 7.0_f32;
                    let mut bx = 14.0_f32;
                    for &(secs, label) in INTERVAL_OPTIONS {
                        let active = cfg.poll_interval_secs == secs;
                        fill_rounded(
                            rt,
                            bx,
                            70.0,
                            bx + btn_w,
                            96.0,
                            4.0,
                            if active { &acc_b } else { &trk_b },
                        );
                        draw_text(
                            rt,
                            if active { &d2d.text_12_bold } else { &d2d.text_12 },
                            label,
                            D2D_RECT_F {
                                left: bx,
                                top: 70.0,
                                right: bx + btn_w,
                                bottom: 96.0,
                            },
                            if active { &afg_b } else { &txt_b },
                            1,
                        );
                        bx += btn_w + gap;
                    }

                    let draw_toggle = |y: f32, label: &str, on: bool| {
                        draw_text(
                            rt,
                            &d2d.text_12,
                            label,
                            D2D_RECT_F {
                                left: 14.0,
                                top: y,
                                right: w_dip - 56.0,
                                bottom: y + 28.0,
                            },
                            &txt_b,
                            0,
                        );
                        let sw_l = w_dip - 48.0;
                        let sw_r = w_dip - 14.0;
                        fill_rounded(
                            rt,
                            sw_l,
                            y + 5.0,
                            sw_r,
                            y + 23.0,
                            9.0,
                            if on { &acc_b } else { &trk_b },
                        );
                        let kx = if on { sw_r - 15.0 } else { sw_l + 3.0 };
                        fill_rounded(
                            rt,
                            kx,
                            y + 8.0,
                            kx + 12.0,
                            y + 20.0,
                            6.0,
                            if on { &afg_b } else { &sub_b },
                        );
                    };

                    draw_toggle(106.0, "电量充足使用系统主题色", cfg.use_system_accent);
                    draw_toggle(136.0, "同品类合并细线", cfg.merge_same_category);
                    draw_toggle(166.0, "开机自动启动", autostart);
                    return;
                }

                let online_devs: Vec<&DeviceBattery> = devices.iter().filter(|d| d.online).collect();
                let offline_devs: Vec<&DeviceBattery> = devices.iter().filter(|d| !d.online).collect();
                let layout = FlyoutLayout::compute(
                    online_devs.len(),
                    offline_devs.len(),
                    show_offline,
                    refreshing,
                );

                // 顶部「N 个设备」文本按钮：仅鼠标悬浮时显示高亮底色，刷新期间以「...」逐帧动画呈现
                if hover_ref {
                    fill_rounded(rt, 8.0, 8.0, layout.btn_right, 32.0, 4.0, &hov_b);
                }
                let ref_brush = if hover_ref { &txt_b } else { &sub_b };
                let count_txt = if refreshing {
                    let dots = match anim_step {
                        1 => ".",
                        2 => "..",
                        _ => "...",
                    };
                    format!("{} 个设备{dots}", layout.online_count)
                } else {
                    format!("{} 个设备", layout.online_count)
                };
                draw_text(
                    rt,
                    &d2d.text_12,
                    &count_txt,
                    D2D_RECT_F {
                        left: 14.0,
                        top: 10.0,
                        right: layout.text_right,
                        bottom: 30.0,
                    },
                    ref_brush,
                    0,
                );

                // 右上角齿轮设置入口：支持鼠标悬浮高亮，点击跳转至设置页
                if hover_set {
                    fill_rounded(rt, w_dip - 32.0, 8.0, w_dip - 8.0, 32.0, 4.0, &hov_b);
                }
                draw_gear_icon(
                    rt,
                    w_dip - 20.0,
                    20.0,
                    if hover_set { &txt_b } else { &sub_b },
                );

                if online_devs.is_empty() && offline_devs.is_empty() {
                    draw_text(
                        rt,
                        &d2d.text_12,
                        "未检测到无线外设",
                        D2D_RECT_F {
                            left: 14.0,
                            top: layout.online_y + 2.0,
                            right: w_dip - 14.0,
                            bottom: layout.online_y + 32.0,
                        },
                        &sub_b,
                        1,
                    );
                    return;
                }

                let draw_device_row = |y: f32, dev: &DeviceBattery| {
                    let row_b = if dev.online { &txt_b } else { &sub_b };
                    draw_category_icon(rt, dev.category, 14.0, y + 10.0, 16.0, row_b);
                    draw_text(
                        rt,
                        &d2d.text_12,
                        &dev.name,
                        D2D_RECT_F {
                            left: 38.0,
                            top: y + 4.0,
                            right: 170.0,
                            bottom: y + 32.0,
                        },
                        row_b,
                        0,
                    );
                    draw_connection_icon(rt, &dev.connection, 174.0, y + 12.0, &sub_b);

                    let bar_l = 194.0_f32;
                    let bar_r = 244.0_f32;
                    fill_rounded(rt, bar_l, y + 16.75, bar_r, y + 19.25, 1.25, &trk_b);
                    if let Some(pct) = dev.percentage {
                        let fw = ((bar_r - bar_l) * (pct as f32 / 100.0)).max(2.5);
                        let col = battery_accent_color(
                            Some(pct),
                            dev.charging,
                            dev.online,
                            dark,
                            cfg.use_system_accent,
                        );
                        if let Ok(ab) = rt.CreateSolidColorBrush(&col, None) {
                            fill_rounded(rt, bar_l, y + 16.75, bar_l + fw, y + 19.25, 1.25, &ab);
                        }
                    }

                    let pct_txt = match dev.percentage {
                        Some(p) => {
                            if dev.online && dev.charging {
                                format!("⚡{p}%")
                            } else {
                                format!("{p}%")
                            }
                        }
                        None => "--%".to_string(),
                    };
                    draw_text(
                        rt,
                        &d2d.text_12_bold,
                        &pct_txt,
                        D2D_RECT_F {
                            left: 248.0,
                            top: y + 4.0,
                            right: w_dip - 14.0,
                            bottom: y + 32.0,
                        },
                        row_b,
                        2,
                    );
                };

                let mut y = layout.online_y;
                if online_devs.is_empty() && !show_offline {
                    draw_text(
                        rt,
                        &d2d.text_12,
                        "暂无活跃外设",
                        D2D_RECT_F {
                            left: 14.0,
                            top: y + 2.0,
                            right: w_dip - 14.0,
                            bottom: y + 30.0,
                        },
                        &sub_b,
                        1,
                    );
                } else {
                    for dev in &online_devs {
                        draw_device_row(y, dev);
                        y += ROW_H_DIP;
                    }
                }

                if show_offline && !offline_devs.is_empty() {
                    if let Some(dy) = layout.divider_y {
                        fill_rounded(rt, 14.0, dy, w_dip - 14.0, dy + 1.0, 0.5, &div_b);
                    }
                    let mut oy = layout.offline_y;
                    for dev in &offline_devs {
                        draw_device_row(oy, dev);
                        oy += ROW_H_DIP;
                    }
                }

                if let Some(fr) = layout.footer_rect {
                    if hover_off_toggle {
                        fill_rounded(rt, fr.left, fr.top, fr.right, fr.bottom, 4.0, &hov_b);
                    }
                    let label = if show_offline {
                        "收起离线设备".to_string()
                    } else {
                        format!("展开离线设备 ({})", offline_devs.len())
                    };
                    draw_text(
                        rt,
                        &d2d.text_12,
                        &label,
                        D2D_RECT_F {
                            left: 14.0,
                            top: fr.top,
                            right: w_dip - 14.0,
                            bottom: fr.bottom,
                        },
                        if hover_off_toggle { &txt_b } else { &sub_b },
                        1,
                    );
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
                match st.page {
                    FlyoutPage::Settings => {
                        let over_back = (8.0..=32.0).contains(&lx) && (8.0..=32.0).contains(&ly);
                        let c = over_back != st.hover_back;
                        st.hover_back = over_back;
                        st.hover_refresh = false;
                        st.hover_settings = false;
                        st.hover_offline_toggle = false;
                        c
                    }
                    FlyoutPage::Devices => {
                        let online_count = st.devices.iter().filter(|d| d.online).count();
                        let offline_count = st.devices.len() - online_count;
                        let layout = FlyoutLayout::compute(
                            online_count,
                            offline_count,
                            st.show_offline,
                            st.refreshing,
                        );

                        let over_ref =
                            (8.0..=layout.btn_right).contains(&lx) && (8.0..=32.0).contains(&ly);
                        let over_set = ((FLYOUT_W_DIP - 32.0)..=(FLYOUT_W_DIP - 8.0))
                            .contains(&lx)
                            && (8.0..=32.0).contains(&ly);
                        let over_off = layout
                            .footer_rect
                            .map(|r| {
                                (r.left..=r.right).contains(&lx)
                                    && (r.top..=r.bottom).contains(&ly)
                            })
                            .unwrap_or(false);

                        let c1 = over_ref != st.hover_refresh;
                        let c2 = over_set != st.hover_settings;
                        let c3 = over_off != st.hover_offline_toggle;
                        st.hover_refresh = over_ref;
                        st.hover_settings = over_set;
                        st.hover_offline_toggle = over_off;
                        st.hover_back = false;
                        c1 || c2 || c3
                    }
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
                let c = st.hover_refresh
                    || st.hover_settings
                    || st.hover_back
                    || st.hover_offline_toggle;
                st.hover_refresh = false;
                st.hover_settings = false;
                st.hover_back = false;
                st.hover_offline_toggle = false;
                c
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
                    if st.refreshing {
                        st.min_anim_ticks = st.min_anim_ticks.saturating_sub(1);
                        st.max_anim_ticks = st.max_anim_ticks.saturating_sub(1);
                        let should_stop =
                            st.min_anim_ticks == 0 && (st.refresh_done || st.max_anim_ticks == 0);
                        if !should_stop {
                            st.anim_step = (st.anim_step % 3) + 1;
                        }
                        should_stop
                    } else {
                        true
                    }
                };
                if stop {
                    let _ = KillTimer(hwnd, TIMER_REFRESH_ANIM);
                    let mut st = state_rc.borrow_mut();
                    st.refreshing = false;
                    st.refresh_done = false;
                    st.anim_step = 0;
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                hide_all_flyout_hwnd(hwnd, state_rc);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let scale = get_window_dpi_scale(hwnd);
            let lx = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
            let (page, anchor_rect) = {
                let st = state_rc.borrow();
                (st.page, st.anchor_dock_rect)
            };

            match page {
                FlyoutPage::Settings => {
                    if (8.0..=32.0).contains(&lx) && (8.0..=32.0).contains(&ly) {
                        {
                            let mut st = state_rc.borrow_mut();
                            st.page = FlyoutPage::Devices;
                            st.hover_back = false;
                            st.hover_settings = false;
                        }
                        layout_at_hwnd(hwnd, state_rc, anchor_rect);
                        let _ = InvalidateRect(hwnd, None, false);
                        return LRESULT(0);
                    }

                    let mut cfg_cb: Option<Rc<dyn Fn()>> = None;
                    let mut need_redraw = false;

                    if (68.0..=98.0).contains(&ly) {
                        let mut bx = 14.0_f32;
                        for &(secs, _) in INTERVAL_OPTIONS {
                            if lx >= bx && lx <= bx + 52.0 {
                                let st = state_rc.borrow();
                                {
                                    let mut c = st.config.borrow_mut();
                                    c.poll_interval_secs = secs;
                                    c.save();
                                }
                                cfg_cb = Some(st.on_config_changed.clone());
                                need_redraw = true;
                                break;
                            }
                            bx += 59.0;
                        }
                    } else if (106.0..=134.0).contains(&ly) {
                        let st = state_rc.borrow();
                        {
                            let mut c = st.config.borrow_mut();
                            c.use_system_accent = !c.use_system_accent;
                            c.save();
                        }
                        cfg_cb = Some(st.on_config_changed.clone());
                        need_redraw = true;
                    } else if (136.0..=164.0).contains(&ly) {
                        let st = state_rc.borrow();
                        {
                            let mut c = st.config.borrow_mut();
                            c.merge_same_category = !c.merge_same_category;
                            c.save();
                        }
                        cfg_cb = Some(st.on_config_changed.clone());
                        need_redraw = true;
                    } else if (166.0..=194.0).contains(&ly) {
                        set_autostart_enabled(!is_autostart_enabled());
                        need_redraw = true;
                    }

                    if let Some(cb) = cfg_cb {
                        cb();
                    }
                    if need_redraw {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                FlyoutPage::Devices => {
                    let (hit_refresh, hit_settings, hit_offline_toggle) = {
                        let st = state_rc.borrow();
                        let online_count = st.devices.iter().filter(|d| d.online).count();
                        let offline_count = st.devices.len() - online_count;
                        let layout = FlyoutLayout::compute(
                            online_count,
                            offline_count,
                            st.show_offline,
                            st.refreshing,
                        );
                        let hit_ref =
                            (8.0..=layout.btn_right).contains(&lx) && (8.0..=32.0).contains(&ly);
                        let hit_set = ((FLYOUT_W_DIP - 32.0)..=(FLYOUT_W_DIP - 8.0))
                            .contains(&lx)
                            && (8.0..=32.0).contains(&ly);
                        let hit_off = layout
                            .footer_rect
                            .map(|r| {
                                (r.left..=r.right).contains(&lx)
                                    && (r.top..=r.bottom).contains(&ly)
                            })
                            .unwrap_or(false);
                        (hit_ref, hit_set, hit_off)
                    };

                    if hit_settings {
                        {
                            let mut st = state_rc.borrow_mut();
                            st.page = FlyoutPage::Settings;
                            st.hover_settings = false;
                            st.hover_refresh = false;
                            st.hover_offline_toggle = false;
                        }
                        layout_at_hwnd(hwnd, state_rc, anchor_rect);
                        let _ = InvalidateRect(hwnd, None, false);
                    } else if hit_refresh {
                        start_refresh_hwnd(hwnd, state_rc);
                    } else if hit_offline_toggle {
                        {
                            let mut st = state_rc.borrow_mut();
                            st.show_offline = !st.show_offline;
                            st.hover_offline_toggle = false;
                        }
                        layout_at_hwnd(hwnd, state_rc, anchor_rect);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ======================= 右键托盘简洁菜单（设备列表 / 退出应用） =======================

const INTERVAL_OPTIONS: &[(u64, &str)] = &[
    (15, "15s"),
    (30, "30s"),
    (60, "1m"),
    (120, "2m"),
    (300, "5m"),
];

const TRAY_MENU_W_DIP: f32 = 124.0;
const TRAY_MENU_H_DIP: f32 = 76.0;

struct TrayMenuState {
    hwnd: HWND,
    d2d: Rc<D2dResources>,
    hover_idx: Option<usize>,
    tracking_mouse: bool,
    on_open_main: Rc<dyn Fn()>,
    on_quit: Rc<dyn Fn()>,
}

pub struct TrayMenuFlyout {
    pub hwnd: HWND,
    state: Rc<RefCell<TrayMenuState>>,
}

impl TrayMenuFlyout {
    pub fn new(
        d2d: Rc<D2dResources>,
        on_open_main: Rc<dyn Fn()>,
        on_quit: Rc<dyn Fn()>,
    ) -> windows::core::Result<Self> {
        unsafe {
            let hinstance = GetModuleHandleW(None)?;
            let class_name = to_wide("BatteryDockTrayMenu");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(tray_menu_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let state = Rc::new(RefCell::new(TrayMenuState {
                hwnd: HWND::default(),
                d2d,
                hover_idx: None,
                tracking_mouse: false,
                on_open_main,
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
                124,
                76,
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
            self.state.borrow_mut().hover_idx = None;
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let scale = get_window_dpi_scale(self.hwnd);
            let px_w = (TRAY_MENU_W_DIP * scale).ceil() as i32;
            let px_h = (TRAY_MENU_H_DIP * scale).ceil() as i32;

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

            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                dst_x,
                dst_y,
                px_w,
                px_h,
                SWP_NOACTIVATE,
            );
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }
}

unsafe extern "system" fn tray_menu_wnd_proc(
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
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<TrayMenuState>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state_rc = &*ptr;

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let (d2d, hover_idx) = {
                let st = state_rc.borrow();
                (st.d2d.clone(), st.hover_idx)
            };
            let dark = is_system_dark_taskbar();
            paint_d2d_to_hwnd(hwnd, &d2d, |rt, w_dip, h_dip| {
                let bg = if dark {
                    rgba(42, 42, 42, 0.94)
                } else {
                    rgba(255, 255, 255, 0.94)
                };
                let txt = if dark {
                    rgba(243, 243, 243, 0.95)
                } else {
                    rgba(24, 24, 24, 0.95)
                };
                let hov = if dark {
                    rgba(255, 255, 255, 0.08)
                } else {
                    rgba(0, 0, 0, 0.06)
                };

                let Ok(bg_b) = rt.CreateSolidColorBrush(&bg, None) else { return; };
                let Ok(txt_b) = rt.CreateSolidColorBrush(&txt, None) else { return; };
                let Ok(hov_b) = rt.CreateSolidColorBrush(&hov, None) else { return; };

                fill_rounded(rt, 0.0, 0.0, w_dip, h_dip, 8.0, &bg_b);

                for (idx, label) in ["设备列表", "退出应用"].iter().enumerate() {
                    let top = 6.0 + (idx as f32) * 32.0;
                    let bottom = top + 32.0;
                    if hover_idx == Some(idx) {
                        fill_rounded(rt, 6.0, top + 1.0, w_dip - 6.0, bottom - 1.0, 4.0, &hov_b);
                    }
                    draw_text(
                        rt,
                        &d2d.text_12,
                        label,
                        D2D_RECT_F {
                            left: 16.0,
                            top,
                            right: w_dip - 16.0,
                            bottom,
                        },
                        &txt_b,
                        0,
                    );
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let scale = get_window_dpi_scale(hwnd);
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
                let hit = if (6.0..38.0).contains(&ly) {
                    Some(0)
                } else if (38.0..=70.0).contains(&ly) {
                    Some(1)
                } else {
                    None
                };
                if hit != st.hover_idx {
                    st.hover_idx = hit;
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
                if st.hover_idx.is_some() {
                    st.hover_idx = None;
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
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let scale = get_window_dpi_scale(hwnd);
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
            let action = if (6.0..38.0).contains(&ly) {
                Some(state_rc.borrow().on_open_main.clone())
            } else if (38.0..=70.0).contains(&ly) {
                Some(state_rc.borrow().on_quit.clone())
            } else {
                None
            };
            if let Some(cb) = action {
                let _ = ShowWindow(hwnd, SW_HIDE);
                cb();
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
