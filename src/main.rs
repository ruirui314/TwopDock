#![windows_subsystem = "windows"]

mod config;
mod hid;
mod ui;

use config::{AppConfig, DeviceBattery};
use std::cell::RefCell;
use std::fs::OpenOptions;
use std::io::Write;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;
use ui::d2d::D2dResources;
use ui::{AllDevicesFlyout, DockWindow, SettingsFlyout};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, CreateWindowExW, DefWindowProcW, DestroyIcon, DispatchMessageW,
    GetMessageW, GetWindowLongPtrW, LoadIconW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetTimer, SetWindowLongPtrW, TranslateMessage, GWLP_USERDATA, HICON, ICONINFO,
    IDI_APPLICATION, MSG, WM_APP, WM_CREATE, WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW,
};

const WM_TRAY_CALLBACK: u32 = WM_APP + 1;
const WM_APP_DEVICES_UPDATED: u32 = WM_APP + 2;
const TIMER_VISIBILITY_ID: usize = 1001;

fn log_msg(s: &str) {
    let p = std::env::temp_dir().join("battery_dock.log");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{s}");
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn create_battery_tray_icon() -> Option<HICON> {
    use windows::Win32::Graphics::Gdi::{
        CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };

    let w = 16i32;
    let h = 16i32;
    unsafe {
        let hdc = CreateCompatibleDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(hbm_color) = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(hdc);
            return LoadIconW(None, IDI_APPLICATION).ok();
        };

        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
        pixels.fill(0);
        let mut set_px = |x: i32, y: i32, r: u8, g: u8, b: u8, a: u8| {
            if x >= 0 && x < w && y >= 0 && y < h {
                pixels[(y * w + x) as usize] =
                    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
            }
        };

        for x in 1..=12 {
            set_px(x, 4, 243, 243, 243, 255);
            set_px(x, 11, 243, 243, 243, 255);
        }
        for y in 4..=11 {
            set_px(1, y, 243, 243, 243, 255);
            set_px(12, y, 243, 243, 243, 255);
        }
        for y in 6..=9 {
            set_px(13, y, 243, 243, 243, 255);
            set_px(14, y, 243, 243, 243, 255);
        }
        for y in 6..=9 {
            for x in 3..=9 {
                set_px(x, y, 96, 205, 255, 255);
            }
        }

        let mask_bits = [0u16; 16];
        let hbm_mask = CreateBitmap(w, h, 1, 1, Some(mask_bits.as_ptr() as *const _));
        let ii = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let icon = CreateIconIndirect(&ii).ok();
        let _ = DeleteObject(hbm_color);
        let _ = DeleteObject(hbm_mask);
        let _ = DeleteDC(hdc);
        icon.or_else(|| LoadIconW(None, IDI_APPLICATION).ok())
    }
}

struct SharedPoller {
    interval_secs: Mutex<u64>,
    latest_devices: Mutex<Vec<DeviceBattery>>,
    wake: Condvar,
}

