use crate::config::{DeviceBattery, DeviceCategory};
use windows::core::GUID;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDevicePropertyW, DIGCF_ALLCLASSES, DIGCF_PRESENT, SP_DEVINFO_DATA,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_FriendlyName, DEVPROPTYPE, DEVPROPKEY,
};

// {104EA319-6EE2-4701-BD47-8DDBF425BBE5}, pid = 2 -> Windows PnP Battery Percentage (Bluetooth LE/Classic)
const DEVPKEY_BLUETOOTH_BATTERY: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104EA319_6EE2_4701_BD47_8DDBF425BBE5),
    pid: 2,
};

// {83DA6326-97A6-4088-9453-A1923F573B29}, pid = 15 -> DEVPKEY_Device_IsConnected
const DEVPKEY_DEVICE_IS_CONNECTED: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x83DA6326_97A6_4088_9453_A1923F573B29),
    pid: 15,
};

fn infer_category(name: &str) -> DeviceCategory {
    let lower = name.to_lowercase();
    if lower.contains("mouse") || lower.contains("鼠标") || lower.contains("viper") {
        DeviceCategory::Mouse
    } else if lower.contains("keyboard") || lower.contains("键盘") || lower.contains("keychron") {
        DeviceCategory::Keyboard
    } else if lower.contains("controller")
        || lower.contains("gamepad")
        || lower.contains("xbox")
        || lower.contains("手柄")
    {
        DeviceCategory::Gamepad
    } else {
        DeviceCategory::Headset
    }
}

pub fn probe_pnp_batteries() -> Vec<DeviceBattery> {
    let mut out = Vec::new();
    unsafe {
        let Ok(dev_info) = SetupDiGetClassDevsW(None, None, None, DIGCF_PRESENT | DIGCF_ALLCLASSES)
        else {
            return out;
        };

        let mut idx = 0u32;
        let mut dev_data = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };

        while SetupDiEnumDeviceInfo(dev_info, idx, &mut dev_data).is_ok() {
            idx += 1;
            let mut prop_type = DEVPROPTYPE::default();
            let mut batt: u8 = 0;
            let mut req = 0u32;

            if SetupDiGetDevicePropertyW(
                dev_info,
                &dev_data,
                &DEVPKEY_BLUETOOTH_BATTERY,
                &mut prop_type,
                Some(std::slice::from_raw_parts_mut(&mut batt as *mut u8, 1)),
                Some(&mut req),
                0,
            )
            .is_ok()
                && batt <= 100
            {
                // 已配对但未连接的蓝牙设备仍会保留在 PnP 树并缓存上次电量，通过 IsConnected 区分在线/离线
                let mut is_conn: u8 = 0;
                let mut conn_req = 0u32;
                let conn_ok = SetupDiGetDevicePropertyW(
                    dev_info,
                    &dev_data,
                    &DEVPKEY_DEVICE_IS_CONNECTED,
                    &mut prop_type,
                    Some(std::slice::from_raw_parts_mut(&mut is_conn as *mut u8, 1)),
                    Some(&mut conn_req),
                    0,
                )
                .is_ok();
                let online = !(conn_ok && is_conn == 0);

                let mut name_buf = [0u16; 128];
                let mut name_req = 0u32;
                let name = if SetupDiGetDevicePropertyW(
                    dev_info,
                    &dev_data,
                    &DEVPKEY_Device_FriendlyName,
                    &mut prop_type,
                    Some(std::slice::from_raw_parts_mut(
                        name_buf.as_mut_ptr() as *mut u8,
                        name_buf.len() * 2,
                    )),
                    Some(&mut name_req),
                    0,
                )
                .is_ok()
                {
                    let end = name_buf
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(name_buf.len());
                    String::from_utf16_lossy(&name_buf[..end])
                } else {
                    format!("蓝牙设备 #{idx}")
                };

                if !name.trim().is_empty() {
                    let clean_name = name
                        .trim()
                        .replace(" Hands-Free AG Audio", "")
                        .replace(" Hands-Free AG", "")
                        .replace(" Hands-Free", "")
                        .replace(" Stereo", "")
                        .replace(" Avrcp Transport", "")
                        .trim()
                        .to_string();
                    let cat = infer_category(&clean_name);
                    out.push(DeviceBattery {
                        id: format!("bt_{clean_name}"),
                        name: clean_name,
                        category: cat,
                        percentage: Some(batt),
                        charging: false,
                        online,
                        connection: "蓝牙".to_string(),
                        last_seen_online_ts: None,
                    });
                }
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(dev_info);
    }
    out
}
