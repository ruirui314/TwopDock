use crate::config::{DeviceBattery, DeviceCategory};
use crate::hid::{open_hid, write_and_read_overlapped, HidDeviceInfo};
use std::collections::HashSet;
use windows::Win32::Foundation::CloseHandle;

const LOGITECH_VID: u16 = 0x046D;

fn hidpp_query(
    handle: windows::Win32::Foundation::HANDLE,
    out_len: usize,
    in_len: usize,
    dev_idx: u8,
    feat_idx: u8,
    func_sw: u8,
    p0: u8,
    p1: u8,
) -> Option<Vec<u8>> {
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
    // 最多读 3 次跳过无关鼠标移动/按键事件，拿到对应 (feat_idx, func_sw) 的回复
    for attempt in 0..3 {
        let res = if attempt == 0 {
            write_and_read_overlapped(handle, &pkt, &mut rbuf, 180)
        } else {
            // 仅等待下一次异步报告
            write_and_read_overlapped(handle, &pkt, &mut rbuf, 120)
        };
        if let Some(n) = res {
            if n >= 7 && (rbuf[0] == 0x10 || rbuf[0] == 0x11) {
                if rbuf[1] == dev_idx && rbuf[2] == feat_idx && (rbuf[3] & 0x0F) == (func_sw & 0x0F)
                {
                    return Some(rbuf);
                }
                // 如果是 HID++ 错误包 (0xFF)
                if rbuf[1] == dev_idx && rbuf[2] == 0xFF {
                    return None;
                }
            }
        }
    }
    None
}

fn get_feature_index(
    handle: windows::Win32::Foundation::HANDLE,
    out_len: usize,
    in_len: usize,
    dev_idx: u8,
    feature_id: u16,
) -> Option<u8> {
    let hi = (feature_id >> 8) as u8;
    let lo = (feature_id & 0xFF) as u8;
    let resp = hidpp_query(handle, out_len, in_len, dev_idx, 0x00, 0x0A, hi, lo)?;
    let idx = resp[4];
    if idx != 0 {
        Some(idx)
    } else {
        None
    }
}

fn query_device_name(
    handle: windows::Win32::Foundation::HANDLE,
    out_len: usize,
    in_len: usize,
    dev_idx: u8,
) -> Option<String> {
    let name_feat = get_feature_index(handle, out_len, in_len, dev_idx, 0x0005)?;
    let len_resp = hidpp_query(handle, out_len, in_len, dev_idx, name_feat, 0x0A, 0, 0)?;
    let total_len = len_resp[4] as usize;
    if total_len == 0 || total_len > 64 {
        return None;
    }
    let mut name_bytes = Vec::with_capacity(total_len);
    let mut offset = 0usize;
    while offset < total_len {
        let chunk = hidpp_query(
            handle,
            out_len,
            in_len,
            dev_idx,
            name_feat,
            0x1A,
            offset as u8,
            0,
        )?;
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
    let mut out = Vec::new();
    let mut seen_pids = HashSet::new();

    // 优先选 Long Report (output_len >= 20, UsagePage = 0xFF00)
    let mut candidates: Vec<&HidDeviceInfo> = hids
        .iter()
        .filter(|d| d.vid == LOGITECH_VID && d.usage_page == 0xFF00 && d.output_len >= 7 && d.input_len >= 7)
        .collect();
    candidates.sort_by_key(|d| std::cmp::Reverse(d.output_len));

    for dev in candidates {
        if !seen_pids.insert(dev.pid) {
            continue;
        }
        let Some(handle) = open_hid(&dev.path, true, true) else {
            continue;
        };

        let out_len = dev.output_len as usize;
        let in_len = dev.input_len as usize;
        let is_wired = matches!(dev.pid, 0xC09B | 0xC094 | 0xC088 | 0xC093 | 0xC09E);

        let mut found = false;
        // 0xFF 为有线直连常用 index，0x01 为 Lightspeed/Unifying 接收器首设备 index
        for dev_idx in [0xFFu8, 0x01u8, 0x02u8] {
            // 优先查 0x1004 (Unified Battery, GPW3 / GPW2 / 现代罗技设备)
            if let Some(batt_feat) = get_feature_index(handle, out_len, in_len, dev_idx, 0x1004) {
                if let Some(resp) = hidpp_query(handle, out_len, in_len, dev_idx, batt_feat, 0x1A, 0, 0) {
                    let pct = resp[4].min(100);
                    let chg_status = resp[6];
                    let charging = chg_status == 1 || chg_status == 2 || is_wired;
                    let name = query_device_name(handle, out_len, in_len, dev_idx)
                        .unwrap_or_else(|| fallback_logitech_name(dev.pid, &dev.product));

                    out.push(DeviceBattery {
                        id: format!("logi_{:04X}_{dev_idx}", dev.pid),
                        name,
                        category: DeviceCategory::Mouse,
                        percentage: Some(pct),
                        charging,
                        online: true,
                        connection: if is_wired { "USB 有线" } else { "2.4G 无线" }.to_string(),
                    });
                    found = true;
                    break;
                }
            }

            // 回退查 0x1000 (旧款 Battery Level Status)
            if let Some(batt_feat) = get_feature_index(handle, out_len, in_len, dev_idx, 0x1000) {
                if let Some(resp) = hidpp_query(handle, out_len, in_len, dev_idx, batt_feat, 0x0A, 0, 0) {
                    let pct = resp[4].min(100);
                    let charging = resp[6] == 1 || is_wired;
                    let name = query_device_name(handle, out_len, in_len, dev_idx)
                        .unwrap_or_else(|| fallback_logitech_name(dev.pid, &dev.product));

                    out.push(DeviceBattery {
                        id: format!("logi_{:04X}_{dev_idx}", dev.pid),
                        name,
                        category: DeviceCategory::Mouse,
                        percentage: Some(pct),
                        charging,
                        online: true,
                        connection: if is_wired { "USB 有线" } else { "2.4G 无线" }.to_string(),
                    });
                    found = true;
                    break;
                }
            }
        }

        // 若是罗技接收器在线但鼠标休眠未应答，也可记录接收器待机（避免完全没识别）
        if !found && (dev.product.contains("Receiver") || dev.product.contains("PRO") || dev.pid == 0xC547) {
            out.push(DeviceBattery {
                id: format!("logi_{:04X}_standby", dev.pid),
                name: fallback_logitech_name(dev.pid, &dev.product),
                category: DeviceCategory::Mouse,
                percentage: None,
                charging: false,
                online: false,
                connection: if is_wired { "USB 有线" } else { "2.4G 无线" }.to_string(),
            });
        }

        unsafe {
            let _ = CloseHandle(handle);
        }
    }

    out
}
