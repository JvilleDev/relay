//! G733 read-only battery protocol. See docs/HARDWARE.md for provenance.
use serde::Serialize;

pub const G733_BATTERY_REQUEST: [u8; 20] = [
    0x11, 0xff, 0x08, 0x0a, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Battery {
    pub voltage_mv: u16,
    pub charging: Option<bool>,
}
#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("headset is disconnected or unavailable")]
    Offline,
    #[error("unexpected or incomplete headset response")]
    InvalidResponse,
}
pub fn decode_g733_battery(response: &[u8]) -> Result<Battery, ProtocolError> {
    if response.len() < 7 {
        return Err(ProtocolError::InvalidResponse);
    }
    if response[2] == 0xff {
        return Err(ProtocolError::Offline);
    }
    if !(response[0] == 0x10 || response[0] == 0x11)
        || response[1] != 0xff
        || response[2] != 0x08
        || response[3] != 0x0a
    {
        return Err(ProtocolError::InvalidResponse);
    }
    let voltage_mv = u16::from_be_bytes([response[4], response[5]]);
    if !(3150..=4500).contains(&voltage_mv) {
        return Err(ProtocolError::InvalidResponse);
    }
    Ok(Battery {
        voltage_mv,
        charging: match response[6] {
            1 => Some(false),
            3 => Some(true),
            _ => None,
        },
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn battery_decode_checks_report_and_state() {
        assert_eq!(
            decode_g733_battery(&[0x10, 0xff, 8, 10, 0x0f, 0xa0, 3]).ok(),
            Some(Battery {
                voltage_mv: 4000,
                charging: Some(true)
            })
        );
        assert!(decode_g733_battery(&[0x10, 0xff]).is_err());
        assert!(decode_g733_battery(&[0x10, 0xff, 9, 10, 0x0f, 0xa0, 1]).is_err());
        assert!(matches!(
            decode_g733_battery(&[0x10, 0xff, 0xff, 0, 0, 0, 0]),
            Err(ProtocolError::Offline)
        ));
    }
}

/// HID++ 1.0 receiver register read for the name of pairing slot 1.
pub const RECEIVER_SLOT_ONE_NAME_REQUEST: [u8; 7] = [0x10, 0xff, 0x83, 0xb5, 0x40, 0, 0];
pub fn decode_receiver_name(response: &[u8]) -> Result<String, ProtocolError> {
    if response.len() < 6 || response[..5] != [0x11, 0xff, 0x83, 0xb5, 0x40] {
        return Err(ProtocolError::InvalidResponse);
    }
    let length = usize::from(response[5]);
    let bytes = response
        .get(6..6 + length)
        .ok_or(ProtocolError::InvalidResponse)?;
    if bytes.is_empty() || !bytes.is_ascii() {
        return Err(ProtocolError::InvalidResponse);
    }
    String::from_utf8(bytes.to_vec()).map_err(|_| ProtocolError::InvalidResponse)
}
#[cfg(test)]
mod receiver_tests {
    use super::*;
    #[test]
    fn validates_name_reply() {
        assert_eq!(
            decode_receiver_name(&[0x11, 0xff, 0x83, 0xb5, 0x40, 4, b'G', b'3', b'0', b'5'])
                .ok()
                .as_deref(),
            Some("G305")
        );
        assert!(decode_receiver_name(&[0x11, 0xff, 0x83, 0xb5, 0x40, 20, b'x']).is_err());
    }
}

/// HID++ 2.0 root ping, root feature lookup, and battery-status response parsing.
pub const MOUSE_PING: [u8; 7] = [0x10, 1, 0, 0x1a, 0, 0, 0x63];
pub const MOUSE_BATTERY_FEATURE: [u8; 7] = [0x10, 1, 0, 0x0a, 0x10, 0x00, 0];
pub fn mouse_ping_reply(data: &[u8]) -> bool {
    data.len() >= 7
        && [0x10, 0x11].contains(&data[0])
        && data[1..4] == [1, 0, 0x1a]
        && data[6] == 0x63
}
pub fn mouse_battery_feature_index(data: &[u8]) -> Option<u8> {
    if data.len() >= 5
        && [0x10, 0x11].contains(&data[0])
        && data[1..4] == [1, 0, 0x0a]
        && data[4] != 0
    {
        Some(data[4])
    } else {
        None
    }
}
#[derive(Debug, PartialEq, Eq)]
pub struct MouseBattery {
    pub percent: Option<u8>,
    pub charging: Option<bool>,
}
pub fn mouse_battery_reply(data: &[u8], feature: u8) -> Option<MouseBattery> {
    if data.len() < 7
        || ![0x10, 0x11].contains(&data[0])
        || data[1..4] != [1, feature, 0x0c]
        || data[4] > 100
    {
        return None;
    }
    Some(MouseBattery {
        percent: (data[4] != 0).then_some(data[4]),
        charging: match data[6] {
            0 => Some(false),
            1 | 2 | 4 => Some(true),
            3 => Some(false),
            _ => None,
        },
    })
}
#[cfg(test)]
mod mouse_tests {
    use super::*;
    #[test]
    fn mouse_read_replies_are_checked() {
        assert!(mouse_ping_reply(&[0x11, 1, 0, 0x1a, 4, 2, 0x63]));
        assert!(!mouse_ping_reply(&[0x11, 1, 0, 0x1a, 4, 2, 0]));
        assert_eq!(mouse_battery_feature_index(&[0x11, 1, 0, 0x0a, 5]), Some(5));
        assert_eq!(
            mouse_battery_reply(&[0x11, 1, 5, 0x0c, 90, 50, 0], 5),
            Some(MouseBattery {
                percent: Some(90),
                charging: Some(false)
            })
        );
        assert_eq!(
            mouse_battery_reply(&[0x11, 1, 5, 0x0c, 101, 50, 0], 5),
            None
        );
    }
}

/// Approximate G733-family state of charge from voltage. Charging and aging affect accuracy.
/// Calibration points: HeadsetControl G633-family conservative voltage table; linear interpolation.
pub fn estimate_g733_percent(millivolts: u16) -> u8 {
    const POINTS: [(u16, u8); 8] = [
        (3150, 0),
        (3300, 5),
        (3500, 10),
        (3650, 20),
        (3750, 40),
        (3850, 60),
        (3950, 80),
        (4100, 100),
    ];
    if millivolts <= POINTS[0].0 {
        return 0;
    }
    for pair in POINTS.windows(2) {
        let (low_mv, low_percent) = pair[0];
        let (high_mv, high_percent) = pair[1];
        if millivolts <= high_mv {
            let rise = u32::from(millivolts - low_mv) * u32::from(high_percent - low_percent);
            let span = u32::from(high_mv - low_mv);
            return low_percent + ((rise + span / 2) / span) as u8;
        }
    }
    100
}
#[cfg(test)]
mod estimate_tests {
    use super::estimate_g733_percent;
    #[test]
    fn interpolates_and_clamps_calibration() {
        assert_eq!(estimate_g733_percent(3150), 0);
        assert_eq!(estimate_g733_percent(3800), 50);
        assert_eq!(estimate_g733_percent(4159), 100);
    }
}

/// HID++ 1.0/2.0 pure protocol module.
pub mod hidpp;
