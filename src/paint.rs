//! Drawing in logical units, which is what makes one layout fit every screen.
//!
//! The screen's short side is 720 units and its long side at least 960:
//! `scale` maps units to window points, so a 640×480 handheld, a 1280×720
//! window and a 4K monitor all see 720 units of height, a portrait 480×640
//! panel sees 720 units of width, and wider screens get more units. `dpi`
//! maps points to pixels on high-density displays. A `zoom` above 1 draws
//! everything larger: the short side then holds `720 / zoom` units and the
//! long side at least `960 / zoom`.

use crate::platform::fonts::{bucket_px, Fonts, Weight};
use crate::theme::{alpha, ColorScheme, Theme};
use raylib_sys::{self as ffi, Color, Rectangle, Vector2};
use std::collections::{HashMap, HashSet};

mod backdrop;
mod sdf;

/// Shared 128×128 procedural shape atlas (antialiased disc + white center texel,
/// soft shadow disc, radial glow disc, 5-pointed rounded star SDF) so textured
/// helpers and analytical SDF quads batch into a single `RL_QUADS` stream.
const ATLAS_SIZE: usize = 128;
const ATLAS_F: f32 = ATLAS_SIZE as f32;
const DISC_R: f32 = 29.0;
const DISC_SPAN: f32 = 30.5;
const STAR_R: f32 = 26.0;
const STAR_SPAN: f32 = 30.0;
const STAR_SDF_SPREAD: f32 = 4.0;
const WHITE_UV: f32 = 32.0 / ATLAS_F;

struct ShapeAtlas {
    tex: ffi::Texture2D,
}

fn star_polygon(cx: f32, cy: f32, radius: f32) -> Vec<(f32, f32)> {
    use std::f32::consts::{FRAC_PI_2, PI, TAU};
    let inner = radius * 0.5;
    let round = radius * 0.16;
    let step = TAU / 10.0;
    let tip = (radius, 0.0);
    let valley = (inner * step.cos(), inner * step.sin());
    let (ex, ey) = (valley.0 - tip.0, valley.1 - tip.1);
    let half = (ey.abs() / (ex * ex + ey * ey).sqrt()).asin();
    let center = radius - round / half.sin();
    let sweep = FRAC_PI_2 - half;
    let arc = 4;
    let mut points = Vec::with_capacity(5 * (arc + 2));
    for index in 0..5 {
        let angle = index as f32 * TAU / 5.0 - FRAC_PI_2;
        let (ox, oy) = (cx + angle.cos() * center, cy + angle.sin() * center);
        for k in 0..=arc {
            let theta = angle - sweep + 2.0 * sweep * k as f32 / arc as f32;
            points.push((ox + theta.cos() * round, oy + theta.sin() * round));
        }
        let between = angle + PI / 5.0;
        points.push((cx + between.cos() * inner, cy + between.sin() * inner));
    }
    points
}

fn polygon_sdf(x: f32, y: f32, pts: &[(f32, f32)]) -> f32 {
    let mut inside = false;
    let mut min_sq = f32::INFINITY;
    let n = pts.len();
    for i in 0..n {
        let (ax, ay) = pts[i];
        let (bx, by) = pts[(i + 1) % n];
        if (ay > y) != (by > y) {
            let ix = ax + (y - ay) * (bx - ax) / (by - ay);
            if x < ix {
                inside = !inside;
            }
        }
        let (dx, dy) = (bx - ax, by - ay);
        let len_sq = dx * dx + dy * dy;
        let t = if len_sq > 1e-12 { (((x - ax) * dx + (y - ay) * dy) / len_sq).clamp(0.0, 1.0) } else { 0.0 };
        let d_sq = (x - (ax + dx * t)).powi(2) + (y - (ay + dy * t)).powi(2);
        if d_sq < min_sq {
            min_sq = d_sq;
        }
    }
    let dist = min_sq.sqrt();
    if inside {
        -dist
    } else {
        dist
    }
}

fn shape_atlas_pixels() -> Vec<Color> {
    let star_pts = star_polygon(96.0, 96.0, STAR_R);
    let mut pixels = vec![Color { r: 255, g: 255, b: 255, a: 0 }; ATLAS_SIZE * ATLAS_SIZE];
    for py in 0..ATLAS_SIZE {
        let row = py * ATLAS_SIZE;
        let fy = py as f32 + 0.5;
        for px in 0..ATLAS_SIZE {
            let fx = px as f32 + 0.5;
            let cov = if px < 64 && py < 64 {
                // Tile (0, 0): crisp antialiased disc centered at (32, 32), R = 29.
                let d = (fx - 32.0).hypot(fy - 32.0) - DISC_R;
                (0.5 - d).clamp(0.0, 1.0)
            } else if px >= 64 && py < 64 {
                // Tile (1, 0): soft drop shadow disc centered at (96, 32), fade 14..30.
                let d = (fx - 96.0).hypot(fy - 32.0);
                let t = ((d - 14.0) / 16.0).clamp(0.0, 1.0);
                (1.0 - t) * (1.0 - t)
            } else if px < 64 && py >= 64 {
                // Tile (0, 1): linear radial glow centered at (32, 96), fade 0..30.
                let t = ((fx - 32.0).hypot(fy - 96.0) / 30.0).clamp(0.0, 1.0);
                1.0 - t
            } else {
                // Tile (1, 1): signed distance field for 5-pointed rounded star centered at (96, 96).
                (0.5 - polygon_sdf(fx, fy, &star_pts) / (2.0 * STAR_SDF_SPREAD)).clamp(0.0, 1.0)
            };
            pixels[row + px].a = (cov * 255.0).round() as u8;
        }
    }
    pixels
}

/// CPU-side procedural shape atlas pixels, safe to compute on a worker thread
/// before `InitWindow()` and hand to [`Painter::with_shape_atlas`].
pub struct PreparedShapeAtlas {
    pixels: Vec<Color>,
}

/// Computes the 128×128 procedural shape atlas pixels on the CPU (zero GL calls).
pub fn prepare_shape_atlas_cpu() -> PreparedShapeAtlas {
    PreparedShapeAtlas { pixels: shape_atlas_pixels() }
}

/// Loads an `rlgl` render batch with the `vertexNormal` attribute bound on
/// every VAO, matching raylib's own `rlglInit()` setup for the default batch.
///
/// Upstream raylib's `rlLoadRenderBatch()` binds each VAO's normal VBO using
/// `RLGL.State.currentShaderLocs[RL_SHADER_LOC_VERTEX_NORMAL]`, which
/// `rlglInit()` resets to `-1` on the default shader immediately after loading
/// `RLGL.defaultBatch`. Calling `ffi::rlLoadRenderBatch()` directly while the
/// default shader is active leaves attribute location `2` (`vertexNormal`)
/// disabled and unbound in the new batch's VAOs, causing `Painter`'s analytical
/// SDF shader (which carries per-shape parameters in `vertexNormal`) to read
/// `(0, 0, 0)` and discard every fragment.
///
/// # Safety
/// Must be called on the main graphics thread after `InitWindow()`, while
/// raylib's default shader is active (outside `BeginShaderMode` /
/// [`Painter::draw_pass`]). The caller owns the returned batch and must unload
/// it with `ffi::rlUnloadRenderBatch()` before `CloseWindow()`.
pub unsafe fn load_render_batch(num_buffers: i32, buffer_elements: i32) -> ffi::rlRenderBatch {
    let locs = ffi::rlGetShaderLocsDefault();
    let saved = if !locs.is_null() {
        let slot = locs.add(ffi::rlShaderLocationIndex::RL_SHADER_LOC_VERTEX_NORMAL as usize);
        let prev = *slot;
        if prev < 0 {
            *slot = ffi::RL_DEFAULT_SHADER_ATTRIB_LOCATION_NORMAL as i32;
        }
        Some((slot, prev))
    } else {
        None
    };
    let batch = ffi::rlLoadRenderBatch(num_buffers, buffer_elements);
    if let Some((slot, prev)) = saved {
        *slot = prev;
    }
    batch
}

impl ShapeAtlas {
    fn new() -> Self {
        if !unsafe { ffi::IsWindowReady() } {
            return Self { tex: ffi::Texture2D { id: 0, width: 0, height: 0, mipmaps: 0, format: 0 } };
        }
        Self::from_pixels(shape_atlas_pixels())
    }

    fn from_pixels(mut pixels: Vec<Color>) -> Self {
        if !unsafe { ffi::IsWindowReady() } {
            return Self { tex: ffi::Texture2D { id: 0, width: 0, height: 0, mipmaps: 0, format: 0 } };
        }
        let image = ffi::Image {
            data: pixels.as_mut_ptr().cast(),
            width: ATLAS_SIZE as i32,
            height: ATLAS_SIZE as i32,
            mipmaps: 1,
            format: ffi::PixelFormat::PIXELFORMAT_UNCOMPRESSED_R8G8B8A8 as i32,
        };
        let tex = unsafe {
            let tex = ffi::LoadTextureFromImage(image);
            if tex.id != 0 {
                ffi::SetTextureFilter(tex, ffi::TextureFilter::TEXTURE_FILTER_BILINEAR as i32);
                ffi::SetTextureWrap(tex, ffi::TextureWrap::TEXTURE_WRAP_CLAMP as i32);
            }
            tex
        };
        Self { tex }
    }

    fn emit_quad(x0: f32, y0: f32, x1: f32, y1: f32, u0: f32, v0: f32, u1: f32, v1: f32) {
        unsafe {
            ffi::rlTexCoord2f(u0, v0);
            ffi::rlVertex2f(x0, y0);
            ffi::rlTexCoord2f(u0, v1);
            ffi::rlVertex2f(x0, y1);
            ffi::rlTexCoord2f(u1, v1);
            ffi::rlVertex2f(x1, y1);
            ffi::rlTexCoord2f(u1, v0);
            ffi::rlVertex2f(x1, y0);
        }
    }

    fn draw_9slice(&self, xs: [f32; 4], ys: [f32; 4], us: [f32; 4], vs: [f32; 4], c: Color, skip_center: bool) {
        unsafe {
            ffi::rlSetTexture(self.tex.id);
            ffi::rlBegin(ffi::RL_QUADS as i32);
            ffi::rlNormal3f(0.0, 0.0, 1.0);
            ffi::rlColor4ub(c.r, c.g, c.b, c.a);
            for iy in 0..3 {
                let (y0, y1) = (ys[iy], ys[iy + 1]);
                if y1 <= y0 + 0.01 {
                    continue;
                }
                for ix in 0..3 {
                    if skip_center && ix == 1 && iy == 1 {
                        continue;
                    }
                    let (x0, x1) = (xs[ix], xs[ix + 1]);
                    if x1 <= x0 + 0.01 {
                        continue;
                    }
                    Self::emit_quad(x0, y0, x1, y1, us[ix], vs[iy], us[ix + 1], vs[iy + 1]);
                }
            }
            ffi::rlEnd();
            ffi::rlSetTexture(0);
        }
    }
}

impl Drop for ShapeAtlas {
    fn drop(&mut self) {
        if self.tex.id != 0 && unsafe { ffi::IsWindowReady() } {
            unsafe { ffi::UnloadTexture(self.tex) };
        }
    }
}

/// Optional GPU fragment shader adding a premultiplied diagonal specular foil
/// sheen strictly inside a turned card's opaque silhouette (never illuminating
/// transparent padding or soft drop shadows).
struct FoilShader {
    shader: ffi::Shader,
    params_loc: i32,
}

