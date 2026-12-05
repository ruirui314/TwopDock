use crate::config::{DeviceBattery, DeviceCategory};
use crate::hid::{get_feature, open_hid, set_feature, ClaimedHids, HidDeviceInfo};
use std::collections::{HashMap, HashSet};
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE};

const RAZER_VID: u16 = 0x1532;
const REPORT_LEN: usize = 91;
const BATTERY_CLASS: u8 = 0x07;
const BATTERY_LEVEL: u8 = 0x80;
const BATTERY_CHARGING: u8 = 0x84;

#[derive(Clone, Copy)]
struct Model {
    name: &'static str,
    category: DeviceCategory,
    wired: bool,
    tx_id: u8,
}

fn model(pid: u16) -> Option<Model> {
    let (name, wired_pid) = match pid {
        0x007C | 0x007D => ("DeathAdder V2 Pro", 0x007C),
        0x0072 | 0x0073 => ("Mamba Wireless", 0x0072),
        0x0080 | 0x007F => ("Pro Click", 0x0080),
        0x0083 => ("Basilisk X HyperSpeed", 0),
        0x0086 | 0x0088 => ("Basilisk Ultimate", 0x0086),
        0x008F | 0x0090 => ("Naga Pro", 0x008F),
        0x0094 => ("Orochi V2", 0),
        0x009A => ("Pro Click Mini", 0),
        0x009C => ("DeathAdder V2 X HyperSpeed", 0),
        0x009E | 0x009F => ("Viper Mini Signature Edition", 0x009E),
        0x00A5 | 0x00A6 => ("Viper V2 Pro", 0x00A5),
        0x00A7 | 0x00A8 => ("Naga V2 Pro", 0x00A7),
        0x00AA | 0x00AB => ("Basilisk V3 Pro", 0x00AA),
        0x00AF | 0x00B0 => ("Cobra Pro", 0x00AF),
        0x00B3 => ("HyperPolling Wireless Dongle", 0),
        0x00B4 => ("Naga V2 HyperSpeed", 0),
        0x00B6 | 0x00B7 => ("DeathAdder V3 Pro", 0x00B6),
        0x00B8 => ("Viper V3 HyperSpeed", 0),
        0x00B9 => ("Basilisk V3 X HyperSpeed", 0),
        0x00BE | 0x00BF => ("DeathAdder V4 Pro", 0x00BE),
        0x00C0 | 0x00C1 => ("Viper V3 Pro", 0x00C0),
        0x00C2 | 0x00C3 => ("DeathAdder V3 Pro", 0x00C2),
        0x00C4 | 0x00C5 => ("DeathAdder V3 HyperSpeed", 0x00C4),
        0x00C7 | 0x00C8 => ("Pro Click V2 Vertical Edition", 0x00C7),
        0x00CC | 0x00CD => ("Basilisk V3 Pro 35K", 0x00CC),
        0x00D0 | 0x00D1 => ("Pro Click V2", 0x00D0),
        0x00D6 | 0x00D7 => ("Basilisk V3 Pro 35K Phantom Green Edition", 0x00D6),
        0x00DA | 0x00DB => ("Cobra HyperSpeed", 0x00DA),
        0x00DE | 0x00DF => ("Viper V3 Pro SE", 0x00DE),
        0x00E2 | 0x00E3 => ("Basilisk V4 Pro", 0x00E2),
        0x00E5 | 0x00E6 => ("Viper V4 Pro", 0x00E5),
        0x0258 | 0x0271 => ("BlackWidow V3 Mini HyperSpeed", 0x0258),
        0x025A | 0x025C => ("BlackWidow V3 Pro", 0x025A),
        0x0290 | 0x0292 => ("DeathStalker V2 Pro", 0x0292),
        0x02B9 | 0x02BA => ("BlackWidow V4 Mini HyperSpeed", 0x02B9),
        0x02D5 | 0x02D7 => ("BlackWidow V4 Tenkeyless HyperSpeed", 0x02D7),
        _ => return None,
    };
    let keyboard = pid >= 0x0200;
    Some(Model {
        name,
        category: if keyboard {
            DeviceCategory::Keyboard
        } else {
            DeviceCategory::Mouse
        },
        wired: pid == wired_pid,
        tx_id: if keyboard && pid != wired_pid {
            0x9F
        } else if matches!(pid, 0x007C | 0x007D | 0x0086 | 0x0088) {
            0xFF
        } else {
            0x1F
        },
    })
}

fn checksum(packet: &[u8; REPORT_LEN]) -> u8 {
    packet[3..89].iter().fold(0, |crc, byte| crc ^ byte)
}

