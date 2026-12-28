//! Frosted glass: the page under bars, panels and dialogs, painted off-screen
//! and blurred, so they can show it softly through them.
//!
//! On a tile-based GPU such as the handhelds' Mali-G31, switching render
//! targets in the middle of a frame writes the half-drawn screen out to memory
//! and reads it back. So everything off-screen happens before
//! `BeginDrawing()`: [`Painter::paint_backdrop`] paints the page into a
//! picture the size of the screen, shrinks it to a quarter each way in one
//! pass that averages every 4×4 block of pixels, and blurs that twice with a
//! separable Gaussian. In the frame, [`Painter::backdrop`] lays the page down,
//! sharp, blurred or darkened, in one opaque pass, and [`Painter::frosted`]
//! shows the blurred page under a rectangle, tinted, in one more.

use super::{Painter, Saved, Target};
use raylib_sys::{self as ffi, Color, Rectangle, Vector2};
use std::ffi::{CStr, CString};

/// How many times smaller than the screen the blurred page is, each way.
const SHRINK: i32 = 4;

/// The spacing of the blur's taps in logical units, for each pair of passes,
/// across then down. Together they blur like a Gaussian with a standard
/// deviation of about 18 units.
const BLUR_STEPS: [f32; 2] = [4.4, 9.7];

/// Averages a 4×4 block of the page: four bilinear taps, each the average of
/// a 2×2 block, around the block's middle.
const SHRINK_FS: &str = r"
uniform sampler2D texture0;
uniform vec2 texel;
void main() {
    vec3 c = TEX(texture0, fragTexCoord - texel).rgb + TEX(texture0, fragTexCoord + texel).rgb;
    c += TEX(texture0, fragTexCoord + vec2(texel.x, -texel.y)).rgb;
    c += TEX(texture0, fragTexCoord + vec2(-texel.x, texel.y)).rgb;
    OUT = vec4(c * 0.25, 1.0);
}
";

/// Nine Gaussian taps along `blurStep` in five bilinear reads.
const BLUR_FS: &str = r"
uniform sampler2D texture0;
uniform vec2 blurStep;
void main() {
    vec2 near = blurStep * 1.3846153846;
    vec2 far = blurStep * 3.2307692308;
    vec3 c = TEX(texture0, fragTexCoord).rgb * 0.2270270270;
    c += (TEX(texture0, fragTexCoord + near).rgb + TEX(texture0, fragTexCoord - near).rgb) * 0.3162162162;
    c += (TEX(texture0, fragTexCoord + far).rgb + TEX(texture0, fragTexCoord - far).rgb) * 0.0702702703;
    OUT = vec4(c, 1.0);
}
";

/// The page, blurred by `amount.x` and covered by the color `veil` by `amount.y`.
const SHOW_FS: &str = r"
uniform sampler2D texture0;
uniform sampler2D texture1;
uniform vec2 amount;
uniform vec4 veil;
void main() {
    vec3 sharp = TEX(texture0, fragTexCoord).rgb;
    vec3 soft = TEX(texture1, fragTexCoord).rgb;
    OUT = vec4(mix(mix(sharp, soft, amount.x), veil.rgb, amount.y), 1.0);
}
";

/// The blurred page inside `rect` (left, top, right, bottom in pixels) with
/// corners rounded by `shape.z` pixels, `tint` over it as much as its alpha
/// says. `shape.xy`: the screen in pixels, to find each pixel's place from
/// its texture coordinates.
const FROST_FS: &str = r"
uniform sampler2D texture0;
uniform vec4 rect;
uniform vec4 shape;
uniform vec4 tint;
void main() {
    vec2 p = vec2(fragTexCoord.x, 1.0 - fragTexCoord.y) * shape.xy;
    vec2 ext = (rect.zw - rect.xy) * 0.5;
    float r = min(shape.z, min(ext.x, ext.y));
    vec2 q = abs(p - rect.xy - ext) - ext + r;
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
    vec3 soft = TEX(texture0, fragTexCoord).rgb;
    OUT = vec4(mix(soft, tint.rgb, tint.a), clamp(0.5 - d, 0.0, 1.0) * fragColor.a);
}
";

