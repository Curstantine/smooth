//! Colours: the accent taken from the wallpaper and the palettes built from it.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

pub const fn rgb(hex: u32) -> Color {
    Color { r: ((hex >> 16) & 255) as f32 / 255.0, g: ((hex >> 8) & 255) as f32 / 255.0, b: (hex & 255) as f32 / 255.0, a: 1.0 }
}

impl Color {
    pub const WHITE: Color = rgb(0xffffff);
    pub const BLACK: Color = rgb(0);
    pub const fn alpha(self, a: f32) -> Color {
        Color { a, ..self }
    }
    pub fn mix(self, o: Color, t: f32) -> Color {
        let m = |a: f32, b: f32| a + (b - a) * t;
        Color { r: m(self.r, o.r), g: m(self.g, o.g), b: m(self.b, o.b), a: m(self.a, o.a) }
    }
    pub fn luminance(self) -> f32 {
        let f = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        0.2126 * f(self.r) + 0.7152 * f(self.g) + 0.0722 * f(self.b)
    }
    pub fn contrast(self, o: Color) -> f32 {
        let (a, b) = (self.luminance(), o.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
    pub fn hsl(self) -> (f32, f32, f32) {
        let (mx, mn) = (self.r.max(self.g).max(self.b), self.r.min(self.g).min(self.b));
        let (l, d) = ((mx + mn) / 2.0, mx - mn);
        if d < 1e-5 {
            return (0.0, 0.0, l);
        }
        let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-5);
        let h = if mx == self.r {
            ((self.g - self.b) / d).rem_euclid(6.0)
        } else if mx == self.g {
            (self.b - self.r) / d + 2.0
        } else {
            (self.r - self.g) / d + 4.0
        };
        (h * 60.0, s.min(1.0), l)
    }
    pub fn from_hsl(h: f32, s: f32, l: f32) -> Color {
        let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let hp = h.rem_euclid(360.0) / 60.0;
        let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
        let (r, g, b) = match hp as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = l - c / 2.0;
        Color { r: r + m, g: g + m, b: b + m, a: 1.0 }
    }
    pub fn hex(self) -> String {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02x}{:02x}{:02x}", q(self.r), q(self.g), q(self.b))
    }
    pub fn parse(s: &str) -> Option<Color> {
        let h = s.trim().trim_start_matches('#');
        (h.len() == 6).then(|| u32::from_str_radix(h, 16).ok()).flatten().map(rgb)
    }
}

/// The hue covering the most of an image, weighted towards colours that read as colours.
/// `None` for a grey image.
pub fn accent(rgba: &[u8]) -> Option<Color> {
    let mut w = [0f32; 36];
    let mut sum = [(0f32, 0f32, 0f32); 36];
    let mut n = 0f32;
    for p in rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 128) {
        let c = Color { r: p[0] as f32 / 255.0, g: p[1] as f32 / 255.0, b: p[2] as f32 / 255.0, a: 1.0 };
        let (h, s, l) = c.hsl();
        n += 1.0;
        let k = s * (1.0 - (2.0 * l - 1.0).abs()).powf(0.7);
        if k < 0.06 {
            continue;
        }
        let i = (h / 10.0) as usize % 36;
        w[i] += k;
        sum[i].0 += c.r * k;
        sum[i].1 += c.g * k;
        sum[i].2 += c.b * k;
    }
    let smooth = |i: usize| w[i] + 0.6 * (w[(i + 1) % 36] + w[(i + 35) % 36]);
    let i = (0..36).max_by(|&a, &b| smooth(a).total_cmp(&smooth(b)))?;
    if w[i] < n * 0.004 || w[i] == 0.0 {
        return None;
    }
    let c = Color { r: sum[i].0 / w[i], g: sum[i].1 / w[i], b: sum[i].2 / w[i], a: 1.0 };
    Some(vivid(c))
}

