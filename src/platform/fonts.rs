//! Font atlases holding only the characters each size bucket has used.
//!
//! Gizlet Sans supplies Latin and CJK glyphs in one face per weight. With no
//! Runtime fonts, each atlas combines Inter or Space Grotesk for Latin with
//! Droid Sans Fallback for CJK, shifted onto the Latin face's baseline.
//! Gizlet Sans also carries Phosphor's icons at the codepoints listed in the
//! Runtime's `phosphor-icons.json`; see [`Fonts::has_phosphor`].
//!
//! Requested physical pixel sizes snap upward to fixed buckets
//! ([`FONT_BUCKETS`]) and draw with bilinear filtering. Each `(Weight, bucket)`
//! owns a shelf-packed RGBA8 texture updated incrementally via
//! `UpdateTextureRec`, so unseen characters rasterize only the missing
//! codepoints without clearing or rebuilding other buckets.

use raylib_sys::{self as ffi, GlyphInfo, Rectangle};
use std::collections::{BTreeSet, HashMap, HashSet};

static INTER_REGULAR: &[u8] = include_bytes!("../../fonts/Inter-Regular.ttf");
static INTER_SEMIBOLD: &[u8] = include_bytes!("../../fonts/Inter-SemiBold.ttf");
static SPACE_GROTESK_BOLD: &[u8] = include_bytes!("../../fonts/SpaceGrotesk-Bold.ttf");
static DROID_FALLBACK: &[u8] = include_bytes!("../../fonts/DroidSansFallbackFull.ttf");

/// Fixed physical pixel heights used for font atlases.
pub const FONT_BUCKETS: [u32; 4] = [20, 28, 38, 52];

/// Codepoints from here on are drawn with the CJK face when using bundled fonts.
const CJK_START: i32 = 0x2E80;
/// Private Use Area range where Gizlet Sans carries Phosphor icons.
const PHOSPHOR_START: i32 = 0xE000;
const PHOSPHOR_END: i32 = 0xF8FF;
/// Transparent padding on each side of a packed glyph cell in the atlas.
const PADDING: i32 = 2;
/// Initial square dimension of each bucket's atlas texture.
const INITIAL_ATLAS_SIZE: u32 = 1024;
/// Maximum square dimension a single bucket atlas will grow to.
const MAX_ATLAS_SIZE: u32 = 4096;
/// Maximum bucket height that inherits non-icon seed text on creation so large
/// display buckets only rasterize characters actually shown at display sizes.
const BODY_SEED_MAX_BUCKET: u32 = 28;

/// Snaps a physical pixel size upward to one of [`FONT_BUCKETS`] (capped at 52).
pub fn bucket_px(px: u32) -> u32 {
    for &b in &FONT_BUCKETS {
        if px <= b {
            return b;
        }
    }
    *FONT_BUCKETS.last().unwrap()
}

fn is_phosphor(cp: i32) -> bool {
    (PHOSPHOR_START..=PHOSPHOR_END).contains(&cp)
}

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

fn rasterize_glyphs(system: Option<&RuntimeFonts>, weight: Weight, px: u32, codepoints: &[i32]) -> Vec<GlyphInfo> {
    if codepoints.is_empty() {
        return Vec::new();
    }
    match system {
        Some(system) => glyphs(&system.face(weight).bytes, px as i32, codepoints),
        None => {
            let (latin, cjk): (Vec<i32>, Vec<i32>) = codepoints.iter().copied().partition(|&c| c < CJK_START);
            let mut all = glyphs(weight.latin(), px as i32, &latin);
            let shift = ((baseline(weight.latin()) - baseline(DROID_FALLBACK)) * px as f32).round() as i32;
            for mut g in glyphs(DROID_FALLBACK, px as i32, &cjk) {
                g.offsetY += shift;
                all.push(g);
            }
            all
        }
    }
}

fn free_glyph_image(g: &mut GlyphInfo) {
    if !g.image.data.is_null() {
        unsafe { ffi::UnloadImage(g.image) };
        g.image = ffi::Image { data: std::ptr::null_mut(), width: 0, height: 0, mipmaps: 0, format: 0 };
    }
}

