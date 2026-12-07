//! Pure (no I/O) HID++ 1.0/2.0 protocol: framing, response matching, feature
//! discovery, and per-feature request builders / response parsers.
//! Protocol facts verified against Solaar, libratbag, HeadsetControl, OpenRGB.
//! SW_ID 0x0a is reserved for Relay (matches hardcoded 0xa frames in lib.rs).

// ---------------------------------------------------------------- framing

pub const REPORT_SHORT: u8 = 0x10;
pub const REPORT_LONG: u8 = 0x11;
pub const SHORT_LEN: usize = 7;
pub const LONG_LEN: usize = 20;
pub const DEVICE_DIRECT: u8 = 0xFF;
pub const DEVICE_SLOT1: u8 = 1;
pub const DEVICE_RECEIVER: u8 = 0xFF;
/// Relay's reserved software id (low nibble of the address byte).
pub const SW_ID: u8 = 0x0a;

/// address = (function << 4) | SW_ID. Function ids are the high nibble
/// (0x00, 0x10, 0x20, ...); a raw unshifted fn (<= 0x0f) is shifted.
fn address(function: u8) -> u8 {
    let shifted = if function <= 0x0f {
        function << 4
    } else {
        function & 0xf0
    };
    shifted | SW_ID
}

pub fn short(dev: u8, feature: u8, function: u8, params: [u8; 3]) -> [u8; SHORT_LEN] {
    [
        REPORT_SHORT,
        dev,
        feature,
        address(function),
        params[0],
        params[1],
        params[2],
    ]
}

pub fn long(dev: u8, feature: u8, function: u8, params: [u8; 16]) -> [u8; LONG_LEN] {
    let mut out = [0u8; LONG_LEN];
    out[0] = REPORT_LONG;
    out[1] = dev;
    out[2] = feature;
    out[3] = address(function);
    out[4..].copy_from_slice(&params);
    out
}

pub fn long_from(dev: u8, feature: u8, function: u8, params: &[u8]) -> [u8; LONG_LEN] {
    let mut padded = [0u8; 16];
    let n = params.len().min(16);
    padded[..n].copy_from_slice(&params[..n]);
    long(dev, feature, function, padded)
}

// ---------------------------------------------------------------- errors

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HidppError {
    #[error("timed out waiting for HID++ response")]
    Timeout,
    #[error("invalid response: {0}")]
    InvalidResponse(String),
    #[error("HID++ error on feature {feature:#04x} function {function:#04x}: code {code:#04x}")]
    Hidpp { feature: u8, function: u8, code: u8 },
    #[error("unsupported feature {0:#06x}")]
    UnsupportedFeature(u16),
    #[error("device disconnected")]
    Disconnected,
    #[error("transport error: {0}")]
    Transport(String),
}

pub fn error_code_name(code: u8) -> &'static str {
    match code {
        0x01 => "unknown",
        0x02 => "invalid argument",
        0x03 => "out of range",
        0x04 => "hardware error",
        0x05 => "logitech internal",
        0x06 => "invalid feature index",
        0x07 => "invalid function id",
        0x08 => "busy",
        0x09 => "unsupported",
        _ => "unknown",
    }
}

// ------------------------------------------------------- response matching

pub const ERROR_REPORT_HIDPP2: u8 = 0xff;
pub const ERROR_REPORT_HIDPP1: u8 = 0x8f;

/// Match `response` against `request`. None = not for us / unrelated notification;
/// Some(Ok(params)) = match; Some(Err(Hidpp)) = HID++ error frame (0xff or 0x8f).
pub fn match_response(request: &[u8], response: &[u8]) -> Option<Result<Vec<u8>, HidppError>> {
    if response.len() < 4 || request.len() < 4 {
        return None;
    }
    if response[0] != REPORT_SHORT && response[0] != REPORT_LONG {
        return None;
    }
    // device match, with Bluetooth inverted-device tolerance (per Solaar)
    if response[1] != request[1] && (response[1] ^ 0xff) != request[1] {
        return None;
    }
    // error frames checked first: [report, dev, 0xff|0x8f, feature, fn|swid, code]
    if response[2] == ERROR_REPORT_HIDPP2 || response[2] == ERROR_REPORT_HIDPP1 {
        if response.len() >= 5 && response[3] == request[2] && response[4] == request[3] {
            return Some(Err(HidppError::Hidpp {
                feature: response[3],
                function: request[3] & 0xf0,
                code: response.get(5).copied().unwrap_or(0x01),
            }));
        }
        return None;
    }
    if response[2] == request[2] && response[3] == request[3] {
        return Some(Ok(response[4..].to_vec()));
    }
    None
}

// ------------------------------------------------------- feature discovery

