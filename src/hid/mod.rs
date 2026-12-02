pub mod gamepad;
pub mod hyperx;
pub mod logitech;
pub mod pnp_battery;
pub mod razer;

use crate::config::{DeviceBattery, DeviceCategory};
use std::collections::HashMap;
use std::ffi::c_void;
use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
    SP_DEVICE_INTERFACE_DATA,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature, HidD_GetHidGuid,
    HidD_GetPreparsedData, HidD_GetProductString, HidD_SetFeature, HidP_GetCaps,
    HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_IO_PENDING, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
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
}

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

            if SetupDiGetDeviceInterfaceDetailW(
                dev_info,
                &if_data,
                Some(buf.as_mut_ptr() as *mut _),
                req_size,
                None,
                None,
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

                if let Some(info) = inspect_hid_path(&path) {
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
    unsafe {
        let wide = to_wide(path);
        let access = if read_write {
            FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0
        } else {
            0
        };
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
        let ok_w = WriteFile(handle, Some(out_pkt), Some(&mut written), Some(&mut ov_w));
        if ok_w.is_err() {
            if GetLastError() == ERROR_IO_PENDING {
                if WaitForSingleObject(w_event, timeout_ms) == WAIT_OBJECT_0 {
                    let ok = GetOverlappedResult(handle, &ov_w, &mut written, false).is_ok();
                    let _ = CloseHandle(w_event);
                    return ok;
                } else {
                    let _ = CancelIoEx(handle, Some(&ov_w));
                    let _ = CloseHandle(w_event);
                    return false;
                }
            } else {
                let _ = CloseHandle(w_event);
                return false;
            }
        }
        let _ = CloseHandle(w_event);
        true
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
        let ok_r = ReadFile(handle, Some(in_buf), Some(&mut read_bytes), Some(&mut ov_r));
        if ok_r.is_err() {
            if GetLastError() == ERROR_IO_PENDING {
                if WaitForSingleObject(r_event, timeout_ms) == WAIT_OBJECT_0 {
                    if GetOverlappedResult(handle, &ov_r, &mut read_bytes, false).is_ok() {
                        let _ = CloseHandle(r_event);
                        return Some(read_bytes as usize);
                    }
                } else {
                    let _ = CancelIoEx(handle, Some(&ov_r));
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

pub(crate) fn merge_and_dedupe_devices(
    mut raw: Vec<DeviceBattery>,
    prev: &[DeviceBattery],
    now_ts: u64,
) -> Vec<DeviceBattery> {
    let old_logi_mouse = prev.iter().find(|old| {
        old.id.starts_with("logi_")
            && !old.id.ends_with("_standby")
            && old.id != "logi_logitech g mouse"
            && old.category == DeviceCategory::Mouse
    });

    if let Some(old_logi) = old_logi_mouse {
        for dev in &mut raw {
            if dev.online
                && dev.category == DeviceCategory::Mouse
                && dev.id == "logi_logitech g mouse"
            {
                dev.id = old_logi.id.clone();
                dev.name = old_logi.name.clone();
            }
        }
    }

    let has_online_logi_mouse = raw.iter().any(|d| {
        d.online
            && d.category == DeviceCategory::Mouse
            && d.id.starts_with("logi_")
            && !d.id.ends_with("_standby")
    });

    if !has_online_logi_mouse {
        if let Some(old_logi) = old_logi_mouse.or_else(|| {
            prev.iter().find(|old| {
                old.id.starts_with("logi_")
                    && !old.id.ends_with("_standby")
                    && old.category == DeviceCategory::Mouse
            })
        }) {
            for dev in &mut raw {
                if dev.id.starts_with("logi_")
                    && dev.id.ends_with("_standby")
                    && dev.category == DeviceCategory::Mouse
                {
                    dev.id = old_logi.id.clone();
                    dev.name = old_logi.name.clone();
                    dev.percentage = old_logi.percentage;
                    dev.online = false;
                    dev.charging = false;
                    dev.connection = "2.4G 无线".to_string();
                    dev.last_seen_online_ts = old_logi.last_seen_online_ts;
                }
            }
        }
    }

    let mut devices: Vec<DeviceBattery> = Vec::new();
    let mut key_to_idx: HashMap<(DeviceCategory, String), usize> = HashMap::new();

    for dev in raw {
        let norm_name = dev.name.trim().to_lowercase();
        let key = (dev.category, norm_name);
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
    let prev_by_key: HashMap<(DeviceCategory, String), &DeviceBattery> = prev
        .iter()
        .map(|d| ((d.category, d.name.trim().to_lowercase()), d))
        .collect();

    for dev in &mut devices {
        if dev.online {
            dev.last_seen_online_ts = Some(now_ts);
        } else {
            dev.charging = false;
            let norm_name = dev.name.trim().to_lowercase();
            let old = prev_by_id
                .get(dev.id.as_str())
                .or_else(|| prev_by_key.get(&(dev.category, norm_name)));
            if let Some(old) = old {
                if dev.percentage.is_none() {
                    dev.percentage = old.percentage;
                }
                if dev.last_seen_online_ts.is_none() {
                    dev.last_seen_online_ts = old.last_seen_online_ts;
                }
            }
        }
    }

    devices
}

pub fn collect_all_batteries(prev: &[DeviceBattery]) -> Vec<DeviceBattery> {
    let hids = enumerate_hid_devices();
    let mut raw = Vec::new();

    raw.extend(razer::probe_razer(&hids));
    raw.extend(logitech::probe_logitech(&hids));
    raw.extend(hyperx::probe_hyperx(&hids));
    raw.extend(gamepad::probe_gamepads(&hids));
    raw.extend(pnp_battery::probe_pnp_batteries());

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
    }
}
