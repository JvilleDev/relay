//! Views: sidebar, device hero, tabs and per-tab cards.

use crate::{MicTest, Page, Pick, Relay, color, color::Hsv, is_g305, is_g733};
use gpui_kit::component::{input::Input, select::Select, slider::Slider, switch::Switch, *};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use relay_core::{Connection, Peripheral, PeripheralKind};
use relay_logitech::hidpp::{LedMode, ONBOARD_MODE_ONBOARD};
use relay_transport::audio::{MAX_RECORDING_SECONDS, Signal};
use std::sync::{Arc, LazyLock};

pub const BG: u32 = 0x121316;
pub const CARD: u32 = 0x17181c;
pub const TEXT: u32 = 0xf2f2f6;
pub const RULE: u32 = 0x2b2d34;
pub const ACCENT: u32 = 0x4fe3ea;
const SIDEBAR: u32 = 0x1a1b1f;
const RAISED: u32 = 0x25272e;
const SELECTED: u32 = 0x14363b;
const MUTED: u32 = 0x9a9ca6;
const GREEN: u32 = 0x4fd67a;
const RED: u32 = 0xff8a8a;
const SIDEBAR_W: f32 = 248.;
/// Widest a page's content gets, however large the window is.
const PAGE_MAX_W: f32 = 1500.;
/// Tallest the device photo column gets.
const HERO_MAX_H: f32 = 700.;

// G305 profile order follows Logitech's six physical controls.
const G305_BUTTONS: [(&str, f32, f32); 6] = [
    ("Primary click", 0.40, 0.255),
    ("Secondary click", 0.60, 0.255),
    ("Wheel click", 0.50, 0.215),
    // Profile order is G4 (back) then G5 (forward): rear button first.
    ("Rear side", 0.31, 0.54),
    ("Front side", 0.31, 0.40),
    ("DPI button", 0.50, 0.365),
];

const SWATCHES: [u32; 8] = [
    0x8b5cf6, 0x5ce1ff, 0x4cc9f0, 0x10d9a0, 0xffe135, 0xffa526, 0xff7aa8, 0xffffff,
];

macro_rules! png {
    ($path:literal) => {
        LazyLock::new(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!($path).to_vec(),
            ))
        })
    };
}
static LOGO: LazyLock<Arc<Image>> = png!("../assets/logo.png");
static HEADSET: LazyLock<Arc<Image>> = png!("../assets/g733_hero.png");
static MOUSE: LazyLock<Arc<Image>> = png!("../assets/g305_hero.png");
// G305 product image: https://computerspace.in/products/logitech-g305-lightspeed-wireless-mouse
static MOUSE_TOP: LazyLock<Arc<Image>> = png!("../assets/g305_top.png");

/// Drag payload for the color picker.
struct PickDrag(Pick);

// ------------------------------- primitives ---------------------------------

fn glyph(path: &'static str, size: f32, color: u32) -> Icon {
    Icon::default()
        .path(path)
        .size(px(size))
        .text_color(rgb(color))
}

fn muted(text: impl Into<SharedString>) -> Div {
    div().text_sm().text_color(rgb(MUTED)).child(text.into())
}

fn title(text: &'static str) -> Div {
    div()
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

fn card() -> Div {
    div()
        .v_flex()
        .gap_3()
        .p(px(18.))
        .rounded(px(12.))
        .border_1()
        .border_color(rgb(RULE))
        .bg(rgb(CARD))
}

/// A selectable button in a segmented row.
fn chip(id: impl Into<SharedString>, selected: bool, enabled: bool) -> Stateful<Div> {
    let chip = div()
        .id(ElementId::Name(id.into()))
        .h_flex()
        .justify_center()
        .items_center()
        .gap_2()
        .h(px(38.))
        .px_3()
        .rounded(px(9.))
        .border_1()
        .border_color(rgb(if selected { ACCENT } else { RULE }))
        .bg(rgb(if selected { SELECTED } else { CARD }))
        .text_sm();
    if enabled {
        chip.cursor_pointer().hover(|s| s.border_color(rgb(ACCENT)))
    } else {
        chip.opacity(0.45)
    }
}

fn slider_row(label: &'static str, value: String, slider: Slider) -> Div {
    div()
        .v_flex()
        .gap_2()
        .child(
            div()
                .h_flex()
                .justify_between()
                .text_sm()
                .child(label)
                .child(div().text_color(rgb(MUTED)).child(value)),
        )
        .child(slider)
}

fn info_row(label: &'static str, value: String) -> Div {
    div()
        .h_flex()
        .justify_between()
        .gap_3()
        .py_2()
        .border_b_1()
        .border_color(rgb(RULE))
        .child(muted(label))
        .child(div().text_sm().child(value))
}

/// Input level on a -60..0 dB scale.
fn level_meter(peak: f32) -> Div {
    let filled = if peak > 0. {
        (1. + 20. * peak.log10() / 60.).clamp(0., 1.)
    } else {
        0.
    };
    div()
        .w_full()
        .h(px(6.))
        .rounded_full()
        .bg(rgb(RAISED))
        .child(
            div()
                .h_full()
                .w(relative(filled))
                .rounded_full()
                .bg(rgb(GREEN)),
        )
}

// ------------------------------ device facts --------------------------------

fn connection(device: &Peripheral) -> (&'static str, u32) {
    match device.connection {
        Connection::Online => ("Connected", GREEN),
        Connection::Offline => ("Offline", MUTED),
        Connection::Unknown => ("Not responding", MUTED),
    }
}

fn kind_label(kind: &PeripheralKind) -> &'static str {
    match kind {
        PeripheralKind::Headset => "Wireless headset",
        PeripheralKind::Mouse => "Wireless mouse",
    }
}

fn kind_icon(kind: &PeripheralKind) -> &'static str {
    match kind {
        PeripheralKind::Headset => "icons/headphones.svg",
        PeripheralKind::Mouse => "icons/mouse.svg",
    }
}

