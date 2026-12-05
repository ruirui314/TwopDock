use crate::config::{DeviceBattery, DeviceCategory};
use std::collections::HashSet;
use windows::core::GUID;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDeviceInstanceIdW, SetupDiGetDevicePropertyW, DIGCF_ALLCLASSES, DIGCF_PRESENT,
    HDEVINFO, SP_DEVINFO_DATA,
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

// {8C7ED206-3F8A-4827-B3AB-AE9E1FAEFC6C}, pid = 2 -> DEVPKEY_Device_ContainerId
const DEVPKEY_DEVICE_CONTAINER_ID: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x8C7ED206_3F8A_4827_B3AB_AE9E1FAEFC6C),
    pid: 2,
};

// {2BD67D8B-8BEB-48D5-87E0-6CDA3428040A}, pid = 1 -> DEVPKEY_Bluetooth_DeviceAddress
const DEVPKEY_BLUETOOTH_DEVICE_ADDRESS: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x2BD67D8B_8BEB_48D5_87E0_6CDA3428040A),
    pid: 1,
};

const ZERO_CONTAINER_ID: [u8; 16] = [0u8; 16];
// Base Computer Container {00000000-0000-0000-FFFF-FFFFFFFFFFFF}，宿主总线/系统节点共享此容器
const BASE_CONTAINER_ID: [u8; 16] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
];

fn is_bt_device_instance(instance_id: &str) -> bool {
    let upper = instance_id.to_ascii_uppercase();
    upper.starts_with("BTHENUM\\")
        || upper.starts_with("BTHLE\\")
        || upper.starts_with("BTHLEDEVICE\\")
}

fn normalize_bt_addr(raw: &str) -> Option<String> {
    let norm: String = raw
        .trim()
        .chars()
        .filter(|&c| c != ':' && c != '-')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if norm.is_empty()
        || !norm.chars().all(|c| c.is_ascii_hexdigit())
        || !norm.chars().any(|c| c != '0')
    {
        return None;
    }
    Some(norm)
}

unsafe fn read_bool_prop(
    dev_info: HDEVINFO,
    dev_data: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
) -> Option<bool> {
    let mut prop_type = DEVPROPTYPE::default();
    let mut val: u8 = 0;
    let mut req = 0u32;
    if SetupDiGetDevicePropertyW(
        dev_info,
        dev_data,
        key,
        &mut prop_type,
        Some(std::slice::from_raw_parts_mut(&mut val as *mut u8, 1)),
        Some(&mut req),
        0,
    )
    .is_ok()
        && req >= 1
    {
        Some(val != 0)
    } else {
        None
    }
}

pub(super) unsafe fn read_container_id(dev_info: HDEVINFO, dev_data: &SP_DEVINFO_DATA) -> Option<[u8; 16]> {
    let mut prop_type = DEVPROPTYPE::default();
    let mut buf = [0u8; 16];
    let mut req = 0u32;
    if SetupDiGetDevicePropertyW(
        dev_info,
        dev_data,
        &DEVPKEY_DEVICE_CONTAINER_ID,
        &mut prop_type,
        Some(&mut buf),
        Some(&mut req),
        0,
    )
    .is_ok()
        && req == 16
        && buf != ZERO_CONTAINER_ID
        && buf != BASE_CONTAINER_ID
    {
        Some(buf)
    } else {
        None
    }
}

unsafe fn read_string_prop(
    dev_info: HDEVINFO,
    dev_data: &SP_DEVINFO_DATA,
    key: &DEVPROPKEY,
) -> Option<String> {
    let mut prop_type = DEVPROPTYPE::default();
    let mut buf = [0u16; 128];
    let mut req = 0u32;
    if SetupDiGetDevicePropertyW(
        dev_info,
        dev_data,
        key,
        &mut prop_type,
        Some(std::slice::from_raw_parts_mut(
            buf.as_mut_ptr() as *mut u8,
            buf.len() * 2,
        )),
        Some(&mut req),
        0,
    )
    .is_ok()
    {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    } else {
        None
    }
}