/// Same hue, in the range where it works as an accent on dark and light glass.
pub fn vivid(c: Color) -> Color {
    let (h, s, l) = c.hsl();
    readable(Color::from_hsl(h, s.clamp(0.55, 0.85), l.clamp(0.58, 0.68)))
}
/// Same colour, only lighter where it would be lost on dark glass. A grey one stays grey.
pub fn readable(mut out: Color) -> Color {
    // Blues and violets look darker than their lightness says.
    for _ in 0..8 {
        if out.contrast(rgb(0x131318)) >= 5.0 {
            break;
        }
        out = out.mix(Color::WHITE, 0.08);
    }
    out
}

/// Dominant colour of a thin horizontal BGRA pixel strip sampled from the top of a window.
/// Clusters into 5-bit buckets so text, icons and caption buttons do not skew the header tint.
pub fn dominant_bar_color(bgra: &[u8]) -> Option<Color> {
    let pixels = bgra.len() / 4;
    if pixels == 0 {
        return None;
    }
    let step = (pixels / 64).max(1);
    let mut samples: Vec<(u8, u8, u8)> = Vec::with_capacity(pixels.div_ceil(step));
    let mut buckets: Vec<((u8, u8, u8), usize)> = Vec::new();
    for i in (0..pixels).step_by(step) {
        let off = i * 4;
        let (b, g, r) = (bgra[off], bgra[off + 1], bgra[off + 2]);
        samples.push((r, g, b));
        let key = (r >> 3, g >> 3, b >> 3);
        if let Some((_, count)) = buckets.iter_mut().find(|(k, _)| *k == key) {
            *count += 1;
        } else {
            buckets.push((key, 1));
        }
    }
    let (best_key, _) = buckets.into_iter().max_by_key(|(_, count)| *count)?;
    let (mut sr, mut sg, mut sb, mut n) = (0u32, 0u32, 0u32, 0u32);
    for &(r, g, b) in &samples {
        if (r >> 3, g >> 3, b >> 3) == best_key {
            sr += r as u32;
            sg += g as u32;
            sb += b as u32;
            n += 1;
        }
    }
    let (mr, mg, mb) = ((sr / n) as u8, (sg / n) as u8, (sb / n) as u8);
    let (mut fr, mut fg, mut fb, mut fn_) = (0f32, 0f32, 0f32, 0f32);
    for &(r, g, b) in &samples {
        if r.abs_diff(mr) <= 10 && g.abs_diff(mg) <= 10 && b.abs_diff(mb) <= 10 {
            fr += r as f32;
            fg += g as f32;
            fb += b as f32;
            fn_ += 1.0;
        }
    }
    (fn_ > 0.0).then_some(Color { r: fr / (fn_ * 255.0), g: fg / (fn_ * 255.0), b: fb / (fn_ * 255.0), a: 1.0 })
}

/// Whether two colours are close enough to ignore minor sampling jitter.
pub fn color_close(a: Color, b: Color) -> bool {
    (a.r - b.r).abs().max((a.g - b.g).abs()).max((a.b - b.b).abs()) <= 0.015
}

/// Whether dark foreground text has higher contrast than light text against `bg`.
pub fn prefer_dark_text(bg: Color) -> bool {
    bg.contrast(rgb(0x16161a)) > bg.contrast(rgb(0xf6f6f8))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub text: Color,
    pub dim: Color,
    pub faint: Color,
    pub card: Color,
    /// Buttons and the empty part of sliders, rings and switches.
    pub track: Color,
    /// What fields and pickers sit in, and what lies on top there: the chosen item.
    pub well: Color,
    pub raised: Color,
    /// Under the pointer.
    pub glow: Color,
    pub line: Color,
    pub accent: Color,
    pub on_accent: Color,
    /// Glass tint, top and bottom.
    pub tint: (Color, Color),
    /// Progressive top-bar tint stops (offset, colour), fading out at the bottom.
    pub bar: [(f32, Color); 5],
    /// The opaque fallback when Windows' transparency effects are off.
    pub solid: Color,
    pub rim: Color,
    pub good: Color,
    pub warn: Color,
    pub bad: Color,
}

