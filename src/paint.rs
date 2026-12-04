//! Drawing in logical units, which is what makes one layout fit every screen.
//!
//! The screen's short side is 720 units and its long side at least 960:
//! `scale` maps units to window points, so a 640×480 handheld, a 1280×720
//! window and a 4K monitor all see 720 units of height, a portrait 480×640
//! panel sees 720 units of width, and wider screens get more units. `dpi`
//! maps points to pixels on high-density displays. A `zoom` above 1 draws
//! everything larger: the short side then holds `720 / zoom` units and the
//! long side at least `960 / zoom`.

use crate::platform::fonts::{Fonts, Weight};
use crate::theme::{alpha, ColorScheme, Theme};
use raylib_sys::{self as ffi, Color, Rectangle, Vector2};
use std::ffi::CString;

/// Logical units along the screen's short side.
pub const SHORT_SIDE: f32 = 720.0;
/// The fewest logical units along the long side.
pub const MIN_LONG_SIDE: f32 = 960.0;

/// The scale and logical size for a window of `sw`×`sh` points.
pub fn logical_size(sw: f32, sh: f32) -> (f32, f32, f32) {
    zoomed_logical_size(sw, sh, 1.0)
}

/// The scale and logical size for a window of `sw`×`sh` points with
/// everything drawn `zoom` times as large.
pub fn zoomed_logical_size(sw: f32, sh: f32, zoom: f32) -> (f32, f32, f32) {
    let (short, long) = if sh <= sw { (sh, sw) } else { (sw, sh) };
    let zoom = zoom.max(0.5);
    let scale = (short * zoom / SHORT_SIDE).min(long * zoom / MIN_LONG_SIDE).max(0.05);
    (scale, sw / scale, sh / scale)
}

/// Measures text, so layout can wrap and fit it without a window in tests.
pub trait Measure {
    /// The width of `text` in logical units.
    fn text_width(&mut self, text: &str, size: f32, weight: Weight) -> f32;
}

/// `text` shortened with an ellipsis to fit `max_w`.
pub fn fit(m: &mut dyn Measure, text: &str, max_w: f32, size: f32, weight: Weight) -> String {
    if m.text_width(text, size, weight) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate: String = chars[..mid].iter().collect::<String>() + "…";
        if m.text_width(&candidate, size, weight) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    chars[..lo].iter().collect::<String>().trim_end().to_string() + "…"
}

/// Splits `text` into lines no wider than `max_w`, between words or CJK characters.
pub fn wrap(m: &mut dyn Measure, text: &str, max_w: f32, size: f32, weight: Weight) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let mut tokens: Vec<String> = Vec::new();
        let mut word = String::new();
        for c in para.chars() {
            if c.is_ascii_alphanumeric() || "'-./<>_@:,;!?)]}\"".contains(c) {
                word.push(c);
            } else {
                if !word.is_empty() {
                    tokens.push(std::mem::take(&mut word));
                }
                tokens.push(c.to_string());
            }
        }
        if !word.is_empty() {
            tokens.push(word);
        }
        // A word wider than the line (a URL, a file name) breaks between characters.
        let tokens: Vec<String> = tokens
            .into_iter()
            .flat_map(|tok| {
                if m.text_width(&tok, size, weight) <= max_w {
                    return vec![tok];
                }
                let mut parts = vec![String::new()];
                for c in tok.chars() {
                    let last = parts.last_mut().unwrap();
                    let mut next = last.clone();
                    next.push(c);
                    if !last.is_empty() && m.text_width(&next, size, weight) > max_w {
                        parts.push(c.to_string());
                    } else {
                        *last = next;
                    }
                }
                parts
            })
            .collect();
        let mut line = String::new();
        for tok in tokens {
            let candidate = format!("{line}{tok}");
            if !line.is_empty() && m.text_width(candidate.trim_end(), size, weight) > max_w {
                lines.push(line.trim_end().to_string());
                line = tok.trim_start().to_string();
            } else {
                line = candidate;
            }
        }
        lines.push(line.trim_end().to_string());
    }
    lines
}

