#![windows_subsystem = "windows"]

mod config;
mod hid;
mod notify;
mod ui;

use config::{devices_display_eq, load_device_cache, save_device_cache, AppConfig, DeviceBattery, DeviceCategory};
use notify::LowBatteryTracker;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::fs::OpenOptions;
use std::io::Write;
use std::rc::Rc;
use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use ui::d2d::D2dResources;
use ui::{AllDevicesFlyout, DockWindow, TrayMenuFlyout};
use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Register_Notification, CM_Unregister_Notification, CM_NOTIFY_ACTION,
    CM_NOTIFY_ACTION_DEVICEINSTANCEENUMERATED, CM_NOTIFY_ACTION_DEVICEINSTANCEREMOVED,
    CM_NOTIFY_ACTION_DEVICEINSTANCESTARTED, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL,
    CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
    CM_NOTIFY_FILTER_FLAG_ALL_DEVICE_INSTANCES, CM_NOTIFY_FILTER_FLAG_ALL_INTERFACE_CLASSES,
    CM_NOTIFY_FILTER_TYPE_DEVICEINSTANCE, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CR_SUCCESS,
    HCMNOTIFICATION,
};
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_RESPECT_QUIET_TIME,
    NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow,
    DispatchMessageW,
    GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GetWindowThreadProcessId,
    KillTimer, LoadIconW, LoadImageW, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterDeviceNotificationW, RegisterWindowMessageW, SetTimer, SetWindowLongPtrW,
    TranslateMessage, UnregisterDeviceNotification, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE,
    DBT_DEVNODES_CHANGED, DBT_DEVTYP_DEVICEINTERFACE, DEVICE_NOTIFY_ALL_INTERFACE_CLASSES,
    DEVICE_NOTIFY_WINDOW_HANDLE, DEV_BROADCAST_DEVICEINTERFACE_W, EVENT_OBJECT_CLOAKED,
    EVENT_OBJECT_FOCUS, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_CAPTUREEND, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MENUSTART, GWLP_USERDATA, HICON, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, MSG,
    OBJID_WINDOW, SM_CXSMICON, SM_CYSMICON, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP,
    WM_CLOSE, WM_CREATE, WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_LBUTTONUP, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW,
};

const WM_TRAY_CALLBACK: u32 = WM_APP + 1;
const WM_APP_DEVICES_UPDATED: u32 = WM_APP + 2;
const WM_APP_DEVICE_EVENT: u32 = WM_APP + 3;
const WM_APP_ZORDER_EVENT: u32 = WM_APP + 4;
const TRAY_ICON_ID: u32 = 1;
const TIMER_VISIBILITY_ID: usize = 1001;
const TIMER_DEBOUNCE_REFRESH: usize = 1002;
const TIMER_FOLLOWUP_REFRESH: usize = 1003;
const TIMER_ZORDER_BURST: usize = 1004;
const ZORDER_EVENT_ENSURE: u8 = 0b01;
const ZORDER_EVENT_FOREGROUND: u8 = 0b10;
const ZORDER_BURST_INTERVAL_MS: u32 = 25;
const ZORDER_BURST_TICKS: u8 = 8;

static WIN_EVENT_TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static ACTIVE_TRAY_PID: AtomicU32 = AtomicU32::new(0);
static ZORDER_EVENT_FLAGS: AtomicU8 = AtomicU8::new(0);

fn log_msg(s: &str) {
    let p = std::env::temp_dir().join("twopdock.log");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{s}");
    }
}

fn copy_tray_text(dest: &mut [u16], text: &str) {
    let mut pos = 0;
    for ch in text.chars() {
        let len = ch.len_utf16();
        if pos + len >= dest.len() || ch == '\0' {
            break;
        }
        ch.encode_utf16(&mut dest[pos..pos + len]);
        pos += len;
    }
    dest[pos] = 0;
}

fn show_low_battery_alert(hwnd: HWND, device: &DeviceBattery, pct: u8) {
    send_tray_notification(hwnd, "低电量提醒", &format!("电量仅剩 {pct}%，请及时充电：{}", device.name));
}

