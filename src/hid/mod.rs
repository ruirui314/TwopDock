pub mod compx;
pub mod gamepad;
pub mod hid_standard;
pub mod hyperx;
pub mod logitech;
pub mod pnp_battery;
pub mod razer;

use crate::config::{DeviceBattery, DeviceCategory};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use windows::core::{HRESULT, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
    SP_DEVICE_INTERFACE_DATA, SP_DEVINFO_DATA,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature, HidD_GetHidGuid, HidD_GetInputReport,
    HidD_GetPreparsedData, HidD_GetProductString, HidD_SetFeature, HidP_GetCaps,
    HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

#[derive(Debug, Clone)]
pub struct HidDeviceInfo {
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub input_len: u16,
    pub output_len: u16,
    pub feature_len: u16,
    pub product: String,
    pub container_id: Option<[u8; 16]>,
}

impl HidDeviceInfo {
    fn vid_pid(&self) -> (u16, u16) {
        (self.vid, self.pid)
    }

    fn is_bluetooth(&self) -> bool {
        let path = self.path.to_ascii_lowercase();
        path.contains("bth") || path.contains("{00001124-") || path.contains("{00001812-")
    }

    fn physical_id(&self) -> String {
        self.container_id.map_or_else(
            || self.path.to_ascii_lowercase(),
            |id| id.iter().map(|b| format!("{b:02x}")).collect(),
        )
    }
}

pub type ClaimedHids = HashSet<(u16, u16)>;

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn enumerate_hid_devices() -> Vec<HidDeviceInfo> {
    let mut result = Vec::new();
    unsafe {
        let hid_guid = HidD_GetHidGuid();
        let dev_info = SetupDiGetClassDevsW(
            Some(&hid_guid),
            None,
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        let Ok(dev_info) = dev_info else {
            return result;
        };

        let mut idx = 0u32;
        let mut if_data = SP_DEVICE_INTERFACE_DATA {
            cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };

        while SetupDiEnumDeviceInterfaces(dev_info, None, &hid_guid, idx, &mut if_data).is_ok() {
            idx += 1;
            let mut req_size = 0u32;
            let _ = SetupDiGetDeviceInterfaceDetailW(
                dev_info,
                &if_data,
                None,
                0,
                Some(&mut req_size),
                None,
            );
            if req_size <= 4 {
                continue;
            }
            let mut buf = vec![0u8; req_size as usize];
            #[cfg(target_pointer_width = "64")]
            let cb_size = 8u32;
            #[cfg(target_pointer_width = "32")]
            let cb_size = 6u32;
            std::ptr::write_unaligned(buf.as_mut_ptr() as *mut u32, cb_size);

            let mut dev_data = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiGetDeviceInterfaceDetailW(
                dev_info,
                &if_data,
                Some(buf.as_mut_ptr() as *mut _),
                req_size,
                None,
                Some(&mut dev_data),
            )
            .is_ok()
            {
                let wide_slice = std::slice::from_raw_parts(
                    buf.as_ptr().add(4) as *const u16,
                    (req_size as usize - 4) / 2,
                );
                let len = wide_slice
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(wide_slice.len());
                let path = String::from_utf16_lossy(&wide_slice[..len]);

                if let Some(mut info) = inspect_hid_path(&path) {
                    info.container_id = pnp_battery::read_container_id(dev_info, &dev_data);
                    result.push(info);
                }
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(dev_info);
    }
    result
}

fn inspect_hid_path(path: &str) -> Option<HidDeviceInfo> {
    unsafe {
        let wide = to_wide(path);
        let handle = CreateFileW(
            PCWSTR(wide.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .ok()?;
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }

        let mut attrs = HIDD_ATTRIBUTES {
            Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        let mut info = None;
        if HidD_GetAttributes(handle, &mut attrs).as_bool() {
            let mut prod_buf = [0u16; 128];
            let product = if HidD_GetProductString(
                handle,
                prod_buf.as_mut_ptr() as *mut c_void,
                (prod_buf.len() * 2) as u32,
            )
            .as_bool()
            {
                let end = prod_buf.iter().position(|&c| c == 0).unwrap_or(prod_buf.len());
                String::from_utf16_lossy(&prod_buf[..end])
            } else {
                String::new()
            };

            let mut ppd = PHIDP_PREPARSED_DATA::default();
            if HidD_GetPreparsedData(handle, &mut ppd).as_bool() {
                let mut caps = HIDP_CAPS::default();
                if HidP_GetCaps(ppd, &mut caps) == HIDP_STATUS_SUCCESS {
                    info = Some(HidDeviceInfo {
                        path: path.to_string(),
                        vid: attrs.VendorID,
                        pid: attrs.ProductID,
                        usage_page: caps.UsagePage,
                        usage: caps.Usage,
                        input_len: caps.InputReportByteLength,
                        output_len: caps.OutputReportByteLength,
                        feature_len: caps.FeatureReportByteLength,
                        product,
                        container_id: None,
                    });
                }
                let _ = HidD_FreePreparsedData(ppd);
            }
        }
        let _ = CloseHandle(handle);
        info
    }
}

pub fn open_hid(path: &str, read_write: bool, overlapped: bool) -> Option<HANDLE> {
    let access = if read_write { FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0 } else { 0 };
    open_hid_with_access(path, access, overlapped)
}

pub fn open_hid_read(path: &str, overlapped: bool) -> Option<HANDLE> {
    open_hid_with_access(path, FILE_GENERIC_READ.0, overlapped)
}

fn open_hid_with_access(path: &str, access: u32, overlapped: bool) -> Option<HANDLE> {
    unsafe {
        let wide = to_wide(path);
        let flags = if overlapped {
            FILE_FLAG_OVERLAPPED
        } else {
            FILE_ATTRIBUTE_NORMAL
        };
        let handle = CreateFileW(
            PCWSTR(wide.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            flags,
            None,
        )
        .ok()?;
        if handle == INVALID_HANDLE_VALUE {
            None
        } else {
            Some(handle)
        }
    }
}

pub fn set_feature(handle: HANDLE, buf: &[u8]) -> bool {
    unsafe { HidD_SetFeature(handle, buf.as_ptr() as *const c_void, buf.len() as u32).as_bool() }
}

pub fn get_feature(handle: HANDLE, buf: &mut [u8]) -> bool {
    unsafe { HidD_GetFeature(handle, buf.as_mut_ptr() as *mut c_void, buf.len() as u32).as_bool() }
}

pub fn get_input_report(handle: HANDLE, buf: &mut [u8]) -> bool {
    unsafe { HidD_GetInputReport(handle, buf.as_mut_ptr().cast(), buf.len() as u32).as_bool() }
}

pub fn write_overlapped(handle: HANDLE, out_pkt: &[u8], timeout_ms: u32) -> bool {
    unsafe {
        let Ok(w_event) = CreateEventW(None, true, false, None) else {
            return false;
        };
        let mut ov_w = OVERLAPPED {
            hEvent: w_event,
            ..Default::default()
        };
        let mut written = 0u32;
        if let Err(error) = WriteFile(handle, Some(out_pkt), Some(&mut written), Some(&mut ov_w)) {
            if error.code() == HRESULT::from_win32(ERROR_IO_PENDING.0) {
                if WaitForSingleObject(w_event, timeout_ms) == WAIT_OBJECT_0 {
                    let ok = GetOverlappedResult(handle, &ov_w, &mut written, false).is_ok();
                    let _ = CloseHandle(w_event);
                    return ok && written as usize == out_pkt.len();
                } else {
                    let _ = CancelIoEx(handle, Some(&ov_w));
                    // Cancellation is asynchronous. Keep the report and OVERLAPPED alive until completion.
                    let _ = GetOverlappedResult(handle, &ov_w, &mut written, true);
                    let _ = CloseHandle(w_event);
                    return false;
                }
            } else {
                let _ = CloseHandle(w_event);
                return false;
            }
        }
        let _ = CloseHandle(w_event);
        written as usize == out_pkt.len()
    }
}

pub fn read_overlapped(handle: HANDLE, in_buf: &mut [u8], timeout_ms: u32) -> Option<usize> {
    unsafe {
        let r_event = CreateEventW(None, true, false, None).ok()?;
        let mut ov_r = OVERLAPPED {
            hEvent: r_event,
            ..Default::default()
        };
        let mut read_bytes = 0u32;
        if let Err(error) = ReadFile(handle, Some(in_buf), Some(&mut read_bytes), Some(&mut ov_r)) {
            if error.code() == HRESULT::from_win32(ERROR_IO_PENDING.0) {
                if WaitForSingleObject(r_event, timeout_ms) == WAIT_OBJECT_0 {
                    if GetOverlappedResult(handle, &ov_r, &mut read_bytes, false).is_ok() {
                        let _ = CloseHandle(r_event);
                        return Some(read_bytes as usize);
                    }
                } else {
                    let _ = CancelIoEx(handle, Some(&ov_r));
                    let _ = GetOverlappedResult(handle, &ov_r, &mut read_bytes, true);
                }
            }
            let _ = CloseHandle(r_event);
            return None;
        }
        let _ = CloseHandle(r_event);
        Some(read_bytes as usize)
    }
}

pub fn write_and_read_overlapped(
    handle: HANDLE,
    out_pkt: &[u8],
    in_buf: &mut [u8],
    timeout_ms: u32,
) -> Option<usize> {
    if !write_overlapped(handle, out_pkt, timeout_ms) {
        return None;
    }
    read_overlapped(handle, in_buf, timeout_ms)
}

fn device_priority(dev: &DeviceBattery) -> (u8, u8, u8) {
    (
        u8::from(dev.online),
        u8::from(dev.connection.contains("有线")),
        u8::from(dev.percentage.is_some()),
    )
}

fn device_key(dev: &DeviceBattery) -> (DeviceCategory, String) {
    let identity = if dev.id.starts_with("logi_rx_") || dev.id.starts_with("hid_")
        || dev.id.starts_with("sony_")
    {
        dev.id.clone()
    } else {
        dev.name.trim().to_lowercase()
    };
    (dev.category, identity)
}

fn reconcile_logitech_devices(raw: &mut [DeviceBattery], prev: &[DeviceBattery]) {
    let receiver_devices: Vec<_> = raw.iter().filter(|d| d.id.starts_with("logi_rx_")).cloned().collect();
    for dev in raw.iter_mut().filter(|d| d.id.starts_with("logi_") && !d.id.starts_with("logi_rx_")) {
        if dev.online && dev.connection == "USB 有线" {
            let mut candidates = receiver_devices.iter().filter(|paired| {
                paired.category == dev.category && paired.name.eq_ignore_ascii_case(&dev.name)
            });
            if let (Some(paired), None) = (candidates.next(), candidates.next()) {
                dev.id.clone_from(&paired.id);
            }
        }

        // Migrate the old name-based cache for the original C547 fallback only.
        if dev.id.ends_with("_standby") || dev.id == "logi_logitech g mouse" {
            let mut legacy = prev.iter().filter(|old| {
                old.id.starts_with("logi_") && !old.id.starts_with("logi_rx_")
                    && !old.id.ends_with("_standby") && old.category == dev.category
            });
            if let (Some(old), None) = (legacy.next(), legacy.next()) {
                dev.id.clone_from(&old.id);
                dev.name.clone_from(&old.name);
            }
        }
    }
}

pub(crate) fn merge_and_dedupe_devices(
    mut raw: Vec<DeviceBattery>,
    prev: &[DeviceBattery],
    now_ts: u64,
) -> Vec<DeviceBattery> {
    reconcile_logitech_devices(&mut raw, prev);

    let mut devices: Vec<DeviceBattery> = Vec::new();
    let mut key_to_idx: HashMap<(DeviceCategory, String), usize> = HashMap::new();

    for dev in raw {
        let key = device_key(&dev);
        if let Some(&idx) = key_to_idx.get(&key) {
            let existing = &mut devices[idx];
            let max_seen = existing.last_seen_online_ts.max(dev.last_seen_online_ts);
            if device_priority(&dev) > device_priority(existing) {
                let mut winner = dev;
                if winner.percentage.is_none() {
                    winner.percentage = existing.percentage;
                }
                winner.last_seen_online_ts = max_seen;
                *existing = winner;
            } else {
                if existing.percentage.is_none() && dev.percentage.is_some() {
                    existing.percentage = dev.percentage;
                }
                existing.last_seen_online_ts = max_seen;
            }
        } else {
            let idx = devices.len();
            key_to_idx.insert(key, idx);
            devices.push(dev);
        }
    }

    let prev_by_id: HashMap<&str, &DeviceBattery> =
        prev.iter().map(|d| (d.id.as_str(), d)).collect();
    let prev_by_key: HashMap<(DeviceCategory, String), &DeviceBattery> =
        prev.iter().map(|d| (device_key(d), d)).collect();

    for dev in &mut devices {
        if dev.online {
            dev.last_seen_online_ts = Some(now_ts);
        } else {
            dev.charging = false;
            let old = prev_by_id
                .get(dev.id.as_str())
                .or_else(|| prev_by_key.get(&device_key(dev)));
            if let Some(old) = old {
                if dev.percentage.is_none() {
                    dev.percentage = old.percentage;
                }
                if dev.last_seen_online_ts.is_none() {
                    dev.last_seen_online_ts = old.last_seen_online_ts;
                }
            }
            if dev.is_long_offline(now_ts) {
                dev.percentage = None;
            }
        }
    }

    devices
}

pub fn collect_all_batteries(prev: &[DeviceBattery]) -> Vec<DeviceBattery> {
    let hids = enumerate_hid_devices();
    let mut raw = Vec::new();
    let mut claimed = ClaimedHids::new();

    raw.extend(razer::probe_razer(&hids, &mut claimed));
    raw.extend(logitech::probe_logitech(&hids, prev, &mut claimed));
    raw.extend(hyperx::probe_hyperx(&hids, &mut claimed));
    let mut pnp = pnp_battery::probe_pnp_batteries();
    raw.extend(gamepad::probe_gamepads(&hids, &mut claimed, &mut pnp));
    raw.extend(compx::probe_compx(&hids, &mut claimed));
    raw.extend(hid_standard::probe_hid_standard(&hids, &claimed, &mut pnp));
    raw.extend(pnp.into_iter().map(|entry| entry.battery));

    merge_and_dedupe_devices(raw, prev, crate::config::unix_now_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(
        id: &str,
        name: &str,
        category: DeviceCategory,
        percentage: Option<u8>,
        charging: bool,
        online: bool,
        connection: &str,
    ) -> DeviceBattery {
        DeviceBattery {
            id: id.to_string(),
            name: name.to_string(),
            category,
            percentage,
            charging,
            online,
            connection: connection.to_string(),
            last_seen_online_ts: None,
        }
    }

    #[test]
    fn dedupe_keeps_online_and_wired_over_offline_or_wireless() {
        let raw = vec![
            dev(
                "razer_00C1",
                "Razer Viper V3 Pro",
                DeviceCategory::Mouse,
                None,
                false,
                false,
                "2.4G 无线",
            ),
            dev(
                "razer_00C0",
                "Razer Viper V3 Pro",
                DeviceCategory::Mouse,
                Some(95),
                true,
                true,
                "USB 有线",
            ),
        ];
        let res = merge_and_dedupe_devices(raw, &[], 1_000);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].id, "razer_00C0");
        assert!(res[0].online);
        assert_eq!(res[0].connection, "USB 有线");
        assert_eq!(res[0].percentage, Some(95));
        assert_eq!(res[0].last_seen_online_ts, Some(1_000));
    }

    #[test]
    fn logitech_standby_adopts_previous_wired_name_and_battery() {
        let mut prev_mouse = dev(
            "logi_pro x wireless",
            "PRO X Wireless",
            DeviceCategory::Mouse,
            Some(88),
            true,
            true,
            "USB 有线",
        );
        prev_mouse.last_seen_online_ts = Some(900);
        let prev = vec![prev_mouse];
        let raw = vec![dev(
            "logi_C547_standby",
            "Logitech G Mouse",
            DeviceCategory::Mouse,
            None,
            false,
            false,
            "2.4G 无线",
        )];
        let res = merge_and_dedupe_devices(raw, &prev, 1_000);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].id, "logi_pro x wireless");
        assert_eq!(res[0].name, "PRO X Wireless");
        assert_eq!(res[0].percentage, Some(88));
        assert!(!res[0].online);
        assert!(!res[0].charging);
        assert_eq!(res[0].connection, "2.4G 无线");
        assert_eq!(res[0].last_seen_online_ts, Some(900));
    }

    #[test]
    fn logitech_keeps_same_named_devices_in_separate_receiver_slots() {
        let first = dev("logi_rx_C548_box_1", "MX Keys", DeviceCategory::Keyboard,
            Some(12), false, true, "2.4G 无线");
        let mut second = first.clone();
        second.id = "logi_rx_C548_box_2".into();
        second.percentage = Some(95);
        let devices = merge_and_dedupe_devices(vec![first, second], &[], 1_000);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].percentage, Some(12));
        assert_eq!(devices[1].percentage, Some(95));
    }

    #[test]
    fn logitech_single_matching_slot_keeps_identity_when_wired() {
        let wireless = dev("logi_rx_C548_box_1", "PRO X TKL", DeviceCategory::Keyboard,
            Some(17), false, true, "2.4G 无线");
        let wired = dev("logi_pro x tkl", "PRO X TKL", DeviceCategory::Keyboard,
            Some(20), true, true, "USB 有线");
        let devices = merge_and_dedupe_devices(vec![wireless, wired], &[], 1_000);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, "logi_rx_C548_box_1");
        assert_eq!(devices[0].percentage, Some(20));
    }

    #[test]
    fn offline_device_clears_charging_and_restores_last_percentage() {
        let mut prev_hs = dev(
            "bt_vivo TWS Air3 Pro",
            "vivo TWS Air3 Pro",
            DeviceCategory::Headset,
            Some(70),
            false,
            true,
            "蓝牙",
        );
        prev_hs.last_seen_online_ts = Some(800);
        let prev = vec![prev_hs];
        let raw = vec![dev(
            "bt_vivo TWS Air3 Pro",
            "vivo TWS Air3 Pro",
            DeviceCategory::Headset,
            None,
            true,
            false,
            "蓝牙",
        )];
        let res = merge_and_dedupe_devices(raw, &prev, 1_000);
        assert_eq!(res.len(), 1);
        assert!(!res[0].online);
        assert!(!res[0].charging);
        assert_eq!(res[0].percentage, Some(70));
        assert_eq!(res[0].last_seen_online_ts, Some(800));
    }

    #[test]
    fn never_connected_offline_device_keeps_last_seen_none() {
        let raw = vec![dev(
            "bt_unknown",
            "Unknown Headset",
            DeviceCategory::Headset,
            Some(50),
            false,
            false,
            "蓝牙",
        )];
        let res = merge_and_dedupe_devices(raw, &[], 1_000);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].last_seen_online_ts, None);
        assert_eq!(res[0].percentage, None);
    }

    #[test]
    fn short_offline_preserves_percentage_and_long_offline_clears_it() {
        let now = 1_700_100_000;
        let mut prev_short = dev(
            "razer_00C1",
            "Razer Viper V3 Pro",
            DeviceCategory::Mouse,
            Some(66),
            false,
            false,
            "2.4G 无线",
        );
        prev_short.last_seen_online_ts = Some(now - crate::config::SHORT_OFFLINE_SECS);

        let mut prev_long = dev(
            "bt_old",
            "Old Headset",
            DeviceCategory::Headset,
            Some(75),
            false,
            false,
            "蓝牙",
        );
        prev_long.last_seen_online_ts = Some(now - crate::config::SHORT_OFFLINE_SECS - 1);

        let raw = vec![
            dev(
                "razer_00C1",
                "Razer Viper V3 Pro",
                DeviceCategory::Mouse,
                None,
                false,
                false,
                "2.4G 无线",
            ),
            dev(
                "bt_old",
                "Old Headset",
                DeviceCategory::Headset,
                Some(75),
                false,
                false,
                "蓝牙",
            ),
        ];

        let res = merge_and_dedupe_devices(raw, &[prev_short, prev_long], now);
        assert_eq!(res.len(), 2);
        assert_eq!(res[0].percentage, Some(66));
        assert_eq!(res[1].percentage, None);
        assert_eq!(
            res[1].last_seen_online_ts,
            Some(now - crate::config::SHORT_OFFLINE_SECS - 1)
        );
    }

    #[test]
    fn logitech_standby_clears_percentage_when_previous_mouse_is_long_offline() {
        let now = 1_700_100_000;
        let mut prev_mouse = dev(
            "logi_pro x wireless",
            "PRO X Wireless",
            DeviceCategory::Mouse,
            Some(88),
            false,
            false,
            "2.4G 无线",
        );
        prev_mouse.last_seen_online_ts = Some(now - crate::config::SHORT_OFFLINE_SECS - 1);

        let raw = vec![dev(
            "logi_C547_standby",
            "Logitech G Mouse",
            DeviceCategory::Mouse,
            None,
            false,
            false,
            "2.4G 无线",
        )];

        let res = merge_and_dedupe_devices(raw, &[prev_mouse], now);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].id, "logi_pro x wireless");
        assert_eq!(res[0].name, "PRO X Wireless");
        assert_eq!(res[0].percentage, None);
    }
}
