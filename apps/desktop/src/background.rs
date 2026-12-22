//! What Relay does for the user while its window is closed: announce devices
//! and batteries, keep the tray current and act on what is picked there.

use super::*;
use crate::{events, tray};

/// How often the system mute is read while something shows it.
const MUTE_INTERVAL: Duration = Duration::from_secs(1);
/// How long the audio is left silent before the headset is asked whether it is
/// still there, and again before believing it is not.
const SILENCE_CHECK: Duration = Duration::from_secs(1);

/// The headset sends all zeros both when its button mutes it and when it is
/// switched off; only the first still answers.
#[derive(Default, PartialEq)]
pub(super) enum Silence {
    #[default]
    Unchecked,
    Checking,
    Muted,
}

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
                match notice.kind {
                    events::Kind::Connection if !self.settings.alerts.connection => {}
                    // Only Windows has the overlay.
                    events::Kind::Connection if cfg!(target_os = "windows") => {
                        let glyph = match notice.device {
                            PeripheralKind::Mouse => tray::Glyph::Mouse,
                            PeripheralKind::Headset => tray::Glyph::Headset,
                        };
                        tray::flash(glyph, &notice.title);
                    }
                    events::Kind::Battery if !self.settings.alerts.battery => {}
                    _ => tray::notify(&notice.title, &notice.body),
                }
            }
        }
        self.track_system_mute(cx);
        self.announce_mic(cx);
        let status = self.tray_status();
        if status != self.tray_status {
            tray::set_status(&status);
            self.tray_status = status;
        }
    }

    /// Say on screen when the microphone is muted, and when it is back.
    fn announce_mic(&mut self, cx: &mut Context<Self>) {
        let gone = !self.settings.alerts.mute || !self.headset_online();
        let system = self.mic.confirmed.and_then(|l| l.muted);
        // All-zero audio is how the headset says its button muted it.
        let silent = matches!(self.mic_signal, Some(Signal::Silent { .. }));
        if gone || !silent {
            self.silence = Silence::Unchecked;
        } else if self.silence == Silence::Unchecked {
            self.check_silence(cx);
        }
        let button = match self.mic_signal {
            Some(Signal::Silent { .. }) => (self.silence == Silence::Muted).then_some(true),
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

    /// Find out what the silence means: still answering is a mute, anything
    /// else is a headset that was switched off.
    fn check_silence(&mut self, cx: &mut Context<Self>) {
        let Some(headset) = self
            .devices
            .iter()
            .find(|d| is_g733(d) && d.connection == Connection::Online)
            .cloned()
        else {
            return;
        };
        self.silence = Silence::Checking;
        cx.spawn(async move |this, cx| {
            let mut answer = (Connection::Unknown, None);
            for _ in 0..2 {
                cx.background_executor().timer(SILENCE_CHECK).await;
                let device = headset.clone();
                answer = cx
                    .background_executor()
                    .spawn(async move { relay_transport::refresh_connection(&device) })
                    .await;
                if answer.0 == Connection::Online {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                // Sound came back while asking.
                if this.silence != Silence::Checking {
                    return;
                }
                if answer.0 == Connection::Online {
                    this.silence = Silence::Muted;
                    return;
                }
                this.silence = Silence::Unchecked;
                if let Some(device) = this.devices.iter_mut().find(|d| d.id == headset.id) {
                    (device.connection, device.status_error) = answer;
                    clear_power(device);
                    this.state.remove(&headset.id);
                    this.state_revision = this.state_revision.wrapping_add(1);
                    this.watcher.confirm_lost(&headset.id, Instant::now());
                    cx.notify();
                }
            });
        })
        .detach();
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