fn send_tray_notification(hwnd: HWND, title: &str, message: &str) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_WARNING | NIIF_RESPECT_QUIET_TIME,
        ..Default::default()
    };
    copy_tray_text(&mut nid.szInfoTitle, title);
    copy_tray_text(&mut nid.szInfo, message);
    let accepted = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() };
    log_msg(&format!("Tray notification {title}: accepted={accepted}"));
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn load_tray_icon() -> Option<HICON> {
    unsafe {
        let cx = GetSystemMetrics(SM_CXSMICON).max(16);
        let cy = GetSystemMetrics(SM_CYSMICON).max(16);

        if let Ok(hinst) = GetModuleHandleW(None) {
            if let Ok(handle) =
                LoadImageW(hinst, PCWSTR(1 as *const u16), IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR)
            {
                if !handle.is_invalid() {
                    return Some(HICON(handle.0));
                }
            }
        }

        let tray_png = include_bytes!("../assets/tray_icon.png");
        if let Ok(icon) =
            CreateIconFromResourceEx(tray_png, true, 0x0003_0000, cx, cy, LR_DEFAULTCOLOR)
        {
            if !icon.is_invalid() {
                return Some(icon);
            }
        }

        LoadIconW(None, IDI_APPLICATION).ok()
    }
}

struct PollerState {
    interval_secs: u64,
    refresh_gen: u64,
}

struct SharedPoller {
    state: Mutex<PollerState>,
    latest_devices: Mutex<Vec<DeviceBattery>>,
    wake: Condvar,
}

impl SharedPoller {
    fn request_refresh(&self) {
        let mut st = self.state.lock().unwrap();
        st.refresh_gen = st.refresh_gen.wrapping_add(1);
        self.wake.notify_all();
    }
}

unsafe extern "system" fn cm_notify_callback(
    _hnotify: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    _eventdata: *const CM_NOTIFY_EVENT_DATA,
    _eventdatasize: u32,
) -> u32 {
    if matches!(
        action,
        CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL
            | CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL
            | CM_NOTIFY_ACTION_DEVICEINSTANCESTARTED
            | CM_NOTIFY_ACTION_DEVICEINSTANCEREMOVED
            | CM_NOTIFY_ACTION_DEVICEINSTANCEENUMERATED
    ) && !context.is_null()
    {
        let _ = PostMessageW(
            HWND(context as *mut _),
            WM_APP_DEVICE_EVENT,
            WPARAM(0),
            LPARAM(0),
        );
    }
    0
}

struct WakeActivityMonitor {
    has_sleeping_mouse: bool,
    has_sleeping_keyboard: bool,
    last_cursor: Option<(i32, i32)>,
    last_input_time: Option<u32>,
    cursor_idle_ticks: u32,
    input_idle_ticks: u32,
    mouse_wake_attempts: u8,
    input_wake_attempts: u8,
    last_trigger: Option<Instant>,
}

impl WakeActivityMonitor {
    fn new() -> Self {
        Self {
            has_sleeping_mouse: false,
            has_sleeping_keyboard: false,
            last_cursor: None,
            last_input_time: None,
            cursor_idle_ticks: 0,
            input_idle_ticks: 0,
            mouse_wake_attempts: 0,
            input_wake_attempts: 0,
            last_trigger: None,
        }
    }

    fn update_devices(&mut self, devices: &[DeviceBattery], snapshot: Option<((i32, i32), u32)>) {
        let sleeping_mouse = devices
            .iter()
            .any(|d| !d.online && d.category == DeviceCategory::Mouse);
        let sleeping_keyboard = devices
            .iter()
            .any(|d| !d.online && d.category == DeviceCategory::Keyboard);

        if sleeping_mouse && !self.has_sleeping_mouse {
            self.mouse_wake_attempts = 0;
            self.input_wake_attempts = 0;
            if let Some((pos, input_time)) = snapshot {
                if self.last_cursor.is_none() {
                    self.last_cursor = Some(pos);
                }
                if self.last_input_time.is_none() {
                    self.last_input_time = Some(input_time);
                }
            }
        } else if !sleeping_mouse && self.has_sleeping_mouse {
            self.mouse_wake_attempts = 0;
            if !sleeping_keyboard {
                self.input_wake_attempts = 0;
                self.last_trigger = None;
            }
        }

        if sleeping_keyboard && !self.has_sleeping_keyboard {
            self.input_wake_attempts = 0;
            if let Some((pos, input_time)) = snapshot {
                if self.last_cursor.is_none() {
                    self.last_cursor = Some(pos);
                }
                if self.last_input_time.is_none() {
                    self.last_input_time = Some(input_time);
                }
            }
        } else if !sleeping_keyboard && self.has_sleeping_keyboard {
            self.input_wake_attempts = 0;
            if !sleeping_mouse {
                self.last_trigger = None;
            }
        }

        self.has_sleeping_mouse = sleeping_mouse;
        self.has_sleeping_keyboard = sleeping_keyboard;
    }

