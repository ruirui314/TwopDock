use crate::config::{
    devices_display_eq, is_autostart_enabled, set_autostart_enabled, unix_now_secs, AppConfig,
    BatteryBarStyle, DeviceBattery, DeviceCategory,
};
use crate::ui::d2d::{
    accent_foreground_color, app_accent_color, battery_accent_color, draw_back_icon,
    draw_category_icon, draw_connection_icon, draw_gear_icon, draw_text,
    enable_win11_acrylic_round, fill_rounded, get_monitor_dpi_scale, get_window_dpi_scale,
    is_system_dark_taskbar, is_taskbar_hidden, paint_d2d_to_hwnd, rgba, stroke_rounded,
    D2dResources,
};
use crate::ui::dock::{enumerate_monitor_options, is_monitor_option_selected, MonitorOption};
use std::cell::RefCell;
use std::rc::Rc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, FindWindowExW, FindWindowW, GetCursorPos, GetWindowLongPtrW,
    GetWindowRect, IsWindowVisible, KillTimer, LoadCursorW, RegisterClassExW, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA,
    HWND_TOPMOST, IDC_ARROW, SWP_NOACTIVATE, SW_HIDE, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_CREATE,
    WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_REFRESH_ANIM: usize = 2001;

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ======================= 全部设备列表浮窗 (Win11 原生 Acrylic) =======================

const FLYOUT_W_DIP: f32 = 316.0;
const HEADER_H_DIP: f32 = 38.0;
const ROW_H_DIP: f32 = 36.0;
const FOOTER_H_DIP: f32 = 30.0;

const STYLE_CARD_H_L: f32 = 88.0;
const STYLE_CARD_H_R: f32 = 192.0;
const STYLE_CARD_V_L: f32 = 198.0;
const STYLE_CARD_V_R: f32 = 302.0;
const WARNING_THRESHOLDS: [u8; 4] = [10, 15, 20, 30];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BatteryWarningControl {
    Toggle,
    Threshold(u8),
}

struct SettingsLayout {
    banner_rect: Option<D2D_RECT_F>,
    interval_label_top: f32,
    interval_btn_top: f32,
    monitor_label_top: f32,
    monitor_btn_top: f32,
    monitor_count: usize,
    style_row_top: f32,
    style_row_bot: f32,
    toggle_accent_y: f32,
    toggle_merge_y: f32,
    toggle_autostart_y: f32,
    toggle_warning_y: f32,
    warning_threshold_y: f32,
    total_h: f32,
}

impl SettingsLayout {
    fn compute(taskbar_hidden: bool, monitor_count: usize) -> Self {
        let (banner_rect, offset) = if taskbar_hidden {
            (
                Some(D2D_RECT_F {
                    left: 14.0,
                    top: 46.0,
                    right: FLYOUT_W_DIP - 14.0,
                    bottom: 74.0,
                }),
                36.0_f32,
            )
        } else {
            (None, 0.0_f32)
        };
        let count = monitor_count.max(1);
        let monitor_rows = count.div_ceil(3);
        let extra_monitor_h = (monitor_rows.saturating_sub(1) as f32) * 32.0;
        let style_row_top = 162.0 + offset + extra_monitor_h;
        let style_row_bot = style_row_top + 38.0;
        let toggle_accent_y = style_row_bot + 10.0;
        let toggle_merge_y = toggle_accent_y + 30.0;
        let toggle_autostart_y = toggle_merge_y + 30.0;
        let toggle_warning_y = toggle_autostart_y + 30.0;
        let warning_threshold_y = toggle_warning_y + 56.0;
        Self {
            banner_rect,
            interval_label_top: 46.0 + offset,
            interval_btn_top: 70.0 + offset,
            monitor_label_top: 104.0 + offset,
            monitor_btn_top: 126.0 + offset,
            monitor_count: count,
            style_row_top,
            style_row_bot,
            toggle_accent_y,
            toggle_merge_y,
            toggle_autostart_y,
            toggle_warning_y,
            warning_threshold_y,
            total_h: warning_threshold_y + 40.0,
        }
    }

    fn monitor_button_rect(&self, index: usize) -> D2D_RECT_F {
        let total = self.monitor_count.max(1);
        let cols = total.min(3);
        let gap = 6.0_f32;
        let content_w = FLYOUT_W_DIP - 28.0;
        let btn_w = if total == 1 {
            92.0_f32
        } else {
            (content_w - gap * (cols as f32 - 1.0)) / cols as f32
        };
        let row = index / 3;
        let col = index % 3;
        let left = 14.0 + col as f32 * (btn_w + gap);
        let top = self.monitor_btn_top + row as f32 * 32.0;
        D2D_RECT_F {
            left,
            top,
            right: left + btn_w,
            bottom: top + 26.0,
        }
    }

    fn monitor_at(&self, x: f32, y: f32, monitors: &[MonitorOption], dock_enabled: bool) -> Option<usize> {
        if !dock_enabled {
            return None;
        }
        monitors.iter().enumerate().find_map(|(i, opt)| {
            if !opt.has_taskbar {
                return None;
            }
            let rect = self.monitor_button_rect(i);
            ((rect.left..=rect.right).contains(&x) && (rect.top..=rect.bottom).contains(&y))
                .then_some(i)
        })
    }

    fn warning_button_rect(&self, index: usize) -> D2D_RECT_F {
        let left = 14.0 + index as f32 * 73.0;
        D2D_RECT_F {
            left,
            top: self.warning_threshold_y,
            right: left + 67.0,
            bottom: self.warning_threshold_y + 26.0,
        }
    }

    fn battery_warning_at(&self, x: f32, y: f32, enabled: bool) -> Option<BatteryWarningControl> {
        if (14.0..=FLYOUT_W_DIP - 14.0).contains(&x)
            && (self.toggle_warning_y..=self.toggle_warning_y + 28.0).contains(&y)
        {
            return Some(BatteryWarningControl::Toggle);
        }
        if !enabled {
            return None;
        }
        WARNING_THRESHOLDS.iter().enumerate().find_map(|(i, &pct)| {
            let rect = self.warning_button_rect(i);
            ((rect.left..=rect.right).contains(&x) && (rect.top..=rect.bottom).contains(&y))
                .then_some(BatteryWarningControl::Threshold(pct))
        })
    }
}

