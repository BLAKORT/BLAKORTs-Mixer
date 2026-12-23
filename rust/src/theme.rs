//! Colours. The app was drawn in purple; every other theme is that drawing with its hue turned, in OKLCH,
//! where equal lightness looks equal. So text stays readable in any colour. Red (muted) and the warnings never change.
use crate::config::Ui;
use eframe::egui::Color32;
use std::cell::Cell;

pub const OWN: &str = "Your color";
/// The accent colour of each ready theme. "Black" also has darker backgrounds.
pub const READY: [(&str, u32); 6] = [("Purple", ACCENT), ("Midnight blue", 0x4F86C6), ("Deep teal", 0x3F9C8F), ("Ember", 0xC9744A), ("Rose", 0xC0608A), ("Black", 0x8E8E8E)];
const ACCENT: u32 = 0x7766BA;
const RED: u32 = 0xBE4459;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Tone {
    turn: f32,     // degrees from purple
    strength: f32, // 0 = grey, 1 = as strong as the purple
    lift: f32,     // how much lighter the accent is
    black: bool,
}

const PURPLE: Tone = Tone { turn: 0.0, strength: 1.0, lift: 0.0, black: false };

impl Tone {
    pub fn named(name: &str) -> Option<Self> {
        let (name, accent) = *READY.iter().find(|t| t.0 == name)?;
        if accent == ACCENT {
            return Some(PURPLE);
        }
        let ([l, c, h], [l0, c0, h0]) = (to_lch(accent), to_lch(ACCENT));
        Some(Self { turn: h - h0, strength: c / c0, lift: (l - l0).clamp(-0.05, 0.1), black: name == "Black" })
    }

    pub fn own(hue: f32, strength: f32) -> Self {
        Self { turn: hue - to_lch(ACCENT)[2], strength, lift: 0.0, black: false }
    }

    pub fn of(ui: &Ui) -> Self {
        if ui.theme == OWN { Self::own(ui.theme_hue, ui.theme_strength) } else { Self::named(&ui.theme).unwrap_or(PURPLE) }
    }

    /// One of the purple theme's colours (0xRRGGBB), in this theme.
    pub fn shade(self, rgb: u32) -> u32 {
        self.lifted(rgb, 0.0)
    }

    fn lifted(self, rgb: u32, lift: f32) -> u32 {
        if self == PURPLE {
            return rgb;
        }
        let [l, c, h] = to_lch(rgb);
        let calm = if l < 0.35 { 0.7 } else { 1.0 }; // a dark red or green looks stronger than the dark purple
        let l = if self.black && l < 0.25 { l * 0.6 } else { l + lift };
        from_lch([l, c * self.strength * calm, h + self.turn])
    }

    pub fn accent(self) -> Color32 {
        color(self.lifted(ACCENT, self.lift))
    }

    /// Level meter, bottom to top. It always ends in red.
    pub fn meter(self) -> [(f32, u32); 5] {
        let near = if self == PURPLE { 0x9A45AC } else { mix(self.shade(0x6449B8), RED) };
        [(0.0, self.shade(0x2B55B5)), (0.55, self.shade(0x3864C4)), (0.72, self.shade(0x6449B8)), (0.88, near), (1.0, RED)]
    }
}

#[derive(Clone, Copy)]
pub struct Colors {
    pub text: Color32,
    pub soft: Color32,
    pub accent: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub edge: Color32,
    pub popup: Color32,
    pub dark: Color32,
    pub window: Color32,
    pub ring: Color32, // around a slider's dot
    pub line: Color32, // on the pad
    pub word: Color32,
}

impl Colors {
    fn new(t: Tone) -> Self {
        let c = |rgb| color(t.shade(rgb));
        Self {
            text: c(0xE2DEEE), soft: c(0xB4AECB), accent: t.accent(), hover: color(t.lifted(0x8C7DC6, t.lift)), pressed: c(0x5C4AA0), edge: c(0x2C2550), popup: c(0x120E28),
            dark: c(0x07060F), window: c(0x0C0818), ring: c(0x2A2448), line: c(0x2E2756), word: c(0x8A80B0),
        }
    }
}

thread_local!(static NOW: Cell<Colors> = Cell::new(Colors::new(PURPLE))); // only the window's thread draws

pub fn colors() -> Colors {
    NOW.get()
}

pub fn set(tone: Tone) {
    NOW.set(Colors::new(tone));
}