    fn tick(&mut self, now: Instant, cur_pos: (i32, i32), cur_input_time: u32) -> bool {
        let cursor_moved = self.last_cursor.is_some_and(|p| p != cur_pos);
        let input_changed = self.last_input_time.is_some_and(|t| t != cur_input_time);
        self.last_cursor = Some(cur_pos);
        self.last_input_time = Some(cur_input_time);

        if cursor_moved {
            if self.cursor_idle_ticks >= 6 {
                self.mouse_wake_attempts = 0;
            }
            self.cursor_idle_ticks = 0;
        } else {
            self.cursor_idle_ticks = self.cursor_idle_ticks.saturating_add(1);
        }

        if input_changed {
            if self.input_idle_ticks >= 6 {
                self.input_wake_attempts = 0;
            }
            self.input_idle_ticks = 0;
        } else {
            self.input_idle_ticks = self.input_idle_ticks.saturating_add(1);
        }

        if !self.has_sleeping_mouse && !self.has_sleeping_keyboard {
            return false;
        }

        if self
            .last_trigger
            .is_some_and(|t| now.duration_since(t) < Duration::from_secs(3))
        {
            return false;
        }

        if self.has_sleeping_mouse && cursor_moved && self.mouse_wake_attempts < 2 {
            self.mouse_wake_attempts += 1;
            self.input_wake_attempts = self.input_wake_attempts.max(1);
            self.last_trigger = Some(now);
            return true;
        }

        if (self.has_sleeping_mouse || self.has_sleeping_keyboard)
            && input_changed
            && self.input_wake_attempts < 1
        {
            self.input_wake_attempts += 1;
            self.last_trigger = Some(now);
            return true;
        }

        false
    }
}

