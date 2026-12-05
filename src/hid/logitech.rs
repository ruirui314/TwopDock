use crate::config::{DeviceBattery, DeviceCategory};
use crate::hid::{open_hid, read_overlapped, write_overlapped, ClaimedHids, HidDeviceInfo};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE};

const LOGITECH_VID: u16 = 0x046D;
const RECEIVERS: &[u16] = &[
    0xC52B, 0xC532, 0xC548, 0xC539, 0xC53A, 0xC53D, 0xC53F, 0xC541, 0xC545, 0xC547, 0xC54D,
];
const DIRECT_USB: &[u16] = &[0xC09B, 0xC094, 0xC088, 0xC093, 0xC09E, 0xC35B];
const RECEIVER_SLOTS: &[u8] = &[1, 2, 3, 4, 5, 6];

enum FeatureLookup {
    Found(u8),
    Unsupported,
    NoResponse,
}

struct HidppChannel {
    handle: HANDLE,
    report_len: usize,
    attempts: usize,
}

impl HidppChannel {
    fn query(&self, slot: u8, feature: u8, function: u8, params: [u8; 2]) -> Option<Vec<u8>> {
        let report_id = if self.report_len == 20 { 0x11 } else { 0x10 };
        let mut request = vec![0; self.report_len];
        request[..6].copy_from_slice(&[report_id, slot, feature, function, params[0], params[1]]);
        let mut reply = [0; 20];
        for _ in 0..self.attempts {
            if !write_overlapped(self.handle, &request, 150) {
                return None;
            }
            let deadline = Instant::now() + Duration::from_millis(250);
            // Drain unsolicited events without resending or extending the deadline.
            loop {
                let remaining = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis();
                if remaining == 0 {
                    break;
                }
                let Some(len) =
                    read_overlapped(self.handle, &mut reply[..self.report_len], remaining as u32)
                else {
                    break;
                };
                if len != self.report_len || reply[0] != report_id || reply[1] != slot {
                    continue;
                }
                if reply[2] == feature && reply[3] == function {
                    return Some(reply[..len].to_vec());
                }
                if matches!(reply[2], 0xFF | 0x8F) && reply[3] == feature && reply[4] == function {
                    return None;
                }
            }
        }
        None
    }

    fn feature(&self, slot: u8, feature: u16) -> FeatureLookup {
        match self.query(slot, 0, 0x0A, feature.to_be_bytes()) {
            Some(reply) if reply[4] != 0 => FeatureLookup::Found(reply[4]),
            Some(_) => FeatureLookup::Unsupported,
            None => FeatureLookup::NoResponse,
        }
    }

    fn device_info(&self, slot: u8) -> (Option<String>, Option<DeviceCategory>) {
        let FeatureLookup::Found(feature) = self.feature(slot, 0x0005) else {
            return (None, None);
        };
        let category = self
            .query(slot, feature, 0x2A, [0, 0])
            .and_then(|reply| device_category(reply[4]));
        let name = (|| {
            let length = self.query(slot, feature, 0x0A, [0, 0])?[4] as usize;
            if !(1..=64).contains(&length) {
                return None;
            }
            let mut bytes = Vec::with_capacity(length);
            while bytes.len() < length {
                let chunk = self.query(slot, feature, 0x1A, [bytes.len() as u8, 0])?;
                let count = (chunk.len() - 4).min(length - bytes.len());
                bytes.extend_from_slice(&chunk[4..4 + count]);
            }
            let name = String::from_utf8_lossy(&bytes).trim().to_string();
            (!name.is_empty()).then_some(name)
        })();
        (name, category)
    }