impl FoilShader {
    fn load() -> Self {
        let empty = Self { shader: ffi::Shader { id: 0, locs: std::ptr::null_mut() }, params_loc: -1 };
        if !unsafe { ffi::IsWindowReady() } {
            return empty;
        }
        let ver = unsafe { ffi::rlGetVersion() };
        let fs: &'static std::ffi::CStr = if ver == ffi::rlGlVersion::RL_OPENGL_33 as i32 {
            c"#version 330
in vec2 fragTexCoord;
in vec4 fragColor;
out vec4 finalColor;
uniform sampler2D texture0;
uniform vec4 colDiffuse;
uniform vec4 foilParams;
void main() {
    vec4 texel = texture(texture0, fragTexCoord);
    vec4 base = texel * colDiffuse * fragColor;
    float diag = fragTexCoord.x * 0.78 + (1.0 - fragTexCoord.y) * 0.34;
    float d = abs(diag - foilParams.x);
    float sheen = smoothstep(foilParams.w, 0.0, d);
    float core = smoothstep(foilParams.w * 0.38, 0.0, d);
    float mask = smoothstep(0.55, 0.96, texel.a);
    float boost = (sheen * 0.55 + core * 0.45) * foilParams.y * mask;
    vec3 lit = min(base.rgb + vec3(boost * base.a), vec3(base.a));
    finalColor = vec4(lit, base.a);
}
"
        } else if ver == ffi::rlGlVersion::RL_OPENGL_ES_30 as i32 {
            c"#version 300 es
precision mediump float;
in vec2 fragTexCoord;
in vec4 fragColor;
out vec4 finalColor;
uniform sampler2D texture0;
uniform vec4 colDiffuse;
uniform vec4 foilParams;
void main() {
    vec4 texel = texture(texture0, fragTexCoord);
    vec4 base = texel * colDiffuse * fragColor;
    float diag = fragTexCoord.x * 0.78 + (1.0 - fragTexCoord.y) * 0.34;
    float d = abs(diag - foilParams.x);
    float sheen = smoothstep(foilParams.w, 0.0, d);
    float core = smoothstep(foilParams.w * 0.38, 0.0, d);
    float mask = smoothstep(0.55, 0.96, texel.a);
    float boost = (sheen * 0.55 + core * 0.45) * foilParams.y * mask;
    vec3 lit = min(base.rgb + vec3(boost * base.a), vec3(base.a));
    finalColor = vec4(lit, base.a);
}
"
        } else if ver == ffi::rlGlVersion::RL_OPENGL_ES_20 as i32 {
            c"#version 100
precision mediump float;
varying vec2 fragTexCoord;
varying vec4 fragColor;
uniform sampler2D texture0;
uniform vec4 colDiffuse;
uniform vec4 foilParams;
void main() {
    vec4 texel = texture2D(texture0, fragTexCoord);
    vec4 base = texel * colDiffuse * fragColor;
    float diag = fragTexCoord.x * 0.78 + (1.0 - fragTexCoord.y) * 0.34;
    float d = abs(diag - foilParams.x);
    float sheen = smoothstep(foilParams.w, 0.0, d);
    float core = smoothstep(foilParams.w * 0.38, 0.0, d);
    float mask = smoothstep(0.55, 0.96, texel.a);
    float boost = (sheen * 0.55 + core * 0.45) * foilParams.y * mask;
    vec3 lit = min(base.rgb + vec3(boost * base.a), vec3(base.a));
    gl_FragColor = vec4(lit, base.a);
}
"
        } else if ver == ffi::rlGlVersion::RL_OPENGL_21 as i32 {
            c"#version 120
varying vec2 fragTexCoord;
varying vec4 fragColor;
uniform sampler2D texture0;
uniform vec4 colDiffuse;
uniform vec4 foilParams;
void main() {
    vec4 texel = texture2D(texture0, fragTexCoord);
    vec4 base = texel * colDiffuse * fragColor;
    float diag = fragTexCoord.x * 0.78 + (1.0 - fragTexCoord.y) * 0.34;
    float d = abs(diag - foilParams.x);
    float sheen = smoothstep(foilParams.w, 0.0, d);
    float core = smoothstep(foilParams.w * 0.38, 0.0, d);
    float mask = smoothstep(0.55, 0.96, texel.a);
    float boost = (sheen * 0.55 + core * 0.45) * foilParams.y * mask;
    vec3 lit = min(base.rgb + vec3(boost * base.a), vec3(base.a));
    gl_FragColor = vec4(lit, base.a);
}
"
        } else {
            return empty;
        };
        let shader = unsafe { ffi::LoadShaderFromMemory(std::ptr::null(), fs.as_ptr()) };
        if shader.id == 0 {
            return empty;
        }
        let params_loc = unsafe { ffi::GetShaderLocation(shader, c"foilParams".as_ptr()) };
        if params_loc < 0 {
            unsafe { ffi::UnloadShader(shader) };
            return empty;
        }
        Self { shader, params_loc }
    }
}

impl Drop for FoilShader {
    fn drop(&mut self) {
        if self.shader.id != 0 && unsafe { ffi::IsWindowReady() } {
            unsafe { ffi::UnloadShader(self.shader) };
        }
    }
}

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

/// `text` shortened with an ellipsis to fit `max_w`, or empty if even the ellipsis won't fit.
pub fn fit(m: &mut dyn Measure, text: &str, max_w: f32, size: f32, weight: Weight) -> String {
    if m.text_width(text, size, weight) <= max_w {
        return text.to_string();
    }
    let mut ends: Vec<usize> = Vec::new();
    for (idx, c) in text.char_indices() {
        ends.push(idx + c.len_utf8());
    }
    let (mut lo, mut hi) = (0usize, ends.len());
    let mut scratch = String::with_capacity(text.len() + 3);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        scratch.clear();
        if mid > 0 {
            scratch.push_str(&text[..ends[mid - 1]]);
        }
        scratch.push('…');
        if m.text_width(&scratch, size, weight) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 && m.text_width("…", size, weight) > max_w {
        return String::new();
    }
    let prefix = if lo > 0 { text[..ends[lo - 1]].trim_end() } else { "" };
    let mut out = String::with_capacity(prefix.len() + 3);
    out.push_str(prefix);
    out.push('…');
    out
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '\'' | '-' | '.' | '/' | '<' | '>' | '_' | '@' | ':' | ',' | ';' | '!' | '?' | ')' | ']' | '}' | '"'
        )
}

/// Full-width punctuation that may not start a line.
fn closes_cjk(c: char) -> bool {
    matches!(
        c,
        '，' | '。'
            | '、'
            | '；'
            | '：'
            | '？'
            | '！'
            | '）'
            | '」'
            | '』'
            | '”'
            | '’'
            | '》'
            | '〉'
            | '】'
            | '…'
            | '％'
    )
}

/// Splits `text` into lines no wider than `max_w`, between words or CJK
/// characters, never with a line starting in punctuation such as `，`.
pub fn wrap(m: &mut dyn Measure, text: &str, max_w: f32, size: f32, weight: Weight) -> Vec<String> {
    let mut lines = Vec::new();
    let mut raw_tokens: Vec<(usize, usize)> = Vec::new();
    let mut pieces: Vec<(usize, usize)> = Vec::new();
    for para in text.split('\n') {
        raw_tokens.clear();
        let mut word_start: Option<usize> = None;
        for (idx, c) in para.char_indices() {
            if is_word_char(c) {
                if word_start.is_none() {
                    word_start = Some(idx);
                }
            } else {
                if let Some(ws) = word_start.take() {
                    raw_tokens.push((ws, idx));
                }
                let end = idx + c.len_utf8();
                if closes_cjk(c) && raw_tokens.last().is_some_and(|last| last.1 == idx) {
                    while raw_tokens.len() >= 2
                        && para[raw_tokens.last().unwrap().0..raw_tokens.last().unwrap().1]
                            .chars()
                            .all(char::is_whitespace)
                    {
                        raw_tokens.pop();
                    }
                    raw_tokens.last_mut().unwrap().1 = end;
                } else {
                    raw_tokens.push((idx, end));
                }
            }
        }
        if let Some(ws) = word_start {
            raw_tokens.push((ws, para.len()));
        }

        // A word wider than the line (a URL, a file name) breaks between characters.
        pieces.clear();
        for &(ts, te) in &raw_tokens {
            let tok = &para[ts..te];
            if m.text_width(tok, size, weight) <= max_w {
                pieces.push((ts, te));
                continue;
            }
            let mut sub_start = ts;
            let mut sub_end = ts;
            let mut last_non_close = ts;
            for (rel, c) in tok.char_indices() {
                let abs_start = ts + rel;
                let abs_end = abs_start + c.len_utf8();
                if sub_end > sub_start && m.text_width(&para[sub_start..abs_end], size, weight) > max_w {
                    if closes_cjk(c) && last_non_close > sub_start {
                        pieces.push((sub_start, last_non_close));
                        sub_start = last_non_close;
                    } else {
                        pieces.push((sub_start, sub_end));
                        sub_start = abs_start;
                    }
                    last_non_close = sub_start;
                }
                if !closes_cjk(c) && !c.is_whitespace() {
                    last_non_close = abs_start;
                }
                sub_end = abs_end;
            }
            if sub_end > sub_start {
                pieces.push((sub_start, sub_end));
            }
        }

        let para_start = lines.len();
        let mut line: Option<(usize, usize)> = None;
        for &(ts, te) in &pieces {
            match line {
                None => {
                    if lines.len() > para_start {
                        let tok = &para[ts..te];
                        let trimmed = tok.trim_start();
                        if !trimmed.is_empty() {
                            let skip = tok.len() - trimmed.len();
                            line = Some((ts + skip, te));
                        }
                    } else {
                        line = Some((ts, te));
                    }
                }
                Some((ls, le)) => {
                    if m.text_width(para[ls..te].trim_end(), size, weight) > max_w {
                        lines.push(para[ls..le].trim_end().to_string());
                        let tok = &para[ts..te];
                        let trimmed = tok.trim_start();
                        if trimmed.is_empty() {
                            line = None;
                        } else {
                            let skip = tok.len() - trimmed.len();
                            line = Some((ts + skip, te));
                        }
                    } else {
                        line = Some((ls, te));
                    }
                }
            }
        }
        if let Some((ls, le)) = line {
            lines.push(para[ls..le].trim_end().to_string());
        } else if lines.len() == para_start {
            lines.push(String::new());
        }
    }
    lines
}

pub struct Painter {
    pub scale: f32,
    pub dpi: f32,
    /// Actual framebuffer pixels per window point (`GetRenderWidth() / GetScreenWidth()`),
    /// and `1.0` while painting into an off-screen [`Target`].
    px_per_pt: f32,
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
    /// Off-screen pictures by `(owner, key)`, those used/prepared this frame, and active owners.
    targets: HashMap<(u64, u64), Target>,
    targets_used: HashSet<(u64, u64)>,
    targets_prepared: HashSet<(u64, u64)>,
    targets_owners: HashSet<u64>,
    frame_seq: u64,
    widths: HashMap<(u32, Weight, u32), HashMap<String, f32>>,
    widths_count: usize,
    shapes: std::cell::RefCell<Option<ShapeAtlas>>,
    ui_shader: std::cell::RefCell<Option<sdf::UiShader>>,
    ui_shader_depth: std::cell::Cell<u32>,
    ui_shader_bound: std::cell::Cell<bool>,
    foil: std::cell::RefCell<Option<FoilShader>>,
    /// The page under frosted glass, from [`Painter::begin_backdrop`].
    backdrop: Option<backdrop::Backdrop>,
}

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

fn segments(radius_px: f32) -> i32 {
    // Keep >= 4: raylib treats segments < 4 in DrawRectangleRoundedLinesEx as
    // auto-tessellation (12–20+ segments per corner).
    ((radius_px * 0.25).ceil() as i32).clamp(4, 5)
}

impl Measure for Painter {
    fn text_width(&mut self, text: &str, size: f32, weight: Weight) -> f32 {
        self.measure(text, size, weight)
    }
}

impl Painter {
    pub fn new(fonts: Fonts, theme: Theme) -> Painter {
        let initial_shapes = if unsafe { ffi::IsWindowReady() } { Some(ShapeAtlas::new()) } else { None };
        Self::init(fonts, theme, initial_shapes)
    }

    /// Creates a [`Painter`] using a [`PreparedShapeAtlas`] precomputed off the
    /// main thread before `InitWindow()`.
    pub fn with_shape_atlas(fonts: Fonts, theme: Theme, prepared: PreparedShapeAtlas) -> Painter {
        let initial_shapes =
            if unsafe { ffi::IsWindowReady() } { Some(ShapeAtlas::from_pixels(prepared.pixels)) } else { None };
        Self::init(fonts, theme, initial_shapes)
    }

    fn init(fonts: Fonts, theme: Theme, shapes: Option<ShapeAtlas>) -> Painter {
        let mut p = Painter {
            scale: 1.0,
            dpi: 1.0,
            px_per_pt: 1.0,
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
            targets: HashMap::new(),
            targets_used: HashSet::new(),
            targets_prepared: HashSet::new(),
            targets_owners: HashSet::new(),
            frame_seq: 0,
            widths: HashMap::new(),
            widths_count: 0,
            shapes: std::cell::RefCell::new(shapes),
            ui_shader: std::cell::RefCell::new(None),
            ui_shader_depth: std::cell::Cell::new(0),
            ui_shader_bound: std::cell::Cell::new(false),
            foil: std::cell::RefCell::new(None),
            backdrop: None,
        };
        p.resize();
        p
    }

    fn with_atlas<R>(&self, f: impl FnOnce(&ShapeAtlas) -> R) -> Option<R> {
        let mut slot = self.shapes.borrow_mut();
        let atlas = slot.get_or_insert_with(ShapeAtlas::new);
        (atlas.tex.id != 0).then(|| f(atlas))
    }

    fn atlas_tex_id(&self) -> u32 {
        self.with_atlas(|a| a.tex.id).unwrap_or_else(|| unsafe { ffi::rlGetTextureIdDefault() })
    }

    fn ensure_ui_shader(&self) -> Option<ffi::Shader> {
        let mut slot = self.ui_shader.borrow_mut();
        let ui = slot.get_or_insert_with(sdf::UiShader::load);
        ui.ready().then_some(ui.shader)
    }

    /// Starts a batched analytical-SDF UI pass so shapes, text, icons and
    /// images share one shader without mid-pass batch flushes. Nested calls
    /// are reference-counted; pair every call with [`Painter::end_pass`], or
    /// prefer [`Painter::draw_pass`].
    pub fn begin_pass(&self) {
        let depth = self.ui_shader_depth.get();
        if depth == 0 && !self.ui_shader_bound.get() {
            if let Some(shader) = self.ensure_ui_shader() {
                unsafe { ffi::BeginShaderMode(shader) };
                self.ui_shader_bound.set(true);
            }
        }
        self.ui_shader_depth.set(depth + 1);
    }

