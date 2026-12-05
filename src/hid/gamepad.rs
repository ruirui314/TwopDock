use super::pnp_battery::{merge_hid_reading, PnpBattery};
use crate::config::{DeviceBattery, DeviceCategory};
use crate::hid::{
    get_feature, open_hid, open_hid_read, read_overlapped, write_and_read_overlapped, ClaimedHids,
    HidDeviceInfo,
};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use windows::core::{w, PCSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::Input::XboxController::{
    XInputGetBatteryInformation, BATTERY_DEVTYPE_GAMEPAD, BATTERY_LEVEL_EMPTY, BATTERY_LEVEL_FULL,
    BATTERY_LEVEL_LOW, BATTERY_LEVEL_MEDIUM, BATTERY_TYPE_DISCONNECTED, BATTERY_TYPE_WIRED,
    XINPUT_BATTERY_INFORMATION, XINPUT_CAPABILITIES,
};

const BEITONG_VIDS: &[u16] = &[0x20DD, 0x20BC];
const BEITONG_PID: u16 = 0x5159;
const SONY_VID: u16 = 0x054C;

#[derive(Clone, Copy)]
enum SonyFamily {
    DualSense,
    DualShock4,
}

fn sony_model(pid: u16) -> Option<(SonyFamily, &'static str)> {
    Some(match pid {
        0x0CE6 => (SonyFamily::DualSense, "DualSense"),
        0x0DF2 => (SonyFamily::DualSense, "DualSense Edge"),
        0x05C4 | 0x09CC => (SonyFamily::DualShock4, "DualShock 4"),
        _ => return None,
    })
}

fn sony_report(family: SonyFamily, bluetooth: bool, input: &[u8]) -> Option<(u8, bool)> {
    let (report_id, len, offset) = match (family, bluetooth) {
        (SonyFamily::DualSense, false) => (0x01, 64, 53),
        (SonyFamily::DualSense, true) => (0x31, 78, 54),
        (SonyFamily::DualShock4, false) => (0x01, 64, 30),
        (SonyFamily::DualShock4, true) => (0x11, 78, 32),
    };
    if input.len() < len || input[0] != report_id {
        return None;
    }
    let state = input[offset];
    let level = state & 0x0F;
    match family {
        SonyFamily::DualSense => match state >> 4 {
            0 => Some((level.min(10) * 10, false)),
            1 => Some((level.min(10) * 10, true)),
            2 => Some((100, false)),
            _ => None,
        },
        SonyFamily::DualShock4 => {
            let cable = state & 0x10 != 0;
            Some((level.min(10) * 10, cable && level < 11))
        }
    }
}

fn probe_sony(
    hids: &[HidDeviceInfo],
    claimed: &mut ClaimedHids,
    pnp: &mut [PnpBattery],
) -> Vec<DeviceBattery> {
    let mut out = Vec::new();
    for dev in hids {
        if dev.vid != SONY_VID || !matches!((dev.usage_page, dev.usage), (1, 4 | 5)) {
            continue;
        }
        let Some((family, name)) = sony_model(dev.pid) else {
            continue;
        };
        let bluetooth = match (family, dev.input_len) {
            (_, 64) => false,
            (_, 78) | (SonyFamily::DualShock4, 547) => true,
            _ => continue,
        };
        let Some(handle) = open_hid_read(&dev.path, true) else {
            continue;
        };
        // On Bluetooth the calibration GET_FEATURE enables the full input report
        // on controllers that initially send only the short button report.
        if bluetooth && dev.feature_len >= 41 {
            let mut calibration = vec![0; dev.feature_len as usize];
            calibration[0] = 0x05;
            get_feature(handle, &mut calibration);
        }
        let deadline = Instant::now() + Duration::from_millis(150);
        let mut report = vec![0; dev.input_len as usize];
        let state = loop {
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u32;
            if remaining == 0 {
                break None;
            }
            let Some(len) = read_overlapped(handle, &mut report, remaining) else {
                break None;
            };
            if let Some(state) = sony_report(family, bluetooth, &report[..len.min(report.len())]) {
                break Some(state);
            }
        };
        unsafe {
            let _ = CloseHandle(handle);
        }
        let Some((pct, charging)) = state else {
            continue;
        };
        claimed.insert(dev.vid_pid());
        let battery = DeviceBattery {
            id: format!("sony_{:04x}_{}", dev.pid, dev.physical_id()),
            name: name.into(),
            category: DeviceCategory::Gamepad,
            percentage: Some(pct),
            charging,
            online: true,
            connection: if bluetooth { "蓝牙" } else { "USB 有线" }.into(),
            last_seen_online_ts: None,
        };
        // Keep Sony's actual charging status and level, while reusing the Bluetooth
        // device identity if the PnP battery property belongs to the same controller.
        if !merge_hid_reading(pnp, dev, &battery) {
            out.push(battery);
        }
    }
    out
}

fn probe_beitong(
    hids: &[HidDeviceInfo],
    claimed: &mut ClaimedHids,
) -> (Vec<DeviceBattery>, ClaimedHids) {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut online = ClaimedHids::new();
    for dev in hids {
        if !BEITONG_VIDS.contains(&dev.vid)
            || dev.pid != BEITONG_PID
            || !matches!((dev.usage_page, dev.usage), (0xFF00, 0xFF | 1))
            || dev.input_len != 64
            || dev.output_len != 64
            || !seen.insert(dev.vid_pid())
        {
            continue;
        }
        claimed.insert(dev.vid_pid());
        let mut state = None;
        if let Some(handle) = open_hid(&dev.path, true, true) {
            let mut request = [0u8; 64];
            request[..2].copy_from_slice(&[0x02, 0x15]);
            let mut reply = [0u8; 64];
            if let Some(len) = write_and_read_overlapped(handle, &request, &mut reply, 200) {
                if len >= 5 && reply[..2] == [0x02, 0x15] && reply[2] <= 100 {
                    state = Some((reply[2], reply[4] & 0x0F == 1));
                }
            }
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
        let name = if dev.product.contains("KP20D") {
            "北通 KP20D"
        } else if dev.product.trim().is_empty() {
            "北通无线手柄"
        } else {
            dev.product.trim()
        };
        if state.is_some() {
            online.insert(dev.vid_pid());
        }
        out.push(DeviceBattery {
            id: format!("beitong_{:04X}_{:04X}", dev.vid, dev.pid),
            name: name.into(),
            category: DeviceCategory::Gamepad,
            percentage: state.map(|(pct, _)| pct),
            charging: state.is_some_and(|(_, charging)| charging),
            online: state.is_some(),
            connection: if state.is_some() {
                "2.4G 无线"
            } else {
                "2.4G 接收器待机"
            }
            .into(),
            last_seen_online_ts: None,
        });
    }
    (out, online)
}

// XInputGetBatteryInformation exposes only the slot number. XInput 1.4's
// optional extended capability call can associate that slot with a VID/PID.
#[repr(C)]
#[derive(Default)]
struct XInputCapabilitiesEx {
    capabilities: XINPUT_CAPABILITIES,
    vendor_id: u16,
    product_id: u16,
    version: u16,
    reserved: u16,
    reserved2: u32,
}

fn xinput_vid_pid(slot: u32) -> Option<(u16, u16)> {
    type Query = unsafe extern "system" fn(u32, u32, u32, *mut XInputCapabilitiesEx) -> u32;
    unsafe {
        let module = GetModuleHandleW(w!("xinput1_4.dll")).ok()?;
        let proc = GetProcAddress(module, PCSTR(108usize as *const u8))?;
        let query: Query = std::mem::transmute(proc);
        let mut caps = XInputCapabilitiesEx::default();
        (query(1, slot, 0, &mut caps) == 0).then_some((caps.vendor_id, caps.product_id))
    }
}

pub fn probe_gamepads(
    hids: &[HidDeviceInfo],
    claimed: &mut ClaimedHids,
    pnp: &mut [PnpBattery],
) -> Vec<DeviceBattery> {
    let (mut out, mut covered_beitong) = probe_beitong(hids, claimed);
    out.extend(probe_sony(hids, claimed, pnp));

    for slot in 0..4 {
        let mut info = XINPUT_BATTERY_INFORMATION::default();
        let status =
            unsafe { XInputGetBatteryInformation(slot, BATTERY_DEVTYPE_GAMEPAD, &mut info) };
        if status != 0 || info.BatteryType == BATTERY_TYPE_DISCONNECTED {
            continue;
        }
        if !covered_beitong.is_empty()
            && xinput_vid_pid(slot).is_some_and(|id| covered_beitong.remove(&id))
        {
            continue;
        }
        let wired = info.BatteryType == BATTERY_TYPE_WIRED;
        let pct = if wired {
            100
        } else {
            match info.BatteryLevel {
                BATTERY_LEVEL_EMPTY => 10,
                BATTERY_LEVEL_LOW => 30,
                BATTERY_LEVEL_MEDIUM => 65,
                BATTERY_LEVEL_FULL => 100,
                _ => 50,
            }
        };
        out.push(DeviceBattery {
            id: format!("xinput_{slot}"),
            name: format!("Xbox/XInput 手柄 #{}", slot + 1),
            category: DeviceCategory::Gamepad,
            percentage: Some(pct),
            charging: wired,
            online: true,
            connection: if wired { "有线" } else { "无线" }.into(),
            last_seen_online_ts: None,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dualsense_usb_and_bluetooth_full_reports() {
        let mut usb = [0; 64];
        usb[0] = 0x01;
        usb[53] = 0x15;
        assert_eq!(
            sony_report(SonyFamily::DualSense, false, &usb),
            Some((50, true))
        );
        let mut bt = [0; 78];
        bt[0] = 0x31;
        bt[54] = 0x29;
        assert_eq!(
            sony_report(SonyFamily::DualSense, true, &bt),
            Some((100, false))
        );
        bt[54] = 0xA2;
        assert_eq!(sony_report(SonyFamily::DualSense, true, &bt), None);
        bt[0] = 1;
        assert_eq!(sony_report(SonyFamily::DualSense, true, &bt), None);
    }

    #[test]
    fn parses_dualshock_usb_and_padded_bluetooth_reports() {
        let mut usb = [0; 64];
        usb[0] = 0x01;
        usb[30] = 0x18;
        assert_eq!(
            sony_report(SonyFamily::DualShock4, false, &usb),
            Some((80, true))
        );
        usb[30] = 0x1B;
        assert_eq!(
            sony_report(SonyFamily::DualShock4, false, &usb),
            Some((100, false))
        );
        let mut bt = [0; 547];
        bt[0] = 0x11;
        bt[32] = 0x03;
        assert_eq!(
            sony_report(SonyFamily::DualShock4, true, &bt),
            Some((30, false))
        );
        assert_eq!(sony_report(SonyFamily::DualShock4, true, &bt[..10]), None);
    }
}