pub struct Painter {
    pub scale: f32,
    pub dpi: f32,
    /// How much larger than the default layout everything is drawn; 1 by
    /// default. [`Painter::resize`] applies a change.
    pub zoom: f32,
    /// Logical width and height.
    pub w: f32,
    pub h: f32,
    pub theme: Theme,
    pub fonts: Fonts,
    /// Prepared pictures, by source and pixel size.
    pub images: crate::images::Images,
    /// Seconds since start, for animations.
    pub time: f64,
    /// How strongly the focus pulses, 0–1: it settles once the user stops, so
    /// an idle screen stays still and need not be redrawn.
    pub pulse: f32,
    /// Multiplies the opacity of everything drawn, for fading elements.
    pub opacity: f32,
    /// Moves everything drawn, in logical units, for sliding elements.
    pub origin: (f32, f32),
    /// Active clip rectangles in logical units, innermost last.
    clips: Vec<crate::geom::Rect>,
    widths: std::collections::HashMap<(String, u32, Weight), f32>,
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

fn segments(radius_px: f32) -> i32 {
    ((radius_px / 2.0).ceil() as i32).clamp(4, 24)
}

impl Measure for Painter {
    fn text_width(&mut self, text: &str, size: f32, weight: Weight) -> f32 {
        self.measure(text, size, weight)
    }
}

impl Painter {
    pub fn new(fonts: Fonts, theme: Theme) -> Painter {
        let mut p = Painter {
            scale: 1.0,
            dpi: 1.0,
            zoom: 1.0,
            w: MIN_LONG_SIDE,
            h: SHORT_SIDE,
            theme,
            fonts,
            images: crate::images::Images::default(),
            time: 0.0,
            pulse: 1.0,
            opacity: 1.0,
            origin: (0.0, 0.0),
            clips: Vec::new(),
            widths: std::collections::HashMap::new(),
        };
        p.resize();
        p
    }

    pub fn colors(&self) -> ColorScheme {
        self.theme.colors
    }

    /// Recomputes the scale from the window size and the zoom. True when it changed.
    pub fn resize(&mut self) -> bool {
        let (sw, sh) = unsafe { (ffi::GetScreenWidth() as f32, ffi::GetScreenHeight() as f32) };
        let dpi = unsafe { ffi::GetWindowScaleDPI().x }.max(1.0);
        let (scale, w, h) = zoomed_logical_size(sw.max(1.0), sh.max(1.0), self.zoom);
        let changed = (scale - self.scale).abs() > 1e-4
            || (dpi - self.dpi).abs() > 1e-4
            || (w - self.w).abs() > 0.5
            || (h - self.h).abs() > 0.5;
        if (scale - self.scale).abs() > 1e-4 || (dpi - self.dpi).abs() > 1e-4 {
            // Glyphs are rasterized for one pixel size; a new scale needs new atlases.
            self.fonts.clear();
            self.widths.clear();
        }
        self.scale = scale;
        self.dpi = dpi;
        self.w = w;
        self.h = h;
        changed
    }

    /// Call before each frame: rebuilds font atlases that lack characters seen since.
    pub fn begin_frame(&mut self) {
        if self.fonts.rebuild_if_needed() {
            self.widths.clear();
        }
    }

    /// Converts window points to logical units.
    pub fn to_logical(&self, x: f32, y: f32) -> (f32, f32) {
        (x / self.scale, y / self.scale)
    }

    fn rec(&self, x: f32, y: f32, w: f32, h: f32) -> Rectangle {
        let s = self.scale;
        let (x, y) = (x + self.origin.0, y + self.origin.1);
        Rectangle { x: x * s, y: y * s, width: w * s, height: h * s }
    }

    fn p(&self, x: f32, y: f32) -> Vector2 {
        v2((x + self.origin.0) * self.scale, (y + self.origin.1) * self.scale)
    }

    /// `c` faded by the current opacity.
    fn tint(&self, c: Color) -> Color {
        if self.opacity >= 1.0 {
            c
        } else {
            alpha(c, self.opacity)
        }
    }

    pub fn clear(&self, c: Color) {
        unsafe { ffi::ClearBackground(c) };
    }

    pub fn rect(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, c: Color) {
        let c = self.tint(c);
        if w <= 0.0 || h <= 0.0 || c.a == 0 {
            return;
        }
        let r = self.rec(x, y, w, h);
        unsafe {
            if radius <= 0.0 {
                ffi::DrawRectangleRec(r, c);
            } else {
                let roundness = (2.0 * radius / w.min(h)).min(1.0);
                ffi::DrawRectangleRounded(r, roundness, segments(radius * self.scale), c);
            }
        }
    }