/// Each shader, whether it needs `highp` fragment precision on GLES, and the
/// uniforms it is given, in order. Only `FROST_FS` does pixel-coordinate SDF
/// math that exceeds half-float range on 1024+ px screens; the shrink, blur,
/// and composite passes work in normalized UV and color space where `mediump`
/// runs at full FP16 throughput on Mali / PowerVR mobile GPUs.
const PROGRAMS: [(&str, bool, &[&CStr]); 4] = [
    (SHRINK_FS, false, &[c"texel"]),
    (BLUR_FS, false, &[c"blurStep"]),
    (SHOW_FS, false, &[c"texture1", c"amount", c"veil"]),
    (FROST_FS, true, &[c"rect", c"shape", c"tint"]),
];

/// `body` after the lines that make it a fragment shader for raylib's GL
/// `version`; None for a GL without shaders.
fn source(version: i32, body: &str, high_precision: bool) -> Option<String> {
    use ffi::rlGlVersion as V;
    // Places in pixels need more than half floats on a 1024-pixel screen.
    const HIGH: &str =
        "#ifdef GL_FRAGMENT_PRECISION_HIGH\nprecision highp float;\n#else\nprecision mediump float;\n#endif\n";
    const MEDIUM: &str = "precision mediump float;\n";
    const NEW: &str = "in vec2 fragTexCoord;\nin vec4 fragColor;\nout vec4 finalColor;\n#define TEX texture\n#define OUT finalColor\n";
    const OLD: &str =
        "varying vec2 fragTexCoord;\nvarying vec4 fragColor;\n#define TEX texture2D\n#define OUT gl_FragColor\n";
    let prec = if high_precision { HIGH } else { MEDIUM };
    let head = match version {
        v if v == V::RL_OPENGL_33 as i32 || v == V::RL_OPENGL_43 as i32 => format!("#version 330\n{NEW}"),
        v if v == V::RL_OPENGL_ES_30 as i32 => format!("#version 300 es\n{prec}{NEW}"),
        v if v == V::RL_OPENGL_ES_20 as i32 => format!("#version 100\n{prec}{OLD}"),
        v if v == V::RL_OPENGL_21 as i32 => format!("#version 120\n{OLD}"),
        _ => return None,
    };
    Some(head + body)
}

/// A fragment shader and where its uniforms are.
struct Program {
    shader: ffi::Shader,
    locs: Vec<i32>,
}

impl Program {
    fn load(version: i32, body: &str, high_precision: bool, uniforms: &[&CStr]) -> Option<Program> {
        let src = CString::new(source(version, body, high_precision)?).ok()?;
        let shader = unsafe { ffi::LoadShaderFromMemory(std::ptr::null(), src.as_ptr()) };
        // A shader that does not compile comes back as raylib's default one.
        if shader.id == 0 || shader.id == unsafe { ffi::rlGetShaderIdDefault() } {
            return None;
        }
        let locs = uniforms.iter().map(|u| unsafe { ffi::GetShaderLocation(shader, u.as_ptr()) }).collect();
        let program = Program { shader, locs };
        program.locs.iter().all(|&l| l >= 0).then_some(program)
    }

    /// Sets uniform `i`, a `vec2` or a `vec4` by the length of `value`.
    fn set(&self, i: usize, value: &[f32]) {
        let kind = if value.len() == 2 {
            ffi::ShaderUniformDataType::SHADER_UNIFORM_VEC2
        } else {
            ffi::ShaderUniformDataType::SHADER_UNIFORM_VEC4
        };
        unsafe { ffi::SetShaderValue(self.shader, self.locs[i], value.as_ptr().cast(), kind as i32) };
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        if self.shader.id != 0
            && unsafe { ffi::IsWindowReady() }
            && self.shader.id != unsafe { ffi::rlGetShaderIdDefault() }
        {
            unsafe { ffi::UnloadShader(self.shader) };
        }
    }
}

struct Shaders {
    shrink: Program,
    blur: Program,
    show: Program,
    frost: Program,
}

