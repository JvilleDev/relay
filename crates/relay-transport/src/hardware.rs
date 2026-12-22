//! Physical-hardware operations for the two supported peripherals.
//!
//! G305 (mouse, `046d:4074` direct or paired slot 1 on a Logitech receiver)
//! and G733 (headset `046d:0b1f`, vendor interface `ff43/0x0202`). Feature
//! indexes are resolved dynamically via HID++ root feature discovery. Writes
//! are validated against device-reported capabilities and verified with
//! readback where the hardware supports it. No operation is reported
//! successful merely because a local value changed.
use crate::hidpp::{CommandGuard, HidapiTransport, HidppSession};
use relay_logitech::hidpp::{self as h, HidppError, LedMode, Rgb};
use sha2::{Digest, Sha256};

/// Known fallback indexes on G733 firmware if root discovery is unavailable.
/// Solaar captures show 0x8070=4, 0x8300=7 on G733; used only as fallback.
pub mod known_g733 {
    pub const COLOR_LED_EFFECTS: u8 = 4;
    pub const SIDETONE: u8 = 7;
    pub const ADC_MEASUREMENT: u8 = 8;
}

pub const G305_VENDOR: u16 = 0x046d;
pub const G305_PRODUCT: u16 = 0x4074; // direct USB; also "G305" on receiver slot 1
pub const RECEIVER_VENDOR: u16 = 0x046d;
pub const RECEIVER_PRODUCT_LIGHTSPEED: u16 = 0xc53f;
pub const G733_VENDOR: u16 = 0x046d;
pub const G733_PRODUCT: u16 = 0x0b1f;
pub const G733_USAGE_PAGE: u16 = 0xff43;
pub const G733_USAGE: u16 = 0x0202;

fn animated_brightness_valid(mode: LedMode, brightness: u8) -> bool {
    !matches!(mode, LedMode::Breathing | LedMode::Cycle)
        || ((10..=100).contains(&brightness) && brightness % 10 == 0)
}