fn monitor_section_label(monitors: &[MonitorOption], preferred_monitor: Option<&str>) -> &'static str {
    if let Some(pref) = preferred_monitor.map(str::trim).filter(|s| !s.is_empty()) {
        match monitors
            .iter()
            .find(|opt| is_monitor_option_selected(opt, Some(pref)))
        {
            None => "显示屏幕（已选未连接，暂显主屏）",
            Some(opt) if !opt.has_taskbar => "显示屏幕（该屏无任务栏，暂显主屏）",
            Some(_) => "显示屏幕",
        }
    } else if monitors.iter().any(|opt| !opt.is_primary && !opt.has_taskbar) {
        "显示屏幕（无任务栏的副屏不可选）"
    } else {
        "显示屏幕"
    }
}

fn style_card_at(lx: f32, ly: f32, layout: &SettingsLayout) -> Option<BatteryBarStyle> {
    if !(layout.style_row_top..=layout.style_row_bot).contains(&ly) {
        return None;
    }
    if (STYLE_CARD_H_L..=STYLE_CARD_H_R).contains(&lx) {
        Some(BatteryBarStyle::Horizontal)
    } else if (STYLE_CARD_V_L..=STYLE_CARD_V_R).contains(&lx) {
        Some(BatteryBarStyle::Vertical)
    } else {
        None
    }
}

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
    anchor_tray_corner: Option<(i32, i32)>,
    taskbar_hidden: bool,
    monitors: Vec<MonitorOption>,
    page: FlyoutPage,
    show_offline: bool,
    hover_refresh: bool,
    hover_settings: bool,
    hover_back: bool,
    hover_offline_toggle: bool,
    hover_monitor_idx: Option<usize>,
    hover_bar_style: Option<BatteryBarStyle>,
    hover_battery_warning: Option<BatteryWarningControl>,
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

fn compute_tray_flyout_corner() -> (i32, i32) {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mon_rc, work_rc) = if GetMonitorInfoW(mon, &mut mi).as_bool() {
            (mi.rcMonitor, mi.rcWork)
        } else {
            let def = RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            };
            (def, def)
        };
        let scale = get_monitor_dpi_scale(mon).max(1.0);

        let pad_r = (12.0 * scale).round() as i32;
        let gap_b = (8.0 * scale).round() as i32;
        let right_px = work_rc.right.min(mon_rc.right) - pad_r;

        let mut bottom_px = if work_rc.bottom < mon_rc.bottom && work_rc.bottom > mon_rc.top {
            work_rc.bottom - gap_b
        } else {
            mon_rc.bottom - (20.0 * scale).round() as i32
        };

        if work_rc.bottom == mon_rc.bottom {
            let mut try_tray = |tray: HWND| {
                let mut tray_rc = RECT::default();
                if !tray.is_invalid()
                    && IsWindowVisible(tray).as_bool()
                    && GetWindowRect(tray, &mut tray_rc).is_ok()
                    && tray_rc.left >= mon_rc.left - 8
                    && tray_rc.right <= mon_rc.right + 8
                    && tray_rc.top > mon_rc.top
                    && tray_rc.top < mon_rc.bottom
                {
                    bottom_px = tray_rc.top.min(mon_rc.bottom - pad_r) - gap_b;
                    true
                } else {
                    false
                }
            };
            let taskbar_name = to_wide("Shell_TrayWnd");
            let matched_primary = FindWindowW(PCWSTR(taskbar_name.as_ptr()), PCWSTR::null())
                .is_ok_and(&mut try_tray);
            if !matched_primary {
                let sec_name = to_wide("Shell_SecondaryTrayWnd");
                let mut cur = HWND::default();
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
                    if try_tray(next) {
                        break;
                    }
                    cur = next;
                }
            }
        }
        (right_px, bottom_px)
    }
}

pub(crate) fn clamp_flyout_origin(
    desired_x: i32,
    desired_y: i32,
    px_w: i32,
    px_h: i32,
    mon_rc: RECT,
) -> (i32, i32) {
    let min_x = mon_rc.left + 8;
    let max_x = (mon_rc.right - px_w - 8).max(min_x);
    let min_y = mon_rc.top + 8;
    let max_y = (mon_rc.bottom - px_h - 8).max(min_y);
    (desired_x.clamp(min_x, max_x), desired_y.clamp(min_y, max_y))
}

fn monitor_rect_and_scale_at(pt: POINT) -> (RECT, f32) {
    unsafe {
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mon_rc = if GetMonitorInfoW(mon, &mut mi).as_bool() {
            mi.rcMonitor
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        };
        let scale = get_monitor_dpi_scale(mon);
        (mon_rc, scale)
    }
}

fn layout_at_hwnd(hwnd: HWND, state_rc: &RefCell<AllDevicesState>, dock_rect: RECT) {
    let (w_dip, h_dip, tray_corner) = {
        let st = state_rc.borrow();
        let (w, h) = match st.page {
            FlyoutPage::Settings => (
                FLYOUT_W_DIP,
                SettingsLayout::compute(st.taskbar_hidden, st.monitors.len()).total_h,
            ),
            FlyoutPage::Devices => {
                let online_count = st.devices.iter().filter(|d| d.online).count();
                let offline_count = st.devices.len() - online_count;
                let layout =
                    FlyoutLayout::compute(online_count, offline_count, st.show_offline, st.refreshing);
                (layout.w_dip, layout.total_h)
            }
        };
        (w, h, st.anchor_tray_corner)
    };

    let anchor_pt = if let Some((rx, by)) = tray_corner {
        POINT { x: rx, y: by }
    } else {
        POINT {
            x: (dock_rect.left + dock_rect.right) / 2,
            y: (dock_rect.top + dock_rect.bottom) / 2,
        }
    };
    let (mon_rc, mon_scale) = monitor_rect_and_scale_at(anchor_pt);
    let scale = if mon_scale > 0.0 {
        mon_scale
    } else {
        get_window_dpi_scale(hwnd)
    };

    let px_w = (w_dip * scale).ceil() as i32;
    let px_h = (h_dip * scale).ceil() as i32;
    let (desired_x, desired_y) = if let Some((right_px, bottom_px)) = tray_corner {
        (right_px - px_w, bottom_px - px_h)
    } else {
        (
            dock_rect.left,
            dock_rect.top - px_h - (8.0 * scale) as i32,
        )
    };
    let (dst_x, dst_y) = clamp_flyout_origin(desired_x, desired_y, px_w, px_h, mon_rc);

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
    st.hover_monitor_idx = None;
    st.hover_bar_style = None;
    st.hover_battery_warning = None;
    st.anchor_tray_corner = None;
}