impl Shaders {
    fn load() -> Option<Shaders> {
        let v = unsafe { ffi::rlGetVersion() };
        let [shrink, blur, show, frost] = PROGRAMS;
        Some(Shaders {
            shrink: Program::load(v, shrink.0, shrink.1, shrink.2)?,
            blur: Program::load(v, blur.0, blur.1, blur.2)?,
            show: Program::load(v, show.0, show.1, show.2)?,
            frost: Program::load(v, frost.0, frost.1, frost.2)?,
        })
    }
}

/// The page under frosted glass, as [`Painter::end_backdrop`] left it.
pub(crate) struct Backdrop {
    /// The page, the size of the screen in pixels.
    page: Target,
    /// The page shrunk and blurred, and the picture between the blur's passes.
    soft: Target,
    scratch: Target,
    /// The signature of what the page shows, to skip painting it again.
    sig: Option<u64>,
    /// True once `end_backdrop` completed a valid paint at the current size.
    ready: bool,
    /// While the page is being painted: what to put back after it, and the
    /// signature it is being painted for.
    painting: Option<(Saved, Option<u64>)>,
    /// None on a GPU that could not compile them: the page then shows sharp,
    /// and glass is its tint.
    shaders: Option<Shaders>,
}

impl Backdrop {
    fn new(w: i32, h: i32, shaders: Option<Shaders>) -> Backdrop {
        let (sw, sh) = shrunk(w, h);
        Backdrop {
            page: clamped(w, h),
            soft: clamped(sw, sh),
            scratch: clamped(sw, sh),
            sig: None,
            ready: false,
            painting: None,
            shaders,
        }
    }

    fn size(&self) -> (i32, i32) {
        (self.page.rt.texture.width, self.page.rt.texture.height)
    }

    /// Shrinks the page into `soft` and blurs it there; the screen is
    /// `logical` units across and down.
    fn blur(&self, logical: (f32, f32)) {
        let Some(s) = &self.shaders else { return };
        let (w, h) = self.size();
        pass(&self.page, &self.soft, &s.shrink, [1.0 / w as f32, 1.0 / h as f32]);
        for step in BLUR_STEPS {
            pass(&self.soft, &self.scratch, &s.blur, [step / logical.0, 0.0]);
            pass(&self.scratch, &self.soft, &s.blur, [0.0, step / logical.1]);
        }
    }
}

/// `(w, h)` divided by [`SHRINK`], rounded up.
fn shrunk(w: i32, h: i32) -> (i32, i32) {
    (((w + SHRINK - 1) / SHRINK).max(1), ((h + SHRINK - 1) / SHRINK).max(1))
}

/// A picture that repeats its edge outside itself, so the blur does not pull
/// in the opposite edge.
fn clamped(w: i32, h: i32) -> Target {
    let t = Target::new(w as u32, h as u32);
    unsafe { ffi::SetTextureWrap(t.rt.texture, ffi::TextureWrap::TEXTURE_WRAP_CLAMP as i32) };
    t
}

/// All of `tex`, upright, over `w`×`h` from the top left. A render target is
/// upside down; reading it with a negative height turns it over.
fn upright(tex: ffi::Texture2D, w: f32, h: f32) {
    let (tw, th) = (tex.width as f32, tex.height as f32);
    let white = Color { r: 255, g: 255, b: 255, a: 255 };
    unsafe {
        ffi::DrawTexturePro(
            tex,
            Rectangle { x: 0.0, y: 0.0, width: tw, height: -th },
            Rectangle { x: 0.0, y: 0.0, width: w, height: h },
            Vector2 { x: 0.0, y: 0.0 },
            0.0,
            white,
        )
    };
}