fn send_razer_cmd(handle: HANDLE, tx_id: u8, command: u8) -> Option<u8> {
    let mut packet = [0; REPORT_LEN];
    packet[2] = tx_id;
    packet[6] = 2;
    packet[7] = BATTERY_CLASS;
    packet[8] = command;
    packet[89] = checksum(&packet);

    for _ in 0..3 {
        if !set_feature(handle, &packet) {
            return None;
        }
        thread::sleep(Duration::from_millis(60));
        let mut reply = [0; REPORT_LEN];
        if !get_feature(handle, &mut reply)
            || reply[0] != 0
            || reply[7] != BATTERY_CLASS
            || reply[8] != command
        {
            return None;
        }
        match reply[1] {
            0x01 => continue,
            0x02 if reply[6] >= 2 => return Some(reply[10]),
            _ => return None,
        }
    }
    None
}

fn read_razer_battery(dev: &HidDeviceInfo, model: Model) -> Option<(u8, bool)> {
    let handle = open_hid(&dev.path, true, false).or_else(|| open_hid(&dev.path, false, false))?;
    let mut result = None;
    let fallback = [model.tx_id, 0x1F, 0xFF, 0x9F, 0x3F];
    for (i, &tx_id) in fallback.iter().enumerate() {
        if fallback[..i].contains(&tx_id) {
            continue;
        }
        if let Some(raw) = send_razer_cmd(handle, tx_id, BATTERY_LEVEL) {
            let pct = ((u16::from(raw) * 100 + 127) / 255) as u8;
            // Early models may implement battery level without a charging response.
            let charging =
                send_razer_cmd(handle, tx_id, BATTERY_CHARGING).is_some_and(|value| value != 0);
            result = Some((pct, charging));
            break;
        }
    }
    unsafe {
        let _ = CloseHandle(handle);
    }
    result
}

pub fn probe_razer(hids: &[HidDeviceInfo], claimed: &mut ClaimedHids) -> Vec<DeviceBattery> {
    probe_interfaces(hids, claimed, read_razer_battery)
}

fn probe_interfaces(
    hids: &[HidDeviceInfo],
    claimed: &mut ClaimedHids,
    read: impl Fn(&HidDeviceInfo, Model) -> Option<(u8, bool)>,
) -> Vec<DeviceBattery> {
    let mut out = Vec::new();
    let mut seen_paths = HashSet::new();
    let mut standby = HashMap::new();
    for dev in hids {
        if dev.vid != RAZER_VID
            || dev.feature_len as usize != REPORT_LEN
            || !matches!(
                (dev.usage_page, dev.usage),
                (1, 0 | 2 | 6) | (0xFF00, 0 | 1 | 2)
            )
            || claimed.contains(&dev.vid_pid())
        {
            continue;
        }
        let Some(model) = model(dev.pid) else {
            continue;
        };
        if !seen_paths.insert(&dev.path) {
            continue;
        }
        let reading = read(dev, model);
        let battery = DeviceBattery {
            id: format!("razer_{:04X}", dev.pid),
            name: format!("Razer {}", model.name),
            category: model.category,
            percentage: reading.map(|(pct, _)| pct),
            charging: reading.is_some_and(|(_, charging)| charging),
            online: reading.is_some(),
            connection: if model.wired {
                "USB 有线"
            } else {
                "2.4G 无线"
            }
            .into(),
            last_seen_online_ts: None,
        };
        if reading.is_some() {
            claimed.insert(dev.vid_pid());
            standby.remove(&dev.pid);
            out.push(battery);
        } else if !model.wired {
            standby.entry(dev.pid).or_insert(battery);
        }
    }
    claimed.extend(standby.keys().map(|&pid| (RAZER_VID, pid)));
    let mut standby: Vec<_> = standby.into_values().collect();
    standby.sort_by(|left, right| left.id.cmp(&right.id));
    out.extend(standby);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn tries_next_collection_for_the_same_pid_until_success() {
        let make_device = |path: &str| HidDeviceInfo {
            path: path.into(),
            vid: RAZER_VID,
            pid: 0x00E6,
            usage_page: 1,
            usage: 0,
            input_len: 0,
            output_len: 0,
            feature_len: REPORT_LEN as u16,
            product: String::new(),
            container_id: None,
        };
        let hids = ["failed", "failed", "valid", "unused"].map(make_device);
        let visited = RefCell::new(Vec::new());
        let mut claimed = ClaimedHids::new();
        let batteries = probe_interfaces(&hids, &mut claimed, |dev, _| {
            visited.borrow_mut().push(dev.path.clone());
            (dev.path == "valid").then_some((63, false))
        });
        assert_eq!(*visited.borrow(), ["failed", "valid"]);
        assert_eq!(batteries.len(), 1);
        assert_eq!(batteries[0].percentage, Some(63));
        assert!(claimed.contains(&(RAZER_VID, 0x00E6)));
    }
}
