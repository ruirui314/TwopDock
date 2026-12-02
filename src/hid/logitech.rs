use crate::config::{DeviceBattery, DeviceCategory};
use crate::hid::{open_hid, read_overlapped, write_overlapped, HidDeviceInfo};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::CloseHandle;

const LOGITECH_VID: u16 = 0x046D;

enum HidppResult {
    Reply(Vec<u8>),
    Error,
    Timeout,
}

enum FeatureLookup {
    Found(u8),
    Unsupported,
    NoResponse,
}

fn is_wired_pid(pid: u16) -> bool {
    matches!(pid, 0xC09B | 0xC094 | 0xC088 | 0xC093 | 0xC09E)
}

fn hidpp_query(
    handle: windows::Win32::Foundation::HANDLE,
    out_len: usize,
    in_len: usize,
    dev_idx: u8,
    feat_idx: u8,
    func_sw: u8,
    p0: u8,
    p1: u8,
) -> HidppResult {
    let mut pkt = vec![0u8; out_len];
    let report_id = if out_len >= 20 { 0x11u8 } else { 0x10u8 };
    pkt[0] = report_id;
    pkt[1] = dev_idx;
    pkt[2] = feat_idx;
    pkt[3] = func_sw;
    if out_len > 4 {
        pkt[4] = p0;
    }
    if out_len > 5 {
        pkt[5] = p1;
    }

    let mut rbuf = vec![0u8; in_len.max(20)];
    // 发送一次请求后在窗口期内持续排空异步/G HUB 干扰报文，避免重复发包导致应答错位；
    // 若整轮超时未见目标应答，则再重试一次以兼容刚唤醒的无线鼠标
    for _send_attempt in 0..2 {
        if !write_overlapped(handle, &pkt, 150) {
            return HidppResult::Timeout;
        }
        let deadline = Instant::now() + Duration::from_millis(250);
        for _drain in 0..8 {
            let remaining = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u32;
            if remaining == 0 {
                break;
            }
            let Some(n) = read_overlapped(handle, &mut rbuf, remaining.max(20)) else {
                break;
            };
            if n >= 7 && (rbuf[0] == 0x10 || rbuf[0] == 0x11) && rbuf[1] == dev_idx {
                if rbuf[2] == feat_idx && rbuf[3] == func_sw {
                    return HidppResult::Reply(rbuf);
                }
                // HID++ 2.0 错误包 (0xFF) 与 HID++ 1.0 错误包 (0x8F)
                if (rbuf[2] == 0xFF || rbuf[2] == 0x8F)
                    && rbuf[3] == feat_idx
                    && rbuf[4] == func_sw
                {
                    return HidppResult::Error;
                }
            }
        }
    }
    HidppResult::Timeout
}

fn get_feature_index(
    handle: windows::Win32::Foundation::HANDLE,
    out_len: usize,
    in_len: usize,
    dev_idx: u8,
    feature_id: u16,
) -> FeatureLookup {
    let hi = (feature_id >> 8) as u8;
    let lo = (feature_id & 0xFF) as u8;
    match hidpp_query(handle, out_len, in_len, dev_idx, 0x00, 0x0A, hi, lo) {
        HidppResult::Reply(resp) => {
            let idx = resp[4];
            if idx != 0 {
                FeatureLookup::Found(idx)
            } else {
                FeatureLookup::Unsupported
            }
        }
        HidppResult::Error | HidppResult::Timeout => FeatureLookup::NoResponse,
    }
}