    fn battery(&self, slot: u8) -> Option<(u8, bool)> {
        match self.feature(slot, 0x1004) {
            FeatureLookup::Found(feature) => {
                if let Some(reply) = self.query(slot, feature, 0x1A, [0, 0]) {
                    if reply[4] <= 100 {
                        return Some((reply[4], matches!(reply[6], 1 | 2)));
                    }
                    // A device may report a discrete level instead of a percentage.
                    let pct = match reply[5] & 0x0F {
                        1 => Some(5),
                        2 => Some(20),
                        4 => Some(60),
                        8 => Some(100),
                        _ => None,
                    };
                    if let Some(pct) = pct {
                        return Some((pct, matches!(reply[6], 1 | 2)));
                    }
                }
            }
            FeatureLookup::NoResponse => return None,
            FeatureLookup::Unsupported => {}
        }
        if let FeatureLookup::Found(feature) = self.feature(slot, 0x1000) {
            if let Some(reply) = self.query(slot, feature, 0x0A, [0, 0]) {
                if reply[4] <= 100 {
                    return Some((reply[4], matches!(reply[6], 1 | 2)));
                }
            }
        }
        if let FeatureLookup::Found(feature) = self.feature(slot, 0x1001) {
            let reply = self.query(slot, feature, 0x0A, [0, 0])?;
            let mv = u16::from_be_bytes([reply[4], reply[5]]);
            let charging = reply[6] & 0x87 == 0x80;
            return (mv != 0).then(|| (voltage_percentage(mv), charging));
        }
        None
    }
}