pub fn color(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

fn mix(a: u32, b: u32) -> u32 {
    [16, 8, 0].iter().fold(0, |all, s| all | (((a >> s & 0xFF) + (b >> s & 0xFF)) / 2) << s)
}

// ---- OKLCH (Bjorn Ottosson's OKLab, public domain): lightness 0..1, chroma, hue in degrees ----

fn linear(rgb: u32) -> [f32; 3] {
    [16, 8, 0].map(|s| {
        let v = (rgb >> s & 0xFF) as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    })
}

fn to_lch(rgb: u32) -> [f32; 3] {
    let [r, g, b] = linear(rgb);
    let l = (0.41222146 * r + 0.53633255 * g + 0.051445995 * b).cbrt();
    let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt();
    let s = (0.08830246 * r + 0.28171885 * g + 0.6299787 * b).cbrt();
    let (x, y) = (1.9779985 * l - 2.4285922 * m + 0.4505937 * s, 0.025904037 * l + 0.78277177 * m - 0.80867577 * s);
    [0.21045426 * l + 0.7936178 * m - 0.004072047 * s, x.hypot(y), y.atan2(x).to_degrees()]
}

/// A colour no screen can show gets less chroma, never another hue or lightness.
fn from_lch([light, chroma, hue]: [f32; 3]) -> u32 {
    let (y, x) = hue.to_radians().sin_cos();
    let rgb = |c: f32| {
        let (a, b) = (x * c, y * c);
        let l = (light + 0.39633778 * a + 0.21580376 * b).powi(3);
        let m = (light - 0.105561346 * a - 0.06385417 * b).powi(3);
        let s = (light - 0.08948418 * a - 1.2914855 * b).powi(3);
        [4.0767417 * l - 3.3077116 * m + 0.23096994 * s, -1.268438 * l + 2.6097574 * m - 0.34131938 * s, -0.0041960863 * l - 0.7034186 * m + 1.7076147 * s]
    };
    let fits = |c: f32| rgb(c).iter().all(|v| (-0.0005..=1.0005).contains(v));
    let (mut low, mut high) = (0.0, chroma);
    if fits(chroma) {
        low = chroma;
    } else {
        for _ in 0..12 {
            let middle = (low + high) / 2.0;
            if fits(middle) { low = middle } else { high = middle }
        }
    }
    rgb(low).iter().fold(0, |all, v| {
        let v = v.clamp(0.0, 1.0);
        let v = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        all << 8 | (v * 255.0).round() as u32
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: u32, b: u32) -> f32 {
        let light = |c| { let [r, g, b] = linear(c); 0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05 };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn colours_survive_the_way_there_and_back() {
        for rgb in [0x7766BA, 0x07060F, 0xE2DEEE, 0xBE4459, 0x3F9C8F, 0, 0xFFFFFF] {
            for s in [16, 8, 0] {
                assert!((rgb >> s & 0xFF_i32).abs_diff((from_lch(to_lch(rgb as u32)) >> s & 0xFF) as i32) <= 1, "{rgb:06X} -> {:06X}", from_lch(to_lch(rgb as u32)));
            }
        }
    }

    #[test]
    fn purple_is_the_original() {
        assert_eq!(Tone::of(&Ui::default()), PURPLE);
        assert_eq!(Tone::of(&Ui { theme: "from a newer version".into(), ..Default::default() }), PURPLE);
        assert_eq!(PURPLE.shade(0x5C4AA0), 0x5C4AA0);
        assert_eq!(Colors::new(PURPLE).accent, Color32::from_rgb(0x77, 0x66, 0xBA));
    }

    #[test]
    fn every_theme_is_readable() {
        let own = (0..36).flat_map(|h| [0.0, 0.5, 1.0, 1.5].map(|s| (format!("own {} {s}", h * 10), Tone::own(h as f32 * 10.0, s))));
        for (name, t) in READY.iter().map(|r| (r.0.to_string(), Tone::named(r.0).unwrap())).chain(own) {
            let accent = u32::from_str_radix(&t.accent().to_hex()[1..7], 16).unwrap();
            for back in [0x120E28, 0x141030, 0x1D103C] {
                assert!(contrast(t.shade(0xE2DEEE), t.shade(back)) > 11.0, "{name}: text");
                assert!(contrast(t.shade(0xB4AECB), t.shade(back)) > 7.0, "{name}: soft text");
                assert!(contrast(accent, t.shade(back)) > 3.0, "{name}: sliders");
            }
            for button in [0x5C4AA0, 0x4A3A8C, 0x324494] {
                assert!(contrast(0xFFFFFF, t.shade(button)) > 5.0, "{name}: white on a button that is on");
            }
        }
    }
}
