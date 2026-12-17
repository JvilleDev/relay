//! What Relay does for the user while its window is closed: announce devices
//! and batteries, keep the tray current and act on what is picked there.

use super::*;
use crate::{events, tray};

/// How often the system mute is read while something shows it.
const MUTE_INTERVAL: Duration = Duration::from_secs(1);
/// Offered when the mouse has no stages of its own.
const DPI_FALLBACK: [u16; 4] = [400, 800, 1600, 3200];

impl Relay {
    /// Called from the fastest loop, so menu picks feel immediate.
    pub(super) fn serve_tray(&mut self, cx: &mut Context<Self>) {
        if self.instance.take_reopen() {
            tray::show();
            self.toasts
                .info("already-running", "Relay is already running.");
            cx.notify();
        }
        for command in tray::commands() {
            match command {
                tray::Command::Mute(muted) => self.set_muted(muted, cx),
                tray::Command::Dpi(dpi) => {
                    // The page may not be showing the mouse, so start from what
                    // was last read from it.
                    self.dpi.confirmed = self.mouse_state().and_then(|s| s.dpi);
                    self.apply_dpi(dpi, cx);
                }
                tray::Command::InstallUpdate => self.install_update(cx),
            }
        }
        if self.scanned {
            for notice in self.watcher.observe(&self.devices, Instant::now()) {
                let wanted = match notice.kind {
                    events::Kind::Connection => self.settings.alerts.connection,
                    events::Kind::Battery => self.settings.alerts.battery,
                };
                if wanted {
                    tray::notify(&notice.title, &notice.body);
                }
            }
        }
        self.track_system_mute(cx);
        self.announce_mic();
        let status = self.tray_status();
        if status != self.tray_status {
            tray::set_status(&status);
            self.tray_status = status;
        }
    }

    /// Say on screen when the microphone is muted, and when it is back.
    fn announce_mic(&mut self) {
        let gone = !self.settings.alerts.mute || !self.headset_online();
        let system = self.mic.confirmed.and_then(|l| l.muted);
        // All-zero audio is how the headset says its button muted it.
        let button = match self.mic_signal {
            Some(Signal::Silent { .. }) => Some(true),
            Some(Signal::Live) => Some(false),
            _ => None,
        };
        let muted = if system == Some(true) {
            Some(true)
        } else {
            button
        };
        match events::mic_change(&mut self.mic_muted, muted, gone) {
            Some(true) => tray::flash(tray::Glyph::MicOff, "Microphone muted"),
            Some(false) => tray::flash(tray::Glyph::Mic, "Microphone on"),
            None => {}
        }
    }

    /// The headset button leaves the system mute alone, and the system can mute
    /// without Relay, so both are looked at.
    fn track_system_mute(&mut self, cx: &mut Context<Self>) {
        if !self.headset_online() || self.mic.pending || Instant::now() < self.mute_due {
            return;
        }
        self.mute_due = Instant::now() + MUTE_INTERVAL;
        cx.spawn(async move |this, cx| {
            let level = cx
                .background_executor()
                .spawn(async { audio::level(HEADSET_AUDIO) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(level) = level
                    && !this.mic.pending
                    && this.mic.confirmed != Some(level)
                {
                    this.mic.confirmed = Some(level);
                    this.mic.resync = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn mouse_state(&self) -> Option<&DeviceState> {
        let mouse = self
            .devices
            .iter()
            .find(|d| is_g305(d) && d.connection == Connection::Online)?;
        self.state.get(&mouse.id)
    }

    fn tray_status(&self) -> tray::Status {
        let devices = self
            .devices
            .iter()
            .map(|d| {
                let mut line = d.name.clone();
                match d.connection {
                    Connection::Online => {
                        if let Some(percent) = d.battery_percent {
                            let estimate = if d.battery_estimated { "~" } else { "" };
                            line.push_str(&format!("  ·  {estimate}{percent}%"));
                        }
                        if d.charging == Some(true) {
                            line.push_str("  ·  charging");
                        }
                    }
                    Connection::Offline => line.push_str("  ·  disconnected"),
                    Connection::Unknown => line.push_str("  ·  not responding"),
                }
                line
            })
            .collect();
        let headset = self.headset_online();
        let system_muted = self.mic.confirmed.and_then(|l| l.muted);
        let mouse = self.mouse_state();
        let current_dpi = mouse.and_then(|s| s.dpi);
        let dpi = match mouse.and_then(|s| s.stages.clone()) {
            Some(stages) if !stages.is_empty() => stages,
            _ if current_dpi.is_some() => DPI_FALLBACK.to_vec(),
            _ => Vec::new(),
        };
        tray::Status {
            devices,
            muted: system_muted.filter(|_| headset),
            dpi,
            current_dpi,
            update: self.update.confirmed.clone().flatten(),
            show_buttons: self.settings.alerts.buttons,
        }
    }
}