    /// Ends a pass started with [`Painter::begin_pass`].
    pub fn end_pass(&self) {
        let depth = self.ui_shader_depth.get();
        if depth == 0 {
            return;
        }
        let next = depth - 1;
        self.ui_shader_depth.set(next);
        if next == 0 && self.ui_shader_bound.replace(false) {
            unsafe { ffi::EndShaderMode() };
        }
    }

    /// Runs `draw` inside a batched analytical-SDF UI pass so every shape and
    /// text call in the frame shares one shader with zero extra flushes.
    pub fn draw_pass<R>(&mut self, draw: impl FnOnce(&mut Painter) -> R) -> R {
        self.begin_pass();
        let out = draw(self);
        self.end_pass();
        out
    }

    /// Temporarily leaves any active [`Painter::begin_pass`] UI shader so
    /// `draw` can bind its own raylib shader (`BeginShaderMode`/`EndShaderMode`)
    /// or emit raw vertices without clobbering the batched UI pass.
    ///
    /// Any [`Painter`] drawing made inside `draw` still binds the UI shader as
    /// needed, and the outer pass is restored automatically when `draw` returns.
    pub fn without_pass<R>(&self, draw: impl FnOnce() -> R) -> R {
        struct Guard<'a>(&'a Painter, SuspendedPass);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.resume_pass(self.1);
            }
        }
        let _guard = Guard(self, self.suspend_pass());
        draw()
    }

    /// Temporarily leaves the active UI shader before binding another shader
    /// or invoking arbitrary external rendering; pair with [`Self::resume_pass`].
    pub(crate) fn suspend_pass(&self) -> SuspendedPass {
        let depth = self.ui_shader_depth.replace(0);
        if self.ui_shader_bound.replace(false) {
            unsafe { ffi::EndShaderMode() };
        }
        SuspendedPass { depth }
    }

    /// Restores the UI shader after [`Self::suspend_pass`].
    pub(crate) fn resume_pass(&self, suspended: SuspendedPass) {
        if suspended.depth == 0 {
            return;
        }
        let prev = self.ui_shader_depth.get();
        self.ui_shader_depth.set(prev + suspended.depth);
        if !self.ui_shader_bound.get() {
            if let Some(shader) = self.ensure_ui_shader() {
                unsafe { ffi::BeginShaderMode(shader) };
                self.ui_shader_bound.set(true);
            }
        }
    }

    /// Runs `f(tex_id)` with the unified analytical SDF shader bound. When
    /// already inside a pass (`begin_pass`/`draw_pass`), emits directly into
    /// the current batch with zero shader switch.
    fn with_sdf(&self, f: impl FnOnce(u32)) -> bool {
        let Some(shader) = self.ensure_ui_shader() else {
            return false;
        };
        let tex_id = self.atlas_tex_id();
        if self.ui_shader_bound.get() {
            f(tex_id);
        } else {
            unsafe { ffi::BeginShaderMode(shader) };
            f(tex_id);
            unsafe { ffi::EndShaderMode() };
        }
        true
    }

    fn with_foil<R>(&self, f: impl FnOnce(&FoilShader) -> R) -> Option<R> {
        let mut slot = self.foil.borrow_mut();
        let foil = slot.get_or_insert_with(FoilShader::load);
        (foil.shader.id != 0 && foil.params_loc >= 0).then(|| f(foil))
    }

    fn clear_widths(&mut self) {
        self.widths.clear();
        self.widths_count = 0;
    }

    pub fn colors(&self) -> ColorScheme {
        self.theme.colors
    }

    /// Recomputes the scale from the window size and the zoom. True when it changed.
    pub fn resize(&mut self) -> bool {
        let (sw, sh, rw, dpi) = if unsafe { ffi::IsWindowReady() } {
            unsafe {
                (
                    ffi::GetScreenWidth() as f32,
                    ffi::GetScreenHeight() as f32,
                    ffi::GetRenderWidth() as f32,
                    ffi::GetWindowScaleDPI().x.max(1.0),
                )
            }
        } else {
            (MIN_LONG_SIDE, SHORT_SIDE, MIN_LONG_SIDE, 1.0)
        };
        let px_per_pt = if sw > 0.0 && rw > 0.0 { (rw / sw).max(0.5) } else { 1.0 };
        let (scale, w, h) = zoomed_logical_size(sw.max(1.0), sh.max(1.0), self.zoom);
        let changed = (scale - self.scale).abs() > 1e-4
            || (dpi - self.dpi).abs() > 1e-4
            || (px_per_pt - self.px_per_pt).abs() > 1e-4
            || (w - self.w).abs() > 0.5
            || (h - self.h).abs() > 0.5;
        if (scale - self.scale).abs() > 1e-4 || (dpi - self.dpi).abs() > 1e-4 {
            // Widths depend on logical scale and bucket selection; bucketed font
            // atlases are keyed by physical pixels and stay valid across resizes.
            self.clear_widths();
        }
        self.scale = scale;
        self.dpi = dpi;
        self.px_per_pt = px_per_pt;
        self.w = w;
        self.h = h;
        self.fonts.sync_body_bucket_for_scale(scale, dpi);
        changed
    }

    /// Call before each frame: incrementally uploads newly seen glyphs into
    /// their pixel buckets and resets per-frame prepared off-screen target state.
    pub fn begin_frame(&mut self) {
        self.frame_seq = self.frame_seq.wrapping_add(1);
        self.targets_prepared.clear();
        self.fonts.rebuild_if_needed();
    }

    /// Queues the glyphs of `text` for the `(weight, size)` pixel bucket so the
    /// next [`Painter::begin_frame`] uploads them ahead of `BeginDrawing()`.
    pub fn prewarm_text(&mut self, text: &str, size: f32, weight: Weight) {
        if text.is_empty() {
            return;
        }
        let px = (size * self.scale * self.dpi).round().max(1.0) as u32;
        self.fonts.ensure_for(weight, px, text);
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

    /// Emits a single analytical SDF rounded-box quad in physical pixel units.
    #[allow(clippy::too_many_arguments)]
    fn sdf_round_box(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, c: Color, mode: f32) -> bool {
        let r = self.rec(x, y, w, h);
        let k = self.px_per_pt;
        let hx = r.width * k * 0.5;
        let hy = r.height * k * 0.5;
        let rad = (radius * self.scale * k).min(hx).min(hy).max(0.0);
        let pad_px = 1.0f32;
        let pad_pt = pad_px / k;
        let (x0, y0, x1, y1) = (r.x - pad_pt, r.y - pad_pt, r.x + r.width + pad_pt, r.y + r.height + pad_pt);
        let (lx, ly) = (hx + pad_px, hy + pad_px);
        self.with_sdf(|tex_id| unsafe {
            ffi::rlCheckRenderBatchLimit(4);
            ffi::rlSetTexture(tex_id);
            ffi::rlBegin(ffi::RL_QUADS as i32);
            ffi::rlNormal3f(hx, hy, rad);
            ffi::rlColor4ub(c.r, c.g, c.b, c.a);
            ffi::rlTexCoord2f(-lx, -ly);
            ffi::rlVertex3f(x0, y0, mode);
            ffi::rlTexCoord2f(-lx, ly);
            ffi::rlVertex3f(x0, y1, mode);
            ffi::rlTexCoord2f(lx, ly);
            ffi::rlVertex3f(x1, y1, mode);
            ffi::rlTexCoord2f(lx, -ly);
            ffi::rlVertex3f(x1, y0, mode);
            ffi::rlEnd();
            ffi::rlNormal3f(0.0, 0.0, 1.0);
            ffi::rlSetTexture(0);
        })
    }

    pub fn rect(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, c: Color) {
        let c = self.tint(c);
        if w <= 0.0 || h <= 0.0 || c.a == 0 {
            return;
        }
        let mut r = self.rec(x, y, w, h);
        let rad = (radius * self.scale).min(r.width * 0.5).min(r.height * 0.5);
        if rad <= 0.01 {
            // Sharp axis-aligned rectangle: keep seamless on abutting edges
            // (e.g. scrim cutouts), and pixel-snap sub-pixel hairlines with
            // energy-conserving alpha so 1 lu dividers stay uniform at 640×480.
            let k = self.px_per_pt;
            let mut col = c;
            let (wp, hp) = (r.width * k, r.height * k);
            if hp < 1.25 && wp >= 2.0 {
                let py = (r.y * k).round();
                if hp < 1.0 {
                    col.a = (col.a as f32 * hp).round() as u8;
                    if col.a == 0 {
                        return;
                    }
                }
                r.y = py / k;
                r.height = 1.0 / k;
            } else if wp < 1.25 && hp >= 2.0 {
                let px = (r.x * k).round();
                if wp < 1.0 {
                    col.a = (col.a as f32 * wp).round() as u8;
                    if col.a == 0 {
                        return;
                    }
                }
                r.x = px / k;
                r.width = 1.0 / k;
            }
            if self
                .with_atlas(|atlas| unsafe {
                    ffi::rlSetTexture(atlas.tex.id);
                    ffi::rlBegin(ffi::RL_QUADS as i32);
                    ffi::rlNormal3f(0.0, 0.0, 1.0);
                    ffi::rlColor4ub(col.r, col.g, col.b, col.a);
                    ShapeAtlas::emit_quad(
                        r.x,
                        r.y,
                        r.x + r.width,
                        r.y + r.height,
                        WHITE_UV,
                        WHITE_UV,
                        WHITE_UV,
                        WHITE_UV,
                    );
                    ffi::rlEnd();
                    ffi::rlSetTexture(0);
                })
                .is_none()
            {
                unsafe { ffi::DrawRectangleRec(r, col) };
            }
            return;
        }
        if self.sdf_round_box(x, y, w, h, radius, c, sdf::MODE_ROUND_BOX) {
            return;
        }
        if rad <= 48.0
            && self
                .with_atlas(|atlas| unsafe {
                    // 7-quad rounded rect fallback when programmable shaders are unavailable.
                    let pad = rad * ((DISC_SPAN - DISC_R) / DISC_R);
                    let u0 = (32.0 - DISC_SPAN) / ATLAS_F;
                    let u1 = (32.0 + DISC_SPAN) / ATLAS_F;
                    let (x0, x1, x2, x3) = (r.x - pad, r.x + rad, r.x + r.width - rad, r.x + r.width + pad);
                    let (y0, y1, y2, y3) = (r.y - pad, r.y + rad, r.y + r.height - rad, r.y + r.height + pad);
                    ffi::rlSetTexture(atlas.tex.id);
                    ffi::rlBegin(ffi::RL_QUADS as i32);
                    ffi::rlNormal3f(0.0, 0.0, 1.0);
                    ffi::rlColor4ub(c.r, c.g, c.b, c.a);
                    ShapeAtlas::emit_quad(x0, y0, x1, y1, u0, u0, WHITE_UV, WHITE_UV);
                    if x2 > x1 + 0.01 {
                        ShapeAtlas::emit_quad(x1, y0, x2, y1, WHITE_UV, u0, WHITE_UV, WHITE_UV);
                    }
                    ShapeAtlas::emit_quad(x2, y0, x3, y1, WHITE_UV, u0, u1, WHITE_UV);
                    if y2 > y1 + 0.01 {
                        ShapeAtlas::emit_quad(r.x, y1, r.x + r.width, y2, WHITE_UV, WHITE_UV, WHITE_UV, WHITE_UV);
                    }
                    ShapeAtlas::emit_quad(x0, y2, x1, y3, u0, WHITE_UV, WHITE_UV, u1);
                    if x2 > x1 + 0.01 {
                        ShapeAtlas::emit_quad(x1, y2, x2, y3, WHITE_UV, WHITE_UV, WHITE_UV, u1);
                    }
                    ShapeAtlas::emit_quad(x2, y2, x3, y3, WHITE_UV, WHITE_UV, u1, u1);
                    ffi::rlEnd();
                    ffi::rlSetTexture(0);
                })
                .is_some()
        {
            return;
        }
        unsafe {
            let roundness = (2.0 * radius / w.min(h)).min(1.0);
            ffi::DrawRectangleRounded(r, roundness, segments(radius * self.scale), c);
        }
    }

    /// A rectangle with only its top two corners rounded.
    pub(crate) fn rect_top_rounded(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, c: Color) {
        let c = self.tint(c);
        if w <= 0.0 || h <= 0.0 || c.a == 0 {
            return;
        }
        if radius * self.scale <= 0.01 {
            self.rect(x, y, w, h, 0.0, c);
            return;
        }
        if self.sdf_round_box(x, y, w, h, radius, c, sdf::MODE_ROUND_BOX_TOP) {
            return;
        }
        let r = radius.min(h * 0.5);
        self.rect(x, y, w, h, r, c);
        let sq = r.min((h - r).max(0.0));
        if sq > 0.0 {
            self.rect(x, y + h - sq, w, sq, 0.0, c);
        }
    }

    /// A rectangle with only its bottom two corners rounded.
    pub(crate) fn rect_bottom_rounded(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, c: Color) {
        let c = self.tint(c);
        if w <= 0.0 || h <= 0.0 || c.a == 0 {
            return;
        }
        if radius * self.scale <= 0.01 {
            self.rect(x, y, w, h, 0.0, c);
            return;
        }
        if self.sdf_round_box(x, y, w, h, radius, c, sdf::MODE_ROUND_BOX_BOTTOM) {
            return;
        }
        let r = radius.min(h * 0.5);
        self.rect(x, y, w, h, r, c);
        let sq = r.min((h - r).max(0.0));
        if sq > 0.0 {
            self.rect(x, y, w, sq, 0.0, c);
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

    /// Emits 1 quad (small) or 4 non-overlapping exact integer-pixel-snapped
    /// hollow strips (large) for an analytical SDF frame or shadow.
    #[allow(clippy::too_many_arguments)]
    fn emit_sdf_hollow(
        &self,
        cx: f32,
        cy: f32,
        hx: f32,
        hy: f32,
        rad: f32,
        outer: [f32; 4],
        hole: Option<[f32; 4]>,
        mode: f32,
        c: Color,
    ) -> bool {
        let [ox0, oy0, ox1, oy1] = outer;
        let inv_k = 1.0 / self.px_per_pt;
        let hollow = hole.and_then(|[ix0, iy0, ix1, iy1]| {
            let ix0 = ix0.max(ox0);
            let iy0 = iy0.max(oy0);
            let ix1 = ix1.min(ox1);
            let iy1 = iy1.min(oy1);
            (ix1 > ix0 + 24.0 && iy1 > iy0 + 24.0).then_some([ix0, iy0, ix1, iy1])
        });
        let emit_strip = |ax: f32, ay: f32, bx: f32, by: f32| unsafe {
            let (wx0, wy0, wx1, wy1) = (ax * inv_k, ay * inv_k, bx * inv_k, by * inv_k);
            ffi::rlTexCoord2f(ax - cx, ay - cy);
            ffi::rlVertex3f(wx0, wy0, mode);
            ffi::rlTexCoord2f(ax - cx, by - cy);
            ffi::rlVertex3f(wx0, wy1, mode);
            ffi::rlTexCoord2f(bx - cx, by - cy);
            ffi::rlVertex3f(wx1, wy1, mode);
            ffi::rlTexCoord2f(bx - cx, ay - cy);
            ffi::rlVertex3f(wx1, wy0, mode);
        };
        self.with_sdf(|tex_id| unsafe {
            let vcount = if hollow.is_some() { 16 } else { 4 };
            ffi::rlCheckRenderBatchLimit(vcount);
            ffi::rlSetTexture(tex_id);
            ffi::rlBegin(ffi::RL_QUADS as i32);
            ffi::rlNormal3f(hx, hy, rad);
            ffi::rlColor4ub(c.r, c.g, c.b, c.a);
            if let Some([ix0, iy0, ix1, iy1]) = hollow {
                emit_strip(ox0, oy0, ox1, iy0);
                emit_strip(ox0, iy1, ox1, oy1);
                emit_strip(ox0, iy0, ix0, iy1);
                emit_strip(ix1, iy0, ox1, iy1);
            } else {
                emit_strip(ox0, oy0, ox1, oy1);
            }
            ffi::rlEnd();
            ffi::rlNormal3f(0.0, 0.0, 1.0);
            ffi::rlSetTexture(0);
        })
    }

    /// An outline drawn inside the rectangle's bounds.
    pub fn outline(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, thick: f32, c: Color) {
        let c = self.tint(c);
        if c.a == 0 || w <= thick || h <= thick || thick <= 0.0 {
            return;
        }
        let r = self.rec(x, y, w, h);
        let k = self.px_per_pt;
        let (x0, y0, x1, y1) = (r.x * k, r.y * k, (r.x + r.width) * k, (r.y + r.height) * k);
        let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
        let (hx, hy) = ((x1 - x0) * 0.5, (y1 - y0) * 0.5);
        let ro_px = (radius * self.scale * k).min(hx).min(hy).max(0.0);
        let stroke_px = (thick * self.scale * k).min(hx * 2.0).min(hy * 2.0);
        let outer = [x0 - 1.0, y0 - 1.0, x1 + 1.0, y1 + 1.0];
        let band_y = ro_px.max(stroke_px) + 1.5;
        let band_x = stroke_px + 1.5;
        let hole = Some([(x0 + band_x).ceil(), (y0 + band_y).ceil(), (x1 - band_x).floor(), (y1 - band_y).floor()]);
        if self.emit_sdf_hollow(cx, cy, hx, hy, ro_px, outer, hole, sdf::MODE_OUTLINE_BASE + stroke_px, c) {
            return;
        }

        let tp = thick * self.scale;
        let ro = (radius * self.scale).min(r.width * 0.5).min(r.height * 0.5);
        if ro <= 1.5
            && self
                .with_atlas(|atlas| unsafe {
                    ffi::rlSetTexture(atlas.tex.id);
                    ffi::rlBegin(ffi::RL_QUADS as i32);
                    ffi::rlNormal3f(0.0, 0.0, 1.0);
                    ffi::rlColor4ub(c.r, c.g, c.b, c.a);
                    ShapeAtlas::emit_quad(r.x, r.y, r.x + r.width, r.y + tp, WHITE_UV, WHITE_UV, WHITE_UV, WHITE_UV);
                    ShapeAtlas::emit_quad(
                        r.x,
                        r.y + r.height - tp,
                        r.x + r.width,
                        r.y + r.height,
                        WHITE_UV,
                        WHITE_UV,
                        WHITE_UV,
                        WHITE_UV,
                    );
                    ShapeAtlas::emit_quad(
                        r.x,
                        r.y + tp,
                        r.x + tp,
                        r.y + r.height - tp,
                        WHITE_UV,
                        WHITE_UV,
                        WHITE_UV,
                        WHITE_UV,
                    );
                    ShapeAtlas::emit_quad(
                        r.x + r.width - tp,
                        r.y + tp,
                        r.x + r.width,
                        r.y + r.height - tp,
                        WHITE_UV,
                        WHITE_UV,
                        WHITE_UV,
                        WHITE_UV,
                    );
                    ffi::rlEnd();
                    ffi::rlSetTexture(0);
                })
                .is_some()
        {
            return;
        }
        if ro >= tp
            && self
                .with_atlas(|atlas| unsafe {
                    use std::f32::consts::{FRAC_PI_2, PI, TAU};
                    let ri = ro - tp;
                    let segs = ((ro * 0.25).ceil() as usize).clamp(4, 6);
                    let (x0, y0, x1, y1) = (r.x, r.y, r.x + r.width, r.y + r.height);
                    ffi::rlSetTexture(atlas.tex.id);
                    ffi::rlBegin(ffi::RL_QUADS as i32);
                    ffi::rlNormal3f(0.0, 0.0, 1.0);
                    ffi::rlTexCoord2f(WHITE_UV, WHITE_UV);
                    ffi::rlColor4ub(c.r, c.g, c.b, c.a);
                    if x1 - x0 > 2.0 * ro + 0.01 {
                        ShapeAtlas::emit_quad(x0 + ro, y0, x1 - ro, y0 + tp, WHITE_UV, WHITE_UV, WHITE_UV, WHITE_UV);
                        ShapeAtlas::emit_quad(x0 + ro, y1 - tp, x1 - ro, y1, WHITE_UV, WHITE_UV, WHITE_UV, WHITE_UV);
                    }
                    if y1 - y0 > 2.0 * ro + 0.01 {
                        ShapeAtlas::emit_quad(x0, y0 + ro, x0 + tp, y1 - ro, WHITE_UV, WHITE_UV, WHITE_UV, WHITE_UV);
                        ShapeAtlas::emit_quad(x1 - tp, y0 + ro, x1, y1 - ro, WHITE_UV, WHITE_UV, WHITE_UV, WHITE_UV);
                    }
                    let corners = [
                        (x0 + ro, y0 + ro, PI, 3.0 * FRAC_PI_2),
                        (x1 - ro, y0 + ro, 3.0 * FRAC_PI_2, TAU),
                        (x1 - ro, y1 - ro, 0.0, FRAC_PI_2),
                        (x0 + ro, y1 - ro, FRAC_PI_2, PI),
                    ];
                    for (cx, cy, a_start, a_end) in corners {
                        let step = (a_end - a_start) / segs as f32;
                        let mut c0 = a_start.cos();
                        let mut s0 = a_start.sin();
                        for i in 1..=segs {
                            let a = a_start + step * i as f32;
                            let (c1, s1) = (a.cos(), a.sin());
                            ffi::rlVertex2f(cx + c0 * ri, cy + s0 * ri);
                            ffi::rlVertex2f(cx + c1 * ri, cy + s1 * ri);
                            ffi::rlVertex2f(cx + c1 * ro, cy + s1 * ro);
                            ffi::rlVertex2f(cx + c0 * ro, cy + s0 * ro);
                            c0 = c1;
                            s0 = s1;
                        }
                    }
                    ffi::rlEnd();
                    ffi::rlSetTexture(0);
                })
                .is_some()
        {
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

    /// A soft drop shadow from a single 9-slice blurred atlas texture.
    pub fn shadow(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, spread: f32, strength: f32) {
        self.shadow_inner(x, y, w, h, radius, spread, strength, false);
    }

    /// Like [`Painter::shadow`], omitting the center quad when `opaque_cover`
    /// guarantees an opaque fill will immediately cover the interior.
    #[allow(clippy::too_many_arguments)]
    pub fn shadow_under_opaque(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        spread: f32,
        strength: f32,
        opaque_cover: bool,
    ) {
        self.shadow_inner(x, y, w, h, radius, spread, strength, opaque_cover && self.opacity >= 0.99);
    }

    #[allow(clippy::too_many_arguments)]
    fn shadow_inner(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, spread: f32, strength: f32, skip_center: bool) {
        if spread <= 0.0 || strength <= 0.0 || w <= 0.0 || h <= 0.0 {
            return;
        }
        let c = self.tint(alpha(self.theme.colors.shadow, (strength * 0.62).min(1.0)));
        if c.a == 0 {
            return;
        }
        let card = self.rec(x, y, w, h);
        let k = self.px_per_pt;
        let (card_x0, card_y0) = (card.x * k, card.y * k);
        let (card_x1, card_y1) = ((card.x + card.width) * k, (card.y + card.height) * k);
        let (hx, hy) = ((card_x1 - card_x0) * 0.5, (card_y1 - card_y0) * 0.5);
        let rad_px = (radius * self.scale * k).min(hx).min(hy).max(0.0);
        let sp_px = (spread * self.scale * k).max(0.5);
        let (cx, cy) = ((card_x0 + card_x1) * 0.5, (card_y0 + card_y1) * 0.5 + sp_px * 0.35);
        let outer = [cx - hx - sp_px - 1.0, cy - hy - sp_px - 1.0, cx + hx + sp_px + 1.0, cy + hy + sp_px + 1.0];
        let hole = skip_center.then(|| {
            [
                (card_x0 + 1.0).ceil(),
                (card_y0 + rad_px + 1.0).ceil(),
                (card_x1 - 1.0).floor(),
                (card_y1 - rad_px - 1.0).floor(),
            ]
        });
        if self.emit_sdf_hollow(cx, cy, hx, hy, rad_px, outer, hole, -(sdf::MODE_SHADOW_BASE + sp_px), c) {
            return;
        }
        let r = self.rec(x - spread, y - spread + spread * 0.35, w + spread * 2.0, h + spread * 2.0);
        let corner = ((radius + spread) * self.scale).min(r.width * 0.5).min(r.height * 0.5);
        if self
            .with_atlas(|atlas| {
                let xs = [r.x, r.x + corner, r.x + r.width - corner, r.x + r.width];
                let ys = [r.y, r.y + corner, r.y + r.height - corner, r.y + r.height];
                let us = [66.0 / ATLAS_F, 96.0 / ATLAS_F, 96.0 / ATLAS_F, 126.0 / ATLAS_F];
                let vs = [2.0 / ATLAS_F, 32.0 / ATLAS_F, 32.0 / ATLAS_F, 62.0 / ATLAS_F];
                atlas.draw_9slice(xs, ys, us, vs, c, skip_center);
            })
            .is_some()
        {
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
        let (top, bottom) = (self.tint(top), self.tint(bottom));
        if w <= 0.0 || h <= 0.0 || (top.a == 0 && bottom.a == 0) {
            return;
        }
        let r = self.rec(x, y, w, h);
        if self
            .with_atlas(|atlas| unsafe {
                ffi::rlSetTexture(atlas.tex.id);
                ffi::rlBegin(ffi::RL_QUADS as i32);
                ffi::rlNormal3f(0.0, 0.0, 1.0);
                ffi::rlTexCoord2f(WHITE_UV, WHITE_UV);
                ffi::rlColor4ub(top.r, top.g, top.b, top.a);
                ffi::rlVertex2f(r.x, r.y);
                ffi::rlColor4ub(bottom.r, bottom.g, bottom.b, bottom.a);
                ffi::rlVertex2f(r.x, r.y + r.height);
                ffi::rlVertex2f(r.x + r.width, r.y + r.height);
                ffi::rlColor4ub(top.r, top.g, top.b, top.a);
                ffi::rlVertex2f(r.x + r.width, r.y);
                ffi::rlEnd();
                ffi::rlSetTexture(0);
            })
            .is_none()
        {
            unsafe {
                ffi::DrawRectangleGradientV(
                    r.x as i32,
                    r.y as i32,
                    r.width.ceil() as i32,
                    r.height.ceil() as i32,
                    top,
                    bottom,
                );
            }
        }
    }

    pub fn circle(&self, cx: f32, cy: f32, r: f32, c: Color) {
        let c = self.tint(c);
        if c.a == 0 || r <= 0.0 {
            return;
        }
        if self.sdf_round_box(cx - r, cy - r, r * 2.0, r * 2.0, r, c, sdf::MODE_ROUND_BOX) {
            return;
        }
        let center = self.p(cx, cy);
        let rp = r * self.scale;
        if rp <= 48.0
            && self
                .with_atlas(|atlas| unsafe {
                    let e = rp * (DISC_SPAN / DISC_R);
                    let u0 = (32.0 - DISC_SPAN) / ATLAS_F;
                    let u1 = (32.0 + DISC_SPAN) / ATLAS_F;
                    ffi::rlSetTexture(atlas.tex.id);
                    ffi::rlBegin(ffi::RL_QUADS as i32);
                    ffi::rlNormal3f(0.0, 0.0, 1.0);
                    ffi::rlColor4ub(c.r, c.g, c.b, c.a);
                    ShapeAtlas::emit_quad(center.x - e, center.y - e, center.x + e, center.y + e, u0, u0, u1, u1);
                    ffi::rlEnd();
                    ffi::rlSetTexture(0);
                })
                .is_some()
        {
            return;
        }
        let segs = (rp * 0.12).clamp(24.0, 48.0) as i32;
        unsafe { ffi::DrawCircleSector(center, rp, 0.0, 360.0, segs, c) };
    }

    /// A disc fading from `inner` at the center to `outer` at the rim.
    pub fn circle_gradient(&self, cx: f32, cy: f32, r: f32, inner: Color, outer: Color) {
        let center = self.p(cx, cy);
        let rp = r * self.scale;
        let inner = self.tint(inner);
        let outer = self.tint(outer);
        if outer.a == 0
            && inner.a > 0
            && rp > 0.0
            && rp <= 200.0
            && self
                .with_atlas(|atlas| unsafe {
                    ffi::rlSetTexture(atlas.tex.id);
                    ffi::rlBegin(ffi::RL_QUADS as i32);
                    ffi::rlNormal3f(0.0, 0.0, 1.0);
                    ffi::rlColor4ub(inner.r, inner.g, inner.b, inner.a);
                    ShapeAtlas::emit_quad(
                        center.x - rp,
                        center.y - rp,
                        center.x + rp,
                        center.y + rp,
                        2.0 / ATLAS_F,
                        66.0 / ATLAS_F,
                        62.0 / ATLAS_F,
                        126.0 / ATLAS_F,
                    );
                    ffi::rlEnd();
                    ffi::rlSetTexture(0);
                })
                .is_some()
        {
            return;
        }
        if rp > 200.0 && (inner.a > 0 || outer.a > 0) {
            const SEGS: usize = 16;
            unsafe {
                ffi::rlSetTexture(ffi::rlGetTextureIdDefault());
                ffi::rlBegin(ffi::RL_QUADS as i32);
                ffi::rlNormal3f(0.0, 0.0, 1.0);
                ffi::rlTexCoord2f(0.0, 0.0);
                for i in 0..SEGS {
                    let a0 = std::f32::consts::TAU * i as f32 / SEGS as f32;
                    let a1 = std::f32::consts::TAU * (i + 1) as f32 / SEGS as f32;
                    ffi::rlColor4ub(inner.r, inner.g, inner.b, inner.a);
                    ffi::rlVertex2f(center.x, center.y);
                    ffi::rlVertex2f(center.x, center.y);
                    ffi::rlColor4ub(outer.r, outer.g, outer.b, outer.a);
                    ffi::rlVertex2f(center.x + a1.cos() * rp, center.y + a1.sin() * rp);
                    ffi::rlVertex2f(center.x + a0.cos() * rp, center.y + a0.sin() * rp);
                }
                ffi::rlEnd();
                ffi::rlSetTexture(0);
            }
            return;
        }
        unsafe { ffi::DrawCircleGradient(center, rp, inner, outer) };
    }

    /// A five-pointed softly-rounded star from Tile (1, 1) of `ShapeAtlas` (true SDF).
    pub(crate) fn star(&self, cx: f32, cy: f32, r: f32, c: Color) -> bool {
        let c = self.tint(c);
        if c.a == 0 || r <= 0.0 {
            return true;
        }
        let rp = r * self.scale;
        let center = self.p(cx, cy);
        let e = rp * (STAR_SPAN / STAR_R);
        let u0 = (96.0 - STAR_SPAN) / ATLAS_F;
        let u1 = (96.0 + STAR_SPAN) / ATLAS_F;
        let px_per_texel = (rp * self.px_per_pt) / STAR_R;
        if self.with_atlas(|a| a.tex.id).is_some()
            && self.with_sdf(|tex_id| unsafe {
                ffi::rlCheckRenderBatchLimit(4);
                ffi::rlSetTexture(tex_id);
                ffi::rlBegin(ffi::RL_QUADS as i32);
                ffi::rlNormal3f(px_per_texel, 2.0 * STAR_SDF_SPREAD, 0.0);
                ffi::rlColor4ub(c.r, c.g, c.b, c.a);
                ffi::rlTexCoord2f(u0, u0);
                ffi::rlVertex3f(center.x - e, center.y - e, sdf::MODE_SDF_TEX);
                ffi::rlTexCoord2f(u0, u1);
                ffi::rlVertex3f(center.x - e, center.y + e, sdf::MODE_SDF_TEX);
                ffi::rlTexCoord2f(u1, u1);
                ffi::rlVertex3f(center.x + e, center.y + e, sdf::MODE_SDF_TEX);
                ffi::rlTexCoord2f(u1, u0);
                ffi::rlVertex3f(center.x + e, center.y - e, sdf::MODE_SDF_TEX);
                ffi::rlEnd();
                ffi::rlNormal3f(0.0, 0.0, 1.0);
                ffi::rlSetTexture(0);
            })
        {
            return true;
        }
        if rp > 42.0 {
            return false;
        }
        self.with_atlas(|atlas| unsafe {
            ffi::rlSetTexture(atlas.tex.id);
            ffi::rlBegin(ffi::RL_QUADS as i32);
            ffi::rlNormal3f(0.0, 0.0, 1.0);
            ffi::rlColor4ub(c.r, c.g, c.b, c.a);
            ShapeAtlas::emit_quad(center.x - e, center.y - e, center.x + e, center.y + e, u0, u0, u1, u1);
            ffi::rlEnd();
            ffi::rlSetTexture(0);
        })
        .is_some()
    }

    /// An arc between angles in degrees, 0° pointing right and growing clockwise.
    pub fn ring(&self, cx: f32, cy: f32, inner: f32, outer: f32, start: f32, end: f32, c: Color) {
        self.ring_inner(cx, cy, inner, outer, start, end, c, false);
    }

    /// Like [`Painter::ring`], with semicircular round caps on partial arcs.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn arc_rounded(&self, cx: f32, cy: f32, inner: f32, outer: f32, start: f32, end: f32, c: Color) {
        self.ring_inner(cx, cy, inner, outer, start, end, c, true);
    }

    #[allow(clippy::too_many_arguments)]
    fn ring_inner(&self, cx: f32, cy: f32, inner: f32, outer: f32, start: f32, end: f32, c: Color, round_caps: bool) {
        let mut col = self.tint(c);
        let sweep = (end - start).abs();
        if col.a == 0 || sweep < 1e-4 || outer <= 0.0 {
            return;
        }
        let center = self.p(cx, cy);
        let ri = inner.max(0.0) * self.scale;
        let ro = outer.max(0.0) * self.scale;
        let k = self.px_per_pt;
        let (ri_px, ro_px) = (ri.min(ro) * k, ro * k);
        if ro_px <= 1e-4 {
            return;
        }
        if sweep >= 359.9 {
            if ri_px <= 0.001 {
                self.circle(cx, cy, outer, c);
                return;
            }
            let stroke = ro_px - ri_px;
            let (pcx, pcy) = (center.x * k, center.y * k);
            let outer_box = [pcx - ro_px - 1.0, pcy - ro_px - 1.0, pcx + ro_px + 1.0, pcy + ro_px + 1.0];
            let in_sq = ri_px * std::f32::consts::FRAC_1_SQRT_2 - 1.5;
            let hole = (in_sq > 12.0)
                .then(|| [(pcx - in_sq).ceil(), (pcy - in_sq).ceil(), (pcx + in_sq).floor(), (pcy + in_sq).floor()]);
            if self.emit_sdf_hollow(
                pcx,
                pcy,
                ro_px,
                ro_px,
                ro_px,
                outer_box,
                hole,
                sdf::MODE_OUTLINE_BASE + stroke,
                col,
            ) {
                return;
            }
        } else {
            let (a_start, a_end) = if start <= end {
                (start.to_radians(), end.to_radians())
            } else {
                (end.to_radians(), start.to_radians())
            };
            let mid = (a_start + a_end) * 0.5;
            let half_sweep = ((a_end - a_start) * 0.5).clamp(1e-4, std::f32::consts::PI - 1e-4);
            let (by, bx) = mid.sin_cos();
            let (tx, ty) = (-by, bx);
            let mut half_t = (ro_px - ri_px) * 0.5;
            let r_mid = (ro_px + ri_px) * 0.5;
            let use_round = round_caps && ri_px > 0.001;
            if ri_px > 0.001 && half_t < 0.5 {
                col.a = (col.a as f32 * (half_t * 2.0)).round().max(1.0) as u8;
                half_t = 0.5;
            }
            let cap_pad = if use_round { half_t + 1.5 } else { 1.5 };
            let (sin_h, cos_h) = half_sweep.sin_cos();
            let max_x = if half_sweep < std::f32::consts::FRAC_PI_2 {
                (ro_px * sin_h + cap_pad).min(ro_px + cap_pad)
            } else {
                ro_px + cap_pad
            };
            let min_y = if half_sweep < std::f32::consts::FRAC_PI_2 {
                (ri_px * cos_h - cap_pad).max(-(ro_px + cap_pad))
            } else {
                -(ro_px + cap_pad)
            };
            let max_y = ro_px + 1.5;
            let inv_k = 1.0 / k;
            let signed_r_mid = if use_round { -r_mid } else { r_mid };
            // Winding (-max_x, max_y) -> (-max_x, min_y) -> (max_x, min_y) -> (max_x, max_y) is CCW in NDC.
            let corners = [(-max_x, max_y), (-max_x, min_y), (max_x, min_y), (max_x, max_y)];
            if self.with_sdf(|tex_id| unsafe {
                ffi::rlCheckRenderBatchLimit(4);
                ffi::rlSetTexture(tex_id);
                ffi::rlBegin(ffi::RL_QUADS as i32);
                ffi::rlNormal3f(signed_r_mid, half_t, cos_h);
                ffi::rlColor4ub(col.r, col.g, col.b, col.a);
                for (lx, ly) in corners {
                    let wx = center.x + (lx * tx + ly * bx) * inv_k;
                    let wy = center.y + (lx * ty + ly * by) * inv_k;
                    ffi::rlTexCoord2f(lx, ly);
                    ffi::rlVertex3f(wx, wy, sdf::MODE_ARC);
                }
                ffi::rlEnd();
                ffi::rlNormal3f(0.0, 0.0, 1.0);
                ffi::rlSetTexture(0);
            }) {
                return;
            }
        }
        let segs = ((sweep / 18.0).ceil() as usize).clamp(8, 20);
        if self
            .with_atlas(|atlas| unsafe {
                let (a_start, a_end) = if start <= end {
                    (start.to_radians(), end.to_radians())
                } else {
                    (end.to_radians(), start.to_radians())
                };
                let step = (a_end - a_start) / segs as f32;
                let mut c0 = a_start.cos();
                let mut s0 = a_start.sin();
                ffi::rlSetTexture(atlas.tex.id);
                ffi::rlBegin(ffi::RL_QUADS as i32);
                ffi::rlNormal3f(0.0, 0.0, 1.0);
                ffi::rlTexCoord2f(WHITE_UV, WHITE_UV);
                ffi::rlColor4ub(col.r, col.g, col.b, col.a);
                for i in 1..=segs {
                    let a = a_start + step * i as f32;
                    let (c1, s1) = (a.cos(), a.sin());
                    ffi::rlVertex2f(center.x + c0 * ri, center.y + s0 * ri);
                    ffi::rlVertex2f(center.x + c1 * ri, center.y + s1 * ri);
                    ffi::rlVertex2f(center.x + c1 * ro, center.y + s1 * ro);
                    ffi::rlVertex2f(center.x + c0 * ro, center.y + s0 * ro);
                    c0 = c1;
                    s0 = s1;
                }
                ffi::rlEnd();
                ffi::rlSetTexture(0);
            })
            .is_none()
        {
            unsafe { ffi::DrawRing(center, ri, ro, start, end, segs as i32, col) };
        }
    }

    /// Emits an oriented analytical SDF rounded-box quad centered at `center`
    /// (window points) along unit axes `(ux, uy)` and `(-uy, ux)`.
    #[allow(clippy::too_many_arguments)]
    fn sdf_oriented_box(
        &self,
        center: Vector2,
        ux: f32,
        uy: f32,
        hx_px: f32,
        hy_px: f32,
        rad_px: f32,
        col: Color,
    ) -> bool {
        let (vx, vy) = (-uy, ux);
        let (ex, ey) = (hx_px + 1.0, hy_px + 1.0);
        let inv_k = 1.0 / self.px_per_pt;
        // Winding (-ex, -ey) -> (-ex, +ey) -> (+ex, +ey) -> (+ex, -ey) is CCW in NDC.
        let corners = [(-ex, -ey), (-ex, ey), (ex, ey), (ex, -ey)];
        self.with_sdf(|tex_id| unsafe {
            ffi::rlCheckRenderBatchLimit(4);
            ffi::rlSetTexture(tex_id);
            ffi::rlBegin(ffi::RL_QUADS as i32);
            ffi::rlNormal3f(hx_px, hy_px, rad_px);
            ffi::rlColor4ub(col.r, col.g, col.b, col.a);
            for (lx, ly) in corners {
                let wx = center.x + (lx * ux + ly * vx) * inv_k;
                let wy = center.y + (lx * uy + ly * vy) * inv_k;
                ffi::rlTexCoord2f(lx, ly);
                ffi::rlVertex3f(wx, wy, sdf::MODE_ROUND_BOX);
            }
            ffi::rlEnd();
            ffi::rlNormal3f(0.0, 0.0, 1.0);
            ffi::rlSetTexture(0);
        })
    }

    pub fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32, thick: f32, c: Color) {
        let mut col = self.tint(c);
        if col.a == 0 || thick <= 0.0 {
            return;
        }
        let a = self.p(x1, y1);
        let b = self.p(x2, y2);
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len = dx.hypot(dy);
        let tp = thick * self.scale;
        let k = self.px_per_pt;
        let mut half_t = tp * k * 0.5;
        if half_t < 0.5 {
            col.a = (col.a as f32 * (half_t * 2.0)).round().max(1.0) as u8;
            half_t = 0.5;
        }
        let round_cap = thick >= 1.5;
        if len <= 1e-4 {
            if round_cap {
                self.circle(x1, y1, thick * 0.5, c);
            }
            return;
        }
        let center = v2((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
        let (ux, uy) = (dx / len, dy / len);
        let half_len = len * k * 0.5;
        let (hx, rad) = if round_cap { (half_len + half_t, half_t) } else { (half_len, 0.0) };
        if self.sdf_oriented_box(center, ux, uy, hx, half_t, rad, col) {
            return;
        }

        if self
            .with_atlas(|atlas| unsafe {
                let scale = tp * 0.5 / len;
                let (nx, ny) = (-dy * scale, dx * scale);
                ffi::rlSetTexture(atlas.tex.id);
                ffi::rlBegin(ffi::RL_QUADS as i32);
                ffi::rlNormal3f(0.0, 0.0, 1.0);
                ffi::rlTexCoord2f(WHITE_UV, WHITE_UV);
                ffi::rlColor4ub(col.r, col.g, col.b, col.a);
                ffi::rlVertex2f(a.x - nx, a.y - ny);
                ffi::rlVertex2f(a.x + nx, a.y + ny);
                ffi::rlVertex2f(b.x + nx, b.y + ny);
                ffi::rlVertex2f(b.x - nx, b.y - ny);
                ffi::rlEnd();
                ffi::rlSetTexture(0);
            })
            .is_none()
        {
            unsafe { ffi::DrawLineEx(a, b, tp, col) };
        }
        // Round caps keep thick strokes from looking cut off.
        if thick >= 2.0 && tp >= 3.5 {
            self.circle(x1, y1, thick / 2.0, c);
            self.circle(x2, y2, thick / 2.0, c);
        }
    }

    /// A filled triangle; the vertex order does not matter.
    pub fn triangle(&self, a: (f32, f32), b: (f32, f32), c: (f32, f32), color: Color) {
        let col = self.tint(color);
        if col.a == 0 {
            return;
        }
        let (pa, pb, pc) = (self.p(a.0, a.1), self.p(b.0, b.1), self.p(c.0, c.1));
        let k = self.px_per_pt;
        let (p0, mut p1, mut p2) = ((pa.x * k, pa.y * k), (pb.x * k, pb.y * k), (pc.x * k, pc.y * k));
        let area2 = (p1.0 - p0.0) * (p2.1 - p0.1) - (p1.1 - p0.1) * (p2.0 - p0.0);
        if area2.abs() < 1e-4 {
            return;
        }
        if area2 < 0.0 {
            std::mem::swap(&mut p1, &mut p2);
        }
        // p0 -> p1 -> p2 has positive screen-space cross product, so inward
        // unit edge normal for edge A -> B is (-dy, dx) / len.
        let edge_normal = |u: (f32, f32), v: (f32, f32)| -> (f32, f32) {
            let (dx, dy) = (v.0 - u.0, v.1 - u.1);
            let inv = 1.0 / dx.hypot(dy).max(1e-6);
            (-dy * inv, dx * inv)
        };
        let (n0, n1, n2) = (edge_normal(p0, p1), edge_normal(p1, p2), edge_normal(p2, p0));
        let min_x = p0.0.min(p1.0).min(p2.0) - 1.0;
        let max_x = p0.0.max(p1.0).max(p2.0) + 1.0;
        let min_y = p0.1.min(p1.1).min(p2.1) - 1.0;
        let max_y = p0.1.max(p1.1).max(p2.1) + 1.0;
        let inv_k = 1.0 / k;
        let dists = |qx: f32, qy: f32| {
            (
                (qx - p0.0) * n0.0 + (qy - p0.1) * n0.1,
                (qx - p1.0) * n1.0 + (qy - p1.1) * n1.1,
                (qx - p2.0) * n2.0 + (qy - p2.1) * n2.1,
            )
        };
        if self.with_sdf(|tex_id| unsafe {
            ffi::rlCheckRenderBatchLimit(4);
            ffi::rlSetTexture(tex_id);
            ffi::rlBegin(ffi::RL_QUADS as i32);
            ffi::rlTexCoord2f(0.0, 0.0);
            ffi::rlColor4ub(col.r, col.g, col.b, col.a);
            for (qx, qy) in [(min_x, min_y), (min_x, max_y), (max_x, max_y), (max_x, min_y)] {
                let (d0, d1, d2) = dists(qx, qy);
                ffi::rlNormal3f(d0, d1, d2);
                ffi::rlVertex3f(qx * inv_k, qy * inv_k, sdf::MODE_TRIANGLE);
            }
            ffi::rlEnd();
            ffi::rlNormal3f(0.0, 0.0, 1.0);
            ffi::rlSetTexture(0);
        }) {
            return;
        }
        let cross = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
        let (pb, pc) = if cross > 0.0 { (pc, pb) } else { (pb, pc) };
        if self
            .with_atlas(|atlas| unsafe {
                ffi::rlSetTexture(atlas.tex.id);
                ffi::rlBegin(ffi::RL_QUADS as i32);
                ffi::rlNormal3f(0.0, 0.0, 1.0);
                ffi::rlTexCoord2f(WHITE_UV, WHITE_UV);
                ffi::rlColor4ub(col.r, col.g, col.b, col.a);
                ffi::rlVertex2f(pa.x, pa.y);
                ffi::rlVertex2f(pb.x, pb.y);
                ffi::rlVertex2f(pc.x, pc.y);
                ffi::rlVertex2f(pc.x, pc.y);
                ffi::rlEnd();
                ffi::rlSetTexture(0);
            })
            .is_none()
        {
            unsafe { ffi::DrawTriangle(pa, pb, pc, col) };
        }
    }

    /// A rectangle of size (w, h) centered on (cx, cy), rotated by `deg`.
    pub fn rect_rot(&self, cx: f32, cy: f32, w: f32, h: f32, deg: f32, c: Color) {
        let col = self.tint(c);
        if col.a == 0 || w <= 0.0 || h <= 0.0 {
            return;
        }
        let s = self.scale;
        let center = self.p(cx, cy);
        let (sin, cos) = deg.to_radians().sin_cos();
        let k = self.px_per_pt;
        if self.sdf_oriented_box(center, cos, sin, w * s * k * 0.5, h * s * k * 0.5, 0.0, col) {
            return;
        }
        if self
            .with_atlas(|atlas| unsafe {
                let (hw, hh) = (w * s * 0.5, h * s * 0.5);
                let (ux, uy) = (cos * hw, sin * hw);
                let (vx, vy) = (-sin * hh, cos * hh);
                ffi::rlSetTexture(atlas.tex.id);
                ffi::rlBegin(ffi::RL_QUADS as i32);
                ffi::rlNormal3f(0.0, 0.0, 1.0);
                ffi::rlTexCoord2f(WHITE_UV, WHITE_UV);
                ffi::rlColor4ub(col.r, col.g, col.b, col.a);
                ffi::rlVertex2f(center.x - ux - vx, center.y - uy - vy);
                ffi::rlVertex2f(center.x - ux + vx, center.y - uy + vy);
                ffi::rlVertex2f(center.x + ux + vx, center.y + uy + vy);
                ffi::rlVertex2f(center.x + ux - vx, center.y + uy - vy);
                ffi::rlEnd();
                ffi::rlSetTexture(0);
            })
            .is_none()
        {
            let r = Rectangle { x: center.x, y: center.y, width: w * s, height: h * s };
            unsafe { ffi::DrawRectanglePro(r, v2(w * s / 2.0, h * s / 2.0), deg, col) };
        }
    }

    /// Restricts drawing to the rectangle (relative to [`Painter::origin`]),
    /// within any enclosing clip, until [`Painter::pop_clip`].
    pub fn push_clip(&mut self, r: crate::geom::Rect) {
        let r = combine_clip(self.clips.last().copied(), r, self.origin);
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
        if let Some(&r) = self.clips.last() {
            let (x, y, w, h) = scissor_px(r, self.scale);
            unsafe { ffi::BeginScissorMode(x, y, w, h) };
        }
    }

    pub fn measure(&mut self, text: &str, size: f32, weight: Weight) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let px = (size * self.scale * self.dpi).round().max(1.0) as u32;
        let bucket = (size.to_bits(), weight, bucket_px(px));
        if let Some(w) = self.widths.get(&bucket).and_then(|m| m.get(text)) {
            return *w;
        }
        self.fonts.ensure_for(weight, px, text);
        let still_pending = self.fonts.has_pending_for(weight, px, text);
        let w = self.fonts.measure_text(weight, px, text, size * self.scale) / self.scale;
        if !still_pending {
            if self.widths_count > 8192 {
                self.clear_widths();
            }
            self.widths.entry(bucket).or_default().insert(text.to_string(), w);
            self.widths_count += 1;
        }
        w
    }

    /// Draws `text` with its top-left corner at (x, y) and returns its width.
    pub fn text(&mut self, text: &str, x: f32, y: f32, size: f32, weight: Weight, c: Color) -> f32 {
        let c = self.tint(c);
        if text.is_empty() || c.a == 0 {
            return 0.0;
        }
        let (x, y) = (x + self.origin.0, y + self.origin.1);
        let px = (size * self.scale * self.dpi).round().max(1.0) as u32;
        self.fonts.ensure_for(weight, px, text);
        let s = self.scale;
        // Whole physical pixels keep glyphs sharp.
        let px_x = (x * s * self.dpi).round() / self.dpi;
        let px_y = (y * s * self.dpi).round() / self.dpi;
        self.fonts.draw_text_quads(weight, px, text, px_x, px_y, size * s, c) / s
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
        let mut buf = [0u8; 4];
        let text = glyph.encode_utf8(&mut buf);
        let w = self.measure(text, size, weight);
        self.text(text, cx - w / 2.0, cy - size * middle, size, weight, c);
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

    /// Draws with `draw` into the off-screen picture `key`, `w`×`h` pixels,
    /// at `px` pixels per logical unit with logical point `origin` at its top
    /// left, and returns it. The picture starts clear and keeps alpha
    /// premultiplied, for [`Painter::turned`]. Pictures not painted in a frame
    /// are let go at [`Painter::end_targets`].
    pub fn paint_target(
        &mut self,
        key: (u64, usize),
        w: u32,
        h: u32,
        origin: (f32, f32),
        px: f32,
        draw: impl FnOnce(&mut Painter),
    ) -> ffi::Texture2D {
        self.paint_target_cached((key.0, key.1 as u64), w, h, None, origin, px, draw)
    }

    /// Returns true if an off-screen picture for `key` is already cached with
    /// matching `(w, h)` and signature `sig`.
    pub fn has_cached_target(&self, key: (u64, u64), w: u32, h: u32, sig: u64) -> bool {
        let (w, h) = (w.max(1) as i32, h.max(1) as i32);
        self.targets
            .get(&key)
            .is_some_and(|t| (t.rt.texture.width, t.rt.texture.height) == (w, h) && t.sig == Some(sig))
    }

    /// Returns any existing cached picture for `key` (marking it used this frame),
    /// useful when deferring an off-screen re-bake under a per-frame bake budget.
    pub fn cached_target(&mut self, key: (u64, u64)) -> Option<ffi::Texture2D> {
        let seq = self.frame_seq;
        let t = self.targets.get_mut(&key)?;
        t.last_used_frame = seq;
        self.targets_used.insert(key);
        Some(t.rt.texture)
    }

    /// Like [`Painter::paint_target`], but skips repainting when an existing
    /// picture for `key` already matches `(w, h)` and content signature `sig`.
    /// Call before `BeginDrawing()` on tile-based GPUs to avoid mid-frame FBO splits.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_target_cached(
        &mut self,
        key: (u64, u64),
        w: u32,
        h: u32,
        sig: Option<u64>,
        origin: (f32, f32),
        px: f32,
        draw: impl FnOnce(&mut Painter),
    ) -> ffi::Texture2D {
        let (w, h) = (w.max(1), h.max(1));
        self.targets_used.insert(key);
        let seq = self.frame_seq;
        if let Some(s) = sig {
            if let Some(t) = self.targets.get_mut(&key) {
                if (t.rt.texture.width, t.rt.texture.height) == (w as i32, h as i32) && t.sig == Some(s) {
                    t.last_used_frame = seq;
                    return t.rt.texture;
                }
            }
        }
        let mut target = match self.targets.remove(&key) {
            Some(t) if (t.rt.texture.width, t.rt.texture.height) == (w as i32, h as i32) => t,
            _ => Target::new(w, h),
        };
        self.draw_into(target.rt, Color { r: 0, g: 0, b: 0, a: 0 }, origin, px, draw);
        target.sig = sig;
        target.last_used_frame = seq;
        let tex = target.rt.texture;
        self.targets.insert(key, target);
        tex
    }

    /// Runs `draw` into the render target `rt`, as [`Painter::begin_target`] sets it up.
    fn draw_into(
        &mut self,
        rt: ffi::RenderTexture2D,
        clear: Color,
        origin: (f32, f32),
        px: f32,
        draw: impl FnOnce(&mut Painter),
    ) {
        let saved = self.begin_target(rt, clear, origin, px);
        draw(self);
        self.end_target(saved);
    }

    /// Starts drawing into the render target `rt`, cleared to `clear` first,
    /// at `px` pixels per logical unit with logical point `origin` at its top
    /// left, until [`Painter::end_target`]. Color blends as usual and alpha
    /// adds up, so on a clear target the picture's alpha comes out
    /// premultiplied.
    fn begin_target(&mut self, rt: ffi::RenderTexture2D, clear: Color, origin: (f32, f32), px: f32) -> Saved {
        let suspended_pass = self.suspend_pass();
        let saved = Saved {
            scale: self.scale,
            dpi: self.dpi,
            px_per_pt: self.px_per_pt,
            origin: self.origin,
            clips: std::mem::take(&mut self.clips),
            opacity: self.opacity,
            suspended_pass,
        };
        unsafe {
            // A scissor set for the screen would cut the picture too.
            if !saved.clips.is_empty() {
                ffi::EndScissorMode();
            }
            ffi::BeginTextureMode(rt);
            ffi::ClearBackground(clear);
            ffi::rlSetBlendFactorsSeparate(0x0302, 0x0303, 1, 0x0303, 0x8006, 0x8006);
            ffi::BeginBlendMode(ffi::BlendMode::BLEND_CUSTOM_SEPARATE as i32);
        }
        self.scale = px;
        self.dpi = 1.0;
        self.px_per_pt = 1.0;
        self.origin = origin;
        self.opacity = 1.0;
        self.begin_pass();
        saved
    }

    /// Goes back to drawing on the screen, as it was before [`Painter::begin_target`].
    fn end_target(&mut self, saved: Saved) {
        self.end_pass();
        unsafe {
            // A clip the drawing left open ends with the picture.
            if !self.clips.is_empty() {
                ffi::EndScissorMode();
            }
            ffi::EndBlendMode();
            ffi::EndTextureMode();
        }
        let suspended_pass;
        Saved {
            scale: self.scale,
            dpi: self.dpi,
            px_per_pt: self.px_per_pt,
            origin: self.origin,
            clips: self.clips,
            opacity: self.opacity,
            suspended_pass,
        } = saved;
        self.resume_pass(suspended_pass);
        self.apply_clip();
    }

    /// Marks `key` as already validated and painted for the current frame, to
    /// be retrieved inside `BeginDrawing()` via [`Painter::take_prepared_target`].
    pub fn mark_target_prepared(&mut self, key: (u64, u64)) {
        self.targets_prepared.insert(key);
    }

    /// Consumes a picture prepared for `key` earlier in the current frame.
    /// Returns `None` if no target was prepared for `key` this frame, letting
    /// callers lazily paint on demand.
    pub fn take_prepared_target(&mut self, key: (u64, u64)) -> Option<ffi::Texture2D> {
        if self.targets_prepared.remove(&key) {
            let seq = self.frame_seq;
            self.targets_used.insert(key);
            self.targets.get_mut(&key).map(|t| {
                t.last_used_frame = seq;
                t.rt.texture
            })
        } else {
            None
        }
    }

    /// Marks `owner` as active this frame so its off-screen pictures survive
    /// turns across [`Painter::end_targets`].
    pub fn keep_target_owner(&mut self, owner: u64) {
        self.targets_owners.insert(owner);
    }

    /// Lets go of unused uncached off-screen pictures and enforces a global
    /// 20-slot cross-page LRU cap on retained cached pictures.
    pub fn end_targets(&mut self) {
        const MAX_CACHED_TARGETS: usize = 20;
        let used = std::mem::take(&mut self.targets_used);
        self.targets_prepared.clear();
        let owners = std::mem::take(&mut self.targets_owners);
        self.targets.retain(|k, t| used.contains(k) || t.sig.is_some() || owners.contains(&k.0));
        while self.targets.len() > MAX_CACHED_TARGETS {
            let victim = self
                .targets
                .iter()
                .filter(|(k, _)| !used.contains(*k))
                .min_by_key(|(_, t)| t.last_used_frame)
                .map(|(k, _)| *k);
            let Some(k) = victim else { break };
            self.targets.remove(&k);
        }
    }

    /// A premultiplied picture from [`Painter::paint_target`], `w`×`h`
    /// centered on (cx, cy), turned `degrees` about its vertical axis and
    /// seen from `distance` away: the near edge grows, the far one shrinks.
    #[allow(clippy::too_many_arguments)]
    pub fn turned(
        &self,
        tex: ffi::Texture2D,
        cx: f32,
        cy: f32,
        w: f32,
        h: f32,
        degrees: f32,
        opacity: f32,
        distance: f32,
    ) {
        unsafe { ffi::BeginBlendMode(ffi::BlendMode::BLEND_ALPHA_PREMULTIPLY as i32) };
        self.turned_quads(tex, cx, cy, w, h, degrees, opacity, distance);
        unsafe { ffi::EndBlendMode() };
    }

    /// Draws a batch of premultiplied turned pictures under one blend-mode switch.
    /// Pair with [`Painter::turned_quads`] inside `draw`.
    pub fn turned_batch(&self, draw: impl FnOnce(&Painter)) {
        unsafe { ffi::BeginBlendMode(ffi::BlendMode::BLEND_ALPHA_PREMULTIPLY as i32) };
        draw(self);
        unsafe { ffi::EndBlendMode() };
    }

    /// Emits a turned premultiplied picture assuming `BLEND_ALPHA_PREMULTIPLY`
    /// is already active (such as inside [`Painter::turned_batch`]).
    #[allow(clippy::too_many_arguments)]
    pub fn turned_quads(
        &self,
        tex: ffi::Texture2D,
        cx: f32,
        cy: f32,
        w: f32,
        h: f32,
        degrees: f32,
        opacity: f32,
        distance: f32,
    ) {
        let a = (opacity * self.opacity).clamp(0.0, 1.0);
        if a <= 0.0 || w <= 0.0 || h <= 0.0 || tex.id == 0 {
            return;
        }
        let (cx, cy) = (cx + self.origin.0, cy + self.origin.1);
        let (sin, cos) = degrees.to_radians().sin_cos();
        let strips = if degrees.abs() < 0.05 { 1 } else { 16 };
        let corner = |u: f32| {
            let x = (u - 0.5) * w;
            let k = distance / (distance + x * sin).max(1e-3);
            (cx + x * cos * k, h / 2.0 * k)
        };
        let t = (a * 255.0).round() as u8;
        let s = self.scale;
        unsafe {
            ffi::rlCheckRenderBatchLimit(4 * strips);
            ffi::rlSetTexture(tex.id);
            ffi::rlBegin(ffi::RL_QUADS as i32);
            ffi::rlColor4ub(t, t, t, t);
            for i in 0..strips {
                let (u0, u1) = (i as f32 / strips as f32, (i + 1) as f32 / strips as f32);
                let ((x0, h0), (x1, h1)) = (corner(u0), corner(u1));
                // A render target is upside down.
                for (u, v, x, y) in
                    [(u0, 1.0, x0, cy - h0), (u0, 0.0, x0, cy + h0), (u1, 0.0, x1, cy + h1), (u1, 1.0, x1, cy - h1)]
                {
                    ffi::rlTexCoord2f(u, v);
                    ffi::rlVertex2f(x * s, y * s);
                }
            }
            ffi::rlEnd();
            ffi::rlSetTexture(0);
        }
    }

    /// Like [`Painter::turned_quads`], applying a diagonal specular foil sheen
    /// (`sweep` in roughly `-0.3..1.4`, `foil_strength` in `0.0..0.4`) strictly
    /// inside the card's opaque silhouette. Falls back to [`Painter::turned_quads`]
    /// when `foil_strength <= 0.001` or the GPU has no programmable shader support.
    #[allow(clippy::too_many_arguments)]
    pub fn turned_quads_foil(
        &self,
        tex: ffi::Texture2D,
        cx: f32,
        cy: f32,
        w: f32,
        h: f32,
        degrees: f32,
        opacity: f32,
        distance: f32,
        sweep: f32,
        foil_strength: f32,
    ) {
        if foil_strength <= 0.001 {
            self.turned_quads(tex, cx, cy, w, h, degrees, opacity, distance);
            return;
        }
        let params: [f32; 4] = [sweep, foil_strength.clamp(0.0, 0.6), 0.0, 0.24];
        let drew = self.without_pass(|| {
            self.with_foil(|foil| unsafe {
                ffi::BeginShaderMode(foil.shader);
                ffi::SetShaderValue(
                    foil.shader,
                    foil.params_loc,
                    params.as_ptr().cast(),
                    ffi::ShaderUniformDataType::SHADER_UNIFORM_VEC4 as i32,
                );
                self.turned_quads(tex, cx, cy, w, h, degrees, opacity, distance);
                ffi::EndShaderMode();
            })
            .is_some()
        });
        if !drew {
            self.turned_quads(tex, cx, cy, w, h, degrees, opacity, distance);
        }
    }

    /// Emits a vertically mirrored stage-floor reflection directly beneath a
    /// turned premultiplied card, fading per-vertex from `top_alpha` to `0.0`.
    /// Call inside [`Painter::turned_batch`]. `pad_frac` is the fraction of `h`
    /// occupied by bottom FBO shadow padding (`CARD_PAD / total_h`), `height_frac`
    /// is how much of the card height to mirror (e.g. `0.26`), and `gap` is the
    /// logical offset below the card's bottom edge.
    #[allow(clippy::too_many_arguments)]
    pub fn turned_reflection(
        &self,
        tex: ffi::Texture2D,
        cx: f32,
        cy: f32,
        w: f32,
        h: f32,
        degrees: f32,
        top_alpha: f32,
        height_frac: f32,
        pad_frac: f32,
        gap: f32,
        distance: f32,
    ) {
        let a = (top_alpha * self.opacity).clamp(0.0, 1.0);
        if a <= 0.002 || w <= 0.0 || h <= 0.0 || height_frac <= 0.0 || tex.id == 0 {
            return;
        }
        let (cx, cy) = (cx + self.origin.0, cy + self.origin.1);
        let (sin, cos) = degrees.to_radians().sin_cos();
        let strips = if degrees.abs() < 0.05 { 1 } else { 8 };
        let pad = pad_frac.clamp(0.0, 0.45);
        let v_start = pad;
        let v_end = (pad + height_frac).min(1.0);
        let edge_factor = 1.0 - 2.0 * pad;
        let corner = |u: f32| {
            let x = (u - 0.5) * w;
            let k = distance / (distance + x * sin).max(1e-3);
            let half_h = h * 0.5 * k;
            let y_top = cy + half_h * edge_factor + gap * k;
            let y_bot = y_top + h * height_frac * k;
            (cx + x * cos * k, y_top, y_bot)
        };
        let t = (a * 255.0).round() as u8;
        let s = self.scale;
        unsafe {
            ffi::rlCheckRenderBatchLimit(4 * strips);
            ffi::rlSetTexture(tex.id);
            ffi::rlBegin(ffi::RL_QUADS as i32);
            for i in 0..strips {
                let (u0, u1) = (i as f32 / strips as f32, (i + 1) as f32 / strips as f32);
                let (x0, yt0, yb0) = corner(u0);
                let (x1, yt1, yb1) = corner(u1);
                ffi::rlColor4ub(t, t, t, t);
                ffi::rlTexCoord2f(u0, v_start);
                ffi::rlVertex2f(x0 * s, yt0 * s);
                ffi::rlColor4ub(0, 0, 0, 0);
                ffi::rlTexCoord2f(u0, v_end);
                ffi::rlVertex2f(x0 * s, yb0 * s);
                ffi::rlTexCoord2f(u1, v_end);
                ffi::rlVertex2f(x1 * s, yb1 * s);
                ffi::rlColor4ub(t, t, t, t);
                ffi::rlTexCoord2f(u1, v_start);
                ffi::rlVertex2f(x1 * s, yt1 * s);
            }
            ffi::rlEnd();
            ffi::rlSetTexture(0);
        }
    }

    /// The focus color: `focus`, pulsing toward `focus_bright` while the user acts.
    pub fn focus_color(&self) -> Color {
        let c = self.theme.colors;
        let wave = (self.time * 3.2).sin() as f32 / 2.0;
        crate::theme::mix(c.focus, c.focus_bright, (0.5 + wave * self.pulse) * 0.75)
    }

    /// Draws the three-layer focus stroke around `(x, y, w, h)` with corner radius `radius`:
    /// separating `focus_halo` gap (`gap`), pulsing `focus` stroke (`thick`), and a 1.5 lu outer
    /// `focus_keyline` when it differs from `background_bottom` (light themes).
    #[allow(clippy::too_many_arguments)]
    pub fn focus_stroke(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, gap: f32, thick: f32) {
        let gap = gap.max(0.0);
        let thick = thick.max(0.0);
        if thick <= 0.0 {
            return;
        }
        let pal = self.theme.colors;
        let c = self.focus_color();
        let outer = gap + thick;
        let (fx, fy, fw, fh, fr) = (x - outer, y - outer, w + 2.0 * outer, h + 2.0 * outer, radius + outer);
        // When fully opaque, tuck the halo and keyline slightly underneath the
        // focus stroke so analytical SDF antialiasing never leaves a seam.
        let overlap = if self.opacity >= 0.999 { 0.75_f32.min(thick * 0.5) } else { 0.0 };
        self.begin_pass();
        if gap > 0.0 {
            let halo = if pal.dark { alpha(pal.focus_halo, 0.9) } else { alpha(pal.focus_halo, 0.95) };
            let ho = gap + overlap;
            self.outline(x - ho, y - ho, w + 2.0 * ho, h + 2.0 * ho, radius + ho, gap + overlap, halo);
        }
        if pal.dark {
            self.outline(fx - 4.0, fy - 4.0, fw + 8.0, fh + 8.0, fr + 4.0, 5.0, alpha(c, 0.18));
        }
        if pal.focus_keyline != pal.background_bottom {
            let key = 1.5;
            let ko = outer + key;
            self.outline(x - ko, y - ko, w + 2.0 * ko, h + 2.0 * ko, radius + ko, key + overlap, pal.focus_keyline);
        }
        self.outline(fx, fy, fw, fh, fr, thick, c);
        self.end_pass();
    }

    /// The focus ring around a rounded rectangle, with a short pop when focus arrives.
    pub fn focus_ring(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, pop: f32) {
        self.focus_stroke(x, y, w, h, radius, 2.0 + pop.max(0.0) * 4.0, 3.5);
    }
}

/// Saved UI pass depth while the batched SDF shader is temporarily suspended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SuspendedPass {
    depth: u32,
}

/// What drawing into an off-screen picture changes, to put back afterwards.
struct Saved {
    scale: f32,
    dpi: f32,
    px_per_pt: f32,
    origin: (f32, f32),
    clips: Vec<crate::geom::Rect>,
    opacity: f32,
    suspended_pass: SuspendedPass,
}

/// A depth-less Color-only off-screen picture, let go via cross-page LRU.
pub(crate) struct Target {
    rt: ffi::RenderTexture2D,
    sig: Option<u64>,
    last_used_frame: u64,
}

impl Target {
    fn new(w: u32, h: u32) -> Target {
        let (wi, hi) = (w.max(1) as i32, h.max(1) as i32);
        let rt = Self::new_color_only(wi, hi);
        unsafe {
            ffi::SetTextureFilter(rt.texture, ffi::TextureFilter::TEXTURE_FILTER_BILINEAR as i32);
            ffi::SetTextureWrap(rt.texture, ffi::TextureWrap::TEXTURE_WRAP_CLAMP as i32);
        }
        Target { rt, sig: None, last_used_frame: 0 }
    }

    fn new_color_only(w: i32, h: i32) -> ffi::RenderTexture2D {
        unsafe {
            let id = ffi::rlLoadFramebuffer();
            if id > 0 {
                ffi::rlEnableFramebuffer(id);
                let tex_id = ffi::rlLoadTexture(
                    std::ptr::null(),
                    w,
                    h,
                    ffi::PixelFormat::PIXELFORMAT_UNCOMPRESSED_R8G8B8A8 as i32,
                    1,
                );
                if tex_id > 0 {
                    ffi::rlFramebufferAttach(
                        id,
                        tex_id,
                        ffi::rlFramebufferAttachType::RL_ATTACHMENT_COLOR_CHANNEL0 as i32,
                        ffi::rlFramebufferAttachTextureType::RL_ATTACHMENT_TEXTURE2D as i32,
                        0,
                    );
                    if ffi::rlFramebufferComplete(id) {
                        ffi::rlDisableFramebuffer();
                        return ffi::RenderTexture2D {
                            id,
                            texture: ffi::Texture2D {
                                id: tex_id,
                                width: w,
                                height: h,
                                mipmaps: 1,
                                format: ffi::PixelFormat::PIXELFORMAT_UNCOMPRESSED_R8G8B8A8 as i32,
                            },
                            depth: ffi::Texture2D { id: 0, width: 0, height: 0, mipmaps: 0, format: 0 },
                        };
                    }
                    ffi::rlUnloadTexture(tex_id);
                }
                ffi::rlDisableFramebuffer();
                ffi::rlUnloadFramebuffer(id);
            }
            ffi::LoadRenderTexture(w, h)
        }
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        if self.rt.id != 0 && unsafe { ffi::IsWindowReady() } {
            unsafe { ffi::UnloadRenderTexture(self.rt) };
        }
    }
}

/// Translates `r` by `origin` into target space and intersects it with `outer`.
pub(crate) fn combine_clip(
    outer: Option<crate::geom::Rect>,
    r: crate::geom::Rect,
    origin: (f32, f32),
) -> crate::geom::Rect {
    let r = r.offset(origin.0, origin.1);
    match outer {
        Some(outer) => outer.intersect(&r),
        None => r,
    }
}

/// Converts a target-space clip rectangle into physical `BeginScissorMode` integers.
fn scissor_px(r: crate::geom::Rect, scale: f32) -> (i32, i32, i32, i32) {
    let (x, y) = ((r.x * scale).floor(), (r.y * scale).floor());
    let (w, h) = ((r.right() * scale).ceil() - x, (r.bottom() * scale).ceil() - y);
    (x as i32, y as i32, w.max(0.0) as i32, h.max(0.0) as i32)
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
    fn clip_follows_origin_and_intersects_in_target_space() {
        use crate::geom::Rect;
        let outer = combine_clip(None, Rect::new(0.0, 44.0, 192.0, 436.0), (120.0, 10.0));
        assert_eq!(outer, Rect::new(120.0, 54.0, 192.0, 436.0));
        assert_eq!(scissor_px(outer, 1.5), (180, 81, 288, 654));

        // A nested clip after origin shifts intersects in target space.
        let inner = combine_clip(Some(outer), Rect::new(10.0, 0.0, 300.0, 100.0), (150.0, 20.0));
        assert_eq!(inner, Rect::new(160.0, 54.0, 152.0, 66.0));

        // Negative origin (sliding off the left edge) stays valid and non-negative in width.
        let slid = combine_clip(None, Rect::new(0.0, 0.0, 100.0, 50.0), (-40.0, 0.0));
        assert_eq!(scissor_px(slid, 1.0), (-40, 0, 100, 50));

        // Disjoint clips collapse to zero size.
        let empty = combine_clip(Some(outer), Rect::new(500.0, 0.0, 40.0, 40.0), (0.0, 0.0));
        assert!(empty.is_empty());
        let (_, _, w, h) = scissor_px(empty, 1.0);
        assert_eq!((w, h), (0, 0));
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
    fn cjk_punctuation_never_starts_a_line() {
        // Four characters fit; the comma would start the second line, so the
        // character before it goes down with it.
        let lines = wrap(&mut Mono, "一二三四，五六", 20.0, 10.0, Weight::Regular);
        assert_eq!(lines, ["一二三", "四，五六"]);
        let lines = wrap(&mut Mono, "好的。」再见", 15.0, 10.0, Weight::Regular);
        assert!(lines.iter().all(|l| !l.starts_with(['。', '」'])), "{lines:?}");
        // Overlong tokens and space-preceded CJK closing punctuation must not orphan punctuation.
        let lines = wrap(&mut Mono, "abcdef，", 30.0, 10.0, Weight::Regular);
        assert_eq!(lines, ["abcde", "f，"]);
        let lines = wrap(&mut Mono, "hello ，world", 30.0, 10.0, Weight::Regular);
        assert!(lines.iter().all(|l| !l.starts_with('，')), "{lines:?}");
        // Overflowing token followed by whitespace must not emit phantom blank lines.
        let lines = wrap(&mut Mono, "好 ", 2.0, 10.0, Weight::Regular);
        assert_eq!(lines, ["好"]);
        let lines = wrap(&mut Mono, "好  世", 2.0, 10.0, Weight::Regular);
        assert_eq!(lines, ["好", "世"]);
        // Explicit empty paragraphs still stay blank.
        let lines = wrap(&mut Mono, "a\n\nb", 40.0, 10.0, Weight::Regular);
        assert_eq!(lines, ["a", "", "b"]);
    }

    #[test]
    fn fit_returns_empty_when_even_the_ellipsis_would_overflow() {
        for available in [0.0, 4.99] {
            assert_eq!(fit(&mut Mono, "abc", available, 10.0, Weight::Regular), "");
        }
        assert_eq!(fit(&mut Mono, "abc", 5.0, 10.0, Weight::Regular), "…");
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

    #[test]
    fn shape_atlas_tiles_have_transparent_gutters_and_opaque_centers() {
        let px = shape_atlas_pixels();
        let a = |x: usize, y: usize| px[y * ATLAS_SIZE + x].a;
        // Disc tile (0,0): opaque center, transparent tile edge.
        assert_eq!(a(32, 32), 255);
        assert_eq!(a(0, 32), 0);
        assert_eq!(a(63, 32), 0);
        // Shadow tile (1,0): opaque center, soft falloff, transparent tile edge.
        assert_eq!(a(96, 32), 255);
        assert!(a(96 + 22, 32) > 0 && a(96 + 22, 32) < 255);
        assert_eq!(a(64, 32), 0);
        assert_eq!(a(127, 32), 0);
        // Glow tile (0,1): brightest center, transparent tile edge.
        assert!(a(32, 96) > 240);
        assert_eq!(a(32, 64), 0);
        assert_eq!(a(32, 127), 0);
        // Star tile (1,1): opaque center, transparent tile edges.
        assert_eq!(a(96, 96), 255);
        assert_eq!(a(64, 96), 0);
        assert_eq!(a(127, 96), 0);
        assert_eq!(a(96, 64), 0);
        assert_eq!(a(96, 127), 0);
    }

    #[test]
    fn headless_painter_passes_stay_balanced() {
        let mut p =
            Painter::new(crate::platform::fonts::Fonts::new(std::iter::empty()), crate::theme::Theme::default());
        assert_eq!(p.ui_shader_depth.get(), 0);
        assert!(!p.ui_shader_bound.get());
        p.draw_pass(|p| {
            assert_eq!(p.ui_shader_depth.get(), 1);
            p.begin_pass();
            assert_eq!(p.ui_shader_depth.get(), 2);

            // Suspending zeroes both depth and bound state so nested custom
            // callbacks and Painter calls see an unbound shader.
            let suspended = p.suspend_pass();
            assert_eq!(suspended, SuspendedPass { depth: 2 });
            assert_eq!(p.ui_shader_depth.get(), 0);
            assert!(!p.ui_shader_bound.get());
            p.draw_pass(|p| {
                assert_eq!(p.ui_shader_depth.get(), 1);
            });
            assert_eq!(p.ui_shader_depth.get(), 0);
            p.resume_pass(suspended);
            assert_eq!(p.ui_shader_depth.get(), 2);

            // `without_pass` suspends cleanly and restores even across panics.
            p.without_pass(|| {
                assert_eq!(p.ui_shader_depth.get(), 0);
                p.begin_pass();
                assert_eq!(p.ui_shader_depth.get(), 1);
                p.end_pass();
                assert_eq!(p.ui_shader_depth.get(), 0);
            });
            assert_eq!(p.ui_shader_depth.get(), 2);
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                p.without_pass(|| {
                    assert_eq!(p.ui_shader_depth.get(), 0);
                    panic!("simulated custom draw panic");
                });
            }));
            assert!(res.is_err());
            assert_eq!(p.ui_shader_depth.get(), 2);

            p.end_pass();
            assert_eq!(p.ui_shader_depth.get(), 1);
        });
        assert_eq!(p.ui_shader_depth.get(), 0);
        assert!(!p.ui_shader_bound.get());
        // Extra end_pass is a safe no-op.
        p.end_pass();
        assert_eq!(p.ui_shader_depth.get(), 0);
    }
}
