use crate::config::{AppConfig, DeviceBattery, DeviceCategory};
use crate::ui::d2d::{
    battery_accent_color, draw_category_icon, draw_chevron_up, draw_text,
    enable_win11_acrylic_round, fill_rounded, get_system_accent_color, get_window_dpi_scale,
    is_system_dark_taskbar, measure_text_width, paint_d2d_to_hwnd, rgba, D2dResources,
    LayeredSurface,
};
use std::cell::RefCell;
use std::rc::Rc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, FindWindowW, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, IsWindowVisible, KillTimer,
    RegisterClassExW, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, HTCLIENT, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, WM_CREATE, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCHITTEST, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_TOOLTIP_DELAY: usize = 3001;

#[derive(Clone, PartialEq, Eq)]
pub struct DockSlot {
    pub category: DeviceCategory,
    pub items: Vec<DeviceBattery>,
}

pub fn build_tooltip_lines(slot: &DockSlot) -> Vec<String> {
    slot.items
        .iter()
        .map(|dev| match dev.percentage {
            Some(p) => format!("{} {}%", dev.name, p),
            None => format!("{} --%", dev.name),
        })
        .collect()
}

struct TooltipState {
    d2d: Rc<D2dResources>,
    lines: Vec<String>,
    dark: bool,
}

struct DockTooltip {
    hwnd: HWND,
    state: Rc<RefCell<TooltipState>>,
}

impl DockTooltip {
    fn new(d2d: Rc<D2dResources>) -> windows::core::Result<Self> {
        unsafe {
            let hinstance = GetModuleHandleW(None)?;
            let class_name = to_wide("BatteryDockSlotTooltip");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(tooltip_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let state = Rc::new(RefCell::new(TooltipState {
                d2d,
                lines: Vec::new(),
                dark: is_system_dark_taskbar(),
            }));
            let ptr = Rc::into_raw(state.clone());
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TRANSPARENT,
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                8,
                600,
                160,
                32,
                None,
                None,
                hinstance,
                Some(ptr as *const _),
            )?;
            enable_win11_acrylic_round(hwnd, is_system_dark_taskbar());
            Ok(Self { hwnd, state })
        }
    }