struct AppController {
    config: Rc<RefCell<AppConfig>>,
    dock: Rc<DockWindow>,
    all_flyout: Rc<AllDevicesFlyout>,
    settings_flyout: Rc<SettingsFlyout>,
    poller: Arc<SharedPoller>,
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        log_msg(&format!("PANIC: {info}"));
    }));
    log_msg("=== Starting battery_dock ===");

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let mutex_name = to_wide("Local\\BatteryDockSingleInstanceMutex");
        let _mutex = CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr()));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            log_msg("Already running, exiting");
            return;
        }
    }

    let d2d = match D2dResources::new() {
        Ok(d) => Rc::new(d),
        Err(e) => {
            log_msg(&format!("D2dResources::new failed: {e:?}"));
            return;
        }
    };
    log_msg("D2D ok");

    let config = Rc::new(RefCell::new(AppConfig::load()));
    let poller = Arc::new(SharedPoller {
        interval_secs: Mutex::new(config.borrow().poll_interval_secs),
        latest_devices: Mutex::new(Vec::new()),
        wake: Condvar::new(),
    });

    let msg_hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).unwrap();
        let cls = to_wide("BatteryDockMsgHost");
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
            PCWSTR::null(),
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
        poller_refresh.wake.notify_all();
    });

    let all_flyout = Rc::new(
        AllDevicesFlyout::new(d2d.clone(), trigger_refresh.clone()).unwrap(),
    );
    log_msg("all_flyout ok");

    let all_for_dock = all_flyout.clone();
    let dock_cell: Rc<RefCell<Option<Rc<DockWindow>>>> = Rc::new(RefCell::new(None));
    let dock_cell_cb = dock_cell.clone();

    let on_open_all: Rc<dyn Fn()> = Rc::new(move || {
        if let Some(dock) = dock_cell_cb.borrow().as_ref() {
            all_for_dock.toggle(dock.dock_rect());
        }
    });

    let dock = Rc::new(
        DockWindow::new(d2d.clone(), on_open_all, trigger_refresh.clone()).unwrap(),
    );
    *dock_cell.borrow_mut() = Some(dock.clone());
    log_msg("dock ok");

    let dock_cfg = dock.clone();
    let cfg_cb = config.clone();
    let poller_cfg = poller.clone();
    let on_config_changed: Rc<dyn Fn()> = Rc::new(move || {
        let c = cfg_cb.borrow().clone();
        *poller_cfg.interval_secs.lock().unwrap() = c.poll_interval_secs;
        poller_cfg.wake.notify_all();
        let devs = poller_cfg.latest_devices.lock().unwrap().clone();
        dock_cfg.update_devices(&devs, &c);
    });

    let on_quit: Rc<dyn Fn()> = Rc::new(|| unsafe {
        PostQuitMessage(0);
    });

    let settings_flyout = Rc::new(
        SettingsFlyout::new(
            d2d.clone(),
            config.clone(),
            on_config_changed,
            trigger_refresh,
            on_quit,
        )
        .unwrap(),
    );
    log_msg("settings_flyout ok");

    let controller = Rc::new(AppController {
        config: config.clone(),
        dock: dock.clone(),
        all_flyout: all_flyout.clone(),
        settings_flyout: settings_flyout.clone(),
        poller: poller.clone(),
    });
    let ctrl_ptr = Rc::into_raw(controller.clone());
    unsafe {
        SetWindowLongPtrW(msg_hwnd, GWLP_USERDATA, ctrl_ptr as isize);
    }

    let tray_icon = create_battery_tray_icon();
    unsafe {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: msg_hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_CALLBACK,
            hIcon: tray_icon.unwrap_or_default(),
            ..Default::default()
        };
        let tip = to_wide("外设电量 Dock (左键全部外设 / 右键设置)");
        let copy_len = tip.len().min(nid.szTip.len());
        nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
        let tray_ok = Shell_NotifyIconW(NIM_ADD, &nid);
        let err = GetLastError();
        log_msg(&format!("Shell_NotifyIconW NIM_ADD = {tray_ok:?} icon={:?} err={err:?}", tray_icon));
        if !tray_ok.as_bool() {
            if let Ok(def_icon) = LoadIconW(None, IDI_APPLICATION) {
                nid.hIcon = def_icon;
                nid.uFlags = NIF_MESSAGE | NIF_ICON;
                let retry = Shell_NotifyIconW(NIM_ADD, &nid);
                log_msg(&format!("Shell_NotifyIconW retry(IDI_APPLICATION) = {retry:?} err={:?}", GetLastError()));
            }
        }
        let _ = SetTimer(msg_hwnd, TIMER_VISIBILITY_ID, 500, None);
    }

    let poller_bg = poller.clone();
    let target_hwnd_val = msg_hwnd.0 as isize;
    thread::spawn(move || {
        let mut prev: Vec<DeviceBattery> = Vec::new();
        loop {
            let devs = hid::collect_all_batteries(&prev);
            log_msg(&format!("Collected {} devices: {:?}", devs.len(), devs.iter().map(|d| (&d.name, d.percentage, d.online)).collect::<Vec<_>>()));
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

            let secs = *poller_bg.interval_secs.lock().unwrap();
            let guard = poller_bg.interval_secs.lock().unwrap();
            let _ = poller_bg
                .wake
                .wait_timeout(guard, Duration::from_secs(secs.max(5)));
        }
    });

    dock.update_devices(&[], &config.borrow());
    dock.tick_visibility_and_position();
    log_msg("Entering message loop");

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: msg_hwnd,
            uID: 1,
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
            log_msg("WM_APP_DEVICES_UPDATED start");
            let devs = ctrl.poller.latest_devices.lock().unwrap().clone();
            let cfg = ctrl.config.borrow().clone();
            ctrl.dock.update_devices(&devs, &cfg);
            log_msg("WM_APP_DEVICES_UPDATED dock updated");
            ctrl.all_flyout.update_devices(&devs);
            log_msg("WM_APP_DEVICES_UPDATED done");
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_VISIBILITY_ID {
                ctrl.dock.tick_visibility_and_position();
            }
            LRESULT(0)
        }
        WM_TRAY_CALLBACK => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_LBUTTONUP {
                ctrl.all_flyout.toggle(ctrl.dock.dock_rect());
            } else if event == WM_RBUTTONUP {
                ctrl.settings_flyout.show_near_cursor();
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