unsafe fn read_instance_id(dev_info: HDEVINFO, dev_data: &SP_DEVINFO_DATA) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut req = 0u32;
    if SetupDiGetDeviceInstanceIdW(dev_info, dev_data, Some(&mut buf), Some(&mut req)).is_ok() {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    } else {
        None
    }
}

#[derive(Default)]
struct BtConnectionIndex {
    connected_containers: HashSet<[u8; 16]>,
    known_containers: HashSet<[u8; 16]>,
    connected_addrs: HashSet<String>,
    known_addrs: HashSet<String>,
}

impl BtConnectionIndex {
    fn record(&mut self, container_id: Option<[u8; 16]>, bt_addr: Option<&str>, is_connected: bool) {
        if let Some(cid) = container_id {
            self.known_containers.insert(cid);
            if is_connected {
                self.connected_containers.insert(cid);
            }
        }
        if let Some(addr) = bt_addr {
            self.known_addrs.insert(addr.to_string());
            if is_connected {
                self.connected_addrs.insert(addr.to_string());
            }
        }
    }

    fn resolve_online(
        &self,
        self_connected: Option<bool>,
        container_id: Option<[u8; 16]>,
        bt_addr: Option<&str>,
    ) -> bool {
        if self_connected == Some(true) {
            return true;
        }
        if container_id.is_some_and(|cid| self.connected_containers.contains(&cid)) {
            return true;
        }
        if bt_addr.is_some_and(|addr| self.connected_addrs.contains(addr)) {
            return true;
        }
        if self_connected == Some(false) {
            return false;
        }
        if container_id.is_some_and(|cid| self.known_containers.contains(&cid))
            || bt_addr.is_some_and(|addr| self.known_addrs.contains(addr))
        {
            return false;
        }
        true
    }
}

struct RawPnpBattery {
    idx: u32,
    name: Option<String>,
    batt: u8,
    self_connected: Option<bool>,
    container_id: Option<[u8; 16]>,
    bt_addr: Option<String>,
}

pub(super) fn infer_category(name: &str) -> DeviceCategory {
    let lower = name.to_lowercase();
    if lower.contains("mouse") || lower.contains("鼠标") || lower.contains("viper") {
        DeviceCategory::Mouse
    } else if lower.contains("keyboard") || lower.contains("键盘") || lower.contains("keychron") {
        DeviceCategory::Keyboard
    } else if lower.contains("controller")
        || lower.contains("gamepad")
        || lower.contains("xbox")
        || lower.contains("dualsense")
        || lower.contains("dualshock")
        || lower.contains("游戏控制器")
        || lower.contains("手柄")
    {
        DeviceCategory::Gamepad
    } else {
        DeviceCategory::Headset
    }
}

pub struct PnpBattery {
    pub battery: DeviceBattery,
    pub container_id: Option<[u8; 16]>,
}

pub(super) fn merge_hid_reading(pnp: &mut [PnpBattery], hid: &super::HidDeviceInfo, battery: &DeviceBattery) -> bool {
    let mut matched = false;
    for entry in pnp {
        let same_container = hid.container_id.is_some() && hid.container_id == entry.container_id;
        let same_bt_name = (hid.is_bluetooth() || battery.connection == "蓝牙")
            && entry.battery.name.eq_ignore_ascii_case(&battery.name);
        if same_container || (same_bt_name && (hid.container_id.is_none() || entry.container_id.is_none())) {
            entry.battery.category = battery.category;
            entry.battery.percentage = battery.percentage;
            entry.battery.online = true;
            entry.battery.charging = battery.charging;
            matched = true;
        }
    }
    matched
}