fn interface_id(d: &hidapi::DeviceInfo) -> String {
    let mut hasher = Sha256::new();
    hasher.update(d.path().to_bytes());
    hasher.update(d.interface_number().to_le_bytes());
    hasher.update(d.usage_page().to_le_bytes());
    hasher.update(d.usage().to_le_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn open_interface(
    predicate: impl Fn(&hidapi::DeviceInfo) -> bool,
) -> Result<(hidapi::HidApi, crate::link::Link), HidppError> {
    let api = crate::hid_api().map_err(HidppError::Transport)?;
    let info = api
        .device_list()
        .find(|d| predicate(d))
        .ok_or_else(|| HidppError::Transport("supported HID interface not found".into()))?;
    let device =
        crate::link::Link::open(&api, info).map_err(|e| HidppError::Transport(e.to_string()))?;
    Ok((api, device))
}

/// Logitech G305 mouse.
pub struct G305 {
    session: HidppSession<HidapiTransport>,
}

impl G305 {
    /// Open the G305: direct `046d:4074` (device 0xff) or paired slot 1 on a
    /// LIGHTSPEED receiver (`046d:c53f` vendor interface, device 1).
    pub fn open() -> Result<Self, HidppError> {
        let guard = CommandGuard::acquire()?;
        // Prefer a directly-attached G305.
        if let Ok((_api, device)) =
            open_interface(|d| d.vendor_id() == G305_VENDOR && d.product_id() == G305_PRODUCT)
        {
            let session =
                HidppSession::new(HidapiTransport::new(device), h::DEVICE_DIRECT).with_guard(guard);
            return Ok(Self { session });
        }
        let (_api, device) = open_interface(|d| {
            d.vendor_id() == RECEIVER_VENDOR
                && d.product_id() == RECEIVER_PRODUCT_LIGHTSPEED
                && d.usage_page() == 0xff00
                && d.usage() == 1
        })?;
        let session =
            HidppSession::new(HidapiTransport::new(device), h::DEVICE_SLOT1).with_guard(guard);
        Ok(Self { session })
    }

    fn session(&mut self) -> &mut HidppSession<HidapiTransport> {
        &mut self.session
    }

    fn dpi_feature(&mut self) -> Result<u8, HidppError> {
        self.session.require_feature(h::feature::ADJUSTABLE_DPI)
    }

    /// Supported DPI range/increments + sensor count, read from the device.
    pub fn dpi_capabilities(&mut self) -> Result<DpiCapabilities, HidppError> {
        let feature = self.dpi_feature()?;
        let s = self.session();
        let count_params = s.exchange(&h::dpi_count_request(s.device_index(), feature))?;
        let sensors = h::parse_dpi_count(&count_params)
            .ok_or_else(|| HidppError::InvalidResponse("malformed sensor count".into()))?;
        let list_params = s.exchange(&h::dpi_list_request(s.device_index(), feature, 0))?;
        let entries = h::parse_dpi_list(&list_params);
        let supported = h::expand_dpi_list(&entries);
        Ok(DpiCapabilities {
            sensors,
            supported,
            entries,
        })
    }

    /// Current + default DPI for sensor 0 (plus active sensor count context).
    pub fn dpi(&mut self) -> Result<h::DpiState, HidppError> {
        let feature = self.dpi_feature()?;
        let s = self.session();
        let params = s.exchange(&h::dpi_get_request(s.device_index(), feature, 0))?;
        h::parse_dpi(&params)
            .ok_or_else(|| HidppError::InvalidResponse("malformed getSensorDpi response".into()))
    }

    /// Set sensor-0 DPI; validate against the device-reported list when
    /// available, then verify with readback. Returns verified current DPI.
    pub fn set_dpi(&mut self, dpi: u16) -> Result<u16, HidppError> {
        if dpi == 0 {
            return Err(HidppError::InvalidResponse("DPI must be nonzero".into()));
        }
        let feature = self.dpi_feature()?;
        // Validate against hardware-reported supported values.
        let s = self.session();
        if let Ok(list_params) = s.exchange(&h::dpi_list_request(s.device_index(), feature, 0)) {
            let supported = h::expand_dpi_list(&h::parse_dpi_list(&list_params));
            if !supported.is_empty() && !supported.contains(&dpi) {
                return Err(HidppError::InvalidResponse(format!(
                    "DPI {dpi} not in device-supported set ({} values, {}..={})",
                    supported.len(),
                    supported.first().copied().unwrap_or(0),
                    supported.last().copied().unwrap_or(0)
                )));
            }
        }
        let s = self.session();
        s.exchange(&h::dpi_set_request(s.device_index(), feature, 0, dpi))?;
        // Readback verification where supported.
        let s = self.session();
        let params = s.exchange(&h::dpi_get_request(s.device_index(), feature, 0))?;
        let state = h::parse_dpi(&params)
            .ok_or_else(|| HidppError::InvalidResponse("malformed readback".into()))?;
        if state.current != dpi {
            return Err(HidppError::InvalidResponse(format!(
                "write verification failed: requested {dpi}, hardware reports {}",
                state.current
            )));
        }
        Ok(state.current)
    }

    /// Set the DPI and keep it in the onboard profile. The working value alone
    /// is lost when the mouse sleeps or is switched off; the profile is not.
    pub fn save_dpi(&mut self, dpi: u16) -> Result<u16, HidppError> {
        // Applies it now and rejects a value the sensor does not have.
        self.set_dpi(dpi)?;
        if self.onboard_info()?.onboard_mode != h::ONBOARD_MODE_ONBOARD {
            return Ok(dpi);
        }
        let mut stage = 0;
        self.edit_profile(|profile| stage = keep_dpi(profile, dpi))?;
        self.set_dpi_stage(stage)?;
        // Writing the profile reloads it, so look again.
        let current = self.dpi()?.current;
        if current != dpi {
            return self.set_dpi(dpi);
        }
        Ok(current)
    }

    fn rate_feature(&mut self) -> Result<u8, HidppError> {
        self.session.require_feature(h::feature::REPORT_RATE)
    }

    /// Supported polling rates in Hz, read from the device.
    pub fn supported_polling_rates(&mut self) -> Result<Vec<u32>, HidppError> {
        let feature = self.rate_feature()?;
        let s = self.session();
        let params = s.exchange(&h::rate_list_request(s.device_index(), feature))?;
        Ok(h::parse_rate_list(&params)
            .iter()
            .filter_map(|ms| h::hz(*ms))
            .collect())
    }

    /// Current polling rate in Hz.
    pub fn polling_rate(&mut self) -> Result<u32, HidppError> {
        let feature = self.rate_feature()?;
        let s = self.session();
        let params = s.exchange(&h::rate_get_request(s.device_index(), feature, 0))?;
        let ms = h::parse_rate(&params)
            .ok_or_else(|| HidppError::InvalidResponse("malformed rate response".into()))?;
        h::hz(ms).ok_or_else(|| HidppError::InvalidResponse("zero rate".into()))
    }

    /// Set polling rate in Hz; validate against supported list; verify readback.
    pub fn set_polling_rate(&mut self, hz_rate: u32) -> Result<u32, HidppError> {
        if hz_rate == 0 || 1000 % hz_rate != 0 {
            return Err(HidppError::InvalidResponse(format!(
                "unsupported polling rate {hz_rate} Hz; rate must divide 1000"
            )));
        }
        let ms = (1000 / hz_rate) as u8;
        let feature = self.rate_feature()?;
        let s = self.session();
        // Validate against hardware-advertised rates.
        if let Ok(params) = s.exchange(&h::rate_list_request(s.device_index(), feature)) {
            let supported: Vec<u32> = h::parse_rate_list(&params)
                .iter()
                .filter_map(|m| h::hz(*m))
                .collect();
            if !supported.is_empty() && !supported.contains(&hz_rate) {
                return Err(HidppError::InvalidResponse(format!(
                    "polling rate {hz_rate} Hz not supported; supported: {supported:?}"
                )));
            }
        }
        // 0x8060 V0 on this hardware rejects a nonzero software id on set
        // (HID++ 0x02); send bare address 0x20 like libratbag.
        // In onboard mode the rate belongs to the profile. Switching to host mode
        // to set it would stop every button assignment from working.
        let onboard_mode_before = {
            let ob = self
                .session
                .feature(h::feature::ONBOARD_PROFILES)
                .ok()
                .flatten();
            match ob {
                Some(of) => {
                    let s = self.session();
                    s.exchange(&h::onboard_mode_get_request(s.device_index(), of))
                        .ok()
                        .and_then(|p| p.first().copied())
                }
                None => None,
            }
        };
        if onboard_mode_before == Some(h::ONBOARD_MODE_ONBOARD) {
            self.edit_profile(|profile| profile[0] = ms)?;
        } else {
            let s = self.session();
            let req = [
                h::REPORT_SHORT,
                s.device_index(),
                feature,
                h::rate_fn::SET,
                ms,
                0,
                0,
            ];
            s.exchange(&req)?;
        }
        let s = self.session();
        let params = s.exchange(&h::rate_get_request(s.device_index(), feature, 0))?;
        let actual_ms = h::parse_rate(&params)
            .ok_or_else(|| HidppError::InvalidResponse("malformed readback".into()))?;
        let actual_hz =
            h::hz(actual_ms).ok_or_else(|| HidppError::InvalidResponse("zero rate".into()))?;
        if actual_hz != hz_rate {
            return Err(HidppError::InvalidResponse(format!(
                "write verification failed: requested {hz_rate} Hz, hardware reports {actual_hz} Hz"
            )));
        }
        Ok(actual_hz)
    }

    // ---- Onboard profiles (0x8100), P1 ----

    fn onboard_feature(&mut self) -> Result<u8, HidppError> {
        self.session.require_feature(h::feature::ONBOARD_PROFILES)
    }

    /// Profile descriptor + raw onboard mode; untested against G305 firmware.
    pub fn onboard_info(&mut self) -> Result<OnboardInfo, HidppError> {
        let feature = self.onboard_feature()?;
        let s = self.session();
        let desc_params =
            s.exchange(&h::profiles_description_request(s.device_index(), feature))?;
        let description = h::parse_profiles_description(&desc_params)
            .ok_or_else(|| HidppError::InvalidResponse("malformed profiles description".into()))?;
        let s = self.session();
        let mode_params = s.exchange(&h::onboard_mode_get_request(s.device_index(), feature))?;
        let mode = mode_params.first().copied().unwrap_or(0);
        let s = self.session();
        let idx_params =
            s.exchange(&h::current_dpi_index_get_request(s.device_index(), feature))?;
        let current_dpi_index = idx_params.first().copied().unwrap_or(0);
        Ok(OnboardInfo {
            description,
            onboard_mode: mode,
            current_dpi_index,
        })
    }

    /// Read a raw onboard profile sector (device sector size). Returns bytes +
    /// CRC-16 validity. Profile-internal field layout varies by profile format;
    /// see docs/DEVICE_SUPPORT.md. Reading past `sector_size-16` errors on G305,
    /// so the final chunk is re-read from `sector_size-16`.
    pub fn onboard_profile_raw(&mut self, sector: u16) -> Result<(Vec<u8>, bool), HidppError> {
        let feature = self.onboard_feature()?;
        let sector_size = {
            let s = self.session();
            match s.exchange(&h::profiles_description_request(s.device_index(), feature)) {
                Ok(p) => h::parse_profiles_description(&p)
                    .map(|d| d.sector_size as usize)
                    .unwrap_or(16),
                Err(_) => 16,
            }
        }
        .max(16);
        let mut bytes = Vec::with_capacity(sector_size);
        let mut offset = 0usize;
        while bytes.len() < sector_size {
            let read_offset = if sector_size - offset < 16 {
                sector_size - 16
            } else {
                offset
            };
            let s = self.session();
            let params = s.exchange(&h::memory_read_request(
                s.device_index(),
                feature,
                sector,
                read_offset as u16,
            ))?;
            if params.is_empty() {
                return Err(HidppError::InvalidResponse("empty profile read".into()));
            }
            let chunk: Vec<u8> = params.iter().copied().take(16).collect();
            if read_offset + chunk.len() > sector_size {
                let need = sector_size.saturating_sub(read_offset);
                bytes.truncate(read_offset);
                bytes.extend_from_slice(&chunk[..need.min(chunk.len())]);
                break;
            }
            bytes.truncate(read_offset);
            bytes.extend_from_slice(&chunk);
            offset = read_offset + chunk.len();
        }
        bytes.truncate(sector_size);
        let crc_ok = h::verify_crc(&bytes);
        Ok((bytes, crc_ok))
    }

    /// Change one binding only when the existing profile directory and profile
    /// both pass their checksums. All other bytes are preserved.
    pub fn set_button_keyboard(
        &mut self,
        button: usize,
        binding: [u8; 4],
    ) -> Result<(), HidppError> {
        let info = self.onboard_info()?;
        if info.description.memory_model_id != 1
            || info.description.profile_format_id != 3
            || button >= usize::from(info.description.button_count)
            || button >= 16
        {
            return Err(HidppError::InvalidResponse(
                "unsupported profile format or button".into(),
            ));
        }
        if info.onboard_mode != h::ONBOARD_MODE_ONBOARD {
            self.set_onboard_mode(true)?;
        }
        let offset = 32 + button * 4;
        self.edit_profile(|profile| profile[offset..offset + 4].copy_from_slice(&binding))
    }

    /// Change bytes of the onboard profile and make the mouse use the result.
    /// Nothing is written when the profile already says so.
    fn edit_profile(&mut self, edit: impl FnOnce(&mut [u8])) -> Result<(), HidppError> {
        let info = self.onboard_info()?;
        if info.description.memory_model_id != 1 || info.description.profile_format_id != 3 {
            return Err(HidppError::InvalidResponse(
                "unsupported profile format".into(),
            ));
        }
        let (directory, valid) = self.onboard_profile_raw(0)?;
        if !valid || directory.len() < 4 || directory[2] == 0 {
            return Err(HidppError::InvalidResponse(
                "Profile directory is missing or has an invalid checksum; no changes were made"
                    .into(),
            ));
        }
        let sector = u16::from_be_bytes([directory[0], directory[1]]);
        if sector != 1 {
            return Err(HidppError::InvalidResponse(
                "Unexpected profile sector; no changes were made".into(),
            ));
        }
        let (mut profile, valid) = self.onboard_profile_raw(sector)?;
        if !valid || profile.len() < 208 {
            return Err(HidppError::InvalidResponse(
                "Profile checksum is invalid; no changes were made".into(),
            ));
        }
        let before = profile.clone();
        edit(&mut profile);
        if profile == before {
            return Ok(());
        }
        let end = profile.len();
        let crc = h::crc_ccitt(&profile[..end - 2]);
        profile[end - 2..].copy_from_slice(&crc.to_be_bytes());
        let feature = self.onboard_feature()?;
        let s = self.session();
        let mut params = [0u8; 16];
        params[..2].copy_from_slice(&sector.to_be_bytes());
        params[4..6].copy_from_slice(&(end as u16).to_be_bytes());
        let mut start = h::long(
            s.device_index(),
            feature,
            h::onboard_fn::MEMORY_ADDR_WRITE,
            params,
        );
        start[3] = h::onboard_fn::MEMORY_ADDR_WRITE;
        s.exchange(&start)?;
        for chunk in profile.chunks(16) {
            let mut request = h::long_from(
                s.device_index(),
                feature,
                h::onboard_fn::MEMORY_WRITE,
                chunk,
            );
            request[3] = h::onboard_fn::MEMORY_WRITE;
            s.exchange(&request)?;
        }
        let mut finish = h::short(
            s.device_index(),
            feature,
            h::onboard_fn::MEMORY_WRITE_END,
            [0; 3],
        );
        finish[3] = h::onboard_fn::MEMORY_WRITE_END;
        s.exchange(&finish)?;
        let (readback, valid) = self.onboard_profile_raw(sector)?;
        if !valid || readback != profile {
            return Err(HidppError::InvalidResponse(
                "Profile readback did not match the requested change".into(),
            ));
        }
        self.reload_profile(sector)
    }

    /// The mouse keeps a working copy of its profile; without this a saved
    /// change only takes effect after switching the mouse off and on.
    fn reload_profile(&mut self, sector: u16) -> Result<(), HidppError> {
        let feature = self.onboard_feature()?;
        let s = self.session();
        let [high, low] = sector.to_be_bytes();
        let request = [
            h::REPORT_SHORT,
            s.device_index(),
            feature,
            h::onboard_fn::SET_CURRENT_PROFILE,
            high,
            low,
            0,
        ];
        if s.exchange(&request).is_err() {
            // Leaving and re-entering onboard mode loads it too.
            self.set_onboard_mode(false)?;
            self.set_onboard_mode(true)?;
        }
        Ok(())
    }

    /// Select active DPI stage (setCurrentDpiIndex). Verified by readback.
    pub fn set_dpi_stage(&mut self, index: u8) -> Result<u8, HidppError> {
        let feature = self.onboard_feature()?;
        let s = self.session();
        s.exchange(&h::current_dpi_index_set_request(
            s.device_index(),
            feature,
            index,
        ))?;
        let s = self.session();
        let params = s.exchange(&h::current_dpi_index_get_request(s.device_index(), feature))?;
        let actual = params
            .first()
            .copied()
            .ok_or_else(|| HidppError::InvalidResponse("malformed dpi index readback".into()))?;
        if actual != index {
            return Err(HidppError::InvalidResponse(format!(
                "write verification failed: requested stage {index}, hardware reports {actual}"
            )));
        }
        Ok(actual)
    }

    /// Switch onboard (1) / host (2) mode.
    pub fn set_onboard_mode(&mut self, onboard: bool) -> Result<(), HidppError> {
        let feature = self.onboard_feature()?;
        let s = self.session();
        let mode = if onboard {
            h::ONBOARD_MODE_ONBOARD
        } else {
            h::ONBOARD_MODE_HOST
        };
        s.exchange(&h::onboard_mode_set_request(
            s.device_index(),
            feature,
            mode,
        ))?;
        Ok(())
    }

    /// Performance mode is unverified on G305: `0x8090` presence is reported,
    /// semantics are not implemented. See docs/DEVICE_SUPPORT.md.
    pub fn mode_status_supported(&mut self) -> Result<bool, HidppError> {
        Ok(self.session.feature(h::feature::MODE_STATUS)?.is_some())
    }
}

/// Make the profile start at `dpi` and return the stage holding it: one that
/// already does, or else the default stage, rewritten.
fn keep_dpi(profile: &mut [u8], dpi: u16) -> u8 {
    let value = dpi.to_le_bytes();
    let stage = (0..5)
        .find(|i| profile[3 + i * 2..5 + i * 2] == value)
        .unwrap_or(usize::from(profile[1]).min(4));
    profile[3 + stage * 2..5 + stage * 2].copy_from_slice(&value);
    profile[1] = stage as u8;
    stage as u8
}

#[cfg(test)]
mod dpi_tests {
    use super::keep_dpi;

    /// Default stage 1 of 400, 800, 1600.
    fn profile() -> [u8; 16] {
        let mut p = [0u8; 16];
        p[1] = 1;
        for (i, dpi) in [400u16, 800, 1600].iter().enumerate() {
            p[3 + i * 2..5 + i * 2].copy_from_slice(&dpi.to_le_bytes());
        }
        p
    }

    #[test]
    fn an_existing_stage_becomes_the_default_and_others_stay() {
        let mut p = profile();
        assert_eq!(keep_dpi(&mut p, 1600), 2);
        let mut expected = profile();
        expected[1] = 2;
        assert_eq!(p, expected);
    }

    #[test]
    fn a_new_value_replaces_the_default_stage() {
        let mut p = profile();
        assert_eq!(keep_dpi(&mut p, 1200), 1);
        assert_eq!(p[5..7], 1200u16.to_le_bytes());
        assert_eq!(
            (p[1], &p[3..5], &p[7..9]),
            (1, &profile()[3..5], &profile()[7..9])
        );
    }
}

/// DPI capability snapshot read from hardware.
#[derive(Clone, Debug)]
pub struct DpiCapabilities {
    pub sensors: u8,
    /// Flattened sorted supported DPI values (device-reported).
    pub supported: Vec<u16>,
    /// Raw list entries incl. range markers.
    pub entries: Vec<h::DpiEntry>,
}

/// Onboard profile status snapshot.
#[derive(Clone, Debug)]
pub struct OnboardInfo {
    pub description: h::ProfilesDescription,
    pub onboard_mode: u8,
    pub current_dpi_index: u8,
}

/// Logitech G733 headset.
pub struct G733 {
    session: HidppSession<HidapiTransport>,
}

impl G733 {
    /// Open the G733 vendor interface (`046d:0b1f`, usage page `ff43`, usage
    /// `0x0202`, device index 0xff).
    pub fn open() -> Result<Self, HidppError> {
        let guard = CommandGuard::acquire()?;
        let (_api, device) = open_interface(|d| {
            d.vendor_id() == G733_VENDOR
                && d.product_id() == G733_PRODUCT
                && d.usage_page() == G733_USAGE_PAGE
                && d.usage() == G733_USAGE
        })?;
        let session = HidppSession::new(HidapiTransport::new(device), h::DEVICE_DIRECT)
            .long_only()
            .with_guard(guard);
        Ok(Self { session })
    }

    /// Cross-check which OS interface id this session would use (for callers
    /// holding ids); `None` if no matching interface exists.
    pub fn interface_id() -> Option<String> {
        let api = crate::hid_api().ok()?;
        api.device_list()
            .find(|d| {
                d.vendor_id() == G733_VENDOR
                    && d.product_id() == G733_PRODUCT
                    && d.usage_page() == G733_USAGE_PAGE
                    && d.usage() == G733_USAGE
            })
            .map(interface_id)
    }

    fn session(&mut self) -> &mut HidppSession<HidapiTransport> {
        &mut self.session
    }

    /// Dynamically discover `feature_id`, falling back to known G733 index.
    fn feature_or_known(&mut self, feature_id: u16, known: u8) -> u8 {
        self.session
            .feature(feature_id)
            .ok()
            .flatten()
            .unwrap_or(known)
    }

    fn sidetone_feature(&mut self) -> u8 {
        self.session
            .feature(h::feature::SIDETONE)
            .ok()
            .flatten()
            .unwrap_or(known_g733::SIDETONE)
    }

    /// Read current hardware sidetone level 0..=100 (`0x8300` fn 0x00).
    pub fn sidetone(&mut self) -> Result<u8, HidppError> {
        let feature = self.sidetone_feature();
        let s = self.session();
        // The G733 ignores short reports, reads included.
        let params = s.exchange(&h::long(s.device_index(), feature, 0x00, [0; 16]))?;
        params
            .first()
            .copied()
            .filter(|v| *v <= 100)
            .ok_or_else(|| HidppError::InvalidResponse("malformed sidetone response".into()))
    }

    /// Native hardware sidetone, level 0..=100; verified with readback when supported.
    pub fn set_sidetone(&mut self, level: u8) -> Result<(), HidppError> {
        let level = level.min(100);
        let feature = self.sidetone_feature();
        let s = self.session();
        // G733 accepts only long reports for sidetone.
        s.exchange(&h::sidetone_set_request_long(
            s.device_index(),
            feature,
            level,
        ))?;
        // Verified readback where the hardware supports it.
        if let Ok(current) = self.sidetone()
            && current != level
        {
            return Err(HidppError::InvalidResponse(format!(
                "write verification failed: requested {level}, hardware reports {current}"
            )));
        }
        Ok(())
    }

    /// Feature present check.
    pub fn sidetone_supported(&mut self) -> bool {
        self.session
            .feature(h::feature::SIDETONE)
            .ok()
            .flatten()
            .is_some()
    }

    fn led_feature(&mut self) -> u8 {
        self.feature_or_known(h::feature::COLOR_LED_EFFECTS, known_g733::COLOR_LED_EFFECTS)
    }

    /// Discover supported lighting zones + effects (HID++ 0x8070 fn 0x00/0x10/0x20).
    pub fn lighting_zones(&mut self) -> Result<Vec<LightingZone>, HidppError> {
        let feature = self.led_feature();
        let s = self.session();
        // Fall back to the G733's two known zones if the count is refused.
        let count_params = match s.exchange(&h::long(
            s.device_index(),
            feature,
            h::LED_COUNT_REQUEST_FN,
            [0; 16],
        )) {
            Ok(p) => p,
            Err(_) => {
                return Ok(vec![
                    LightingZone {
                        index: 0,
                        location: 0x0002,
                        effects: Vec::new(),
                    },
                    LightingZone {
                        index: 1,
                        location: 0x0001,
                        effects: Vec::new(),
                    },
                ]);
            }
        };
        let info = h::parse_led_count(&count_params)
            .ok_or_else(|| HidppError::InvalidResponse("malformed LED count".into()))?;
        let mut zones = Vec::with_capacity(info.count as usize);
        for zone in 0..info.count {
            let s = self.session();
            let zparams = s.exchange(&h::long_from(
                s.device_index(),
                feature,
                h::LED_ZONE_INFO_FN,
                &[zone, 0xff],
            ))?;
            let z = h::parse_led_zone(&zparams)
                .ok_or_else(|| HidppError::InvalidResponse("malformed LED zone info".into()))?;
            let mut effects = Vec::new();
            for e in 0..z.effects {
                let s = self.session();
                // LED effect info fn 0x20 params [zone, effect_index, 0]
                let req =
                    h::long_from(s.device_index(), feature, h::LED_EFFECT_INFO_FN, &[zone, e]);
                if let Ok(p) = s.exchange(&req) {
                    effects.push(LedEffectInfoRaw(p));
                }
            }
            zones.push(LightingZone {
                index: z.index,
                location: z.location,
                effects,
            });
        }
        Ok(zones)
    }

    /// Apply a lighting effect to one zone on physical hardware.
    pub fn set_lighting(
        &mut self,
        zone: u8,
        mode: LedMode,
        color: Rgb,
        speed: u16,
        brightness: u8,
    ) -> Result<(), HidppError> {
        if !animated_brightness_valid(mode, brightness) {
            return Err(HidppError::InvalidResponse(
                "Animated lighting brightness must be 10–100% in 10% steps; use Off to turn lighting off".into(),
            ));
        }
        let feature = self.led_feature();
        let s = self.session();
        let req = h::led_set_effect_request(
            s.device_index(),
            feature,
            zone,
            mode,
            color,
            speed,
            brightness,
        );
        s.exchange(&req)?;
        let wanted = h::parse_led_state(&req[4..]);
        let actual = self.lighting_state(zone)?;
        if wanted != Some(actual) {
            return Err(HidppError::InvalidResponse(format!(
                "write verification failed: zone {zone} reports {actual:?}"
            )));
        }
        Ok(())
    }

    /// What a zone is showing, read from the headset.
    pub fn lighting_state(&mut self, zone: u8) -> Result<h::LedState, HidppError> {
        let params = self.get_lighting_raw(zone)?;
        h::parse_led_state(&params)
            .ok_or_else(|| HidppError::InvalidResponse("unknown lighting effect".into()))
    }

    /// Minutes of inactivity before the headset powers off; 0 = never.
    pub fn power_off_minutes(&mut self) -> Result<u8, HidppError> {
        let feature =
            self.feature_or_known(h::feature::ADC_MEASUREMENT, known_g733::ADC_MEASUREMENT);
        let s = self.session();
        let params = s.exchange(&h::long(
            s.device_index(),
            feature,
            h::power_off_fn::GET,
            [0; 16],
        ))?;
        params
            .first()
            .copied()
            .ok_or_else(|| HidppError::InvalidResponse("malformed power-off response".into()))
    }

    /// Set the inactivity power-off time; returns the value read back.
    pub fn set_power_off_minutes(&mut self, minutes: u8) -> Result<u8, HidppError> {
        let feature =
            self.feature_or_known(h::feature::ADC_MEASUREMENT, known_g733::ADC_MEASUREMENT);
        let s = self.session();
        s.exchange(&h::long_from(
            s.device_index(),
            feature,
            h::power_off_fn::SET,
            &[minutes],
        ))?;
        let actual = self.power_off_minutes()?;
        if actual != minutes {
            return Err(HidppError::InvalidResponse(format!(
                "write verification failed: requested {minutes} min, headset reports {actual}"
            )));
        }
        Ok(actual)
    }

    /// Main firmware version, from DeviceInformation (0x0003).
    pub fn firmware(&mut self) -> Result<String, HidppError> {
        let feature = self
            .session
            .require_feature(h::feature::DEVICE_INFORMATION)?;
        for entity in 0..3 {
            let s = self.session();
            let params = s.exchange(&h::long_from(
                s.device_index(),
                feature,
                h::FIRMWARE_INFO_FN,
                &[entity],
            ))?;
            if let Some(version) = h::parse_firmware(&params) {
                return Ok(version);
            }
        }
        Err(HidppError::InvalidResponse(
            "no main firmware reported".into(),
        ))
    }

    /// Convenience: fixed color on a zone.
    pub fn set_lighting_color(
        &mut self,
        zone: u8,
        color: Rgb,
        brightness: u8,
    ) -> Result<(), HidppError> {
        self.set_lighting(zone, LedMode::Static, color, 0, brightness)
    }

    /// Turn lighting off on a zone.
    pub fn lighting_off(&mut self, zone: u8) -> Result<(), HidppError> {
        self.set_lighting(zone, LedMode::Off, Rgb::default(), 0, 0)
    }

    /// Turn lighting on (fixed cyan) on a zone — matches G733 known-working pattern.
    pub fn lighting_on(&mut self, zone: u8) -> Result<(), HidppError> {
        self.set_lighting(
            zone,
            LedMode::Static,
            Rgb {
                r: 0x00,
                g: 0xb6,
                b: 0xff,
            },
            0,
            100,
        )
    }

    /// Raw getZoneCurrentEffect reply.
    pub fn get_lighting_raw(&mut self, zone: u8) -> Result<Vec<u8>, HidppError> {
        let feature = self.led_feature();
        let s = self.session();
        s.exchange(&h::led_get_effect_request(s.device_index(), feature, zone))
    }

    /// Synchronize: apply same effect to every discovered zone.
    pub fn sync_lighting(
        &mut self,
        mode: LedMode,
        color: Rgb,
        speed: u16,
        brightness: u8,
    ) -> Result<(), HidppError> {
        let zones = self.lighting_zones().map(|z| z.len()).unwrap_or(2);
        let count = if zones == 0 { 2 } else { zones };
        for zone in 0..count as u8 {
            self.set_lighting(zone, mode, color, speed, brightness)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod lighting_tests {
    use super::*;

    #[test]
    fn animated_brightness_matches_g733_hardware_steps() {
        for mode in [LedMode::Breathing, LedMode::Cycle] {
            for value in [10, 20, 50, 70, 100] {
                assert!(animated_brightness_valid(mode, value));
            }
            for value in [0, 1, 5, 25, 99, 101] {
                assert!(!animated_brightness_valid(mode, value));
            }
        }
        assert!(animated_brightness_valid(LedMode::Static, 25));
        assert!(animated_brightness_valid(LedMode::Off, 0));
    }
}

/// One lighting zone.
#[derive(Clone, Debug)]
pub struct LightingZone {
    pub index: u8,
    pub location: u16,
    pub effects: Vec<LedEffectInfoRaw>,
}

/// Raw `LEDEffectInfo` params `[zindex, index, id_hi, id_lo, cap_hi, cap_lo, period_hi, period_lo]`.
#[derive(Clone, Debug)]
pub struct LedEffectInfoRaw(pub Vec<u8>);