fn query_input_snapshot() -> Option<((i32, i32), u32)> {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_err() {
            return None;
        }
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        let input_time = if GetLastInputInfo(&mut lii).as_bool() {
            lii.dwTime
        } else {
            0
        };
        Some(((pt.x, pt.y), input_time))
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    let target_val = WIN_EVENT_TARGET_HWND.load(Ordering::Acquire);
    if target_val == 0 {
        return;
    }
    let flag = if event == EVENT_SYSTEM_FOREGROUND {
        ZORDER_EVENT_FOREGROUND
    } else if event == EVENT_OBJECT_CLOAKED || event == EVENT_OBJECT_UNCLOAKED {
        if id_object == OBJID_WINDOW.0 && !hwnd.is_invalid() {
            ZORDER_EVENT_ENSURE
        } else {
            0
        }
    } else if (EVENT_SYSTEM_MENUSTART..=EVENT_SYSTEM_CAPTUREEND).contains(&event)
        || event == EVENT_OBJECT_FOCUS
    {
        let tray_pid = ACTIVE_TRAY_PID.load(Ordering::Relaxed);
        if tray_pid != 0 && !hwnd.is_invalid() {
            let mut pid: u32 = 0;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == tray_pid {
                ZORDER_EVENT_ENSURE
            } else {
                0
            }
        } else {
            0
        }
    } else {
        0
    };
    if flag != 0 && ZORDER_EVENT_FLAGS.fetch_or(flag, Ordering::AcqRel) == 0 {
        let _ = PostMessageW(
            HWND(target_val as *mut c_void),
            WM_APP_ZORDER_EVENT,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

fn register_tray_icon(hwnd: HWND, tray_icon: Option<HICON>) {
    unsafe {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_CALLBACK,
            hIcon: tray_icon.unwrap_or_default(),
            ..Default::default()
        };
        let tip = to_wide("TwopDock");
        let copy_len = tip.len().min(nid.szTip.len());
        nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
        let tray_ok = Shell_NotifyIconW(NIM_ADD, &nid);
        let err = GetLastError();
        log_msg(&format!(
            "Shell_NotifyIconW NIM_ADD = {tray_ok:?} icon={tray_icon:?} err={err:?}"
        ));
        if !tray_ok.as_bool() {
            if let Ok(def_icon) = LoadIconW(None, IDI_APPLICATION) {
                nid.hIcon = def_icon;
                nid.uFlags = NIF_MESSAGE | NIF_ICON;
                let retry = Shell_NotifyIconW(NIM_ADD, &nid);
                log_msg(&format!(
                    "Shell_NotifyIconW retry(IDI_APPLICATION) = {retry:?} err={:?}",
                    GetLastError()
                ));
            }
        }
    }
}

struct AppController {
    config: Rc<RefCell<AppConfig>>,
    dock: Rc<DockWindow>,
    all_flyout: Rc<AllDevicesFlyout>,
    tray_menu: Rc<TrayMenuFlyout>,
    poller: Arc<SharedPoller>,
    wake_monitor: RefCell<WakeActivityMonitor>,
    initial_poll_done: Cell<bool>,
    zorder_burst_remaining: Cell<u8>,
    low_battery_tracker: RefCell<LowBatteryTracker>,
    tray_icon: Option<HICON>,
    wm_taskbar_created: u32,
}

fn sync_dock_visibility(ctrl: &AppController) -> bool {
    let tick = ctrl.dock.tick_visibility_and_position();
    ACTIVE_TRAY_PID.store(ctrl.dock.active_tray_pid(), Ordering::Relaxed);
    if tick.newly_entered_fullscreen {
        ctrl.all_flyout.hide();
        ctrl.tray_menu.hide();
    } else {
        ctrl.all_flyout.sync_taskbar_hidden();
    }
    tick.is_fullscreen
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        log_msg(&format!("PANIC: {info}"));
    }));
    log_msg(&format!("=== Starting TwopDock v{} ===", env!("CARGO_PKG_VERSION")));

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let mutex_name = to_wide("Local\\TwopDockSingleInstanceMutex");
        let _mutex = CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr()));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            log_msg("Already running, exiting");
            return;
        }
    }

    config::migrate_legacy_app_data();
    config::migrate_legacy_autostart();

    let d2d = match D2dResources::new() {
        Ok(d) => Rc::new(d),
        Err(e) => {
            log_msg(&format!("D2dResources::new failed: {e:?}"));
            return;
        }
    };
    log_msg("D2D ok");

    let config = Rc::new(RefCell::new(AppConfig::load()));
    let cached_devices = load_device_cache();
    let poller = Arc::new(SharedPoller {
        state: Mutex::new(PollerState {
            interval_secs: config.borrow().poll_interval_secs,
            refresh_gen: 0,
        }),
        latest_devices: Mutex::new(cached_devices.clone()),
        wake: Condvar::new(),
    });

    let msg_hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).unwrap();
        let cls = to_wide("TwopDockMsgHost");
        let title = to_wide("TwopDock");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        match CreateWindowExW(
            Default::default(),
            PCWSTR(cls.as_ptr()),
            PCWSTR(title.as_ptr()),
            Default::default(),
            0,
            0,
            0,
            0,
            HWND::default(),
            None,
            hinstance,
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                log_msg(&format!("CreateWindowExW msg_hwnd failed: {e:?}"));
                return;
            }
        }
    };
    log_msg("msg_hwnd ok");

    let poller_refresh = poller.clone();
    let trigger_refresh: Rc<dyn Fn()> = Rc::new(move || {
        poller_refresh.request_refresh();
    });

    let dock_cell: Rc<RefCell<Option<Rc<DockWindow>>>> = Rc::new(RefCell::new(None));
    let dock_cell_cfg = dock_cell.clone();
    let cfg_cb = config.clone();
    let poller_cfg = poller.clone();
    let on_config_changed: Rc<dyn Fn()> = Rc::new(move || {
        let c = cfg_cb.borrow().clone();
        {
            let mut st = poller_cfg.state.lock().unwrap();
            st.interval_secs = c.poll_interval_secs;
            st.refresh_gen = st.refresh_gen.wrapping_add(1);
        }
        poller_cfg.wake.notify_all();
        let devs = poller_cfg.latest_devices.lock().unwrap().clone();
        if let Some(dock) = dock_cell_cfg.borrow().as_ref() {
            dock.update_devices(&devs, &c);
            ACTIVE_TRAY_PID.store(dock.active_tray_pid(), Ordering::Relaxed);
        }
    });

    let all_flyout = Rc::new(
        AllDevicesFlyout::new(
            d2d.clone(),
            config.clone(),
            on_config_changed,
            trigger_refresh.clone(),
        )
        .unwrap(),
    );
    log_msg("all_flyout ok");

    let all_for_dock = all_flyout.clone();
    let dock_cell_cb = dock_cell.clone();
    let on_open_all: Rc<dyn Fn()> = Rc::new(move || {
        if let Some(dock) = dock_cell_cb.borrow().as_ref() {
            all_for_dock.toggle(dock.dock_rect());
        }
    });

    let all_for_hover = all_flyout.clone();
    let is_flyout_open: Rc<dyn Fn() -> bool> = Rc::new(move || all_for_hover.is_visible());

    let dock = Rc::new(
        DockWindow::new(d2d.clone(), on_open_all, trigger_refresh, is_flyout_open).unwrap(),
    );
    *dock_cell.borrow_mut() = Some(dock.clone());
    log_msg("dock ok");

    let all_for_tray = all_flyout.clone();
    let dock_for_tray = dock.clone();
    let on_open_main: Rc<dyn Fn()> = Rc::new(move || {
        all_for_tray.show(dock_for_tray.dock_rect());
    });

    let on_quit: Rc<dyn Fn()> = Rc::new(|| unsafe {
        PostQuitMessage(0);
    });

    let tray_menu = Rc::new(TrayMenuFlyout::new(d2d.clone(), on_open_main, on_quit).unwrap());
    log_msg("tray_menu ok");

    let tray_icon = load_tray_icon();
    let wm_taskbar_created = unsafe {
        let msg_name = to_wide("TaskbarCreated");
        RegisterWindowMessageW(PCWSTR(msg_name.as_ptr()))
    };

    let controller = Rc::new(AppController {
        config: config.clone(),
        dock: dock.clone(),
        all_flyout: all_flyout.clone(),
        tray_menu: tray_menu.clone(),
        poller: poller.clone(),
        wake_monitor: RefCell::new(WakeActivityMonitor::new()),
        initial_poll_done: Cell::new(false),
        zorder_burst_remaining: Cell::new(0),
        low_battery_tracker: RefCell::new(LowBatteryTracker::default()),
        tray_icon,
        wm_taskbar_created,
    });
    let ctrl_ptr = Rc::into_raw(controller.clone());
    unsafe {
        SetWindowLongPtrW(msg_hwnd, GWLP_USERDATA, ctrl_ptr as isize);
    }

    register_tray_icon(msg_hwnd, tray_icon);
    unsafe {
        let _ = SetTimer(msg_hwnd, TIMER_VISIBILITY_ID, 500, None);
    }

    let poller_bg = poller.clone();
    let target_hwnd_val = msg_hwnd.0 as isize;
    let initial_prev = cached_devices.clone();
    thread::spawn(move || {
        let mut prev: Vec<DeviceBattery> = initial_prev;
        let mut last_cache_save = Instant::now();
        let mut first_poll = true;
        loop {
            let start_gen = poller_bg.state.lock().unwrap().refresh_gen;
            let devs = hid::collect_all_batteries(&prev);
            let state_changed = !devices_display_eq(&prev, &devs);
            if first_poll || state_changed {
                log_msg(&format!(
                    "Collected {} devices (name, battery, online, charging): {:?}",
                    devs.len(),
                    devs.iter()
                        .map(|d| (&d.name, d.percentage, d.online, d.charging))
                        .collect::<Vec<_>>()
                ));
                first_poll = false;
            }
            let periodic_save =
                devs.iter().any(|d| d.online) && last_cache_save.elapsed() >= Duration::from_secs(300);
            if state_changed || periodic_save {
                save_device_cache(&devs);
                last_cache_save = Instant::now();
            }
            prev = devs.clone();
            *poller_bg.latest_devices.lock().unwrap() = devs;
            unsafe {
                let _ = PostMessageW(
                    HWND(target_hwnd_val as *mut _),
                    WM_APP_DEVICES_UPDATED,
                    WPARAM(0),
                    LPARAM(0),
                );
            }

            let guard = poller_bg.state.lock().unwrap();
            if guard.refresh_gen != start_gen {
                continue;
            }
            let secs = guard.interval_secs.max(5);
            let _ = poller_bg
                .wake
                .wait_timeout(guard, Duration::from_secs(secs));
        }
    });

    // 注册设备插拔与蓝牙连接状态事件监听（事件驱动秒级响应，平时零开销休眠）
    let dev_notify = unsafe {
        let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
            dbcc_size: std::mem::size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>() as u32,
            dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE.0,
            ..Default::default()
        };
        let res = RegisterDeviceNotificationW(
            HANDLE(msg_hwnd.0),
            &filter as *const _ as *const c_void,
            DEVICE_NOTIFY_WINDOW_HANDLE | DEVICE_NOTIFY_ALL_INTERFACE_CLASSES,
        );
        log_msg(&format!("RegisterDeviceNotificationW = {:?}", res.is_ok()));
        res.ok()
    };

    let (cm_iface_notify, cm_inst_notify) = unsafe {
        let mut iface_filter = CM_NOTIFY_FILTER {
            cbSize: std::mem::size_of::<CM_NOTIFY_FILTER>() as u32,
            Flags: CM_NOTIFY_FILTER_FLAG_ALL_INTERFACE_CLASSES,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            ..Default::default()
        };
        let mut h_iface = HCMNOTIFICATION::default();
        let cr_iface = CM_Register_Notification(
            &mut iface_filter,
            Some(msg_hwnd.0 as *const c_void),
            Some(cm_notify_callback),
            &mut h_iface,
        );
        log_msg(&format!("CM_Register_Notification(iface) = {:?}", cr_iface));

        let mut inst_filter = CM_NOTIFY_FILTER {
            cbSize: std::mem::size_of::<CM_NOTIFY_FILTER>() as u32,
            Flags: CM_NOTIFY_FILTER_FLAG_ALL_DEVICE_INSTANCES,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINSTANCE,
            ..Default::default()
        };
        let mut h_inst = HCMNOTIFICATION::default();
        let cr_inst = CM_Register_Notification(
            &mut inst_filter,
            Some(msg_hwnd.0 as *const c_void),
            Some(cm_notify_callback),
            &mut h_inst,
        );
        log_msg(&format!("CM_Register_Notification(inst) = {:?}", cr_inst));

        (
            (cr_iface == CR_SUCCESS).then_some(h_iface),
            (cr_inst == CR_SUCCESS).then_some(h_inst),
        )
    };

    controller
        .wake_monitor
        .borrow_mut()
        .update_devices(&cached_devices, query_input_snapshot());
    dock.update_devices(&cached_devices, &config.borrow());
    all_flyout.update_devices(&cached_devices);
    let _ = dock.tick_visibility_and_position();
    ACTIVE_TRAY_PID.store(dock.active_tray_pid(), Ordering::Relaxed);
    WIN_EVENT_TARGET_HWND.store(msg_hwnd.0 as isize, Ordering::Release);

    let win_event_hooks = unsafe {
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let h_fg = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_CAPTUREEND,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        );
        let h_focus = SetWinEventHook(
            EVENT_OBJECT_FOCUS,
            EVENT_OBJECT_FOCUS,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        );
        let h_cloak = SetWinEventHook(
            EVENT_OBJECT_CLOAKED,
            EVENT_OBJECT_UNCLOAKED,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        );
        log_msg(&format!(
            "SetWinEventHook: fg={} focus={} cloak={}",
            !h_fg.is_invalid(),
            !h_focus.is_invalid(),
            !h_cloak.is_invalid()
        ));
        [h_fg, h_focus, h_cloak]
    };
    log_msg("Entering message loop");

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        WIN_EVENT_TARGET_HWND.store(0, Ordering::Release);
        for hook in win_event_hooks {
            if !hook.is_invalid() {
                let _ = UnhookWinEvent(hook);
            }
        }

        if let Some(h) = cm_inst_notify {
            let _ = CM_Unregister_Notification(h);
        }
        if let Some(h) = cm_iface_notify {
            let _ = CM_Unregister_Notification(h);
        }
        if let Some(h) = dev_notify {
            let _ = UnregisterDeviceNotification(h);
        }

        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: msg_hwnd,
            uID: TRAY_ICON_ID,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        if let Some(ic) = tray_icon {
            let _ = DestroyIcon(ic);
        }
    }
    log_msg("Exited message loop");
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        return LRESULT(0);
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const AppController;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let ctrl = &*ptr;

    match msg {
        WM_APP_DEVICES_UPDATED => {
            let devs = ctrl.poller.latest_devices.lock().unwrap().clone();
            let cfg = ctrl.config.borrow().clone();
            let alerts = ctrl.low_battery_tracker.borrow_mut().update(&devs, &cfg);
            for (device, pct) in alerts {
                show_low_battery_alert(hwnd, device, pct);
            }
            ctrl.wake_monitor
                .borrow_mut()
                .update_devices(&devs, query_input_snapshot());
            ctrl.dock.update_devices(&devs, &cfg);
            ACTIVE_TRAY_PID.store(ctrl.dock.active_tray_pid(), Ordering::Relaxed);
            ctrl.all_flyout.update_devices(&devs);
            if !ctrl.initial_poll_done.replace(true) && devs.iter().any(|d| !d.online) {
                let _ = SetTimer(hwnd, TIMER_FOLLOWUP_REFRESH, 1500, None);
            }
            LRESULT(0)
        }
        WM_DEVICECHANGE => {
            let evt = wparam.0 as u32;
            if matches!(evt, DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE | DBT_DEVNODES_CHANGED) {
                let _ = SetTimer(hwnd, TIMER_DEBOUNCE_REFRESH, 400, None);
            }
            LRESULT(0)
        }
        WM_APP_DEVICE_EVENT => {
            let _ = SetTimer(hwnd, TIMER_DEBOUNCE_REFRESH, 400, None);
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            let _ = sync_dock_visibility(ctrl);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_VISIBILITY_ID {
                let _ = sync_dock_visibility(ctrl);
                if let Some((pos, input_time)) = query_input_snapshot() {
                    if ctrl
                        .wake_monitor
                        .borrow_mut()
                        .tick(Instant::now(), pos, input_time)
                    {
                        ctrl.poller.request_refresh();
                        let _ = SetTimer(hwnd, TIMER_FOLLOWUP_REFRESH, 1500, None);
                    }
                }
            } else if wparam.0 == TIMER_DEBOUNCE_REFRESH {
                let _ = KillTimer(hwnd, TIMER_DEBOUNCE_REFRESH);
                ctrl.poller.request_refresh();
                // 部分蓝牙设备连接后约 1s 才写入 PnP 电量属性，补充一次延迟跟随刷新
                let _ = SetTimer(hwnd, TIMER_FOLLOWUP_REFRESH, 1500, None);
            } else if wparam.0 == TIMER_FOLLOWUP_REFRESH {
                let _ = KillTimer(hwnd, TIMER_FOLLOWUP_REFRESH);
                ctrl.poller.request_refresh();
            } else if wparam.0 == TIMER_ZORDER_BURST {
                ctrl.dock.ensure_zorder_above_active_tray();
                let rem = ctrl.zorder_burst_remaining.get().saturating_sub(1);
                ctrl.zorder_burst_remaining.set(rem);
                if rem == 0 {
                    let _ = KillTimer(hwnd, TIMER_ZORDER_BURST);
                }
            }
            LRESULT(0)
        }
        WM_APP_ZORDER_EVENT => {
            let flags = ZORDER_EVENT_FLAGS.swap(0, Ordering::AcqRel);
            if (flags & ZORDER_EVENT_FOREGROUND) != 0 {
                let is_fullscreen = sync_dock_visibility(ctrl);
                if is_fullscreen {
                    ctrl.zorder_burst_remaining.set(0);
                    let _ = KillTimer(hwnd, TIMER_ZORDER_BURST);
                } else {
                    ctrl.zorder_burst_remaining.set(ZORDER_BURST_TICKS);
                    let _ = SetTimer(hwnd, TIMER_ZORDER_BURST, ZORDER_BURST_INTERVAL_MS, None);
                }
            } else if (flags & ZORDER_EVENT_ENSURE) != 0 {
                ctrl.dock.ensure_zorder_above_active_tray();
                ctrl.zorder_burst_remaining.set(ZORDER_BURST_TICKS);
                let _ = SetTimer(hwnd, TIMER_ZORDER_BURST, ZORDER_BURST_INTERVAL_MS, None);
            }
            LRESULT(0)
        }
        WM_TRAY_CALLBACK => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_LBUTTONUP {
                ctrl.all_flyout.toggle(ctrl.dock.dock_rect());
            } else if event == WM_RBUTTONUP {
                ctrl.tray_menu.show_near_cursor();
            }
            LRESULT(0)
        }
        _ if ctrl.wm_taskbar_created != 0 && msg == ctrl.wm_taskbar_created => {
            log_msg("TaskbarCreated received; re-registering tray icon and syncing Dock");
            register_tray_icon(hwnd, ctrl.tray_icon);
            let _ = sync_dock_visibility(ctrl);
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_notification_text_reserves_nul_and_preserves_utf16_pairs() {
        let mut text = [0u16; 4];
        copy_tray_text(&mut text, "电🎮池");
        assert_eq!(text[3], 0);
        assert_eq!(String::from_utf16(&text[..3]).unwrap(), "电🎮");

        let mut short = [0u16; 3];
        copy_tray_text(&mut short, "电🎮");
        assert_eq!(short, ['电' as u16, 0, 0]);
    }

    fn mock_dev(category: DeviceCategory, online: bool) -> DeviceBattery {
        DeviceBattery {
            id: "dev_1".to_string(),
            name: "Test Device".to_string(),
            category,
            percentage: Some(80),
            charging: false,
            online,
            connection: "2.4G 无线".to_string(),
            last_seen_online_ts: None,
        }
    }

    #[test]
    fn wake_monitor_triggers_immediately_when_cursor_moves_with_sleeping_mouse() {
        let mut mon = WakeActivityMonitor::new();
        let t0 = Instant::now();
        mon.update_devices(&[mock_dev(DeviceCategory::Mouse, false)], Some(((100, 100), 1000)));
        assert!(!mon.tick(t0, (100, 100), 1000));
        assert!(mon.tick(t0 + Duration::from_millis(500), (120, 100), 1500));
    }

    #[test]
    fn wake_monitor_triggers_on_click_without_cursor_move() {
        let mut mon = WakeActivityMonitor::new();
        let t0 = Instant::now();
        mon.update_devices(&[mock_dev(DeviceCategory::Mouse, false)], Some(((100, 100), 1000)));
        assert!(mon.tick(t0 + Duration::from_millis(500), (100, 100), 1500));
    }

    #[test]
    fn wake_monitor_does_not_trigger_when_all_devices_online() {
        let mut mon = WakeActivityMonitor::new();
        let t0 = Instant::now();
        mon.update_devices(&[mock_dev(DeviceCategory::Mouse, true)], Some(((100, 100), 1000)));
        assert!(!mon.tick(t0 + Duration::from_millis(500), (200, 200), 1500));
    }

    #[test]
    fn wake_monitor_throttles_continuous_movement_and_rearms_after_idle() {
        let mut mon = WakeActivityMonitor::new();
        let t0 = Instant::now();
        mon.update_devices(&[mock_dev(DeviceCategory::Mouse, false)], Some(((0, 0), 1000)));

        // First movement triggers immediately
        assert!(mon.tick(t0, (10, 0), 1100));
        // Within 3s cooldown -> suppressed
        assert!(!mon.tick(t0 + Duration::from_secs(1), (20, 0), 2100));
        // Second attempt after 3s cooldown -> allowed
        assert!(mon.tick(t0 + Duration::from_secs(3), (30, 0), 4100));
        // Further continuous movement -> throttled (no endless polling)
        assert!(!mon.tick(t0 + Duration::from_secs(7), (40, 0), 8100));

        // Cursor stays still for 6 ticks (3s)
        for i in 1..=6 {
            assert!(!mon.tick(t0 + Duration::from_secs(7) + Duration::from_millis(500 * i), (40, 0), 8100));
        }
        // Moving again after idle re-arms and triggers
        assert!(mon.tick(t0 + Duration::from_secs(11), (50, 0), 12100));
    }

    #[test]
    fn wake_monitor_keyboard_typing_does_not_block_subsequent_mouse_move() {
        let mut mon = WakeActivityMonitor::new();
        let t0 = Instant::now();
        mon.update_devices(&[mock_dev(DeviceCategory::Mouse, false)], Some(((100, 100), 1000)));

        // Typing on keyboard (cursor still, input_time changes)
        assert!(mon.tick(t0, (100, 100), 1500));
        // More typing after 4s -> does not spam
        assert!(!mon.tick(t0 + Duration::from_secs(4), (100, 100), 5500));
        // Then user moves mouse -> triggers immediately!
        assert!(mon.tick(t0 + Duration::from_secs(5), (150, 100), 6500));
    }
}