    fn is_visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd).as_bool() }
    }

    fn hide(&self) {
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    fn show_for_slot(
        &self,
        slot_left_px: i32,
        slot_w_px: i32,
        dock_top_px: i32,
        dock_hwnd: HWND,
        lines: Vec<String>,
        dark: bool,
    ) {
        if lines.is_empty() {
            self.hide();
            return;
        }
        let scale = get_window_dpi_scale(self.hwnd);
        let pad_x = 10.0_f32;
        let pad_y = 6.0_f32;
        let line_h = 20.0_f32;
        let (w_dip, h_dip) = {
            let mut st = self.state.borrow_mut();
            st.lines = lines;
            st.dark = dark;
            let max_w = st
                .lines
                .iter()
                .map(|line| measure_text_width(&st.d2d, &st.d2d.text_12, line, 280.0))
                .fold(0.0_f32, f32::max);
            let w = (max_w + pad_x * 2.0).ceil().clamp(64.0, 304.0);
            let h = (pad_y * 2.0 + (st.lines.len() as f32) * line_h).ceil();
            (w, h)
        };

        let px_w = (w_dip * scale).ceil() as i32;
        let px_h = (h_dip * scale).ceil() as i32;
        let center_x = slot_left_px + slot_w_px / 2;
        let mut dst_x = center_x - px_w / 2;
        let mut dst_y = dock_top_px - px_h - (8.0 * scale) as i32;

        unsafe {
            let mon = MonitorFromWindow(dock_hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(mon, &mut mi).as_bool() {
                let min_x = mi.rcMonitor.left + 8;
                let max_x = (mi.rcMonitor.right - px_w - 8).max(min_x);
                dst_x = dst_x.clamp(min_x, max_x);
                dst_y = dst_y.max(mi.rcMonitor.top + 8);
            } else {
                dst_x = dst_x.max(8);
                dst_y = dst_y.max(8);
            }

            enable_win11_acrylic_round(self.hwnd, dark);
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                dst_x,
                dst_y,
                px_w,
                px_h,
                SWP_NOACTIVATE,
            );
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }
}

unsafe extern "system" fn tooltip_wnd_proc(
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
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<TooltipState>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state_rc = &*ptr;

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let (d2d, lines, dark) = {
                let st = state_rc.borrow();
                (st.d2d.clone(), st.lines.clone(), st.dark)
            };
            paint_d2d_to_hwnd(hwnd, &d2d, |rt, w_dip, _h_dip| {
                let text_col = if dark {
                    rgba(243, 243, 243, 0.95)
                } else {
                    rgba(24, 24, 24, 0.95)
                };
                let Ok(txt_b) = rt.CreateSolidColorBrush(&text_col, None) else { return; };

                let pad_x = 10.0_f32;
                let line_h = 20.0_f32;
                let mut y = 6.0_f32;
                for line in &lines {
                    draw_text(
                        rt,
                        &d2d.text_12,
                        line,
                        D2D_RECT_F {
                            left: pad_x,
                            top: y,
                            right: w_dip - pad_x,
                            bottom: y + line_h,
                        },
                        &txt_b,
                        0,
                    );
                    y += line_h;
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub struct DockState {
    pub hwnd: HWND,
    pub d2d: Rc<D2dResources>,
    pub slots: Vec<DockSlot>,
    pub total_devices: usize,
    pub has_more: bool,
    pub hover_idx: Option<usize>, // 0..slots.len() for slots, slots.len() for more btn
    pub tracking_mouse: bool,
    pub last_dark: bool,
    pub use_system_accent: bool,
    pub last_accent_rgb: (u8, u8, u8),
    pub has_rendered: bool,
    pub on_open_all: Rc<dyn Fn()>,
    #[allow(dead_code)]
    pub on_refresh: Rc<dyn Fn()>,
    pub is_flyout_open: Rc<dyn Fn() -> bool>,
    tooltip: DockTooltip,
    pub dock_rect_screen: RECT,
}

fn slot_screen_rect(st: &DockState, idx: usize, scale: f32) -> Option<(i32, i32)> {
    let slot_w = 96.0_f32;
    let gap = 4.0_f32;
    let pad_x = 4.0_f32;
    if idx < st.slots.len() {
        let left_dip = pad_x + (idx as f32) * (slot_w + gap);
        return Some((
            st.dock_rect_screen.left + (left_dip * scale).round() as i32,
            (slot_w * scale).round() as i32,
        ));
    }
    if st.has_more && idx == st.slots.len() {
        let left_dip = pad_x + (st.slots.len() as f32) * (slot_w + gap);
        return Some((
            st.dock_rect_screen.left + (left_dip * scale).round() as i32,
            (28.0 * scale).round() as i32,
        ));
    }
    None
}

fn sync_tooltip_for_hover(st: &DockState, idx: usize) {
    let scale = get_window_dpi_scale(st.hwnd);
    let Some((slot_left, slot_w)) = slot_screen_rect(st, idx, scale) else {
        st.tooltip.hide();
        return;
    };
    let lines = if idx < st.slots.len() {
        build_tooltip_lines(&st.slots[idx])
    } else if st.has_more && idx == st.slots.len() {
        vec![format!("查看全部 {} 个设备", st.total_devices)]
    } else {
        st.tooltip.hide();
        return;
    };
    st.tooltip.show_for_slot(
        slot_left,
        slot_w,
        st.dock_rect_screen.top,
        st.hwnd,
        lines,
        st.last_dark,
    );
}

pub struct DockWindow {
    pub hwnd: HWND,
    state: Rc<RefCell<DockState>>,
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

impl DockWindow {
    pub fn new(
        d2d: Rc<D2dResources>,
        on_open_all: Rc<dyn Fn()>,
        on_refresh: Rc<dyn Fn()>,
        is_flyout_open: Rc<dyn Fn() -> bool>,
    ) -> windows::core::Result<Self> {
        unsafe {
            let hinstance = GetModuleHandleW(None)?;
            let class_name = to_wide("BatteryDockTaskbarOverlay");

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(dock_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let tooltip = DockTooltip::new(d2d.clone())?;
            let state = Rc::new(RefCell::new(DockState {
                hwnd: HWND::default(),
                d2d,
                slots: Vec::new(),
                total_devices: 0,
                has_more: false,
                hover_idx: None,
                tracking_mouse: false,
                last_dark: false,
                use_system_accent: true,
                last_accent_rgb: (0, 0, 0),
                has_rendered: false,
                on_open_all,
                on_refresh,
                is_flyout_open,
                tooltip,
                dock_rect_screen: RECT::default(),
            }));

            let taskbar_name = to_wide("Shell_TrayWnd");
            let tray_owner = FindWindowW(PCWSTR(taskbar_name.as_ptr()), PCWSTR::null()).ok();
            let ptr = Rc::into_raw(state.clone());
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                8,
                1000,
                220,
                40,
                tray_owner.unwrap_or_default(),
                None,
                hinstance,
                Some(ptr as *const _),
            )?;
            state.borrow_mut().hwnd = hwnd;

            Ok(Self { hwnd, state })
        }
    }

    pub fn update_devices(&self, devices: &[DeviceBattery], cfg: &AppConfig) {
        // Dock 栏目仅展示当前活跃（在线）的外设
        let filtered: Vec<DeviceBattery> = devices
            .iter()
            .filter(|d| d.online)
            .cloned()
            .collect();

        let total_devices = filtered.len();
        let mut slots: Vec<DockSlot> = Vec::new();

        if cfg.merge_same_category {
            for dev in &filtered {
                if let Some(slot) = slots.iter_mut().find(|s| s.category == dev.category) {
                    slot.items.push(dev.clone());
                } else {
                    slots.push(DockSlot {
                        category: dev.category,
                        items: vec![dev.clone()],
                    });
                }
            }
        } else {
            for dev in &filtered {
                slots.push(DockSlot {
                    category: dev.category,
                    items: vec![dev.clone()],
                });
            }
        }

        let has_more = total_devices > 4 || slots.len() > 4;
        if slots.len() > 4 {
            slots.truncate(4);
        }

        let dark = is_system_dark_taskbar();
        let accent_rgb = if cfg.use_system_accent {
            let c = get_system_accent_color(dark);
            (
                (c.r * 255.0).round() as u8,
                (c.g * 255.0).round() as u8,
                (c.b * 255.0).round() as u8,
            )
        } else {
            (0, 0, 0)
        };
        {
            let mut st = self.state.borrow_mut();
            if st.has_rendered
                && st.slots == slots
                && st.has_more == has_more
                && st.last_dark == dark
                && st.use_system_accent == cfg.use_system_accent
                && st.last_accent_rgb == accent_rgb
            {
                return;
            }
            st.slots = slots;
            st.total_devices = total_devices;
            st.has_more = has_more;
            st.last_dark = dark;
            st.use_system_accent = cfg.use_system_accent;
            st.last_accent_rgb = accent_rgb;
            st.has_rendered = true;
        }
        self.render_and_position();
        let (tip_visible, hover_idx, is_open_cb) = {
            let st = self.state.borrow();
            (
                st.tooltip.is_visible(),
                st.hover_idx,
                st.is_flyout_open.clone(),
            )
        };
        if tip_visible {
            if let Some(idx) = hover_idx.filter(|_| !is_open_cb()) {
                sync_tooltip_for_hover(&self.state.borrow(), idx);
            } else {
                self.state.borrow().tooltip.hide();
            }
        }
    }

    pub fn tick_visibility_and_position(&self) {
        unsafe {
            let taskbar_name = to_wide("Shell_TrayWnd");
            let Ok(tray) = FindWindowW(PCWSTR(taskbar_name.as_ptr()), PCWSTR::null()) else {
                return;
            };
            if tray.is_invalid() {
                return;
            }

            if !IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                self.render_and_position();
            }

            // 检测前台窗口是否为全屏游戏/视频（排除桌面 Progman/WorkerW 与任务栏）
            let fg = GetForegroundWindow();
            let mut is_fullscreen = false;
            if !fg.is_invalid() && fg != self.hwnd && fg != tray {
                let mut cls = [0u16; 64];
                let len = GetClassNameW(fg, &mut cls) as usize;
                let cls_name = String::from_utf16_lossy(&cls[..len]);
                if cls_name != "Progman"
                    && cls_name != "WorkerW"
                    && cls_name != "Shell_TrayWnd"
                {
                    let mut wrc = RECT::default();
                    if GetWindowRect(fg, &mut wrc).is_ok() {
                        let mon = MonitorFromWindow(fg, MONITOR_DEFAULTTOPRIMARY);
                        let mut mi = MONITORINFO {
                            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                            ..Default::default()
                        };
                        if GetMonitorInfoW(mon, &mut mi).as_bool() {
                            if wrc.left <= mi.rcMonitor.left
                                && wrc.top <= mi.rcMonitor.top
                                && wrc.right >= mi.rcMonitor.right
                                && wrc.bottom >= mi.rcMonitor.bottom
                            {
                                is_fullscreen = true;
                            }
                        }
                    }
                }
            }

            if is_fullscreen {
                // 全屏游戏时取消置顶让出画面，使游戏窗口自然覆盖在 Dock 之上
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND_NOTOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            } else {
                // 正常桌面/窗口模式下保持在任务栏之上
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }

    pub fn dock_rect(&self) -> RECT {
        self.state.borrow().dock_rect_screen
    }

    pub fn render_and_position(&self) {
        let st = self.state.borrow();
        let scale = get_window_dpi_scale(self.hwnd);

        let slot_w_dip = 96.0_f32;
        let slot_gap_dip = 4.0_f32;
        let more_w_dip = if st.has_more { 28.0_f32 } else { 0.0_f32 };
        let pad_x_dip = 4.0_f32;
        let h_dip = 40.0_f32;

        let count = st.slots.len();
        let w_dip = if count == 0 {
            1.0_f32
        } else {
            pad_x_dip * 2.0
                + (count as f32) * slot_w_dip
                + ((count.saturating_sub(1)) as f32) * slot_gap_dip
                + if st.has_more { slot_gap_dip + more_w_dip } else { 0.0 }
        };

        let px_w = (w_dip * scale).ceil().max(4.0) as i32;
        let px_h = (h_dip * scale).ceil() as i32;

        // 定位到任务栏左下角
        let (dst_x, dst_y) = unsafe {
            let taskbar_name = to_wide("Shell_TrayWnd");
            if let Ok(tray) = FindWindowW(PCWSTR(taskbar_name.as_ptr()), PCWSTR::null()) {
                let mut rc = RECT::default();
                if GetWindowRect(tray, &mut rc).is_ok() {
                    let tray_h = rc.bottom - rc.top;
                    let x = rc.left + (8.0 * scale) as i32;
                    let y = rc.top + (tray_h - px_h) / 2;
                    (x, y)
                } else {
                    (8, 1036)
                }
            } else {
                (8, 1036)
            }
        };

        drop(st);
        {
            let mut st_mut = self.state.borrow_mut();
            st_mut.dock_rect_screen = RECT {
                left: dst_x,
                top: dst_y,
                right: dst_x + px_w,
                bottom: dst_y + px_h,
            };
        }

        let st = self.state.borrow();
        let Some(surf) = LayeredSurface::new(px_w, px_h) else {
            return;
        };
        let dark = is_system_dark_taskbar();

        surf.draw_with_d2d(&st.d2d, scale, |rt| unsafe {
            if st.slots.is_empty() {
                return;
            }
            // 填充 alpha = 1/255 肉眼完全透明的底色，防止 Windows LayeredWindow 对 alpha=0 像素点击/悬停穿透
            if let Ok(hit_brush) = rt.CreateSolidColorBrush(&rgba(0, 0, 0, 0.005), None) {
                fill_rounded(rt, 0.0, 0.0, w_dip, h_dip, 4.0, &hit_brush);
            }
            let text_col = if dark {
                rgba(243, 243, 243, 0.94)
            } else {
                rgba(24, 24, 24, 0.94)
            };
            let dim_col = if dark {
                rgba(255, 255, 255, 0.42)
            } else {
                rgba(0, 0, 0, 0.42)
            };
            let track_col = if dark {
                rgba(255, 255, 255, 0.16)
            } else {
                rgba(0, 0, 0, 0.14)
            };
            let hover_col = if dark {
                rgba(255, 255, 255, 0.08)
            } else {
                rgba(0, 0, 0, 0.06)
            };

            let Ok(text_brush) = rt.CreateSolidColorBrush(&text_col, None) else { return; };
            let Ok(dim_brush) = rt.CreateSolidColorBrush(&dim_col, None) else { return; };
            let Ok(track_brush) = rt.CreateSolidColorBrush(&track_col, None) else { return; };
            let Ok(hover_brush) = rt.CreateSolidColorBrush(&hover_col, None) else { return; };

            let mut x = pad_x_dip;
            for (idx, slot) in st.slots.iter().enumerate() {
                if st.hover_idx == Some(idx) {
                    fill_rounded(rt, x, 2.0, x + slot_w_dip, h_dip - 2.0, 4.0, &hover_brush);
                }

                let primary = &slot.items[0];
                let is_any_online = slot.items.iter().any(|d| d.online || d.percentage.is_some());
                let icon_brush = if is_any_online { &text_brush } else { &dim_brush };

                // 左侧大图标（20x20，垂直居中）
                draw_category_icon(rt, slot.category, x + 8.0, (h_dip - 20.0) / 2.0, 20.0, icon_brush);

                // 右侧区域：上方百分比数字 + 下方上下堆叠的长细线（复刻图二结构）
                let right_x = x + 34.0;
                let right_end = x + slot_w_dip - 8.0;
                let line_w = right_end - right_x;

                let line_count = slot.items.len().min(3);
                let (txt_top, txt_bot, mut line_y, line_h, line_step) = match line_count {
                    1 => (6.0, 23.0, 26.5, 2.5, 4.5),
                    2 => (4.0, 20.0, 23.5, 2.5, 4.5),
                    _ => (3.0, 18.0, 21.0, 2.0, 4.0),
                };

                let pct_text = match primary.percentage {
                    Some(p) => {
                        if primary.charging {
                            format!("⚡{p}%")
                        } else {
                            format!("{p}%")
                        }
                    }
                    None => "--%".to_string(),
                };
                let pct_rect = D2D_RECT_F {
                    left: right_x,
                    top: txt_top,
                    right: right_end,
                    bottom: txt_bot,
                };
                let low_warn = slot
                    .items
                    .iter()
                    .any(|d| d.online && d.percentage.map(|p| p <= 15).unwrap_or(false));
                if low_warn {
                    let warn_col = if dark {
                        rgba(255, 153, 164, 1.0)
                    } else {
                        rgba(196, 43, 28, 1.0)
                    };
                    if let Ok(warn_brush) = rt.CreateSolidColorBrush(&warn_col, None) {
                        draw_text(rt, &st.d2d.text_13_bold, &pct_text, pct_rect, &warn_brush, 0);
                    }
                } else {
                    draw_text(rt, &st.d2d.text_13_bold, &pct_text, pct_rect, icon_brush, 0);
                }

                // 底部长细线：支持同品类多设备上下垂直堆叠
                for dev in slot.items.iter().take(3) {
                    fill_rounded(
                        rt,
                        right_x,
                        line_y,
                        right_end,
                        line_y + line_h,
                        line_h / 2.0,
                        &track_brush,
                    );
                    if let Some(pct) = dev.percentage {
                        let fill_w = (line_w * (pct as f32 / 100.0)).max(3.0);
                        let col = battery_accent_color(
                            Some(pct),
                            dev.charging,
                            dev.online,
                            dark,
                            st.use_system_accent,
                        );
                        if let Ok(acc_brush) = rt.CreateSolidColorBrush(&col, None) {
                            fill_rounded(
                                rt,
                                right_x,
                                line_y,
                                right_x + fill_w,
                                line_y + line_h,
                                line_h / 2.0,
                                &acc_brush,
                            );
                        }
                    }
                    line_y += line_step;
                }

                x += slot_w_dip + slot_gap_dip;
            }

            if st.has_more {
                let more_idx = st.slots.len();
                if st.hover_idx == Some(more_idx) {
                    fill_rounded(rt, x, 2.0, x + more_w_dip, h_dip - 2.0, 4.0, &hover_brush);
                }
                draw_chevron_up(rt, x + more_w_dip / 2.0, h_dip / 2.0, &text_brush);
            }
        });

        surf.present(self.hwnd, dst_x, dst_y);
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                dst_x,
                dst_y,
                px_w,
                px_h,
                SWP_NOACTIVATE,
            );
        }
    }
}

fn hit_test_slot(st: &DockState, x_px: i32, scale: f32) -> Option<usize> {
    let x = x_px as f32 / scale;
    let slot_w = 96.0_f32;
    let gap = 4.0_f32;
    let mut cur = 4.0_f32;
    for i in 0..st.slots.len() {
        if x >= cur && x <= cur + slot_w {
            return Some(i);
        }
        cur += slot_w + gap;
    }
    if st.has_more && x >= cur && x <= cur + 28.0 {
        return Some(st.slots.len());
    }
    None
}

unsafe extern "system" fn dock_wnd_proc(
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

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<DockState>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state_rc = &*ptr;

    match msg {
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        WM_MOUSEMOVE => {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let scale = get_window_dpi_scale(hwnd);
            let (changed, hit_now, is_open_cb, tip_visible) = {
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
                let rel_x = pt.x - st.dock_rect_screen.left;
                let hit = hit_test_slot(&st, rel_x, scale);
                let ch = hit != st.hover_idx;
                if ch {
                    st.hover_idx = hit;
                }
                (ch, hit, st.is_flyout_open.clone(), st.tooltip.is_visible())
            };
            if changed {
                let dummy = DockWindow {
                    hwnd,
                    state: Rc::from_raw(ptr),
                };
                dummy.render_and_position();
                std::mem::forget(dummy.state);

                if is_open_cb() || hit_now.is_none() {
                    let _ = KillTimer(hwnd, TIMER_TOOLTIP_DELAY);
                    state_rc.borrow().tooltip.hide();
                } else if let Some(idx) = hit_now {
                    if tip_visible {
                        sync_tooltip_for_hover(&state_rc.borrow(), idx);
                    } else {
                        let _ = SetTimer(hwnd, TIMER_TOOLTIP_DELAY, 220, None);
                    }
                }
            } else if tip_visible && is_open_cb() {
                let _ = KillTimer(hwnd, TIMER_TOOLTIP_DELAY);
                state_rc.borrow().tooltip.hide();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_TOOLTIP_DELAY {
                let _ = KillTimer(hwnd, TIMER_TOOLTIP_DELAY);
                let (hover_idx, is_open_cb) = {
                    let st = state_rc.borrow();
                    (st.hover_idx, st.is_flyout_open.clone())
                };
                if let Some(idx) = hover_idx {
                    if !is_open_cb() {
                        sync_tooltip_for_hover(&state_rc.borrow(), idx);
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let _ = KillTimer(hwnd, TIMER_TOOLTIP_DELAY);
            state_rc.borrow().tooltip.hide();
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
                let dummy = DockWindow {
                    hwnd,
                    state: Rc::from_raw(ptr),
                };
                dummy.render_and_position();
                std::mem::forget(dummy.state);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = KillTimer(hwnd, TIMER_TOOLTIP_DELAY);
            state_rc.borrow().tooltip.hide();
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let scale = get_window_dpi_scale(hwnd);
            let (hit, on_all) = {
                let st = state_rc.borrow();
                let rel_x = pt.x - st.dock_rect_screen.left;
                (hit_test_slot(&st, rel_x, scale), st.on_open_all.clone())
            };
            if hit.is_some() {
                on_all();
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_dev(name: &str, percentage: Option<u8>, charging: bool, online: bool) -> DeviceBattery {
        DeviceBattery {
            id: name.to_string(),
            name: name.to_string(),
            category: DeviceCategory::Mouse,
            percentage,
            charging,
            online,
            connection: "2.4G".to_string(),
        }
    }

    #[test]
    fn build_tooltip_lines_formats_plain_name_and_percentage_only() {
        let single_charging = DockSlot {
            category: DeviceCategory::Mouse,
            items: vec![make_dev("Razer Viper V3 Pro", Some(86), true, true)],
        };
        assert_eq!(
            build_tooltip_lines(&single_charging),
            vec!["Razer Viper V3 Pro 86%".to_string()]
        );

        let merged = DockSlot {
            category: DeviceCategory::Mouse,
            items: vec![
                make_dev("Razer Viper V3 Pro", Some(86), false, true),
                make_dev("G Pro X Superlight", Some(48), true, true),
                make_dev("Unknown Mouse", None, false, true),
            ],
        };
        assert_eq!(
            build_tooltip_lines(&merged),
            vec![
                "Razer Viper V3 Pro 86%".to_string(),
                "G Pro X Superlight 48%".to_string(),
                "Unknown Mouse --%".to_string(),
            ]
        );
    }
}