/// Simple row-based shelf packer with uniform transparent padding around every glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ShelfPacker {
    width: u32,
    height: u32,
    padding: u32,
    cursor_x: u32,
    cursor_y: u32,
    row_h: u32,
}

impl ShelfPacker {
    fn new(width: u32, height: u32, padding: u32) -> Self {
        // Reserve a transparent `(2*padding)^2` cell at `(0, 0)` so zero-area
        // glyphs sampled at `(padding, padding)` stay cleanly inside bounds.
        let reserve = padding * 2;
        Self { width, height, padding, cursor_x: reserve, cursor_y: 0, row_h: reserve }
    }

    /// Allocates space for a glyph bitmap of size `(gw, gh)` and returns the
    /// top-left coordinate of its bitmap (inside its padding margin), or `None`
    /// if the atlas cannot fit it.
    fn alloc(&mut self, gw: u32, gh: u32) -> Option<(u32, u32)> {
        if gw == 0 || gh == 0 {
            return Some((self.padding, self.padding));
        }
        let cell_w = gw.checked_add(self.padding * 2)?;
        let cell_h = gh.checked_add(self.padding * 2)?;
        if cell_w > self.width || cell_h > self.height {
            return None;
        }
        if self.cursor_x + cell_w > self.width {
            self.cursor_x = 0;
            self.cursor_y = self.cursor_y.checked_add(self.row_h)?;
            self.row_h = 0;
        }
        if self.cursor_y + cell_h > self.height {
            return None;
        }
        let x = self.cursor_x + self.padding;
        let y = self.cursor_y + self.padding;
        self.cursor_x += cell_w;
        self.row_h = self.row_h.max(cell_h);
        Some((x, y))
    }
}

fn glyph_alpha_at(img: &ffi::Image, idx: usize) -> u8 {
    let gray = ffi::PixelFormat::PIXELFORMAT_UNCOMPRESSED_GRAYSCALE as i32;
    let gray_alpha = ffi::PixelFormat::PIXELFORMAT_UNCOMPRESSED_GRAY_ALPHA as i32;
    let rgba = ffi::PixelFormat::PIXELFORMAT_UNCOMPRESSED_R8G8B8A8 as i32;
    unsafe {
        let base = img.data as *const u8;
        if img.format == gray {
            *base.add(idx)
        } else if img.format == gray_alpha {
            *base.add(idx * 2 + 1)
        } else if img.format == rgba {
            *base.add(idx * 4 + 3)
        } else {
            0
        }
    }
}

fn blit_glyph_rgba(img: &ffi::Image, dst: &mut [[u8; 4]], dst_w: usize, x: u32, y: u32) {
    if img.data.is_null() || img.width <= 0 || img.height <= 0 {
        return;
    }
    let gw = img.width as usize;
    let gh = img.height as usize;
    for row in 0..gh {
        let dst_row = (y as usize + row) * dst_w + x as usize;
        let src_row = row * gw;
        for col in 0..gw {
            dst[dst_row + col] = [255, 255, 255, glyph_alpha_at(img, src_row + col)];
        }
    }
}

fn glyph_to_rgba(img: &ffi::Image, scratch: &mut Vec<u8>) {
    scratch.clear();
    if img.data.is_null() || img.width <= 0 || img.height <= 0 {
        return;
    }
    let n = (img.width as usize) * (img.height as usize);
    scratch.reserve(n * 4);
    if img.format == ffi::PixelFormat::PIXELFORMAT_UNCOMPRESSED_GRAYSCALE as i32 {
        let src = unsafe { std::slice::from_raw_parts(img.data as *const u8, n) };
        for &a in src {
            scratch.extend_from_slice(&[255, 255, 255, a]);
        }
    } else {
        for idx in 0..n {
            scratch.extend_from_slice(&[255, 255, 255, glyph_alpha_at(img, idx)]);
        }
    }
}

