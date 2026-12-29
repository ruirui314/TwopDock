use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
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

    pub fn is_long_offline(&self, now_ts: u64) -> bool {
        !self.online && !self.is_short_offline(now_ts)
    }

    pub fn display_percentage(&self, now_ts: u64) -> Option<u8> {
        if self.online || self.is_short_offline(now_ts) {
            self.percentage
        } else {
            None
        }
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

fn default_low_battery_threshold() -> u8 {
    20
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
    /// 同品类设备合并显示
    pub merge_same_category: bool,
    /// 是否使用 Windows 系统主题色（默认开启；关闭时使用 Logo 皇家蓝）
    #[serde(default = "default_true")]
    pub use_system_accent: bool,
    /// 休眠/未开机设备是否隐藏（false = 半透明置灰显示）
    #[serde(default)]
    pub hide_sleeping: bool,
    /// 电量条样式：横向（默认）/ 竖向
    #[serde(default)]
    pub battery_bar_style: BatteryBarStyle,
    /// 指定 Dock 固定显示的显示器设备名（如 `\\.\DISPLAY2`）；None 表示跟随系统主屏
    #[serde(default)]
    pub display_monitor: Option<String>,
    #[serde(default = "default_true")]
    pub low_battery_notify: bool,
    #[serde(default = "default_low_battery_threshold")]
    pub low_battery_threshold: u8,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            poll_interval_secs: 60,
            merge_same_category: true,
            use_system_accent: true,
            hide_sleeping: false,
            battery_bar_style: BatteryBarStyle::Horizontal,
            display_monitor: None,
            low_battery_notify: true,
            low_battery_threshold: default_low_battery_threshold(),
        }
    }
}

fn app_data_dir_in(base: &Path, app_dir: &str) -> PathBuf {
    base.join(app_dir)
}

fn app_data_base() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn config_path() -> PathBuf {
    app_data_dir_in(&app_data_base(), APP_NAME).join("config.json")
}

fn device_cache_path() -> PathBuf {
    app_data_dir_in(&app_data_base(), APP_NAME).join("device_cache.json")
}

