//! Read-only OS HID enumeration; no device is opened or commanded.
use relay_core::{Device, DeviceDiscovery, DiscoveryError, Support};
use sha2::{Digest, Sha256};

/// Enumerate HID devices on one thread that lives as long as the process.
///
/// On macOS hidapi binds its device manager to the run loop of the first thread
/// that uses it, and is not thread safe. Enumerating from short-lived worker
/// threads crashes (SIGTRAP) once that first thread has exited.
pub(crate) fn hid_api() -> Result<hidapi::HidApi, String> {
    use std::sync::{LazyLock, mpsc};
    type Reply = mpsc::Sender<Result<hidapi::HidApi, String>>;
    static HID_THREAD: LazyLock<mpsc::Sender<Reply>> = LazyLock::new(|| {
        let (requests, queue) = mpsc::channel::<Reply>();
        std::thread::spawn(move || {
            for reply in queue {
                let _ = reply.send(hidapi::HidApi::new().map_err(|e| e.to_string()));
            }
        });
        requests
    });
    let (reply, answer) = mpsc::channel();
    let gone = || "HID thread stopped".to_string();
    HID_THREAD.send(reply).map_err(|_| gone())?;
    answer.recv().map_err(|_| gone())?
}

pub struct HidDiscovery;

// On Windows HIDAPI pads writes to the collection's output report length and
// returns that padded length. Other backends normally return the input length.
fn complete_hid_write(written: usize, requested: usize) -> bool {
    written >= requested
}

impl DeviceDiscovery for HidDiscovery {
    fn devices(&self) -> Result<Vec<Device>, DiscoveryError> {
        let api = crate::hid_api().map_err(DiscoveryError::Transport)?;
        let mut devices: Vec<_> = api
            .device_list()
            .map(|d| {
                let mut hasher = Sha256::new();
                hasher.update(d.path().to_bytes());
                hasher.update(d.interface_number().to_le_bytes());
                hasher.update(d.usage_page().to_le_bytes());
                hasher.update(d.usage().to_le_bytes());
                let hash = hasher.finalize();
                let id = hash.iter().map(|b| format!("{b:02x}")).collect();
                Device {
                    id,
                    vendor_id: d.vendor_id(),
                    product_id: d.product_id(),
                    interface_number: d.interface_number(),
                    usage_page: d.usage_page(),
                    usage: d.usage(),
                    manufacturer: d.manufacturer_string().map(str::to_owned),
                    product: d.product_string().map(str::to_owned),
                    serial_number: d.serial_number().map(str::to_owned),
                    support: if d.vendor_id() == 0x046d
                        && d.product_id() == 0x0b1f
                        && d.usage_page() == 0xff43
                        && d.usage() == 0x0202
                    {
                        Support::ReadOnly
                    } else {
                        Support::Unsupported
                    },
                    capabilities: if d.vendor_id() == 0x046d
                        && d.product_id() == 0x0b1f
                        && d.usage_page() == 0xff43
                        && d.usage() == 0x0202
                    {
                        vec![relay_core::Capability::Battery]
                    } else {
                        vec![]
                    },
                }
            })
            .collect();
        devices.sort_by(|a, b| a.id.cmp(&b.id));
        devices.dedup_by(|a, b| a.id == b.id);
        Ok(devices)
    }
}

/// Tries per battery query, and how long each waits for its reply.
const G733_ATTEMPTS: usize = 3;
const G733_REPLY_WINDOW: std::time::Duration = std::time::Duration::from_millis(700);

/// Query the documented G733 battery interface, serialized across Relay processes.
pub fn g733_battery(id: &str) -> Result<relay_logitech::Battery, Box<dyn std::error::Error>> {
    use std::time::Instant;
    let _lock = acquire_device_lock()?;
    let api = crate::hid_api()?;
    let matched = api
        .device_list()
        .find(|d| {
            let mut hasher = Sha256::new();
            hasher.update(d.path().to_bytes());
            hasher.update(d.interface_number().to_le_bytes());
            hasher.update(d.usage_page().to_le_bytes());
            hasher.update(d.usage().to_le_bytes());
            let digest = hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            digest == id
                && d.vendor_id() == 0x046d
                && d.product_id() == 0x0b1f
                && d.usage_page() == 0xff43
                && d.usage() == 0x0202
        })
        .ok_or("interface not found or unsupported for the G733 battery query")?;
    let device = matched.open_device(&api)?;
    let mut response = [0u8; 64];
    // The headset now and then ignores a request (it is waking up, or busy
    // with audio). Asking again a moment later almost always works, so one
    // missed reply must not count as a failure.
    for _ in 0..G733_ATTEMPTS {
        // Drop anything stale so an old reply cannot answer this request.
        while device.read_timeout(&mut response, 0)? > 0 {}
        let written = device.write(&relay_logitech::G733_BATTERY_REQUEST)?;
        if !complete_hid_write(written, relay_logitech::G733_BATTERY_REQUEST.len()) {
            return Err("short HID write".into());
        }
        let deadline = Instant::now() + G733_REPLY_WINDOW;
        while Instant::now() < deadline {
            let size = device.read_timeout(&mut response, 100)?;
            if size == 0 {
                continue;
            }
            match relay_logitech::decode_g733_battery(&response[..size]) {
                Ok(battery) => return Ok(battery),
                Err(relay_logitech::ProtocolError::Offline) => {
                    return Err("headset is disconnected or unavailable".into());
                }
                Err(relay_logitech::ProtocolError::InvalidResponse) => continue,
            }
        }
    }
    Err("timed out waiting for a matching headset battery response".into())
}

