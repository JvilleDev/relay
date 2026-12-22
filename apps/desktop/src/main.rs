// No console window behind the app in Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod background;
mod color;
mod events;
mod instance;
mod settings;
mod toast;
mod tray;
mod ui;
mod update;

use color::Hsv;
use gpui_kit::component::{
    input::{InputEvent, InputState},
    select::{SelectEvent, SelectState},
    slider::{SliderEvent, SliderState},
    *,
};
use gpui_kit::*;
use relay_core::{Connection, Peripheral, PeripheralKind};
use relay_logitech::hidpp::{self as h, HidppError, LedMode, Rgb};
use relay_transport::{
    audio::{self, Level, Monitor, Player, Recording, Signal},
    hardware::{DpiCapabilities, G305, G733, OnboardInfo},
};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

const CONNECTION_INTERVAL: Duration = Duration::from_secs(2);
const BATTERY_INTERVAL: Duration = Duration::from_secs(45);
/// Name macOS gives the headset's audio devices.
const HEADSET_AUDIO: &str = "G733";
/// How often the microphone mute indicator is refreshed.
const MIC_INTERVAL: Duration = Duration::from_millis(100);
/// Pause before retrying a failed microphone open or sidetone read.
const MIC_RETRY: Duration = Duration::from_secs(5);
const STATE_INTERVAL: Duration = Duration::from_millis(750);
const CONFIG_INTERVAL: Duration = Duration::from_secs(10);
const UPDATE_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// Consecutive failed checks before an online device is shown as unreachable.
/// A wireless device misses the odd reply; showing that would make the battery
/// and status flicker.
const MISS_LIMIT: u8 = 3;
/// First onboard profile sector on the G305.
const PROFILE_SECTOR: u16 = 1;
/// Zone 0 stands in for both when the controls are first filled in.
const LIGHTING_ZONE: u8 = 0;
/// Shortest and longest effect period offered, in milliseconds.
const PERIOD_RANGE: (f32, f32) = (1000., 20000.);

const EFFECTS: [(LedMode, &str); 4] = [
    (LedMode::Off, "Off"),
    (LedMode::Static, "Fixed"),
    (LedMode::Breathing, "Breathing"),
    (LedMode::Cycle, "Cycle"),
];

fn clear_power(device: &mut Peripheral) {
    device.battery_percent = None;
    device.battery_estimated = false;
    device.voltage_mv = None;
    device.charging = None;
}

fn is_g733(device: &Peripheral) -> bool {
    device.kind == PeripheralKind::Headset && device.name.eq_ignore_ascii_case("G733")
}

fn is_g305(device: &Peripheral) -> bool {
    device.kind == PeripheralKind::Mouse && device.name.eq_ignore_ascii_case("G305")
}

/// One control's last hardware-confirmed value plus async status.
struct Field<T> {
    /// Last value confirmed by hardware readback / successful write.
    confirmed: Option<T>,
    pending: bool,
    error: Option<String>,
    /// The widget should be reset to `confirmed` on the next render.
    resync: bool,
}

impl<T> Default for Field<T> {
    fn default() -> Self {
        Self {
            confirmed: None,
            pending: false,
            error: None,
            resync: false,
        }
    }
}

impl<T> Field<T> {
    fn start(&mut self) {
        self.pending = true;
        self.error = None;
    }
    fn ok(&mut self, value: T) {
        self.confirmed = Some(value);
        self.pending = false;
        self.error = None;
        self.resync = true;
    }
    fn fail(&mut self, message: String) {
        self.pending = false;
        self.error = Some(message);
        self.resync = true;
    }
    fn finish(&mut self, result: Result<T, String>) {
        match result {
            Ok(value) => self.ok(value),
            Err(error) => self.fail(error),
        }
    }
}

/// Microphone test. The recording only ever lives in memory.
enum MicTest {
    Idle,
    Recording,
    Recorded(Arc<Recording>),
    Playing(Player, Arc<Recording>),
    Failed(String),
}

#[derive(Clone, Copy)]
struct Lighting {
    mode: LedMode,
    color: Rgb,
    speed: u16,
    brightness: u8,
}

/// Last successful hardware observations, keyed by the discovered device ID.
#[derive(Default)]
struct DeviceState {
    dpi: Option<u16>,
    polling: Option<u32>,
    onboard: Option<OnboardInfo>,
    lighting: Option<h::LedState>,
    lighting_zone: u8,
    sidetone: Option<u8>,
    power_off: Option<u8>,
    stages: Option<Vec<u16>>,
    bindings: Option<Vec<[u8; 4]>>,
}

enum Observation {
    Mouse {
        dpi: Option<u16>,
        polling: Option<u32>,
        onboard: Option<OnboardInfo>,
        profile: Option<Vec<u8>>,
    },
    Headset {
        zone: u8,
        lighting: Option<h::LedState>,
        sidetone: Option<u8>,
        power_off: Option<u8>,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Devices,
    Settings,
}

/// Which part of the color picker the pointer is dragging.
#[derive(Clone, Copy, PartialEq)]
enum Pick {
    Square,
    Hue,
}

struct Relay {
    instance: instance::Instance,
    devices: Vec<Peripheral>,
    state: HashMap<String, DeviceState>,
    state_reading: bool,
    state_revision: u64,
    config_due: Instant,
    selected: Option<String>,
    /// Device whose settings were last read from hardware.
    loaded: Option<String>,
    busy: bool,
    full_scan_due: Instant,
    show_scan_progress: bool,
    error: Option<String>,
    toasts: toast::Toasts,
    /// Failed checks in a row, per device that was last seen online.
    misses: HashMap<String, u8>,
    /// Whether Relay is registered to open at login.
    autostart: bool,
    /// What the user chose, applied again whenever a device shows up.
    settings: settings::Settings,
    /// Devices already given their settings since they came online, and the
    /// failed tries for those that have not.
    restored: HashMap<String, u8>,
    restoring: bool,

    /// A first scan has finished, so changes from here on are news.
    scanned: bool,
    watcher: events::Watcher,
    /// What the tray was last told.
    tray_status: tray::Status,
    /// Whether the microphone was last seen muted.
    mic_muted: Option<bool>,
    silence: background::Silence,
    mute_due: Instant,

    page: Page,
    diagnostics: bool,
    active_tab: usize,

    /// Confirmed value: the newer release's tag, if any. Pending while
    /// checking or installing.
    update: Field<Option<String>>,

    // G733.
    /// `None` = every zone.
    zone: Option<u8>,
    lighting_on: bool,
    effect: LedMode,
    lighting: Field<Lighting>,
    brightness_slider: Entity<SliderState>,
    speed_slider: Entity<SliderState>,
    effect_select: Entity<SelectState<Vec<String>>>,
    hsv: Hsv,
    hex_input: Entity<InputState>,
    hex_resync: bool,
    picking: Option<Pick>,
    square_bounds: Bounds<Pixels>,
    hue_bounds: Bounds<Pixels>,
    preview: Option<(Rgb, u8, Arc<RenderImage>)>,
    sidetone: Field<u8>,
    sidetone_slider: Entity<SliderState>,
    power_off: Field<u8>,
    firmware: Option<String>,
    mic: Field<Level>,
    mic_slider: Entity<SliderState>,
    /// Open while the Microphone tab is on screen or sidetone is above zero.
    monitor: Option<Result<Monitor, String>>,
    /// A monitor is being opened in the background.
    monitor_opening: bool,
    /// Earliest next attempt after a failed open.
    monitor_retry: Instant,
    sidetone_retry: Instant,
    mic_signal: Option<Signal>,
    /// Input peak, 0..=1, falling off between readings.
    mic_peak: f32,
    mic_test: MicTest,

