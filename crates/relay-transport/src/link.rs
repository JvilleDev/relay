//! One logical HID++ connection to an interface.
//!
//! Windows exposes each top-level collection as a separate device. On the
//! `ff00` receiver interface, usage 1 carries short (`0x10`) reports and usage 2
//! long (`0x11`) ones, so a short request may be answered on the other handle.
//! macOS and Linux deliver both on one handle.

use hidapi::{DeviceInfo, HidApi, HidDevice, HidResult};
use relay_logitech::hidpp::REPORT_LONG;

pub(crate) struct Link {
    short: HidDevice,
    long: Option<HidDevice>,
}

impl Link {
    pub fn open(api: &HidApi, info: &DeviceInfo) -> HidResult<Self> {
        let short = info.open_device(api)?;
        let long = if cfg!(windows) && info.usage_page() == 0xff00 && info.usage() == 1 {
            api.device_list()
                .find(|d| {
                    d.vendor_id() == info.vendor_id()
                        && d.product_id() == info.product_id()
                        && d.interface_number() == info.interface_number()
                        && d.usage_page() == 0xff00
                        && d.usage() == 2
                })
                .map(|d| d.open_device(api))
                .transpose()?
        } else {
            None
        };
        Ok(Self { short, long })
    }

    pub fn write(&self, data: &[u8]) -> HidResult<usize> {
        match &self.long {
            Some(long) if data.first() == Some(&REPORT_LONG) => long.write(data),
            _ => self.short.write(data),
        }
    }

    /// Like `HidDevice::read_timeout`: `Ok(0)` when nothing arrived in time.
    pub fn read_timeout(&self, buf: &mut [u8], timeout_ms: i32) -> HidResult<usize> {
        let Some(long) = &self.long else {
            return self.short.read_timeout(buf, timeout_ms);
        };
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms.max(0) as u64);
        loop {
            for (device, wait) in [(&self.short, 0), (long, 5)] {
                let size = device.read_timeout(buf, wait)?;
                if size > 0 {
                    return Ok(size);
                }
            }
            if std::time::Instant::now() >= deadline {
                return Ok(0);
            }
        }
    }
}