fn upload_rgba_texture(pixels: &mut [[u8; 4]], width: u32, height: u32) -> ffi::Texture2D {
    let format = ffi::PixelFormat::PIXELFORMAT_UNCOMPRESSED_R8G8B8A8 as i32;
    if !unsafe { ffi::IsWindowReady() } {
        return ffi::Texture2D { id: 0, width: width as i32, height: height as i32, mipmaps: 1, format };
    }
    let image =
        ffi::Image { data: pixels.as_mut_ptr().cast(), width: width as i32, height: height as i32, mipmaps: 1, format };
    unsafe {
        let tex = ffi::LoadTextureFromImage(image);
        if tex.id != 0 {
            ffi::SetTextureFilter(tex, ffi::TextureFilter::TEXTURE_FILTER_BILINEAR as i32);
            ffi::SetTextureWrap(tex, ffi::TextureWrap::TEXTURE_WRAP_CLAMP as i32);
        }
        tex
    }
}

/// One `(Weight, bucket_px)` shelf-packed atlas whose `GlyphInfo` and
/// `Rectangle` buffers are owned by Rust.
struct ShelfAtlas {
    px: u32,
    max_dim: u32,
    packer: ShelfPacker,
    texture: ffi::Texture2D,
    /// Every codepoint currently backed by this atlas (plus unsupported ones
    /// so we never re-query missing glyphs).
    seen: HashSet<i32>,
    /// Codepoints absent from the active font face; preserved across recycles.
    unsupported: HashSet<i32>,
    pending: Vec<i32>,
    pending_set: HashSet<i32>,
    glyphs: Vec<GlyphInfo>,
    recs: Vec<Rectangle>,
}

impl ShelfAtlas {
    /// Builds a fresh atlas containing `initial_glyphs`, starting at `start_dim`
    /// and doubling up to `max_dim` if needed before uploading once.
    fn build(px: u32, mut initial_glyphs: Vec<GlyphInfo>, attempted: &[i32], start_dim: u32, max_dim: u32) -> Self {
        let max_dim = max_dim.clamp(64, MAX_ATLAS_SIZE);
        let mut dim = start_dim.clamp(64, max_dim);
        let (packer, positions) = loop {
            let mut packer = ShelfPacker::new(dim, dim, PADDING as u32);
            let mut positions = Vec::with_capacity(initial_glyphs.len());
            let mut fits = true;
            for g in &initial_glyphs {
                let gw = g.image.width.max(0) as u32;
                let gh = g.image.height.max(0) as u32;
                if let Some(pos) = packer.alloc(gw, gh) {
                    positions.push(Some(pos));
                } else if dim < max_dim {
                    fits = false;
                    break;
                } else {
                    positions.push(None);
                }
            }
            if fits {
                break (packer, positions);
            }
            dim = (dim * 2).min(max_dim);
        };

        let found: HashSet<i32> = initial_glyphs.iter().map(|g| g.value).collect();
        let unsupported: HashSet<i32> = attempted.iter().copied().filter(|cp| !found.contains(cp)).collect();

        let mut pixels = vec![[255u8, 255, 255, 0]; (dim as usize) * (dim as usize)];
        let mut glyphs = Vec::with_capacity(initial_glyphs.len());
        let mut recs = Vec::with_capacity(initial_glyphs.len());
        let mut seen: HashSet<i32> = unsupported.clone();
        for (mut g, pos) in initial_glyphs.drain(..).zip(positions) {
            if let Some((x, y)) = pos {
                let gw = g.image.width.max(0) as u32;
                let gh = g.image.height.max(0) as u32;
                if gw > 0 && gh > 0 {
                    blit_glyph_rgba(&g.image, &mut pixels, dim as usize, x, y);
                }
                recs.push(Rectangle { x: x as f32, y: y as f32, width: gw as f32, height: gh as f32 });
                free_glyph_image(&mut g);
                seen.insert(g.value);
                glyphs.push(g);
            } else {
                free_glyph_image(&mut g);
            }
        }
        let texture = upload_rgba_texture(&mut pixels, dim, dim);
        Self {
            px,
            max_dim,
            packer,
            texture,
            seen,
            unsupported,
            pending: Vec::new(),
            pending_set: HashSet::new(),
            glyphs,
            recs,
        }
    }