/// Draws all of `src` over all of `dst` through `program`, which gets `value`
/// as its one uniform. Nothing blends: each pass replaces the last.
fn pass(src: &Target, dst: &Target, program: &Program, value: [f32; 2]) {
    let d = dst.rt.texture;
    unsafe {
        ffi::BeginTextureMode(dst.rt);
        // Clear before opaque full-screen overwrite so tile-based GPUs (e.g.
        // Mali Panfrost) discard the prior frame instead of reloading from DDR.
        ffi::ClearBackground(Color { r: 0, g: 0, b: 0, a: 255 });
        ffi::rlDisableColorBlend();
        ffi::BeginShaderMode(program.shader);
        program.set(0, &value);
        upright(src.rt.texture, d.width as f32, d.height as f32);
        ffi::EndShaderMode();
        ffi::rlEnableColorBlend();
        ffi::EndTextureMode();
    }
}

/// The screen in pixels, and pixels per point: above 1 on a high-density display.
fn render_size() -> (i32, i32, f32) {
    let (sw, rw, rh) =
        unsafe { (ffi::GetScreenWidth().max(1), ffi::GetRenderWidth().max(1), ffi::GetRenderHeight().max(1)) };
    (rw, rh, rw as f32 / sw as f32)
}

impl Painter {
    /// Starts painting the page that frosted glass shows: what is drawn until
    /// [`Painter::end_backdrop`] goes into a picture the size of the screen,
    /// on the theme's background, which `end_backdrop` then shrinks and blurs
    /// for [`Painter::backdrop`] and [`Painter::frosted`]. Call it before
    /// `BeginDrawing()`, after painting any off-screen pictures the page
    /// shows, since none can be painted while the page is.
    ///
    /// False when there is nothing to paint, and then neither paint the page
    /// nor call `end_backdrop`: with `sig` the same as the last time, the page
    /// and its blur stay as they are.
    pub fn begin_backdrop(&mut self, sig: Option<u64>) -> bool {
        let painting = self.backdrop.as_ref().is_some_and(|b| b.painting.is_some());
        if painting || !unsafe { ffi::IsWindowReady() } {
            return false;
        }
        let (w, h, k) = render_size();
        match &self.backdrop {
            Some(b) if b.size() == (w, h) => {
                if sig.is_some() && b.ready && b.sig == sig {
                    return false;
                }
            }
            _ => {
                let shaders = self.backdrop.take().map_or_else(Shaders::load, |b| b.shaders);
                self.backdrop = Some(Backdrop::new(w, h, shaders));
            }
        }
        let Some(rt) = self.backdrop.as_ref().map(|b| b.page.rt) else { return false };
        let saved = self.begin_target(rt, self.theme.colors.background_bottom, (0.0, 0.0), self.scale * k);
        if let Some(b) = &mut self.backdrop {
            b.painting = Some((saved, sig));
        }
        true
    }

    /// Finishes the page [`Painter::begin_backdrop`] started, and blurs it.
    pub fn end_backdrop(&mut self) {
        let Some((saved, sig)) = self.backdrop.as_mut().and_then(|b| b.painting.take()) else { return };
        self.end_target(saved);
        let logical = (self.w, self.h);
        let suspended = self.suspend_pass();
        if let Some(b) = &mut self.backdrop {
            b.sig = sig;
            b.ready = true;
            b.blur(logical);
        }
        self.resume_pass(suspended);
    }

    /// Whether a completed backdrop image matching the current render size is
    /// ready for [`Painter::backdrop`] and [`Painter::frosted`].
    ///
    /// Useful when [`Painter::begin_backdrop`] returns `false`: `has_backdrop()`
    /// is `true` on a `sig` cache hit, and `false` when no backdrop was painted
    /// (e.g. headless mode or after [`Painter::clear_backdrop`]).
    pub fn has_backdrop(&self) -> bool {
        if !unsafe { ffi::IsWindowReady() } {
            return false;
        }
        let (w, h, _) = render_size();
        self.backdrop.as_ref().is_some_and(|b| b.ready && b.painting.is_none() && b.size() == (w, h))
    }

    /// Invalidates any cached backdrop without releasing its GPU targets, so
    /// [`Painter::has_backdrop`] becomes `false` and [`Painter::frosted`] will
    /// not sample a stale page until the next [`Painter::begin_backdrop`].
    pub fn clear_backdrop(&mut self) {
        if let Some(b) = &mut self.backdrop {
            if b.painting.is_none() {
                b.sig = None;
                b.ready = false;
            }
        }
    }

