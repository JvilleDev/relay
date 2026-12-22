//! What the user chose, kept on this computer.
//!
//! Much of it lives only in the device's working memory and is gone after a
//! power cycle, so Relay writes it here and applies it again whenever the
//! device shows up. Entries are per model: device ids change with the USB port.

use relay_logitech::hidpp::{HidppError, LedMode, Rgb};
use relay_transport::hardware::{G305, G733};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mouse: Mouse,
    pub headset: Headset,
    pub alerts: Alerts,
}

/// What Relay says while it runs in the tray. Everything is on until switched off.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Alerts {
    pub connection: bool,
    pub battery: bool,
    /// On-screen display of mouse button presses (Windows).
    pub buttons: bool,
    /// On-screen "microphone muted" badge (Windows). Keeps the microphone open.
    pub mute: bool,
}

impl Default for Alerts {
    fn default() -> Self {
        Self {
            connection: true,
            battery: true,
            buttons: true,
            mute: true,
        }
    }
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mouse {
    pub dpi: Option<u16>,
    pub polling: Option<u32>,
    /// Onboard memory on or off, when the user picked one.
    pub onboard: Option<bool>,
    pub buttons: BTreeMap<usize, [u8; 4]>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Headset {
    pub sidetone: Option<u8>,
    pub power_off: Option<u8>,
    /// By lighting zone.
    pub lighting: BTreeMap<u8, Light>,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Light {
    mode: u8,
    color: [u8; 3],
    speed: u16,
    brightness: u8,
}

impl Light {
    pub fn new(mode: LedMode, color: Rgb, speed: u16, brightness: u8) -> Self {
        Self {
            mode: mode as u8,
            color: [color.r, color.g, color.b],
            speed,
            brightness,
        }
    }

    pub fn off() -> Self {
        Self::new(LedMode::Off, Rgb::default(), 0, 0)
    }

    fn mode(&self) -> LedMode {
        match self.mode {
            1 => LedMode::Static,
            2 => LedMode::Breathing,
            3 => LedMode::Cycle,
            4 => LedMode::Wave,
            _ => LedMode::Off,
        }
    }
}

impl Mouse {
    pub fn apply(&self, dev: &mut G305) -> Result<(), HidppError> {
        // Button assignments only work while the mouse runs its own profile.
        if let Some(onboard) = self.onboard.or((!self.buttons.is_empty()).then_some(true)) {
            dev.set_onboard_mode(onboard)?;
        }
        // Unchanged assignments are not written again.
        for (&button, &binding) in &self.buttons {
            dev.set_button_keyboard(button, binding)?;
        }
        if let Some(hz) = self.polling {
            dev.set_polling_rate(hz)?;
        }
        // Last: reloading the profile puts DPI back to the profile's own.
        if let Some(dpi) = self.dpi {
            dev.save_dpi(dpi)?;
        }
        Ok(())
    }
}

impl Headset {
    pub fn apply(&self, dev: &mut G733) -> Result<(), HidppError> {
        if let Some(level) = self.sidetone {
            dev.set_sidetone(level)?;
        }
        if let Some(minutes) = self.power_off {
            dev.set_power_off_minutes(minutes)?;
        }
        for (&zone, light) in &self.lighting {
            match light.mode() {
                LedMode::Off => dev.lighting_off(zone)?,
                mode => {
                    let [r, g, b] = light.color;
                    dev.set_lighting(zone, mode, Rgb { r, g, b }, light.speed, light.brightness)?
                }
            }
        }
        Ok(())
    }
}

pub(super) fn directory() -> Option<PathBuf> {
    let base = if cfg!(target_os = "windows") {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        if cfg!(target_os = "macos") {
            home.join("Library/Application Support")
        } else {
            home.join(".config")
        }
    };
    Some(base.join("Relay"))
}

fn path() -> Option<PathBuf> {
    Some(directory()?.join("settings.json"))
}

impl Settings {
    /// An absent or unreadable file just means nothing has been chosen yet.
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = path().ok_or("No folder to keep settings in")?;
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
            // Replace in one step, so a crash never leaves half a file.
            let temporary = path.with_extension("tmp");
            std::fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
            std::fs::rename(&temporary, &path)
        };
        write().map_err(|e| format!("Could not save your settings: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_survive_a_round_trip_and_old_files_still_load() {
        let mut settings = Settings::default();
        settings.mouse.buttons.insert(3, [0x80, 2, 1, 4]);
        settings.headset.lighting.insert(
            1,
            Light::new(LedMode::Static, Rgb { r: 1, g: 2, b: 3 }, 0, 100),
        );
        let text = serde_json::to_string(&settings).unwrap();
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert!(back.mouse == settings.mouse && back.headset == settings.headset);
        let partial: Settings = serde_json::from_str(r#"{"mouse":{"dpi":800}}"#).unwrap();
        assert_eq!(partial.mouse.dpi, Some(800));
    }
}
