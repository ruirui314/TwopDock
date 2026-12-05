use super::pnp_battery::{infer_category, merge_hid_reading, PnpBattery};
use super::{get_feature, get_input_report, open_hid_read, ClaimedHids, HidDeviceInfo};
use crate::config::{DeviceBattery, DeviceCategory};
use std::collections::HashSet;
use windows::Win32::Devices::HumanInterfaceDevice::{
    HidD_FreePreparsedData, HidD_GetPreparsedData, HidP_Feature, HidP_GetCaps,
    HidP_GetSpecificValueCaps, HidP_GetUsageValue, HidP_Input, HIDP_CAPS, HIDP_STATUS_SUCCESS,
    HIDP_VALUE_CAPS, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE};

const BATTERY_PAGE: u16 = 0x06;
const BATTERY_STRENGTH: u16 = 0x20;

fn percentage(value: u32, bits: u16, min: i32, max: i32) -> Option<u8> {
    if !(1..=32).contains(&bits) || min >= max {
        return None;
    }
    // HidP_GetUsageValue returns an unsigned value, even for signed HID fields.
    let value = if min < 0 {
        let shift = 32 - bits;
        i64::from(((value << shift) as i32) >> shift)
    } else {
        i64::from(value)
    };
    let (min, max) = (i64::from(min), i64::from(max));
    if !(min..=max).contains(&value) {
        return None;
    }
    let span = max - min;
    Some((((value - min) * 100 + span / 2) / span) as u8)
}

fn top_level_category(page: u16, usage: u16) -> Option<DeviceCategory> {
    match (page, usage) {
        (1, 2) => Some(DeviceCategory::Mouse),
        (1, 6) => Some(DeviceCategory::Keyboard),
        (1, 4 | 5) => Some(DeviceCategory::Gamepad),
        _ => None,
    }
}

fn category(page: u16, usage: u16, name: &str) -> DeviceCategory {
    top_level_category(page, usage).unwrap_or_else(|| infer_category(name))
}

unsafe fn read_battery(handle: HANDLE, ppd: PHIDP_PREPARSED_DATA) -> Option<u8> {
    let mut caps = HIDP_CAPS::default();
    if HidP_GetCaps(ppd, &mut caps) != HIDP_STATUS_SUCCESS {
        return None;
    }
    for (report_type, report_len, mut count, read_report) in [
        (
            HidP_Feature,
            caps.FeatureReportByteLength,
            caps.NumberFeatureValueCaps,
            get_feature as fn(HANDLE, &mut [u8]) -> bool,
        ),
        (
            HidP_Input,
            caps.InputReportByteLength,
            caps.NumberInputValueCaps,
            get_input_report,
        ),
    ] {
        if count == 0 || report_len < 2 {
            continue;
        }
        let mut values = vec![HIDP_VALUE_CAPS::default(); count as usize];
        // The parser filters both single usages and ranges containing Battery Strength.
        if HidP_GetSpecificValueCaps(
            report_type,
            BATTERY_PAGE,
            0,
            BATTERY_STRENGTH,
            values.as_mut_ptr(),
            &mut count,
            ppd,
        ) != HIDP_STATUS_SUCCESS
        {
            continue;
        }
        let mut report = vec![0u8; report_len as usize];
        for value in values.iter().take(count as usize) {
            if !(1..=32).contains(&value.BitSize) || value.LogicalMin >= value.LogicalMax {
                continue;
            }
            report.fill(0);
            report[0] = value.ReportID;
            if !read_report(handle, &mut report) || report[0] != value.ReportID {
                continue;
            }
            let mut raw = 0;
            if HidP_GetUsageValue(
                report_type,
                BATTERY_PAGE,
                value.LinkCollection,
                BATTERY_STRENGTH,
                &mut raw,
                ppd,
                &report,
            ) == HIDP_STATUS_SUCCESS
            {
                if let Some(pct) =
                    percentage(raw, value.BitSize, value.LogicalMin, value.LogicalMax)
                {
                    return Some(pct);
                }
            }
        }
    }
    None
}

pub fn probe_hid_standard(
    hids: &[HidDeviceInfo],
    claimed: &ClaimedHids,
    pnp: &mut [PnpBattery],
) -> Vec<DeviceBattery> {
    let mut batteries = Vec::new();
    let mut seen = HashSet::new();
    let mut candidates: Vec<_> = hids
        .iter()
        .filter(|dev| {
            !claimed.contains(&dev.vid_pid()) && (dev.feature_len >= 2 || dev.input_len >= 2)
        })
        .collect();
    candidates.sort_by_key(|dev| top_level_category(dev.usage_page, dev.usage).is_none());
    for dev in candidates {
        let identity = (dev.vid_pid(), dev.physical_id());
        if seen.contains(&identity) {
            continue;
        }
        let Some(handle) = open_hid_read(&dev.path, false) else {
            continue;
        };
        let pct = unsafe {
            let mut ppd = PHIDP_PREPARSED_DATA::default();
            let pct = if HidD_GetPreparsedData(handle, &mut ppd).as_bool() {
                let pct = read_battery(handle, ppd);
                let _ = HidD_FreePreparsedData(ppd);
                pct
            } else {
                None
            };
            let _ = CloseHandle(handle);
            pct
        };
        let Some(pct) = pct else { continue };
        let id = format!("hid_{:04x}_{:04x}_{}", dev.vid, dev.pid, identity.1);
        seen.insert(identity);
        let name = if dev.product.trim().is_empty() {
            format!("HID 设备 {:04X}:{:04X}", dev.vid, dev.pid)
        } else {
            dev.product.trim().to_string()
        };
        let battery = DeviceBattery {
            id,
            category: category(dev.usage_page, dev.usage, &name),
            name,
            percentage: Some(pct),
            charging: false,
            online: true,
            connection: if dev.is_bluetooth() { "蓝牙" } else { "USB" }.into(),
            last_seen_online_ts: None,
        };
        if !merge_hid_reading(pnp, dev, &battery) {
            batteries.push(battery);
        }
    }
    batteries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_signed_and_unsigned_battery_fields() {
        assert_eq!(percentage(42, 8, 0, 100), Some(42));
        assert_eq!(percentage(128, 8, 0, 255), Some(50));
        assert_eq!(percentage(0xf6, 8, -20, 20), Some(25));
        assert_eq!(percentage(u32::MAX, 32, -1, 1), Some(0));
        assert_eq!(percentage(200, 8, 0, 100), None);
        assert_eq!(percentage(2, 8, 2, 2), None);
        assert_eq!(percentage(2, 8, 4, 3), None);
        assert_eq!(percentage(0, 0, 0, 100), None);
    }

    #[test]
    fn top_level_usage_takes_precedence_over_name() {
        assert_eq!(category(1, 2, "Keyboard"), DeviceCategory::Mouse);
        assert_eq!(category(1, 6, "Mouse"), DeviceCategory::Keyboard);
        assert_eq!(category(1, 4, "Keyboard"), DeviceCategory::Gamepad);
        assert_eq!(category(1, 5, "Keyboard"), DeviceCategory::Gamepad);
        assert_eq!(category(6, 1, "Keychron K5"), DeviceCategory::Keyboard);
        assert_eq!(
            category(6, 1, "Wireless Controller"),
            DeviceCategory::Gamepad
        );
        assert_eq!(category(6, 1, "Wireless Headset"), DeviceCategory::Headset);
    }
}