    /// A texture stretched over the rectangle.
    pub fn texture(&self, tex: ffi::Texture2D, x: f32, y: f32, w: f32, h: f32, tint: Color) {
        if tex.id == 0 || w <= 0.0 || h <= 0.0 {
            return;
        }
        let src = Rectangle { x: 0.0, y: 0.0, width: tex.width as f32, height: tex.height as f32 };
        unsafe { ffi::DrawTexturePro(tex, src, self.rec(x, y, w, h), v2(0.0, 0.0), 0.0, self.tint(tint)) };
    }

    /// An outline drawn inside the rectangle's bounds.
    pub fn outline(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, thick: f32, c: Color) {
        let c = self.tint(c);
        if c.a == 0 || w <= thick || h <= thick {
            return;
        }
        let t = thick;
        let (x, y, w, h, radius) = (x + t / 2.0, y + t / 2.0, w - t, h - t, (radius - t / 2.0).max(0.5));
        let roundness = (2.0 * radius / w.min(h)).min(1.0);
        unsafe {
            ffi::DrawRectangleRoundedLinesEx(
                self.rec(x, y, w, h),
                roundness,
                segments(radius * self.scale),
                t * self.scale,
                c,
            );
        }
    }

    /// A soft drop shadow from stacked translucent rounded rectangles.
    pub fn shadow(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, spread: f32, strength: f32) {
        if spread <= 0.0 || strength <= 0.0 {
            return;
        }
        let steps = 5;
        for i in 0..steps {
            let f = (i + 1) as f32 / steps as f32;
            let grow = spread * f;
            let a = strength * (1.0 - f) * 0.4;
            self.rect(
                x - grow,
                y - grow + spread * 0.35,
                w + grow * 2.0,
                h + grow * 2.0,
                radius + grow,
                alpha(self.theme.colors.shadow, a),
            );
        }
    }

    pub fn gradient_v(&self, x: f32, y: f32, w: f32, h: f32, top: Color, bottom: Color) {
        let s = self.scale;
        let (x, y, top, bottom) = (x + self.origin.0, y + self.origin.1, self.tint(top), self.tint(bottom));
        unsafe {
            ffi::DrawRectangleGradientV(
                (x * s) as i32,
                (y * s) as i32,
                (w * s).ceil() as i32,
                (h * s).ceil() as i32,
                top,
                bottom,
            )
        };
    }

    pub fn circle(&self, cx: f32, cy: f32, r: f32, c: Color) {
        let c = self.tint(c);
        if c.a > 0 {
            unsafe { ffi::DrawCircleV(self.p(cx, cy), r * self.scale, c) };
        }
    }

    /// A disc fading from `inner` at the center to `outer` at the rim.
    pub fn circle_gradient(&self, cx: f32, cy: f32, r: f32, inner: Color, outer: Color) {
        let c = self.p(cx, cy);
        unsafe { ffi::DrawCircleGradient(c, r * self.scale, self.tint(inner), self.tint(outer)) };
    }

    /// An arc between angles in degrees, 0° pointing right and growing clockwise.
    pub fn ring(&self, cx: f32, cy: f32, inner: f32, outer: f32, start: f32, end: f32, c: Color) {
        let c = self.tint(c);
        if c.a == 0 {
            return;
        }
        let segs = (((end - start).abs() / 6.0).ceil() as i32).max(8);
        unsafe { ffi::DrawRing(self.p(cx, cy), inner * self.scale, outer * self.scale, start, end, segs, c) };
    }

    pub fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32, thick: f32, c: Color) {
        unsafe { ffi::DrawLineEx(self.p(x1, y1), self.p(x2, y2), thick * self.scale, self.tint(c)) };
        // Round caps keep thick strokes from looking cut off.
        if thick >= 2.0 {
            self.circle(x1, y1, thick / 2.0, c);
            self.circle(x2, y2, thick / 2.0, c);
        }
    }

    /// A filled triangle; the vertex order does not matter.
    pub fn triangle(&self, a: (f32, f32), b: (f32, f32), c: (f32, f32), color: Color) {
        let cross = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
        let (b, c) = if cross > 0.0 { (c, b) } else { (b, c) };
        unsafe { ffi::DrawTriangle(self.p(a.0, a.1), self.p(b.0, b.1), self.p(c.0, c.1), self.tint(color)) };
    }

