//! Color math and the recolored headset preview.

use gpui_kit::{Hsla, RenderImage, Rgba};
use relay_logitech::hidpp::Rgb;
use std::sync::{Arc, LazyLock};

#[derive(Clone, Copy, PartialEq)]
pub struct Hsv {
    /// All components are 0..=1.
    pub h: f32,
    pub s: f32,
    pub v: f32,
}

impl Hsv {
    pub fn to_rgb(self) -> Rgb {
        let h = (self.h.clamp(0., 1.) * 6.) % 6.;
        let c = self.v * self.s;
        let x = c * (1. - (h % 2. - 1.).abs());
        let (r, g, b) = match h as u8 {
            0 => (c, x, 0.),
            1 => (x, c, 0.),
            2 => (0., c, x),
            3 => (0., x, c),
            4 => (x, 0., c),
            _ => (c, 0., x),
        };
        let m = self.v - c;
        let byte = |f: f32| ((f + m).clamp(0., 1.) * 255.).round() as u8;
        Rgb {
            r: byte(r),
            g: byte(g),
            b: byte(b),
        }
    }

    pub fn from_rgb(c: Rgb) -> Self {
        let (r, g, b) = (c.r as f32 / 255., c.g as f32 / 255., c.b as f32 / 255.);
        let max = r.max(g).max(b);
        let delta = max - r.min(g).min(b);
        let h = if delta == 0. {
            0.
        } else if max == r {
            ((g - b) / delta).rem_euclid(6.)
        } else if max == g {
            (b - r) / delta + 2.
        } else {
            (r - g) / delta + 4.
        };
        Self {
            h: h / 6.,
            s: if max == 0. { 0. } else { delta / max },
            v: max,
        }
    }
}

pub fn hsla(c: Rgb) -> Hsla {
    Hsla::from(Rgba {
        r: c.r as f32 / 255.,
        g: c.g as f32 / 255.,
        b: c.b as f32 / 255.,
        a: 1.,
    })
}

pub fn hex(c: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

pub fn parse_hex(s: &str) -> Option<Rgb> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some(Rgb {
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
    })
}

static PREVIEW_BASE: LazyLock<image::RgbaImage> = LazyLock::new(|| {
    let full = image::load_from_memory(include_bytes!("../assets/g733_lighting_generated.png"))
        .expect("bundled headset image is a valid PNG")
        .to_rgba8();
    // Remove transparent margins without clipping the headset or microphone.
    image::imageops::crop_imm(&full, 300, 30, 850, 1000).to_image()
});

/// Distance to a segment in the generated image, used to softly mask the light guides.
fn segment_distance(x: f32, y: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((x - a.0) * dx + (y - a.1) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
    ((x - a.0 - t * dx).powi(2) + (y - a.1 - t * dy).powi(2)).sqrt()
}

/// Tint only the two light guides, keeping their texture and smooth edges.
pub fn headset_preview(color: Rgb, intensity: f32) -> Arc<RenderImage> {
    let mut pixels = PREVIEW_BASE.clone();
    for (x, y, p) in pixels.enumerate_pixels_mut() {
        let [r, g, b, a] = p.0;
        let (x, y) = (x as f32 + 300., y as f32 + 30.);
        let distance = segment_distance(x, y, (397., 611.), (430., 824.))
            .min(segment_distance(x, y, (840., 691.), (806., 708.)))
            .min(segment_distance(x, y, (806., 708.), (742., 889.)));
        let light = r.max(g).max(b) as f32 / 255.;
        // The transparent tint follows the bright diffuser only. Keeping the
        // dark housing underneath prevents a dark color from cutting a hole.
        let mask = ((18. - distance) / 9.).clamp(0., 1.) * ((light - 0.30) / 0.45).clamp(0., 1.);
        let intensity = intensity.clamp(0., 1.);
        let tint = |original: u8, channel: u8| {
            let lit = light * (channel as f32 * intensity + 48.);
            (original as f32 * (1. - mask) + lit * mask).clamp(0., 255.) as u8
        };
        // RenderImage expects BGRA.
        p.0 = [tint(b, color.b), tint(g, color.g), tint(r, color.r), a];
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_and_hex_roundtrip() {
        for text in ["#8B5CF6", "#000000", "#FFFFFF", "#00B6FF", "#FF7AA8"] {
            let rgb = parse_hex(text).unwrap();
            assert_eq!(hex(Hsv::from_rgb(rgb).to_rgb()), text);
        }
        assert!(parse_hex("#12").is_none());
    }
}