/// Read the name stored in slot one of a c53f receiver; it does not prove the mouse is online.
pub fn receiver_paired_name(id: &str) -> Result<String, Box<dyn std::error::Error>> {
    use std::time::{Duration, Instant};
    let _lock = acquire_device_lock()?;
    let api = crate::hid_api()?;
    let info = api
        .device_list()
        .find(|d| {
            let mut hash = Sha256::new();
            hash.update(d.path().to_bytes());
            hash.update(d.interface_number().to_le_bytes());
            hash.update(d.usage_page().to_le_bytes());
            hash.update(d.usage().to_le_bytes());
            let device_id = hash
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            device_id == id
                && d.vendor_id() == 0x046d
                && d.product_id() == 0xc53f
                && d.usage_page() == 0xff00
                && d.usage() == 1
        })
        .ok_or("interface not found or unsupported for the receiver pairing query")?;
    let device = link::Link::open(&api, info)?;
    let n = device.write(&relay_logitech::RECEIVER_SLOT_ONE_NAME_REQUEST)?;
    if !complete_hid_write(n, relay_logitech::RECEIVER_SLOT_ONE_NAME_REQUEST.len()) {
        return Err("short HID write".into());
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut response = [0u8; 64];
    while Instant::now() < deadline {
        let n = device.read_timeout(&mut response, 250)?;
        if n > 0
            && let Ok(name) = relay_logitech::decode_receiver_name(&response[..n])
        {
            return Ok(name);
        }
    }
    Err("timed out waiting for the receiver pairing name".into())
}

/// Read a HID++ 2.0 mouse's connectivity and battery feature through a c53f receiver.
pub fn mouse_status(
    id: &str,
) -> Result<(bool, Option<relay_logitech::MouseBattery>), Box<dyn std::error::Error>> {
    mouse_status_inner(id, true)
}

fn mouse_status_inner(
    id: &str,
    include_battery: bool,
) -> Result<(bool, Option<relay_logitech::MouseBattery>), Box<dyn std::error::Error>> {
    use std::time::{Duration, Instant};
    let _lock = acquire_device_lock()?;
    let api = crate::hid_api()?;
    let info = api
        .device_list()
        .find(|d| {
            let mut hash = Sha256::new();
            hash.update(d.path().to_bytes());
            hash.update(d.interface_number().to_le_bytes());
            hash.update(d.usage_page().to_le_bytes());
            hash.update(d.usage().to_le_bytes());
            let device_id = hash
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            device_id == id
                && d.vendor_id() == 0x046d
                && d.product_id() == 0xc53f
                && d.usage_page() == 0xff00
                && d.usage() == 1
        })
        .ok_or("receiver interface unavailable")?;
    let device = link::Link::open(&api, info)?;
    fn exchange<T>(
        device: &link::Link,
        request: &[u8],
        parse: impl Fn(&[u8]) -> Option<T>,
    ) -> Result<Option<T>, Box<dyn std::error::Error>> {
        if !complete_hid_write(device.write(request)?, request.len()) {
            return Err("short HID write".into());
        }
        let deadline = Instant::now() + Duration::from_millis(1000);
        let mut buffer = [0u8; 64];
        while Instant::now() < deadline {
            let n = device.read_timeout(&mut buffer, 200)?;
            if n > 0
                && let Some(value) = parse(&buffer[..n])
            {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }
    if exchange(&device, &relay_logitech::MOUSE_PING, |data| {
        relay_logitech::mouse_ping_reply(data).then_some(())
    })?
    .is_none()
    {
        return Ok((false, None));
    }
    if !include_battery {
        return Ok((true, None));
    }
    let Some(feature) = exchange(
        &device,
        &relay_logitech::MOUSE_BATTERY_FEATURE,
        relay_logitech::mouse_battery_feature_index,
    )?
    else {
        return Ok((true, None));
    };
    let request = [0x10, 1, feature, 0x0c, 0, 0, 0];
    let battery = exchange(&device, &request, |data| {
        relay_logitech::mouse_battery_reply(data, feature)
    })?;
    Ok((true, battery))
}

/// Discover real supported peripherals and fetch their current status off the UI thread.
pub fn peripherals() -> Result<Vec<relay_core::Peripheral>, relay_core::DiscoveryError> {
    use relay_core::{Connection, Peripheral, PeripheralKind};
    let devices = HidDiscovery.devices()?;
    let mut result = Vec::new();
    for endpoint in devices.iter().filter(|d| {
        d.vendor_id == 0x046d
            && d.product_id == 0x0b1f
            && d.usage_page == 0xff43
            && d.usage == 0x0202
    }) {
        let mut peripheral = Peripheral {
            id: endpoint.id.clone(),
            name: "G733".into(),
            kind: PeripheralKind::Headset,
            connection: Connection::Unknown,
            battery_percent: None,
            battery_estimated: false,
            voltage_mv: None,
            charging: None,
            interfaces: devices
                .iter()
                .filter(|d| {
                    d.vendor_id == endpoint.vendor_id && d.product_id == endpoint.product_id
                })
                .cloned()
                .collect(),
            status_error: None,
        };
        match g733_battery(&endpoint.id) {
            Ok(battery) => {
                peripheral.connection = Connection::Online;
                peripheral.battery_percent =
                    Some(relay_logitech::estimate_g733_percent(battery.voltage_mv));
                peripheral.battery_estimated = true;
                peripheral.voltage_mv = Some(battery.voltage_mv);
                peripheral.charging = battery.charging;
            }
            Err(error) => peripheral.status_error = Some(error.to_string()),
        }
        result.push(peripheral);
    }
    for receiver in devices.iter().filter(|d| {
        d.vendor_id == 0x046d && d.product_id == 0xc53f && d.usage_page == 0xff00 && d.usage == 1
    }) {
        let name = match receiver_paired_name(&receiver.id) {
            Ok(name) => name,
            Err(_) => continue,
        };
        if name != "G305" {
            continue;
        }
        let mut peripheral = Peripheral {
            id: receiver.id.clone(),
            name,
            kind: PeripheralKind::Mouse,
            connection: Connection::Unknown,
            battery_percent: None,
            battery_estimated: false,
            voltage_mv: None,
            charging: None,
            interfaces: devices
                .iter()
                .filter(|d| {
                    d.vendor_id == receiver.vendor_id && d.product_id == receiver.product_id
                })
                .cloned()
                .collect(),
            status_error: None,
        };
        match mouse_status(&receiver.id) {
            Ok((true, battery)) => {
                peripheral.connection = Connection::Online;
                if let Some(battery) = battery {
                    peripheral.battery_percent = battery.percent;
                    peripheral.charging = battery.charging;
                }
            }
            Ok((false, _)) => {
                peripheral.status_error =
                    Some("Mouse did not respond; it may be asleep or disconnected".into());
            }
            Err(error) => peripheral.status_error = Some(error.to_string()),
        }
        result.push(peripheral);
    }
    Ok(result)
}

/// Check one previously discovered device without repeating its pairing and battery discovery.
/// Timeouts do not prove a wireless device is offline; they remain unknown.
pub fn refresh_connection(
    peripheral: &relay_core::Peripheral,
) -> (relay_core::Connection, Option<String>) {
    use relay_core::{Connection, PeripheralKind};
    match HidDiscovery.devices() {
        Ok(interfaces) if !interfaces.iter().any(|d| d.id == peripheral.id) => {
            return (Connection::Offline, Some("USB connection removed".into()));
        }
        Err(e) => return (Connection::Unknown, Some(e.to_string())),
        _ => {}
    }
    match peripheral.kind {
        PeripheralKind::Mouse => match mouse_status_inner(&peripheral.id, false) {
            Ok((true, _)) => (Connection::Online, None),
            Ok((false, _)) => (
                Connection::Unknown,
                Some("Mouse did not respond; it may be asleep or disconnected".into()),
            ),
            Err(e) => (Connection::Unknown, Some(e.to_string())),
        },
        PeripheralKind::Headset => match g733_battery(&peripheral.id) {
            Ok(_) => (Connection::Online, None),
            Err(e) => (Connection::Unknown, Some(e.to_string())),
        },
    }
}

/// True when another holder has the lock. On Windows contention is
/// `ERROR_LOCK_VIOLATION` (33), which Rust does not map to `WouldBlock`.
pub(crate) fn lock_is_contended(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::WouldBlock
        || error.raw_os_error() == fs2::lock_contended_error().raw_os_error()
}

/// Serialize Relay processes without treating brief overlap as a device failure.
fn acquire_device_lock() -> Result<std::fs::File, Box<dyn std::error::Error>> {
    use fs2::FileExt;
    use std::time::{Duration, Instant};
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(std::env::temp_dir().join("relay-hid-commands.lock"))?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match lock.try_lock_exclusive() {
            Ok(()) => return Ok(lock),
            Err(error) if lock_is_contended(&error) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => {
                return Err(format!("could not acquire Relay device lock: {error}").into());
            }
        }
    }
}

pub mod audio;
pub mod hidpp;

pub mod hardware;
mod link;

#[cfg(test)]
mod write_tests {
    #[test]
    fn accepts_windows_padded_reports_but_rejects_short_writes() {
        assert!(super::complete_hid_write(7, 7));
        assert!(super::complete_hid_write(20, 7));
        assert!(!super::complete_hid_write(6, 7));
    }
}