pub mod feature {
    pub const ROOT: u16 = 0x0000;
    pub const FEATURE_SET: u16 = 0x0001;
    pub const DEVICE_INFORMATION: u16 = 0x0003;
    pub const BATTERY_STATUS: u16 = 0x1000;
    pub const ADC_MEASUREMENT: u16 = 0x1F20;
    pub const ADJUSTABLE_DPI: u16 = 0x2201;
    pub const REPORT_RATE: u16 = 0x8060;
    pub const MODE_STATUS: u16 = 0x8090;
    pub const ONBOARD_PROFILES: u16 = 0x8100;
    pub const COLOR_LED_EFFECTS: u16 = 0x8070;
    pub const SIDETONE: u16 = 0x8300;
    pub const EQUALIZER: u16 = 0x8310;
    pub const GKEY: u16 = 0x8010;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeatureInfo {
    pub index: u8,
    pub type_flags: u8,
    pub version: u8,
}

pub fn get_feature_request(dev: u8, feature_id: u16) -> [u8; SHORT_LEN] {
    let [hi, lo] = feature_id.to_be_bytes();
    short(dev, feature::ROOT as u8, 0x00, [hi, lo, 0])
}

/// params from a root.getFeature reply. None = feature not supported (index 0/0xff).
pub fn get_feature_request_long(dev: u8, feature_id: u16) -> [u8; LONG_LEN] {
    let mut p = [0u8; 16];
    p[0..2].copy_from_slice(&feature_id.to_be_bytes());
    long(dev, feature::ROOT as u8, 0x00, p)
}

pub fn parse_feature_response(params: &[u8]) -> Option<FeatureInfo> {
    let index = *params.first()?;
    if index == 0 || index == 0xff {
        return None;
    }
    Some(FeatureInfo {
        index,
        type_flags: params.get(1).copied().unwrap_or(0),
        version: params.get(2).copied().unwrap_or(0),
    })
}

// ----------------------------------------------- adjustable DPI (0x2201)

pub mod dpi_fn {
    pub const COUNT: u8 = 0x00;
    pub const LIST: u8 = 0x10;
    pub const GET: u8 = 0x20;
    pub const SET: u8 = 0x30;
}

pub fn dpi_count_request(dev: u8, feature_index: u8) -> [u8; SHORT_LEN] {
    short(dev, feature_index, dpi_fn::COUNT, [0, 0, 0])
}

pub fn dpi_list_request(dev: u8, feature_index: u8, sensor: u8) -> [u8; SHORT_LEN] {
    short(dev, feature_index, dpi_fn::LIST, [sensor, 0, 0])
}

pub fn dpi_get_request(dev: u8, feature_index: u8, sensor: u8) -> [u8; SHORT_LEN] {
    short(dev, feature_index, dpi_fn::GET, [sensor, 0, 0])
}

pub fn dpi_set_request(dev: u8, feature_index: u8, sensor: u8, dpi: u16) -> [u8; SHORT_LEN] {
    let [hi, lo] = dpi.to_be_bytes();
    short(dev, feature_index, dpi_fn::SET, [sensor, hi, lo])
}

pub fn parse_dpi_count(params: &[u8]) -> Option<u8> {
    params.first().copied()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DpiEntry {
    Value(u16),
    /// range marker (entry >= 0xE000); step = entry & 0x1fff; `end` = next BE16
    Range {
        step: u16,
        end: u16,
    },
}

/// Skip leading sensor-index byte; read BE16 pairs; stop at 0x0000.
pub fn parse_dpi_list(params: &[u8]) -> Vec<DpiEntry> {
    let mut entries = Vec::new();
    let Some(rest) = params.get(1..) else {
        return entries;
    };
    let mut rest = rest;
    while rest.len() >= 2 {
        let v = u16::from_be_bytes([rest[0], rest[1]]);
        if v == 0 {
            break;
        }
        if v >= 0xE000 {
            if rest.len() < 4 {
                break;
            }
            entries.push(DpiEntry::Range {
                step: v & 0x1fff,
                end: u16::from_be_bytes([rest[2], rest[3]]),
            });
            rest = &rest[4..];
        } else {
            entries.push(DpiEntry::Value(v));
            rest = &rest[2..];
        }
    }
    entries
}

/// alias for [`expand`]
pub fn expand_dpi_list(entries: &[DpiEntry]) -> Vec<u16> {
    expand(entries)
}

/// Expand ranges (start = previously listed value; +step ..= end) into a sorted,
/// de-duplicated list. Range expansion capped at 100_000 total entries.
pub fn expand(entries: &[DpiEntry]) -> Vec<u16> {
    const CAP: usize = 100_000;
    let mut out: Vec<u16> = Vec::new();
    for entry in entries {
        match *entry {
            DpiEntry::Value(v) => out.push(v),
            DpiEntry::Range { step, end } => {
                let start = out.last().copied().unwrap_or(0);
                let step = step.max(1);
                let mut v = start.saturating_add(step);
                while v <= end && out.len() < CAP {
                    out.push(v);
                    v = v.saturating_add(step);
                }
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out.truncate(CAP);
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DpiState {
    pub sensor: u8,
    pub current: u16,
    pub default: u16,
}

/// layout: sensor, current BE16, default BE16. require len>=5.
pub fn parse_dpi(params: &[u8]) -> Option<DpiState> {
    if params.len() < 5 {
        return None;
    }
    Some(DpiState {
        sensor: params[0],
        current: u16::from_be_bytes([params[1], params[2]]),
        default: u16::from_be_bytes([params[3], params[4]]),
    })
}

/// Loose check on a setDpi response. len>=3 && echoed BE16 == dpi;
/// version-0 devices may not echo -> accept short responses.
pub fn dpi_set_response_ok(params: &[u8], dpi: u16) -> bool {
    params.len() < 3 || u16::from_be_bytes([params[1], params[2]]) == dpi
}

// ------------------------------------------------- report rate (0x8060)

pub mod rate_fn {
    pub const LIST: u8 = 0x00;
    pub const GET: u8 = 0x10;
    pub const SET: u8 = 0x20;
}

pub fn rate_list_request(dev: u8, feature_index: u8) -> [u8; SHORT_LEN] {
    short(dev, feature_index, rate_fn::LIST, [0, 0, 0])
}

pub fn rate_get_request(dev: u8, feature_index: u8, index: u8) -> [u8; SHORT_LEN] {
    short(dev, feature_index, rate_fn::GET, [index, 0, 0])
}

pub fn rate_set_request(dev: u8, feature_index: u8, ms: u8) -> [u8; SHORT_LEN] {
    short(dev, feature_index, rate_fn::SET, [ms, 0, 0])
}

/// bitmask byte0; bit i -> (i+1) ms; sorted ascending.
pub fn parse_rate_list(params: &[u8]) -> Vec<u8> {
    let mask = params.first().copied().unwrap_or(0);
    (0..8u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| i + 1)
        .collect()
}

pub fn parse_rate(params: &[u8]) -> Option<u8> {
    params.first().copied()
}

pub fn hz(ms: u8) -> Option<u32> {
    (ms > 0).then(|| 1000 / u32::from(ms))
}

// ------------------------------------------------------ sidetone (0x8300)

/// fn 1 (0x10); level clamped 0..=100.
pub fn sidetone_set_request(dev: u8, feature_index: u8, level: u8) -> [u8; SHORT_LEN] {
    short(dev, feature_index, 0x10, [level.clamp(0, 100), 0, 0])
}

/// G733 accepts only long reports; send sidetone as a 20-byte frame.
pub fn sidetone_set_request_long(dev: u8, feature_index: u8, level: u8) -> [u8; LONG_LEN] {
    let mut p = [0u8; 16];
    p[0] = level.clamp(0, 100);
    long(dev, feature_index, 0x10, p)
}

// -------------------------------------------- color LED effects (0x8070)

pub const LED_COUNT_REQUEST_FN: u8 = 0x00;
pub const LED_ZONE_INFO_FN: u8 = 0x10;
pub const LED_EFFECT_INFO_FN: u8 = 0x20;
pub const LED_SET_EFFECT_FN: u8 = 0x30;
/// getZoneCurrentEffect; answered with `[zone, effect, 10 effect bytes]`.
pub const LED_GET_EFFECT_FN: u8 = 0xe0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum LedMode {
    /// Disabled = 0
    Off = 0,
    Static = 1,
    Breathing = 2,
    Cycle = 3,
    Wave = 4,
}

impl LedMode {
    pub fn id(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    /// This color at `percent` (0..=100) of its intensity.
    pub fn dimmed(self, percent: u8) -> Self {
        let scale = |c: u8| ((u16::from(c) * u16::from(percent.min(100)) + 50) / 100) as u8;
        Self {
            r: scale(self.r),
            g: scale(self.g),
            b: scale(self.b),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedInfo {
    pub count: u8,
    pub readable: bool,
    pub capabilities: u16,
}

/// `!BHH`: count, _, capabilities; readable = capabilities & 1. len>=5.
pub fn parse_led_count(params: &[u8]) -> Option<LedInfo> {
    if params.len() < 5 {
        return None;
    }
    let capabilities = u16::from_be_bytes([params[3], params[4]]);
    Some(LedInfo {
        count: params[0],
        readable: capabilities & 1 != 0,
        capabilities,
    })
}

pub fn led_zone_info_request(dev: u8, feature_index: u8, zone: u8) -> [u8; SHORT_LEN] {
    short(dev, feature_index, LED_ZONE_INFO_FN, [zone, 0xff, 0])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedZone {
    pub index: u8,
    pub location: u16,
    pub effects: u8,
}

/// `!HB` at params[1..4]: location BE16, effect count. len>=4.
pub fn parse_led_zone(params: &[u8]) -> Option<LedZone> {
    if params.len() < 4 {
        return None;
    }
    Some(LedZone {
        index: params[0],
        location: u16::from_be_bytes([params[1], params[2]]),
        effects: params[3],
    })
}

/// 0x8070 setZoneEffect, verified on the G733 by readback. `[0]` is the zone and
/// `[1]` the zone's effect index, which on this headset equals [`LedMode`].
/// The rest depends on the effect:
///   fixed:     `[2..5]` color. It has no brightness byte, so the color is dimmed.
///   breathing: `[2..5]` color, `[5..7]` period ms BE16, `[7]` waveform, `[8]` brightness.
///   cycle:     `[7..9]` period ms BE16, `[9]` brightness.
/// `[12]` stays 0: nothing is saved to the headset. Brightness is clamped to 100.
pub fn led_set_effect_request(
    dev: u8,
    feature_index: u8,
    zone: u8,
    mode: LedMode,
    color: Rgb,
    speed: u16,
    brightness: u8,
) -> [u8; LONG_LEN] {
    let mut p = [0u8; 16];
    p[0] = zone;
    p[1] = mode.id();
    let brightness = brightness.min(100);
    let period = speed.to_be_bytes();
    match mode {
        LedMode::Off => {}
        LedMode::Static => {
            let dimmed = color.dimmed(brightness);
            p[2..5].copy_from_slice(&[dimmed.r, dimmed.g, dimmed.b]);
        }
        LedMode::Cycle => {
            p[7..9].copy_from_slice(&period);
            p[9] = brightness;
        }
        LedMode::Breathing | LedMode::Wave => {
            p[2..5].copy_from_slice(&[color.r, color.g, color.b]);
            p[5..7].copy_from_slice(&period);
            p[8] = brightness;
        }
    }
    let mut frame = long(dev, feature_index, LED_SET_EFFECT_FN, p);
    // G733 verified on-pattern uses swid 0x0c here (real captured frame byte3=0x3c);
    // SW_ID=0x0a stands for Relay's own frames. match_response checks exact echo, so this is safe.
    frame[3] = LED_SET_EFFECT_FN | 0x0c;
    frame
}

/// Solaar-style variant inserting `effect_index` after zone (0x0AB5 conflict).
#[allow(clippy::too_many_arguments)]
pub fn led_set_effect_indexed_request(
    dev: u8,
    feature_index: u8,
    zone: u8,
    effect_index: u8,
    mode: LedMode,
    color: Rgb,
    speed: u16,
    brightness: u8,
) -> [u8; LONG_LEN] {
    let mut p = [0u8; 16];
    p[0] = zone;
    p[1] = effect_index;
    p[2] = mode.id();
    p[3] = color.r;
    p[4] = color.g;
    p[5] = color.b;
    p[6] = speed.to_be_bytes()[0];
    p[7] = speed.to_be_bytes()[1];
    p[9] = brightness.clamp(0, 100);
    p[13] = 0x00; // persist
    long(dev, feature_index, LED_SET_EFFECT_FN, p)
}

pub fn led_off_request(dev: u8, feature_index: u8, zone: u8) -> [u8; LONG_LEN] {
    led_set_effect_request(dev, feature_index, zone, LedMode::Off, Rgb::default(), 0, 0)
}

pub fn led_get_effect_request(dev: u8, feature_index: u8, zone: u8) -> [u8; LONG_LEN] {
    long_from(dev, feature_index, LED_GET_EFFECT_FN, &[zone])
}

/// What a zone is showing. `speed` and `brightness` are `None` where the effect
/// carries no such value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedState {
    pub mode: LedMode,
    pub color: Option<Rgb>,
    pub speed: Option<u16>,
    pub brightness: Option<u8>,
}

/// Parse a getZoneCurrentEffect reply (layouts as in [`led_set_effect_request`]).
pub fn parse_led_state(params: &[u8]) -> Option<LedState> {
    let p = params.get(..11)?;
    let color = Rgb {
        r: p[2],
        g: p[3],
        b: p[4],
    };
    let word = |at: usize| u16::from_be_bytes([p[at], p[at + 1]]);
    let (mode, color, speed, brightness) = match p[1] {
        0 => (LedMode::Off, None, None, None),
        1 => (LedMode::Static, Some(color), None, None),
        2 => (LedMode::Breathing, Some(color), Some(word(5)), Some(p[8])),
        3 => (LedMode::Cycle, None, Some(word(7)), Some(p[9])),
        _ => return None,
    };
    Some(LedState {
        mode,
        color,
        speed,
        brightness,
    })
}

// ------------------------------------------------ power-off timeout (0x1F20)

/// 0x1F20 from version 2: minutes of inactivity before power off, 0 = never.
pub mod power_off_fn {
    pub const GET: u8 = 0x10;
    pub const SET: u8 = 0x20;
}

// ------------------------------------------------ device information (0x0003)

pub const FIRMWARE_INFO_FN: u8 = 0x10;

/// Main firmware from a getFwInfo reply: `[type, prefix x3, number, revision,
/// build x2]`, numbers in BCD. `None` for any other entity type.
pub fn parse_firmware(params: &[u8]) -> Option<String> {
    let p = params.get(..8)?;
    if p[0] != 0 {
        return None;
    }
    let prefix = std::str::from_utf8(&p[1..4]).ok()?.trim();
    Some(format!(
        "{prefix} {:02x}.{:02x} (build {:02x}{:02x})",
        p[4], p[5], p[6], p[7]
    ))
}

// --------------------------------------- onboard profiles (0x8100)

pub mod onboard_fn {
    pub const PROFILES_DESCRIPTION: u8 = 0x00;
    pub const SET_ONBOARD_MODE: u8 = 0x10;
    pub const GET_ONBOARD_MODE: u8 = 0x20;
    pub const SET_CURRENT_PROFILE: u8 = 0x30;
    pub const GET_CURRENT_PROFILE: u8 = 0x40;
    pub const MEMORY_READ: u8 = 0x50;
    pub const MEMORY_ADDR_WRITE: u8 = 0x60;
    pub const MEMORY_WRITE: u8 = 0x70;
    pub const MEMORY_WRITE_END: u8 = 0x80;
    pub const GET_CURRENT_DPI_INDEX: u8 = 0xB0;
    pub const SET_CURRENT_DPI_INDEX: u8 = 0xC0;
}

pub const ONBOARD_MODE_ONBOARD: u8 = 1;
pub const ONBOARD_MODE_HOST: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProfilesDescription {
    pub memory_model_id: u8,
    pub profile_format_id: u8,
    pub macro_format_id: u8,
    pub profile_count: u8,
    pub profile_count_oob: u8,
    pub button_count: u8,
    pub sector_count: u8,
    pub sector_size: u16,
    pub mechanical_layout: u8,
    pub various_info: u8,
}

pub fn profiles_description_request(dev: u8, feature_index: u8) -> [u8; SHORT_LEN] {
    short(
        dev,
        feature_index,
        onboard_fn::PROFILES_DESCRIPTION,
        [0, 0, 0],
    )
}

pub fn parse_profiles_description(params: &[u8]) -> Option<ProfilesDescription> {
    if params.len() < 10 {
        return None;
    }
    Some(ProfilesDescription {
        memory_model_id: params[0],
        profile_format_id: params[1],
        macro_format_id: params[2],
        profile_count: params[3],
        profile_count_oob: params[4],
        button_count: params[5],
        sector_count: params[6],
        sector_size: u16::from_be_bytes([params[7], params[8]]),
        mechanical_layout: params[9],
        various_info: params.get(10).copied().unwrap_or(0),
    })
}

pub fn onboard_mode_get_request(dev: u8, feature_index: u8) -> [u8; SHORT_LEN] {
    short(dev, feature_index, onboard_fn::GET_ONBOARD_MODE, [0, 0, 0])
}

pub fn onboard_mode_set_request(dev: u8, feature_index: u8, mode: u8) -> [u8; SHORT_LEN] {
    short(
        dev,
        feature_index,
        onboard_fn::SET_ONBOARD_MODE,
        [mode, 0, 0],
    )
}

pub fn current_dpi_index_get_request(dev: u8, feature_index: u8) -> [u8; SHORT_LEN] {
    short(
        dev,
        feature_index,
        onboard_fn::GET_CURRENT_DPI_INDEX,
        [0, 0, 0],
    )
}

pub fn current_dpi_index_set_request(dev: u8, feature_index: u8, index: u8) -> [u8; SHORT_LEN] {
    short(
        dev,
        feature_index,
        onboard_fn::SET_CURRENT_DPI_INDEX,
        [index, 0, 0],
    )
}

/// fn 0x50; sector BE16 + offset BE16 in first 4 bytes of a long report.
pub fn memory_read_request(dev: u8, feature_index: u8, sector: u16, offset: u16) -> [u8; LONG_LEN] {
    let mut p = [0u8; 16];
    p[0..2].copy_from_slice(&sector.to_be_bytes());
    p[2..4].copy_from_slice(&offset.to_be_bytes());
    // NOTE: G305 0x8100 V0 rejects a nonzero software id (HID++ 0x02); bare address.
    let mut frame = long(dev, feature_index, onboard_fn::MEMORY_READ, p);
    frame[3] = onboard_fn::MEMORY_READ;
    frame
}

pub const PROFILE_LEN: usize = 256;
pub const PROFILE_DPI_COUNT: usize = 5;
const PROFILE_NAME_LEN: usize = 48;
const PROFILE_NAME_OFFSET: usize = 160;

/// libratbag layout. Offsets: 0 rate;1 default_dpi;2 switched_dpi;3..13 dpi[5] LE16;
/// 13..16 color;16 power_mode;17 angle_snapping;18..28 reserved;28..30 powersave_timeout;
/// 30..32 poweroff_timeout;32..96 buttons;96..160 alt;160..208 name[48].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardProfile {
    pub report_rate_ms: u8,
    pub default_dpi_index: u8,
    pub switched_dpi_index: u8,
    pub dpi: [u16; PROFILE_DPI_COUNT],
    pub power_mode: u8,
    pub angle_snapping: u8,
    pub powersave_timeout_s: u16,
    pub poweroff_timeout_s: u16,
    pub name: String,
    pub raw: Vec<u8>,
}

pub fn parse_onboard_profile(bytes: &[u8]) -> Option<OnboardProfile> {
    // G305 reports sector_size=255 for a G900-format profile; require only fields read.
    if bytes.len() < PROFILE_NAME_OFFSET + PROFILE_NAME_LEN {
        return None;
    }
    let mut dpi = [0u16; PROFILE_DPI_COUNT];
    for (i, d) in dpi.iter_mut().enumerate() {
        let off = 3 + i * 2;
        *d = u16::from_le_bytes([bytes[off], bytes[off + 1]]);
    }
    let name_raw = &bytes[PROFILE_NAME_OFFSET..PROFILE_NAME_OFFSET + PROFILE_NAME_LEN];
    let name_len = name_raw
        .iter()
        .position(|&b| b == 0 || !(0x20..=0x7e).contains(&b))
        .unwrap_or(PROFILE_NAME_LEN);
    let name = String::from_utf8_lossy(&name_raw[..name_len])
        .trim()
        .to_string();
    Some(OnboardProfile {
        report_rate_ms: bytes[0],
        default_dpi_index: bytes[1],
        switched_dpi_index: bytes[2],
        dpi,
        power_mode: bytes[16],
        angle_snapping: bytes[17],
        powersave_timeout_s: u16::from_be_bytes([bytes[28], bytes[29]]),
        poweroff_timeout_s: u16::from_be_bytes([bytes[30], bytes[31]]),
        name,
        raw: bytes[..bytes.len().min(PROFILE_LEN)].to_vec(),
    })
}

/// CRC-16/CCITT-FALSE used by Logitech onboard profile sectors.
pub fn crc_ccitt(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xffff;
    for &b in data {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// last 2 bytes BE == crc_ccitt(everything before them).
pub fn verify_crc(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && {
        let (body, tail) = bytes.split_at(bytes.len() - 2);
        crc_ccitt(body) == u16::from_be_bytes([tail[0], tail[1]])
    }
}

/// A single onboard keyboard shortcut, encoded as USB HID keyboard usage.
pub fn keyboard_binding(text: &str) -> Result<[u8; 4], String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "left click" => return Ok([0x80, 1, 0, 1]),
        "right click" => return Ok([0x80, 1, 0, 2]),
        "middle click" => return Ok([0x80, 1, 0, 4]),
        "back" => return Ok([0x80, 1, 0, 8]),
        "forward" => return Ok([0x80, 1, 0, 16]),
        "cycle dpi" => return Ok([0x90, 5, 0, 0]),
        "disabled" => return Ok([0xff, 0xff, 0xff, 0xff]),
        _ => {}
    }
    let mut modifiers = 0u8;
    let mut key = None;
    for part in text.split('+').map(|s| s.trim().to_ascii_lowercase()) {
        match part.as_str() {
            "ctrl" | "control" => modifiers |= 1,
            "shift" => modifiers |= 2,
            "alt" => modifiers |= 4,
            "win" | "cmd" | "meta" => modifiers |= 8,
            _ => {
                if key.is_some() {
                    return Err("Use one key with optional modifiers".into());
                }
                let usage = match part.as_bytes() {
                    [c @ b'a'..=b'z'] => 4 + c - b'a',
                    [c @ b'1'..=b'9'] => 30 + c - b'1',
                    [b'0'] => 39,
                    _ => match part.as_str() {
                        "enter" => 40,
                        "esc" | "escape" => 41,
                        "backspace" => 42,
                        "tab" => 43,
                        "space" => 44,
                        "-" | "minus" => 45,
                        "=" | "equal" => 46,
                        "[" | "leftbracket" => 47,
                        "]" | "rightbracket" => 48,
                        "\\" | "backslash" => 49,
                        ";" | "semicolon" => 51,
                        "'" | "quote" => 52,
                        "`" | "backtick" => 53,
                        "," | "comma" => 54,
                        "." | "period" => 55,
                        "/" | "slash" => 56,
                        "insert" => 73,
                        "home" => 74,
                        "page up" => 75,
                        "delete" => 76,
                        "end" => 77,
                        "page down" => 78,
                        "right" => 79,
                        "left" => 80,
                        "down" => 81,
                        "up" => 82,
                        _ if part.starts_with('f') => part[1..]
                            .parse::<u8>()
                            .ok()
                            .filter(|n| (1..=12).contains(n))
                            .map(|n| 57 + n)
                            .ok_or("Unknown key")?,
                        _ => return Err("Unknown key".into()),
                    },
                };
                key = Some(usage);
            }
        }
    }
    Ok([0x80, 0x02, modifiers, key.ok_or("Enter a key")?])
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    // ---- framing ----

    #[test]
    fn short_frame_bytes_and_address_nibble() {
        assert_eq!(
            short(1, 0x08, 0x10, [1, 2, 3]),
            [REPORT_SHORT, 1, 0x08, 0x1a, 1, 2, 3]
        );
        assert_eq!(short(0xff, 0, 0x00, [0; 3])[3], SW_ID); // fn0 -> 0x0a
        assert_eq!(short(1, 0, 0x30, [0; 3])[3], 0x30 | SW_ID); // fn SET -> 0x3a
        assert_eq!(short(1, 0, 0xb0, [0; 3])[3], 0xb0 | SW_ID);
        assert_eq!(short(1, 0, 0x03, [0; 3])[3], 0x30 | SW_ID); // raw fn tolerated
        assert_eq!(SHORT_LEN, 7);
    }

    #[test]
    fn long_frame_pads_and_truncates() {
        let l = long(0xff, 4, 0x30, [0xaa; 16]);
        assert_eq!(l.len(), LONG_LEN);
        assert_eq!(&l[..4], &[REPORT_LONG, 0xff, 4, 0x3a]);
        assert!(l[4..].iter().all(|&b| b == 0xaa));
        let padded = long_from(1, 0, 0x10, &[1, 2, 3]);
        assert_eq!(&padded[4..7], &[1, 2, 3]);
        assert!(padded[7..].iter().all(|&b| b == 0));
        let truncated = long_from(1, 0, 0x10, &[7u8; 32]);
        assert!(truncated[4..].iter().all(|&b| b == 7));
        assert_eq!(truncated.len(), LONG_LEN);
    }

    // ---- errors ----

    #[test]
    fn error_code_names() {
        assert_eq!(error_code_name(0x01), "unknown");
        assert_eq!(error_code_name(0x02), "invalid argument");
        assert_eq!(error_code_name(0x03), "out of range");
        assert_eq!(error_code_name(0x04), "hardware error");
        assert_eq!(error_code_name(0x05), "logitech internal");
        assert_eq!(error_code_name(0x06), "invalid feature index");
        assert_eq!(error_code_name(0x07), "invalid function id");
        assert_eq!(error_code_name(0x08), "busy");
        assert_eq!(error_code_name(0x09), "unsupported");
        assert_eq!(error_code_name(0xfe), "unknown");
    }

    // ---- response matching ----

    #[test]
    fn match_normal_response() {
        let req = short(1, 0x08, 0x10, [0; 3]);
        let resp = [REPORT_SHORT, 1, 0x08, 0x1a, 0xaa, 0xbb, 0xcc];
        assert_eq!(
            match_response(&req, &resp),
            Some(Ok(vec![0xaa, 0xbb, 0xcc]))
        );
        // long response to short request still matches on ids
        let resp_long = [REPORT_LONG, 1, 0x08, 0x1a, 9, 9, 9];
        assert_eq!(match_response(&req, &resp_long), Some(Ok(vec![9, 9, 9])));
    }

    #[test]
    fn match_unrelated_returns_none() {
        let req = short(1, 0x08, 0x10, [0; 3]);
        assert_eq!(
            match_response(&req, &[REPORT_SHORT, 1, 0x08, 0x1a, 1, 2, 3][..3]),
            None
        ); // too short
        assert_eq!(match_response(&req, &[0x01, 1, 0x08, 0x1a, 1, 2, 3]), None); // bad report id
        assert_eq!(
            match_response(&req, &[REPORT_SHORT, 2, 0x08, 0x1a, 1, 2, 3]),
            None
        ); // wrong dev
        assert_eq!(
            match_response(&req, &[REPORT_SHORT, 1, 0x09, 0x1a, 1, 2, 3]),
            None
        ); // wrong feature
        assert_eq!(
            match_response(&req, &[REPORT_SHORT, 1, 0x08, 0x0a, 1, 2, 3]),
            None
        ); // wrong fn
        assert_eq!(
            match_response(&req, &[REPORT_SHORT, 1, 0x08, 0x1b, 1, 2, 3]),
            None
        ); // wrong sw id
        // unrelated notification
        assert_eq!(
            match_response(&req, &[REPORT_SHORT, 1, 0x1d, 0x00, 1, 2, 3]),
            None
        );
    }

    #[test]
    fn match_bt_inverted_device() {
        let req = short(1, 0x08, 0x10, [0; 3]);
        // response device byte inverted (Solaar BT tolerance): 0xfe ^ 0xff == 1
        assert!(matches!(
            match_response(&req, &[REPORT_SHORT, 0xfe, 0x08, 0x1a, 0]),
            Some(Ok(_))
        ));
    }

    #[test]
    fn match_error_frame_0xff() {
        let req = short(1, 0x03, 0x30, [0; 3]); // feature_index 3, fn SET, swid
        let resp = [REPORT_SHORT, 1, 0xff, 3, 0x3a, 0x02, 0, 0];
        match match_response(&req, &resp) {
            Some(Err(HidppError::Hidpp {
                feature,
                function,
                code,
            })) => {
                assert_eq!((feature, function, code), (3, 0x30, 0x02));
            }
            other => panic!("expected Hidpp error, got {other:?}"),
        }
    }

    #[test]
    fn match_hidpp1_0x8f_error_frame() {
        let req = short(0xff, 0x83, 0xb0, [0x40, 0, 0]); // feature 0x83, fn 0xb0
        let resp = [REPORT_SHORT, 0xff, 0x8f, 0x83, 0xb0 | SW_ID, 0x06];
        assert!(matches!(
            match_response(&req, &resp),
            Some(Err(HidppError::Hidpp {
                feature: 0x83,
                function: 0xb0,
                code: 0x06
            }))
        ));
    }

    #[test]
    fn error_frame_wrong_target_returns_none() {
        let req = short(1, 0x08, 0x10, [0; 3]);
        // error for a different feature
        assert_eq!(
            match_response(&req, &[REPORT_SHORT, 1, 0xff, 9, 0x1a, 2]),
            None
        );
        // error for different fn|swid
        assert_eq!(
            match_response(&req, &[REPORT_SHORT, 1, 0xff, 0x08, 0x0a, 2]),
            None
        );
    }

    // ---- feature discovery ----

    #[test]
    fn feature_request_bytes() {
        assert_eq!(
            get_feature_request(1, feature::ADJUSTABLE_DPI),
            [0x10, 1, 0, 0x0a, 0x22, 0x01, 0]
        );
        assert_eq!(
            get_feature_request(0xff, 0x8060)[..4],
            [0x10, 0xff, 0, 0x0a]
        );
        assert_eq!(get_feature_request(1, 0x1f20)[4..], [0x1f, 0x20, 0]);
        assert_eq!(feature::ROOT, 0x0000);
        assert_eq!(feature::FEATURE_SET, 0x0001);
        assert_eq!(feature::BATTERY_STATUS, 0x1000);
        assert_eq!(feature::ADC_MEASUREMENT, 0x1F20);
        assert_eq!(feature::ADJUSTABLE_DPI, 0x2201);
        assert_eq!(feature::REPORT_RATE, 0x8060);
        assert_eq!(feature::MODE_STATUS, 0x8090);
        assert_eq!(feature::ONBOARD_PROFILES, 0x8100);
        assert_eq!(feature::COLOR_LED_EFFECTS, 0x8070);
        assert_eq!(feature::SIDETONE, 0x8300);
        assert_eq!(feature::EQUALIZER, 0x8310);
        assert_eq!(feature::GKEY, 0x8010);
    }

    #[test]
    fn parse_feature() {
        assert_eq!(
            parse_feature_response(&[5, 0x02, 3]),
            Some(FeatureInfo {
                index: 5,
                type_flags: 0x02,
                version: 3
            })
        );
        assert_eq!(
            parse_feature_response(&[4]),
            Some(FeatureInfo {
                index: 4,
                type_flags: 0,
                version: 0
            })
        );
        assert_eq!(parse_feature_response(&[0, 0, 0]), None); // not supported
        assert_eq!(parse_feature_response(&[0xff]), None);
        assert_eq!(parse_feature_response(&[]), None);
    }

    // ---- DPI 0x2201 ----

    #[test]
    fn dpi_request_bytes() {
        let (dev, idx) = (1u8, 2u8);
        assert_eq!(dpi_count_request(dev, idx), [0x10, dev, idx, 0x0a, 0, 0, 0]);
        assert_eq!(
            dpi_list_request(dev, idx, 0),
            [0x10, dev, idx, 0x1a, 0, 0, 0]
        );
        assert_eq!(
            dpi_get_request(dev, idx, 1),
            [0x10, dev, idx, 0x2a, 1, 0, 0]
        );
        assert_eq!(
            dpi_set_request(dev, idx, 0, 0x0320),
            [0x10, dev, idx, 0x30 | 0x0a, 0, 0x03, 0x20]
        );
        assert_eq!(dpi_fn::COUNT, 0x00);
        assert_eq!(dpi_fn::LIST, 0x10);
        assert_eq!(dpi_fn::GET, 0x20);
        assert_eq!(dpi_fn::SET, 0x30);
    }

    #[test]
    fn parse_dpi_count_and_state() {
        assert_eq!(parse_dpi_count(&[3]), Some(3));
        assert_eq!(parse_dpi_count(&[]), None);
        assert_eq!(
            parse_dpi(&[0, 0x03, 0x20, 0x01, 0x90]),
            Some(DpiState {
                sensor: 0,
                current: 800,
                default: 400
            })
        );
        assert_eq!(parse_dpi(&[0, 1, 2, 3]), None);
    }

    #[test]
    fn dpi_list_plain_and_range() {
        // sensor byte + BE16 pairs; marker 0xE001 (step=1) + end BE16; 0x0000 terminator
        let params = [
            0x00, // sensor
            0x01, 0x90, // 400
            0xE0, 0x01, // range marker, step=1
            0x04, 0x00, // end=1024
            0x00, 0x00, // terminator
        ];
        let entries = parse_dpi_list(&params);
        assert_eq!(
            entries,
            vec![DpiEntry::Value(400), DpiEntry::Range { step: 1, end: 1024 }]
        );
    }

    #[test]
    fn dpi_list_exact_values() {
        let params = [0, 0x00, 0x32, 0x00, 0x64, 0x00, 0xC8, 0x00, 0x00];
        assert_eq!(
            parse_dpi_list(&params),
            vec![
                DpiEntry::Value(50),
                DpiEntry::Value(100),
                DpiEntry::Value(200)
            ]
        );
    }

    #[test]
    fn expand_dpi_ranges_sorted_unique() {
        // sorted unique at end
        let out = expand(&[
            DpiEntry::Value(200),
            DpiEntry::Value(50),
            DpiEntry::Value(50),
        ]);
        assert_eq!(out, vec![50, 200]);
        let out = expand(&[DpiEntry::Value(50), DpiEntry::Range { step: 50, end: 200 }]);
        assert_eq!(out, vec![50, 100, 150, 200]);
        // step=0 can't spin forever; huge ranges capped
        let out = expand(&[DpiEntry::Value(1), DpiEntry::Range { step: 0, end: 9 }]);
        assert_eq!(out, vec![1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let out = expand(&[
            DpiEntry::Value(1),
            DpiEntry::Range {
                step: 1,
                end: u16::MAX,
            },
        ]);
        assert!(out.len() <= 100_000);
    }

    #[test]
    fn dpi_set_response_check() {
        assert!(dpi_set_response_ok(&[0, 0x03, 0x20], 800));
        assert!(!dpi_set_response_ok(&[0, 0x03, 0x20], 400));
        assert!(dpi_set_response_ok(&[0], 800)); // version0 no echo
        assert!(dpi_set_response_ok(&[], 800));
    }

    // ---- report rate 0x8060 ----

    #[test]
    fn rate_requests_and_parse() {
        let (dev, idx) = (1u8, 3u8);
        assert_eq!(rate_list_request(dev, idx), [0x10, dev, idx, 0x0a, 0, 0, 0]);
        assert_eq!(
            rate_get_request(dev, idx, 0),
            [0x10, dev, idx, 0x1a, 0, 0, 0]
        );
        assert_eq!(
            rate_set_request(dev, idx, 4),
            [0x10, dev, idx, 0x2a, 4, 0, 0]
        );
        assert_eq!(rate_fn::LIST, 0x00);
        assert_eq!(rate_fn::GET, 0x10);
        assert_eq!(rate_fn::SET, 0x20);
        // bitmask byte0, bit i -> (i+1) ms, sorted
        assert_eq!(parse_rate_list(&[0x0F]), vec![1, 2, 3, 4]);
        assert_eq!(parse_rate_list(&[0x8B]), vec![1, 2, 4, 8]); // bits 0,1,3,7 -> ms 1,2,4,8
        assert_eq!(parse_rate_list(&[0x00]), Vec::<u8>::new());
        assert_eq!(parse_rate(&[4]), Some(4));
        assert_eq!(parse_rate(&[]), None);
    }

    #[test]
    fn ms_to_hz() {
        assert_eq!(hz(1), Some(1000));
        assert_eq!(hz(2), Some(500));
        assert_eq!(hz(4), Some(250));
        assert_eq!(hz(8), Some(125));
        assert_eq!(hz(0), None);
    }

    // ---- sidetone 0x8300 ----

    #[test]
    fn sidetone_bytes_and_clamp() {
        assert_eq!(sidetone_set_request(1, 7, 50), [0x10, 1, 7, 0x1a, 50, 0, 0]); // fn1=0x10 -> 0x1a
        assert_eq!(sidetone_set_request(1, 7, 255)[4], 100);
        assert_eq!(sidetone_set_request(1, 7, 0)[4], 0);
    }

    // ---- color LED effects 0x8070 ----

    #[test]
    fn led_count_parse() {
        // !BHH: count, _, capabilities
        let info = parse_led_count(&[3, 0, 0, 0x00, 0x01]).unwrap();
        assert_eq!(
            info,
            LedInfo {
                count: 3,
                readable: true,
                capabilities: 1
            }
        );
        assert!(!parse_led_count(&[3, 0, 0, 0, 0]).unwrap().readable);
        assert_eq!(parse_led_count(&[3, 0, 0]), None);
        assert_eq!(LED_COUNT_REQUEST_FN, 0x00);
        assert_eq!(LED_ZONE_INFO_FN, 0x10);
        assert_eq!(LED_EFFECT_INFO_FN, 0x20);
        assert_eq!(LED_SET_EFFECT_FN, 0x30);
        assert_eq!(LED_GET_EFFECT_FN, 0xe0);
    }

    #[test]
    fn led_zone_request_and_parse() {
        assert_eq!(
            led_zone_info_request(0xff, 4, 1),
            [0x10, 0xff, 4, 0x1a, 1, 0xff, 0]
        );
        // params: [_, location BE16, count]; !HB at params[1..4]
        assert_eq!(
            parse_led_zone(&[1, 0x00, 0x01, 4]),
            Some(LedZone {
                index: 1,
                location: 1,
                effects: 4
            })
        );
        assert_eq!(parse_led_zone(&[1, 0, 1]), None);
    }

    #[test]
    fn led_modes() {
        assert_eq!(LedMode::Off.id(), 0);
        assert_eq!(LedMode::Static.id(), 1);
        assert_eq!(LedMode::Breathing.id(), 2);
        assert_eq!(LedMode::Cycle.id(), 3);
        assert_eq!(LedMode::Wave.id(), 4);
    }

    #[test]
    fn led_set_effect_g733_exact_bytes() {
        let req = led_set_effect_request(
            0xff,
            4,
            1,
            LedMode::Breathing,
            Rgb {
                r: 0x00,
                g: 0xb6,
                b: 0xff,
            },
            0x0fa0,
            100,
        );
        let expected = [
            0x11, 0xff, 4, 0x3c, // long, dev, feature, fn 0x30|swid
            1, 2, // zone, mode
            0x00, 0xb6, 0xff, // rgb
            0x0f, 0xa0, // speed BE16
            0x00, // pad [7]
            0x64, // brightness 100 [8]
            0, 0, 0, 0, 0, 0, 0, // pad [9..15]; persist=0 at [12]
        ];
        assert_eq!(req, expected);
        assert_eq!(req.len(), LONG_LEN);
    }

    #[test]
    fn led_layout_depends_on_effect() {
        let color = Rgb {
            r: 200,
            g: 100,
            b: 0,
        };
        let fixed = led_set_effect_request(0xff, 4, 0, LedMode::Static, color, 5000, 50);
        assert_eq!(&fixed[4..14], &[0, 1, 100, 50, 0, 0, 0, 0, 0, 0]);
        // As read back from the headset after a cycle write.
        let cycle = led_set_effect_request(0xff, 4, 0, LedMode::Cycle, color, 8000, 255);
        assert_eq!(&cycle[4..14], &[0, 3, 0, 0, 0, 0, 0, 0x1f, 0x40, 100]);
        let off = led_off_request(0xff, 4, 1);
        assert_eq!(&off[4..14], &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn led_state_round_trips() {
        let color = Rgb {
            r: 0x11,
            g: 0x22,
            b: 0x33,
        };
        let sent = led_set_effect_request(0xff, 4, 0, LedMode::Breathing, color, 3000, 80);
        assert_eq!(
            parse_led_state(&sent[4..]),
            Some(LedState {
                mode: LedMode::Breathing,
                color: Some(color),
                speed: Some(3000),
                brightness: Some(80),
            })
        );
        assert_eq!(parse_led_state(&[0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0]), None);
    }

    #[test]
    fn firmware_from_g733_reply() {
        let reply = [0, 0x55, 0x32, 0x20, 0x00, 0x09, 0, 0, 1, 0x0b, 0x1f];
        assert_eq!(parse_firmware(&reply), Some("U2 00.09 (build 0000)".into()));
    }

    #[test]
    fn led_indexed_variant_inserts_effect_index() {
        let req = led_set_effect_indexed_request(
            0xff,
            4,
            1,
            2,
            LedMode::Breathing,
            Rgb { r: 1, g: 2, b: 3 },
            100,
            50,
        );
        assert_eq!(req[4], 1); // zone
        assert_eq!(req[5], 2); // effect_index
        assert_eq!(req[6], 2); // mode
        assert_eq!(&req[7..10], &[1, 2, 3]);
    }

    // ---- onboard profiles 0x8100 ----

    #[test]
    fn onboard_fn_and_modes() {
        assert_eq!(onboard_fn::PROFILES_DESCRIPTION, 0x00);
        assert_eq!(onboard_fn::SET_ONBOARD_MODE, 0x10);
        assert_eq!(onboard_fn::GET_ONBOARD_MODE, 0x20);
        assert_eq!(onboard_fn::SET_CURRENT_PROFILE, 0x30);
        assert_eq!(onboard_fn::GET_CURRENT_PROFILE, 0x40);
        assert_eq!(onboard_fn::MEMORY_READ, 0x50);
        assert_eq!(onboard_fn::MEMORY_ADDR_WRITE, 0x60);
        assert_eq!(onboard_fn::MEMORY_WRITE, 0x70);
        assert_eq!(onboard_fn::MEMORY_WRITE_END, 0x80);
        assert_eq!(onboard_fn::GET_CURRENT_DPI_INDEX, 0xB0);
        assert_eq!(onboard_fn::SET_CURRENT_DPI_INDEX, 0xC0);
        assert_eq!(ONBOARD_MODE_ONBOARD, 1);
        assert_eq!(ONBOARD_MODE_HOST, 2);
        assert_eq!(PROFILE_LEN, 256);
        assert_eq!(PROFILE_DPI_COUNT, 5);
    }

    #[test]
    fn onboard_requests() {
        let (dev, idx) = (1u8, 5u8);
        assert_eq!(
            profiles_description_request(dev, idx),
            [0x10, dev, idx, 0x0a, 0, 0, 0]
        );
        assert_eq!(
            onboard_mode_get_request(dev, idx),
            [0x10, dev, idx, 0x2a, 0, 0, 0]
        );
        assert_eq!(
            onboard_mode_set_request(dev, idx, ONBOARD_MODE_HOST),
            [0x10, dev, idx, 0x1a, ONBOARD_MODE_HOST, 0, 0]
        );
        assert_eq!(
            current_dpi_index_get_request(dev, idx),
            [0x10, dev, idx, 0xba, 0, 0, 0]
        );
        assert_eq!(
            current_dpi_index_set_request(dev, idx, 2),
            [0x10, dev, idx, 0xca, 2, 0, 0]
        );
        // fn 0x50 memory read: sector BE16 + offset BE16
        assert_eq!(
            &memory_read_request(dev, idx, 0x0001, 0x0010)[..8],
            &[0x11, dev, idx, 0x50, 0, 1, 0, 0x10]
        );
        assert_eq!(memory_read_request(dev, idx, 1, 0x10).len(), LONG_LEN);
    }

    #[test]
    fn profiles_description_parse() {
        let mut p = [0u8; 11];
        p[0] = 1; // memory model
        p[1] = 2; // profile format
        p[2] = 3; // macro format
        p[3] = 4; // profile count
        p[4] = 1; // oob
        p[5] = 16; // buttons
        p[6] = 3; // sectors
        p[7] = 0x01; // sector size BE16 = 256
        p[8] = 0x00;
        p[9] = 1; // mechanical layout
        p[10] = 2; // various info
        let d = parse_profiles_description(&p).unwrap();
        assert_eq!(
            d,
            ProfilesDescription {
                memory_model_id: 1,
                profile_format_id: 2,
                macro_format_id: 3,
                profile_count: 4,
                profile_count_oob: 1,
                button_count: 16,
                sector_count: 3,
                sector_size: 256,
                mechanical_layout: 1,
                various_info: 2,
            }
        );
        assert!(parse_profiles_description(&[0u8; 9]).is_none());
    }

    fn sample_profile() -> Vec<u8> {
        let mut b = vec![0u8; PROFILE_LEN];
        b[0] = 1; // report rate ms
        b[1] = 0; // default dpi index
        b[2] = 1; // switched dpi index
        for (i, dpi) in [400u16, 800, 1600, 3200, 6400].iter().enumerate() {
            b[3 + i * 2..3 + i * 2 + 2].copy_from_slice(&dpi.to_le_bytes());
        }
        b[16] = 1; // power mode
        b[17] = 1; // angle snapping
        b[28..30].copy_from_slice(&60u16.to_be_bytes()); // powersave s
        b[30..32].copy_from_slice(&300u16.to_be_bytes()); // poweroff s
        let name = b"Gaming\0";
        b[PROFILE_NAME_OFFSET..PROFILE_NAME_OFFSET + name.len()].copy_from_slice(name);
        let crc = crc_ccitt(&b[..PROFILE_LEN - 2]);
        b[PROFILE_LEN - 2..].copy_from_slice(&crc.to_be_bytes());
        b
    }

    #[test]
    fn parse_onboard_profile_layout() {
        let bytes = sample_profile();
        let p = parse_onboard_profile(&bytes).unwrap();
        assert_eq!(p.report_rate_ms, 1);
        assert_eq!(p.default_dpi_index, 0);
        assert_eq!(p.switched_dpi_index, 1);
        assert_eq!(p.dpi, [400, 800, 1600, 3200, 6400]);
        assert_eq!(p.power_mode, 1);
        assert_eq!(p.angle_snapping, 1);
        assert_eq!(p.powersave_timeout_s, 60);
        assert_eq!(p.poweroff_timeout_s, 300);
        assert_eq!(p.name, "Gaming");
        assert_eq!(p.raw.len(), PROFILE_LEN);
        assert!(parse_onboard_profile(&bytes[..100]).is_none());
    }

    #[test]
    fn profile_name_trim() {
        let mut bytes = sample_profile();
        bytes[PROFILE_NAME_OFFSET..PROFILE_NAME_OFFSET + PROFILE_NAME_LEN].fill(0x20);
        bytes[PROFILE_NAME_OFFSET..PROFILE_NAME_OFFSET + 4].copy_from_slice(b"A\x01\x00 ");
        assert_eq!(parse_onboard_profile(&bytes).unwrap().name, "A");
    }

    #[test]
    fn crc_ccitt_false_vector() {
        assert_eq!(crc_ccitt(b"123456789"), 0x29B1);
    }

    #[test]
    fn keyboard_shortcuts_use_hid_usages_and_validate_input() {
        assert_eq!(keyboard_binding("Ctrl+Shift+A"), Ok([0x80, 2, 3, 4]));
        assert_eq!(keyboard_binding("Alt+F12"), Ok([0x80, 2, 4, 69]));
        assert_eq!(keyboard_binding("0"), Ok([0x80, 2, 0, 39]));
        assert_eq!(keyboard_binding("Ctrl+Shift+K"), Ok([0x80, 2, 3, 14]));
        assert_eq!(keyboard_binding("Ctrl+="), Ok([0x80, 2, 1, 46]));
        assert_eq!(keyboard_binding("Page Up"), Ok([0x80, 2, 0, 75]));
        assert!(keyboard_binding("Ctrl").is_err());
        assert!(keyboard_binding("A+B").is_err());
        assert!(keyboard_binding("F13").is_err());
    }

    #[test]
    fn verify_crc_last_two_be() {
        let bytes = sample_profile();
        assert!(verify_crc(&bytes));
        let mut bad = bytes.clone();
        bad[0] ^= 1;
        assert!(!verify_crc(&bad));
        assert!(!verify_crc(&[0u8; 1]));
        let mut tail_corrupt = sample_profile();
        let last = tail_corrupt.len() - 1;
        tail_corrupt[last] ^= 0xff;
        assert!(!verify_crc(&tail_corrupt));
    }
}