fn photo(kind: &PeripheralKind) -> Arc<Image> {
    Arc::clone(match kind {
        PeripheralKind::Headset => &HEADSET,
        PeripheralKind::Mouse => &MOUSE,
    })
}

fn battery_text(device: &Peripheral) -> String {
    match device.battery_percent {
        Some(pct) if device.battery_estimated => format!("~{pct}%"),
        Some(pct) => format!("{pct}%"),
        None => "—".into(),
    }
}

fn battery(device: &Peripheral, icon_size: f32, text_size: f32) -> Div {
    let (icon, color) = match (device.charging, device.battery_percent) {
        (Some(true), _) => ("icons/battery-charging.svg", GREEN),
        (_, Some(0..=20)) => ("icons/battery-low.svg", RED),
        (_, Some(21..=69)) => ("icons/battery-medium.svg", GREEN),
        (_, Some(_)) => ("icons/battery-full.svg", GREEN),
        (_, None) => ("icons/battery.svg", MUTED),
    };
    div()
        .h_flex()
        .items_center()
        .gap_2()
        .child(glyph(icon, icon_size, color))
        .child(div().text_size(px(text_size)).child(battery_text(device)))
}

pub fn tabs_for(device: &Peripheral) -> &'static [(&'static str, &'static str)] {
    if is_g733(device) {
        &[
            ("Lighting", "icons/sun.svg"),
            ("Microphone", "icons/mic.svg"),
            ("Device", "icons/power.svg"),
        ]
    } else if is_g305(device) {
        &[
            ("Sensitivity", "icons/crosshair.svg"),
            ("Buttons", "icons/mouse.svg"),
            ("Onboard Memory", "icons/cpu.svg"),
            ("Power", "icons/power.svg"),
        ]
    } else {
        &[("Power", "icons/power.svg")]
    }
}

// --------------------------------- shell ------------------------------------

/// Stands in for the hidden native title bar.
fn drag_strip(id: &'static str, height: f32) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .h(px(height))
        .flex_shrink_0()
        .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
}

