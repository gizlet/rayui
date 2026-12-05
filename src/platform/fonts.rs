//! Font atlases holding exactly the characters the interface has shown.
//!
//! Gizlet Sans supplies Latin and CJK glyphs in one face per weight. With no
//! Runtime fonts, each atlas combines Inter or Space Grotesk for Latin with
//! Droid Sans Fallback for CJK, shifted onto the Latin face's baseline.
//! Gizlet Sans also carries Phosphor's icons at the codepoints listed in the
//! Runtime's `phosphor-icons.json`; see [`Fonts::has_phosphor`].
//!
//! raylib rasterizes only the codepoints it is given, so each atlas holds the
//! characters seen so far; a new character drops the atlases, and they are
//! rebuilt on demand before the next frame.

use raylib_sys::{self as ffi, GlyphInfo, Rectangle};
use std::collections::{BTreeSet, HashMap};

static INTER_REGULAR: &[u8] = include_bytes!("../../fonts/Inter-Regular.ttf");
static INTER_SEMIBOLD: &[u8] = include_bytes!("../../fonts/Inter-SemiBold.ttf");
static SPACE_GROTESK_BOLD: &[u8] = include_bytes!("../../fonts/SpaceGrotesk-Bold.ttf");
static DROID_FALLBACK: &[u8] = include_bytes!("../../fonts/DroidSansFallbackFull.ttf");

/// Codepoints from here on are drawn with the CJK face.
const CJK_START: i32 = 0x2E80;
const PADDING: i32 = 4;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Weight {
    Regular,
    Bold,
    /// Titles and the clock.
    Display,
}

impl Weight {
    /// The bundled face's cap midline as a fraction of its size. Use
    /// [`Fonts::midline`] for the active face's midline.
    pub fn midline(self) -> f32 {
        static MIDLINES: std::sync::OnceLock<[f32; 3]> = std::sync::OnceLock::new();
        let m =
            MIDLINES.get_or_init(|| [Weight::Regular, Weight::Bold, Weight::Display].map(|w| cap_middle(w.latin())));
        m[self as usize]
    }

    fn latin(self) -> &'static [u8] {
        match self {
            Weight::Regular => INTER_REGULAR,
            Weight::Bold => INTER_SEMIBOLD,
            Weight::Display => SPACE_GROTESK_BOLD,
        }
    }
}

struct RuntimeFace {
    bytes: Vec<u8>,
    /// Where text is centered, as a fraction of the size from the top.
    midline: f32,
    /// Where the middle of a Phosphor icon sits, as a fraction of the size from the top.
    phosphor_middle: f32,
}

impl RuntimeFace {
    #[cfg(not(target_os = "emscripten"))]
    fn load(path: &std::path::Path) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        let font = ttf_parser::Face::parse(&bytes, 0).ok()?;
        if !bytes.starts_with(b"\0\x01\0\0") || font.tables().glyf.is_none() || font.glyph_index('?').is_none() {
            return None;
        }
        // Gizlet Sans centers its capitals and Han characters together about
        // 0.375 em above the baseline, and the middle of Phosphor's square
        // icons 0.437 em above it.
        let (baseline, em) = (baseline(&bytes), em(&bytes)?);
        let midline = baseline - 0.375 * em;
        let phosphor_middle = baseline - 0.437 * em;
        Some(Self { bytes, midline, phosphor_middle })
    }
}

struct RuntimeFonts {
    regular: RuntimeFace,
    bold: RuntimeFace,
}

impl RuntimeFonts {
    fn discover() -> Option<Self> {
        #[cfg(not(target_os = "emscripten"))]
        {
            let dir = std::env::var_os("GIZLET_FONT_DIR").filter(|dir| !dir.is_empty())?;
            Self::load(std::path::Path::new(&dir))
        }
        #[cfg(target_os = "emscripten")]
        {
            None
        }
    }

