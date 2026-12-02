use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};

pub const SHORT_OFFLINE_SECS: u64 = 24 * 60 * 60;

pub fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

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
    #[serde(default)]
    pub last_seen_online_ts: Option<u64>,
}

impl DeviceBattery {
    pub fn is_short_offline(&self, now_ts: u64) -> bool {
        !self.online
            && self
                .last_seen_online_ts
                .is_some_and(|ts| now_ts.saturating_sub(ts) <= SHORT_OFFLINE_SECS)
    }

    pub fn should_show_in_dock(&self, now_ts: u64) -> bool {
        self.online || self.is_short_offline(now_ts)
    }

    pub fn display_eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.name == other.name
            && self.category == other.category
            && self.percentage == other.percentage
            && self.charging == other.charging
            && self.online == other.online
            && self.connection == other.connection
    }
}

pub fn devices_display_eq(a: &[DeviceBattery], b: &[DeviceBattery]) -> bool {
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.display_eq(y))
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BatteryBarStyle {
    #[default]
    Horizontal,
    Vertical,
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
    /// 电量条样式：横向（默认）/ 竖向
    #[serde(default)]
    pub battery_bar_style: BatteryBarStyle,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            poll_interval_secs: 60,
            merge_same_category: true,
            use_system_accent: true,
            hide_sleeping: false,
            battery_bar_style: BatteryBarStyle::Horizontal,
        }
    }
}

fn config_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("BatteryDock").join("config.json")
}

fn device_cache_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("BatteryDock").join("device_cache.json")
}

pub fn load_device_cache() -> Vec<DeviceBattery> {
    let path = device_cache_path();
    let Ok(data) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(mut devs) = serde_json::from_str::<Vec<DeviceBattery>>(&data) else {
        return Vec::new();
    };
    for d in &mut devs {
        d.online = false;
        d.charging = false;
    }
    devs
}

pub fn save_device_cache(devices: &[DeviceBattery]) {
    let path = device_cache_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(devices) {
        let _ = fs::write(path, json);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn make_dev(online: bool, last_seen_online_ts: Option<u64>) -> DeviceBattery {
        DeviceBattery {
            id: "test_1".to_string(),
            name: "Test Mouse".to_string(),
            category: DeviceCategory::Mouse,
            percentage: Some(85),
            charging: false,
            online,
            connection: "2.4G 无线".to_string(),
            last_seen_online_ts,
        }
    }

    #[test]
    fn short_offline_respects_24h_boundary() {
        let now = 1_700_100_000;
        let online_dev = make_dev(true, Some(now));
        assert!(!online_dev.is_short_offline(now));
        assert!(online_dev.should_show_in_dock(now));

        let exact_24h = make_dev(false, Some(now - SHORT_OFFLINE_SECS));
        assert!(exact_24h.is_short_offline(now));
        assert!(exact_24h.should_show_in_dock(now));

        let just_over_24h = make_dev(false, Some(now - SHORT_OFFLINE_SECS - 1));
        assert!(!just_over_24h.is_short_offline(now));
        assert!(!just_over_24h.should_show_in_dock(now));

        let never_seen = make_dev(false, None);
        assert!(!never_seen.is_short_offline(now));
        assert!(!never_seen.should_show_in_dock(now));
    }

    #[test]
    fn battery_bar_style_defaults_to_horizontal_and_roundtrips_vertical() {
        let legacy_json = r#"{
            "poll_interval_secs": 60,
            "merge_same_category": true,
            "use_system_accent": true,
            "hide_sleeping": false
        }"#;
        let legacy: AppConfig = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(legacy.battery_bar_style, BatteryBarStyle::Horizontal);

        let mut cfg = AppConfig::default();
        assert_eq!(cfg.battery_bar_style, BatteryBarStyle::Horizontal);
        cfg.battery_bar_style = BatteryBarStyle::Vertical;
        let serialized = serde_json::to_string(&cfg).unwrap();
        let roundtrip: AppConfig = serde_json::from_str(&serialized).unwrap();
        assert_eq!(roundtrip.battery_bar_style, BatteryBarStyle::Vertical);
    }
}