    /// A rectangle of size (w, h) centered on (cx, cy), rotated by `deg`.
    pub fn rect_rot(&self, cx: f32, cy: f32, w: f32, h: f32, deg: f32, c: Color) {
        let s = self.scale;
        let (cx, cy) = (cx + self.origin.0, cy + self.origin.1);
        let r = Rectangle { x: cx * s, y: cy * s, width: w * s, height: h * s };
        unsafe { ffi::DrawRectanglePro(r, v2(w * s / 2.0, h * s / 2.0), deg, self.tint(c)) };
    }

    /// Restricts drawing to the rectangle, within any enclosing clip, until [`Painter::pop_clip`].
    pub fn push_clip(&mut self, r: crate::geom::Rect) {
        let r = match self.clips.last() {
            Some(outer) => outer.intersect(&r),
            None => r,
        };
        self.clips.push(r);
        self.apply_clip();
    }

    pub fn pop_clip(&mut self) {
        self.clips.pop();
        unsafe { ffi::EndScissorMode() };
        if !self.clips.is_empty() {
            self.apply_clip();
        }
    }

    fn apply_clip(&self) {
        if let Some(r) = self.clips.last() {
            let s = self.scale;
            let (x, y) = ((r.x * s).floor(), (r.y * s).floor());
            let (w, h) = ((r.right() * s).ceil() - x, (r.bottom() * s).ceil() - y);
            unsafe { ffi::BeginScissorMode(x as i32, y as i32, w.max(0.0) as i32, h.max(0.0) as i32) };
        }
    }

    fn face(&mut self, size: f32, weight: Weight) -> ffi::Font {
        let px = (size * self.scale * self.dpi).round() as u32;
        self.fonts.face(weight, px)
    }

    fn cstring(text: &str) -> CString {
        CString::new(text.replace('\0', "")).unwrap_or_default()
    }