impl Palette {
    pub fn new(dark: bool, accent: Color, strength: f32) -> Self {
        let (h, _, _) = accent.hsl();
        let strength = strength.clamp(0.3, 0.95);
        let t = ((strength - 0.30) / 0.65).clamp(0.0, 1.0);
        let on_accent = if accent.contrast(rgb(0x101014)) >= accent.contrast(Color::WHITE) { rgb(0x101014) } else { Color::WHITE };
        if dark {
            let base = Color::from_hsl(h, 0.16, 0.075);
            let deep = Color::from_hsl(h, 0.20, 0.055);
            let peak = 0.18 + 0.28 * t;
            let bar = [
                (0.00, Color::BLACK.alpha(peak)),
                (0.28, Color::BLACK.alpha(peak * 0.73)),
                (0.56, Color::BLACK.alpha(peak * 0.38)),
                (0.82, Color::BLACK.alpha(peak * 0.11)),
                (1.00, Color::BLACK.alpha(0.0)),
            ];
            Self {
                dark,
                text: rgb(0xf6f6f8),
                dim: Color::WHITE.alpha(0.66),
                faint: Color::WHITE.alpha(0.42),
                card: Color::WHITE.alpha(0.065),
                track: Color::WHITE.alpha(0.12),
                well: Color::WHITE.alpha(0.065),
                raised: Color::WHITE.alpha(0.17),
                glow: Color::WHITE.alpha(0.065),
                line: Color::WHITE.alpha(0.09),
                accent,
                on_accent,
                tint: (base.alpha(strength), deep.alpha((strength + 0.08).min(0.97))),
                bar,
                solid: Color::from_hsl(h, 0.10, 0.09),
                rim: Color::WHITE.alpha(0.16),
                good: rgb(0x4ade80),
                warn: rgb(0xfbbf24),
                bad: rgb(0xf87171),
            }
        } else {
            // White glass needs more body than black, or a dark wallpaper makes it look dirty.
            let strength = 1.0 - (1.0 - strength) * 0.62;
            let base = Color::from_hsl(h, 0.30, 0.97);
            let peak = 0.22 + 0.30 * t;
            let bar = [
                (0.00, Color::WHITE.alpha(peak)),
                (0.28, Color::WHITE.alpha(peak * 0.73)),
                (0.56, Color::WHITE.alpha(peak * 0.38)),
                (0.82, Color::WHITE.alpha(peak * 0.11)),
                (1.00, Color::WHITE.alpha(0.0)),
            ];
            let mut accent = accent;
            while accent.contrast(Color::WHITE) < 4.5 {
                accent = accent.mix(Color::BLACK, 0.06);
            }
            Self {
                dark,
                text: rgb(0x16161a),
                dim: Color::BLACK.alpha(0.62),
                faint: Color::BLACK.alpha(0.44),
                card: Color::WHITE.alpha(0.46),
                track: Color::BLACK.alpha(0.08),
                well: Color::BLACK.alpha(0.055),
                raised: Color::WHITE.alpha(0.88),
                glow: Color::BLACK.alpha(0.045),
                line: Color::BLACK.alpha(0.08),
                accent,
                on_accent: Color::WHITE,
                tint: (base.alpha(strength), base.mix(Color::from_hsl(h, 0.35, 0.9), 0.6).alpha((strength + 0.06).min(0.97))),
                bar,
                solid: Color::from_hsl(h, 0.16, 0.95),
                rim: Color::WHITE.alpha(0.7),
                good: rgb(0x16a34a),
                warn: rgb(0xb45309),
                bad: rgb(0xdc2626),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hsl_round_trip() {
        for c in [0x336699, 0xffcc00, 0x10ff80, 0x7f7f7f, 0xd76689] {
            let (h, s, l) = rgb(c).hsl();
            assert_eq!(Color::from_hsl(h, s, l).hex(), rgb(c).hex());
        }
    }
    #[test]
    fn a_dull_colour_becomes_readable_and_keeps_its_hue() {
        let c = readable(rgb(0x7b797d));
        assert!(c.contrast(rgb(0x131318)) >= 5.0);
        assert!(c.hsl().1 < 0.1, "grey stays grey");
        assert_eq!(readable(Color::WHITE), Color::WHITE);
    }
    #[test]
    fn accent_follows_the_image() {
        let img = |hex: u32, n: usize| [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255].repeat(n);
        let mut px = img(0x808080, 600);
        px.extend(img(0xd05070, 300));
        px.extend(img(0x3060c0, 100));
        let (h, ..) = accent(&px).unwrap().hsl();
        assert!(!(20.0..=330.0).contains(&h), "{h}");
        assert_eq!(accent(&img(0x404040, 100)), None);
        assert_eq!(accent(&[]), None);
    }
    #[test]
    fn text_is_readable_on_every_accent() {
        for h in (0..360).step_by(15) {
            for dark in [true, false] {
                let p = Palette::new(dark, vivid(Color::from_hsl(h as f32, 0.9, 0.4)), 0.7);
                assert!(p.text.contrast(p.solid) > 7.0);
                assert!(p.on_accent.contrast(p.accent) > 3.0, "hue {h} dark {dark}: {}", p.on_accent.contrast(p.accent));
            }
        }
    }
    #[test]
    fn top_bar_tint_is_lighter_and_progressive() {
        let accent = rgb(0x3b82f6);
        for dark in [true, false] {
            let expected_rgb = if dark { (Color::BLACK.r, Color::BLACK.g, Color::BLACK.b) } else { (Color::WHITE.r, Color::WHITE.g, Color::WHITE.b) };
            let mut prev_peak = 0.0;
            for strength in [0.3, 0.62, 0.95] {
                let p = Palette::new(dark, accent, strength);
                assert_eq!(p.bar[0].0, 0.0);
                assert_eq!(p.bar[4].0, 1.0);
                assert_eq!(p.bar[4].1.a, 0.0);
                for w in p.bar.windows(2) {
                    assert!(w[0].0 < w[1].0, "offsets must strictly increase");
                    assert!(w[0].1.a > w[1].1.a, "alphas must strictly decrease");
                }
                for (_, c) in p.bar {
                    assert_eq!((c.r, c.g, c.b), expected_rgb, "vignette stops must keep pure black/white RGB");
                }
                assert!(p.bar[0].1.a < p.tint.0.a, "bar must be lighter than glass tint");
                assert!(p.bar[0].1.a > prev_peak, "peak alpha must increase with strength");
                prev_peak = p.bar[0].1.a;
            }
        }
    }
    #[test]
    fn dominant_bar_color_extracts_header_and_ignores_outliers() {
        assert_eq!(dominant_bar_color(&[]), None);
        let px = |hex: u32, n: usize| [hex as u8, (hex >> 8) as u8, (hex >> 16) as u8, 255].repeat(n);
        let solid = dominant_bar_color(&px(0x1e1e1e, 128)).unwrap();
        assert_eq!(solid.hex(), "#1e1e1e");

        let mut noisy = px(0x202124, 85);
        noisy.extend(px(0xffffff, 10));
        noisy.extend(px(0xff3366, 5));
        let found = dominant_bar_color(&noisy).unwrap();
        assert!(color_close(found, rgb(0x202124)), "got {}", found.hex());

        let mut grad = Vec::with_capacity(64 * 4);
        for i in 0..64u8 {
            let v = 0x30 + (i / 16);
            grad.extend_from_slice(&[v, v, v, 255]);
        }
        let avg = dominant_bar_color(&grad).unwrap();
        assert!(color_close(avg, rgb(0x313131)), "got {}", avg.hex());
    }
    #[test]
    fn prefer_dark_text_matches_luminance() {
        assert!(prefer_dark_text(rgb(0xf3f3f3)));
        assert!(!prefer_dark_text(rgb(0x1e1e1e)));
        assert!(color_close(rgb(0x202124), rgb(0x212225)));
        assert!(!color_close(rgb(0x202124), rgb(0x303134)));
    }
}
