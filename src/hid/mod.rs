pub mod gamepad;
pub mod hyperx;
pub mod logitech;
pub mod pnp_battery;
pub mod razer;

use crate::config::DeviceBattery;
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

pub fn write_and_read_overlapped(
    handle: HANDLE,
    out_pkt: &[u8],
    in_buf: &mut [u8],
    timeout_ms: u32,
) -> Option<usize> {
    unsafe {
        let w_event = CreateEventW(None, true, false, None).ok()?;
        let mut ov_w = OVERLAPPED {
            hEvent: w_event,
            ..Default::default()
        };
        let mut written = 0u32;
        let ok_w = WriteFile(handle, Some(out_pkt), Some(&mut written), Some(&mut ov_w));
        if ok_w.is_err() {
            if GetLastError() == ERROR_IO_PENDING {
                if WaitForSingleObject(w_event, timeout_ms) == WAIT_OBJECT_0 {
                    let _ = GetOverlappedResult(handle, &ov_w, &mut written, false);
                } else {
                    let _ = CancelIoEx(handle, Some(&ov_w));
                    let _ = CloseHandle(w_event);
                    return None;
                }
            } else {
                let _ = CloseHandle(w_event);
                return None;
            }
        }
        let _ = CloseHandle(w_event);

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

pub fn collect_all_batteries(prev: &[DeviceBattery]) -> Vec<DeviceBattery> {
    let prev_map: HashMap<&str, &DeviceBattery> =
        prev.iter().map(|d| (d.id.as_str(), d)).collect();

    let hids = enumerate_hid_devices();
    let mut devices = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();

    for d in razer::probe_razer(&hids) {
        if seen_ids.insert(d.id.clone()) {
            devices.push(d);
        }
    }
    for d in logitech::probe_logitech(&hids) {
        if seen_ids.insert(d.id.clone()) {
            devices.push(d);
        }
    }
    for d in hyperx::probe_hyperx(&hids) {
        if seen_ids.insert(d.id.clone()) {
            devices.push(d);
        }
    }
    for d in gamepad::probe_gamepads(&hids) {
        if seen_ids.insert(d.id.clone()) {
            devices.push(d);
        }
    }
    for d in pnp_battery::probe_pnp_batteries() {
        if seen_ids.insert(d.id.clone()) {
            devices.push(d);
        }
    }

    // 若设备当前休眠（online=false 且 percentage=None），沿用上一次已知电量以便参考
    for dev in &mut devices {
        if !dev.online && dev.percentage.is_none() {
            if let Some(old) = prev_map.get(dev.id.as_str()) {
                dev.percentage = old.percentage;
            }
        }
    }

    devices
}
