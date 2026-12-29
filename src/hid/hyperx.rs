use crate::config::{DeviceBattery, DeviceCategory};
use crate::hid::{
    open_hid, read_overlapped, write_and_read_overlapped, write_overlapped, ClaimedHids, HidDeviceInfo,
};
use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE};

const HP_HYPERX_VID: u16 = 0x03F0;
const CLOUD_III_PIDS: &[u16] = &[0x05B7, 0x06BE, 0x0FCC];
const CLOUD_III_REPORT_LEN: usize = 62;
const REPORT_ID: u8 = 0x66;
const READ_CONNECTED: u8 = 0x82;
const READ_BATTERY: u8 = 0x89;
const READ_CHARGING: u8 = 0x8A;

#[derive(Debug, PartialEq, Eq)]
struct Reading {
    percentage: Option<u8>,
    charging: bool,
}

fn matches_cloud_iii_interface(dev: &HidDeviceInfo) -> bool {
    dev.vid == HP_HYPERX_VID
        && dev.pid == 0x05B7
        && (dev.usage_page, dev.usage) == (0xFF13, 1)
        && usize::from(dev.input_len) == CLOUD_III_REPORT_LEN
        && usize::from(dev.output_len) == CLOUD_III_REPORT_LEN
        && dev.feature_len == 0
}

fn response_payload(bytes: &[u8], command: u8, event: u8) -> Option<[u8; 3]> {
    match bytes {
        [REPORT_ID, code, first, second, third, ..] if *code == command || *code == event => {
            Some([*first, *second, *third])
        }
        _ => None,
    }
}

fn query_cloud_iii(handle: HANDLE, command: u8, event: u8) -> Option<[u8; 3]> {
    let mut request = [0; CLOUD_III_REPORT_LEN];
    request[..2].copy_from_slice(&[REPORT_ID, command]);
    if !write_overlapped(handle, &request, 200) {
        return None;
    }

    let deadline = Instant::now() + Duration::from_millis(200);
    let mut input = [0; CLOUD_III_REPORT_LEN];
    loop {
        let remaining_ms = deadline.saturating_duration_since(Instant::now()).as_millis() as u32;
        if remaining_ms == 0 {
            return None;
        }
        let size = read_overlapped(handle, &mut input, remaining_ms)?;
        if let Some(payload) = response_payload(input.get(..size)?, command, event) {
            return Some(payload);
        }
    }
}

fn read_cloud_iii(mut query: impl FnMut(u8, u8) -> Option<[u8; 3]>) -> Option<Reading> {
    let connected = query(READ_CONNECTED, 0x0B).map(|data| data[0]);
    if connected == Some(0) {
        return None;
    }
    let percentage = query(READ_BATTERY, 0x0D)
        .and_then(|[status1, status2, level]| {
            ((status1 != 0 || status2 != 0) && level <= 100).then_some(level)
        });
    if connected != Some(1) && percentage.is_none() {
        return None;
    }
    let charging = query(READ_CHARGING, 0x0C).is_some_and(|data| data[0] == 1);
    Some(Reading { percentage, charging })
}

fn read_legacy(handle: HANDLE, dev: &HidDeviceInfo) -> Option<Reading> {
    let mut request = vec![0; usize::from(dev.output_len)];
    let mut reply = vec![0; usize::from(dev.input_len)];

    request[..2].copy_from_slice(&[REPORT_ID, READ_BATTERY]);
    let size = write_and_read_overlapped(handle, &request, &mut reply, 200)?;
    let [_, _, percentage] = response_payload(reply.get(..size)?, READ_BATTERY, READ_BATTERY)?;
    if !(1..=100).contains(&percentage) {
        return None;
    }

    request[1] = READ_CHARGING;
    let charging = write_and_read_overlapped(handle, &request, &mut reply, 150)
        .and_then(|size| response_payload(reply.get(..size)?, READ_CHARGING, READ_CHARGING))
        .is_some_and(|data| data[2] != 0);
    Some(Reading { percentage: Some(percentage), charging })
}

fn read_battery(dev: &HidDeviceInfo) -> Option<Reading> {
    let handle = open_hid(&dev.path, true, true)?;
    let reading = if matches_cloud_iii_interface(dev) {
        read_cloud_iii(|command, event| query_cloud_iii(handle, command, event))
    } else {
        read_legacy(handle, dev)
    };
    unsafe {
        let _ = CloseHandle(handle);
    }
    reading
}

