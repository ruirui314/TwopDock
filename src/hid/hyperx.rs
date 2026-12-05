use crate::config::{DeviceBattery, DeviceCategory};
use crate::hid::{open_hid, write_and_read_overlapped, ClaimedHids, HidDeviceInfo};
use std::collections::HashSet;
use windows::Win32::Foundation::CloseHandle;

const HP_HYPERX_VID: u16 = 0x03F0;
const CLOUD_III_PIDS: &[u16] = &[0x05B7, 0x06BE, 0x0FCC];

pub fn probe_hyperx(hids: &[HidDeviceInfo], claimed: &mut ClaimedHids) -> Vec<DeviceBattery> {
    let mut out = Vec::new();
    let mut seen_pids = HashSet::new();

    for dev in hids {
        if dev.vid != HP_HYPERX_VID || !CLOUD_III_PIDS.contains(&dev.pid) {
            continue;
        }
        if dev.usage_page != 0xFF13 || dev.output_len == 0 || dev.input_len == 0 {
            continue;
        }
        if !seen_pids.insert(dev.pid) {
            continue;
        }
        claimed.insert(dev.vid_pid());

        let Some(handle) = open_hid(&dev.path, true, true) else {
            continue;
        };

        let mut percentage = None;
        let mut charging = false;
        let mut online = false;

        let out_len = dev.output_len as usize;
        let in_len = dev.input_len as usize;
        let mut pkt = vec![0u8; out_len];
        let mut rbuf = vec![0u8; in_len];

        // Report ID 0x66, SubCmd 0x89 -> 电量位于第 4 字节 (0..100)
        if out_len >= 2 {
            pkt[0] = 0x66;
            pkt[1] = 0x89;
            if let Some(n) = write_and_read_overlapped(handle, &pkt, &mut rbuf, 200) {
                if n >= 5 && rbuf[0] == 0x66 && rbuf[1] == 0x89 {
                    let val = rbuf[4];
                    if (1..=100).contains(&val) {
                        percentage = Some(val);
                        online = true;
                    }
                }
            }
        }

        // Report ID 0x66, SubCmd 0x8A -> 充电状态
        if online && out_len >= 2 {
            pkt.fill(0);
            pkt[0] = 0x66;
            pkt[1] = 0x8A;
            rbuf.fill(0);
            if let Some(n) = write_and_read_overlapped(handle, &pkt, &mut rbuf, 150) {
                if n >= 5 && rbuf[0] == 0x66 && rbuf[1] == 0x8A {
                    charging = rbuf[4] != 0;
                }
            }
        }

        unsafe {
            let _ = CloseHandle(handle);
        }

        let name = if dev.product.trim().is_empty() {
            "HyperX Cloud III Wireless".to_string()
        } else {
            dev.product.trim().to_string()
        };

        out.push(DeviceBattery {
            id: format!("hyperx_{:04X}", dev.pid),
            name,
            category: DeviceCategory::Headset,
            percentage,
            charging,
            online,
            connection: "2.4G 无线".to_string(),
            last_seen_online_ts: None,
        });
    }

    out
}
