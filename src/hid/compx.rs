use super::{open_hid, read_overlapped, write_overlapped, ClaimedHids, HidDeviceInfo};
use crate::config::{DeviceBattery, DeviceCategory};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE};

const REPORT_LEN: usize = 17;
const REPORT_ID: u8 = 0x08;
const GET_LINK: u8 = 0x03;
const GET_POWER: u8 = 0x04;

fn model(dev: &HidDeviceInfo) -> Option<(&'static str, bool)> {
    if (dev.usage_page, dev.usage, dev.input_len, dev.output_len)
        != (0xFF02, 0x0002, REPORT_LEN as u16, REPORT_LEN as u16)
    {
        return None;
    }
    let name = dev.product.to_lowercase();
    if ["keyboard", "键盘", "headset", "耳机"]
        .iter()
        .any(|&word| name.contains(word))
    {
        return None;
    }
    Some(match dev.vid_pid() {
        (0x3554, 0xF58F) => ("VXE Dragonfly R1 SE+", true),
        (0x373B, 0x1085) => ("VXE Dragonfly R1 SE+", false),
        (0x3554, 0xF58C) => ("VXE Dragonfly R1 Pro Max", true),
        (0x3554, 0xF58A) => ("VXE Dragonfly R1 Pro Max", false),
        (0x373B, 0x1272) => ("VXE Dragonfly R1 Pro", true),
        (0x373B, 0x128E) => ("ATK A9 Mini+", true),
        (0x373B, 0x1278) => ("ATK / VXE 8K 接收器", false),
        (0x3554, 0xF507) => ("Pulsar 无线鼠标", true),
        (0x3554, 0xF508 | 0xF509) => ("Pulsar 无线鼠标", false),
        (0x3554, 0xF57D) => ("Kysona M600", true),
        (0x3554, 0xF57C) => ("Kysona M600", false),
        (0x3554, 0xF5D5) => ("Kysona 无线鼠标", false),
        (0x3770, 0x0100) => ("Hitscan Hyperlight", true),
        (0x3770, 0x0200 | 0x0300) => ("Hitscan Hyperlight", false),
        _ => return None,
    })
}

fn checksum(frame: &[u8]) -> u8 {
    0x55u8.wrapping_sub(
        frame[..REPORT_LEN - 1]
            .iter()
            .copied()
            .fold(0, u8::wrapping_add),
    )
}

fn request(command: u8) -> [u8; REPORT_LEN] {
    let mut frame = [0; REPORT_LEN];
    frame[0] = REPORT_ID;
    frame[1] = command;
    frame[REPORT_LEN - 1] = checksum(&frame);
    frame
}

fn valid_reply(frame: &[u8], command: u8) -> bool {
    frame.len() >= REPORT_LEN
        && frame[0] == REPORT_ID
        && frame[1] == command
        && frame[REPORT_LEN - 1] == checksum(frame)
}

fn link_state(frame: &[u8]) -> Option<bool> {
    if !valid_reply(frame, GET_LINK) {
        return None;
    }
    match frame[6] {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

fn battery_state(frame: &[u8]) -> Option<(u8, bool)> {
    (valid_reply(frame, GET_POWER) && frame[6] <= 100).then(|| (frame[6], frame[7] != 0))
}

fn query(handle: HANDLE, command: u8) -> Option<[u8; REPORT_LEN]> {
    if !write_overlapped(handle, &request(command), 150) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(180);
    let mut reply = [0; REPORT_LEN];
    loop {
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u32;
        if remaining == 0 {
            return None;
        }
        let len = read_overlapped(handle, &mut reply, remaining)?;
        if len >= 2 && reply[0] == REPORT_ID && reply[1] == command {
            return valid_reply(&reply[..len], command).then_some(reply);
        }
    }
}

fn read_battery(handle: HANDLE, wired: bool) -> Option<Option<(u8, bool)>> {
    if !wired && !link_state(&query(handle, GET_LINK)?)? {
        return Some(None);
    }
    battery_state(&query(handle, GET_POWER)?).map(Some)
}

pub fn probe_compx(hids: &[HidDeviceInfo], claimed: &mut ClaimedHids) -> Vec<DeviceBattery> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for dev in hids {
        let Some((name, wired)) = model(dev) else {
            continue;
        };
        if !seen.insert(&dev.path) {
            continue;
        }
        let Some(handle) = open_hid(&dev.path, true, true) else {
            continue;
        };
        let state = read_battery(handle, wired);
        unsafe {
            let _ = CloseHandle(handle);
        }
        let Some(state) = state else { continue };
        claimed.insert(dev.vid_pid());
        out.push(DeviceBattery {
            id: format!("compx_{:04X}_{:04X}", dev.vid, dev.pid),
            name: name.into(),
            category: DeviceCategory::Mouse,
            percentage: state.map(|(pct, _)| pct),
            charging: state.is_some_and(|(_, charging)| charging),
            online: state.is_some(),
            connection: if wired { "USB 有线" } else { "2.4G 无线" }.into(),
            last_seen_online_ts: None,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_17_byte_requests_with_known_checksums() {
        assert_eq!(
            request(GET_LINK),
            [8, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x4A]
        );
        assert_eq!(request(GET_POWER)[16], 0x49);
    }

    #[test]
    fn validates_link_and_power_replies() {
        let mut link = request(GET_LINK);
        assert_eq!(link_state(&link), Some(false));
        link[6] = 1;
        link[16] = checksum(&link);
        assert_eq!(link_state(&link), Some(true));
        assert_eq!(link_state(&link[..16]), None);
        assert_eq!(battery_state(&link), None);

        let mut power = request(GET_POWER);
        power[6] = 85;
        power[7] = 1;
        assert_eq!(battery_state(&power), None);
        power[16] = checksum(&power);
        assert_eq!(battery_state(&power), Some((85, true)));
        power[6] = 101;
        power[16] = checksum(&power);
        assert_eq!(battery_state(&power), None);
    }
}