    /// Paints the page that frosted glass shows with `draw`, between
    /// [`Painter::begin_backdrop`] and [`Painter::end_backdrop`], unless `sig`
    /// says it is the same as the last time. True when it was painted.
    pub fn paint_backdrop(&mut self, sig: Option<u64>, draw: impl FnOnce(&mut Painter)) -> bool {
        if !self.begin_backdrop(sig) {
            return false;
        }
        draw(self);
        self.end_backdrop();
        true
    }

    /// Lays the page from [`Painter::paint_backdrop`] over the whole screen,
    /// blurred by `blur` (0 sharp, 1 frosted) and under `veil` as much as its
    /// alpha says: black darkens it for a dark theme, white lightens it for a
    /// light one. One opaque pass: draw it first in the frame, in place of
    /// the page. The opacity and the origin do not apply.
    pub fn backdrop(&self, blur: f32, veil: Color) {
        // Not while the page is being painted: it would be drawn into itself.
        let Some(b) = self.backdrop.as_ref().filter(|b| b.ready && b.painting.is_none()) else { return };
        let blur = blur.clamp(0.0, 1.0);
        let unit = |v: u8| v as f32 / 255.0;
        let strength = unit(veil.a);
        let (sw, sh) = unsafe { (ffi::GetScreenWidth() as f32, ffi::GetScreenHeight() as f32) };
        let show = b.shaders.as_ref().map(|s| &s.show).filter(|_| blur > 0.001 || strength > 0.001);
        let suspended = if show.is_some() { self.suspend_pass() } else { false };
        unsafe {
            ffi::rlDrawRenderBatchActive();
            ffi::rlDisableColorBlend();
            if let Some(show) = show {
                ffi::BeginShaderMode(show.shader);
                // The blurred page goes to the second texture unit for this draw.
                ffi::SetShaderValueTexture(show.shader, show.locs[0], b.soft.rt.texture);
                show.set(1, &[blur, strength]);
                show.set(2, &[unit(veil.r), unit(veil.g), unit(veil.b), 1.0]);
            }
            upright(b.page.rt.texture, sw, sh);
            if show.is_some() {
                ffi::EndShaderMode();
            }
            ffi::rlDrawRenderBatchActive();
            ffi::rlEnableColorBlend();
            if b.shaders.is_none() && strength > 0.001 {
                ffi::DrawRectangleRec(Rectangle { x: 0.0, y: 0.0, width: sw, height: sh }, veil);
            }
        }
        self.resume_pass(suspended);
    }