fn query_device_name(
    handle: windows::Win32::Foundation::HANDLE,
    out_len: usize,
    in_len: usize,
    dev_idx: u8,
) -> Option<String> {
    let FeatureLookup::Found(name_feat) = get_feature_index(handle, out_len, in_len, dev_idx, 0x0005)
    else {
        return None;
    };
    let HidppResult::Reply(len_resp) =
        hidpp_query(handle, out_len, in_len, dev_idx, name_feat, 0x0A, 0, 0)
    else {
        return None;
    };
    let total_len = len_resp[4] as usize;
    if total_len == 0 || total_len > 64 {
        return None;
    }
    let mut name_bytes = Vec::with_capacity(total_len);
    let mut offset = 0usize;
    while offset < total_len {
        let HidppResult::Reply(chunk) = hidpp_query(
            handle,
            out_len,
            in_len,
            dev_idx,
            name_feat,
            0x1A,
            offset as u8,
            0,
        ) else {
            return None;
        };
        let avail = chunk.len().saturating_sub(4).min(total_len - offset);
        name_bytes.extend_from_slice(&chunk[4..4 + avail]);
        offset += avail;
        if avail == 0 {
            break;
        }
    }
    let s = String::from_utf8_lossy(&name_bytes).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn fallback_logitech_name(pid: u16, product: &str) -> String {
    match pid {
        0xC09B => "Logitech GPW3".to_string(),
        0xC094 => "Logitech GPW2".to_string(),
        0xC088 => "Logitech GPW".to_string(),
        _ => {
            let p = product.trim();
            if p.is_empty() || p.contains("Receiver") {
                "Logitech G Mouse".to_string()
            } else {
                p.to_string()
            }
        }
    }
}

pub fn probe_logitech(hids: &[HidDeviceInfo]) -> Vec<DeviceBattery> {
    let mut online_out = Vec::new();
    let mut standby_out = Vec::new();
    let mut seen_pids = HashSet::new();

    // 优先有线设备与 Long Report (output_len >= 20, UsagePage = 0xFF00)
    let mut candidates: Vec<&HidDeviceInfo> = hids
        .iter()
        .filter(|d| d.vid == LOGITECH_VID && d.usage_page == 0xFF00 && d.output_len >= 7 && d.input_len >= 7)
        .collect();
    candidates.sort_by_key(|d| std::cmp::Reverse((is_wired_pid(d.pid), d.output_len)));

    for dev in candidates {
        if !seen_pids.insert(dev.pid) {
            continue;
        }
        let Some(handle) = open_hid(&dev.path, true, true) else {
            continue;
        };

        let out_len = dev.output_len as usize;
        let in_len = dev.input_len as usize;
        let is_wired = is_wired_pid(dev.pid);

        let mut found = false;
        // 有线直连仅探测 0xFF / 0x01；无线接收器仅探测设备槽位 0x01 / 0x02
        let dev_indices: &[u8] = if is_wired { &[0xFF, 0x01] } else { &[0x01, 0x02] };
        for &dev_idx in dev_indices {
            // 优先查 0x1004 (Unified Battery, GPW3 / GPW2 / 现代罗技设备)
            match get_feature_index(handle, out_len, in_len, dev_idx, 0x1004) {
                FeatureLookup::Found(batt_feat) => {
                    if let HidppResult::Reply(resp) =
                        hidpp_query(handle, out_len, in_len, dev_idx, batt_feat, 0x1A, 0, 0)
                    {
                        let pct = resp[4].min(100);
                        let chg_status = resp[6];
                        let charging = chg_status == 1 || chg_status == 2 || is_wired;
                        let name = query_device_name(handle, out_len, in_len, dev_idx)
                            .unwrap_or_else(|| fallback_logitech_name(dev.pid, &dev.product));

                        online_out.push(DeviceBattery {
                            id: format!("logi_{}", name.trim().to_lowercase()),
                            name,
                            category: DeviceCategory::Mouse,
                            percentage: Some(pct),
                            charging,
                            online: true,
                            connection: if is_wired { "USB 有线" } else { "2.4G 无线" }.to_string(),
                            last_seen_online_ts: None,
                        });
                        found = true;
                        break;
                    }
                }
                FeatureLookup::NoResponse => continue,
                FeatureLookup::Unsupported => {}
            }

            // 回退查 0x1000 (旧款 Battery Level Status)
            if let FeatureLookup::Found(batt_feat) =
                get_feature_index(handle, out_len, in_len, dev_idx, 0x1000)
            {
                if let HidppResult::Reply(resp) =
                    hidpp_query(handle, out_len, in_len, dev_idx, batt_feat, 0x0A, 0, 0)
                {
                    let pct = resp[4].min(100);
                    let charging = resp[6] == 1 || is_wired;
                    let name = query_device_name(handle, out_len, in_len, dev_idx)
                        .unwrap_or_else(|| fallback_logitech_name(dev.pid, &dev.product));

                    online_out.push(DeviceBattery {
                        id: format!("logi_{}", name.trim().to_lowercase()),
                        name,
                        category: DeviceCategory::Mouse,
                        percentage: Some(pct),
                        charging,
                        online: true,
                        connection: if is_wired { "USB 有线" } else { "2.4G 无线" }.to_string(),
                        last_seen_online_ts: None,
                    });
                    found = true;
                    break;
                }
            }
        }

        // 若是罗技接收器在线但鼠标休眠未应答，记录接收器待机，后续仅在无在线罗技鼠标时保留
        if !found && (dev.product.contains("Receiver") || dev.product.contains("PRO") || dev.pid == 0xC547) {
            standby_out.push(DeviceBattery {
                id: format!("logi_{:04X}_standby", dev.pid),
                name: fallback_logitech_name(dev.pid, &dev.product),
                category: DeviceCategory::Mouse,
                percentage: None,
                charging: false,
                online: false,
                connection: if is_wired { "USB 有线" } else { "2.4G 无线" }.to_string(),
                last_seen_online_ts: None,
            });
        }

        unsafe {
            let _ = CloseHandle(handle);
        }
    }

    if !online_out.iter().any(|d| d.category == DeviceCategory::Mouse) {
        online_out.extend(standby_out);
    }

    online_out
}
