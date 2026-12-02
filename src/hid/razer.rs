use crate::config::{DeviceBattery, DeviceCategory};
use crate::hid::{get_feature, open_hid, set_feature, HidDeviceInfo};
use std::collections::HashSet;
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::CloseHandle;

const RAZER_VID: u16 = 0x1532;

fn razer_product_name(pid: u16, fallback: &str) -> String {
    match pid {
        0x00A5 | 0x00A6 => "Razer Viper V2 Pro".to_string(),
        0x00B6 | 0x00B7 => "Razer DeathAdder V3 Pro".to_string(),
        0x00C0 | 0x00C1 => "Razer Viper V3 Pro".to_string(),
        0x00AA | 0x00AB => "Razer Basilisk V3 Pro".to_string(),
        _ => {
            if fallback.trim().is_empty() {
                format!("Razer Wireless ({pid:04X})")
            } else {
                fallback.trim().to_string()
            }
        }
    }
}

fn send_razer_cmd(
    handle: windows::Win32::Foundation::HANDLE,
    tx_id: u8,
    cmd_class: u8,
    cmd_id: u8,
) -> Option<[u8; 91]> {
    let mut pkt = [0u8; 91];
    pkt[0] = 0x00; // HID Report ID
    pkt[1] = 0x00; // Status
    pkt[2] = tx_id; // Transaction ID (0x1F for dongle -> mouse, 0xFF for wired/direct)
    pkt[6] = 0x02; // Data size
    pkt[7] = cmd_class;
    pkt[8] = cmd_id;

    let mut crc = 0u8;
    for &b in &pkt[3..=88] {
        crc ^= b;
    }
    pkt[89] = crc;

    if !set_feature(handle, &pkt) {
        return None;
    }
    thread::sleep(Duration::from_millis(60));

    let mut resp = [0u8; 91];
    resp[0] = 0x00;
    if !get_feature(handle, &mut resp) {
        return None;
    }
    Some(resp)
}

pub fn probe_razer(hids: &[HidDeviceInfo]) -> Vec<DeviceBattery> {
    let mut out = Vec::new();
    let mut seen_pids = HashSet::new();

    for dev in hids {
        if dev.vid != RAZER_VID || dev.feature_len != 91 {
            continue;
        }
        if !seen_pids.insert(dev.pid) {
            continue;
        }

        // 先尝试读写，不行再以 0 访问打开（Razer 控制接口允许 0 访问做 Feature 查询）
        let handle = open_hid(&dev.path, true, false).or_else(|| open_hid(&dev.path, false, false));
        let Some(handle) = handle else {
            continue;
        };

        let mut percentage = None;
        let mut charging = false;
        let mut online = false;

        for tx_id in [0x1Fu8, 0xFFu8] {
            if let Some(resp) = send_razer_cmd(handle, tx_id, 0x07, 0x80) {
                // Status 0x02 表示命令成功响应
                if resp[1] == 0x02 {
                    let raw = resp[10];
                    let pct = ((raw as u32 * 100 + 127) / 255).min(100) as u8;
                    percentage = Some(pct);
                    online = true;

                    if let Some(chg_resp) = send_razer_cmd(handle, tx_id, 0x07, 0x84) {
                        if chg_resp[1] == 0x02 {
                            charging = chg_resp[10] != 0;
                        }
                    }
                    break;
                }
            }
        }

        unsafe {
            let _ = CloseHandle(handle);
        }

        let is_wired = dev.pid == 0x00A5 || dev.pid == 0x00B6 || dev.pid == 0x00C0;
        out.push(DeviceBattery {
            id: format!("razer_{:04X}", dev.pid),
            name: razer_product_name(dev.pid, &dev.product),
            category: DeviceCategory::Mouse,
            percentage,
            charging: charging || is_wired,
            online,
            connection: if is_wired { "USB 有线" } else { "2.4G 无线" }.to_string(),
            last_seen_online_ts: None,
        });
    }

    out
}