    /// Appends `new_glyphs` incrementally via `UpdateTextureRec`, doubling only
    /// this bucket if its shelf runs out of space, or recycling it with
    /// `base_cps` + this batch once at `max_dim`. Returns true when any glyph
    /// was packed or the texture was rebuilt.
    fn append_incremental(
        &mut self,
        mut new_glyphs: Vec<GlyphInfo>,
        attempted: &[i32],
        base_cps: &[i32],
        rasterize_all: impl FnOnce(&[i32]) -> Vec<GlyphInfo>,
    ) -> bool {
        let found: HashSet<i32> = new_glyphs.iter().map(|g| g.value).collect();
        for &cp in attempted {
            if !found.contains(&cp) {
                self.unsupported.insert(cp);
                self.seen.insert(cp);
            }
        }
        if new_glyphs.is_empty() {
            return false;
        }
        let batch_cps: Vec<i32> = new_glyphs.iter().map(|g| g.value).collect();
        let mut scratch = Vec::new();
        let mut added = false;
        let mut overflow_at: Option<usize> = None;

        for (idx, g) in new_glyphs.iter_mut().enumerate() {
            let gw = g.image.width.max(0) as u32;
            let gh = g.image.height.max(0) as u32;
            let Some((x, y)) = self.packer.alloc(gw, gh) else {
                overflow_at = Some(idx);
                break;
            };
            let rec = Rectangle { x: x as f32, y: y as f32, width: gw as f32, height: gh as f32 };
            if gw > 0 && gh > 0 && self.texture.id != 0 {
                glyph_to_rgba(&g.image, &mut scratch);
                unsafe { ffi::UpdateTextureRec(self.texture, rec, scratch.as_ptr().cast()) };
            }
            free_glyph_image(g);
            self.seen.insert(g.value);
            self.glyphs.push(*g);
            self.recs.push(rec);
            added = true;
        }

        if let Some(start) = overflow_at {
            let remaining_cps: Vec<i32> = new_glyphs[start..].iter().map(|g| g.value).collect();
            for g in &mut new_glyphs[start..] {
                free_glyph_image(g);
            }
            let pending = std::mem::take(&mut self.pending);
            let pending_set = std::mem::take(&mut self.pending_set);
            if self.packer.width < self.max_dim {
                let mut all_cps: Vec<i32> = Vec::with_capacity(self.glyphs.len() + remaining_cps.len());
                all_cps.extend(self.glyphs.iter().map(|g| g.value));
                all_cps.extend(remaining_cps);
                let rebuilt_glyphs = rasterize_all(&all_cps);
                let next_dim = (self.packer.width * 2).min(self.max_dim);
                let unsupported = std::mem::take(&mut self.unsupported);
                let mut grown = Self::build(self.px, rebuilt_glyphs, &all_cps, next_dim, self.max_dim);
                grown.unsupported.extend(unsupported.iter().copied());
                grown.seen.extend(unsupported);
                grown.pending = pending;
                grown.pending_set = pending_set;
                // Replacing `*self` drops the previous `ShelfAtlas` and unloads its old texture.
                *self = grown;
            } else {
                // Already at `max_dim`: recycle this bucket with base glyphs +
                // the current batch so newer screens never get stuck on `?`.
                let mut reset_cps: Vec<i32> = Vec::with_capacity(base_cps.len() + batch_cps.len());
                let mut dedup = HashSet::with_capacity(base_cps.len() + batch_cps.len());
                for &cp in base_cps.iter().chain(batch_cps.iter()) {
                    if dedup.insert(cp) {
                        reset_cps.push(cp);
                    }
                }
                let rebuilt_glyphs = rasterize_all(&reset_cps);
                let unsupported = std::mem::take(&mut self.unsupported);
                let mut recycled = Self::build(self.px, rebuilt_glyphs, &reset_cps, self.max_dim, self.max_dim);
                recycled.unsupported.extend(unsupported.iter().copied());
                recycled.seen.extend(unsupported);
                recycled.pending = pending;
                recycled.pending_set = pending_set;
                *self = recycled;
            }
            return true;
        }
        added
    }

    fn font(&mut self) -> ffi::Font {
        ffi::Font {
            baseSize: self.px as i32,
            glyphCount: self.glyphs.len() as i32,
            glyphPadding: PADDING,
            texture: self.texture,
            recs: self.recs.as_mut_ptr(),
            glyphs: self.glyphs.as_mut_ptr(),
        }
    }
}