    /// The page from [`Painter::paint_backdrop`], blurred, under the
    /// rectangle (x, y, w, h) with corners rounded by `radius`, and `tint`
    /// over it as much as its alpha says: the glass for a bar, a panel or a
    /// dialog to draw on. It fades with the opacity. With no blurred page (no
    /// backdrop painted, or a GPU without shaders) it is the tint, opaque.
    pub fn frosted(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, tint: Color) {
        let a = self.opacity.clamp(0.0, 1.0);
        if w <= 0.0 || h <= 0.0 || a <= 0.0 {
            return;
        }
        let glass = self
            .backdrop
            .as_ref()
            .filter(|b| b.ready && b.painting.is_none())
            .and_then(|b| Some((b.soft.rt.texture, &b.shaders.as_ref()?.frost)));
        let Some((soft, frost)) = glass else {
            self.rect(x, y, w, h, radius, Color { a: 255, ..tint });
            return;
        };
        let (sw, sh) = unsafe { (ffi::GetScreenWidth().max(1) as f32, ffi::GetScreenHeight().max(1) as f32) };
        let (rw, rh, k) = render_size();
        let s = self.scale;
        let (x0, y0) = ((x + self.origin.0) * s, (y + self.origin.1) * s);
        let (x1, y1) = (x0 + w * s, y0 + h * s);
        let unit = |v: u8| v as f32 / 255.0;
        let opaque = radius <= 0.0 && a >= 0.999;
        // Expand non-opaque frosted quads by 1 physical pixel so fractional edges
        // fade smoothly via the SDF instead of being hard-clipped by the quad.
        let pad = if opaque { 0.0 } else { 1.0 / k };
        let (qx0, qy0, qx1, qy1) = (x0 - pad, y0 - pad, x1 + pad, y1 + pad);
        let suspended = self.suspend_pass();
        unsafe {
            if opaque {
                ffi::rlDrawRenderBatchActive();
                ffi::rlDisableColorBlend();
            }
            ffi::BeginShaderMode(frost.shader);
            frost.set(0, &[x0 * k, y0 * k, x1 * k, y1 * k]);
            frost.set(1, &[rw as f32, rh as f32, radius * s * k, 0.0]);
            frost.set(2, &[unit(tint.r), unit(tint.g), unit(tint.b), unit(tint.a)]);
            ffi::rlCheckRenderBatchLimit(4);
            ffi::rlSetTexture(soft.id);
            ffi::rlBegin(ffi::RL_QUADS as i32);
            ffi::rlColor4ub(255, 255, 255, (a * 255.0).round() as u8);
            // The blurred page covers the screen, upside down like any render target.
            for (px, py) in [(qx0, qy0), (qx0, qy1), (qx1, qy1), (qx1, qy0)] {
                ffi::rlTexCoord2f(px / sw, 1.0 - py / sh);
                ffi::rlVertex2f(px, py);
            }
            ffi::rlEnd();
            ffi::rlSetTexture(0);
            ffi::EndShaderMode();
            if opaque {
                ffi::rlDrawRenderBatchActive();
                ffi::rlEnableColorBlend();
            }
        }
        self.resume_pass(suspended);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ffi::rlGlVersion as V;

    #[test]
    fn each_gl_gets_its_own_shader_header() {
        let headers = [
            (V::RL_OPENGL_33, "#version 330\n"),
            (V::RL_OPENGL_43, "#version 330\n"),
            (V::RL_OPENGL_ES_30, "#version 300 es\n"),
            (V::RL_OPENGL_ES_20, "#version 100\n"),
            (V::RL_OPENGL_21, "#version 120\n"),
        ];
        for (version, first) in headers {
            for (body, high_p, _) in PROGRAMS {
                let src = source(version as i32, body, high_p).expect("a GL with shaders");
                assert!(src.starts_with(first), "{version:?}: {src}");
                assert!(src.ends_with(body));
                // GLSL ES has no default float precision in fragment shaders:
                // FROST_FS keeps highp for pixel coords; shrink/blur/show use mediump.
                let es = matches!(version, V::RL_OPENGL_ES_20 | V::RL_OPENGL_ES_30);
                assert_eq!(src.contains("precision highp float;"), es && high_p);
                assert_eq!(src.contains("precision mediump float;"), es);
            }
        }
        assert!(source(V::RL_OPENGL_11 as i32, SHOW_FS, false).is_none());
    }

    /// The GL drops a uniform that the shader never reads, and with its
    /// location missing the glass would quietly turn into plain tint.
    #[test]
    fn every_uniform_is_read() {
        for (body, _, uniforms) in PROGRAMS {
            for u in uniforms {
                let name = u.to_str().unwrap();
                assert!(body.matches(name).count() >= 2, "{name} is declared but never read");
            }
        }
    }

    #[test]
    fn the_blurred_page_is_a_quarter_rounded_up() {
        assert_eq!(shrunk(640, 480), (160, 120));
        assert_eq!(shrunk(1024, 768), (256, 192));
        assert_eq!(shrunk(642, 481), (161, 121));
        assert_eq!(shrunk(1, 1), (1, 1));
    }

    #[test]
    fn headless_painter_reports_no_backdrop() {
        let mut p =
            Painter::new(crate::platform::fonts::Fonts::new(std::iter::empty()), crate::theme::Theme::default());
        assert!(!p.has_backdrop());
        assert!(!p.begin_backdrop(Some(42)));
        assert!(!p.has_backdrop());
        p.clear_backdrop();
        assert!(!p.has_backdrop());
    }
}
