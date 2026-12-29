use crate::config::{unix_now_secs, AppConfig, BatteryBarStyle, DeviceBattery, DeviceCategory};
use crate::ui::d2d::{
    app_accent_color, battery_accent_color, debug_log, detect_taskbar_registry_flags,
    draw_category_icon, draw_chevron_up, draw_text, enable_win11_acrylic_round, fill_rounded,
    get_monitor_dpi_scale, get_window_dpi_scale, is_system_dark_taskbar, is_taskbar_hidden,
    measure_text_width, paint_d2d_to_hwnd, rgba, D2dResources, LayeredSurface,
};
use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, InvalidateRect, MonitorFromWindow, HDC, HMONITOR,
    MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, FindWindowExW, FindWindowW, GetAncestor, GetClassNameW,
    GetForegroundWindow, GetLayeredWindowAttributes, GetTopWindow, GetWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, KillTimer, LoadCursorW,
    RegisterClassExW, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, CS_HREDRAW,
    CS_VREDRAW, GA_ROOTOWNER, GWLP_USERDATA, GWL_EXSTYLE, GW_HWNDNEXT, GW_HWNDPREV, GW_OWNER,
    HTCLIENT, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, IDC_ARROW, LAYERED_WINDOW_ATTRIBUTES_FLAGS,
    LWA_ALPHA, MONITORINFOF_PRIMARY, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SW_HIDE,
    SW_SHOWNOACTIVATE, WM_CREATE, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST,
    WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_TOOLTIP_DELAY: usize = 3001;
const FULLSCREEN_TOLERANCE_PX: i32 = 2;
const MIN_APP_INTERSECTION_PX: i32 = 16;

pub(crate) fn rect_covers_monitor(window: RECT, monitor: RECT, tolerance_px: i32) -> bool {
    if window.right <= window.left
        || window.bottom <= window.top
        || monitor.right <= monitor.left
        || monitor.bottom <= monitor.top
    {
        return false;
    }
    window.left <= monitor.left + tolerance_px
        && window.top <= monitor.top + tolerance_px
        && window.right >= monitor.right - tolerance_px
        && window.bottom >= monitor.bottom - tolerance_px
}

pub(crate) fn rect_meaningfully_intersects_monitor(window: RECT, monitor: RECT) -> bool {
    let left = window.left.max(monitor.left);
    let top = window.top.max(monitor.top);
    let right = window.right.min(monitor.right);
    let bottom = window.bottom.min(monitor.bottom);
    (right - left) >= MIN_APP_INTERSECTION_PX && (bottom - top) >= MIN_APP_INTERSECTION_PX
}

pub(crate) fn is_ignored_fullscreen_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TaskListThumbnailWnd"
            | "ForegroundStaging"
            | "Shell_InputSwitchTopLevelWindow"
            | "MultitaskingViewFrame"
            | "EdgeUiInputTopWndClass"
    )
}