impl Drop for ShelfAtlas {
    fn drop(&mut self) {
        if self.texture.id != 0 {
            unsafe { ffi::UnloadTexture(self.texture) };
            self.texture.id = 0;
        }
    }
}

pub struct Fonts {
    system: Option<RuntimeFonts>,
    base_codepoints: BTreeSet<i32>,
    phosphor_seed: BTreeSet<i32>,
    body_seed: BTreeSet<i32>,
    faces: HashMap<(Weight, u32), ShelfAtlas>,
    pending_unbuilt: HashMap<(Weight, u32), Vec<i32>>,
    pending_unbuilt_set: HashMap<(Weight, u32), HashSet<i32>>,
    generation: u64,
    initial_atlas_size: u32,
    max_atlas_size: u32,
}

impl Fonts {
    /// Reads the Runtime font pair from `GIZLET_FONT_DIR` when available.
    /// Otherwise it uses the bundled faces, as it always does on the web.
    pub fn new<'a>(seed: impl IntoIterator<Item = &'a str>) -> Fonts {
        let mut base_codepoints: BTreeSet<i32> = (32..127).collect();
        base_codepoints.extend("…·—–“”‘’×°%•←→".chars().map(|c| c as i32));
        let mut fonts = Fonts {
            system: RuntimeFonts::discover(),
            base_codepoints,
            phosphor_seed: BTreeSet::new(),
            body_seed: BTreeSet::new(),
            faces: HashMap::new(),
            pending_unbuilt: HashMap::new(),
            pending_unbuilt_set: HashMap::new(),
            generation: 0,
            initial_atlas_size: INITIAL_ATLAS_SIZE,
            max_atlas_size: MAX_ATLAS_SIZE,
        };
        for s in seed {
            fonts.ensure(s);
        }
        fonts
    }

    /// Bumps whenever font atlases are created, incrementally updated, grown or
    /// cleared, so cached off-screen targets containing text know to repaint.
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

    fn effective_weight(&self, weight: Weight) -> Weight {
        if self.system.is_some() && weight == Weight::Display {
            Weight::Bold
        } else {
            weight
        }
    }

    fn bucket_key(&self, weight: Weight, px: u32) -> (Weight, u32) {
        (self.effective_weight(weight), bucket_px(px))
    }

    /// Records the characters of `text` into the shared seed sets (Phosphor
    /// icons for all buckets, other characters for body buckets ≤ 28 px) and
    /// queues any missing glyphs into matching already-built buckets.
    pub fn ensure(&mut self, text: &str) -> bool {
        let mut any_new = false;
        for c in text.chars() {
            if c.is_control() {
                continue;
            }
            let cp = c as i32;
            if self.base_codepoints.contains(&cp) {
                continue;
            }
            if is_phosphor(cp) {
                if self.phosphor_seed.insert(cp) {
                    any_new = true;
                }
                for atlas in self.faces.values_mut() {
                    if !atlas.seen.contains(&cp) && atlas.pending_set.insert(cp) {
                        atlas.pending.push(cp);
                        any_new = true;
                    }
                }
            } else {
                if self.body_seed.insert(cp) {
                    any_new = true;
                }
                for (&(_, bucket), atlas) in self.faces.iter_mut() {
                    if bucket <= BODY_SEED_MAX_BUCKET && !atlas.seen.contains(&cp) && atlas.pending_set.insert(cp) {
                        atlas.pending.push(cp);
                        any_new = true;
                    }
                }
            }
        }
        any_new
    }

    /// Queues any glyphs from `text` not yet uploaded in the `(weight, px)`
    /// bucket. Returns `true` when at least one character in `text` is not yet
    /// present in the uploaded bucket (either newly queued or still pending).
    pub fn ensure_for(&mut self, weight: Weight, px: u32, text: &str) -> bool {
        if text.chars().all(char::is_control) {
            return false;
        }
        let key = self.bucket_key(weight, px);
        if let Some(atlas) = self.faces.get_mut(&key) {
            let mut missing = false;
            for c in text.chars() {
                if c.is_control() {
                    continue;
                }
                let cp = c as i32;
                if !atlas.seen.contains(&cp) {
                    missing = true;
                    if atlas.pending_set.insert(cp) {
                        atlas.pending.push(cp);
                    }
                }
            }
            missing
        } else {
            let entry = self.pending_unbuilt.entry(key).or_default();
            let set = self.pending_unbuilt_set.entry(key).or_default();
            for c in text.chars() {
                if c.is_control() {
                    continue;
                }
                let cp = c as i32;
                let seeded = self.base_codepoints.contains(&cp)
                    || self.phosphor_seed.contains(&cp)
                    || (key.1 <= BODY_SEED_MAX_BUCKET && self.body_seed.contains(&cp));
                if !seeded && set.insert(cp) {
                    entry.push(cp);
                }
            }
            true
        }
    }

    /// Whether any bucket has glyphs waiting to be uploaded on the next
    /// [`Fonts::rebuild_if_needed`] call.
    pub fn has_pending(&self) -> bool {
        !self.pending_unbuilt.is_empty() || self.faces.values().any(|f| !f.pending.is_empty())
    }

    /// Whether any character in `text` is still awaiting upload in `(weight, px)`.
    pub fn has_pending_for(&self, weight: Weight, px: u32, text: &str) -> bool {
        let key = self.bucket_key(weight, px);
        let Some(atlas) = self.faces.get(&key) else {
            return !text.chars().all(char::is_control);
        };
        if atlas.pending_set.is_empty() {
            return false;
        }
        text.chars().filter(|c| !c.is_control()).any(|c| atlas.pending_set.contains(&(c as i32)))
    }

    fn initial_codepoints_for(&self, bucket: u32, extra: &[i32]) -> Vec<i32> {
        // Keep ASCII first so raylib's linear `GetGlyphIndex` resolves common
        // Latin characters and digits immediately.
        let mut out = Vec::with_capacity(
            self.base_codepoints.len()
                + self.phosphor_seed.len()
                + if bucket <= BODY_SEED_MAX_BUCKET { self.body_seed.len() } else { 0 }
                + extra.len(),
        );
        let mut seen = HashSet::with_capacity(out.capacity());
        for &cp in &self.base_codepoints {
            if seen.insert(cp) {
                out.push(cp);
            }
        }
        for &cp in &self.phosphor_seed {
            if seen.insert(cp) {
                out.push(cp);
            }
        }
        if bucket <= BODY_SEED_MAX_BUCKET {
            for &cp in &self.body_seed {
                if seen.insert(cp) {
                    out.push(cp);
                }
            }
        }
        for &cp in extra {
            if seen.insert(cp) {
                out.push(cp);
            }
        }
        out
    }

    fn build_bucket(&mut self, key: (Weight, u32), extra: &[i32]) {
        let cps = self.initial_codepoints_for(key.1, extra);
        let initial = rasterize_glyphs(self.system.as_ref(), key.0, key.1, &cps);
        let atlas = ShelfAtlas::build(key.1, initial, &cps, self.initial_atlas_size, self.max_atlas_size);
        self.faces.insert(key, atlas);
    }

    /// Incrementally uploads any newly seen glyphs into their buckets (or builds
    /// buckets prewarmed since the last frame). Call before `BeginDrawing()`.
    pub fn rebuild_if_needed(&mut self) -> bool {
        let mut changed = false;

        if !self.pending_unbuilt.is_empty() {
            let unbuilt = std::mem::take(&mut self.pending_unbuilt);
            self.pending_unbuilt_set.clear();
            for (key, extra) in unbuilt {
                if !self.faces.contains_key(&key) {
                    self.build_bucket(key, &extra);
                    changed = true;
                } else if !extra.is_empty() {
                    if let Some(atlas) = self.faces.get_mut(&key) {
                        for cp in extra {
                            if !atlas.seen.contains(&cp) && atlas.pending_set.insert(cp) {
                                atlas.pending.push(cp);
                            }
                        }
                    }
                }
            }
        }

        let base_recycle: Vec<i32> = self.base_codepoints.iter().chain(&self.phosphor_seed).copied().collect();
        let system = self.system.as_ref();
        for (&(weight, bucket), atlas) in self.faces.iter_mut() {
            if atlas.pending.is_empty() {
                continue;
            }
            let pending = std::mem::take(&mut atlas.pending);
            atlas.pending_set.clear();
            let new_glyphs = rasterize_glyphs(system, weight, bucket, &pending);
            if atlas.append_incremental(new_glyphs, &pending, &base_recycle, |all| {
                rasterize_glyphs(system, weight, bucket, all)
            }) {
                changed = true;
            }
        }

        if changed {
            self.generation = self.generation.wrapping_add(1);
        }
        changed
    }

    pub fn clear(&mut self) {
        if !self.faces.is_empty() {
            self.generation = self.generation.wrapping_add(1);
        }
        self.faces.clear();
        self.pending_unbuilt.clear();
        self.pending_unbuilt_set.clear();
    }

    /// The atlas for `weight` rasterized at the snapped bucket for `px` physical pixels.
    pub fn face(&mut self, weight: Weight, px: u32) -> ffi::Font {
        let key = self.bucket_key(weight, px);
        if !self.faces.contains_key(&key) {
            let extra = self.pending_unbuilt.remove(&key).unwrap_or_default();
            self.pending_unbuilt_set.remove(&key);
            self.build_bucket(key, &extra);
        }
        self.faces.get_mut(&key).unwrap().font()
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
    fn pixel_heights_snap_upward_to_fixed_buckets() {
        assert_eq!(bucket_px(6), 20);
        assert_eq!(bucket_px(20), 20);
        assert_eq!(bucket_px(21), 28);
        assert_eq!(bucket_px(28), 28);
        assert_eq!(bucket_px(29), 38);
        assert_eq!(bucket_px(38), 38);
        assert_eq!(bucket_px(39), 52);
        assert_eq!(bucket_px(52), 52);
        assert_eq!(bucket_px(120), 52);
    }

    #[test]
    fn shelf_packer_wraps_rows_and_detects_overflow() {
        let mut p = ShelfPacker::new(64, 64, 2);
        // Zero-area glyph stays inside the reserved transparent cell.
        assert_eq!(p.alloc(0, 0), Some((2, 2)));
        let a = p.alloc(20, 20).unwrap();
        let b = p.alloc(20, 24).unwrap();
        // Both fit on the first row (4 + 24 + 24 = 52 <= 64).
        assert_eq!(a, (6, 2));
        assert_eq!(b, (30, 2));
        // Third glyph wraps to the next shelf (row_h = 24 + 4 = 28).
        let c = p.alloc(20, 20).unwrap();
        assert_eq!(c, (2, 30));
        // A taller glyph cannot fit in the remaining vertical space (28 + 24 = 52, 28 + 40 = 68 > 64).
        assert_eq!(p.alloc(60, 40), None);
    }

    #[test]
    fn buckets_reuse_atlases_and_keep_large_buckets_free_of_body_seed() {
        let mut fonts = Fonts::new(["正文种子汉字不应进入大字号桶"]);
        // Two pixel heights in the same bucket share one face.
        let f1 = fonts.face(Weight::Regular, 22);
        let f2 = fonts.face(Weight::Regular, 28);
        assert_eq!(f1.baseSize, 28);
        assert_eq!(f2.baseSize, 28);
        assert_eq!(fonts.faces.len(), 1);
        assert!(fonts.faces[&(Weight::Regular, 28)].seen.contains(&('正' as i32)));

        // Large display bucket (52 px) ignores body seed and only packs what it needs.
        fonts.ensure_for(Weight::Bold, 44, "游戏");
        assert!(fonts.has_pending());
        assert!(fonts.rebuild_if_needed());
        assert!(!fonts.has_pending());
        let big = &fonts.faces[&(Weight::Bold, 52)];
        assert!(big.seen.contains(&('游' as i32)));
        assert!(big.seen.contains(&('戏' as i32)));
        assert!(!big.seen.contains(&('正' as i32)));
    }

    #[test]
    fn incremental_updates_append_without_clearing_other_buckets_and_grow_on_overflow() {
        let mut fonts = Fonts::new(std::iter::empty());
        // Force a tiny starting atlas so adding a handful of CJK glyphs triggers growth.
        fonts.initial_atlas_size = 128;

        // Build two buckets: 20 px and 38 px.
        let _ = fonts.face(Weight::Regular, 20);
        let _ = fonts.face(Weight::Bold, 38);
        let initial_20_count = fonts.faces[&(Weight::Regular, 20)].glyphs.len();
        let initial_38_count = fonts.faces[&(Weight::Bold, 38)].glyphs.len();
        let initial_38_dim = fonts.faces[&(Weight::Bold, 38)].packer.width;
        let gen0 = fonts.generation();

        // Small incremental batch fits in-place without growing the atlas.
        let small = "自助大胃王";
        assert!(fonts.ensure_for(Weight::Bold, 38, small));
        assert!(fonts.has_pending_for(Weight::Bold, 38, small));
        assert!(fonts.rebuild_if_needed());
        assert!(fonts.generation() > gen0);
        assert!(!fonts.has_pending());
        assert_eq!(fonts.faces[&(Weight::Bold, 38)].packer.width, initial_38_dim);
        assert_eq!(fonts.faces[&(Weight::Bold, 38)].glyphs.len(), initial_38_count + 5);

        // Large batch of CJK glyphs overflows the 38 px atlas and doubles only that bucket.
        let overflow: String = (0x4E00u32..0x4F20u32).filter_map(char::from_u32).collect();
        let gen1 = fonts.generation();
        assert!(fonts.ensure_for(Weight::Bold, 38, &overflow));
        assert!(fonts.rebuild_if_needed());
        assert!(fonts.generation() > gen1);
        assert!(!fonts.has_pending());
        assert!(!fonts.has_pending_for(Weight::Bold, 38, &overflow));

        // 38 px grew in place and preserved ASCII, the first batch, and all overflow glyphs.
        let big = &fonts.faces[&(Weight::Bold, 38)];
        assert!(big.packer.width > initial_38_dim, "expected growth beyond {initial_38_dim}");
        assert!(big.glyphs.iter().any(|g| g.value == '?' as i32));
        for ch in small.chars().chain(overflow.chars()) {
            assert!(big.seen.contains(&(ch as i32)));
        }
        // 20 px bucket was completely untouched.
        assert_eq!(fonts.faces[&(Weight::Regular, 20)].glyphs.len(), initial_20_count);

        // Unrepresentable characters are tried once and marked seen so they never loop.
        assert!(fonts.ensure_for(Weight::Bold, 38, "🚀"));
        fonts.rebuild_if_needed();
        assert!(!fonts.ensure_for(Weight::Bold, 38, "🚀"));
        assert!(!fonts.has_pending());
    }

    #[test]
    fn max_capacity_bucket_recycles_for_new_glyphs_while_keeping_unsupported_seen() {
        let mut fonts = Fonts::new(std::iter::empty());
        // Cap the bucket at 512×512 so adding a second large CJK wave hits max capacity.
        fonts.initial_atlas_size = 512;
        fonts.max_atlas_size = 512;
        let _ = fonts.face(Weight::Bold, 38);

        assert!(fonts.ensure_for(Weight::Bold, 38, "🚀"));
        fonts.rebuild_if_needed();

        let wave1: String = (0x4E00u32..0x4E80u32).filter_map(char::from_u32).collect();
        fonts.ensure_for(Weight::Bold, 38, &wave1);
        fonts.rebuild_if_needed();

        let wave2: String = (0x4F00u32..0x4F80u32).filter_map(char::from_u32).collect();
        fonts.ensure_for(Weight::Bold, 38, &wave2);
        assert!(fonts.rebuild_if_needed());

        let big = &fonts.faces[&(Weight::Bold, 38)];
        assert_eq!(big.packer.width, 512);
        // Wave2's glyphs are packed in the recycled atlas (not silently dropped).
        let first_w2 = wave2.chars().next().unwrap() as i32;
        let last_w2 = wave2.chars().last().unwrap() as i32;
        assert!(big.glyphs.iter().any(|g| g.value == first_w2));
        assert!(big.glyphs.iter().any(|g| g.value == last_w2));
        // Previously seen unsupported codepoints stay remembered across recycling.
        assert!(!fonts.ensure_for(Weight::Bold, 38, "🚀"));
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