pub fn should_expand_offline_by_default(devices: &[DeviceBattery], now_ts: u64) -> bool {
    devices.iter().any(|d| d.is_short_offline(now_ts))
}

pub fn format_device_percentage_text(dev: &DeviceBattery, now_ts: u64) -> String {
    match dev.display_percentage(now_ts) {
        Some(p) => {
            if dev.online && dev.charging {
                format!("⚡{p}%")
            } else {
                format!("{p}%")
            }
        }
        None => "--%".to_string(),
    }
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
                hCursor: LoadCursorW(None, IDC_ARROW)?,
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
                anchor_tray_corner: None,
                taskbar_hidden: false,
                monitors: Vec::new(),
                page: FlyoutPage::Devices,
                show_offline: false,
                hover_refresh: false,
                hover_settings: false,
                hover_back: false,
                hover_offline_toggle: false,
                hover_monitor_idx: None,
                hover_bar_style: None,
                hover_battery_warning: None,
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
            let changed = !devices_display_eq(&st.devices, devices);
            st.devices = devices.to_vec();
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
            let hidden = is_taskbar_hidden();
            let tray_corner = if hidden
                || dock_rect.bottom <= dock_rect.top
                || dock_rect.right <= dock_rect.left
            {
                Some(compute_tray_flyout_corner())
            } else {
                None
            };
            {
                let mut st = self.state.borrow_mut();
                st.page = FlyoutPage::Devices;
                st.show_offline = should_expand_offline_by_default(&st.devices, unix_now_secs());
                st.hover_refresh = false;
                st.hover_settings = false;
                st.hover_back = false;
                st.hover_offline_toggle = false;
                st.hover_monitor_idx = None;
                st.hover_bar_style = None;
                st.hover_battery_warning = None;
                st.taskbar_hidden = hidden;
                st.anchor_tray_corner = tray_corner;
                st.anchor_dock_rect = dock_rect;
            }
            layout_at_hwnd(self.hwnd, &self.state, dock_rect);
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            start_refresh_hwnd(self.hwnd, &self.state);
        }
    }

    pub fn sync_taskbar_hidden(&self) {
        if !self.is_visible() {
            return;
        }
        let hidden = is_taskbar_hidden();
        let is_settings = self.state.borrow().page == FlyoutPage::Settings;
        let fresh_monitors = is_settings.then(enumerate_monitor_options);
        let (need_relayout, anchor) = {
            let mut st = self.state.borrow_mut();
            let monitors_changed = fresh_monitors
                .as_ref()
                .is_some_and(|m| m != &st.monitors);
            if st.taskbar_hidden == hidden && !monitors_changed {
                return;
            }
            st.taskbar_hidden = hidden;
            if let Some(m) = fresh_monitors {
                st.monitors = m;
            }
            st.hover_monitor_idx = None;
            st.hover_bar_style = None;
            st.hover_battery_warning = None;
            (st.page == FlyoutPage::Settings, st.anchor_dock_rect)
        };
        if need_relayout {
            layout_at_hwnd(self.hwnd, &self.state, anchor);
            unsafe {
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    pub fn is_visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd).as_bool() }
    }

    pub fn hide(&self) {
        if self.is_visible() {
            hide_all_flyout_hwnd(self.hwnd, &self.state);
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
                monitors,
                page,
                show_offline,
                hover_ref,
                hover_set,
                hover_back,
                hover_off_toggle,
                hover_monitor_idx,
                hover_bar_style,
                hover_battery_warning,
                taskbar_hidden,
                anim_step,
                refreshing,
            ) = {
                let st = state_rc.borrow();
                let cfg = st.config.borrow().clone();
                (
                    st.d2d.clone(),
                    cfg,
                    st.devices.clone(),
                    st.monitors.clone(),
                    st.page,
                    st.show_offline,
                    st.hover_refresh,
                    st.hover_settings,
                    st.hover_back,
                    st.hover_offline_toggle,
                    st.hover_monitor_idx,
                    st.hover_bar_style,
                    st.hover_battery_warning,
                    st.taskbar_hidden,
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
                let btn_hover_col = if dark {
                    rgba(255, 255, 255, 0.22)
                } else {
                    rgba(0, 0, 0, 0.18)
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
                let Ok(btn_hov_b) = rt.CreateSolidColorBrush(&btn_hover_col, None) else { return; };
                let Ok(trk_b) = rt.CreateSolidColorBrush(&track_col, None) else { return; };
                let Ok(div_b) = rt.CreateSolidColorBrush(&div_col, None) else { return; };

                if page == FlyoutPage::Settings {
                    let sl = SettingsLayout::compute(taskbar_hidden, monitors.len());
                    let accent = app_accent_color(dark, cfg.use_system_accent);
                    let accent_fg = accent_foreground_color(accent);
                    let Ok(acc_b) = rt.CreateSolidColorBrush(&accent, None) else { return; };
                    let Ok(afg_b) = rt.CreateSolidColorBrush(&accent_fg, None) else { return; };

                    let dis_txt_col = if dark {
                        rgba(255, 255, 255, 0.34)
                    } else {
                        rgba(0, 0, 0, 0.34)
                    };
                    let dis_trk_col = if dark {
                        rgba(255, 255, 255, 0.08)
                    } else {
                        rgba(0, 0, 0, 0.07)
                    };
                    let dis_knob_col = if dark {
                        rgba(255, 255, 255, 0.28)
                    } else {
                        rgba(0, 0, 0, 0.25)
                    };
                    let Ok(dis_txt_b) = rt.CreateSolidColorBrush(&dis_txt_col, None) else { return; };
                    let Ok(dis_trk_b) = rt.CreateSolidColorBrush(&dis_trk_col, None) else { return; };
                    let Ok(dis_knob_b) = rt.CreateSolidColorBrush(&dis_knob_col, None) else { return; };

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

                    if let Some(br) = sl.banner_rect {
                        let (warn_bg, warn_bd, warn_fg) = if dark {
                            (
                                rgba(252, 225, 0, 0.12),
                                rgba(252, 225, 0, 0.35),
                                rgba(255, 224, 130, 0.96),
                            )
                        } else {
                            (
                                rgba(217, 119, 6, 0.10),
                                rgba(217, 119, 6, 0.30),
                                rgba(154, 82, 0, 0.96),
                            )
                        };
                        if let (Ok(wbg_b), Ok(wbd_b), Ok(wfg_b)) = (
                            rt.CreateSolidColorBrush(&warn_bg, None),
                            rt.CreateSolidColorBrush(&warn_bd, None),
                            rt.CreateSolidColorBrush(&warn_fg, None),
                        ) {
                            fill_rounded(rt, br.left, br.top, br.right, br.bottom, 5.0, &wbg_b);
                            stroke_rounded(rt, br.left, br.top, br.right, br.bottom, 5.0, 1.0, &wbd_b);
                            let cx = br.left + 12.0;
                            let cy = (br.top + br.bottom) * 0.5;
                            let circle = D2D1_ELLIPSE {
                                point: D2D_POINT_2F { x: cx, y: cy },
                                radiusX: 5.5,
                                radiusY: 5.5,
                            };
                            rt.DrawEllipse(&circle, &wfg_b, 1.15, None);
                            rt.DrawLine(
                                D2D_POINT_2F { x: cx, y: cy - 2.6 },
                                D2D_POINT_2F { x: cx, y: cy + 0.5 },
                                &wfg_b,
                                1.25,
                                None,
                            );
                            let dot = D2D1_ELLIPSE {
                                point: D2D_POINT_2F { x: cx, y: cy + 2.6 },
                                radiusX: 0.7,
                                radiusY: 0.7,
                            };
                            rt.FillEllipse(&dot, &wfg_b);
                            draw_text(
                                rt,
                                &d2d.text_12,
                                "使用 Dock 栏需要打开任务栏",
                                D2D_RECT_F {
                                    left: br.left + 24.0,
                                    top: br.top,
                                    right: br.right - 8.0,
                                    bottom: br.bottom,
                                },
                                &wfg_b,
                                0,
                            );
                        }
                    }

                    draw_text(
                        rt,
                        &d2d.text_12,
                        "电量检测频率",
                        D2D_RECT_F {
                            left: 14.0,
                            top: sl.interval_label_top,
                            right: 160.0,
                            bottom: sl.interval_label_top + 20.0,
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
                            sl.interval_btn_top,
                            bx + btn_w,
                            sl.interval_btn_top + 26.0,
                            4.0,
                            if active { &acc_b } else { &trk_b },
                        );
                        draw_text(
                            rt,
                            if active { &d2d.text_12_bold } else { &d2d.text_12 },
                            label,
                            D2D_RECT_F {
                                left: bx,
                                top: sl.interval_btn_top,
                                right: bx + btn_w,
                                bottom: sl.interval_btn_top + 26.0,
                            },
                            if active { &afg_b } else { &txt_b },
                            1,
                        );
                        bx += btn_w + gap;
                    }

                    // 显示屏幕选择（固定锚定单一屏幕；任务栏隐藏或该副屏无任务栏时置灰）
                    let dock_enabled = !taskbar_hidden;
                    let preferred_mon = cfg.preferred_display_monitor();
                    draw_text(
                        rt,
                        &d2d.text_12,
                        monitor_section_label(&monitors, preferred_mon),
                        D2D_RECT_F {
                            left: 14.0,
                            top: sl.monitor_label_top,
                            right: w_dip - 14.0,
                            bottom: sl.monitor_label_top + 20.0,
                        },
                        if dock_enabled { &sub_b } else { &dis_txt_b },
                        0,
                    );
                    for (idx, opt) in monitors.iter().enumerate() {
                        let rect = sl.monitor_button_rect(idx);
                        let opt_enabled = dock_enabled && opt.has_taskbar;
                        let selected = is_monitor_option_selected(opt, preferred_mon);
                        let hovered = opt_enabled && hover_monitor_idx == Some(idx);
                        let (bg, fg, fmt) = if !opt_enabled {
                            (&dis_trk_b, &dis_txt_b, &d2d.text_12)
                        } else if selected {
                            (&acc_b, &afg_b, &d2d.text_12_bold)
                        } else if hovered {
                            (&btn_hov_b, &txt_b, &d2d.text_12)
                        } else {
                            (&trk_b, &txt_b, &d2d.text_12)
                        };
                        fill_rounded(rt, rect.left, rect.top, rect.right, rect.bottom, 4.0, bg);
                        draw_text(rt, fmt, &opt.label, rect, fg, 1);
                    }

                    // 电量条样式可视化选择（任务栏隐藏时禁用并置灰）
                    draw_text(
                        rt,
                        &d2d.text_12,
                        "电量条样式",
                        D2D_RECT_F {
                            left: 14.0,
                            top: sl.style_row_top,
                            right: 82.0,
                            bottom: sl.style_row_bot,
                        },
                        if dock_enabled { &txt_b } else { &dis_txt_b },
                        0,
                    );

                    let card_idle_bg = if dark {
                        rgba(255, 255, 255, 0.04)
                    } else {
                        rgba(0, 0, 0, 0.04)
                    };
                    let card_idle_bd = if dark {
                        rgba(255, 255, 255, 0.14)
                    } else {
                        rgba(0, 0, 0, 0.14)
                    };
                    let card_hov_bd = if dark {
                        rgba(255, 255, 255, 0.28)
                    } else {
                        rgba(0, 0, 0, 0.28)
                    };
                    let card_dis_bg = if dark {
                        rgba(255, 255, 255, 0.025)
                    } else {
                        rgba(0, 0, 0, 0.025)
                    };
                    let card_dis_sel_bd = if dark {
                        rgba(255, 255, 255, 0.20)
                    } else {
                        rgba(0, 0, 0, 0.20)
                    };
                    let mut sel_bg_col = accent;
                    sel_bg_col.a = if dark { 0.16 } else { 0.12 };
                    let demo_bar_col = battery_accent_color(Some(85), false, true, dark, cfg.use_system_accent);

                    if let (
                        Ok(idle_bg_b),
                        Ok(idle_bd_b),
                        Ok(hov_bd_b),
                        Ok(dis_bg_b),
                        Ok(dis_sel_bd_b),
                        Ok(sel_bg_b),
                        Ok(demo_bar_b),
                    ) = (
                        rt.CreateSolidColorBrush(&card_idle_bg, None),
                        rt.CreateSolidColorBrush(&card_idle_bd, None),
                        rt.CreateSolidColorBrush(&card_hov_bd, None),
                        rt.CreateSolidColorBrush(&card_dis_bg, None),
                        rt.CreateSolidColorBrush(&card_dis_sel_bd, None),
                        rt.CreateSolidColorBrush(&sel_bg_col, None),
                        rt.CreateSolidColorBrush(&demo_bar_col, None),
                    ) {
                        let card_fg_b = if dock_enabled { &txt_b } else { &dis_txt_b };
                        let card_trk_b = if dock_enabled { &trk_b } else { &dis_trk_b };
                        let card_bar_b = if dock_enabled { &demo_bar_b } else { &dis_knob_b };

                        let draw_card_chrome = |card_l: f32, card_r: f32, style: BatteryBarStyle| {
                            let selected = cfg.battery_bar_style == style;
                            let hovered = dock_enabled && hover_bar_style == Some(style);
                            let (bg_b, bd_b, sw) = if !dock_enabled {
                                (
                                    &dis_bg_b,
                                    if selected { &dis_sel_bd_b } else { &dis_trk_b },
                                    1.0_f32,
                                )
                            } else if selected {
                                (&sel_bg_b, &acc_b, 1.5_f32)
                            } else if hovered {
                                (&hov_b, &hov_bd_b, 1.0_f32)
                            } else {
                                (&idle_bg_b, &idle_bd_b, 1.0_f32)
                            };
                            fill_rounded(
                                rt,
                                card_l,
                                sl.style_row_top,
                                card_r,
                                sl.style_row_bot,
                                6.0,
                                bg_b,
                            );
                            stroke_rounded(
                                rt,
                                card_l,
                                sl.style_row_top,
                                card_r,
                                sl.style_row_bot,
                                6.0,
                                sw,
                                bd_b,
                            );
                        };

                        // Card 1: 横向电量条 Demo
                        draw_card_chrome(STYLE_CARD_H_L, STYLE_CARD_H_R, BatteryBarStyle::Horizontal);
                        draw_category_icon(
                            rt,
                            DeviceCategory::Mouse,
                            STYLE_CARD_H_L + 8.0,
                            sl.style_row_top + 10.0,
                            18.0,
                            card_fg_b,
                        );
                        draw_text(
                            rt,
                            &d2d.text_11_bold,
                            "100%",
                            D2D_RECT_F {
                                left: STYLE_CARD_H_L + 32.0,
                                top: sl.style_row_top + 4.0,
                                right: STYLE_CARD_H_R - 10.0,
                                bottom: sl.style_row_top + 19.0,
                            },
                            card_fg_b,
                            0,
                        );
                        let h_bar_l = STYLE_CARD_H_L + 32.0;
                        let h_bar_r = STYLE_CARD_H_R - 10.0;
                        let h_bar_w = h_bar_r - h_bar_l;
                        for (row_idx, ratio) in [(0, 1.0_f32), (1, 0.72_f32)] {
                            let by = sl.style_row_top + 22.0 + (row_idx as f32) * 5.5;
                            fill_rounded(rt, h_bar_l, by, h_bar_r, by + 2.5, 1.25, card_trk_b);
                            fill_rounded(
                                rt,
                                h_bar_l,
                                by,
                                h_bar_l + h_bar_w * ratio,
                                by + 2.5,
                                1.25,
                                card_bar_b,
                            );
                        }

                        // Card 2: 竖向电量条 Demo（图标左侧竖条从右往左增加，百分比右侧竖向居中）
                        draw_card_chrome(STYLE_CARD_V_L, STYLE_CARD_V_R, BatteryBarStyle::Vertical);
                        let v_bar_top = sl.style_row_top + 10.0;
                        let v_bar_bot = sl.style_row_top + 28.0;
                        let v_bar_h = v_bar_bot - v_bar_top;
                        for (bar_l, ratio) in [
                            (STYLE_CARD_V_L + 15.0, 0.62_f32),
                            (STYLE_CARD_V_L + 20.0, 1.0_f32),
                        ] {
                            let bar_r = bar_l + 2.6;
                            fill_rounded(rt, bar_l, v_bar_top, bar_r, v_bar_bot, 1.3, card_trk_b);
                            fill_rounded(
                                rt,
                                bar_l,
                                v_bar_bot - v_bar_h * ratio,
                                bar_r,
                                v_bar_bot,
                                1.3,
                                card_bar_b,
                            );
                        }
                        draw_category_icon(
                            rt,
                            DeviceCategory::Mouse,
                            STYLE_CARD_V_L + 28.5,
                            sl.style_row_top + 10.0,
                            18.0,
                            card_fg_b,
                        );
                        draw_text(
                            rt,
                            &d2d.text_12_bold,
                            "100%",
                            D2D_RECT_F {
                                left: STYLE_CARD_V_L + 52.0,
                                top: sl.style_row_top,
                                right: STYLE_CARD_V_R - 8.0,
                                bottom: sl.style_row_bot,
                            },
                            card_fg_b,
                            0,
                        );
                    }

                    let draw_toggle = |y: f32, label: &str, on: bool, enabled: bool| {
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
                            if enabled { &txt_b } else { &dis_txt_b },
                            0,
                        );
                        let sw_l = w_dip - 48.0;
                        let sw_r = w_dip - 14.0;
                        let sw_bg = if !enabled {
                            &dis_trk_b
                        } else if on {
                            &acc_b
                        } else {
                            &trk_b
                        };
                        fill_rounded(rt, sw_l, y + 5.0, sw_r, y + 23.0, 9.0, sw_bg);
                        let kx = if on { sw_r - 15.0 } else { sw_l + 3.0 };
                        let knob_b = if !enabled {
                            &dis_knob_b
                        } else if on {
                            &afg_b
                        } else {
                            &sub_b
                        };
                        fill_rounded(rt, kx, y + 8.0, kx + 12.0, y + 20.0, 6.0, knob_b);
                    };

                    draw_toggle(sl.toggle_accent_y, "使用系统主题色", cfg.use_system_accent, true);
                    draw_toggle(sl.toggle_merge_y, "同品类设备合并", cfg.merge_same_category, dock_enabled);
                    draw_toggle(sl.toggle_autostart_y, "开机自动启动", autostart, true);
                    if hover_battery_warning == Some(BatteryWarningControl::Toggle) {
                        fill_rounded(rt, 10.0, sl.toggle_warning_y, w_dip - 10.0,
                            sl.toggle_warning_y + 28.0, 4.0, &hov_b);
                    }
                    draw_toggle(sl.toggle_warning_y, "低电量提醒", cfg.low_battery_notify, true);
                    let threshold = cfg.battery_warning_threshold();
                    let threshold_label = if WARNING_THRESHOLDS.contains(&threshold) {
                        "提醒阈值".to_string()
                    } else {
                        format!("提醒阈值（{threshold}%）")
                    };
                    draw_text(rt, &d2d.text_12, &threshold_label, D2D_RECT_F {
                        left: 14.0,
                        top: sl.warning_threshold_y - 23.0,
                        right: w_dip - 14.0,
                        bottom: sl.warning_threshold_y - 3.0,
                    }, if cfg.low_battery_notify { &sub_b } else { &dis_txt_b }, 0);
                    for (i, &pct) in WARNING_THRESHOLDS.iter().enumerate() {
                        let rect = sl.warning_button_rect(i);
                        let (bg, fg) = if !cfg.low_battery_notify {
                            (&dis_trk_b, &dis_txt_b)
                        } else if pct == threshold {
                            (&acc_b, &afg_b)
                        } else if hover_battery_warning == Some(BatteryWarningControl::Threshold(pct)) {
                            (&btn_hov_b, &txt_b)
                        } else {
                            (&trk_b, &txt_b)
                        };
                        fill_rounded(rt, rect.left, rect.top, rect.right, rect.bottom, 4.0, bg);
                        draw_text(rt, &d2d.text_12, &format!("{pct}%"), rect, fg, 1);
                    }
                    return;
                }

                let now_ts = unix_now_secs();
                let online_devs: Vec<&DeviceBattery> = devices.iter().filter(|d| d.online).collect();
                let mut offline_devs: Vec<&DeviceBattery> = devices.iter().filter(|d| !d.online).collect();
                offline_devs.sort_by_key(|d| !d.is_short_offline(now_ts));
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
                        "未检测到设备",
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
                    let display_pct = dev.display_percentage(now_ts);
                    if let Some(pct) = display_pct {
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

                    let pct_txt = format_device_percentage_text(dev, now_ts);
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
                        "暂无活跃设备",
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
                        let sl = SettingsLayout::compute(st.taskbar_hidden, st.monitors.len());
                        let over_back = (8.0..=32.0).contains(&lx) && (8.0..=32.0).contains(&ly);
                        let over_mon = sl.monitor_at(lx, ly, &st.monitors, !st.taskbar_hidden);
                        let over_style = if st.taskbar_hidden {
                            None
                        } else {
                            style_card_at(lx, ly, &sl)
                        };
                        let over_warning = sl.battery_warning_at(lx, ly, st.config.borrow().low_battery_notify);
                        let c = over_back != st.hover_back
                            || over_mon != st.hover_monitor_idx
                            || over_style != st.hover_bar_style
                            || over_warning != st.hover_battery_warning;
                        st.hover_back = over_back;
                        st.hover_monitor_idx = over_mon;
                        st.hover_bar_style = over_style;
                        st.hover_battery_warning = over_warning;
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
                        st.hover_monitor_idx = None;
                        st.hover_bar_style = None;
                        st.hover_battery_warning = None;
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
                    || st.hover_offline_toggle
                    || st.hover_monitor_idx.is_some()
                    || st.hover_bar_style.is_some()
                    || st.hover_battery_warning.is_some();
                st.hover_refresh = false;
                st.hover_settings = false;
                st.hover_back = false;
                st.hover_offline_toggle = false;
                st.hover_monitor_idx = None;
                st.hover_bar_style = None;
                st.hover_battery_warning = None;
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
            let (page, anchor_rect, taskbar_hidden) = {
                let st = state_rc.borrow();
                (st.page, st.anchor_dock_rect, st.taskbar_hidden)
            };

            match page {
                FlyoutPage::Settings => {
                    if (8.0..=32.0).contains(&lx) && (8.0..=32.0).contains(&ly) {
                        {
                            let mut st = state_rc.borrow_mut();
                            st.page = FlyoutPage::Devices;
                            st.hover_back = false;
                            st.hover_settings = false;
                            st.hover_monitor_idx = None;
                            st.hover_bar_style = None;
                            st.hover_battery_warning = None;
                        }
                        layout_at_hwnd(hwnd, state_rc, anchor_rect);
                        let _ = InvalidateRect(hwnd, None, false);
                        return LRESULT(0);
                    }

                    let (monitors_snapshot, low_notify_enabled) = {
                        let st = state_rc.borrow();
                        let notify = st.config.borrow().low_battery_notify;
                        (st.monitors.clone(), notify)
                    };
                    let sl = SettingsLayout::compute(taskbar_hidden, monitors_snapshot.len());
                    let mut cfg_cb: Option<Rc<dyn Fn()>> = None;
                    let mut need_redraw = false;
                    let warning_control = sl.battery_warning_at(lx, ly, low_notify_enabled);

                    if let Some(control) = warning_control {
                        let mut st = state_rc.borrow_mut();
                        {
                            let mut c = st.config.borrow_mut();
                            match control {
                                BatteryWarningControl::Toggle => c.low_battery_notify = !c.low_battery_notify,
                                BatteryWarningControl::Threshold(pct) => c.low_battery_threshold = pct,
                            }
                            c.save();
                        }
                        st.hover_battery_warning = Some(control);
                        cfg_cb = Some(st.on_config_changed.clone());
                        need_redraw = true;
                    } else if ((sl.interval_btn_top - 2.0)..=(sl.interval_btn_top + 28.0)).contains(&ly) {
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
                    } else if let Some(mon_idx) =
                        sl.monitor_at(lx, ly, &monitors_snapshot, !taskbar_hidden)
                    {
                        let chosen_val = monitors_snapshot[mon_idx].config_value.clone();
                        let st = state_rc.borrow();
                        let changed = {
                            let mut c = st.config.borrow_mut();
                            if c.display_monitor != chosen_val {
                                c.display_monitor = chosen_val;
                                c.save();
                                true
                            } else {
                                false
                            }
                        };
                        if changed {
                            cfg_cb = Some(st.on_config_changed.clone());
                            need_redraw = true;
                        }
                    } else if !taskbar_hidden {
                        if let Some(selected_style) = style_card_at(lx, ly, &sl) {
                            let st = state_rc.borrow();
                            {
                                let mut c = st.config.borrow_mut();
                                c.battery_bar_style = selected_style;
                                c.save();
                            }
                            cfg_cb = Some(st.on_config_changed.clone());
                            need_redraw = true;
                        } else if (sl.toggle_accent_y..=sl.toggle_accent_y + 28.0).contains(&ly) {
                            let st = state_rc.borrow();
                            {
                                let mut c = st.config.borrow_mut();
                                c.use_system_accent = !c.use_system_accent;
                                c.save();
                            }
                            cfg_cb = Some(st.on_config_changed.clone());
                            need_redraw = true;
                        } else if (sl.toggle_merge_y..=sl.toggle_merge_y + 28.0).contains(&ly) {
                            let st = state_rc.borrow();
                            {
                                let mut c = st.config.borrow_mut();
                                c.merge_same_category = !c.merge_same_category;
                                c.save();
                            }
                            cfg_cb = Some(st.on_config_changed.clone());
                            need_redraw = true;
                        } else if (sl.toggle_autostart_y..=sl.toggle_autostart_y + 28.0).contains(&ly) {
                            set_autostart_enabled(!is_autostart_enabled());
                            need_redraw = true;
                        }
                    } else if (sl.toggle_accent_y..=sl.toggle_accent_y + 28.0).contains(&ly) {
                        let st = state_rc.borrow();
                        {
                            let mut c = st.config.borrow_mut();
                            c.use_system_accent = !c.use_system_accent;
                            c.save();
                        }
                        cfg_cb = Some(st.on_config_changed.clone());
                        need_redraw = true;
                    } else if (sl.toggle_autostart_y..=sl.toggle_autostart_y + 28.0).contains(&ly) {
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
                        let hidden = is_taskbar_hidden();
                        let monitors = enumerate_monitor_options();
                        {
                            let mut st = state_rc.borrow_mut();
                            st.page = FlyoutPage::Settings;
                            st.taskbar_hidden = hidden;
                            st.monitors = monitors;
                            st.hover_settings = false;
                            st.hover_refresh = false;
                            st.hover_offline_toggle = false;
                            st.hover_monitor_idx = None;
                            st.hover_bar_style = None;
                            st.hover_battery_warning = None;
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
const TRAY_MENU_LABELS: [&str; 2] = ["设备列表", "退出应用"];
const TRAY_MENU_PADDING_DIP: f32 = 6.0;
const TRAY_MENU_ROW_DIP: f32 = 32.0;
const TRAY_MENU_H_DIP: f32 =
    TRAY_MENU_PADDING_DIP * 2.0 + TRAY_MENU_ROW_DIP * TRAY_MENU_LABELS.len() as f32;

fn tray_menu_row(y_dip: f32) -> Option<usize> {
    (0..TRAY_MENU_LABELS.len()).find(|&idx| {
        let top = TRAY_MENU_PADDING_DIP + idx as f32 * TRAY_MENU_ROW_DIP;
        (top..top + TRAY_MENU_ROW_DIP).contains(&y_dip)
    })
}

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
                hCursor: LoadCursorW(None, IDC_ARROW)?,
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
                TRAY_MENU_W_DIP as i32,
                TRAY_MENU_H_DIP as i32,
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

    pub fn hide(&self) {
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub fn show_near_cursor(&self) {
        unsafe {
            enable_win11_acrylic_round(self.hwnd, is_system_dark_taskbar());
            self.state.borrow_mut().hover_idx = None;
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let (mon_rc, mon_scale) = monitor_rect_and_scale_at(pt);
            let scale = if mon_scale > 0.0 {
                mon_scale
            } else {
                get_window_dpi_scale(self.hwnd)
            };
            let px_w = (TRAY_MENU_W_DIP * scale).ceil() as i32;
            let px_h = (TRAY_MENU_H_DIP * scale).ceil() as i32;

            // 以鼠标点击位置作为菜单的最左下角，向右上方展开并钳制在光标所在显示器内
            let (dst_x, dst_y) = clamp_flyout_origin(pt.x, pt.y - px_h, px_w, px_h, mon_rc);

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

                for (idx, label) in TRAY_MENU_LABELS.iter().enumerate() {
                    let top = TRAY_MENU_PADDING_DIP + idx as f32 * TRAY_MENU_ROW_DIP;
                    let bottom = top + TRAY_MENU_ROW_DIP;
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
                let hit = tray_menu_row(ly);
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
            let action = match tray_menu_row(ly) {
                Some(0) => Some(state_rc.borrow().on_open_main.clone()),
                Some(1) => Some(state_rc.borrow().on_quit.clone()),
                _ => None,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DeviceCategory, SHORT_OFFLINE_SECS};

    fn make_dev(online: bool, last_seen_online_ts: Option<u64>) -> DeviceBattery {
        DeviceBattery {
            id: "dev_1".to_string(),
            name: "Test Mouse".to_string(),
            category: DeviceCategory::Mouse,
            percentage: Some(80),
            charging: false,
            online,
            connection: "2.4G 无线".to_string(),
            last_seen_online_ts,
        }
    }

    #[test]
    fn flyout_expands_offline_by_default_only_when_short_offline_exists() {
        let now = 1_700_100_000;
        assert!(!should_expand_offline_by_default(
            &[make_dev(true, Some(now))],
            now
        ));
        assert!(!should_expand_offline_by_default(
            &[
                make_dev(true, Some(now)),
                make_dev(false, Some(now - SHORT_OFFLINE_SECS - 1)),
                make_dev(false, None),
            ],
            now
        ));
        assert!(should_expand_offline_by_default(
            &[
                make_dev(true, Some(now)),
                make_dev(false, Some(now - 120)),
            ],
            now
        ));
        assert!(should_expand_offline_by_default(
            &[make_dev(false, Some(now - SHORT_OFFLINE_SECS))],
            now
        ));
    }

    #[test]
    fn settings_layout_shifts_when_taskbar_hidden_and_hit_tests_monitors_and_style_cards() {
        let monitors = vec![
            MonitorOption {
                config_value: None,
                device_name: r"\\.\DISPLAY1".to_string(),
                label: "主屏".to_string(),
                is_primary: true,
                has_taskbar: true,
                mon_left: 0,
                mon_top: 0,
            },
            MonitorOption {
                config_value: Some(r"\\.\DISPLAY5".to_string()),
                device_name: r"\\.\DISPLAY5".to_string(),
                label: "副屏 (左)".to_string(),
                is_primary: false,
                has_taskbar: true,
                mon_left: -1920,
                mon_top: 0,
            },
            MonitorOption {
                config_value: Some(r"\\.\DISPLAY2".to_string()),
                device_name: r"\\.\DISPLAY2".to_string(),
                label: "副屏 (右)".to_string(),
                is_primary: false,
                has_taskbar: false,
                mon_left: 1920,
                mon_top: 0,
            },
        ];

        let normal = SettingsLayout::compute(false, monitors.len());
        assert!(normal.banner_rect.is_none());
        assert_eq!(normal.total_h, 396.0);
        assert_eq!(
            style_card_at(STYLE_CARD_H_L + 10.0, normal.style_row_top + 10.0, &normal),
            Some(BatteryBarStyle::Horizontal)
        );
        assert_eq!(
            style_card_at(STYLE_CARD_V_L + 10.0, normal.style_row_top + 10.0, &normal),
            Some(BatteryBarStyle::Vertical)
        );
        // 屏幕按钮命中：有任务栏的屏幕可选，无任务栏的副屏禁用不可选
        let m0 = normal.monitor_button_rect(0);
        let m1 = normal.monitor_button_rect(1);
        let m2 = normal.monitor_button_rect(2);
        assert_eq!(normal.monitor_at(m0.left + 5.0, m0.top + 5.0, &monitors, true), Some(0));
        assert_eq!(normal.monitor_at(m1.left + 5.0, m1.top + 5.0, &monitors, true), Some(1));
        assert_eq!(normal.monitor_at(m2.left + 5.0, m2.top + 5.0, &monitors, true), None);
        // 任务栏隐藏时全部屏幕选项禁用
        assert_eq!(normal.monitor_at(m0.left + 5.0, m0.top + 5.0, &monitors, false), None);

        // 4 块屏幕自动换行到第 2 行，总高度增加 32 DIP
        let four_mon = SettingsLayout::compute(false, 4);
        assert_eq!(four_mon.total_h - normal.total_h, 32.0);
        let row2 = four_mon.monitor_button_rect(3);
        assert_eq!(row2.top - four_mon.monitor_button_rect(0).top, 32.0);

        let hidden = SettingsLayout::compute(true, monitors.len());
        assert!(hidden.banner_rect.is_some());
        assert_eq!(hidden.total_h, 432.0);
        assert_eq!(hidden.style_row_top - normal.style_row_top, 36.0);
        assert_eq!(hidden.toggle_merge_y - normal.toggle_merge_y, 36.0);
        let button = hidden.warning_button_rect(2);
        assert_eq!(hidden.battery_warning_at(button.left + 1.0, button.top + 1.0, true),
            Some(BatteryWarningControl::Threshold(20)));
        assert!(hidden.battery_warning_at(button.left + 1.0, button.top + 1.0, false).is_none());
        assert_eq!(
            style_card_at(STYLE_CARD_H_L + 10.0, normal.style_row_top + 10.0, &hidden),
            None
        );
        assert_eq!(
            style_card_at(STYLE_CARD_V_L + 10.0, hidden.style_row_top + 10.0, &hidden),
            Some(BatteryBarStyle::Vertical)
        );

        // 状态提示文案测试
        assert_eq!(
            monitor_section_label(&monitors[..2], None),
            "显示屏幕"
        );
        assert_eq!(
            monitor_section_label(&monitors, None),
            "显示屏幕（无任务栏的副屏不可选）"
        );
        assert_eq!(
            monitor_section_label(&monitors, Some(r"\\.\DISPLAY2")),
            "显示屏幕（该屏无任务栏，暂显主屏）"
        );
        assert_eq!(
            monitor_section_label(&monitors, Some(r"\\.\DISPLAY9")),
            "显示屏幕（已选未连接，暂显主屏）"
        );
    }

    #[test]
    fn format_device_percentage_text_hides_battery_for_long_offline() {
        let now = 1_700_100_000;

        let mut online_charging = make_dev(true, Some(now));
        online_charging.charging = true;
        assert_eq!(format_device_percentage_text(&online_charging, now), "⚡80%");

        let online_plain = make_dev(true, Some(now));
        assert_eq!(format_device_percentage_text(&online_plain, now), "80%");

        let mut online_unknown = make_dev(true, Some(now));
        online_unknown.percentage = None;
        assert_eq!(format_device_percentage_text(&online_unknown, now), "--%");

        let short_offline = make_dev(false, Some(now - SHORT_OFFLINE_SECS));
        assert_eq!(format_device_percentage_text(&short_offline, now), "80%");

        let long_offline = make_dev(false, Some(now - SHORT_OFFLINE_SECS - 1));
        assert_eq!(format_device_percentage_text(&long_offline, now), "--%");

        let never_seen = make_dev(false, None);
        assert_eq!(format_device_percentage_text(&never_seen, now), "--%");
    }

    #[test]
    fn clamp_flyout_origin_supports_negative_secondary_monitor_coords() {
        let left_mon = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        // 左侧副屏左下角弹出的浮窗应保留在 [-1912, -px_w-8] 内，不被甩回主屏
        assert_eq!(
            clamp_flyout_origin(-1912, 700, 316, 280, left_mon),
            (-1912, 700)
        );
        // 贴边时自动钳制在左侧副屏工作区留白边界内
        assert_eq!(
            clamp_flyout_origin(-1950, -20, 316, 280, left_mon),
            (-1912, 8)
        );
        assert_eq!(
            clamp_flyout_origin(-100, 950, 316, 280, left_mon),
            (-324, 792)
        );

        let top_mon = RECT {
            left: 0,
            top: -1080,
            right: 1920,
            bottom: 0,
        };
        assert_eq!(
            clamp_flyout_origin(8, -340, 316, 280, top_mon),
            (8, -340)
        );
    }

    #[test]
    fn tray_menu_has_only_device_list_and_quit_rows() {
        assert_eq!(TRAY_MENU_LABELS, ["设备列表", "退出应用"]);
        assert_eq!(TRAY_MENU_H_DIP, 76.0);
        assert_eq!(tray_menu_row(5.9), None);
        assert_eq!(tray_menu_row(6.0), Some(0));
        assert_eq!(tray_menu_row(37.9), Some(0));
        assert_eq!(tray_menu_row(38.0), Some(1));
        assert_eq!(tray_menu_row(69.9), Some(1));
        assert_eq!(tray_menu_row(70.0), None);
    }
}