fn is_overlay_ex_style(ex_style: u32, covers_monitor: bool) -> bool {
    (ex_style & (WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0)) != 0
        || (!covers_monitor && (ex_style & WS_EX_TOOLWINDOW.0) != 0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZOrderEntry {
    AppWindow {
        is_topmost: bool,
        covers_monitor: bool,
    },
    /// 桌面壳层（Progman / 承载 SHELLDLL_DefView 的 WorkerW）覆盖该显示器；其下方窗口被桌面遮挡
    DesktopBarrier,
}

/// 按 Z-order 从高到低传入同一显示器上的候选窗口与桌面屏障。
pub(crate) fn resolve_zorder_fullscreen(entries: &[ZOrderEntry]) -> bool {
    for &entry in entries {
        match entry {
            ZOrderEntry::DesktopBarrier => return false,
            ZOrderEntry::AppWindow {
                is_topmost,
                covers_monitor,
            } => {
                if covers_monitor {
                    return true;
                }
                if !is_topmost {
                    return false;
                }
            }
        }
    }
    false
}

pub(crate) fn is_rect_clearly_windowed(window: RECT, monitor: RECT) -> bool {
    let mw = monitor.right - monitor.left;
    let mh = monitor.bottom - monitor.top;
    let ww = window.right - window.left;
    let wh = window.bottom - window.top;
    if mw <= 0 || mh <= 0 || ww <= 0 || wh <= 0 {
        return false;
    }
    !rect_covers_monitor(window, monitor, FULLSCREEN_TOLERANCE_PX)
        && (ww * 10 < mw * 9 || wh * 10 < mh * 9 || window.bottom <= monitor.bottom - 24)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawMonitorInfo {
    pub device_name: String,
    pub is_primary: bool,
    pub has_taskbar: bool,
    pub rect: RECT,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorOption {
    /// None = 主屏（始终跟随系统主显示器）；Some(device_name) = 指定副屏设备名
    pub config_value: Option<String>,
    pub device_name: String,
    pub label: String,
    pub is_primary: bool,
    pub has_taskbar: bool,
    pub mon_left: i32,
    pub mon_top: i32,
}

fn secondary_direction_tag(primary: RECT, secondary: RECT) -> &'static str {
    let pri_cx = (primary.left as i64 + primary.right as i64) / 2;
    let pri_cy = (primary.top as i64 + primary.bottom as i64) / 2;
    let sec_cx = (secondary.left as i64 + secondary.right as i64) / 2;
    let sec_cy = (secondary.top as i64 + secondary.bottom as i64) / 2;
    let dx = sec_cx - pri_cx;
    let dy = sec_cy - pri_cy;
    if dx == 0 && dy == 0 {
        return "";
    }
    if dx.abs() >= dy.abs() {
        if dx < 0 {
            "左"
        } else {
            "右"
        }
    } else if dy < 0 {
        "上"
    } else {
        "下"
    }
}

pub fn build_monitor_options(raw: &[RawMonitorInfo]) -> Vec<MonitorOption> {
    let Some(primary) = raw.iter().find(|m| m.is_primary).or_else(|| raw.first()) else {
        return vec![MonitorOption {
            config_value: None,
            device_name: String::new(),
            label: "主屏".to_string(),
            is_primary: true,
            has_taskbar: false,
            mon_left: 0,
            mon_top: 0,
        }];
    };

    let mut options = Vec::with_capacity(raw.len());
    options.push(MonitorOption {
        config_value: None,
        device_name: primary.device_name.clone(),
        label: "主屏".to_string(),
        is_primary: true,
        has_taskbar: primary.has_taskbar,
        mon_left: primary.rect.left,
        mon_top: primary.rect.top,
    });

    let mut secondaries: Vec<&RawMonitorInfo> = raw
        .iter()
        .filter(|m| !std::ptr::eq(*m, primary))
        .collect();
    secondaries.sort_by(|a, b| {
        (a.rect.left, a.rect.top, a.device_name.as_str()).cmp(&(
            b.rect.left,
            b.rect.top,
            b.device_name.as_str(),
        ))
    });

    let dir_tags: Vec<&'static str> = secondaries
        .iter()
        .map(|m| secondary_direction_tag(primary.rect, m.rect))
        .collect();
    let all_dirs_unique = dir_tags.iter().enumerate().all(|(i, &tag)| {
        !tag.is_empty() && !dir_tags[..i].contains(&tag)
    });

    for (idx, sec) in secondaries.iter().enumerate() {
        let dir = dir_tags[idx];
        let label = if secondaries.len() == 1 {
            if dir.is_empty() {
                "副屏".to_string()
            } else {
                format!("副屏 ({dir})")
            }
        } else if all_dirs_unique {
            format!("副屏 {} ({dir})", idx + 1)
        } else {
            format!("副屏 {}", idx + 1)
        };
        options.push(MonitorOption {
            config_value: Some(sec.device_name.clone()),
            device_name: sec.device_name.clone(),
            label,
            is_primary: false,
            has_taskbar: sec.has_taskbar,
            mon_left: sec.rect.left,
            mon_top: sec.rect.top,
        });
    }

    options
}

pub fn is_monitor_option_selected(opt: &MonitorOption, preferred_monitor: Option<&str>) -> bool {
    match preferred_monitor.map(str::trim).filter(|s| !s.is_empty()) {
        None => opt.config_value.is_none(),
        Some(pref) => match opt.config_value.as_deref() {
            Some(dev) => dev.eq_ignore_ascii_case(pref),
            None => !opt.device_name.is_empty() && opt.device_name.eq_ignore_ascii_case(pref),
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TaskbarCandidate {
    pub hwnd_key: isize,
    pub device_name: String,
    pub is_primary: bool,
    pub visible: bool,
    pub fullscreen_covered: bool,
    pub mon_left: i32,
    pub mon_top: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisibilityTickResult {
    pub is_fullscreen: bool,
    pub newly_entered_fullscreen: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DockPlacement {
    OnTaskbar { hwnd_key: isize, is_primary: bool },
    HiddenByFullscreen,
    NoTaskbar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ForegroundMonitorRelation {
    OnThisMonitor { clearly_windowed: bool },
    OnOtherMonitor,
    /// 无有效前台窗口（如独占 D3D 切换分辨率/显示模式的瞬态）
    NoForegroundWindow,
    /// 前台为系统壳层（任务栏/桌面）或本应用浮窗，不应仅凭 QUNS 误判主屏全屏
    ShellOrOwnWindow,
}

pub(crate) fn resolve_monitor_fullscreen(
    is_primary: bool,
    quns_d3d_fullscreen: bool,
    fg_relation: ForegroundMonitorRelation,
    fg_is_fullscreen: bool,
    covered_on_monitor: bool,
) -> bool {
    if fg_is_fullscreen || covered_on_monitor {
        return true;
    }
    if quns_d3d_fullscreen {
        return match fg_relation {
            ForegroundMonitorRelation::OnThisMonitor { clearly_windowed } => !clearly_windowed,
            ForegroundMonitorRelation::OnOtherMonitor => false,
            ForegroundMonitorRelation::NoForegroundWindow => is_primary,
            ForegroundMonitorRelation::ShellOrOwnWindow => false,
        };
    }
    false
}

fn select_target_candidate_index(
    candidates: &[TaskbarCandidate],
    preferred_monitor: Option<&str>,
) -> Option<usize> {
    if let Some(pref) = preferred_monitor.map(str::trim).filter(|s| !s.is_empty()) {
        candidates
            .iter()
            .position(|c| c.visible && c.device_name.eq_ignore_ascii_case(pref))
            .or_else(|| candidates.iter().position(|c| c.is_primary && c.visible))
    } else {
        candidates.iter().position(|c| c.is_primary && c.visible)
    }
}

pub(crate) fn resolve_dock_placement(
    candidates: &[TaskbarCandidate],
    preferred_monitor: Option<&str>,
) -> DockPlacement {
    let Some(idx) = select_target_candidate_index(candidates, preferred_monitor) else {
        return DockPlacement::NoTaskbar;
    };
    let chosen = &candidates[idx];
    if chosen.fullscreen_covered {
        DockPlacement::HiddenByFullscreen
    } else {
        DockPlacement::OnTaskbar {
            hwnd_key: chosen.hwnd_key,
            is_primary: chosen.is_primary,
        }
    }
}

fn window_visual_rect(hwnd: HWND) -> Option<RECT> {
    unsafe {
        let mut rc = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rc as *mut _ as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
        {
            return Some(rc);
        }
        GetWindowRect(hwnd, &mut rc).is_ok().then_some(rc)
    }
}

fn is_window_cloaked(hwnd: HWND) -> bool {
    unsafe {
        let mut cloaked: u32 = 0;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
    }
}

fn read_window_class_name(hwnd: HWND) -> String {
    unsafe {
        let mut cls = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut cls) as usize;
        String::from_utf16_lossy(&cls[..len])
    }
}

fn is_own_process_window(hwnd: HWND, own_pid: u32) -> bool {
    unsafe {
        if hwnd.is_invalid() {
            return false;
        }
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid == own_pid
    }
}

fn is_desktop_barrier_window(hwnd: HWND, cls_name: &str, wrc: RECT, mon_rc: RECT) -> bool {
    if !rect_covers_monitor(wrc, mon_rc, FULLSCREEN_TOLERANCE_PX) {
        return false;
    }
    if cls_name == "Progman" {
        return true;
    }
    if cls_name == "WorkerW" {
        let def_view = to_wide("SHELLDLL_DefView");
        return unsafe {
            FindWindowExW(hwnd, HWND::default(), PCWSTR(def_view.as_ptr()), PCWSTR::null())
                .is_ok_and(|h| !h.is_invalid())
        };
    }
    false
}

fn is_zero_alpha_layered(hwnd: HWND, ex_style: u32) -> bool {
    if (ex_style & WS_EX_LAYERED.0) == 0 {
        return false;
    }
    unsafe {
        let mut alpha: u8 = 255;
        let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
        GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)).is_ok()
            && (flags.0 & LWA_ALPHA.0) != 0
            && alpha == 0
    }
}

fn has_fullscreen_owner_on_monitor(
    hwnd: HWND,
    tray: HWND,
    own_pid: u32,
    tray_mon: HMONITOR,
    mon_rc: RECT,
) -> bool {
    unsafe {
        let mut cur = hwnd;
        for _ in 0..8 {
            let mut next = GetWindow(cur, GW_OWNER).unwrap_or_default();
            if next.is_invalid() || next == cur {
                let ga = GetAncestor(cur, GA_ROOTOWNER);
                if !ga.is_invalid() && ga != cur {
                    next = ga;
                } else {
                    break;
                }
            }
            if is_fullscreen_window_on_monitor(next, tray, own_pid, tray_mon, mon_rc) {
                return true;
            }
            cur = next;
        }
        false
    }
}

fn inspect_zorder_entry_impl(
    hwnd: HWND,
    tray: HWND,
    own_pid: u32,
    tray_mon: HMONITOR,
    mon_rc: RECT,
    check_root_owner: bool,
) -> Option<ZOrderEntry> {
    unsafe {
        if hwnd.is_invalid()
            || hwnd == tray
            || is_own_process_window(hwnd, own_pid)
            || !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || is_window_cloaked(hwnd)
        {
            return None;
        }
        let cls_name = read_window_class_name(hwnd);
        let wrc = window_visual_rect(hwnd)?;
        if wrc.right <= wrc.left || wrc.bottom <= wrc.top {
            return None;
        }
        if is_desktop_barrier_window(hwnd, &cls_name, wrc, mon_rc) {
            return Some(ZOrderEntry::DesktopBarrier);
        }
        if is_ignored_fullscreen_class(&cls_name) {
            return None;
        }
        let covers = rect_covers_monitor(wrc, mon_rc, FULLSCREEN_TOLERANCE_PX);
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if is_zero_alpha_layered(hwnd, ex_style) || is_overlay_ex_style(ex_style, covers) {
            return None;
        }
        if !covers {
            if !rect_meaningfully_intersects_monitor(wrc, mon_rc)
                || MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) != tray_mon
            {
                return None;
            }
            if check_root_owner
                && has_fullscreen_owner_on_monitor(hwnd, tray, own_pid, tray_mon, mon_rc)
            {
                return Some(ZOrderEntry::AppWindow {
                    is_topmost: (ex_style & WS_EX_TOPMOST.0) != 0,
                    covers_monitor: true,
                });
            }
        }
        Some(ZOrderEntry::AppWindow {
            is_topmost: (ex_style & WS_EX_TOPMOST.0) != 0,
            covers_monitor: covers,
        })
    }
}

fn inspect_zorder_entry(
    hwnd: HWND,
    tray: HWND,
    own_pid: u32,
    tray_mon: HMONITOR,
    mon_rc: RECT,
) -> Option<ZOrderEntry> {
    inspect_zorder_entry_impl(hwnd, tray, own_pid, tray_mon, mon_rc, true)
}

fn is_fullscreen_window_on_monitor(
    hwnd: HWND,
    tray: HWND,
    own_pid: u32,
    tray_mon: HMONITOR,
    mon_rc: RECT,
) -> bool {
    matches!(
        inspect_zorder_entry_impl(hwnd, tray, own_pid, tray_mon, mon_rc, false),
        Some(ZOrderEntry::AppWindow {
            covers_monitor: true,
            ..
        })
    )
}

fn get_monitor_info_ex(mon: HMONITOR) -> Option<(String, bool, RECT)> {
    unsafe {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(mon, &mut info.monitorInfo as *mut MONITORINFO).as_bool() {
            return None;
        }
        let len = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let device_name = String::from_utf16_lossy(&info.szDevice[..len]);
        let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
        Some((device_name, is_primary, info.monitorInfo.rcMonitor))
    }
}

unsafe extern "system" fn enum_monitors_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _rc: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let out = &mut *(lparam.0 as *mut Vec<(HMONITOR, String, bool, RECT)>);
    if let Some((device_name, is_primary, rect)) = get_monitor_info_ex(hmon) {
        out.push((hmon, device_name, is_primary, rect));
    }
    BOOL(1)
}

fn is_taskbar_hwnd_visible(tray: HWND) -> bool {
    unsafe {
        let mut rc = RECT::default();
        !tray.is_invalid()
            && IsWindowVisible(tray).as_bool()
            && GetWindowRect(tray, &mut rc).is_ok()
            && rc.right > rc.left
            && rc.bottom > rc.top
    }
}

pub fn enumerate_monitor_options() -> Vec<MonitorOption> {
    unsafe {
        let mut taskbar_monitors: Vec<HMONITOR> = Vec::new();
        let primary_name = to_wide("Shell_TrayWnd");
        if let Ok(primary_tray) = FindWindowW(PCWSTR(primary_name.as_ptr()), PCWSTR::null()) {
            if is_taskbar_hwnd_visible(primary_tray) {
                taskbar_monitors.push(MonitorFromWindow(primary_tray, MONITOR_DEFAULTTONEAREST));
            }
        }
        for sec_tray in enumerate_secondary_taskbars() {
            if is_taskbar_hwnd_visible(sec_tray) {
                taskbar_monitors.push(MonitorFromWindow(sec_tray, MONITOR_DEFAULTTONEAREST));
            }
        }

        let mut raw_list: Vec<(HMONITOR, String, bool, RECT)> = Vec::new();
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(enum_monitors_proc),
            LPARAM(&mut raw_list as *mut _ as isize),
        );

        let raw: Vec<RawMonitorInfo> = raw_list
            .into_iter()
            .map(|(hmon, device_name, is_primary, rect)| RawMonitorInfo {
                device_name,
                is_primary,
                has_taskbar: taskbar_monitors.contains(&hmon),
                rect,
            })
            .collect();
        build_monitor_options(&raw)
    }
}

fn enumerate_secondary_taskbars() -> Vec<HWND> {
    unsafe {
        let mut list = Vec::new();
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
            if next.is_invalid() || list.contains(&next) {
                break;
            }
            list.push(next);
            cur = next;
        }
        list
    }
}

#[derive(Clone, Copy)]
enum ForegroundKind {
    None,
    ShellOrOwn,
    App(HMONITOR),
}

#[allow(clippy::too_many_arguments)]
fn detect_fullscreen_for_taskbar(
    tray: HWND,
    is_primary: bool,
    quns_d3d_fullscreen: bool,
    fg: HWND,
    fg_kind: ForegroundKind,
    own_pid: u32,
) -> bool {
    unsafe {
        let tray_mon = MonitorFromWindow(tray, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(tray_mon, &mut mi).as_bool() {
            let rel = match fg_kind {
                ForegroundKind::None => ForegroundMonitorRelation::NoForegroundWindow,
                ForegroundKind::ShellOrOwn => ForegroundMonitorRelation::ShellOrOwnWindow,
                ForegroundKind::App(m) if m == tray_mon => ForegroundMonitorRelation::OnThisMonitor {
                    clearly_windowed: false,
                },
                ForegroundKind::App(_) => ForegroundMonitorRelation::OnOtherMonitor,
            };
            return resolve_monitor_fullscreen(is_primary, quns_d3d_fullscreen, rel, false, false);
        }
        let mon_rc = mi.rcMonitor;

        let mut fg_is_fullscreen = false;
        let mut fg_is_clearly_windowed = false;
        if !fg.is_invalid() && !is_own_process_window(fg, own_pid) && fg != tray {
            fg_is_fullscreen = is_fullscreen_window_on_monitor(fg, tray, own_pid, tray_mon, mon_rc)
                || has_fullscreen_owner_on_monitor(fg, tray, own_pid, tray_mon, mon_rc);
            if !fg_is_fullscreen && matches!(fg_kind, ForegroundKind::App(m) if m == tray_mon) {
                if let Some(wrc) = window_visual_rect(fg) {
                    fg_is_clearly_windowed = is_rect_clearly_windowed(wrc, mon_rc);
                }
            }
        }

        let fg_relation = match fg_kind {
            ForegroundKind::None => ForegroundMonitorRelation::NoForegroundWindow,
            ForegroundKind::ShellOrOwn => ForegroundMonitorRelation::ShellOrOwnWindow,
            ForegroundKind::App(m) if m == tray_mon => ForegroundMonitorRelation::OnThisMonitor {
                clearly_windowed: fg_is_clearly_windowed,
            },
            ForegroundKind::App(_) => ForegroundMonitorRelation::OnOtherMonitor,
        };

        let mut covered_on_monitor = false;
        if !fg_is_fullscreen {
            let mut cur = GetTopWindow(None).unwrap_or_default();
            let mut zorder_entries = Vec::with_capacity(8);
            for _ in 0..1024 {
                if cur.is_invalid() {
                    break;
                }
                if let Some(entry) = inspect_zorder_entry(cur, tray, own_pid, tray_mon, mon_rc) {
                    zorder_entries.push(entry);
                    match entry {
                        ZOrderEntry::DesktopBarrier => break,
                        ZOrderEntry::AppWindow {
                            is_topmost,
                            covers_monitor,
                        } if covers_monitor || !is_topmost => break,
                        _ => {}
                    }
                }
                cur = GetWindow(cur, GW_HWNDNEXT).unwrap_or_default();
            }
            covered_on_monitor = resolve_zorder_fullscreen(&zorder_entries);
        }

        resolve_monitor_fullscreen(
            is_primary,
            quns_d3d_fullscreen,
            fg_relation,
            fg_is_fullscreen,
            covered_on_monitor,
        )
    }
}

fn build_taskbar_candidate_stub(tray: HWND, fallback_is_primary: bool) -> TaskbarCandidate {
    unsafe {
        let mut rc = RECT::default();
        let visible = IsWindowVisible(tray).as_bool()
            && GetWindowRect(tray, &mut rc).is_ok()
            && rc.right > rc.left
            && rc.bottom > rc.top;

        let tray_mon = MonitorFromWindow(tray, MONITOR_DEFAULTTONEAREST);
        let (device_name, is_primary, mon_left, mon_top) =
            if let Some((dev, mon_is_primary, mon_rc)) = get_monitor_info_ex(tray_mon) {
                (dev, mon_is_primary, mon_rc.left, mon_rc.top)
            } else {
                (String::new(), fallback_is_primary, rc.left, rc.top)
            };

        TaskbarCandidate {
            hwnd_key: tray.0 as isize,
            device_name,
            is_primary,
            visible,
            fullscreen_covered: false,
            mon_left,
            mon_top,
        }
    }
}

fn resolve_current_dock_placement(preferred_monitor: Option<&str>) -> DockPlacement {
    unsafe {
        let own_pid = std::process::id();
        let mut candidates = Vec::new();
        let primary_name = to_wide("Shell_TrayWnd");
        if let Ok(primary_tray) = FindWindowW(PCWSTR(primary_name.as_ptr()), PCWSTR::null()) {
            if !primary_tray.is_invalid() {
                candidates.push(build_taskbar_candidate_stub(primary_tray, true));
            }
        }
        for sec_tray in enumerate_secondary_taskbars() {
            candidates.push(build_taskbar_candidate_stub(sec_tray, false));
        }

        let Some(target_idx) = select_target_candidate_index(&candidates, preferred_monitor) else {
            return DockPlacement::NoTaskbar;
        };

        let quns_d3d_fullscreen = matches!(
            SHQueryUserNotificationState(),
            Ok(state) if state == QUNS_RUNNING_D3D_FULL_SCREEN
        );
        let fg = GetForegroundWindow();
        let fg_kind = if fg.is_invalid() {
            ForegroundKind::None
        } else if is_own_process_window(fg, own_pid) {
            ForegroundKind::ShellOrOwn
        } else {
            let cls_name = read_window_class_name(fg);
            if is_ignored_fullscreen_class(&cls_name) {
                ForegroundKind::ShellOrOwn
            } else {
                ForegroundKind::App(MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST))
            }
        };

        let target_hwnd = HWND(candidates[target_idx].hwnd_key as *mut c_void);
        let target_is_primary = candidates[target_idx].is_primary;
        candidates[target_idx].fullscreen_covered = detect_fullscreen_for_taskbar(
            target_hwnd,
            target_is_primary,
            quns_d3d_fullscreen,
            fg,
            fg_kind,
            own_pid,
        );

        resolve_dock_placement(&candidates, preferred_monitor)
    }
}

fn is_topmost_window(hwnd: HWND) -> bool {
    unsafe { (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0) != 0 }
}

fn get_window_band(hwnd: HWND) -> Option<u32> {
    type GetWindowBandFn = unsafe extern "system" fn(HWND, *mut u32) -> i32;
    static FN: OnceLock<Option<GetWindowBandFn>> = OnceLock::new();
    let get_band = (*FN.get_or_init(|| unsafe {
        let user32_name = to_wide("user32.dll");
        let hmod = GetModuleHandleW(PCWSTR(user32_name.as_ptr())).ok()?;
        let proc_addr = GetProcAddress(hmod, windows::core::s!("GetWindowBand"))?;
        Some(std::mem::transmute::<_, GetWindowBandFn>(proc_addr))
    }))?;
    let mut band: u32 = 0;
    if unsafe { get_band(hwnd, &mut band) } != 0 {
        Some(band)
    } else {
        None
    }
}

fn same_window_band(a: HWND, b: HWND) -> bool {
    matches!((get_window_band(a), get_window_band(b)), (Some(ba), Some(bb)) if ba == bb)
}

fn is_window_above(upper: HWND, lower: HWND) -> bool {
    unsafe {
        if upper.is_invalid() || lower.is_invalid() || upper == lower {
            return false;
        }
        let mut cur = GetWindow(upper, GW_HWNDNEXT).unwrap_or_default();
        for _ in 0..1024 {
            if cur.is_invalid() {
                break;
            }
            if cur == lower {
                return true;
            }
            cur = GetWindow(cur, GW_HWNDNEXT).unwrap_or_default();
        }
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZOrderAction {
    NoOp,
    TryAfterPrevThenTopmost,
    PromoteTopmost,
    TryAfterPrevThenTop,
    DemoteNotopmost,
    RaiseTop,
}

pub(crate) fn plan_place_above_taskbar(
    is_above_tray: bool,
    tray_is_topmost: bool,
    dock_is_topmost: bool,
    prev_usable: bool,
) -> ZOrderAction {
    if is_above_tray && tray_is_topmost == dock_is_topmost {
        return ZOrderAction::NoOp;
    }
    if tray_is_topmost {
        if dock_is_topmost && prev_usable {
            ZOrderAction::TryAfterPrevThenTopmost
        } else {
            ZOrderAction::PromoteTopmost
        }
    } else if dock_is_topmost {
        ZOrderAction::DemoteNotopmost
    } else if prev_usable {
        ZOrderAction::TryAfterPrevThenTop
    } else {
        ZOrderAction::RaiseTop
    }
}

fn place_above_taskbar(hwnd: HWND, tray: HWND) {
    unsafe {
        if hwnd.is_invalid() || tray.is_invalid() {
            return;
        }
        let tray_is_topmost = is_topmost_window(tray);
        let dock_is_topmost = is_topmost_window(hwnd);
        let above_tray = is_window_above(hwnd, tray);
        let prev = GetWindow(tray, GW_HWNDPREV).unwrap_or_default();
        let prev_usable = !prev.is_invalid()
            && prev != hwnd
            && is_topmost_window(prev) == tray_is_topmost
            && same_window_band(hwnd, prev);

        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        match plan_place_above_taskbar(above_tray, tray_is_topmost, dock_is_topmost, prev_usable) {
            ZOrderAction::NoOp => {}
            ZOrderAction::TryAfterPrevThenTopmost => {
                let _ = SetWindowPos(hwnd, prev, 0, 0, 0, 0, flags);
                if !is_window_above(hwnd, tray) || !is_topmost_window(hwnd) {
                    let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
                    if !is_window_above(hwnd, tray) {
                        let _ = SetWindowPos(hwnd, HWND_TOP, 0, 0, 0, 0, flags);
                    }
                }
            }
            ZOrderAction::PromoteTopmost => {
                let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
                if !is_window_above(hwnd, tray) {
                    let _ = SetWindowPos(hwnd, HWND_TOP, 0, 0, 0, 0, flags);
                }
            }
            ZOrderAction::TryAfterPrevThenTop => {
                let _ = SetWindowPos(hwnd, prev, 0, 0, 0, 0, flags);
                if !is_window_above(hwnd, tray) || is_topmost_window(hwnd) {
                    let _ = SetWindowPos(hwnd, HWND_TOP, 0, 0, 0, 0, flags);
                }
            }
            ZOrderAction::DemoteNotopmost => {
                let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
                if !is_window_above(hwnd, tray) {
                    let _ = SetWindowPos(hwnd, HWND_TOP, 0, 0, 0, 0, flags);
                }
            }
            ZOrderAction::RaiseTop => {
                let _ = SetWindowPos(hwnd, HWND_TOP, 0, 0, 0, 0, flags);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskbarSize {
    Default,
    Small,
}

#[derive(Clone, PartialEq, Eq)]
pub struct DockSlot {
    pub category: DeviceCategory,
    pub items: Vec<DeviceBattery>,
}

pub fn resolve_taskbar_size(
    tray_h_dip: Option<f32>,
    taskbar_small_icons: Option<u32>,
    taskbar_si: Option<u32>,
) -> TaskbarSize {
    if tray_h_dip.is_some_and(|h| h > 0.0 && h <= 38.0) {
        TaskbarSize::Small
    } else if taskbar_small_icons == Some(1) || taskbar_si == Some(0) {
        TaskbarSize::Small
    } else {
        TaskbarSize::Default
    }
}

pub fn dock_height_dip(taskbar_size: TaskbarSize, tray_h_dip: Option<f32>) -> f32 {
    match taskbar_size {
        TaskbarSize::Default => match tray_h_dip {
            Some(h) if h > 0.0 && h < 40.0 => (h - 2.0).max(26.0),
            _ => 40.0,
        },
        TaskbarSize::Small => match tray_h_dip {
            Some(h) if h > 0.0 => (h - 2.0).clamp(26.0, 32.0),
            _ => 30.0,
        },
    }
}

pub fn max_bars_per_slot(style: BatteryBarStyle, taskbar_size: TaskbarSize) -> usize {
    match (style, taskbar_size) {
        (BatteryBarStyle::Horizontal, TaskbarSize::Default) => 3,
        (BatteryBarStyle::Horizontal, TaskbarSize::Small) => 2,
        (BatteryBarStyle::Vertical, _) => 3,
    }
}

pub fn compute_has_more(
    total_devices: usize,
    all_slots_len: usize,
    visible_slots: &[DockSlot],
    style: BatteryBarStyle,
    taskbar_size: TaskbarSize,
) -> bool {
    let max_bars = max_bars_per_slot(style, taskbar_size);
    total_devices > 4
        || all_slots_len > 4
        || visible_slots.iter().any(|s| s.items.len() > max_bars)
}

#[derive(Clone, Copy)]
struct VerticalSlotMetrics {
    pad_l: f32,
    bar_w: f32,
    bar_step: f32,
    bar_to_icon: f32,
    icon_size: f32,
    icon_to_pct: f32,
    pct_w: f32,
    pad_r: f32,
}

fn vertical_slot_metrics(taskbar_size: TaskbarSize) -> VerticalSlotMetrics {
    match taskbar_size {
        TaskbarSize::Default => VerticalSlotMetrics {
            pad_l: 8.0,
            bar_w: 2.6,
            bar_step: 4.8,
            bar_to_icon: 5.5,
            icon_size: 20.0,
            icon_to_pct: 6.0,
            pct_w: 46.0,
            pad_r: 7.0,
        },
        TaskbarSize::Small => VerticalSlotMetrics {
            pad_l: 7.0,
            bar_w: 2.4,
            bar_step: 4.4,
            bar_to_icon: 5.0,
            icon_size: 16.0,
            icon_to_pct: 5.0,
            pct_w: 42.0,
            pad_r: 6.0,
        },
    }
}

pub struct DockLayout {
    pub h_dip: f32,
    pub w_dip: f32,
    pub slot_rects: Vec<(f32, f32)>,
    pub more_rect: Option<(f32, f32)>,
}

pub fn compute_dock_layout(
    slots: &[DockSlot],
    has_more: bool,
    style: BatteryBarStyle,
    taskbar_size: TaskbarSize,
    h_dip: f32,
) -> DockLayout {
    if slots.is_empty() {
        return DockLayout {
            h_dip,
            w_dip: 1.0,
            slot_rects: Vec::new(),
            more_rect: None,
        };
    }

    let pad_x = 4.0_f32;
    let slot_gap = 4.0_f32;
    let more_w = if taskbar_size == TaskbarSize::Small {
        24.0_f32
    } else {
        28.0_f32
    };
    let vm = vertical_slot_metrics(taskbar_size);

    let mut slot_rects = Vec::with_capacity(slots.len());
    let mut x = pad_x;
    for (idx, slot) in slots.iter().enumerate() {
        if idx > 0 {
            x += slot_gap;
        }
        let slot_w = match style {
            BatteryBarStyle::Horizontal => match taskbar_size {
                TaskbarSize::Default => 96.0_f32,
                TaskbarSize::Small => 90.0_f32,
            },
            BatteryBarStyle::Vertical => {
                let bar_count = slot.items.len().clamp(1, 3);
                let bars_w = vm.bar_w + (bar_count - 1) as f32 * vm.bar_step;
                (vm.pad_l
                    + bars_w
                    + vm.bar_to_icon
                    + vm.icon_size
                    + vm.icon_to_pct
                    + vm.pct_w
                    + vm.pad_r)
                    .round()
            }
        };
        slot_rects.push((x, slot_w));
        x += slot_w;
    }

    let more_rect = if has_more {
        x += slot_gap;
        let mr = (x, more_w);
        x += more_w;
        Some(mr)
    } else {
        None
    };

    DockLayout {
        h_dip,
        w_dip: x + pad_x,
        slot_rects,
        more_rect,
    }
}

fn target_tray_dpi_scale(tray: HWND, fallback_hwnd: HWND) -> f32 {
    if !tray.is_invalid() {
        let mon = unsafe { MonitorFromWindow(tray, MONITOR_DEFAULTTONEAREST) };
        let mon_scale = get_monitor_dpi_scale(mon);
        if mon_scale > 0.0 {
            return mon_scale;
        }
        let scale = get_window_dpi_scale(tray);
        if scale > 0.0 {
            return scale;
        }
    }
    get_window_dpi_scale(fallback_hwnd).max(1.0)
}

fn detect_taskbar_metrics(target_tray: HWND, fallback_hwnd: HWND) -> (TaskbarSize, f32) {
    let tray_h_dip = unsafe {
        let tray = if !target_tray.is_invalid() {
            Some(target_tray)
        } else {
            let taskbar_name = to_wide("Shell_TrayWnd");
            FindWindowW(PCWSTR(taskbar_name.as_ptr()), PCWSTR::null())
                .ok()
                .filter(|h| !h.is_invalid())
        };
        if let Some(tray) = tray {
            let mut rc = RECT::default();
            if GetWindowRect(tray, &mut rc).is_ok() && rc.bottom > rc.top {
                let scale = target_tray_dpi_scale(tray, fallback_hwnd);
                Some((rc.bottom - rc.top) as f32 / scale.max(1.0))
            } else {
                None
            }
        } else {
            None
        }
    };
    let (small_icons, taskbar_si) = detect_taskbar_registry_flags();
    let size = resolve_taskbar_size(tray_h_dip, small_icons, taskbar_si);
    (size, dock_height_dip(size, tray_h_dip))
}

pub fn select_dock_devices(devices: &[DeviceBattery], now_ts: u64) -> Vec<DeviceBattery> {
    let mut filtered: Vec<DeviceBattery> = devices
        .iter()
        .filter(|d| d.should_show_in_dock(now_ts))
        .cloned()
        .collect();
    filtered.sort_by_key(|d| !d.online);
    filtered
}

fn slots_display_eq(a: &[DockSlot], b: &[DockSlot]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(sa, sb)| {
            sa.category == sb.category
                && sa.items.len() == sb.items.len()
                && sa
                    .items
                    .iter()
                    .zip(sb.items.iter())
                    .all(|(da, db)| da.display_eq(db))
        })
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
                hCursor: LoadCursorW(None, IDC_ARROW)?,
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
        scale: f32,
        lines: Vec<String>,
        dark: bool,
    ) {
        if lines.is_empty() {
            self.hide();
            return;
        }
        let scale = if scale > 0.0 {
            scale
        } else {
            get_window_dpi_scale(dock_hwnd)
        };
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
    pub all_slots_len: usize,
    pub total_devices: usize,
    pub has_more: bool,
    pub hover_idx: Option<usize>, // 0..slots.len() for slots, slots.len() for more btn
    pub tracking_mouse: bool,
    pub last_dark: bool,
    pub use_system_accent: bool,
    pub last_accent_rgb: (u8, u8, u8),
    pub bar_style: BatteryBarStyle,
    pub taskbar_size: TaskbarSize,
    pub taskbar_hidden: bool,
    pub fullscreen_hidden: bool,
    pub preferred_monitor: Option<String>,
    pub active_tray: HWND,
    pub h_dip: f32,
    pub has_rendered: bool,
    pub on_open_all: Rc<dyn Fn()>,
    #[allow(dead_code)]
    pub on_refresh: Rc<dyn Fn()>,
    pub is_flyout_open: Rc<dyn Fn() -> bool>,
    tooltip: DockTooltip,
    pub dock_rect_screen: RECT,
}

impl DockState {
    fn is_suppressed(&self) -> bool {
        self.taskbar_hidden || self.fullscreen_hidden
    }
}

fn current_layout(st: &DockState) -> DockLayout {
    compute_dock_layout(&st.slots, st.has_more, st.bar_style, st.taskbar_size, st.h_dip)
}

fn slot_screen_rect(st: &DockState, idx: usize, scale: f32) -> Option<(i32, i32)> {
    let layout = current_layout(st);
    if let Some(&(left_dip, slot_w_dip)) = layout.slot_rects.get(idx) {
        return Some((
            st.dock_rect_screen.left + (left_dip * scale).round() as i32,
            (slot_w_dip * scale).round() as i32,
        ));
    }
    if idx == st.slots.len() {
        if let Some((left_dip, more_w_dip)) = layout.more_rect {
            return Some((
                st.dock_rect_screen.left + (left_dip * scale).round() as i32,
                (more_w_dip * scale).round() as i32,
            ));
        }
    }
    None
}

fn sync_tooltip_for_hover(st: &DockState, idx: usize) {
    let scale = target_tray_dpi_scale(st.active_tray, st.hwnd);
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
        scale,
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
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let tooltip = DockTooltip::new(d2d.clone())?;
            let state = Rc::new(RefCell::new(DockState {
                hwnd: HWND::default(),
                d2d,
                slots: Vec::new(),
                all_slots_len: 0,
                total_devices: 0,
                has_more: false,
                hover_idx: None,
                tracking_mouse: false,
                last_dark: false,
                use_system_accent: true,
                last_accent_rgb: (0, 0, 0),
                bar_style: BatteryBarStyle::Horizontal,
                taskbar_size: TaskbarSize::Default,
                taskbar_hidden: false,
                fullscreen_hidden: false,
                preferred_monitor: None,
                active_tray: HWND::default(),
                h_dip: 40.0,
                has_rendered: false,
                on_open_all,
                on_refresh,
                is_flyout_open,
                tooltip,
                dock_rect_screen: RECT::default(),
            }));

            let ptr = Rc::into_raw(state.clone());
            let overlay = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                8,
                1000,
                220,
                40,
                HWND::default(),
                None,
                hinstance,
                Some(ptr as *const _),
            );
            let hwnd = match overlay {
                Ok(hwnd) => hwnd,
                Err(error) => {
                    drop(Rc::from_raw(ptr));
                    return Err(error);
                }
            };
            state.borrow_mut().hwnd = hwnd;

            Ok(Self { hwnd, state })
        }
    }

    fn hide_dock_and_tooltip(&self) {
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_TOOLTIP_DELAY);
            if IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        let mut st = self.state.borrow_mut();
        st.hover_idx = None;
        st.tracking_mouse = false;
        st.tooltip.hide();
    }

    fn resolve_target_placement(&self, preferred_monitor: Option<&str>) -> DockPlacement {
        resolve_current_dock_placement(preferred_monitor)
    }

    pub fn update_devices(&self, devices: &[DeviceBattery], cfg: &AppConfig) {
        // Dock 栏目展示当前在线设备 + 24h 内短离线设备（在线设备优先排在前面）
        let filtered = select_dock_devices(devices, unix_now_secs());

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

        let all_slots_len = slots.len();
        if slots.len() > 4 {
            slots.truncate(4);
        }

        let preferred_monitor = cfg.preferred_display_monitor().map(str::to_string);
        let taskbar_hidden = is_taskbar_hidden();
        let (target_tray, fullscreen_hidden) = if taskbar_hidden {
            (HWND::default(), false)
        } else {
            match self.resolve_target_placement(preferred_monitor.as_deref()) {
                DockPlacement::OnTaskbar { hwnd_key, .. } => {
                    (HWND(hwnd_key as *mut c_void), false)
                }
                DockPlacement::HiddenByFullscreen => (HWND::default(), true),
                DockPlacement::NoTaskbar => (HWND::default(), false),
            }
        };
        let (taskbar_size, h_dip) = detect_taskbar_metrics(target_tray, self.hwnd);
        let has_more = compute_has_more(
            total_devices,
            all_slots_len,
            &slots,
            cfg.battery_bar_style,
            taskbar_size,
        );

        let dark = is_system_dark_taskbar();
        let c = app_accent_color(dark, cfg.use_system_accent);
        let accent_rgb = (
            (c.r * 255.0).round() as u8,
            (c.g * 255.0).round() as u8,
            (c.b * 255.0).round() as u8,
        );
        {
            let mut st = self.state.borrow_mut();
            if st.has_rendered
                && slots_display_eq(&st.slots, &slots)
                && st.all_slots_len == all_slots_len
                && st.has_more == has_more
                && st.last_dark == dark
                && st.use_system_accent == cfg.use_system_accent
                && st.last_accent_rgb == accent_rgb
                && st.bar_style == cfg.battery_bar_style
                && st.taskbar_size == taskbar_size
                && st.taskbar_hidden == taskbar_hidden
                && st.fullscreen_hidden == fullscreen_hidden
                && st.preferred_monitor == preferred_monitor
                && st.active_tray == target_tray
                && (st.h_dip - h_dip).abs() < 0.1
            {
                return;
            }
            if st.active_tray != target_tray {
                st.hover_idx = None;
                st.tracking_mouse = false;
                st.tooltip.hide();
            }
            st.slots = slots;
            st.all_slots_len = all_slots_len;
            st.total_devices = total_devices;
            st.has_more = has_more;
            st.last_dark = dark;
            st.use_system_accent = cfg.use_system_accent;
            st.last_accent_rgb = accent_rgb;
            st.bar_style = cfg.battery_bar_style;
            st.taskbar_size = taskbar_size;
            st.taskbar_hidden = taskbar_hidden;
            st.fullscreen_hidden = fullscreen_hidden;
            st.preferred_monitor = preferred_monitor;
            st.active_tray = target_tray;
            st.h_dip = h_dip;
            st.has_rendered = true;
        }
        if taskbar_hidden || fullscreen_hidden || target_tray.is_invalid() {
            self.hide_dock_and_tooltip();
            return;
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

    pub fn tick_visibility_and_position(&self) -> VisibilityTickResult {
        let taskbar_hidden = is_taskbar_hidden();
        let preferred_monitor = {
            let mut st = self.state.borrow_mut();
            st.taskbar_hidden = taskbar_hidden;
            st.preferred_monitor.clone()
        };
        if taskbar_hidden {
            self.hide_dock_and_tooltip();
            return VisibilityTickResult {
                is_fullscreen: false,
                newly_entered_fullscreen: false,
            };
        }

        unsafe {
            let placement = self.resolve_target_placement(preferred_monitor.as_deref());
            let (target_tray, is_primary) = match placement {
                DockPlacement::OnTaskbar {
                    hwnd_key,
                    is_primary,
                } => (HWND(hwnd_key as *mut c_void), is_primary),
                DockPlacement::HiddenByFullscreen => {
                    let mut st = self.state.borrow_mut();
                    let newly_hidden = !st.fullscreen_hidden;
                    st.fullscreen_hidden = true;
                    st.active_tray = HWND::default();
                    drop(st);
                    if newly_hidden {
                        debug_log("Dock hidden: target monitor covered by fullscreen");
                    }
                    self.hide_dock_and_tooltip();
                    return VisibilityTickResult {
                        is_fullscreen: true,
                        newly_entered_fullscreen: newly_hidden,
                    };
                }
                DockPlacement::NoTaskbar => {
                    let mut st = self.state.borrow_mut();
                    st.fullscreen_hidden = false;
                    st.active_tray = HWND::default();
                    drop(st);
                    self.hide_dock_and_tooltip();
                    return VisibilityTickResult {
                        is_fullscreen: false,
                        newly_entered_fullscreen: false,
                    };
                }
            };

            let (tray_changed, was_hidden, slots_empty) = {
                let mut st = self.state.borrow_mut();
                let tray_changed = st.active_tray != target_tray;
                let was_hidden = st.fullscreen_hidden;
                st.fullscreen_hidden = false;
                st.active_tray = target_tray;
                if tray_changed {
                    st.hover_idx = None;
                    st.tracking_mouse = false;
                    st.tooltip.hide();
                }
                (tray_changed, was_hidden, st.slots.is_empty())
            };
            if tray_changed || was_hidden {
                debug_log(&format!(
                    "Dock anchored active_tray -> 0x{:x} (primary={})",
                    target_tray.0 as usize, is_primary
                ));
            }

            if slots_empty {
                self.hide_dock_and_tooltip();
                return VisibilityTickResult {
                    is_fullscreen: false,
                    newly_entered_fullscreen: false,
                };
            }

            let (taskbar_size, h_dip) = detect_taskbar_metrics(target_tray, self.hwnd);
            let mut need_rerender =
                tray_changed || was_hidden || !IsWindowVisible(self.hwnd).as_bool();
            {
                let mut st = self.state.borrow_mut();
                if st.taskbar_size != taskbar_size || (st.h_dip - h_dip).abs() >= 0.1 {
                    st.taskbar_size = taskbar_size;
                    st.h_dip = h_dip;
                    st.has_more = compute_has_more(
                        st.total_devices,
                        st.all_slots_len,
                        &st.slots,
                        st.bar_style,
                        taskbar_size,
                    );
                    need_rerender = true;
                }
            }
            if !need_rerender {
                let mut rc = RECT::default();
                if GetWindowRect(target_tray, &mut rc).is_ok() {
                    let scale = target_tray_dpi_scale(target_tray, self.hwnd);
                    let layout = current_layout(&self.state.borrow());
                    let px_w = (layout.w_dip * scale).ceil().max(4.0) as i32;
                    let px_h = (h_dip * scale).ceil() as i32;
                    let tray_h = rc.bottom - rc.top;
                    let expected_x = rc.left + (8.0 * scale) as i32;
                    let expected_y = rc.top + (tray_h - px_h) / 2;
                    let cur_rect = self.state.borrow().dock_rect_screen;
                    if cur_rect.left != expected_x
                        || cur_rect.top != expected_y
                        || (cur_rect.right - cur_rect.left) != px_w
                        || (cur_rect.bottom - cur_rect.top) != px_h
                    {
                        need_rerender = true;
                    }
                }
            }
            if need_rerender {
                self.render_and_position();
            } else {
                place_above_taskbar(self.hwnd, target_tray);
            }
            VisibilityTickResult {
                is_fullscreen: false,
                newly_entered_fullscreen: false,
            }
        }
    }

    pub fn dock_rect(&self) -> RECT {
        let st = self.state.borrow();
        if st.is_suppressed()
            || st.slots.is_empty()
            || st.active_tray.is_invalid()
            || !unsafe { IsWindowVisible(self.hwnd).as_bool() }
        {
            return RECT::default();
        }
        st.dock_rect_screen
    }

    /// Re-verify and restore the Dock immediately above the active taskbar without stealing focus.
    pub fn ensure_zorder_above_active_tray(&self) {
        let target_tray = {
            let st = self.state.borrow();
            if st.is_suppressed() || st.slots.is_empty() || st.active_tray.is_invalid() {
                return;
            }
            st.active_tray
        };
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() {
                return;
            }
        }
        place_above_taskbar(self.hwnd, target_tray);
    }

    /// Return the owning process ID of the active taskbar window, or 0 if none.
    pub fn active_tray_pid(&self) -> u32 {
        let tray = self.state.borrow().active_tray;
        if tray.is_invalid() {
            return 0;
        }
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(tray, Some(&mut pid));
        }
        pid
    }

    pub fn render_and_position(&self) {
        let target_tray = {
            let st = self.state.borrow();
            if st.is_suppressed() || st.active_tray.is_invalid() {
                drop(st);
                self.hide_dock_and_tooltip();
                return;
            }
            st.active_tray
        };
        let (layout, count) = {
            let st = self.state.borrow();
            (current_layout(&st), st.slots.len())
        };
        let scale = target_tray_dpi_scale(target_tray, self.hwnd);
        let h_dip = layout.h_dip;
        let w_dip = layout.w_dip;

        let px_w = (w_dip * scale).ceil().max(4.0) as i32;
        let px_h = (h_dip * scale).ceil() as i32;

        // 定位到当前目标任务栏左下角（主屏或副屏）
        let (dst_x, dst_y) = unsafe {
            let mut rc = RECT::default();
            if GetWindowRect(target_tray, &mut rc).is_ok() && rc.bottom > rc.top {
                let tray_h = rc.bottom - rc.top;
                let x = rc.left + (8.0 * scale) as i32;
                let y = rc.top + (tray_h - px_h) / 2;
                (x, y)
            } else {
                drop(layout);
                self.hide_dock_and_tooltip();
                return;
            }
        };

        {
            let mut st_mut = self.state.borrow_mut();
            st_mut.dock_rect_screen = RECT {
                left: dst_x,
                top: dst_y,
                right: dst_x + px_w,
                bottom: dst_y + px_h,
            };
        }

        if count == 0 {
            self.hide_dock_and_tooltip();
            return;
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
            let warn_col = if dark {
                rgba(255, 153, 164, 1.0)
            } else {
                rgba(196, 43, 28, 1.0)
            };
            let warn_brush = rt.CreateSolidColorBrush(&warn_col, None).ok();

            let max_bars = max_bars_per_slot(st.bar_style, st.taskbar_size);
            let vm = vertical_slot_metrics(st.taskbar_size);

            for (idx, slot) in st.slots.iter().enumerate() {
                let Some(&(x, slot_w_dip)) = layout.slot_rects.get(idx) else { continue };
                if st.hover_idx == Some(idx) {
                    fill_rounded(rt, x, 2.0, x + slot_w_dip, h_dip - 2.0, 4.0, &hover_brush);
                }

                let primary = &slot.items[0];
                let is_any_online = slot.items.iter().any(|d| d.online);
                let icon_brush = if is_any_online { &text_brush } else { &dim_brush };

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
                let low_warn = slot
                    .items
                    .iter()
                    .any(|d| d.online && d.percentage.map(|p| p <= 15).unwrap_or(false));
                let pct_brush = if low_warn {
                    warn_brush.as_ref().unwrap_or(icon_brush)
                } else {
                    icon_brush
                };

                match st.bar_style {
                    BatteryBarStyle::Horizontal => {
                        let (icon_size, icon_pad_l, right_offset, pad_r, pct_fmt) =
                            match st.taskbar_size {
                                TaskbarSize::Default => (20.0_f32, 8.0_f32, 34.0_f32, 8.0_f32, &st.d2d.text_13_bold),
                                TaskbarSize::Small => (16.0_f32, 7.0_f32, 28.0_f32, 7.0_f32, &st.d2d.text_11_bold),
                            };

                        draw_category_icon(
                            rt,
                            slot.category,
                            x + icon_pad_l,
                            (h_dip - icon_size) / 2.0,
                            icon_size,
                            icon_brush,
                        );

                        let right_x = x + right_offset;
                        let right_end = x + slot_w_dip - pad_r;
                        let line_w = right_end - right_x;

                        let line_count = slot.items.len().min(max_bars);
                        let (txt_top, txt_bot, mut line_y, line_h, line_step) =
                            match st.taskbar_size {
                                TaskbarSize::Default => match line_count {
                                    1 => (6.0, 23.0, 26.5, 2.5, 4.5),
                                    2 => (4.0, 20.0, 23.5, 2.5, 4.5),
                                    _ => (3.0, 18.0, 21.0, 2.0, 4.0),
                                },
                                TaskbarSize::Small => match line_count {
                                    1 => {
                                        let top_y = ((h_dip - 18.7) / 2.0).max(2.0);
                                        (top_y, top_y + 14.0, top_y + 16.5, 2.2, 4.0)
                                    }
                                    _ => {
                                        let top_y = ((h_dip - 22.0) / 2.0).max(2.0);
                                        (top_y, top_y + 14.0, top_y + 16.0, 2.0, 4.0)
                                    }
                                },
                            };

                        let pct_rect = D2D_RECT_F {
                            left: right_x,
                            top: txt_top,
                            right: right_end,
                            bottom: txt_bot,
                        };
                        draw_text(rt, pct_fmt, &pct_text, pct_rect, pct_brush, 0);

                        for dev in slot.items.iter().take(max_bars) {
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
                                let fill_w = (line_w * (pct as f32 / 100.0)).clamp(3.0, line_w);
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
                    }
                    BatteryBarStyle::Vertical => {
                        let bar_count = slot.items.len().clamp(1, max_bars);
                        let bar_h = vm.icon_size;
                        let bar_top = (h_dip - bar_h) / 2.0;
                        let bar_bot = bar_top + bar_h;
                        let bars_right = x + vm.pad_l + vm.bar_w + ((bar_count - 1) as f32) * vm.bar_step;

                        // 从右往左依次绘制竖向电量条（主设备最靠近图标，新增设备向左依次排开）
                        for (i, dev) in slot.items.iter().take(max_bars).enumerate() {
                            let bar_r = bars_right - (i as f32) * vm.bar_step;
                            let bar_l = bar_r - vm.bar_w;
                            fill_rounded(
                                rt,
                                bar_l,
                                bar_top,
                                bar_r,
                                bar_bot,
                                vm.bar_w / 2.0,
                                &track_brush,
                            );
                            if let Some(pct) = dev.percentage {
                                let fill_h = (bar_h * (pct as f32 / 100.0)).clamp(3.0, bar_h);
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
                                        bar_l,
                                        bar_bot - fill_h,
                                        bar_r,
                                        bar_bot,
                                        vm.bar_w / 2.0,
                                        &acc_brush,
                                    );
                                }
                            }
                        }

                        let icon_x = bars_right + vm.bar_to_icon;
                        let icon_y = (h_dip - vm.icon_size) / 2.0;
                        draw_category_icon(
                            rt,
                            slot.category,
                            icon_x,
                            icon_y,
                            vm.icon_size,
                            icon_brush,
                        );

                        let pct_fmt = match st.taskbar_size {
                            TaskbarSize::Default => &st.d2d.text_13_bold,
                            TaskbarSize::Small => &st.d2d.text_12_bold,
                        };
                        let pct_rect = D2D_RECT_F {
                            left: icon_x + vm.icon_size + vm.icon_to_pct,
                            top: 0.0,
                            right: x + slot_w_dip - vm.pad_r,
                            bottom: h_dip,
                        };
                        draw_text(rt, pct_fmt, &pct_text, pct_rect, pct_brush, 0);
                    }
                }
            }

            if let Some((more_x, more_w_dip)) = layout.more_rect {
                let more_idx = st.slots.len();
                if st.hover_idx == Some(more_idx) {
                    fill_rounded(
                        rt,
                        more_x,
                        2.0,
                        more_x + more_w_dip,
                        h_dip - 2.0,
                        4.0,
                        &hover_brush,
                    );
                }
                draw_chevron_up(rt, more_x + more_w_dip / 2.0, h_dip / 2.0, &text_brush);
            }
        });

        surf.present(self.hwnd, dst_x, dst_y);
        let was_visible = unsafe { IsWindowVisible(self.hwnd).as_bool() };
        place_above_taskbar(self.hwnd, target_tray);
        if !was_visible {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            place_above_taskbar(self.hwnd, target_tray);
        }
    }
}

fn hit_test_slot(st: &DockState, x_px: i32, scale: f32) -> Option<usize> {
    let x = x_px as f32 / scale;
    let layout = current_layout(st);
    for (i, &(left, width)) in layout.slot_rects.iter().enumerate() {
        if x >= left && x <= left + width {
            return Some(i);
        }
    }
    if let Some((left, width)) = layout.more_rect {
        if x >= left && x <= left + width {
            return Some(st.slots.len());
        }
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
            if state_rc.borrow().is_suppressed() {
                let _ = KillTimer(hwnd, TIMER_TOOLTIP_DELAY);
                state_rc.borrow().tooltip.hide();
                return LRESULT(0);
            }
            let rel_x = (lparam.0 & 0xFFFF) as i16 as i32;
            let (changed, hit_now, is_open_cb, tip_visible) = {
                let mut st = state_rc.borrow_mut();
                let scale = target_tray_dpi_scale(st.active_tray, hwnd);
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
                if state_rc.borrow().is_suppressed() {
                    state_rc.borrow().tooltip.hide();
                    return LRESULT(0);
                }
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
            if state_rc.borrow().is_suppressed() {
                let mut st = state_rc.borrow_mut();
                st.tracking_mouse = false;
                st.hover_idx = None;
                return LRESULT(0);
            }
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
            if state_rc.borrow().is_suppressed() {
                return LRESULT(0);
            }
            let rel_x = (lparam.0 & 0xFFFF) as i16 as i32;
            let (hit, on_all) = {
                let st = state_rc.borrow();
                let scale = target_tray_dpi_scale(st.active_tray, hwnd);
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

    fn make_dev(
        name: &str,
        percentage: Option<u8>,
        charging: bool,
        online: bool,
        last_seen_online_ts: Option<u64>,
    ) -> DeviceBattery {
        DeviceBattery {
            id: name.to_string(),
            name: name.to_string(),
            category: DeviceCategory::Mouse,
            percentage,
            charging,
            online,
            connection: "2.4G".to_string(),
            last_seen_online_ts,
        }
    }

    #[test]
    fn build_tooltip_lines_formats_plain_name_and_percentage_only() {
        let single_charging = DockSlot {
            category: DeviceCategory::Mouse,
            items: vec![make_dev("Razer Viper V3 Pro", Some(86), true, true, Some(100))],
        };
        assert_eq!(
            build_tooltip_lines(&single_charging),
            vec!["Razer Viper V3 Pro 86%".to_string()]
        );

        let merged = DockSlot {
            category: DeviceCategory::Mouse,
            items: vec![
                make_dev("Razer Viper V3 Pro", Some(86), false, true, Some(100)),
                make_dev("G Pro X Superlight", Some(48), true, true, Some(100)),
                make_dev("Unknown Mouse", None, false, true, Some(100)),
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

    #[test]
    fn select_dock_devices_keeps_online_and_short_offline_sorted_online_first() {
        let now = 1_700_100_000;
        let devs = vec![
            make_dev("Short Offline Mouse", Some(60), false, false, Some(now - 3600)),
            make_dev(
                "Long Offline Mouse",
                Some(50),
                false,
                false,
                Some(now - crate::config::SHORT_OFFLINE_SECS - 10),
            ),
            make_dev("Never Seen Mouse", Some(40), false, false, None),
            make_dev("Online Mouse", Some(90), true, true, Some(now)),
        ];

        let selected = select_dock_devices(&devs, now);
        assert_eq!(selected.len(), 2);
        assert_eq!(selected[0].name, "Online Mouse");
        assert!(selected[0].online);
        assert_eq!(selected[1].name, "Short Offline Mouse");
        assert!(!selected[1].online);
    }

    #[test]
    fn resolve_taskbar_size_handles_win10_and_win11_modes() {
        // Win11 默认 (48 DIP) / Win10 默认 (40 DIP) / Win11 大任务栏 (56 DIP)
        assert_eq!(resolve_taskbar_size(Some(48.0), Some(0), None), TaskbarSize::Default);
        assert_eq!(resolve_taskbar_size(Some(40.0), None, None), TaskbarSize::Default);
        assert_eq!(resolve_taskbar_size(Some(56.0), None, Some(2)), TaskbarSize::Default);

        // Win10 小任务栏 (30 DIP) / Win11 TaskbarSi=0 (32 DIP)
        assert_eq!(resolve_taskbar_size(Some(30.0), Some(1), None), TaskbarSize::Small);
        assert_eq!(resolve_taskbar_size(Some(32.0), None, Some(0)), TaskbarSize::Small);
        assert_eq!(resolve_taskbar_size(Some(36.0), None, None), TaskbarSize::Small);

        // Win11 原生「显示较小的任务栏按钮」TaskbarSmallIcons=1（高度仍为 48 DIP）
        assert_eq!(resolve_taskbar_size(Some(48.0), Some(1), None), TaskbarSize::Small);
        // TaskbarSi=0 即使无法获取高度也判为 Small
        assert_eq!(resolve_taskbar_size(None, None, Some(0)), TaskbarSize::Small);
    }

    #[test]
    fn dock_height_dip_clamps_appropriately_for_default_and_small() {
        assert_eq!(dock_height_dip(TaskbarSize::Default, Some(48.0)), 40.0);
        assert_eq!(dock_height_dip(TaskbarSize::Default, Some(40.0)), 40.0);
        assert_eq!(dock_height_dip(TaskbarSize::Default, Some(39.0)), 37.0);
        assert_eq!(dock_height_dip(TaskbarSize::Default, None), 40.0);

        assert_eq!(dock_height_dip(TaskbarSize::Small, Some(30.0)), 28.0);
        assert_eq!(dock_height_dip(TaskbarSize::Small, Some(32.0)), 30.0);
        assert_eq!(dock_height_dip(TaskbarSize::Small, Some(36.0)), 32.0);
        assert_eq!(dock_height_dip(TaskbarSize::Small, Some(48.0)), 32.0);
        assert_eq!(dock_height_dip(TaskbarSize::Small, Some(24.0)), 26.0);
        assert_eq!(dock_height_dip(TaskbarSize::Small, None), 30.0);
    }

    #[test]
    fn max_bars_per_slot_matches_style_and_taskbar_size_rules() {
        assert_eq!(max_bars_per_slot(BatteryBarStyle::Horizontal, TaskbarSize::Default), 3);
        assert_eq!(max_bars_per_slot(BatteryBarStyle::Horizontal, TaskbarSize::Small), 2);
        assert_eq!(max_bars_per_slot(BatteryBarStyle::Vertical, TaskbarSize::Default), 3);
        assert_eq!(max_bars_per_slot(BatteryBarStyle::Vertical, TaskbarSize::Small), 3);
    }

    #[test]
    fn compute_has_more_triggers_when_merged_slot_exceeds_max_bars() {
        let slot_3 = DockSlot {
            category: DeviceCategory::Mouse,
            items: vec![
                make_dev("M1", Some(90), false, true, None),
                make_dev("M2", Some(70), false, true, None),
                make_dev("M3", Some(50), false, true, None),
            ],
        };
        let slots = vec![slot_3];

        assert!(!compute_has_more(3, 1, &slots, BatteryBarStyle::Horizontal, TaskbarSize::Default));
        assert!(compute_has_more(3, 1, &slots, BatteryBarStyle::Horizontal, TaskbarSize::Small));
        assert!(!compute_has_more(3, 1, &slots, BatteryBarStyle::Vertical, TaskbarSize::Default));
        assert!(!compute_has_more(3, 1, &slots, BatteryBarStyle::Vertical, TaskbarSize::Small));
    }

    #[test]
    fn compute_dock_layout_grows_vertical_slot_width_up_to_3_bars() {
        let make_slot = |n: usize| DockSlot {
            category: DeviceCategory::Mouse,
            items: (0..n)
                .map(|i| make_dev(&format!("M{i}"), Some(80), false, true, None))
                .collect(),
        };

        for tb_size in [TaskbarSize::Default, TaskbarSize::Small] {
            let h = dock_height_dip(tb_size, None);
            let w1 = compute_dock_layout(&[make_slot(1)], false, BatteryBarStyle::Vertical, tb_size, h).slot_rects[0].1;
            let w2 = compute_dock_layout(&[make_slot(2)], false, BatteryBarStyle::Vertical, tb_size, h).slot_rects[0].1;
            let w3 = compute_dock_layout(&[make_slot(3)], false, BatteryBarStyle::Vertical, tb_size, h).slot_rects[0].1;
            let w4 = compute_dock_layout(&[make_slot(4)], true, BatteryBarStyle::Vertical, tb_size, h).slot_rects[0].1;

            assert!(w1 < w2);
            assert!(w2 < w3);
            assert_eq!(w3, w4);
        }
    }

    #[test]
    fn rect_covers_monitor_handles_fullscreen_tolerance_and_rejects_maximized() {
        let mon = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        assert!(rect_covers_monitor(mon, mon, FULLSCREEN_TOLERANCE_PX));
        // 1px DPI/边框误差仍视为全屏
        assert!(rect_covers_monitor(
            RECT {
                left: 1,
                top: 1,
                right: 2559,
                bottom: 1439,
            },
            mon,
            FULLSCREEN_TOLERANCE_PX
        ));
        // 普通最大化窗口底部留出任务栏区域（如 48px），不应判为全屏
        assert!(!rect_covers_monitor(
            RECT {
                left: 0,
                top: 0,
                right: 2560,
                bottom: 1392,
            },
            mon,
            FULLSCREEN_TOLERANCE_PX
        ));
        assert!(!rect_covers_monitor(
            RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 1440,
            },
            mon,
            FULLSCREEN_TOLERANCE_PX
        ));
    }

    #[test]
    fn ignored_fullscreen_classes_and_overlay_styles_filter_non_games() {
        assert!(is_ignored_fullscreen_class("Progman"));
        assert!(is_ignored_fullscreen_class("WorkerW"));
        assert!(is_ignored_fullscreen_class("Shell_TrayWnd"));
        assert!(is_ignored_fullscreen_class("Shell_InputSwitchTopLevelWindow"));
        assert!(!is_ignored_fullscreen_class("UnrealWindow"));
        assert!(!is_ignored_fullscreen_class("Windows.UI.Core.CoreWindow"));

        assert!(is_overlay_ex_style(WS_EX_TRANSPARENT.0, true));
        assert!(is_overlay_ex_style(WS_EX_NOACTIVATE.0, true));
        assert!(is_overlay_ex_style(WS_EX_TOOLWINDOW.0, false));
        assert!(!is_overlay_ex_style(WS_EX_TOOLWINDOW.0, true));
        assert!(!is_overlay_ex_style(0, false));
    }

    #[test]
    fn is_rect_clearly_windowed_rejects_normal_and_maximized_windows() {
        let mon = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        // 普通小窗口 / 最大化窗口（留出 48px 任务栏）均为明显窗口化
        assert!(is_rect_clearly_windowed(
            RECT {
                left: 100,
                top: 100,
                right: 1200,
                bottom: 800,
            },
            mon
        ));
        assert!(is_rect_clearly_windowed(
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1032,
            },
            mon
        ));
        // 全屏或接近全屏（如 D3D 切分辨率过渡）不视为明显窗口化
        assert!(!is_rect_clearly_windowed(mon, mon));
        assert!(!is_rect_clearly_windowed(
            RECT {
                left: 0,
                top: 0,
                right: 1910,
                bottom: 1070,
            },
            mon
        ));
        // 空矩形（如 D3D 切模式瞬态）不视为明显窗口化
        assert!(!is_rect_clearly_windowed(RECT::default(), mon));
    }

    #[test]
    fn rect_meaningfully_intersects_monitor_rejects_offscreen_and_tiny_helpers() {
        let mon = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        // 离屏窗口（如 +32000 / -32000）绝不应拦截全屏检测
        assert!(!rect_meaningfully_intersects_monitor(
            RECT {
                left: 32000,
                top: 100,
                right: 32300,
                bottom: 300,
            },
            mon
        ));
        assert!(!rect_meaningfully_intersects_monitor(
            RECT {
                left: -32000,
                top: -32000,
                right: -31700,
                bottom: -31800,
            },
            mon
        ));
        // 极小辅助窗（2x2 / 15x15）及跨屏边界仅溢出 5px 的窗口均不应拦截
        assert!(!rect_meaningfully_intersects_monitor(
            RECT {
                left: 10,
                top: 10,
                right: 12,
                bottom: 12,
            },
            mon
        ));
        assert!(!rect_meaningfully_intersects_monitor(
            RECT {
                left: -800,
                top: 100,
                right: 5,
                bottom: 700,
            },
            mon
        ));
        // 正常可见窗口有效相交
        assert!(rect_meaningfully_intersects_monitor(
            RECT {
                left: 100,
                top: 100,
                right: 500,
                bottom: 400,
            },
            mon
        ));
    }

    #[test]
    fn resolve_monitor_fullscreen_isolates_primary_and_secondary_screens() {
        use ForegroundMonitorRelation::*;
        // 主屏 D3D 独占全屏时：主屏（焦点在主屏或切模式无前台瞬态）隐藏，副屏不被误判
        assert!(resolve_monitor_fullscreen(
            true,
            true,
            OnThisMonitor {
                clearly_windowed: false
            },
            false,
            false
        ));
        assert!(resolve_monitor_fullscreen(
            true,
            true,
            NoForegroundWindow,
            false,
            false
        ));
        assert!(!resolve_monitor_fullscreen(
            false,
            true,
            OnOtherMonitor,
            false,
            false
        ));
        // 副屏 D3D 独占全屏期间，用户在主屏点击 TwopDock 浮窗/主屏任务栏/桌面 -> 主屏绝不误隐藏！
        assert!(!resolve_monitor_fullscreen(
            true,
            true,
            ShellOrOwnWindow,
            false,
            false
        ));
        // 主屏本身仍被全屏覆盖时，即使焦点在 Shell/浮窗，covered_on_monitor=true 仍保持主屏隐藏
        assert!(resolve_monitor_fullscreen(
            true,
            true,
            ShellOrOwnWindow,
            false,
            true
        ));
        // 主屏 D3D 独占全屏期间，用户切到副屏操作普通窗口（clearly_windowed=true）-> 副屏绝不误隐藏！
        assert!(!resolve_monitor_fullscreen(
            false,
            true,
            OnThisMonitor {
                clearly_windowed: true
            },
            false,
            false
        ));
        // 副屏真正独占 D3D 全屏 -> 副屏隐藏，主屏不误隐藏
        assert!(resolve_monitor_fullscreen(
            false,
            true,
            OnThisMonitor {
                clearly_windowed: false
            },
            false,
            false
        ));
        assert!(!resolve_monitor_fullscreen(
            true,
            true,
            OnOtherMonitor,
            false,
            false
        ));

        // 无边框全屏 / F11 / 全屏视频（由 fg_is_fullscreen 或 Z-order 覆盖精确判定，不受其他屏影响）
        assert!(resolve_monitor_fullscreen(
            true,
            false,
            OnThisMonitor {
                clearly_windowed: false
            },
            true,
            false
        ));
        assert!(resolve_monitor_fullscreen(
            true,
            false,
            OnOtherMonitor,
            false,
            true
        ));
        assert!(resolve_monitor_fullscreen(
            false,
            false,
            OnThisMonitor {
                clearly_windowed: false
            },
            true,
            false
        ));
        assert!(resolve_monitor_fullscreen(
            false,
            false,
            OnOtherMonitor,
            false,
            true
        ));

        // 退出游戏后或普通桌面/窗口化应用 -> 绝不误隐藏
        assert!(!resolve_monitor_fullscreen(
            true,
            false,
            OnThisMonitor {
                clearly_windowed: true
            },
            false,
            false
        ));
        assert!(!resolve_monitor_fullscreen(
            true,
            false,
            ShellOrOwnWindow,
            false,
            false
        ));
        assert!(!resolve_monitor_fullscreen(
            false,
            false,
            OnThisMonitor {
                clearly_windowed: true
            },
            false,
            false
        ));
        assert!(!resolve_monitor_fullscreen(
            false,
            false,
            NoForegroundWindow,
            false,
            false
        ));
    }

    #[test]
    fn resolve_dock_placement_anchors_to_selected_screen_and_never_jumps_on_fullscreen() {
        let primary_ok = TaskbarCandidate {
            hwnd_key: 1,
            device_name: r"\\.\DISPLAY1".to_string(),
            is_primary: true,
            visible: true,
            fullscreen_covered: false,
            mon_left: 0,
            mon_top: 0,
        };
        let primary_fs = TaskbarCandidate {
            fullscreen_covered: true,
            ..primary_ok.clone()
        };
        let sec_right_ok = TaskbarCandidate {
            hwnd_key: 2,
            device_name: r"\\.\DISPLAY2".to_string(),
            is_primary: false,
            visible: true,
            fullscreen_covered: false,
            mon_left: 2560,
            mon_top: 0,
        };
        let sec_left_ok = TaskbarCandidate {
            hwnd_key: 3,
            device_name: r"\\.\DISPLAY5".to_string(),
            is_primary: false,
            visible: true,
            fullscreen_covered: false,
            mon_left: -1920,
            mon_top: 0,
        };
        let sec_left_fs = TaskbarCandidate {
            fullscreen_covered: true,
            ..sec_left_ok.clone()
        };
        let sec_left_hidden = TaskbarCandidate {
            visible: false,
            ..sec_left_ok.clone()
        };

        // 默认（主屏）：正常显示主屏；主屏全屏时直接隐藏，不再跳转到副屏！
        assert_eq!(
            resolve_dock_placement(&[primary_ok.clone()], None),
            DockPlacement::OnTaskbar {
                hwnd_key: 1,
                is_primary: true,
            }
        );
        assert_eq!(
            resolve_dock_placement(&[primary_fs.clone(), sec_right_ok.clone()], None),
            DockPlacement::HiddenByFullscreen
        );
        // 主屏正常、副屏全屏 -> 主屏不受影响
        assert_eq!(
            resolve_dock_placement(&[primary_ok.clone(), sec_left_fs.clone()], None),
            DockPlacement::OnTaskbar {
                hwnd_key: 1,
                is_primary: true,
            }
        );

        // 用户锚定副屏（含大小写不敏感匹配）：主屏全屏时副屏稳稳显示，绝不跳转！
        assert_eq!(
            resolve_dock_placement(
                &[primary_fs.clone(), sec_left_ok.clone()],
                Some(r"\\.\display5")
            ),
            DockPlacement::OnTaskbar {
                hwnd_key: 3,
                is_primary: false,
            }
        );
        // 锚定副屏进入全屏 -> 直接隐藏，绝不跳回主屏！
        assert_eq!(
            resolve_dock_placement(
                &[primary_ok.clone(), sec_left_fs.clone()],
                Some(r"\\.\DISPLAY5")
            ),
            DockPlacement::HiddenByFullscreen
        );
        // 锚定副屏被拔出或副屏未开启任务栏 -> 平滑回退到主屏（并保留主屏全屏隐藏逻辑）
        assert_eq!(
            resolve_dock_placement(&[primary_ok.clone()], Some(r"\\.\DISPLAY5")),
            DockPlacement::OnTaskbar {
                hwnd_key: 1,
                is_primary: true,
            }
        );
        assert_eq!(
            resolve_dock_placement(
                &[primary_ok.clone(), sec_left_hidden.clone()],
                Some(r"\\.\DISPLAY5")
            ),
            DockPlacement::OnTaskbar {
                hwnd_key: 1,
                is_primary: true,
            }
        );
        assert_eq!(
            resolve_dock_placement(
                &[primary_fs.clone(), sec_left_hidden.clone()],
                Some(r"\\.\DISPLAY5")
            ),
            DockPlacement::HiddenByFullscreen
        );

        // 主屏任务栏不可见但选定副屏可见 -> 仍在选定副屏显示
        let primary_hidden = TaskbarCandidate {
            visible: false,
            ..primary_ok.clone()
        };
        assert_eq!(
            resolve_dock_placement(&[primary_hidden, sec_left_ok.clone()], Some(r"\\.\DISPLAY5")),
            DockPlacement::OnTaskbar {
                hwnd_key: 3,
                is_primary: false,
            }
        );

        // 无任何可见任务栏 -> NoTaskbar
        assert_eq!(
            resolve_dock_placement(&[sec_left_hidden], None),
            DockPlacement::NoTaskbar
        );
    }

    #[test]
    fn build_monitor_options_orders_primary_first_and_labels_secondary_directions() {
        let primary = RawMonitorInfo {
            device_name: r"\\.\DISPLAY1".to_string(),
            is_primary: true,
            has_taskbar: true,
            rect: RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
        };
        let left_sec = RawMonitorInfo {
            device_name: r"\\.\DISPLAY5".to_string(),
            is_primary: false,
            has_taskbar: true,
            rect: RECT {
                left: -1920,
                top: 0,
                right: 0,
                bottom: 1080,
            },
        };
        let right_sec = RawMonitorInfo {
            device_name: r"\\.\DISPLAY2".to_string(),
            is_primary: false,
            has_taskbar: false,
            rect: RECT {
                left: 1920,
                top: 0,
                right: 3840,
                bottom: 1080,
            },
        };

        // 单屏
        let single = build_monitor_options(&[primary.clone()]);
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].label, "主屏");
        assert_eq!(single[0].config_value, None);
        assert!(is_monitor_option_selected(&single[0], None));
        assert!(is_monitor_option_selected(&single[0], Some(r"\\.\DISPLAY1")));
        assert!(!is_monitor_option_selected(&single[0], Some(r"\\.\DISPLAY5")));

        // 双屏（左侧副屏）
        let dual = build_monitor_options(&[left_sec.clone(), primary.clone()]);
        assert_eq!(dual.len(), 2);
        assert_eq!(dual[0].label, "主屏");
        assert_eq!(dual[1].label, "副屏 (左)");
        assert_eq!(dual[1].config_value.as_deref(), Some(r"\\.\DISPLAY5"));
        assert!(is_monitor_option_selected(&dual[1], Some(r"\\.\display5")));

        // 三屏（左 + 右，顺序稳定按坐标排序）
        let triple = build_monitor_options(&[right_sec.clone(), primary.clone(), left_sec.clone()]);
        assert_eq!(triple.len(), 3);
        assert_eq!(triple[0].label, "主屏");
        assert_eq!(triple[1].label, "副屏 1 (左)");
        assert!(triple[1].has_taskbar);
        assert_eq!(triple[2].label, "副屏 2 (右)");
        assert!(!triple[2].has_taskbar);

        // 两块副屏都在右侧（方向重复）-> 不带重复方向标签
        let right_sec_2 = RawMonitorInfo {
            device_name: r"\\.\DISPLAY3".to_string(),
            is_primary: false,
            has_taskbar: true,
            rect: RECT {
                left: 3840,
                top: 0,
                right: 5760,
                bottom: 1080,
            },
        };
        let same_side = build_monitor_options(&[primary, right_sec, right_sec_2]);
        assert_eq!(same_side[1].label, "副屏 1");
        assert_eq!(same_side[2].label, "副屏 2");

        // 空输入回退
        let empty = build_monitor_options(&[]);
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].label, "主屏");
        assert!(!empty[0].has_taskbar);
    }

    #[test]
    fn enumerate_monitor_options_live_smoke() {
        let options = enumerate_monitor_options();
        assert!(!options.is_empty());
        assert!(options[0].is_primary);
        assert_eq!(options[0].config_value, None);
        assert_eq!(options[0].label, "主屏");
        for opt in &options {
            assert!(!opt.label.is_empty());
        }
    }

    #[test]
    fn resolve_zorder_fullscreen_handles_topmost_pip_desktop_barrier_and_background_fullscreen() {
        let app = |is_topmost, covers_monitor| ZOrderEntry::AppWindow {
            is_topmost,
            covers_monitor,
        };
        // 顶层普通全屏窗口（游戏 / VS F11）
        assert!(resolve_zorder_fullscreen(&[app(false, true)]));
        // 置顶小画中画覆盖在全屏窗口之上
        assert!(resolve_zorder_fullscreen(&[app(true, false), app(false, true)]));
        // 非置顶普通窗口盖住下方全屏窗口（说明屏幕已被切回普通窗口模式）
        assert!(!resolve_zorder_fullscreen(&[app(false, false), app(false, true)]));
        // Win+D 显示桌面：DesktopBarrier（Progman / WorkerW）在全屏窗口上方 -> 绝不误判为全屏
        assert!(!resolve_zorder_fullscreen(&[
            ZOrderEntry::DesktopBarrier,
            app(false, true)
        ]));
        assert!(!resolve_zorder_fullscreen(&[
            app(true, false),
            ZOrderEntry::DesktopBarrier,
            app(false, true)
        ]));
        // 仅置顶小窗 + 普通最大化窗口
        assert!(!resolve_zorder_fullscreen(&[app(true, false), app(false, false)]));
        // 无窗口
        assert!(!resolve_zorder_fullscreen(&[]));
    }

    #[test]
    fn plan_place_above_taskbar_prevents_non_topmost_and_cross_band_deadlock() {
        // Already above tray with matching topmost -> NoOp (preserve flyouts/tooltips/PiP above Dock)
        assert_eq!(
            plan_place_above_taskbar(true, true, true, true),
            ZOrderAction::NoOp
        );
        assert_eq!(
            plan_place_above_taskbar(true, false, false, false),
            ZOrderAction::NoOp
        );

        // Above tray but topmost flags mismatch -> align topmost state
        assert_eq!(
            plan_place_above_taskbar(true, true, false, true),
            ZOrderAction::PromoteTopmost
        );
        assert_eq!(
            plan_place_above_taskbar(true, false, true, true),
            ZOrderAction::DemoteNotopmost
        );

        // Non-topmost Dock below topmost tray must promote via HWND_TOPMOST even if prev is usable
        assert_eq!(
            plan_place_above_taskbar(false, true, false, true),
            ZOrderAction::PromoteTopmost
        );
        assert_eq!(
            plan_place_above_taskbar(false, true, false, false),
            ZOrderAction::PromoteTopmost
        );

        // Topmost Dock below topmost tray when prev is a higher-band shell/Start window -> PromoteTopmost
        assert_eq!(
            plan_place_above_taskbar(false, true, true, false),
            ZOrderAction::PromoteTopmost
        );

        // Topmost Dock below topmost tray when prev is usable (same band) -> TryAfterPrevThenTopmost
        assert_eq!(
            plan_place_above_taskbar(false, true, true, true),
            ZOrderAction::TryAfterPrevThenTopmost
        );

        // Non-topmost tray scenarios
        assert_eq!(
            plan_place_above_taskbar(false, false, false, true),
            ZOrderAction::TryAfterPrevThenTop
        );
        assert_eq!(
            plan_place_above_taskbar(false, false, false, false),
            ZOrderAction::RaiseTop
        );
    }
}