impl Drop for HidppChannel {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

fn device_category(code: u8) -> Option<DeviceCategory> {
    match code {
        0x00 | 0x02 => Some(DeviceCategory::Keyboard),
        0x03..=0x05 => Some(DeviceCategory::Mouse),
        _ => None,
    }
}

fn category_from_name(name: &str) -> Option<DeviceCategory> {
    let name = name.to_lowercase();
    [
        (
            DeviceCategory::Keyboard,
            &[
                "keyboard",
                "键盘",
                "mx keys",
                "g915",
                "g913",
                "g515",
                "g613",
                "pro x tkl",
            ][..],
        ),
        (
            DeviceCategory::Mouse,
            &[
                "mouse",
                "鼠标",
                "mx master",
                "superlight",
                "gpw",
                "g502",
                "g305",
                "g304",
            ][..],
        ),
        (
            DeviceCategory::Headset,
            &["headset", "headphone", "耳机", "g535", "g733", "g435"][..],
        ),
        (
            DeviceCategory::Gamepad,
            &["gamepad", "controller", "手柄", "f710", "f510"][..],
        ),
    ]
    .into_iter()
    .find_map(|(category, keywords)| {
        keywords
            .iter()
            .any(|keyword| name.contains(keyword))
            .then_some(category)
    })
}

fn voltage_percentage(mv: u16) -> u8 {
    const CURVE: &[(u16, u8)] = &[
        (3400, 0),
        (3500, 5),
        (3600, 12),
        (3650, 20),
        (3700, 33),
        (3750, 45),
        (3800, 55),
        (3900, 72),
        (4000, 85),
        (4100, 95),
        (4150, 100),
    ];
    let mv = mv.clamp(3400, 4150);
    for pair in CURVE.windows(2) {
        let [(lo, low), (hi, high)] = [pair[0], pair[1]];
        if mv <= hi {
            let span = hi - lo;
            return low + (((mv - lo) * u16::from(high - low) + span / 2) / span) as u8;
        }
    }
    100
}

fn fallback_name(pid: u16, product: &str) -> String {
    match pid {
        0xC09B => "Logitech GPW3".into(),
        0xC094 => "Logitech GPW2".into(),
        0xC088 => "Logitech GPW".into(),
        _ => product.trim().to_string(),
    }
}

fn supported_interface(dev: &HidDeviceInfo) -> bool {
    dev.vid == LOGITECH_VID
        && (DIRECT_USB.contains(&dev.pid) || RECEIVERS.contains(&dev.pid))
        && matches!(
            (dev.usage_page, dev.usage, dev.input_len, dev.output_len),
            (0xFF00, 1, 7, 7) | (0xFF00, 2, 20, 20)
        )
}

pub fn probe_logitech(
    hids: &[HidDeviceInfo],
    previous: &[DeviceBattery],
    claimed: &mut ClaimedHids,
) -> Vec<DeviceBattery> {
    let mut out = Vec::new();
    let mut seen_slots = HashSet::new();
    let mut seen_paths = HashSet::new();
    let mut candidates: Vec<_> = hids.iter().filter(|dev| supported_interface(dev)).collect();
    candidates.sort_by_key(|dev| std::cmp::Reverse(dev.output_len));
    for dev in candidates {
        if !seen_paths.insert(&dev.path) {
            continue;
        }
        let wired = DIRECT_USB.contains(&dev.pid);
        let physical = if dev.container_id.is_some() {
            dev.physical_id()
        } else {
            format!("{:04X}", dev.pid)
        };
        let group = (dev.pid, physical);
        let slots: &[u8] = if wired { &[0xFF, 1] } else { RECEIVER_SLOTS };
        if slots
            .iter()
            .all(|&slot| seen_slots.contains(&(group.clone(), slot)))
        {
            continue;
        }
        let Some(handle) = open_hid(&dev.path, true, true) else {
            continue;
        };
        let channel = HidppChannel {
            handle,
            report_len: dev.output_len as usize,
            attempts: if wired { 2 } else { 1 },
        };
        for &slot in slots {
            if seen_slots.contains(&(group.clone(), slot)) {
                continue;
            }
            let Some((pct, charging)) = channel.battery(slot) else {
                continue;
            };
            claimed.insert(dev.vid_pid());
            let (name, category) = channel.device_info(slot);
            let name = name.unwrap_or_else(|| {
                if wired {
                    let fallback = fallback_name(dev.pid, &dev.product);
                    if fallback.is_empty() {
                        "Logitech G Mouse".into()
                    } else {
                        fallback
                    }
                } else {
                    format!("Logitech 设备 · 槽位 {slot}")
                }
            });
            let category = category
                .or_else(|| category_from_name(&name))
                .unwrap_or(DeviceCategory::Mouse);
            let id = if wired {
                format!("logi_{}", name.to_lowercase())
            } else {
                format!("logi_rx_{:04X}_{}_{slot}", group.0, group.1)
            };
            out.push(DeviceBattery {
                id,
                name,
                category,
                percentage: Some(pct),
                charging,
                online: true,
                connection: if wired { "USB 有线" } else { "2.4G 无线" }.into(),
                last_seen_online_ts: None,
            });
            seen_slots.insert((group.clone(), slot));
            if wired {
                seen_slots.extend(slots.iter().map(|&slot| (group.clone(), slot)));
                break;
            }
        }
    }

    // Keep a sleeping device tied to its own receiver and slot, regardless of category.
    for dev in hids
        .iter()
        .filter(|dev| supported_interface(dev) && RECEIVERS.contains(&dev.pid))
    {
        let physical = if dev.container_id.is_some() {
            dev.physical_id()
        } else {
            format!("{:04X}", dev.pid)
        };
        let prefix = format!("logi_rx_{:04X}_{physical}_", dev.pid);
        for old in previous.iter().filter(|old| old.id.starts_with(&prefix)) {
            if !out.iter().any(|current| current.id == old.id) {
                let mut offline = old.clone();
                offline.online = false;
                offline.charging = false;
                offline.connection = "2.4G 无线".into();
                out.push(offline);
            }
        }
        // Older versions only stored a model name for this Lightspeed receiver.
        if dev.pid == 0xC547
            && !out
                .iter()
                .any(|d| d.id.starts_with(&prefix) || d.id == "logi_C547_standby")
        {
            out.push(DeviceBattery {
                id: "logi_C547_standby".into(),
                name: "Logitech G Mouse".into(),
                category: DeviceCategory::Mouse,
                percentage: None,
                charging: false,
                online: false,
                connection: "2.4G 无线".into(),
                last_seen_online_ts: None,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voltage_curve_interpolates_and_clamps() {
        for (mv, pct) in [
            (3300, 0),
            (3500, 5),
            (3550, 9),
            (3800, 55),
            (4050, 90),
            (4150, 100),
            (4300, 100),
        ] {
            assert_eq!(voltage_percentage(mv), pct);
        }
    }

    #[test]
    fn resolves_documented_type_codes_and_falls_back_to_product_name() {
        assert_eq!(device_category(0x00), Some(DeviceCategory::Keyboard));
        assert_eq!(device_category(0x02), Some(DeviceCategory::Keyboard));
        assert_eq!(device_category(0x03), Some(DeviceCategory::Mouse));
        assert_eq!(device_category(0x06), None);
        assert_eq!(device_category(0xFF), None);
        assert_eq!(
            category_from_name("PRO X Headset"),
            Some(DeviceCategory::Headset)
        );
        assert_eq!(category_from_name("F710"), Some(DeviceCategory::Gamepad));
    }
}