    // G305.
    dpi_caps: Field<DpiCapabilities>,
    dpi: Field<u16>,
    dpi_drag: Option<u16>,
    dpi_draft_resync: bool,
    dpi_inflight: Option<u16>,
    dpi_queued: Option<u16>,
    dpi_slider: Entity<SliderState>,
    dpi_input: Entity<InputState>,
    dpi_range_resync: bool,
    dpi_stages: Vec<u16>,
    polling: Field<u32>,
    polling_options: Vec<u32>,
    onboard: Field<OnboardInfo>,
    button_index: usize,
    button_focus: FocusHandle,
    button_capture: bool,
    button_draft: Option<([u8; 4], String)>,
    button_write: Field<()>,
    button_bindings: Vec<[u8; 4]>,

    _subscriptions: Vec<Subscription>,
}

fn slider(cx: &mut Context<Relay>, max: f32, step: f32, value: f32) -> Entity<SliderState> {
    cx.new(|_| {
        SliderState::new()
            .min(0.)
            .max(max)
            .step(step)
            .default_value(value)
    })
}

impl Relay {
    fn new(instance: instance::Instance, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Animated effects are quantized by the G733 to 10% steps; zero has
        // special firmware semantics. The lighting switch handles off.
        let brightness_slider = cx.new(|_| {
            SliderState::new()
                .min(10.)
                .max(100.)
                .step(10.)
                .default_value(75.)
        });
        let speed_slider = cx.new(|_| {
            SliderState::new()
                .min(PERIOD_RANGE.0)
                .max(PERIOD_RANGE.1)
                .step(500.)
                .default_value(5000.)
        });
        let sidetone_slider = slider(cx, 100., 1., 0.);
        let mic_slider = slider(cx, 100., 1., 0.);
        let dpi_slider = cx.new(|_| {
            SliderState::new()
                .min(200.)
                .max(12000.)
                .step(50.)
                .default_value(800.)
        });
        let hsv = Hsv::from_rgb(Rgb {
            r: 0x8b,
            g: 0x5c,
            b: 0xf6,
        });
        let hex_input =
            cx.new(|cx| InputState::new(window, cx).default_value(color::hex(hsv.to_rgb())));
        let dpi_input = cx.new(|cx| InputState::new(window, cx).placeholder("DPI"));
        let button_focus = cx.focus_handle().tab_stop(true);
        let effect_select = cx.new(|cx| {
            SelectState::new(
                EFFECTS.iter().map(|(_, name)| name.to_string()).collect(),
                Some(IndexPath::default().row(2)),
                window,
                cx,
            )
        });

        let mut subs = Vec::new();
        // Sliders write to hardware on release only.
        for lighting_slider in [&brightness_slider, &speed_slider] {
            subs.push(cx.subscribe(
                lighting_slider,
                |this, _, event: &SliderEvent, cx| match event {
                    SliderEvent::Release(_) => this.apply_lighting(cx),
                    _ => cx.notify(),
                },
            ));
        }
        subs.push(cx.subscribe(
            &sidetone_slider,
            |this, _, event: &SliderEvent, cx| match event {
                SliderEvent::Release(v) => this.apply_sidetone(v.end(), cx),
                _ => cx.notify(),
            },
        ));
        subs.push(cx.subscribe(
            &mic_slider,
            |this, _, event: &SliderEvent, cx| match event {
                SliderEvent::Release(v) => {
                    let volume = v.end() / 100.;
                    this.run_audio(cx, move || audio::set_volume(HEADSET_AUDIO, volume));
                }
                _ => cx.notify(),
            },
        ));
        subs.push(cx.subscribe(
            &dpi_slider,
            |this, _, event: &SliderEvent, cx| match event {
                SliderEvent::Change(v) => {
                    let value = v.end().round() as u16;
                    this.dpi_drag = Some(value);
                    this.dpi_draft_resync = true;
                    this.apply_dpi(value, cx);
                }
                SliderEvent::Release(v) => {
                    this.dpi_drag = None;
                    this.dpi_draft_resync = false;
                    this.apply_dpi(v.end().round() as u16, cx);
                }
            },
        ));
        subs.push(
            cx.subscribe(&dpi_input, |this, input, event: &InputEvent, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    match input.read(cx).value().trim().parse::<u16>() {
                        Ok(value) => this.apply_dpi(value, cx),
                        Err(_) => {
                            this.dpi.fail("Enter a whole number".into());
                            cx.notify();
                        }
                    }
                }
            }),
        );
        subs.push(
            cx.subscribe(&hex_input, |this, input, event: &InputEvent, cx| {
                let Some(rgb) = color::parse_hex(&input.read(cx).value()) else {
                    return;
                };
                match event {
                    InputEvent::Change if rgb != this.hsv.to_rgb() => {
                        this.hsv = Hsv::from_rgb(rgb);
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.apply_lighting(cx),
                    _ => {}
                }
            }),
        );
        subs.push(cx.subscribe(
            &effect_select,
            |this, _, event: &SelectEvent<Vec<String>>, cx| {
                let SelectEvent::Confirm(Some(label)) = event else {
                    return;
                };
                if let Some((mode, _)) = EFFECTS.iter().find(|(_, name)| name == label) {
                    this.effect = *mode;
                    this.apply_lighting(cx);
                }
            },
        ));

        let mut relay = Self {
            instance,
            devices: Vec::new(),
            state: HashMap::new(),
            state_reading: false,
            state_revision: 0,
            config_due: Instant::now(),
            selected: None,
            loaded: None,
            busy: false,
            full_scan_due: Instant::now(),
            show_scan_progress: false,
            error: None,
            toasts: toast::Toasts::default(),
            misses: HashMap::new(),
            autostart: autostart::enabled(),
            settings: settings::Settings::load(),
            restored: HashMap::new(),
            restoring: false,
            scanned: false,
            watcher: events::Watcher::default(),
            tray_status: tray::Status::default(),
            mic_muted: None,
            silence: Default::default(),
            mute_due: Instant::now(),
            page: Page::Devices,
            diagnostics: false,
            active_tab: 0,
            update: Field::default(),
            zone: None,
            lighting_on: true,
            effect: LedMode::Breathing,
            lighting: Field::default(),
            brightness_slider,
            speed_slider,
            effect_select,
            hsv,
            hex_input,
            hex_resync: false,
            picking: None,
            square_bounds: Bounds::default(),
            hue_bounds: Bounds::default(),
            preview: None,
            sidetone: Field::default(),
            sidetone_slider,
            power_off: Field::default(),
            firmware: None,
            mic: Field::default(),
            mic_slider,
            monitor: None,
            monitor_opening: false,
            monitor_retry: Instant::now(),
            sidetone_retry: Instant::now(),
            mic_signal: None,
            mic_peak: 0.,
            mic_test: MicTest::Idle,
            dpi_caps: Field::default(),
            dpi: Field::default(),
            dpi_drag: None,
            dpi_draft_resync: false,
            dpi_inflight: None,
            dpi_queued: None,
            dpi_slider,
            dpi_input,
            dpi_range_resync: false,
            dpi_stages: Vec::new(),
            polling: Field::default(),
            polling_options: Vec::new(),
            onboard: Field::default(),
            button_index: 0,
            button_focus,
            button_capture: false,
            button_draft: None,
            button_write: Field::default(),
            button_bindings: Vec::new(),
            _subscriptions: subs,
        };
        relay.request_scan(cx);
        if update::supported() {
            cx.spawn(async move |this, cx| {
                loop {
                    if this.update(cx, |this, cx| this.check_update(cx)).is_err() {
                        break;
                    }
                    cx.background_executor().timer(UPDATE_INTERVAL).await;
                }
            })
            .detach();
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(STATE_INTERVAL).await;
                if this.update(cx, |this, cx| this.refresh_state(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(MIC_INTERVAL).await;
                if this.update(cx, |this, cx| this.watch_mic(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CONNECTION_INTERVAL).await;
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        relay
    }

    // ------------------------------- updates --------------------------------

    fn check_update(&mut self, cx: &mut Context<Self>) {
        if self.update.pending {
            return;
        }
        self.update.start();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { update::check() })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Say so once per release, not at every check.
                if let Ok(Some(tag)) = &result
                    && this.update.confirmed.as_ref() != Some(&Some(tag.clone()))
                    && tray::hidden()
                {
                    tray::notify("Relay update", &format!("{tag} is available"));
                }
                this.update.finish(result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn install_update(&mut self, cx: &mut Context<Self>) {
        let Some(Some(tag)) = self.update.confirmed.clone() else {
            return;
        };
        if self.update.pending {
            return;
        }
        self.update.start();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { update::install(&tag) })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => cx.quit(),
                Err(error) => {
                    this.update.fail(error);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    // ----------------------------- discovery -------------------------------

    fn request_scan(&mut self, cx: &mut Context<Self>) {
        self.show_scan_progress = true;
        self.full_scan_due = Instant::now();
        cx.notify();
        self.refresh(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.restore_settings(cx);
        if self.busy {
            return;
        }
        if Instant::now() >= self.full_scan_due {
            self.scan_devices(cx);
        } else if !self.devices.is_empty() {
            self.check_connections(cx);
        }
    }

    /// Poll hardware in the background; unsuccessful reads never replace the
    /// last confirmed value, and an older read cannot overwrite a write.
    fn refresh_state(&mut self, cx: &mut Context<Self>) {
        if self.state_reading {
            return;
        }
        let devices: Vec<_> = self
            .devices
            .iter()
            .filter(|d| d.connection == Connection::Online && (is_g305(d) || is_g733(d)))
            .map(|d| {
                (
                    d.id.clone(),
                    is_g305(d),
                    if self.selected.as_deref() == Some(&d.id) {
                        self.zone.unwrap_or(LIGHTING_ZONE)
                    } else {
                        LIGHTING_ZONE
                    },
                )
            })
            .collect();
        if devices.is_empty() {
            return;
        }
        let full = Instant::now() >= self.config_due;
        if full {
            self.config_due = Instant::now() + CONFIG_INTERVAL;
        }
        self.state_reading = true;
        let revision = self.state_revision;
        cx.spawn(async move |this, cx| {
            for (id, mouse, zone) in devices {
                if !mouse && !full {
                    continue;
                }
                let observed = cx
                    .background_executor()
                    .spawn(async move {
                        if mouse {
                            G305::open().ok().map(|mut dev| {
                                let dpi = dev.dpi().ok().map(|s| s.current);
                                let polling = full.then(|| dev.polling_rate().ok()).flatten();
                                let onboard = full.then(|| dev.onboard_info().ok()).flatten();
                                let profile = full
                                    .then(|| dev.onboard_profile_raw(PROFILE_SECTOR).ok())
                                    .flatten()
                                    .and_then(|(raw, valid)| valid.then_some(raw));
                                Observation::Mouse {
                                    dpi,
                                    polling,
                                    onboard,
                                    profile,
                                }
                            })
                        } else {
                            G733::open().ok().map(|mut dev| Observation::Headset {
                                zone,
                                lighting: dev.lighting_state(zone).ok(),
                                sidetone: dev.sidetone().ok(),
                                power_off: dev.power_off_minutes().ok(),
                            })
                        }
                    })
                    .await;
                if this
                    .update(cx, |this, cx| {
                        if this.state_revision == revision
                            && this
                                .devices
                                .iter()
                                .any(|d| d.id == id && d.connection == Connection::Online)
                            && let Some(observation) = observed
                        {
                            this.observe_state(&id, observation, cx);
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |this, _| this.state_reading = false);
        })
        .detach();
    }

    fn observe_state(&mut self, id: &str, observation: Observation, cx: &mut Context<Self>) {
        let selected = self.loaded.as_deref() == Some(id) && self.selected.as_deref() == Some(id);
        let state = self.state.entry(id.to_owned()).or_default();
        match observation {
            Observation::Mouse {
                dpi,
                polling,
                onboard,
                profile,
            } => {
                if let Some(value) = dpi {
                    // The DPI button sends nothing to the computer: a change that
                    // Relay did not make is how it shows.
                    let by_relay = selected && self.dpi.confirmed == Some(value);
                    if state.dpi.is_some_and(|old| old != value)
                        && !by_relay
                        && self.settings.alerts.buttons
                    {
                        tray::flash(tray::Glyph::Mouse, &format!("DPI {value}"));
                    }
                    state.dpi = Some(value);
                    if selected
                        && !self.dpi.pending
                        && self.dpi_drag.is_none()
                        && self.dpi.confirmed != Some(value)
                    {
                        self.dpi.ok(value);
                    }
                }
                if let Some(value) = polling {
                    state.polling = Some(value);
                    if selected && !self.polling.pending && self.polling.confirmed != Some(value) {
                        self.polling.ok(value);
                    }
                }
                if let Some(value) = onboard {
                    if selected
                        && !self.onboard.pending
                        && self.onboard.confirmed.as_ref().is_none_or(|old| {
                            old.onboard_mode != value.onboard_mode
                                || old.current_dpi_index != value.current_dpi_index
                        })
                    {
                        self.onboard.ok(value.clone());
                    }
                    state.onboard = Some(value);
                }
                if let Some(raw) = profile {
                    if let Some(profile) = h::parse_onboard_profile(&raw) {
                        let mut stages = profile.dpi.to_vec();
                        stages.retain(|s| {
                            self.dpi_caps
                                .confirmed
                                .as_ref()
                                .is_some_and(|c| c.supported.binary_search(s).is_ok())
                        });
                        if selected && !self.dpi.pending && !stages.is_empty() {
                            self.dpi_stages = stages.clone();
                        }
                        state.stages = Some(stages);
                    }
                    if let Some(bytes) = raw.get(32..56) {
                        let bindings: Vec<_> = bytes
                            .chunks_exact(4)
                            .map(|b| [b[0], b[1], b[2], b[3]])
                            .collect();
                        if selected && !self.button_write.pending && self.button_draft.is_none() {
                            self.button_bindings = bindings.clone();
                        }
                        state.bindings = Some(bindings);
                    }
                }
            }
            Observation::Headset {
                zone,
                lighting,
                sidetone,
                power_off,
            } => {
                let lighting_changed = lighting.is_some()
                    && (state.lighting != lighting || state.lighting_zone != zone);
                if let Some(value) = lighting {
                    state.lighting = Some(value);
                    state.lighting_zone = zone;
                }
                if let Some(value) = sidetone {
                    state.sidetone = Some(value);
                    if selected && !self.sidetone.pending && self.sidetone.confirmed != Some(value)
                    {
                        self.sidetone.ok(value);
                    }
                }
                if let Some(value) = power_off {
                    state.power_off = Some(value);
                    if selected
                        && !self.power_off.pending
                        && self.power_off.confirmed != Some(value)
                    {
                        self.power_off.ok(value);
                    }
                }
                if selected
                    && self.zone.unwrap_or(LIGHTING_ZONE) == zone
                    && lighting_changed
                    && !self.lighting.pending
                    && self.picking.is_none()
                {
                    if let Some(value) = lighting {
                        self.show_lighting(Ok(value), cx);
                    }
                }
            }
        }
        if selected {
            cx.notify();
        }
    }

    fn scan_devices(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { relay_transport::peripherals() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.scanned = true;
                this.show_scan_progress = false;
                match result {
                    Ok(mut devices) => {
                        this.error = None;
                        for device in &mut devices {
                            let seen_online = this.devices.iter().find(|prior| {
                                prior.id == device.id && prior.connection == Connection::Online
                            });
                            match seen_online {
                                Some(prior) if device.connection == Connection::Unknown => {
                                    let misses = this.misses.entry(device.id.clone()).or_insert(0);
                                    *misses += 1;
                                    if *misses < MISS_LIMIT {
                                        *device = prior.clone();
                                    }
                                }
                                _ => {
                                    this.misses.remove(&device.id);
                                }
                            }
                        }
                        for prior in &this.devices {
                            if !devices.iter().any(|d| d.id == prior.id) {
                                let mut missing = prior.clone();
                                if missing.connection != Connection::Offline {
                                    missing.connection = Connection::Unknown;
                                    missing.status_error =
                                        Some("Device was missing from the latest scan.".into());
                                }
                                clear_power(&mut missing);
                                devices.push(missing);
                            }
                        }
                        this.devices = devices;
                    }
                    Err(error) => {
                        let message = error.to_string();
                        for device in &mut this.devices {
                            device.connection = Connection::Unknown;
                            device.status_error = Some(message.clone());
                            clear_power(device);
                        }
                        this.error = Some(message);
                    }
                }
                if this.selected_device().is_none() {
                    this.selected = this.devices.first().map(|d| d.id.clone());
                }
                this.full_scan_due = Instant::now()
                    + if this.devices.is_empty() {
                        CONNECTION_INTERVAL
                    } else {
                        BATTERY_INTERVAL
                    };
                this.restore_settings(cx);
                this.load_if_needed(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn check_connections(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        let devices = self.devices.clone();
        cx.spawn(async move |this, cx| {
            for previous in devices {
                let id = previous.id.clone();
                let (connection, error) = cx
                    .background_executor()
                    .spawn(async move { relay_transport::refresh_connection(&previous) })
                    .await;
                if this
                    .update(cx, |this, cx| {
                        if let Some(device) = this.devices.iter_mut().find(|device| device.id == id)
                        {
                            if connection == Connection::Unknown
                                && device.connection == Connection::Online
                            {
                                let misses = this.misses.entry(id.clone()).or_insert(0);
                                *misses += 1;
                                if *misses < MISS_LIMIT {
                                    return;
                                }
                            } else {
                                this.misses.remove(&id);
                            }
                            if device.connection == connection && device.status_error == error {
                                return;
                            }
                            if connection != Connection::Online {
                                clear_power(device);
                                this.state.remove(&id);
                                this.state_revision = this.state_revision.wrapping_add(1);
                            } else if device.connection != Connection::Online {
                                this.full_scan_due = Instant::now();
                                this.config_due = Instant::now();
                                this.loaded = None;
                            }
                            device.connection = connection;
                            device.status_error = error;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if Instant::now() >= this.full_scan_due {
                    this.scan_devices(cx);
                }
            });
        })
        .detach();
    }

    fn selected_device(&self) -> Option<&Peripheral> {
        self.selected
            .as_ref()
            .and_then(|id| self.devices.iter().find(|d| &d.id == id))
    }

    fn select_device(&mut self, id: String, cx: &mut Context<Self>) {
        self.page = Page::Devices;
        if self.selected.as_ref() != Some(&id) {
            self.selected = Some(id);
            self.active_tab = 0;
        }
        self.loaded = None;
        self.load_if_needed(cx);
        cx.notify();
    }

    fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        cx.notify();
    }

    // --------------------------- hardware runner ---------------------------

    fn run<D, R>(
        &mut self,
        cx: &mut Context<Self>,
        open: fn() -> Result<D, HidppError>,
        op: impl FnOnce(&mut D) -> Result<R, HidppError> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<R, String>, &mut Context<Self>) + 'static,
    ) where
        D: 'static,
        R: Send + 'static,
    {
        self.state_revision = self.state_revision.wrapping_add(1);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut dev = open().map_err(|e| e.to_string())?;
                    op(&mut dev).map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                done(this, result, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Remember a choice that reached the device.
    fn remember(&mut self, change: impl FnOnce(&mut settings::Settings)) {
        change(&mut self.settings);
        let error = self.settings.save().err();
        self.toasts.sync("settings", error.as_deref());
    }

    /// Give each device that just came online the saved settings, one at a time.
    fn restore_settings(&mut self, cx: &mut Context<Self>) {
        const TRIES: u8 = 3;
        const DONE: u8 = u8::MAX;
        let devices = &self.devices;
        self.restored.retain(|id, _| {
            devices
                .iter()
                .any(|d| &d.id == id && d.connection == Connection::Online)
        });
        if self.restoring {
            return;
        }
        let Some(device) = self.devices.iter().find(|d| {
            d.connection == Connection::Online
                && (is_g305(d) || is_g733(d))
                && self.restored.get(&d.id).is_none_or(|&tries| tries < TRIES)
        }) else {
            return;
        };
        let (id, mouse) = (device.id.clone(), is_g305(device));
        let nothing_saved = if mouse {
            self.settings.mouse == settings::Mouse::default()
        } else {
            self.settings.headset == settings::Headset::default()
        };
        if nothing_saved {
            self.restored.insert(id, DONE);
            return;
        }
        self.restoring = true;
        let done = move |this: &mut Self, result: Result<(), String>, cx: &mut Context<Self>| {
            this.restoring = false;
            let tries = this.restored.get(&id).copied().unwrap_or(0);
            let tries = if result.is_ok() { DONE } else { tries + 1 };
            this.restored.insert(id.clone(), tries);
            // The DPI just restored is not a press of the DPI button.
            if let Some(state) = this.state.get_mut(&id) {
                state.dpi = None;
            }
            let error = result
                .err()
                .map(|e| format!("Could not restore your settings: {e}"));
            this.toasts.sync("restore", error.as_deref());
            // Read everything back so the controls show what is applied.
            this.loaded = None;
            this.config_due = Instant::now();
            this.load_if_needed(cx);
        };
        if mouse {
            let saved = self.settings.mouse.clone();
            self.run(cx, G305::open, move |dev| saved.apply(dev), done);
        } else {
            let saved = self.settings.headset.clone();
            self.run(cx, G733::open, move |dev| saved.apply(dev), done);
        }
    }

    fn load_if_needed(&mut self, cx: &mut Context<Self>) {
        let Some(device) = self.selected_device() else {
            return;
        };
        if device.connection != Connection::Online || self.loaded.as_ref() == Some(&device.id) {
            return;
        }
        let (headset, mouse) = (is_g733(device), is_g305(device));
        self.loaded = Some(device.id.clone());
        if headset {
            self.load_g733(cx);
        } else if mouse {
            self.load_g305(cx);
        }
    }

    // -------------------------------- G733 ----------------------------------

    fn load_g733(&mut self, cx: &mut Context<Self>) {
        self.sidetone.start();
        self.lighting.start();
        self.power_off.start();
        self.firmware = None;
        // One session for every read, so the requests don't compete for the device.
        self.run(
            cx,
            G733::open,
            |dev| {
                let text = |e: HidppError| e.to_string();
                Ok((
                    dev.sidetone().map_err(text),
                    dev.lighting_state(LIGHTING_ZONE).map_err(text),
                    dev.power_off_minutes().map_err(text),
                    dev.firmware().ok(),
                ))
            },
            |this, result, cx| match result {
                Ok((sidetone, lighting, power_off, firmware)) => {
                    this.sidetone.finish(sidetone);
                    this.show_lighting(lighting, cx);
                    this.power_off.finish(power_off);
                    this.firmware = firmware;
                }
                Err(e) => {
                    this.loaded = None;
                    this.sidetone.fail(e.clone());
                    this.lighting.fail(e.clone());
                    this.power_off.fail(e);
                }
            },
        );
        self.load_audio(cx);
    }

    /// Put the lighting controls on what the headset reports.
    fn show_lighting(&mut self, state: Result<h::LedState, String>, cx: &mut Context<Self>) {
        let state = match state {
            Ok(state) => state,
            Err(e) => return self.lighting.fail(e),
        };
        self.lighting_on = state.mode != LedMode::Off;
        if !self.lighting_on {
            self.lighting.pending = false;
            return;
        }
        self.effect = state.mode;
        let mut shown = self.current_lighting(cx);
        // A fixed color comes back already dimmed. If it is the one Relay last
        // applied, the controls are right as they are.
        let unchanged = state.mode == LedMode::Static
            && self
                .lighting
                .confirmed
                .is_some_and(|l| Some(l.color.dimmed(l.brightness)) == state.color);
        if unchanged {
            shown = self.lighting.confirmed.unwrap_or(shown);
        } else {
            if let Some(color) = state.color {
                shown.color = color;
                self.hsv = Hsv::from_rgb(color);
                self.hex_resync = true;
            }
            if state.mode == LedMode::Static {
                shown.brightness = 100;
            }
            shown.brightness = state
                .brightness
                .filter(|v| *v > 0 && *v <= 100)
                .unwrap_or(shown.brightness.max(10));
            shown.speed = state
                .speed
                .filter(|v| (PERIOD_RANGE.0 as u16..=PERIOD_RANGE.1 as u16).contains(v))
                .unwrap_or(4000);
        }
        self.lighting.ok(shown);
    }

    fn apply_power_off(&mut self, minutes: u8, cx: &mut Context<Self>) {
        self.power_off.start();
        self.run(
            cx,
            G733::open,
            move |dev| dev.set_power_off_minutes(minutes),
            |this, result, _| {
                if let Ok(minutes) = result {
                    this.remember(|s| s.headset.power_off = Some(minutes));
                }
                this.power_off.finish(result)
            },
        );
        cx.notify();
    }

    // ------------------------------ microphone ------------------------------

    fn load_audio(&mut self, cx: &mut Context<Self>) {
        self.run_audio(cx, || audio::level(HEADSET_AUDIO));
    }

    fn run_audio(
        &mut self,
        cx: &mut Context<Self>,
        op: impl FnOnce() -> Result<Level, String> + Send + 'static,
    ) {
        self.mic.start();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { op() }).await;
            let _ = this.update(cx, |this, cx| {
                this.mic.finish(result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_muted(&mut self, muted: bool, cx: &mut Context<Self>) {
        self.run_audio(cx, move || audio::set_muted(HEADSET_AUDIO, muted));
    }

    fn microphone_visible(&self) -> bool {
        !tray::hidden()
            && self.page == Page::Devices
            && self.selected_device().is_some_and(|d| {
                is_g733(d)
                    && d.connection == Connection::Online
                    && ui::tabs_for(d)
                        .get(self.active_tab)
                        .is_some_and(|(name, _)| *name == "Microphone")
            })
    }

    fn headset_online(&self) -> bool {
        self.devices
            .iter()
            .any(|d| is_g733(d) && d.connection == Connection::Online)
    }

    /// The Microphone tab needs the stream, and so does sidetone: the headset
    /// only plays it while the microphone is in use.
    fn microphone_needed(&self) -> bool {
        self.microphone_visible()
            || (self.headset_online()
                && (self.mute_badge_wanted()
                    || self.sidetone.confirmed.is_some_and(|level| level > 0)))
    }

    /// The headset button is only visible in the audio itself, so the badge
    /// needs the microphone open. Windows only, like the badge.
    fn mute_badge_wanted(&self) -> bool {
        cfg!(target_os = "windows") && self.settings.alerts.mute
    }

    /// Sidetone has to be known even if the headset page is never opened, and
    /// again after a reconnect, since the headset may have changed it.
    fn track_sidetone(&mut self, cx: &mut Context<Self>) {
        if self.sidetone.pending {
            return;
        }
        if !self.headset_online() {
            self.sidetone.confirmed = None;
        } else if self.sidetone.confirmed.is_none() && Instant::now() >= self.sidetone_retry {
            self.sidetone_retry = Instant::now() + MIC_RETRY;
            self.sidetone.start();
            self.run(cx, G733::open, G733::sidetone, |this, result, _| {
                this.sidetone.finish(result)
            });
        }
    }

    /// Keep the microphone open while something needs it.
    fn watch_mic(&mut self, cx: &mut Context<Self>) {
        if tray::should_quit() {
            cx.quit();
            return;
        }
        self.serve_tray(cx);
        self.track_sidetone(cx);
        let visible = self.microphone_visible();
        if !visible {
            // The meter and any test recording belong to the tab.
            if matches!(self.mic_test, MicTest::Recording)
                && let Some(Ok(monitor)) = &self.monitor
            {
                drop(monitor.stop_recording());
            }
            self.mic_peak = 0.;
            self.mic_test = MicTest::Idle;
        }
        if !self.microphone_needed() {
            self.monitor = None;
            self.mic_signal = None;
            return;
        }
        match &self.monitor {
            None => return self.open_monitor(cx),
            Some(Err(_)) if Instant::now() >= self.monitor_retry => {
                return self.open_monitor(cx);
            }
            _ => {}
        }
        let monitor = self.monitor.as_ref().and_then(|m| m.as_ref().ok());
        if !visible {
            // The badge follows the signal with the tab closed.
            self.mic_signal = monitor.map(Monitor::signal);
            return;
        }
        let signal = monitor.map(Monitor::signal);
        let peak = monitor
            .map_or(0., Monitor::take_peak)
            .max(self.mic_peak * 0.7);
        let peak = if peak < 0.001 { 0. } else { peak };
        let changed = signal != self.mic_signal || (peak - self.mic_peak).abs() > 0.0005;
        self.mic_signal = signal;
        self.mic_peak = peak;
        let advance = match &self.mic_test {
            MicTest::Recording => {
                monitor.is_some_and(|m| m.recorded_seconds() >= audio::MAX_RECORDING_SECONDS)
            }
            MicTest::Playing(player, _) => player.finished(),
            _ => false,
        };
        if advance {
            self.advance_mic_test(cx);
        } else if changed || matches!(self.mic_test, MicTest::Recording) {
            cx.notify();
        }
    }

    /// Opening the microphone blocks while macOS asks for permission, so it
    /// happens off the UI thread.
    fn open_monitor(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.monitor_opening, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let monitor = cx
                .background_executor()
                .spawn(async { Monitor::start(HEADSET_AUDIO) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.monitor_opening = false;
                this.monitor_retry = Instant::now() + MIC_RETRY;
                if this.microphone_needed() {
                    this.monitor = Some(monitor);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The test button: record, stop, play back, and play again.
    fn advance_mic_test(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(monitor)) = &self.monitor else {
            return;
        };
        self.mic_test = match std::mem::replace(&mut self.mic_test, MicTest::Idle) {
            MicTest::Idle | MicTest::Failed(_) => {
                monitor.start_recording();
                MicTest::Recording
            }
            MicTest::Recording => {
                let recording = Arc::new(monitor.stop_recording());
                if recording.is_silent() {
                    MicTest::Failed("Nothing was picked up. Is the microphone muted?".into())
                } else {
                    MicTest::Recorded(recording)
                }
            }
            MicTest::Recorded(recording) => match Player::start(HEADSET_AUDIO, &recording) {
                Ok(player) => MicTest::Playing(player, recording),
                Err(e) => MicTest::Failed(e),
            },
            MicTest::Playing(_, recording) => MicTest::Recorded(recording),
        };
        cx.notify();
    }

    /// Drop the recording and go back to the start.
    fn discard_mic_test(&mut self, cx: &mut Context<Self>) {
        self.mic_test = MicTest::Idle;
        cx.notify();
    }

    fn current_lighting(&self, cx: &App) -> Lighting {
        Lighting {
            mode: self.effect,
            color: self.hsv.to_rgb(),
            speed: self.speed_slider.read(cx).value().end().round() as u16,
            brightness: self.brightness_slider.read(cx).value().end().round() as u8,
        }
    }

    fn apply_lighting(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if !self.lighting_on {
            return;
        }
        self.lighting.start();
        let l = self.current_lighting(cx);
        let zone = self.zone;
        self.run(
            cx,
            G733::open,
            move |dev| match zone {
                Some(zone) => dev.set_lighting(zone, l.mode, l.color, l.speed, l.brightness),
                None => dev.sync_lighting(l.mode, l.color, l.speed, l.brightness),
            },
            move |this, result, cx| {
                if result.is_ok() {
                    let light = settings::Light::new(l.mode, l.color, l.speed, l.brightness);
                    this.remember_light(zone, light);
                }
                this.lighting.finish(result.map(|()| l));
                this.restore_lighting(cx);
            },
        );
    }

    fn remember_light(&mut self, zone: Option<u8>, light: settings::Light) {
        self.remember(|s| {
            for zone in zone.map_or(vec![0, 1], |zone| vec![zone]) {
                s.headset.lighting.insert(zone, light);
            }
        });
    }

    /// After a failed write, put the controls back on the last applied values.
    fn restore_lighting(&mut self, cx: &mut Context<Self>) {
        if self.lighting.error.is_none() {
            return;
        }
        if let Some(last) = self.lighting.confirmed {
            self.effect = last.mode;
            self.hsv = Hsv::from_rgb(last.color);
            self.hex_resync = true;
        }
        cx.notify();
    }

    fn set_lighting_on(&mut self, on: bool, cx: &mut Context<Self>) {
        let previous = self.lighting_on;
        self.lighting_on = on;
        if on {
            self.apply_lighting(cx);
            return;
        }
        self.lighting.start();
        let zone = self.zone;
        self.run(
            cx,
            G733::open,
            move |dev| match zone {
                Some(zone) => dev.lighting_off(zone),
                None => {
                    dev.lighting_off(0)?;
                    dev.lighting_off(1)
                }
            },
            move |this, result, _| match result {
                Ok(()) => {
                    this.lighting.pending = false;
                    this.remember_light(zone, settings::Light::off());
                }
                Err(e) => {
                    this.lighting_on = previous;
                    this.lighting.fail(e);
                }
            },
        );
        cx.notify();
    }

    fn set_color(&mut self, hsv: Hsv, cx: &mut Context<Self>) {
        self.hsv = hsv;
        self.hex_resync = true;
        cx.notify();
    }

    fn pick_at(&mut self, pick: Pick, position: Point<Pixels>, cx: &mut Context<Self>) {
        let bounds = match pick {
            Pick::Square => self.square_bounds,
            Pick::Hue => self.hue_bounds,
        };
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return;
        }
        let x = ((position.x - bounds.origin.x) / bounds.size.width).clamp(0., 1.);
        let y = ((position.y - bounds.origin.y) / bounds.size.height).clamp(0., 1.);
        let mut hsv = self.hsv;
        match pick {
            Pick::Square => {
                hsv.s = x;
                hsv.v = 1. - y;
            }
            // 0.999 keeps the marker at the bottom instead of wrapping to red.
            Pick::Hue => hsv.h = y.min(0.999),
        }
        self.picking = Some(pick);
        self.set_color(hsv, cx);
    }

    fn finish_pick(&mut self, cx: &mut Context<Self>) {
        if self.picking.take().is_some() {
            self.apply_lighting(cx);
        }
    }

    fn apply_sidetone(&mut self, value: f32, cx: &mut Context<Self>) {
        let level = value.round().clamp(0., 100.) as u8;
        self.sidetone.start();
        self.run(
            cx,
            G733::open,
            move |dev| dev.set_sidetone(level).map(|()| level),
            |this, result, _| {
                if let Ok(level) = result {
                    this.remember(|s| s.headset.sidetone = Some(level));
                }
                this.sidetone.finish(result)
            },
        );
    }

    // -------------------------------- G305 ----------------------------------

    fn assign_button(&mut self, cx: &mut Context<Self>) {
        let Some((binding, _)) = self.button_draft.clone() else {
            return;
        };
        self.button_capture = false;
        let button = self.button_index;
        self.button_write.start();
        let dpi = self.settings.mouse.dpi;
        self.run(
            cx,
            G305::open,
            move |dev| {
                dev.set_button_keyboard(button, binding)?;
                // Reloading the profile put DPI back to the profile's own.
                if let Some(dpi) = dpi {
                    dev.set_dpi(dpi)?;
                }
                dev.onboard_info()
            },
            move |this, result, _| {
                if let Ok(onboard) = &result {
                    if let Some(value) = this.button_bindings.get_mut(button) {
                        *value = binding;
                    }
                    this.onboard.ok(onboard.clone());
                    this.remember(|s| {
                        s.mouse.onboard = Some(true);
                        s.mouse.buttons.insert(button, binding);
                    });
                    this.button_draft = None;
                    this.toasts.success("button-saved", "Saved to the mouse.");
                }
                this.button_write.finish(result.map(|_| ()))
            },
        );
        cx.notify();
    }

    fn capture_button_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) {
        if !self.button_capture {
            return;
        }
        let mut parts = Vec::new();
        if key.modifiers.control {
            parts.push("Ctrl".to_string());
        }
        if key.modifiers.shift {
            parts.push("Shift".to_string());
        }
        if key.modifiers.alt {
            parts.push("Alt".to_string());
        }
        if key.modifiers.platform {
            parts.push(
                if cfg!(target_os = "macos") {
                    "Cmd"
                } else {
                    "Win"
                }
                .to_string(),
            );
        }
        if key.modifiers.function {
            self.button_write
                .fail("The Fn key cannot be assigned by this mouse".into());
            cx.notify();
            return;
        }
        let name = match key.key.as_str() {
            "return" => "enter",
            "pageup" => "page up",
            "pagedown" => "page down",
            other => other,
        };
        parts.push(if name.len() == 1 || name.starts_with('f') {
            name.to_ascii_uppercase()
        } else {
            name.to_string()
        });
        let label = parts.join("+");
        match h::keyboard_binding(&label) {
            Ok(binding) => {
                self.button_draft = Some((binding, label));
                self.button_capture = false;
                self.button_write.error = None;
            }
            Err(_) => {
                self.button_write.fail(format!(
                    "The key ‘{}’ is not supported by this mouse",
                    key.key
                ));
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn load_g305(&mut self, cx: &mut Context<Self>) {
        self.dpi_caps.start();
        self.dpi.start();
        self.polling.start();
        self.onboard.start();
        // One session for every read, so the requests don't compete for the device.
        self.run(
            cx,
            G305::open,
            |dev| {
                let text = |e: HidppError| e.to_string();
                let profile = dev
                    .onboard_profile_raw(PROFILE_SECTOR)
                    .ok()
                    .and_then(|(raw, valid)| valid.then_some(raw));
                let stages = profile
                    .as_deref()
                    .and_then(h::parse_onboard_profile)
                    .map(|p| p.dpi.to_vec())
                    .unwrap_or_default();
                let bindings = profile
                    .as_deref()
                    .and_then(|p| p.get(32..56))
                    .map(|bytes| {
                        bytes
                            .chunks_exact(4)
                            .map(|b| [b[0], b[1], b[2], b[3]])
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                Ok((
                    dev.dpi_capabilities().map_err(text),
                    dev.dpi().map(|s| s.current).map_err(text),
                    dev.supported_polling_rates().unwrap_or_default(),
                    dev.polling_rate().map_err(text),
                    dev.onboard_info().map_err(text),
                    stages,
                    bindings,
                ))
            },
            |this, result, _| match result {
                Ok((caps, dpi, mut rates, rate, onboard, mut stages, bindings)) => {
                    rates.sort_unstable();
                    rates.dedup();
                    // Keep only stages the sensor says it supports.
                    stages.retain(|s| {
                        caps.as_ref()
                            .is_ok_and(|c| c.supported.binary_search(s).is_ok())
                    });
                    this.dpi_range_resync = caps.is_ok();
                    this.dpi_caps.finish(caps);
                    this.dpi.finish(dpi);
                    this.polling_options = rates;
                    this.polling.finish(rate);
                    this.onboard.finish(onboard);
                    this.dpi_stages = stages;
                    this.button_bindings = bindings;
                }
                Err(e) => {
                    this.loaded = None;
                    this.dpi_caps.fail(e.clone());
                    this.dpi.fail(e.clone());
                    this.polling.fail(e.clone());
                    this.onboard.fail(e);
                }
            },
        );
    }

    fn dpi_bounds(&self) -> (u16, u16) {
        self.dpi_caps
            .confirmed
            .as_ref()
            .and_then(|c| Some((*c.supported.first()?, *c.supported.last()?)))
            .unwrap_or((200, 12000))
    }

    fn apply_dpi(&mut self, requested: u16, cx: &mut Context<Self>) {
        if let Some(inflight) = self.dpi_inflight {
            self.dpi_queued = (requested != inflight).then_some(requested);
            cx.notify();
            return;
        }
        if self.dpi.confirmed == Some(requested) {
            self.dpi.resync = self.dpi_drag.is_none();
            cx.notify();
            return;
        }
        self.dpi_inflight = Some(requested);
        self.dpi.start();
        self.run(
            cx,
            G305::open,
            move |dev| dev.save_dpi(requested),
            |this, result, cx| {
                this.dpi_inflight = None;
                if let Ok(dpi) = result {
                    this.remember(|s| s.mouse.dpi = Some(dpi));
                }
                this.dpi.finish(result);
                if let Some(next) = this.dpi_queued.take() {
                    this.apply_dpi(next, cx);
                }
            },
        );
        cx.notify();
    }

    fn apply_polling_rate(&mut self, hz: u32, cx: &mut Context<Self>) {
        self.polling.start();
        let dpi = self.settings.mouse.dpi;
        self.run(
            cx,
            G305::open,
            move |dev| {
                let rate = dev.set_polling_rate(hz)?;
                if let Some(dpi) = dpi {
                    dev.set_dpi(dpi)?;
                }
                Ok((rate, dev.onboard_info().map_err(|e| e.to_string())))
            },
            |this, result, _| match result {
                Ok((rate, onboard)) => {
                    this.polling.ok(rate);
                    this.remember(|s| s.mouse.polling = Some(rate));
                    this.onboard.finish(onboard);
                }
                Err(e) => this.polling.fail(e),
            },
        );
        cx.notify();
    }

    fn set_onboard_mode(&mut self, onboard: bool, cx: &mut Context<Self>) {
        self.onboard.start();
        self.run(
            cx,
            G305::open,
            move |dev| {
                dev.set_onboard_mode(onboard)?;
                dev.onboard_info()
            },
            move |this, result, _| {
                if result.is_ok() {
                    this.remember(|s| s.mouse.onboard = Some(onboard));
                }
                this.onboard.finish(result)
            },
        );
        cx.notify();
    }

    // ---------------------------- widget sync ------------------------------

    /// Push hardware results into widgets; needs a `Window`, so runs in render.
    /// Turn every control's error into a toast. Nothing about a failure is
    /// drawn in the page, so the layout never shifts when one appears.
    fn sync_toasts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fields: [(&str, &Option<String>); 9] = [
            ("lighting", &self.lighting.error),
            ("mic-level", &self.mic.error),
            ("sidetone", &self.sidetone.error),
            ("power-off", &self.power_off.error),
            ("onboard", &self.onboard.error),
            ("button-write", &self.button_write.error),
            ("dpi", &self.dpi.error),
            ("polling", &self.polling.error),
            ("update", &self.update.error),
        ];
        for (key, error) in fields {
            self.toasts.sync(key, error.as_deref());
        }
        self.toasts.sync("scan", self.error.as_deref());
        let mic_error = match &self.mic_test {
            MicTest::Failed(e) => Some(e.as_str()),
            _ => None,
        };
        self.toasts.sync("mic-test", mic_error);
        for device in &self.devices {
            self.toasts.sync(
                format!("device:{}", device.id),
                device.status_error.as_deref(),
            );
        }
        self.toasts.flush(window, cx);
    }

    fn sync_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.dpi_range_resync) {
            let (min, max) = self.dpi_bounds();
            let current = self.dpi.confirmed.unwrap_or(min);
            self.dpi_slider.update(cx, |slider, cx| {
                *slider = SliderState::new()
                    .min(min as f32)
                    .max(max as f32)
                    .step(50.)
                    .default_value(current as f32);
                cx.notify();
            });
        }
        if std::mem::take(&mut self.dpi.resync)
            && let Some(dpi) = self.dpi.confirmed
            && self.dpi_drag.is_none()
        {
            self.dpi_slider
                .update(cx, |s, cx| s.set_value(dpi as f32, window, cx));
            self.dpi_input
                .update(cx, |i, cx| i.set_value(dpi.to_string(), window, cx));
        }
        if std::mem::take(&mut self.dpi_draft_resync)
            && let Some(dpi) = self.dpi_drag
        {
            self.dpi_input
                .update(cx, |i, cx| i.set_value(dpi.to_string(), window, cx));
        }
        if std::mem::take(&mut self.sidetone.resync)
            && let Some(level) = self.sidetone.confirmed
        {
            self.sidetone_slider
                .update(cx, |s, cx| s.set_value(level as f32, window, cx));
        }
        if std::mem::take(&mut self.mic.resync)
            && let Some(level) = self.mic.confirmed
        {
            self.mic_slider
                .update(cx, |s, cx| s.set_value(level.volume * 100., window, cx));
        }
        if std::mem::take(&mut self.lighting.resync)
            && let Some(l) = self.lighting.confirmed
        {
            self.brightness_slider
                .update(cx, |s, cx| s.set_value(l.brightness as f32, window, cx));
            self.speed_slider
                .update(cx, |s, cx| s.set_value(l.speed as f32, window, cx));
            if let Some(row) = EFFECTS.iter().position(|(mode, _)| *mode == self.effect) {
                self.effect_select.update(cx, |s, cx| {
                    s.set_selected_index(Some(IndexPath::default().row(row)), window, cx)
                });
            }
        }
        if std::mem::take(&mut self.hex_resync) {
            let text = color::hex(self.hsv.to_rgb());
            self.hex_input
                .update(cx, |i, cx| i.set_value(text, window, cx));
        }
        let rgb = self.hsv.to_rgb();
        let brightness = if self.lighting_on && self.effect != LedMode::Off {
            self.brightness_slider.read(cx).value().end().round() as u8
        } else {
            0
        };
        if self
            .preview
            .as_ref()
            .is_none_or(|(c, b, _)| (*c, *b) != (rgb, brightness))
        {
            let image = color::headset_preview(rgb, brightness as f32 / 100.);
            if let Some((_, _, old)) = self.preview.replace((rgb, brightness, image)) {
                cx.drop_image(old, Some(window));
            }
        }
    }
}

/// Align the component library's palette with Relay's.
fn apply_theme(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    let accent: Hsla = rgb(ui::ACCENT).into();
    // `update` also refreshes the tokens that sliders and switches paint from.
    Theme::update(cx, |theme| {
        theme.colors.primary = accent;
        theme.colors.ring = accent;
        theme.colors.caret = accent;
        theme.colors.slider_bar = accent;
        theme.colors.slider_thumb = rgb(0xffffff).into();
        theme.colors.switch_thumb = rgb(0xffffff).into();
        theme.colors.background = rgb(ui::BG).into();
        theme.colors.foreground = rgb(ui::TEXT).into();
        theme.colors.border = rgb(ui::RULE).into();
        theme.colors.input = rgb(ui::RULE).into();
        theme.colors.popover = rgb(ui::CARD).into();
    });
}

fn main() {
    // Update without opening the window.
    if std::env::args().any(|arg| arg == "--update") {
        let result = update::check().and_then(|tag| match tag {
            Some(tag) => update::install(&tag).map(|()| format!("Updating to {tag}")),
            None => Ok(format!("Relay v{} is up to date", update::CURRENT)),
        });
        match result {
            Ok(message) => println!("{message}"),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return;
    }
    let hidden = std::env::args().any(|arg| arg == autostart::HIDDEN_FLAG);
    let instance = match instance::Instance::acquire(hidden) {
        Ok(Some(instance)) => instance,
        Ok(None) => return,
        Err(error) => {
            eprintln!("Could not lock Relay: {error}");
            std::process::exit(1);
        }
    };
    let app = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);
    #[cfg(target_os = "macos")]
    app.on_reopen(|_| instance::request_reopen());
    app.run(move |cx| {
        #[cfg(target_os = "windows")]
        cx.set_app_identity("dev.jville.relay", "Relay");
        gpui_kit::init(cx);
        apply_theme(cx);
        let in_tray = tray::install();
        let start_hidden = hidden && in_tray;
        let options = WindowOptions {
            show: !start_hidden,
            focus: !start_hidden,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1380.), px(780.)),
                cx,
            ))),
            window_min_size: Some(size(px(980.), px(600.))),
            titlebar: Some(TitlebarOptions {
                title: Some("Relay".into()),
                // Only macOS keeps its window buttons without a title bar.
                appears_transparent: cfg!(target_os = "macos"),
                traffic_light_position: Some(point(px(18.), px(18.))),
            }),
            ..Default::default()
        };
        if let Err(error) = gpui_kit::open_window(options, cx, move |window, cx| {
            if in_tray {
                // Closing only hides: sidetone and the rest keep running.
                window.on_window_should_close(cx, |_, cx| {
                    cx.defer(|_| tray::hide());
                    false
                });
            }
            cx.new(|cx| Relay::new(instance, window, cx))
        }) {
            eprintln!("Could not open Relay window: {error}");
        }
        if start_hidden {
            // Tray icon only: no Dock or taskbar entry either.
            cx.defer(|_| tray::hide());
        }
    });
}