    #[cfg(not(target_os = "emscripten"))]
    fn load(dir: &std::path::Path) -> Option<Self> {
        Some(Self {
            regular: RuntimeFace::load(&dir.join("GizletSans-Regular.ttf"))?,
            bold: RuntimeFace::load(&dir.join("GizletSans-Bold.ttf"))?,
        })
    }

    fn face(&self, weight: Weight) -> &RuntimeFace {
        match weight {
            Weight::Regular => &self.regular,
            Weight::Bold | Weight::Display => &self.bold,
        }
    }
}

/// The baseline as a fraction of the pixel height raylib scales a face to,
/// from the `hhea` table: ascender / (ascender - descender).
fn baseline(font: &[u8]) -> f32 {
    let u16_at = |o: usize| font.get(o..o + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let u32_at = |o: usize| font.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let tables = u16_at(4).unwrap_or(0) as usize;
    for i in 0..tables {
        let entry = 12 + i * 16;
        if font.get(entry..entry + 4) == Some(b"hhea") {
            let Some(offset) = u32_at(entry + 8) else { break };
            let ascender = u16_at(offset as usize + 4).unwrap_or(0) as i16 as f32;
            let descender = u16_at(offset as usize + 6).unwrap_or(0) as i16 as f32;
            if ascender - descender > 0.0 {
                return ascender / (ascender - descender);
            }
        }
    }
    0.8
}

/// The em as a fraction of the pixel height raylib scales a face to:
/// unitsPerEm / (ascender - descender).
#[cfg(not(target_os = "emscripten"))]
fn em(font: &[u8]) -> Option<f32> {
    let u16_at = |o: usize| font.get(o..o + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let u32_at = |o: usize| font.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let table = |tag: &[u8; 4]| {
        (0..u16_at(4)? as usize)
            .map(|i| 12 + i * 16)
            .find(|&e| font.get(e..e + 4) == Some(&tag[..]))
            .and_then(|e| u32_at(e + 8))
            .map(|o| o as usize)
    };
    let units = u16_at(table(b"head")? + 18)? as f32;
    let hhea = table(b"hhea")?;
    let height = u16_at(hhea + 4)? as i16 as f32 - u16_at(hhea + 6)? as i16 as f32;
    (height > 0.0).then(|| units / height)
}

/// Where the middle of capital letters sits, as a fraction of the pixel
/// height raylib scales a face to, measured from the top of the line (the
/// ascender): (ascender - cap height / 2) / (ascender - descender). Text
/// centered on this line looks centered, whatever its face.
fn cap_middle(font: &[u8]) -> f32 {
    let u16_at = |o: usize| font.get(o..o + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let u32_at = |o: usize| font.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let table = |tag: &[u8; 4]| {
        (0..u16_at(4).unwrap_or(0) as usize)
            .map(|i| 12 + i * 16)
            .find(|&e| font.get(e..e + 4) == Some(&tag[..]))
            .and_then(|e| u32_at(e + 8))
            .map(|o| o as usize)
    };
    let metrics = || {
        let hhea = table(b"hhea")?;
        let ascender = u16_at(hhea + 4)? as i16 as f32;
        let descender = u16_at(hhea + 6)? as i16 as f32;
        let os2 = table(b"OS/2")?;
        let cap = if u16_at(os2)? >= 2 { u16_at(os2 + 88)? as i16 as f32 } else { 0.0 };
        let cap = if cap > 0.0 { cap } else { ascender * 0.7 };
        (ascender - descender > 0.0).then(|| (ascender - cap / 2.0) / (ascender - descender))
    };
    metrics().unwrap_or(0.5)
}

/// The glyphs of `codepoints` from `font`, rasterized at `px`, moved out of raylib's array.
fn glyphs(font: &[u8], px: i32, codepoints: &[i32]) -> Vec<GlyphInfo> {
    if codepoints.is_empty() {
        return Vec::new();
    }
    let mut count = 0;
    unsafe {
        let ptr = ffi::LoadFontData(
            font.as_ptr(),
            font.len() as i32,
            px,
            codepoints.as_ptr(),
            codepoints.len() as i32,
            ffi::FontType::FONT_DEFAULT as i32,
            &mut count,
        );
        if ptr.is_null() {
            return Vec::new();
        }
        let out = std::slice::from_raw_parts(ptr, count.max(0) as usize).to_vec();
        // The glyph images now belong to `out`; only the array is freed.
        ffi::MemFree(ptr.cast());
        out
    }
}

fn bundled_glyphs(weight: Weight, px: i32, codepoints: &BTreeSet<i32>) -> Vec<GlyphInfo> {
    let (latin, cjk): (Vec<i32>, Vec<i32>) = codepoints.iter().partition(|&&c| c < CJK_START);
    let mut all = glyphs(weight.latin(), px, &latin);
    let shift = ((baseline(weight.latin()) - baseline(DROID_FALLBACK)) * px as f32).round() as i32;
    for mut g in glyphs(DROID_FALLBACK, px, &cjk) {
        g.offsetY += shift;
        all.push(g);
    }
    all
}

fn build_atlas(all: Vec<GlyphInfo>, px: i32) -> ffi::Font {
    unsafe {
        let size = std::mem::size_of::<GlyphInfo>() * all.len().max(1);
        let array = ffi::MemAlloc(size as u32) as *mut GlyphInfo;
        std::ptr::copy_nonoverlapping(all.as_ptr(), array, all.len());
        let mut recs: *mut Rectangle = std::ptr::null_mut();
        let atlas = ffi::GenImageFontAtlas(array, &mut recs, all.len() as i32, px, PADDING, 0);
        let texture = ffi::LoadTextureFromImage(atlas);
        ffi::UnloadImage(atlas);
        ffi::SetTextureFilter(texture, ffi::TextureFilter::TEXTURE_FILTER_BILINEAR as i32);
        ffi::Font { baseSize: px, glyphCount: all.len() as i32, glyphPadding: PADDING, texture, recs, glyphs: array }
    }
}

pub struct Fonts {
    system: Option<RuntimeFonts>,
    codepoints: BTreeSet<i32>,
    faces: HashMap<(Weight, u32), ffi::Font>,
    dirty: bool,
    generation: u64,
}

impl Fonts {
    /// Reads the Runtime font pair from `GIZLET_FONT_DIR` when available.
    /// Otherwise it uses the bundled faces, as it always does on the web.
    pub fn new<'a>(seed: impl IntoIterator<Item = &'a str>) -> Fonts {
        let mut codepoints: BTreeSet<i32> = (32..127).collect();
        codepoints.extend("…·—–“”‘’×°%•←→".chars().map(|c| c as i32));
        let mut fonts =
            Fonts { system: RuntimeFonts::discover(), codepoints, faces: HashMap::new(), dirty: false, generation: 0 };
        for s in seed {
            fonts.ensure(s);
        }
        fonts.dirty = false;
        fonts
    }

    /// Bumps whenever font atlases are cleared or rebuilt, so cached off-screen
    /// targets containing text know to repaint.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Where the active face's text is centered, as a fraction of its size
    /// from the top: the bundled faces' cap midline, or Gizlet Sans's
    /// midline shared by its capitals and Han characters.
    pub fn midline(&self, weight: Weight) -> f32 {
        self.system.as_ref().map_or_else(|| weight.midline(), |system| system.face(weight).midline)
    }

    /// Whether the Runtime's Gizlet Sans is in use, so text can include
    /// Phosphor's icons. The bundled fonts have none.
    pub fn has_phosphor(&self) -> bool {
        self.system.is_some()
    }

    /// Where the middle of a Phosphor icon sits, as a fraction of the size from
    /// the top of the line; `None` without Gizlet Sans.
    pub fn phosphor_middle(&self, weight: Weight) -> Option<f32> {
        self.system.as_ref().map(|system| system.face(weight).phosphor_middle)
    }

    /// Records the characters of `text`; true when some were new.
    pub fn ensure(&mut self, text: &str) -> bool {
        let mut new = false;
        for c in text.chars() {
            if !c.is_control() && self.codepoints.insert(c as i32) {
                self.dirty = true;
                new = true;
            }
        }
        new
    }

    /// Drops atlases that lack newly seen characters. Call between frames.
    pub fn rebuild_if_needed(&mut self) -> bool {
        if self.dirty {
            self.clear();
            self.dirty = false;
            return true;
        }
        false
    }

    pub fn clear(&mut self) {
        if !self.faces.is_empty() {
            self.generation = self.generation.wrapping_add(1);
        }
        for (_, f) in self.faces.drain() {
            unsafe { ffi::UnloadFont(f) };
        }
    }

    /// The atlas for `weight` rasterized at `px` physical pixels.
    pub fn face(&mut self, weight: Weight, px: u32) -> ffi::Font {
        let weight = if self.system.is_some() && weight == Weight::Display { Weight::Bold } else { weight };
        let px = px.clamp(6, 256);
        if let Some(f) = self.faces.get(&(weight, px)) {
            return *f;
        }
        let all = match &self.system {
            Some(system) => {
                let codepoints: Vec<i32> = self.codepoints.iter().copied().collect();
                glyphs(&system.face(weight).bytes, px as i32, &codepoints)
            }
            None => bundled_glyphs(weight, px as i32, &self.codepoints),
        };
        let font = build_atlas(all, px as i32);
        self.faces.insert((weight, px), font);
        font
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_baselines() {
        for font in [INTER_REGULAR, INTER_SEMIBOLD, SPACE_GROTESK_BOLD, DROID_FALLBACK] {
            let b = baseline(font);
            assert!(b > 0.6 && b < 0.95, "{b}");
        }
    }

    #[test]
    fn midlines_are_the_middle_of_capitals() {
        // Inter: (1984 - 1490 / 2) / (1984 + 494); Space Grotesk: (984 - 350) / 1276.
        assert!((Weight::Regular.midline() - 0.5).abs() < 1e-3);
        assert!((Weight::Bold.midline() - 0.5).abs() < 1e-3);
        assert!((Weight::Display.midline() - 0.4969).abs() < 1e-3);
    }

    #[test]
    #[cfg(not(target_os = "emscripten"))]
    fn runtime_fonts_require_a_valid_pair() {
        let dir = std::env::temp_dir().join(format!("rayui-font-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let regular = dir.join("GizletSans-Regular.ttf");
        let bold = dir.join("GizletSans-Bold.ttf");
        std::fs::write(&regular, INTER_REGULAR).unwrap();
        let missing = RuntimeFonts::load(&dir);
        std::fs::write(&bold, &INTER_SEMIBOLD[..64]).unwrap();
        let truncated = RuntimeFonts::load(&dir);
        std::fs::write(&bold, SPACE_GROTESK_BOLD).unwrap();
        let valid = RuntimeFonts::load(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        assert!(missing.is_none());
        assert!(truncated.is_none());
        // Inter: (1984 - 0.375 × 2048) / 2478; Space Grotesk: (984 - 0.375 × 1000) / 1276.
        assert!((valid.face(Weight::Regular).midline - 0.4907).abs() < 1e-3);
        assert!((valid.face(Weight::Bold).midline - 0.4773).abs() < 1e-3);
        // Inter: (1984 - 0.437 × 2048) / 2478.
        assert!((valid.face(Weight::Regular).phosphor_middle - 0.4395).abs() < 1e-3);
        assert!(std::ptr::eq(valid.face(Weight::Bold), valid.face(Weight::Display)));
    }
}