pub fn probe_pnp_batteries() -> Vec<PnpBattery> {
    let mut bt_conn = BtConnectionIndex::default();
    let mut raw_batteries = Vec::new();

    unsafe {
        let Ok(dev_info) = SetupDiGetClassDevsW(None, None, None, DIGCF_PRESENT | DIGCF_ALLCLASSES)
        else {
            return Vec::new();
        };

        let mut idx = 0u32;
        let mut dev_data = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ..Default::default()
        };

        while SetupDiEnumDeviceInfo(dev_info, idx, &mut dev_data).is_ok() {
            idx += 1;
            let is_bt = read_instance_id(dev_info, &dev_data)
                .is_some_and(|id| is_bt_device_instance(&id));

            let mut self_connected = None;
            let mut container_id = None;
            let mut bt_addr = None;
            let mut bt_meta_loaded = false;

            // 部分蓝牙音频设备的电量挂在 Hands-Free AG 等子服务节点上，该子节点本身的 IsConnected 常为 FALSE，
            // 实际连接状态保存在同容器（ContainerId）或同蓝牙地址的 BTHENUM\DEV_* / BTHLE\DEV_* 主节点上。
            if is_bt {
                self_connected = read_bool_prop(dev_info, &dev_data, &DEVPKEY_DEVICE_IS_CONNECTED);
                container_id = read_container_id(dev_info, &dev_data);
                bt_addr = read_string_prop(dev_info, &dev_data, &DEVPKEY_BLUETOOTH_DEVICE_ADDRESS)
                    .and_then(|s| normalize_bt_addr(&s));
                bt_meta_loaded = true;
                if let Some(conn) = self_connected {
                    bt_conn.record(container_id, bt_addr.as_deref(), conn);
                }
            }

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
                if !bt_meta_loaded {
                    self_connected =
                        read_bool_prop(dev_info, &dev_data, &DEVPKEY_DEVICE_IS_CONNECTED);
                    container_id = read_container_id(dev_info, &dev_data);
                    bt_addr =
                        read_string_prop(dev_info, &dev_data, &DEVPKEY_BLUETOOTH_DEVICE_ADDRESS)
                            .and_then(|s| normalize_bt_addr(&s));
                }
                let name = read_string_prop(dev_info, &dev_data, &DEVPKEY_Device_FriendlyName);
                raw_batteries.push(RawPnpBattery {
                    idx,
                    name,
                    batt,
                    self_connected,
                    container_id,
                    bt_addr,
                });
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(dev_info);
    }

    let mut out = Vec::with_capacity(raw_batteries.len());
    for entry in raw_batteries {
        let online = bt_conn.resolve_online(
            entry.self_connected,
            entry.container_id,
            entry.bt_addr.as_deref(),
        );
        let name = entry
            .name
            .unwrap_or_else(|| format!("蓝牙设备 #{}", entry.idx));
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
            let battery = DeviceBattery {
                id: format!("bt_{clean_name}"),
                name: clean_name,
                category: cat,
                percentage: Some(entry.batt),
                charging: false,
                online,
                connection: "蓝牙".to_string(),
                last_seen_online_ts: None,
            };
            out.push(PnpBattery { battery, container_id: entry.container_id });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hid_reading_matches_bluetooth_container_and_keeps_pnp_identity() {
        let mut pnp = [PnpBattery {
            container_id: Some([1; 16]),
            battery: DeviceBattery {
                id: "bt_wireless controller".into(),
                name: "Wireless Controller".into(),
                category: DeviceCategory::Gamepad,
                percentage: Some(50),
                charging: false,
                online: true,
                connection: "蓝牙".into(),
                last_seen_online_ts: None,
            },
        }];
        let hid = super::super::HidDeviceInfo {
            path: "HID".into(),
            vid: 0x054C,
            pid: 0x0CE6,
            usage_page: 1,
            usage: 5,
            input_len: 78,
            output_len: 78,
            feature_len: 41,
            product: "DualSense".into(),
            container_id: Some([1; 16]),
        };
        let mut reading = pnp[0].battery.clone();
        reading.id = "sony_0ce6".into();
        reading.name = "DualSense".into();
        reading.percentage = Some(65);
        reading.charging = true;
        assert!(merge_hid_reading(&mut pnp, &hid, &reading));
        assert_eq!(pnp[0].battery.id, "bt_wireless controller");
        assert_eq!(pnp[0].battery.percentage, Some(65));
        assert!(pnp[0].battery.charging);
    }

    #[test]
    fn hfp_service_false_but_same_container_bt_dev_connected_is_online() {
        let mut idx = BtConnectionIndex::default();
        let cid = [0x11u8; 16];
        idx.record(Some(cid), Some("20a366139923"), false);
        idx.record(Some(cid), Some("20a366139923"), true);

        assert!(idx.resolve_online(Some(false), Some(cid), Some("20a366139923")));
    }

    #[test]
    fn dual_mode_bt_addr_match_marks_online_when_container_missing() {
        let mut idx = BtConnectionIndex::default();
        let cid_a = [0x22u8; 16];
        idx.record(Some(cid_a), Some("aabbccddeeff"), true);

        assert!(idx.resolve_online(Some(false), None, Some("aabbccddeeff")));
    }

    #[test]
    fn all_bt_nodes_disconnected_marks_offline() {
        let mut idx = BtConnectionIndex::default();
        let cid = [0x33u8; 16];
        idx.record(Some(cid), Some("112233445566"), false);

        assert!(!idx.resolve_online(Some(false), Some(cid), Some("112233445566")));
    }

    #[test]
    fn missing_self_conn_with_disconnected_container_marks_offline() {
        let mut idx = BtConnectionIndex::default();
        let cid = [0x44u8; 16];
        idx.record(Some(cid), None, false);

        assert!(!idx.resolve_online(None, Some(cid), None));
    }

    #[test]
    fn non_bt_device_without_conn_info_defaults_online() {
        let idx = BtConnectionIndex::default();
        assert!(idx.resolve_online(None, None, None));
    }

    #[test]
    fn normalize_bt_addr_handles_formats_and_rejects_zero() {
        assert_eq!(
            normalize_bt_addr("20:A3:66:13:99:23").as_deref(),
            Some("20a366139923")
        );
        assert_eq!(
            normalize_bt_addr(" 20-a3-66-13-99-23 ").as_deref(),
            Some("20a366139923")
        );
        assert_eq!(normalize_bt_addr("000000000000"), None);
        assert_eq!(normalize_bt_addr(""), None);
        assert_eq!(normalize_bt_addr("not-hex"), None);
    }

    #[test]
    fn is_bt_device_instance_filters_host_bus_and_mmdevapi() {
        assert!(is_bt_device_instance(
            r"BTHENUM\DEV_20A366139923\7&256AC8D1&0&BLUETOOTHDEVICE_20A366139923"
        ));
        assert!(is_bt_device_instance(
            r"bthle\DEV_20A366139923\7&21974953&0&20A366139923"
        ));
        assert!(is_bt_device_instance(
            r"BTHLEDEVICE\{00001800-0000-1000-8000-00805F9B34FB}\8&A00D60D&0&1005"
        ));
        assert!(!is_bt_device_instance(r"BTH\MS_RFCOMM\6&F8152E4&0&0"));
        assert!(!is_bt_device_instance(
            r"SWD\MMDEVAPI\{0.0.0.00000000}.{69B0C7C0-ED85-48FB-891C-5296DA656D0B}"
        ));
    }

    #[test]
    fn live_probe_pnp_batteries_smoke() {
        let devs = probe_pnp_batteries();
        for d in &devs {
            eprintln!(
                "PnP device: name={} pct={:?} online={}",
                d.battery.name, d.battery.percentage, d.battery.online
            );
        }
    }
}
