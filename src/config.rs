use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeviceCategory {
    Mouse,
    Headset,
    Gamepad,
    Keyboard,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceBattery {
    pub id: String,
    pub name: String,
    pub category: DeviceCategory,
    /// None 表示设备当前处于休眠/未开机（但接收器在线或已知设备）
    pub percentage: Option<u8>,
    pub charging: bool,
    pub online: bool,
    pub connection: String,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// 检测间隔（秒）：15, 30, 60, 120, 300
    pub poll_interval_secs: u64,
    /// 同品类设备合并显示（底部细线上下堆叠）
    pub merge_same_category: bool,
    /// 电量充足时是否使用 Windows 系统主题色（默认开启）
    #[serde(default = "default_true")]
    pub use_system_accent: bool,
    /// 休眠/未开机设备是否隐藏（false = 半透明置灰显示）
    #[serde(default)]
    pub hide_sleeping: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            poll_interval_secs: 60,
            merge_same_category: true,
            use_system_accent: true,
            hide_sleeping: false,
        }
    }
}

fn config_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("BatteryDock").join("config.json")
}

impl AppConfig {
    pub fn load() -> Self {
        let path = config_path();
        if let Ok(data) = fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<Self>(&data) {
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = config_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }
}

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const APP_NAME: &str = "BatteryDock";

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn is_autostart_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = to_wide(RUN_KEY);
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err()
        {
            return false;
        }
        let val = to_wide(APP_NAME);
        let ok = RegQueryValueExW(hkey, PCWSTR(val.as_ptr()), None, None, None, None).is_ok();
        let _ = RegCloseKey(hkey);
        ok
    }
}

pub fn set_autostart_enabled(enable: bool) {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = to_wide(RUN_KEY);
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            0,
            KEY_WRITE,
            &mut hkey,
        )
        .is_err()
        {
            return;
        }
        let val_name = to_wide(APP_NAME);
        if enable {
            if let Ok(exe) = std::env::current_exe() {
                let exe_str = format!("\"{}\"", exe.display());
                let wide_exe = to_wide(&exe_str);
                let bytes = std::slice::from_raw_parts(
                    wide_exe.as_ptr() as *const u8,
                    wide_exe.len() * 2,
                );
                let _ = RegSetValueExW(hkey, PCWSTR(val_name.as_ptr()), 0, REG_SZ, Some(bytes));
            }
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr()));
        }
        let _ = RegCloseKey(hkey);
    }
}