    pub fn measure(&mut self, text: &str, size: f32, weight: Weight) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let key = (text.to_string(), size.to_bits(), weight);
        if let Some(w) = self.widths.get(&key) {
            return *w;
        }
        if self.fonts.ensure(text) {
            // New glyphs: the atlas, and every width measured with it, will be rebuilt.
            self.widths.clear();
        }
        let font = self.face(size, weight);
        let c = Self::cstring(text);
        let w = unsafe { ffi::MeasureTextEx(font, c.as_ptr(), size * self.scale, 0.0).x / self.scale };
        if self.widths.len() > 8192 {
            self.widths.clear();
        }
        self.widths.insert(key, w);
        w
    }

    /// Draws `text` with its top-left corner at (x, y) and returns its width.
    pub fn text(&mut self, text: &str, x: f32, y: f32, size: f32, weight: Weight, c: Color) -> f32 {
        let c = self.tint(c);
        if text.is_empty() || c.a == 0 {
            return 0.0;
        }
        let (x, y) = (x + self.origin.0, y + self.origin.1);
        if self.fonts.ensure(text) {
            self.widths.clear();
        }
        let font = self.face(size, weight);
        let cs = Self::cstring(text);
        let s = self.scale;
        unsafe {
            // Whole physical pixels keep glyphs sharp.
            let px = (x * s * self.dpi).round() / self.dpi;
            let py = (y * s * self.dpi).round() / self.dpi;
            ffi::DrawTextEx(font, cs.as_ptr(), v2(px, py), size * s, 0.0, c);
        }
        self.measure(text, size, weight)
    }

    /// Left-aligned text centered vertically on `cy`.
    pub fn text_mid(&mut self, text: &str, x: f32, cy: f32, size: f32, weight: Weight, c: Color) -> f32 {
        self.text(text, x, cy - size * self.fonts.midline(weight), size, weight, c)
    }

    /// Text centered on (cx, cy).
    pub fn text_center(&mut self, text: &str, cx: f32, cy: f32, size: f32, weight: Weight, c: Color) -> f32 {
        let w = self.measure(text, size, weight);
        self.text(text, cx - w / 2.0, cy - size * self.fonts.midline(weight), size, weight, c)
    }

    /// Right-aligned text ending at `right`, centered vertically on `cy`.
    pub fn text_right(&mut self, text: &str, right: f32, cy: f32, size: f32, weight: Weight, c: Color) -> f32 {
        let w = self.measure(text, size, weight);
        self.text(text, right - w, cy - size * self.fonts.midline(weight), size, weight, c)
    }

    /// Draws `glyph`, one of Phosphor's icons in the Runtime's Gizlet Sans, at
    /// text size `size` centered on (cx, cy). The icon's square is one em,
    /// about three quarters of the size. Without Gizlet Sans it draws nothing
    /// and returns false; check [`Fonts::has_phosphor`] to draw something else.
    pub fn phosphor(&mut self, glyph: char, cx: f32, cy: f32, size: f32, weight: Weight, c: Color) -> bool {
        let Some(middle) = self.fonts.phosphor_middle(weight) else {
            return false;
        };
        let text = glyph.to_string();
        let w = self.measure(&text, size, weight);
        self.text(&text, cx - w / 2.0, cy - size * middle, size, weight, c);
        true
    }

    /// `text` shortened with an ellipsis to fit `max_w`.
    pub fn fit(&mut self, text: &str, max_w: f32, size: f32, weight: Weight) -> String {
        fit(self, text, max_w, size, weight)
    }

    /// Splits `text` into lines no wider than `max_w`.
    pub fn wrap(&mut self, text: &str, max_w: f32, size: f32, weight: Weight) -> Vec<String> {
        wrap(self, text, max_w, size, weight)
    }

    /// The focus color: the primary color, pulsing toward its bright end while the user acts.
    pub fn focus_color(&self) -> Color {
        let c = self.theme.colors;
        let wave = (self.time * 3.2).sin() as f32 / 2.0;
        crate::theme::mix(c.primary, c.primary_bright, (0.5 + wave * self.pulse) * 0.75)
    }

    /// The focus ring around a rounded rectangle, with a short pop when focus arrives.
    pub fn focus_ring(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, pop: f32) {
        let gap = 3.0 + pop * 4.0;
        let thick = 4.0;
        let c = self.focus_color();
        let (x, y, w, h, r) =
            (x - gap - thick, y - gap - thick, w + 2.0 * (gap + thick), h + 2.0 * (gap + thick), radius + gap + thick);
        self.outline(x - 4.0, y - 4.0, w + 8.0, h + 8.0, r + 4.0, 6.0, alpha(c, 0.18));
        self.outline(x, y, w, h, r, thick, c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character half as wide as it is tall.
    pub struct Mono;

    impl Measure for Mono {
        fn text_width(&mut self, text: &str, size: f32, _: Weight) -> f32 {
            text.chars().count() as f32 * size * 0.5
        }
    }

    #[test]
    fn the_short_side_is_720_units() {
        assert_eq!(logical_size(640.0, 480.0), (480.0 / 720.0, 960.0, 720.0));
        assert_eq!(logical_size(1280.0, 720.0), (1.0, 1280.0, 720.0));
        // Portrait: the width is the short side.
        let (s, w, h) = logical_size(480.0, 640.0);
        assert_eq!((s, w, h), (480.0 / 720.0, 720.0, 960.0));
        // Square-ish screens keep at least 960 units along the long side.
        let (_, w, h) = logical_size(800.0, 720.0);
        assert!(w >= 960.0 && h < w);
    }

    #[test]
    fn zoom_draws_everything_larger() {
        assert_eq!(zoomed_logical_size(640.0, 480.0, 1.0), logical_size(640.0, 480.0));
        let (s, w, h) = zoomed_logical_size(640.0, 480.0, 1.2);
        assert!((s - 0.8).abs() < 1e-6 && (w - 800.0).abs() < 1e-3 && (h - 600.0).abs() < 1e-3);
        let (_, w, h) = zoomed_logical_size(480.0, 640.0, 1.2);
        assert!((w - 600.0).abs() < 1e-3 && (h - 800.0).abs() < 1e-3);
    }

    #[test]
    fn wraps_words_and_cjk_and_fits_with_an_ellipsis() {
        let lines = wrap(&mut Mono, "hello brave new world", 60.0, 10.0, Weight::Regular);
        assert_eq!(lines, ["hello brave", "new world"]);
        let lines = wrap(&mut Mono, "你好世界再见", 20.0, 10.0, Weight::Regular);
        assert_eq!(lines, ["你好世界", "再见"]);
        assert_eq!(fit(&mut Mono, "abcdefgh", 30.0, 10.0, Weight::Regular), "abcde…");
        let lines = wrap(&mut Mono, "see https://gizlet.io/x", 50.0, 10.0, Weight::Regular);
        assert!(lines.iter().all(|l| Mono.text_width(l, 10.0, Weight::Regular) <= 50.0), "{lines:?}");
        assert_eq!(lines.concat().replace(' ', ""), "seehttps://gizlet.io/x");
        assert_eq!(fit(&mut Mono, "abc", 30.0, 10.0, Weight::Regular), "abc");
    }
}