impl Relay {
    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        let nav = |id: &'static str, label: &'static str, icon, page: Page| {
            let selected = self.page == page;
            div()
                .id(id)
                .h_flex()
                .items_center()
                .gap_3()
                .h(px(38.))
                .px_3()
                .rounded(px(8.))
                .cursor_pointer()
                .when(selected, |d| d.bg(rgb(RAISED)))
                .hover(|d| d.bg(rgb(RAISED)))
                .child(glyph(icon, 19., if selected { ACCENT } else { MUTED }))
                .child(div().text_sm().child(label))
                .on_click(cx.listener(move |this, _, _, cx| this.show_page(page, cx)))
        };
        let mut devices = div().v_flex().gap_1();
        for device in &self.devices {
            let id = device.id.clone();
            let selected =
                self.page == Page::Devices && self.selected.as_deref() == Some(device.id.as_str());
            devices = devices.child(
                div()
                    .id(ElementId::Name(format!("device-{}", device.id).into()))
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .h(px(42.))
                    .px_3()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(rgb(RAISED)))
                    .hover(|d| d.bg(rgb(RAISED)))
                    .child(glyph(
                        kind_icon(&device.kind),
                        19.,
                        if selected { ACCENT } else { MUTED },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(device.name.clone()),
                    )
                    .child(battery(device, 17., 12.))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.select_device(id.clone(), cx)),
                    ),
            );
        }
        div()
            .v_flex()
            .w(px(SIDEBAR_W))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(SIDEBAR))
            .border_r_1()
            .border_color(rgb(RULE))
            .px_4()
            .pb_4()
            .gap_1()
            .child(drag_strip("sidebar-drag", 52.))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .pb_4()
                    .child(img(LOGO.clone()).size(px(28.)))
                    .child(div().text_xl().font_weight(FontWeight::BOLD).child("Relay")),
            )
            .child(nav(
                "nav-devices",
                "Devices",
                "icons/headphones.svg",
                Page::Devices,
            ))
            .child(nav(
                "nav-settings",
                "Settings",
                "icons/settings.svg",
                Page::Settings,
            ))
            .child(div().h(px(1.)).my_3().bg(rgb(RULE)))
            .child(
                div()
                    .px_3()
                    .pb_2()
                    .text_size(px(11.))
                    .text_color(rgb(MUTED))
                    .child("CONNECTED DEVICES"),
            )
            .child(if self.devices.is_empty() {
                muted(if self.show_scan_progress {
                    "Scanning…"
                } else {
                    "None found"
                })
                .px_3()
            } else {
                devices
            })
            .child(div().flex_1())
            .children(
                self.update
                    .confirmed
                    .as_ref()
                    .and_then(Option::as_ref)
                    .map(|tag| {
                        chip("install-update", true, !self.update.pending)
                            .child(if self.update.pending {
                                "Updating…".to_string()
                            } else {
                                format!("Update to {tag}")
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.install_update(cx)))
                    }),
            )
            .child(
                div()
                    .px_3()
                    .text_size(px(12.))
                    .text_color(rgb(MUTED))
                    .child(concat!("Relay v", env!("CARGO_PKG_VERSION"))),
            )
    }

    fn device_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(device) = self.selected_device().cloned() else {
            return div()
                .v_flex()
                .flex_1()
                .h_full()
                .items_center()
                .justify_center()
                .gap_3()
                .child(glyph("icons/cable.svg", 36., MUTED))
                .child(muted(match &self.error {
                    Some(e) => e.clone(),
                    None => "Connect a supported Logitech G device".into(),
                }))
                .into_any_element();
        };
        let tabs = tabs_for(&device);
        let active = self.active_tab.min(tabs.len() - 1);
        let (conn_label, conn_color) = connection(&device);

        let header = div()
            .h_flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child("LOGITECH G"),
                    )
                    .child(
                        div()
                            .text_size(px(36.))
                            .line_height(px(40.))
                            .font_weight(FontWeight::BOLD)
                            .child(device.name.clone()),
                    )
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(8.)).rounded_full().bg(rgb(conn_color)))
                            .child(muted(format!(
                                "{conn_label} · {}",
                                kind_label(&device.kind)
                            ))),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_4()
                    .child(battery(&device, 28., 17.))
                    .child(
                        div()
                            .id("info")
                            .cursor_pointer()
                            .child(glyph(
                                "icons/info.svg",
                                20.,
                                if self.diagnostics { ACCENT } else { MUTED },
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.diagnostics = !this.diagnostics;
                                cx.notify();
                            })),
                    ),
            );

        let mut tab_bar = div().h_flex().gap_5().border_b_1().border_color(rgb(RULE));
        for (index, (label, icon)) in tabs.iter().enumerate() {
            let selected = index == active;
            tab_bar = tab_bar.child(
                div()
                    .id(*label)
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .h(px(42.))
                    .border_b_2()
                    .border_color(if selected {
                        Hsla::from(rgb(ACCENT))
                    } else {
                        transparent_black()
                    })
                    .cursor_pointer()
                    .text_sm()
                    .text_color(rgb(if selected { TEXT } else { MUTED }))
                    .child(glyph(icon, 17., if selected { ACCENT } else { MUTED }))
                    .child(*label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_tab = index;
                        // The system mixer may have changed outside Relay.
                        if *label == "Microphone" {
                            this.load_audio(cx);
                        }
                        cx.notify();
                    })),
            );
        }

        let content = match tabs[active].0 {
            "Lighting" => self.lighting_tab(cx),
            "Sensitivity" => self.sensitivity_tab(cx),
            "Microphone" => self.microphone_tab(cx),
            "Onboard Memory" => self.onboard_tab(cx),
            "Buttons" => self.buttons_tab(cx),
            "Device" => self.headset_tab(&device, cx),
            _ => power_tab(&device),
        };

        let column = div()
            // Each tab gets its own scroll position instead of inheriting the
            // offset from a different device or a longer page.
            .id(ElementId::Name(
                format!("content-{}-{active}", device.id).into(),
            ))
            .v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_y_scroll()
            .py_4()
            .gap_4()
            // Center short panels in the space below the fixed device header.
            // Both spacers collapse when the panel needs scrolling.
            .child(div().flex_1().min_h_0())
            .child(content.flex_shrink_0())
            .when(self.diagnostics, |d| d.child(diagnostics(&device)))
            .child(div().flex_1().min_h_0());

        // Keep the device header in the same place on every tab. Only the
        // content area below it changes between the photo and button diagram.
        let button_diagram = is_g305(&device) && tabs[active].0 == "Buttons";
        let lighting_preview = is_g733(&device);
        let hero = div()
            .h_full()
            .max_h(px(HERO_MAX_H))
            .w(relative(0.3))
            .max_w(px(480.))
            .flex_shrink_0()
            .pr_4()
            .when(lighting_preview, |hero| {
                hero.children(self.preview.as_ref().map(|(_, _, image)| {
                    img(Arc::clone(image))
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                }))
            })
            .when(!button_diagram && !lighting_preview, |hero| {
                hero.child(
                    img(photo(&device.kind))
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
            });

        div()
            .h_flex()
            .justify_center()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .max_w(px(PAGE_MAX_W))
                    .h_full()
                    .px_6()
                    .child(drag_strip("content-drag", 14.))
                    .child(header.flex_shrink_0())
                    .child(div().h(px(12.)).flex_shrink_0())
                    .child(tab_bar.flex_shrink_0())
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .when(!button_diagram, |body| body.child(hero))
                            .child(column),
                    ),
            )
            .into_any_element()
    }

    // ------------------------------ G733 tabs -------------------------------

    fn lighting_tab(&self, cx: &mut Context<Self>) -> Div {
        let on = self.lighting_on;
        let enabled = on && !self.lighting.pending;
        let mut zones = div().h_flex().gap_2();
        for (id, label, zone) in [
            ("zone-both", "Both", None),
            ("zone-logo", "Logo", Some(0)),
            ("zone-primary", "Primary", Some(1)),
        ] {
            zones = zones.child(
                chip(id, self.zone == zone, enabled)
                    .flex_1()
                    .child(label)
                    .when(enabled, |c| {
                        c.on_click(cx.listener(move |this, _, _, cx| {
                            this.zone = zone;
                            cx.notify();
                        }))
                    }),
            );
        }
        let speed = self.speed_slider.read(cx).value().end().round();
        let brightness = self.brightness_slider.read(cx).value().end().round();
        let animated = matches!(self.effect, LedMode::Breathing | LedMode::Cycle);

        let controls = card()
            .flex_1()
            .min_w(px(340.))
            .gap_4()
            .child(
                div()
                    .h_flex()
                    .justify_between()
                    .items_start()
                    .gap_3()
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(title("RGB lighting"))
                            .child(muted(
                                "Read from the headset and checked after each change.",
                            )),
                    )
                    .child(
                        Switch::new("rgb")
                            .checked(on)
                            .disabled(self.lighting.pending)
                            .accessibility_label("RGB lighting")
                            .on_click(
                                cx.listener(|this, on: &bool, _, cx| this.set_lighting_on(*on, cx)),
                            ),
                    ),
            )
            .child(div().v_flex().gap_2().child(title("Zone")).child(zones))
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .child(title("Effect"))
                    .child(Select::new(&self.effect_select).disabled(!enabled)),
            )
            .child(slider_row(
                "Effect period",
                format!("{speed} ms"),
                Slider::new(&self.speed_slider).disabled(!enabled || !animated),
            ))
            .child(slider_row(
                "Brightness",
                format!("{brightness}%"),
                Slider::new(&self.brightness_slider).disabled(!enabled),
            ))
            .when(on && self.effect == LedMode::Cycle, |d| {
                d.child(muted("Cycle runs through every color on its own."))
            });

        div()
            .h_flex()
            .flex_wrap()
            .items_start()
            .gap_4()
            .child(controls)
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w(px(340.))
                    .gap_4()
                    .child(self.color_card(cx)),
            )
    }

    /// Records an element's bounds so pointer positions can be mapped into it.
    fn measure(&self, pick: Pick, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let relay = cx.entity();
        canvas(
            move |bounds, _, cx| {
                relay.update(cx, |this, _| match pick {
                    Pick::Square => this.square_bounds = bounds,
                    Pick::Hue => this.hue_bounds = bounds,
                })
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    fn picker_surface(
        &self,
        id: &'static str,
        pick: Pick,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .relative()
            .h(px(130.))
            .cursor_crosshair()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.pick_at(pick, e.position, cx)
                }),
            )
            .on_drag(PickDrag(pick), |_, _, _, cx| cx.new(|_| Empty))
            .on_drag_move(
                cx.listener(move |this, e: &DragMoveEvent<PickDrag>, _, cx| {
                    if e.drag(cx).0 == pick {
                        this.pick_at(pick, e.event.position, cx)
                    }
                }),
            )
    }

    fn color_card(&self, cx: &mut Context<Self>) -> Div {
        let hsv = self.hsv;
        let hue = color::hsla(
            Hsv {
                s: 1.,
                v: 1.,
                ..hsv
            }
            .to_rgb(),
        );
        let light: Hsla = rgb(0xffffff).into();
        let dark: Hsla = rgb(0x000000).into();
        let layer = || {
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .rounded(px(8.))
        };
        let marker = || {
            div()
                .absolute()
                .size(px(14.))
                .ml(px(-7.))
                .mt(px(-7.))
                .rounded_full()
                .border_2()
                .border_color(rgb(0xffffff))
        };

        let square = self
            .picker_surface("color-square", Pick::Square, cx)
            .flex_1()
            .min_w_0()
            .child(layer().bg(linear_gradient(
                90.,
                linear_color_stop(light, 0.),
                linear_color_stop(hue, 1.),
            )))
            .child(layer().bg(linear_gradient(
                180.,
                linear_color_stop(dark.opacity(0.), 0.),
                linear_color_stop(dark, 1.),
            )))
            .child(self.measure(Pick::Square, cx))
            .child(marker().left(relative(hsv.s)).top(relative(1. - hsv.v)));

        let stop = |i: usize| {
            color::hsla(
                Hsv {
                    h: (i % 6) as f32 / 6.,
                    s: 1.,
                    v: 1.,
                }
                .to_rgb(),
            )
        };
        let mut bands = layer().v_flex();
        for i in 0..6 {
            bands = bands.child(
                div()
                    .flex_1()
                    .w_full()
                    .when(i == 0, |d| d.rounded_t(px(6.)))
                    .when(i == 5, |d| d.rounded_b(px(6.)))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(stop(i), 0.),
                        linear_color_stop(stop(i + 1), 1.),
                    )),
            );
        }
        let hue_bar = self
            .picker_surface("color-hue", Pick::Hue, cx)
            .w(px(14.))
            .flex_shrink_0()
            .child(bands)
            .child(self.measure(Pick::Hue, cx))
            .child(marker().left(relative(0.5)).top(relative(hsv.h)));

        let mut swatches = div().h_flex().flex_wrap().gap_2();
        for value in SWATCHES {
            let [_, r, g, b] = value.to_be_bytes();
            let swatch = relay_logitech::hidpp::Rgb { r, g, b };
            swatches = swatches.child(
                div()
                    .id(("swatch", value as usize))
                    .size(px(25.))
                    .rounded_full()
                    .bg(rgb(value))
                    .border_2()
                    .border_color(rgb(if swatch == hsv.to_rgb() { TEXT } else { CARD }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_color(Hsv::from_rgb(swatch), cx);
                        this.apply_lighting(cx);
                    })),
            );
        }

        card()
            .child(title("Color"))
            .child(
                div()
                    .h_flex()
                    .items_start()
                    .gap_3()
                    .child(square)
                    .child(hue_bar)
                    .child(
                        div()
                            .v_flex()
                            .w(px(132.))
                            .flex_shrink_0()
                            .gap_3()
                            .child(Input::new(&self.hex_input))
                            .child(swatches),
                    ),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_pick(cx)),
            )
    }

    /// Whether the microphone is muted by the headset or the system.
    fn mute_card(&self) -> Div {
        let mac_muted = self.mic.confirmed.and_then(|l| l.muted) == Some(true);
        let error = self.monitor.as_ref().and_then(|m| m.as_ref().err());
        let (icon, color, heading, detail) = match (mac_muted, self.mic_signal) {
            (true, _) => (
                "icons/mic-off.svg",
                RED,
                "Muted",
                "Muted in the system.".to_string(),
            ),
            (_, Some(Signal::Live)) => (
                "icons/mic.svg",
                GREEN,
                "Live",
                "Your microphone is picking up sound.".into(),
            ),
            (_, Some(Signal::Silent { heard_before: true })) => (
                "icons/mic-off.svg",
                RED,
                "Muted",
                "Muted with the headset button.".into(),
            ),
            (
                _,
                Some(Signal::Silent {
                    heard_before: false,
                }),
            ) => (
                "icons/mic-off.svg",
                RED,
                "No signal",
                "Muted on the headset, or the system is blocking microphone access.".into(),
            ),
            _ => (
                "icons/mic.svg",
                MUTED,
                "Checking…",
                error
                    .cloned()
                    .unwrap_or("Listening to the microphone.".into()),
            ),
        };
        card()
            .border_color(rgb(color))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_4()
                    .child(glyph(icon, 34., color))
                    .child(
                        div()
                            .v_flex()
                            .child(
                                div()
                                    .text_size(px(22.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(color))
                                    .child(heading),
                            )
                            .child(muted(detail)),
                    ),
            )
            .child(level_meter(self.mic_peak))
    }

    /// Record a few seconds and play them back on the headset.
    fn test_card(&self, cx: &mut Context<Self>) -> Div {
        let listening = matches!(self.monitor, Some(Ok(_)));
        let (button, note) = match &self.mic_test {
            MicTest::Idle => (
                "Record",
                format!("Record up to {MAX_RECORDING_SECONDS} seconds to hear how you sound."),
            ),
            MicTest::Recording => {
                let seconds = match &self.monitor {
                    Some(Ok(m)) => m.recorded_seconds(),
                    _ => 0.,
                };
                ("Stop", format!("Recording… {seconds:.1} s"))
            }
            MicTest::Recorded(r) => (
                "Play",
                format!("{:.1} s recorded, kept in memory only.", r.seconds()),
            ),
            MicTest::Playing(..) => ("Stop", "Playing on the headset…".into()),
            MicTest::Failed(_) => ("Record", String::new()),
        };
        let action = |id: &'static str, label: &'static str| {
            chip(id, false, listening).min_w(px(96.)).child(label)
        };
        card().child(title("Microphone test")).child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(action("mic-test", button).when(listening, |c| {
                    c.on_click(cx.listener(|this, _, _, cx| this.advance_mic_test(cx)))
                }))
                .when(matches!(self.mic_test, MicTest::Recorded(_)), |d| {
                    d.child(
                        action("mic-discard", "Discard")
                            .on_click(cx.listener(|this, _, _, cx| this.discard_mic_test(cx))),
                    )
                })
                .child(muted(note).pl_2()),
        )
    }

    fn volume_card(&self, cx: &mut Context<Self>) -> Div {
        let level = self.mic.confirmed;
        let shown = self.mic_slider.read(cx).value().end().round();
        card()
            .gap_4()
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(title("Microphone volume"))
                    .child(muted("Set through the system mixer.")),
            )
            .child(slider_row(
                "Level",
                level.map_or("Unknown".into(), |_| format!("{shown}%")),
                Slider::new(&self.mic_slider).disabled(level.is_none()),
            ))
            .children(level.and_then(|l| l.muted).map(|on| {
                div()
                    .h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_sm().child("Mute in system"))
                    .child(
                        Switch::new("mute-input")
                            .checked(on)
                            .accessibility_label("Mute in system")
                            .on_click(
                                cx.listener(|this, on: &bool, _, cx| this.set_muted(*on, cx)),
                            ),
                    )
            }))
    }

    fn microphone_tab(&self, cx: &mut Context<Self>) -> Div {
        let shown = self.sidetone_slider.read(cx).value().end().round();
        let sidetone = card()
            .gap_4()
            .child(div().v_flex().gap_1().child(title("Sidetone")).child(muted(
                "Hear your own voice. Above 0%, Relay keeps the microphone in use \
                 so you hear it from any screen, also with the window closed.",
            )))
            .child(slider_row(
                "Level",
                self.sidetone
                    .confirmed
                    .map_or("Unknown".into(), |_| format!("{shown}%")),
                Slider::new(&self.sidetone_slider).disabled(self.sidetone.confirmed.is_none()),
            ));
        div()
            .v_flex()
            .gap_4()
            .child(self.mute_card())
            .child(self.test_card(cx))
            .child(self.volume_card(cx))
            .child(sidetone)
    }

    /// Battery, automatic power off and firmware.
    fn headset_tab(&self, device: &Peripheral, cx: &mut Context<Self>) -> Div {
        // Logitech's rated battery life for the G733.
        let rated_hours = if self.lighting_on { 20. } else { 29. };
        let power = power_tab(device)
            .children(
                device
                    .battery_percent
                    .filter(|_| device.charging != Some(true))
                    .map(|pct| {
                        let hours = (f32::from(pct) * rated_hours / 100.).round();
                        info_row("Time left", format!("about {hours} h"))
                    }),
            )
            .child(muted(
                "Time left is estimated from Logitech's rating: 20 h with lighting, 29 h without.",
            ));

        let current = self.power_off.confirmed;
        let enabled = current.is_some() && !self.power_off.pending;
        let mut choices = div().h_flex().flex_wrap().gap_2();
        for minutes in [0u8, 5, 15, 30, 60, 120] {
            let label = match minutes {
                0 => "Never".to_string(),
                m => format!("{m} min"),
            };
            choices = choices.child(
                chip(format!("off-{minutes}"), current == Some(minutes), enabled)
                    .flex_1()
                    .child(label)
                    .when(enabled, |c| {
                        c.on_click(
                            cx.listener(move |this, _, _, cx| this.apply_power_off(minutes, cx)),
                        )
                    }),
            );
        }
        let power_off = card()
            .child(title("Power off automatically"))
            .child(muted(
                "How long the headset waits without use before turning off.",
            ))
            .child(choices);

        div()
            .v_flex()
            .gap_4()
            .child(power)
            .child(power_off)
            .children(
                self.firmware
                    .clone()
                    .map(|version| card().child(info_row("Firmware", version))),
            )
    }

    // ------------------------------ G305 tabs -------------------------------

    fn select_mouse_button(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.button_write.pending {
            return;
        }
        self.button_index = index;
        self.button_capture = false;
        self.button_draft = None;
        self.button_write.error = None;
        self.button_write.confirmed = None;
        cx.notify();
    }

    fn mouse_binding_label(&self, index: usize) -> String {
        self.button_bindings
            .get(index)
            .map(|b| match *b {
                [0x80, 1, 0, 1] => "Primary click".into(),
                [0x80, 1, 0, 2] => "Secondary click".into(),
                [0x80, 1, 0, 4] => "Middle click".into(),
                [0x80, 1, 0, 8] => "Back".into(),
                [0x80, 1, 0, 16] => "Forward".into(),
                [0x90, 5, _, _] => "DPI cycle".into(),
                [0x90, 0, _, _] | [0xff, _, _, _] => "Disabled".into(),
                [0, _, _, _] => "Macro".into(),
                [0x80, 2, modifiers, key] => {
                    let mut parts = Vec::new();
                    if modifiers & 1 != 0 {
                        parts.push("Ctrl".to_string());
                    }
                    if modifiers & 2 != 0 {
                        parts.push("Shift".to_string());
                    }
                    if modifiers & 4 != 0 {
                        parts.push("Alt".to_string());
                    }
                    if modifiers & 8 != 0 {
                        parts.push(
                            if cfg!(target_os = "macos") {
                                "Cmd"
                            } else {
                                "Win"
                            }
                            .to_string(),
                        );
                    }
                    let name = match key {
                        4..=29 => char::from(b'A' + key - 4).to_string(),
                        30..=38 => char::from(b'1' + key - 30).to_string(),
                        39 => "0".into(),
                        40 => "Enter".into(),
                        41 => "Esc".into(),
                        42 => "Backspace".into(),
                        43 => "Tab".into(),
                        44 => "Space".into(),
                        45 => "-".into(),
                        46 => "=".into(),
                        47 => "[".into(),
                        48 => "]".into(),
                        49 => "\\".into(),
                        51 => ";".into(),
                        52 => "'".into(),
                        53 => "`".into(),
                        54 => ",".into(),
                        55 => ".".into(),
                        56 => "/".into(),
                        58..=69 => format!("F{}", key - 57),
                        73 => "Insert".into(),
                        74 => "Home".into(),
                        75 => "Page Up".into(),
                        76 => "Delete".into(),
                        77 => "End".into(),
                        78 => "Page Down".into(),
                        79 => "Right".into(),
                        80 => "Left".into(),
                        81 => "Down".into(),
                        82 => "Up".into(),
                        _ => format!("Key {key:#04x}"),
                    };
                    parts.push(name);
                    parts.join(" + ")
                }
                _ => "Custom".into(),
            })
            .unwrap_or_else(|| "Unavailable".into())
    }

    fn mouse_diagram(&self, cx: &mut Context<Self>) -> Div {
        let selected = self.button_index.min(5);
        let mut diagram = div().relative().w_full().aspect_ratio(1384. / 1038.).child(
            img(Arc::clone(&MOUSE_TOP))
                .size_full()
                .object_fit(ObjectFit::Fill),
        );
        for (index, (name, x, y)) in G305_BUTTONS.iter().copied().enumerate() {
            let active = index == selected;
            let left = matches!(index, 0 | 3 | 4);
            let line_start = if left { 0.02 } else { x };
            let line_end = if left { x } else { 0.98 };
            diagram = diagram.child(
                div()
                    .absolute()
                    .left(relative(line_start))
                    .top(relative(y))
                    .w(relative(line_end - line_start))
                    .h(px(1.))
                    .bg(rgb(if active { ACCENT } else { 0x656871 })),
            );
            let label_x = if left { 0.02 } else { 0.70 };
            diagram = diagram.child(
                div()
                    .id(format!("label-{index}"))
                    .absolute()
                    .left(relative(label_x))
                    .top(relative(y))
                    .mt(px(if index == 1 || index == 5 { 5. } else { -28. }))
                    .w(relative(0.28))
                    .text_size(px(12.))
                    .text_color(rgb(if active { ACCENT } else { TEXT }))
                    .cursor_pointer()
                    .child(self.mouse_binding_label(index))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.select_mouse_button(index, cx)),
                    ),
            );
            diagram = diagram.child(
                div()
                    .id(format!("mouse-hotspot-{index}"))
                    .absolute()
                    .left(relative(x))
                    .top(relative(y))
                    .ml(px(-14.))
                    .mt(px(-14.))
                    .size(px(28.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .size(px(if active { 15. } else { 12. }))
                            .rounded_full()
                            .border_2()
                            .border_color(rgb(if active { ACCENT } else { 0xc3c5ca }))
                            .bg(rgb(if active { ACCENT } else { 0xffffff })),
                    )
                    .accessibility_id(name)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.select_mouse_button(index, cx)),
                    ),
            );
        }
        div()
            .v_flex()
            .flex_1()
            .min_w(px(350.))
            .max_w(px(600.))
            .child(diagram)
    }

    fn buttons_tab(&self, cx: &mut Context<Self>) -> Div {
        let index = self.button_index.min(5);
        let draft = self.button_draft.as_ref().map(|(_, text)| text.clone());
        let enabled = !self.button_write.pending;
        let capture_text = if self.button_capture {
            "Press a key or shortcut…".to_string()
        } else {
            draft
                .clone()
                .unwrap_or_else(|| "Click to record a key".into())
        };
        let capture = div()
            .id("capture-key")
            .track_focus(&self.button_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.capture_button_key(&event.keystroke, cx)
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                this.button_capture = !this.button_capture;
                if this.button_capture {
                    this.button_draft = None;
                }
                this.button_write.error = None;
                window.focus(&this.button_focus, cx);
                cx.notify();
            }))
            .h(px(46.))
            .px_4()
            .flex()
            .items_center()
            .rounded(px(9.))
            .border_1()
            .border_color(rgb(if self.button_capture { ACCENT } else { RULE }))
            .bg(rgb(RAISED))
            .text_color(rgb(if self.button_capture || draft.is_some() {
                TEXT
            } else {
                MUTED
            }))
            .cursor_pointer()
            .child(capture_text);
        let mut actions = div().h_flex().flex_wrap().gap_2();
        for (name, value) in [
            ("Primary click", "Left Click"),
            ("Secondary click", "Right Click"),
            ("Middle click", "Middle Click"),
            ("Back", "Back"),
            ("Forward", "Forward"),
            ("DPI cycle", "Cycle DPI"),
            ("Disabled", "Disabled"),
        ] {
            let binding =
                relay_logitech::hidpp::keyboard_binding(value).expect("known button action");
            let active = self
                .button_draft
                .as_ref()
                .is_some_and(|(b, _)| *b == binding);
            actions = actions.child(
                chip(format!("action-{value}"), active, enabled)
                    .child(name)
                    .when(enabled, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.button_capture = false;
                            this.button_draft = Some((binding, name.to_string()));
                            this.button_write.error = None;
                            this.button_write.confirmed = None;
                            cx.notify();
                        }))
                    }),
            );
        }
        let ready = enabled && self.button_draft.is_some() && !self.button_capture;
        let editor = div()
            .v_flex()
            .w(px(340.))
            .flex_shrink_0()
            .gap_4()
            .pt_4()
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(title(G305_BUTTONS[index].0))
                    .child(muted(format!(
                        "Currently: {}",
                        self.mouse_binding_label(index)
                    ))),
            )
            .when(index < 2, |d| {
                d.child(muted(
                    "Changing this button affects your primary mouse controls.",
                ))
            })
            .child(div().h_full().border_b_1().border_color(rgb(RULE)))
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .child(title("Keyboard shortcut"))
                    .child(capture),
            )
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .child(title("Mouse actions"))
                    .child(actions),
            )
            .child(
                chip("assign-button", true, ready)
                    .child("Save assignment")
                    .when(ready, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.assign_button(cx)))
                    }),
            );
        div()
            .v_flex()
            .gap_3()
            .child(title("Button assignments"))
            .child(muted(
                "Select a button on the mouse, then choose its new action.",
            ))
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .items_start()
                    .gap_4()
                    .child(self.mouse_diagram(cx))
                    .child(editor),
            )
    }

    fn sensitivity_tab(&self, cx: &mut Context<Self>) -> Div {
        let (min, max) = self.dpi_bounds();
        let ready = self.dpi.confirmed.is_some() && !self.dpi.pending;
        let shown = self
            .dpi_drag
            .or(self.dpi.confirmed)
            .map_or("—".to_string(), |v| v.to_string());

        let mut stages = div().h_flex().flex_wrap().gap_2();
        for (index, &value) in self.dpi_stages.iter().enumerate() {
            let selected = self.dpi_drag.or(self.dpi.confirmed) == Some(value);
            stages = stages.child(
                chip(format!("stage-{index}"), selected, ready)
                    .min_w(px(78.))
                    .child(div().size(px(6.)).rounded_full().bg(rgb(if selected {
                        ACCENT
                    } else {
                        MUTED
                    })))
                    .child(value.to_string())
                    .when(ready, |c| {
                        c.on_click(cx.listener(move |this, _, _, cx| this.apply_dpi(value, cx)))
                    }),
            );
        }

        let dpi = card()
            .flex_1()
            .min_w(px(340.))
            .gap_4()
            .child(
                div()
                    .h_flex()
                    .justify_between()
                    .items_end()
                    .child(
                        div().v_flex().gap_1().child(title("DPI")).child(
                            div()
                                .h_flex()
                                .items_end()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(36.))
                                        .line_height(px(40.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(ACCENT))
                                        .child(shown),
                                )
                                .child(div().pb_1().text_sm().child("DPI")),
                        ),
                    )
                    .child(div().w(px(104.)).child(Input::new(&self.dpi_input))),
            )
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .child(Slider::new(&self.dpi_slider).disabled(self.dpi.confirmed.is_none()))
                    .child(
                        div()
                            .h_flex()
                            .justify_between()
                            .child(muted(min.to_string()))
                            .child(muted(max.to_string())),
                    ),
            )
            .when(!self.dpi_stages.is_empty(), |d| {
                d.child(title("DPI stages")).child(stages)
            });

        let mut rates = div().h_flex().gap_2();
        for &hz in &self.polling_options {
            let enabled = !self.polling.pending;
            rates = rates.child(
                chip(
                    format!("rate-{hz}"),
                    self.polling.confirmed == Some(hz),
                    enabled,
                )
                .flex_1()
                .px_1()
                .child(format!("{hz} Hz"))
                .when(enabled, |c| {
                    c.on_click(cx.listener(move |this, _, _, cx| this.apply_polling_rate(hz, cx)))
                }),
            );
        }
        let polling = card()
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .items_center()
                    .child(glyph("icons/audio-lines.svg", 18., ACCENT))
                    .child(title("Polling rate")),
            )
            .child(rates);

        let performance = card()
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .items_center()
                    .child(glyph("icons/leaf.svg", 18., ACCENT))
                    .child(title("Performance mode")),
            )
            .child(muted("Not available yet: unverified on this mouse."))
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        chip("perf-high", false, false)
                            .flex_1()
                            .child("High performance"),
                    )
                    .child(
                        chip("perf-save", false, false)
                            .flex_1()
                            .child("Battery saving"),
                    ),
            );

        div()
            .h_flex()
            .flex_wrap()
            .items_start()
            .gap_4()
            .child(dpi)
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w(px(320.))
                    .gap_4()
                    .child(polling)
                    .child(performance),
            )
    }

    fn onboard_tab(&self, cx: &mut Context<Self>) -> Div {
        let info = self.onboard.confirmed.as_ref();
        let mode = info.map(|i| i.onboard_mode == ONBOARD_MODE_ONBOARD);
        let enabled = mode.is_some() && !self.onboard.pending;
        let mut modes = div().h_flex().gap_2();
        for (id, label, onboard) in [
            ("mode-onboard", "Onboard", true),
            ("mode-host", "Host", false),
        ] {
            modes = modes.child(
                chip(id, mode == Some(onboard), enabled)
                    .flex_1()
                    .child(label)
                    .when(enabled, |c| {
                        c.on_click(
                            cx.listener(move |this, _, _, cx| this.set_onboard_mode(onboard, cx)),
                        )
                    }),
            );
        }
        card()
            .child(title("Onboard memory"))
            .child(muted(
                "Onboard mode uses the profile stored in the mouse. Host mode lets this \
                 computer control it.",
            ))
            .child(modes)
            .children(info.map(|i| {
                div()
                    .v_flex()
                    .child(info_row(
                        "Profiles",
                        i.description.profile_count.to_string(),
                    ))
                    .child(info_row("Buttons", i.description.button_count.to_string()))
                    .child(info_row(
                        "Active DPI stage",
                        (u16::from(i.current_dpi_index) + 1).to_string(),
                    ))
            }))
    }

    // ----------------------------- other pages ------------------------------

    /// A switch for one of the alerts, saved as it is flipped.
    fn alert_row(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        set: fn(&mut crate::settings::Alerts, bool),
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .h_flex()
            .justify_between()
            .items_center()
            .child(muted(label))
            .child(
                Switch::new(id)
                    .checked(on)
                    .accessibility_label(label)
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        this.remember(|s| set(&mut s.alerts, *on));
                        cx.notify();
                    })),
            )
    }

    fn alerts_card(&self, cx: &mut Context<Self>) -> Div {
        let alerts = &self.settings.alerts;
        card()
            .child(title("Notifications"))
            .child(self.alert_row(
                "alert-connection",
                "When a device connects or disconnects",
                alerts.connection,
                |a, on| a.connection = on,
                cx,
            ))
            .child(self.alert_row(
                "alert-battery",
                "When a battery reaches 20% and 10%",
                alerts.battery,
                |a, on| a.battery = on,
                cx,
            ))
            .when(cfg!(target_os = "windows"), |card| {
                card.child(self.alert_row(
                    "alert-buttons",
                    "Show mouse side, DPI and shortcut buttons on screen",
                    alerts.buttons,
                    |a, on| a.buttons = on,
                    cx,
                ))
                .child(self.alert_row(
                    "alert-mute",
                    "Show on screen when the microphone is muted or back (keeps it in use)",
                    alerts.mute,
                    |a, on| a.mute = on,
                    cx,
                ))
            })
    }

    fn settings_page(&self, cx: &mut Context<Self>) -> Div {
        page("Settings").child(self.alerts_card(cx)).child(
            card()
                .child(
                    div()
                        .h_flex()
                        .justify_between()
                        .items_center()
                        .child(muted(if crate::autostart::supported() {
                            "Open at login, in the tray"
                        } else {
                            "Open at login applies to installed copies only"
                        }))
                        .child(
                            Switch::new("autostart")
                                .checked(self.autostart)
                                .disabled(!crate::autostart::supported())
                                .accessibility_label("Open at login")
                                .on_click(cx.listener(|this, on: &bool, _, cx| {
                                    match crate::autostart::set(*on) {
                                        Ok(()) => {
                                            this.autostart = *on;
                                            this.toasts.sync("autostart", None);
                                        }
                                        Err(error) => this.toasts.sync("autostart", Some(&error)),
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .h_flex()
                        .justify_between()
                        .items_center()
                        .child(muted("Show raw HID diagnostics on device pages"))
                        .child(
                            Switch::new("diagnostics")
                                .checked(self.diagnostics)
                                .accessibility_label("Diagnostics")
                                .on_click(cx.listener(|this, on: &bool, _, cx| {
                                    this.diagnostics = *on;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .h_flex()
                        .justify_between()
                        .items_center()
                        .child(muted("Look for devices again"))
                        .child(
                            chip("rescan", false, !self.show_scan_progress)
                                .child(if self.show_scan_progress {
                                    "Scanning…"
                                } else {
                                    "Rescan"
                                })
                                .on_click(cx.listener(|this, _, _, cx| this.request_scan(cx))),
                        ),
                )
                .child(
                    div()
                        .h_flex()
                        .justify_between()
                        .items_center()
                        .child(muted(match &self.update.confirmed {
                            _ if !crate::update::supported() => {
                                "Updates apply to installed copies only".to_string()
                            }
                            Some(Some(tag)) => format!("{tag} is available"),
                            Some(None) => "Relay is up to date".to_string(),
                            None => "Updates".to_string(),
                        }))
                        .child(
                            chip(
                                "check-update",
                                false,
                                crate::update::supported() && !self.update.pending,
                            )
                            .child(if self.update.pending {
                                "Working…"
                            } else {
                                "Check for updates"
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.check_update(cx))),
                        ),
                ),
        )
    }
}

fn page(name: &'static str) -> Div {
    div()
        .v_flex()
        .flex_1()
        .h_full()
        .min_w_0()
        .max_w(px(900.))
        .px_8()
        .pt(px(32.))
        .gap_4()
        .child(
            div()
                .text_size(px(30.))
                .font_weight(FontWeight::BOLD)
                .child(name),
        )
}

fn power_tab(device: &Peripheral) -> Div {
    let charging = match device.charging {
        Some(true) => "Charging",
        Some(false) => "Not charging",
        None if is_g305(device) => "Replaceable AA battery",
        None => "Unknown",
    };
    card()
        .child(title("Power"))
        .child(info_row("Battery", battery_text(device)))
        .child(info_row("Status", charging.into()))
        .children(
            device
                .voltage_mv
                .map(|mv| info_row("Voltage", format!("{mv} mV"))),
        )
        .when(device.battery_estimated, |d| {
            d.child(muted("The percentage is estimated from voltage."))
        })
}

fn diagnostics(device: &Peripheral) -> Div {
    device.interfaces.iter().fold(
        card()
            .gap_1()
            .font_family("Menlo")
            .child(title("Diagnostics: raw HID")),
        |list, i| {
            list.child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(MUTED))
                    .child(format!(
                        "{:04X}:{:04X}  if {}  usage {:04X}/{:04X}  {}",
                        i.vendor_id,
                        i.product_id,
                        i.interface_number,
                        i.usage_page,
                        i.usage,
                        i.display_name()
                    )),
            )
        },
    )
}

impl Render for Relay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_widgets(window, cx);
        self.sync_toasts(window, cx);
        let main = match self.page {
            Page::Devices => self.device_page(cx),
            Page::Settings => self.settings_page(cx).into_any_element(),
        };
        div()
            .h_flex()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_pick(cx)),
            )
            .child(self.sidebar(cx))
            .child(main)
    }
}