pub fn probe_hyperx(hids: &[HidDeviceInfo], claimed: &mut ClaimedHids) -> Vec<DeviceBattery> {
    probe_interfaces(hids, claimed, read_battery)
}

fn probe_interfaces(
    hids: &[HidDeviceInfo],
    claimed: &mut ClaimedHids,
    read: impl Fn(&HidDeviceInfo) -> Option<Reading>,
) -> Vec<DeviceBattery> {
    let mut out = Vec::new();
    let mut seen_paths = HashSet::new();
    let mut standby = BTreeMap::new();

    for dev in hids {
        if dev.vid != HP_HYPERX_VID
            || !CLOUD_III_PIDS.contains(&dev.pid)
            || dev.usage_page != 0xFF13
            || dev.output_len < 2
            || dev.input_len < 5
            || claimed.contains(&dev.vid_pid())
            || !seen_paths.insert(&dev.path)
        {
            continue;
        }

        let reading = read(dev);
        let battery = DeviceBattery {
            id: format!("hyperx_{:04X}", dev.pid),
            name: if dev.product.trim().is_empty() {
                "HyperX Cloud III Wireless".to_string()
            } else {
                dev.product.trim().to_string()
            },
            category: DeviceCategory::Headset,
            percentage: reading.as_ref().and_then(|value| value.percentage),
            charging: reading.as_ref().is_some_and(|value| value.charging),
            online: reading.is_some(),
            connection: "2.4G 无线".to_string(),
            last_seen_online_ts: None,
        };

        if battery.online {
            claimed.insert(dev.vid_pid());
            standby.remove(&dev.pid);
            out.push(battery);
        } else {
            standby.entry(dev.pid).or_insert(battery);
        }
    }

    claimed.extend(standby.keys().map(|&pid| (HP_HYPERX_VID, pid)));
    out.extend(standby.into_values());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_documented_reply_codes_and_ignores_unrelated_reports() {
        assert_eq!(response_payload(&[0x66, 0x89, 1, 0, 0], 0x89, 0x0D), Some([1, 0, 0]));
        assert_eq!(response_payload(&[0x66, 0x0D, 1, 0, 72], 0x89, 0x0D), Some([1, 0, 72]));
        assert_eq!(response_payload(&[0x66, 0x0C, 1, 0, 0], 0x89, 0x0D), None);
    }

    #[test]
    fn connection_status_distinguishes_offline_unknown_and_empty_battery() {
        let answer = read_cloud_iii(|command, _| (command == READ_CONNECTED).then_some([1, 0, 0]));
        assert_eq!(answer, Some(Reading { percentage: None, charging: false }));

        let answer = read_cloud_iii(|command, _| match command {
            READ_CONNECTED => Some([1, 0, 0]),
            READ_BATTERY => Some([1, 0, 0]),
            READ_CHARGING => Some([1, 0, 0]),
            _ => None,
        });
        assert_eq!(answer, Some(Reading { percentage: Some(0), charging: true }));

        assert_eq!(read_cloud_iii(|_, _| Some([0, 0, 72])), None);
        assert_eq!(read_cloud_iii(|command, _| (command == READ_BATTERY).then_some([0, 0, 72])), None);
    }

    #[test]
    fn failed_collection_does_not_hide_a_live_collection_for_the_same_pid() {
        let devices = ["failed", "live"].map(|path| HidDeviceInfo {
            path: path.into(),
            vid: HP_HYPERX_VID,
            pid: 0x05B7,
            usage_page: 0xFF13,
            usage: 1,
            input_len: CLOUD_III_REPORT_LEN as u16,
            output_len: CLOUD_III_REPORT_LEN as u16,
            feature_len: 0,
            product: String::new(),
            container_id: None,
        });
        let mut claimed = ClaimedHids::new();
        let result = probe_interfaces(&devices, &mut claimed, |dev| {
            (dev.path == "live").then_some(Reading { percentage: Some(73), charging: false })
        });
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].percentage, Some(73));
        assert!(result[0].online);
        assert!(claimed.contains(&(HP_HYPERX_VID, 0x05B7)));
    }
}