fn migrate_file_if_missing(src: &Path, dst: &Path) -> bool {
    if dst.exists() || !src.exists() {
        return false;
    }
    if let Some(parent) = dst.parent() {
        if fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    fs::copy(src, dst).is_ok()
}

pub fn migrate_legacy_app_data() {
    let base = app_data_base();
    let legacy_dir = app_data_dir_in(&base, LEGACY_APP_NAME);
    let current_dir = app_data_dir_in(&base, APP_NAME);
    for file in ["config.json", "device_cache.json"] {
        let _ = migrate_file_if_missing(&legacy_dir.join(file), &current_dir.join(file));
    }
}

pub(crate) fn normalize_cached_devices(devs: &mut [DeviceBattery], now_ts: u64) {
    for d in devs {
        d.online = false;
        d.charging = false;
        if d.is_long_offline(now_ts) {
            d.percentage = None;
        }
    }
}

pub fn load_device_cache() -> Vec<DeviceBattery> {
    let path = device_cache_path();
    let Ok(data) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(mut devs) = serde_json::from_str::<Vec<DeviceBattery>>(&data) else {
        return Vec::new();
    };
    normalize_cached_devices(&mut devs, unix_now_secs());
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
    pub fn preferred_display_monitor(&self) -> Option<&str> {
        self.display_monitor
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn battery_warning_threshold(&self) -> u8 {
        self.low_battery_threshold.clamp(5, 50)
    }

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
const STARTUP_APPROVED_RUN_KEY: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
const APP_NAME: &str = "TwopDock";
const LEGACY_APP_NAME: &str = "BatteryDock";

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn delete_registry_value(subkey: &str, value_name: &str) {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = to_wide(subkey);
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            0,
            KEY_WRITE,
            &mut hkey,
        )
        .is_ok()
        {
            let val = to_wide(value_name);
            let _ = RegDeleteValueW(hkey, PCWSTR(val.as_ptr()));
            let _ = RegCloseKey(hkey);
        }
    }
}

pub fn migrate_legacy_autostart() {
    unsafe {
        let mut hkey = HKEY::default();
        let sub = to_wide(RUN_KEY);
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            0,
            KEY_READ | KEY_WRITE,
            &mut hkey,
        )
        .is_ok()
        {
            let legacy_val = to_wide(LEGACY_APP_NAME);
            let has_legacy =
                RegQueryValueExW(hkey, PCWSTR(legacy_val.as_ptr()), None, None, None, None).is_ok();
            if has_legacy {
                let current_val = to_wide(APP_NAME);
                let has_current =
                    RegQueryValueExW(hkey, PCWSTR(current_val.as_ptr()), None, None, None, None)
                        .is_ok();
                if !has_current {
                    if let Ok(exe) = std::env::current_exe() {
                        let exe_str = format!("\"{}\"", exe.display());
                        let wide_exe = to_wide(&exe_str);
                        let bytes = std::slice::from_raw_parts(
                            wide_exe.as_ptr() as *const u8,
                            wide_exe.len() * 2,
                        );
                        let _ = RegSetValueExW(
                            hkey,
                            PCWSTR(current_val.as_ptr()),
                            0,
                            REG_SZ,
                            Some(bytes),
                        );
                    }
                }
                let _ = RegDeleteValueW(hkey, PCWSTR(legacy_val.as_ptr()));
            }
            let _ = RegCloseKey(hkey);
        }
    }
    delete_registry_value(STARTUP_APPROVED_RUN_KEY, LEGACY_APP_NAME);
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
        let legacy_val = to_wide(LEGACY_APP_NAME);
        let _ = RegDeleteValueW(hkey, PCWSTR(legacy_val.as_ptr()));
        let _ = RegCloseKey(hkey);
    }
    delete_registry_value(STARTUP_APPROVED_RUN_KEY, LEGACY_APP_NAME);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_battery_settings_default_for_legacy_config_and_roundtrip() {
        let mut cfg: AppConfig = serde_json::from_str(
            r#"{"poll_interval_secs":60,"merge_same_category":true}"#,
        )
        .unwrap();
        assert!(cfg.low_battery_notify);
        assert_eq!(cfg.battery_warning_threshold(), 20);

        cfg.low_battery_notify = false;
        cfg.low_battery_threshold = 30;
        let saved: AppConfig = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(!saved.low_battery_notify);
        assert_eq!(saved.battery_warning_threshold(), 30);
        cfg.low_battery_threshold = 100;
        assert_eq!(cfg.battery_warning_threshold(), 50);
        cfg.low_battery_threshold = 0;
        assert_eq!(cfg.battery_warning_threshold(), 5);
    }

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
        assert!(!online_dev.is_long_offline(now));
        assert!(online_dev.should_show_in_dock(now));
        assert_eq!(online_dev.display_percentage(now), Some(85));

        let exact_24h = make_dev(false, Some(now - SHORT_OFFLINE_SECS));
        assert!(exact_24h.is_short_offline(now));
        assert!(!exact_24h.is_long_offline(now));
        assert!(exact_24h.should_show_in_dock(now));
        assert_eq!(exact_24h.display_percentage(now), Some(85));

        let just_over_24h = make_dev(false, Some(now - SHORT_OFFLINE_SECS - 1));
        assert!(!just_over_24h.is_short_offline(now));
        assert!(just_over_24h.is_long_offline(now));
        assert!(!just_over_24h.should_show_in_dock(now));
        assert_eq!(just_over_24h.display_percentage(now), None);

        let never_seen = make_dev(false, None);
        assert!(!never_seen.is_short_offline(now));
        assert!(never_seen.is_long_offline(now));
        assert!(!never_seen.should_show_in_dock(now));
        assert_eq!(never_seen.display_percentage(now), None);
    }

    #[test]
    fn normalize_cached_devices_clears_percentage_only_for_long_offline() {
        let now = 1_700_100_000;
        let mut short_cached = make_dev(true, Some(now - 600));
        short_cached.charging = true;
        let mut long_cached = make_dev(true, Some(now - SHORT_OFFLINE_SECS - 1));
        long_cached.charging = true;
        let never_seen_cached = make_dev(false, None);

        let mut devs = vec![short_cached, long_cached, never_seen_cached];
        normalize_cached_devices(&mut devs, now);

        assert!(!devs[0].online);
        assert!(!devs[0].charging);
        assert_eq!(devs[0].percentage, Some(85));

        assert!(!devs[1].online);
        assert!(!devs[1].charging);
        assert_eq!(devs[1].percentage, None);

        assert!(!devs[2].online);
        assert!(!devs[2].charging);
        assert_eq!(devs[2].percentage, None);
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

    #[test]
    fn display_monitor_defaults_to_none_and_roundtrips_with_trimming() {
        let legacy: AppConfig = serde_json::from_str(
            r#"{"poll_interval_secs":60,"merge_same_category":true}"#,
        )
        .unwrap();
        assert_eq!(legacy.display_monitor, None);
        assert_eq!(legacy.preferred_display_monitor(), None);

        let mut cfg = AppConfig::default();
        assert_eq!(cfg.preferred_display_monitor(), None);

        cfg.display_monitor = Some("  ".to_string());
        assert_eq!(cfg.preferred_display_monitor(), None);

        cfg.display_monitor = Some(r"\\.\DISPLAY5".to_string());
        let saved: AppConfig = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(saved.display_monitor.as_deref(), Some(r"\\.\DISPLAY5"));
        assert_eq!(saved.preferred_display_monitor(), Some(r"\\.\DISPLAY5"));
    }

    #[test]
    fn app_paths_use_twopdock_directory() {
        let cfg = config_path();
        let cache = device_cache_path();
        assert_eq!(cfg.file_name().and_then(|s| s.to_str()), Some("config.json"));
        assert_eq!(
            cfg.parent().and_then(|p| p.file_name()).and_then(|s| s.to_str()),
            Some("TwopDock")
        );
        assert_eq!(
            cache.file_name().and_then(|s| s.to_str()),
            Some("device_cache.json")
        );
        assert_eq!(
            cache.parent().and_then(|p| p.file_name()).and_then(|s| s.to_str()),
            Some("TwopDock")
        );
    }

    #[test]
    fn migrate_file_if_missing_copies_only_when_needed() {
        let root = std::env::temp_dir().join(format!(
            "twopdock_migrate_test_{}_{}",
            std::process::id(),
            unix_now_secs()
        ));
        let src = root.join("BatteryDock").join("config.json");
        let dst = root.join("TwopDock").join("config.json");

        assert!(!migrate_file_if_missing(&src, &dst));

        fs::create_dir_all(src.parent().unwrap()).unwrap();
        fs::write(&src, r#"{"poll_interval_secs":30}"#).unwrap();
        assert!(migrate_file_if_missing(&src, &dst));
        assert_eq!(
            fs::read_to_string(&dst).unwrap(),
            r#"{"poll_interval_secs":30}"#
        );

        fs::write(&src, r#"{"poll_interval_secs":15}"#).unwrap();
        fs::write(&dst, r#"{"poll_interval_secs":120}"#).unwrap();
        assert!(!migrate_file_if_missing(&src, &dst));
        assert_eq!(
            fs::read_to_string(&dst).unwrap(),
            r#"{"poll_interval_secs":120}"#
        );

        let _ = fs::remove_dir_all(&root);
    }
}
