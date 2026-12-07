//! UI-independent discovery models and capability contracts.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Device {
    /// Opaque identifier for one OS HID interface. May change after reconnect.
    pub id: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub interface_number: i32,
    pub usage_page: u16,
    pub usage: u16,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    pub serial_number: Option<String>,
    pub support: Support,
    pub capabilities: Vec<Capability>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    Unsupported,
    ReadOnly,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Battery,
    Dpi,
    PollingRate,
    Sidetone,
    Lighting,
}
impl Device {
    pub fn is_logitech(&self) -> bool {
        self.vendor_id == 0x046d
    }
    pub fn display_name(&self) -> &str {
        self.product
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("Unknown HID interface")
    }
}
#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
    #[error("HID discovery failed: {0}")]
    Transport(String),
    #[error("device interface '{0}' was not found; it may have disconnected")]
    NotFound(String),
}
pub trait DeviceDiscovery {
    fn devices(&self) -> Result<Vec<Device>, DiscoveryError>;
}
pub fn find_device(source: &impl DeviceDiscovery, id: &str) -> Result<Device, DiscoveryError> {
    source
        .devices()?
        .into_iter()
        .find(|device| device.id == id)
        .ok_or_else(|| DiscoveryError::NotFound(id.to_owned()))
}
/// A peripheral represented separately from its USB receiver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peripheral {
    pub id: String,
    pub name: String,
    pub kind: PeripheralKind,
    pub connection: Connection,
    pub battery_percent: Option<u8>,
    /// True when percentage is derived from voltage instead of reported by hardware.
    pub battery_estimated: bool,
    pub voltage_mv: Option<u16>,
    pub charging: Option<bool>,
    pub interfaces: Vec<Device>,
    pub status_error: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PeripheralKind {
    Mouse,
    Headset,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connection {
    Online,
    Offline,
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Empty;
    impl DeviceDiscovery for Empty {
        fn devices(&self) -> Result<Vec<Device>, DiscoveryError> {
            Ok(vec![])
        }
    }
    #[test]
    fn missing_interface_is_an_error() {
        assert!(matches!(
            find_device(&Empty, "missing"),
            Err(DiscoveryError::NotFound(_))
        ));
    }
}

/// Distinguishes hardware truth from requested/pending/failed operations.
/// Production code must never render `Requested`/`Pending` as `Verified`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HardwareState<T> {
    /// Not yet read from the device.
    Unknown,
    /// Device reports it can't do this; reason for UI.
    Unsupported(String),
    /// User requested this value; not yet applied.
    Requested(T),
    /// Command in flight to hardware.
    Pending { requested: T },
    /// Hardware accepted; not independently read back.
    Applied { value: T },
    /// Read back from hardware; confirmed current.
    Verified { value: T },
    /// Operation failed; shows last known + error. UI should reconcile.
    Failed {
        last_known: Option<T>,
        error: String,
    },
}

impl<T> HardwareState<T> {
    pub fn is_verified(&self) -> bool {
        matches!(self, HardwareState::Verified { .. })
    }
    pub fn is_pending(&self) -> bool {
        matches!(self, HardwareState::Pending { .. })
    }
    pub fn value(&self) -> Option<&T> {
        match self {
            HardwareState::Requested(v)
            | HardwareState::Pending { requested: v }
            | HardwareState::Applied { value: v }
            | HardwareState::Verified { value: v } => Some(v),
            HardwareState::Failed { last_known, .. } => last_known.as_ref(),
            _ => None,
        }
    }
}

/// Write-only settings are last-applied, never claimed verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteOnlyState<T> {
    Unknown,
    /// Last value applied to hardware; cannot be read back.
    LastApplied(T),
    Failed {
        last_applied: Option<T>,
        error: String,
    },
}
