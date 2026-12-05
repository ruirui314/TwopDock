use crate::config::{AppConfig, DeviceBattery};
use std::collections::HashSet;

#[derive(Default)]
pub struct LowBatteryTracker {
    warned: HashSet<String>,
}

impl LowBatteryTracker {
    pub fn update<'a>(
        &mut self,
        devices: &'a [DeviceBattery],
        config: &AppConfig,
    ) -> Vec<(&'a DeviceBattery, u8)> {
        let threshold = config.battery_warning_threshold();
        let mut alerts = Vec::new();
        for device in devices.iter().filter(|device| device.online) {
            if device.charging || device.percentage.is_some_and(|pct| pct >= threshold + 5) {
                self.warned.remove(&device.id);
            } else if config.low_battery_notify {
                if let Some(pct) = device.percentage.filter(|&pct| pct <= threshold) {
                    if self.warned.insert(device.id.clone()) {
                        alerts.push((device, pct));
                    }
                }
            }
        }
        alerts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DeviceCategory;

    fn device(id: &str) -> DeviceBattery {
        DeviceBattery {
            id: id.to_string(),
            name: "Test Mouse".into(),
            category: DeviceCategory::Mouse,
            percentage: Some(20),
            charging: false,
            online: true,
            connection: "2.4G 无线".into(),
            last_seen_online_ts: None,
        }
    }

    #[test]
    fn warns_once_per_device_until_recovered_or_charged() {
        let config = AppConfig::default();
        let mut tracker = LowBatteryTracker::default();
        let mut devices = [device("one"), device("two")];
        assert_eq!(tracker.update(&devices, &config).len(), 2);
        for pct in [20, 24, 19] {
            devices[0].percentage = Some(pct);
            assert!(tracker.update(&devices, &config).is_empty());
        }
        devices[0].percentage = Some(25);
        devices[1].charging = true;
        devices[1].percentage = None;
        assert!(tracker.update(&devices, &config).is_empty());
        devices[0].percentage = Some(20);
        devices[1].charging = false;
        devices[1].percentage = Some(10);
        assert_eq!(tracker.update(&devices, &config).len(), 2);
    }

    #[test]
    fn skips_cached_and_disabled_devices() {
        let mut config = AppConfig::default();
        let mut tracker = LowBatteryTracker::default();
        let mut devices = [device("one")];
        devices[0].online = false;
        assert!(tracker.update(&devices, &config).is_empty());
        devices[0].online = true;
        config.low_battery_notify = false;
        assert!(tracker.update(&devices, &config).is_empty());
        config.low_battery_notify = true;
        assert_eq!(tracker.update(&devices, &config).len(), 1);
    }
}
