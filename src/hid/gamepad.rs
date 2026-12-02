use crate::config::{DeviceBattery, DeviceCategory};
use crate::hid::{open_hid, write_and_read_overlapped, HidDeviceInfo};
use std::collections::HashSet;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::UI::Input::XboxController::{
    XInputGetBatteryInformation, BATTERY_DEVTYPE_GAMEPAD, BATTERY_LEVEL_EMPTY,
    BATTERY_LEVEL_FULL, BATTERY_LEVEL_LOW, BATTERY_LEVEL_MEDIUM, BATTERY_TYPE_DISCONNECTED,
    BATTERY_TYPE_WIRED, XINPUT_BATTERY_INFORMATION,
};

const BEITONG_VIDS: &[u16] = &[0x20DD, 0x20BC];

pub fn probe_gamepads(hids: &[HidDeviceInfo]) -> Vec<DeviceBattery> {
    let mut out = Vec::new();
    let mut beitong_found = false;

    // 1. 优先尝试北通 KP20D 私有 HID 电量协议 (0xFF/0xFF00, 64字节报文, [0x02, 0x15])
    let mut seen = HashSet::new();
    for dev in hids {
        if BEITONG_VIDS.contains(&dev.vid)
            && dev.pid == 0x5159
            && dev.input_len == 64
            && dev.output_len == 64
            && seen.insert(dev.pid)
        {
            beitong_found = true;
            let mut percentage = None;
            let mut charging = false;
            let mut online = false;

            if let Some(handle) = open_hid(&dev.path, true, true) {
                let mut pkt = [0u8; 64];
                pkt[0] = 0x02;
                pkt[1] = 0x15;
                let mut rbuf = [0u8; 64];
                if let Some(n) = write_and_read_overlapped(handle, &pkt, &mut rbuf, 200) {
                    if n >= 5 && rbuf[0] == 0x02 && rbuf[1] == 0x15 && rbuf[2] <= 100 {
                        percentage = Some(rbuf[2]);
                        charging = (rbuf[4] & 0x0F) == 1;
                        online = true;
                    }
                }
                unsafe {
                    let _ = CloseHandle(handle);
                }
            }

            let name = if dev.product.contains("KP20D") {
                "北通 KP20D".to_string()
            } else if dev.product.trim().is_empty() {
                "北通无线手柄".to_string()
            } else {
                dev.product.trim().to_string()
            };

            out.push(DeviceBattery {
                id: format!("beitong_{:04X}_{:04X}", dev.vid, dev.pid),
                name,
                category: DeviceCategory::Gamepad,
                percentage,
                charging,
                online,
                connection: if online { "2.4G 无线" } else { "2.4G 接收器待机" }.to_string(),
                last_seen_online_ts: None,
            });
        }
    }

    // 2. 标准 XInput 无线手柄电量 (Slot 0..3)
    if !beitong_found {
        for user_idx in 0..4u32 {
            let mut info = XINPUT_BATTERY_INFORMATION::default();
            let rc = unsafe {
                XInputGetBatteryInformation(user_idx, BATTERY_DEVTYPE_GAMEPAD, &mut info)
            };
            if rc == 0 && info.BatteryType != BATTERY_TYPE_DISCONNECTED {
                let (pct, charging) = if info.BatteryType == BATTERY_TYPE_WIRED {
                    (Some(100), true)
                } else {
                    let p = match info.BatteryLevel {
                        BATTERY_LEVEL_EMPTY => 10,
                        BATTERY_LEVEL_LOW => 30,
                        BATTERY_LEVEL_MEDIUM => 65,
                        BATTERY_LEVEL_FULL => 100,
                        _ => 50,
                    };
                    (Some(p), false)
                };

                out.push(DeviceBattery {
                    id: format!("xinput_{user_idx}"),
                    name: format!("Xbox/XInput 手柄 #{}", user_idx + 1),
                    category: DeviceCategory::Gamepad,
                    percentage: pct,
                    charging,
                    online: true,
                    connection: if charging { "有线" } else { "无线" }.to_string(),
                    last_seen_online_ts: None,
                });
            }
        }
    }

    out
}
