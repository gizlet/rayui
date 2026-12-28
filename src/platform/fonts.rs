//! Font atlases holding only the characters each size bucket has used.
//!
//! Gizlet Sans supplies Latin and CJK glyphs in one face per weight. With no
//! Runtime fonts (desktop/web), each atlas combines Inter or Space Grotesk for
//! Latin with Droid Sans Fallback for CJK, shifted onto the Latin face's
//! baseline. On Gizlet OS (`feature = "gizlet-os"`), the bundled fallback faces
//! are omitted from the binary and Runtime fonts are memory-mapped read-only.
//! Gizlet Sans also carries Phosphor's icons at the codepoints listed in the
//! Runtime's `phosphor-icons.json`; see [`Fonts::has_phosphor`].
//!
//! Requested physical pixel sizes snap upward to fixed buckets
//! ([`FONT_BUCKETS`]) and draw with bilinear filtering. Each `(Weight, bucket)`
//! owns a shelf-packed single-alpha texture (`GRAY_ALPHA` on GPU = 2 bytes/px,
//! 1-byte `.r8` CPU shadow & disk cache) updated in dirty-row batches via
//! `UpdateTextureRec`, with O(1) codepoint lookup and per-bucket generations.

use raylib_sys::{self as ffi, GlyphInfo, Rectangle};
use std::collections::{BTreeSet, HashMap, HashSet};
#[cfg(not(target_os = "emscripten"))]
use std::path::{Path, PathBuf};

#[cfg(not(feature = "gizlet-os"))]
static INTER_REGULAR: &[u8] = include_bytes!("../../fonts/Inter-Regular.ttf");
#[cfg(not(feature = "gizlet-os"))]
static INTER_SEMIBOLD: &[u8] = include_bytes!("../../fonts/Inter-SemiBold.ttf");
/// Kept on `gizlet-os` too (113 KiB) as a lightweight emergency fallback so
/// text and measurements stay usable if `GIZLET_FONT_DIR` is unset or invalid,
/// while stripping the other 4.64 MiB of unused bundled fonts.
static SPACE_GROTESK_BOLD: &[u8] = include_bytes!("../../fonts/SpaceGrotesk-Bold.ttf");
#[cfg(not(feature = "gizlet-os"))]
static DROID_FALLBACK: &[u8] = include_bytes!("../../fonts/DroidSansFallbackFull.ttf");

/// Fixed physical pixel heights used for font atlases.
pub const FONT_BUCKETS: [u32; 5] = [20, 28, 38, 52, 72];

/// Codepoints from here on are drawn with the CJK face when using bundled fonts.
#[cfg(not(feature = "gizlet-os"))]
const CJK_START: i32 = 0x2E80;
/// Private Use Area range where Gizlet Sans carries Phosphor icons.
const PHOSPHOR_START: i32 = 0xE000;
const PHOSPHOR_END: i32 = 0xF8FF;
/// Transparent padding on each side of a packed glyph cell in the atlas.
const PADDING: i32 = 2;
/// Initial square dimension of a body bucket's atlas texture.
const INITIAL_ATLAS_SIZE: u32 = 1024;
/// Initial square dimension of a sparse / display bucket's atlas texture.
const SPARSE_ATLAS_SIZE: u32 = 512;
/// Maximum square dimension a single bucket atlas will grow to.
const MAX_ATLAS_SIZE: u32 = 4096;
/// Default maximum bucket height that inherits non-icon seed text on creation.
const BODY_SEED_MAX_BUCKET: u32 = 28;
/// Magic header + format version for `.r8` font atlas disk cache files.
#[cfg(not(target_os = "emscripten"))]
const CACHE_MAGIC: &[u8; 4] = b"GZF1";
/// Maximum total bytes kept inside the font atlas disk cache directory.
#[cfg(not(target_os = "emscripten"))]
const CACHE_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// Snaps a physical pixel size upward to one of [`FONT_BUCKETS`] (capped at 72).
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
    #[cfg(not(target_os = "emscripten"))]
    fn tag(self) -> u8 {
        match self {
            Weight::Regular => 0,
            Weight::Bold => 1,
            Weight::Display => 2,
        }
    }

    /// The bundled face's cap midline as a fraction of its size. Use
    /// [`Fonts::midline`] for the active face's midline.
    pub fn midline(self) -> f32 {
        #[cfg(not(feature = "gizlet-os"))]
        {
            static MIDLINES: std::sync::OnceLock<[f32; 3]> = std::sync::OnceLock::new();
            let m = MIDLINES
                .get_or_init(|| [Weight::Regular, Weight::Bold, Weight::Display].map(|w| cap_middle(w.latin())));
            m[self as usize]
        }
        #[cfg(feature = "gizlet-os")]
        {
            match self {
                Weight::Regular | Weight::Bold => 0.5,
                Weight::Display => 0.4969,
            }
        }
    }

    #[cfg(not(feature = "gizlet-os"))]
    fn latin(self) -> &'static [u8] {
        match self {
            Weight::Regular => INTER_REGULAR,
            Weight::Bold => INTER_SEMIBOLD,
            Weight::Display => SPACE_GROTESK_BOLD,
        }
    }
}

/// Immutable font bytes: memory-mapped on Unix (avoids faulting 28 MiB of TTF
/// pages on startup), heap-backed fallback on non-Unix platforms.
enum FontBytes {
    #[cfg(all(unix, not(target_os = "emscripten")))]
    Mmap { ptr: *const u8, len: usize },
    #[cfg(any(not(unix), target_os = "emscripten", test))]
    #[allow(dead_code)]
    Owned(Vec<u8>),
}

// SAFETY: `FontBytes::Mmap` maps a read-only private file region (`PROT_READ | MAP_PRIVATE`)
// that is never mutated through `ptr` and unmapped only in `Drop`.
unsafe impl Send for FontBytes {}
unsafe impl Sync for FontBytes {}

impl FontBytes {
    #[cfg(all(unix, not(target_os = "emscripten")))]
    fn open(path: &Path) -> Option<(Self, FontFingerprint)> {
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::io::AsRawFd;

        let file = std::fs::File::open(path).ok()?;
        let meta = file.metadata().ok()?;
        let len = usize::try_from(meta.len()).ok()?;
        if len < 12 {
            return None;
        }
        let ptr =
            unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_PRIVATE, file.as_raw_fd(), 0) };
        if ptr == libc::MAP_FAILED || ptr.is_null() {
            return None;
        }
        let fp = FontFingerprint {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.len(),
            mtime_sec: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
        };
        Some((Self::Mmap { ptr: ptr.cast::<u8>(), len }, fp))
    }

    #[cfg(all(not(unix), not(target_os = "emscripten")))]
    fn open(path: &Path) -> Option<(Self, FontFingerprint)> {
        let meta = std::fs::metadata(path).ok()?;
        let bytes = std::fs::read(path).ok()?;
        if bytes.len() < 12 {
            return None;
        }
        let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default();
        let fp = FontFingerprint {
            dev: 0,
            ino: 0,
            size: meta.len(),
            mtime_sec: mtime.as_secs() as i64,
            mtime_nsec: mtime.subsec_nanos() as i64,
        };
        Some((Self::Owned(bytes), fp))
    }

    fn as_slice(&self) -> &[u8] {
        match self {
            #[cfg(all(unix, not(target_os = "emscripten")))]
            Self::Mmap { ptr, len } => unsafe { std::slice::from_raw_parts(*ptr, *len) },
            #[cfg(any(not(unix), target_os = "emscripten", test))]
            Self::Owned(v) => v.as_slice(),
        }
    }
}

impl Drop for FontBytes {
    fn drop(&mut self) {
        #[cfg(all(unix, not(target_os = "emscripten")))]
        #[allow(irrefutable_let_patterns)]
        if let Self::Mmap { ptr, len } = *self {
            if !ptr.is_null() && len > 0 {
                unsafe { libc::munmap(ptr.cast_mut().cast(), len) };
            }
        }
    }
}

#[cfg(not(target_os = "emscripten"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct FontFingerprint {
    dev: u64,
    ino: u64,
    size: u64,
    mtime_sec: i64,
    mtime_nsec: i64,
}

#[cfg(not(target_os = "emscripten"))]
impl FontFingerprint {
    fn hash_into(self, h: &mut Fnv1a) {
        h.write_u64(self.dev);
        h.write_u64(self.ino);
        h.write_u64(self.size);
        h.write_u64(self.mtime_sec as u64);
        h.write_u64(self.mtime_nsec as u64);
    }
}

struct RuntimeFace {
    bytes: FontBytes,
    #[cfg(not(target_os = "emscripten"))]
    fingerprint: FontFingerprint,
    /// Where text is centered, as a fraction of the size from the top.
    midline: f32,
    /// Where the middle of a Phosphor icon sits, as a fraction of the size from the top.
    phosphor_middle: f32,
}

impl RuntimeFace {
    #[cfg(not(target_os = "emscripten"))]
    fn load(path: &Path) -> Option<Self> {
        let (bytes, fingerprint) = FontBytes::open(path)?;
        let slice = bytes.as_slice();
        if !slice.starts_with(b"\0\x01\0\0") {
            return None;
        }
        // Single header/cmap parse via ttf-parser (touches only table directory,
        // hhea, head, and cmap pages; leaves the multi-MiB glyf table unfaulted).
        let font = ttf_parser::Face::parse(slice, 0).ok()?;
        if font.tables().glyf.is_none() || font.glyph_index('?').is_none() {
            return None;
        }
        let ascender = font.ascender() as f32;
        let descender = font.descender() as f32;
        let height = ascender - descender;
        if height <= 0.0 {
            return None;
        }
        let baseline = ascender / height;
        let em = font.units_per_em() as f32 / height;
        // Gizlet Sans centers its capitals and Han characters together about
        // 0.375 em above the baseline, and the middle of Phosphor's square
        // icons 0.437 em above it.
        let midline = baseline - 0.375 * em;
        let phosphor_middle = baseline - 0.437 * em;
        Some(Self { bytes, fingerprint, midline, phosphor_middle })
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
            Self::load(Path::new(&dir))
        }
        #[cfg(target_os = "emscripten")]
        {
            None
        }
    }

    #[cfg(not(target_os = "emscripten"))]
    fn load(dir: &Path) -> Option<Self> {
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
#[cfg(not(feature = "gizlet-os"))]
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

/// Where the middle of capital letters sits, as a fraction of the pixel
/// height raylib scales a face to, measured from the top of the line (the
/// ascender): (ascender - cap height / 2) / (ascender - descender).
#[cfg(not(feature = "gizlet-os"))]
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
    if font.is_empty() || codepoints.is_empty() {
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
        Some(system) => glyphs(system.face(weight).bytes.as_slice(), px as i32, codepoints),
        None => {
            #[cfg(not(feature = "gizlet-os"))]
            {
                let (latin, cjk): (Vec<i32>, Vec<i32>) = codepoints.iter().copied().partition(|&c| c < CJK_START);
                let mut all = glyphs(weight.latin(), px as i32, &latin);
                let shift = ((baseline(weight.latin()) - baseline(DROID_FALLBACK)) * px as f32).round() as i32;
                for mut g in glyphs(DROID_FALLBACK, px as i32, &cjk) {
                    g.offsetY += shift;
                    all.push(g);
                }
                all
            }
            #[cfg(feature = "gizlet-os")]
            {
                let _ = weight;
                glyphs(SPACE_GROTESK_BOLD, px as i32, codepoints)
            }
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

fn blit_glyph_r8(img: &ffi::Image, dst: &mut [u8], dst_w: usize, x: u32, y: u32) {
    if img.data.is_null() || img.width <= 0 || img.height <= 0 {
        return;
    }
    let gw = img.width as usize;
    let gh = img.height as usize;
    let gray = ffi::PixelFormat::PIXELFORMAT_UNCOMPRESSED_GRAYSCALE as i32;
    if img.format == gray {
        let src = unsafe { std::slice::from_raw_parts(img.data as *const u8, gw * gh) };
        for row in 0..gh {
            let dst_off = (y as usize + row) * dst_w + x as usize;
            let src_off = row * gw;
            dst[dst_off..dst_off + gw].copy_from_slice(&src[src_off..src_off + gw]);
        }
    } else {
        for row in 0..gh {
            let dst_row = (y as usize + row) * dst_w + x as usize;
            let src_row = row * gw;
            for col in 0..gw {
                dst[dst_row + col] = glyph_alpha_at(img, src_row + col);
            }
        }
    }
}

fn blit_r8_rect(
    src: &[u8],
    src_w: usize,
    sx: usize,
    sy: usize,
    gw: usize,
    gh: usize,
    dst: &mut [u8],
    dst_w: usize,
    dx: usize,
    dy: usize,
) {
    if gw == 0 || gh == 0 {
        return;
    }
    for row in 0..gh {
        let s_off = (sy + row) * src_w + sx;
        let d_off = (dy + row) * dst_w + dx;
        dst[d_off..d_off + gw].copy_from_slice(&src[s_off..s_off + gw]);
    }
}

fn expand_r8_to_gray_alpha(src: &[u8], scratch: &mut Vec<u8>) {
    scratch.clear();
    scratch.reserve(src.len() * 2);
    for &a in src {
        scratch.push(255);
        scratch.push(a);
    }
}

/// Uploads a 1-byte alpha atlas to GPU as `PIXELFORMAT_UNCOMPRESSED_GRAY_ALPHA`
/// (`[255, alpha]`: `GL_RG8` + `{R,R,R,G}` on GL 3.3, `GL_LUMINANCE_ALPHA` on
/// GLES 3.0 & WebGL 1 — 2× less VRAM/bandwidth than RGBA8 and 100% compatible
/// with raylib's default shader and direct `DrawTextEx` callers).
fn upload_gray_alpha_texture(pixels_r8: &[u8], width: u32, height: u32) -> ffi::Texture2D {
    let format = ffi::PixelFormat::PIXELFORMAT_UNCOMPRESSED_GRAY_ALPHA as i32;
    if !unsafe { ffi::IsWindowReady() } {
        return ffi::Texture2D { id: 0, width: width as i32, height: height as i32, mipmaps: 1, format };
    }
    let mut ga = Vec::with_capacity(pixels_r8.len() * 2);
    expand_r8_to_gray_alpha(pixels_r8, &mut ga);
    let image =
        ffi::Image { data: ga.as_mut_ptr().cast(), width: width as i32, height: height as i32, mipmaps: 1, format };
    unsafe {
        let tex = ffi::LoadTextureFromImage(image);
        if tex.id != 0 {
            ffi::SetTextureFilter(tex, ffi::TextureFilter::TEXTURE_FILTER_BILINEAR as i32);
            ffi::SetTextureWrap(tex, ffi::TextureWrap::TEXTURE_WRAP_CLAMP as i32);
        }
        tex
    }
}

fn build_lookup_tables(glyphs: &[GlyphInfo]) -> ([u16; 128], HashMap<i32, usize>, usize) {
    let mut fallback = 0usize;
    for (i, g) in glyphs.iter().enumerate() {
        if g.value == '?' as i32 {
            fallback = i;
            break;
        }
    }
    let mut ascii = [fallback.min(u16::MAX as usize) as u16; 128];
    let mut map = HashMap::with_capacity(glyphs.len());
    for (i, g) in glyphs.iter().enumerate() {
        if (0..128).contains(&g.value) && i <= u16::MAX as usize {
            ascii[g.value as usize] = i as u16;
        } else {
            map.insert(g.value, i);
        }
    }
    (ascii, map, fallback)
}

/// CPU-prepared single-channel font atlas ready to upload onto the GPU thread
/// without blocking `BeginDrawing()` (see [`Fonts::prepare_bucket_cpu`],
/// [`Fonts::load_or_prepare_bucket_cpu`], and [`Fonts::install_prepared`]).
pub struct PreparedAtlas {
    weight: Weight,
    px: u32,
    max_dim: u32,
    packer: ShelfPacker,
    pixels_r8: Vec<u8>,
    glyphs: Vec<GlyphInfo>,
    recs: Vec<Rectangle>,
    unsupported: HashSet<i32>,
}

// SAFETY: `PreparedAtlas` stores only owned Rust vectors and value-copied
// `GlyphInfo` entries whose `image.data` pointers are always null.
unsafe impl Send for PreparedAtlas {}

impl PreparedAtlas {
    fn from_glyphs(
        weight: Weight,
        px: u32,
        mut initial_glyphs: Vec<GlyphInfo>,
        attempted: &[i32],
        start_dim: u32,
        max_dim: u32,
    ) -> Self {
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

        let mut pixels_r8 = vec![0u8; (dim as usize) * (dim as usize)];
        let mut glyphs = Vec::with_capacity(initial_glyphs.len());
        let mut recs = Vec::with_capacity(initial_glyphs.len());
        for (mut g, pos) in initial_glyphs.drain(..).zip(positions) {
            if let Some((x, y)) = pos {
                let gw = g.image.width.max(0) as u32;
                let gh = g.image.height.max(0) as u32;
                if gw > 0 && gh > 0 {
                    blit_glyph_r8(&g.image, &mut pixels_r8, dim as usize, x, y);
                }
                recs.push(Rectangle { x: x as f32, y: y as f32, width: gw as f32, height: gh as f32 });
                free_glyph_image(&mut g);
                glyphs.push(g);
            } else {
                free_glyph_image(&mut g);
            }
        }
        Self { weight, px, max_dim, packer, pixels_r8, glyphs, recs, unsupported }
    }

    pub fn weight(&self) -> Weight {
        self.weight
    }

    pub fn px(&self) -> u32 {
        self.px
    }

    /// Appends extra rasterized glyphs directly into this CPU-prepared atlas
    /// without mutating the deterministic seed cache file on disk. Doubles the
    /// atlas on CPU if needed (up to `max_dim`), preserving packed seed glyphs
    /// without re-rasterizing them.
    #[cfg(not(target_os = "emscripten"))]
    fn append_extra(&mut self, mut new_glyphs: Vec<GlyphInfo>, attempted: &[i32]) {
        let found: HashSet<i32> = new_glyphs.iter().map(|g| g.value).collect();
        for &cp in attempted {
            if !found.contains(&cp) {
                self.unsupported.insert(cp);
            }
        }
        if new_glyphs.is_empty() {
            return;
        }
        let mut overflow_at = None;
        let dim = self.packer.width as usize;
        for (idx, g) in new_glyphs.iter_mut().enumerate() {
            let gw = g.image.width.max(0) as u32;
            let gh = g.image.height.max(0) as u32;
            let Some((x, y)) = self.packer.alloc(gw, gh) else {
                overflow_at = Some(idx);
                break;
            };
            if gw > 0 && gh > 0 {
                blit_glyph_r8(&g.image, &mut self.pixels_r8, dim, x, y);
            }
            free_glyph_image(g);
            self.glyphs.push(*g);
            self.recs.push(Rectangle { x: x as f32, y: y as f32, width: gw as f32, height: gh as f32 });
        }
        if let Some(start) = overflow_at {
            if self.packer.width < self.max_dim {
                let mut next_dim = (self.packer.width * 2).min(self.max_dim);
                let old_w = self.packer.width as usize;
                let (new_packer, new_pixels, new_glyphs_out, new_recs_out) = loop {
                    let mut p = ShelfPacker::new(next_dim, next_dim, PADDING as u32);
                    let mut dst = vec![0u8; (next_dim as usize) * (next_dim as usize)];
                    let mut out_g = Vec::with_capacity(self.glyphs.len() + new_glyphs.len() - start);
                    let mut out_r = Vec::with_capacity(out_g.capacity());
                    let mut fits = true;
                    for (g, r) in self.glyphs.iter().zip(&self.recs) {
                        let gw = r.width.round().max(0.0) as u32;
                        let gh = r.height.round().max(0.0) as u32;
                        if let Some((dx, dy)) = p.alloc(gw, gh) {
                            blit_r8_rect(
                                &self.pixels_r8,
                                old_w,
                                r.x.round().max(0.0) as usize,
                                r.y.round().max(0.0) as usize,
                                gw as usize,
                                gh as usize,
                                &mut dst,
                                next_dim as usize,
                                dx as usize,
                                dy as usize,
                            );
                            out_g.push(*g);
                            out_r.push(Rectangle { x: dx as f32, y: dy as f32, width: gw as f32, height: gh as f32 });
                        } else if next_dim < self.max_dim {
                            fits = false;
                            break;
                        }
                    }
                    if fits {
                        for g in &new_glyphs[start..] {
                            let gw = g.image.width.max(0) as u32;
                            let gh = g.image.height.max(0) as u32;
                            if let Some((dx, dy)) = p.alloc(gw, gh) {
                                if gw > 0 && gh > 0 {
                                    blit_glyph_r8(&g.image, &mut dst, next_dim as usize, dx, dy);
                                }
                                let mut clean = *g;
                                clean.image = ffi::Image {
                                    data: std::ptr::null_mut(),
                                    width: 0,
                                    height: 0,
                                    mipmaps: 0,
                                    format: 0,
                                };
                                out_g.push(clean);
                                out_r.push(Rectangle {
                                    x: dx as f32,
                                    y: dy as f32,
                                    width: gw as f32,
                                    height: gh as f32,
                                });
                            } else if next_dim < self.max_dim {
                                fits = false;
                                break;
                            }
                        }
                    }
                    if fits {
                        break (p, dst, out_g, out_r);
                    }
                    next_dim = (next_dim * 2).min(self.max_dim);
                };
                self.packer = new_packer;
                self.pixels_r8 = new_pixels;
                self.glyphs = new_glyphs_out;
                self.recs = new_recs_out;
            }
            for g in &mut new_glyphs[start..] {
                free_glyph_image(g);
            }
        }
    }

    #[cfg(not(target_os = "emscripten"))]
    fn serialize(&self, cache_key: u64) -> Vec<u8> {
        let mut buf =
            Vec::with_capacity(64 + self.glyphs.len() * 32 + self.unsupported.len() * 4 + self.pixels_r8.len());
        buf.extend_from_slice(CACHE_MAGIC);
        buf.extend_from_slice(&cache_key.to_le_bytes());
        buf.push(self.weight.tag());
        buf.extend_from_slice(&[0u8; 3]);
        buf.extend_from_slice(&self.px.to_le_bytes());
        buf.extend_from_slice(&self.max_dim.to_le_bytes());
        buf.extend_from_slice(&self.packer.width.to_le_bytes());
        buf.extend_from_slice(&self.packer.height.to_le_bytes());
        buf.extend_from_slice(&self.packer.padding.to_le_bytes());
        buf.extend_from_slice(&self.packer.cursor_x.to_le_bytes());
        buf.extend_from_slice(&self.packer.cursor_y.to_le_bytes());
        buf.extend_from_slice(&self.packer.row_h.to_le_bytes());
        buf.extend_from_slice(&(self.glyphs.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(self.unsupported.len() as u32).to_le_bytes());
        for (g, r) in self.glyphs.iter().zip(&self.recs) {
            buf.extend_from_slice(&g.value.to_le_bytes());
            buf.extend_from_slice(&g.offsetX.to_le_bytes());
            buf.extend_from_slice(&g.offsetY.to_le_bytes());
            buf.extend_from_slice(&g.advanceX.to_le_bytes());
            buf.extend_from_slice(&r.x.to_le_bytes());
            buf.extend_from_slice(&r.y.to_le_bytes());
            buf.extend_from_slice(&r.width.to_le_bytes());
            buf.extend_from_slice(&r.height.to_le_bytes());
        }
        let mut unsup: Vec<i32> = self.unsupported.iter().copied().collect();
        unsup.sort_unstable();
        for cp in unsup {
            buf.extend_from_slice(&cp.to_le_bytes());
        }
        buf.extend_from_slice(&self.pixels_r8);
        let mut h = Fnv1a::new();
        h.write_bytes(&buf);
        buf.extend_from_slice(&h.finish().to_le_bytes());
        buf
    }

    #[cfg(not(target_os = "emscripten"))]
    fn deserialize(data: &[u8], expected_key: u64, expected_weight: Weight, expected_px: u32) -> Option<Self> {
        if data.len() < 64 {
            return None;
        }
        let (payload, tail) = data.split_at(data.len() - 8);
        let stored_sum = u64::from_le_bytes(tail.try_into().ok()?);
        let mut h = Fnv1a::new();
        h.write_bytes(payload);
        if h.finish() != stored_sum {
            return None;
        }
        if &payload[0..4] != CACHE_MAGIC {
            return None;
        }
        let mut off = 4usize;
        let read_u32 = |off: &mut usize| -> Option<u32> {
            let b: [u8; 4] = payload.get(*off..*off + 4)?.try_into().ok()?;
            *off += 4;
            Some(u32::from_le_bytes(b))
        };
        let read_i32 = |off: &mut usize| -> Option<i32> { read_u32(off).map(|v| v as i32) };
        let read_f32 = |off: &mut usize| -> Option<f32> { read_u32(off).map(f32::from_bits) };
        let key_bytes: [u8; 8] = payload.get(off..off + 8)?.try_into().ok()?;
        off += 8;
        if u64::from_le_bytes(key_bytes) != expected_key {
            return None;
        }
        let weight_tag = *payload.get(off)?;
        off += 4;
        if weight_tag != expected_weight.tag() {
            return None;
        }
        let px = read_u32(&mut off)?;
        let max_dim = read_u32(&mut off)?;
        if px != expected_px || !(64..=MAX_ATLAS_SIZE).contains(&max_dim) {
            return None;
        }
        let width = read_u32(&mut off)?;
        let height = read_u32(&mut off)?;
        let padding = read_u32(&mut off)?;
        let cursor_x = read_u32(&mut off)?;
        let cursor_y = read_u32(&mut off)?;
        let row_h = read_u32(&mut off)?;
        if width != height
            || !(64..=MAX_ATLAS_SIZE).contains(&width)
            || !width.is_power_of_two()
            || padding != PADDING as u32
        {
            return None;
        }
        let glyph_count = read_u32(&mut off)? as usize;
        let unsup_count = read_u32(&mut off)? as usize;
        let pixel_bytes = (width as usize).checked_mul(height as usize)?;
        let expected_len = off
            .checked_add(glyph_count.checked_mul(32)?)?
            .checked_add(unsup_count.checked_mul(4)?)?
            .checked_add(pixel_bytes)?;
        if payload.len() != expected_len {
            return None;
        }
        let empty_img = ffi::Image { data: std::ptr::null_mut(), width: 0, height: 0, mipmaps: 0, format: 0 };
        let mut glyphs = Vec::with_capacity(glyph_count);
        let mut recs = Vec::with_capacity(glyph_count);
        for _ in 0..glyph_count {
            let value = read_i32(&mut off)?;
            let offset_x = read_i32(&mut off)?;
            let offset_y = read_i32(&mut off)?;
            let advance_x = read_i32(&mut off)?;
            let rx = read_f32(&mut off)?;
            let ry = read_f32(&mut off)?;
            let rw = read_f32(&mut off)?;
            let rh = read_f32(&mut off)?;
            glyphs.push(GlyphInfo {
                value,
                offsetX: offset_x,
                offsetY: offset_y,
                advanceX: advance_x,
                image: empty_img,
            });
            recs.push(Rectangle { x: rx, y: ry, width: rw, height: rh });
        }
        let mut unsupported = HashSet::with_capacity(unsup_count);
        for _ in 0..unsup_count {
            unsupported.insert(read_i32(&mut off)?);
        }
        let pixels_r8 = payload[off..].to_vec();
        Some(Self {
            weight: expected_weight,
            px,
            max_dim,
            packer: ShelfPacker { width, height, padding, cursor_x, cursor_y, row_h },
            pixels_r8,
            glyphs,
            recs,
            unsupported,
        })
    }
}

#[cfg(not(target_os = "emscripten"))]
struct Fnv1a(u64);

#[cfg(not(target_os = "emscripten"))]
impl Fnv1a {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= b as u64;
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn finish(self) -> u64 {
        self.0
    }
}

#[cfg(not(target_os = "emscripten"))]
fn prune_cache_dir(dir: &Path, keep_name: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
    let mut total = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("r8") {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let len = meta.len();
        total = total.saturating_add(len);
        let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        files.push((path, len, mtime));
    }
    if total <= CACHE_MAX_BYTES {
        return;
    }
    files.sort_by_key(|(_, _, t)| *t);
    for (path, len, _) in files {
        if total <= CACHE_MAX_BYTES {
            break;
        }
        if path.file_name().and_then(|n| n.to_str()) == Some(keep_name) {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

/// One `(Weight, bucket_px)` shelf-packed atlas whose `GlyphInfo`, `Rectangle`,
/// O(1) lookup tables, and 1-byte alpha mirror are owned by Rust.
struct ShelfAtlas {
    px: u32,
    max_dim: u32,
    packer: ShelfPacker,
    pixels_r8: Vec<u8>,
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
    ascii_index: [u16; 128],
    glyph_index: HashMap<i32, usize>,
    fallback_index: usize,
    generation: u64,
}

impl ShelfAtlas {
    fn from_prepared(prepared: PreparedAtlas) -> Self {
        let texture = upload_gray_alpha_texture(&prepared.pixels_r8, prepared.packer.width, prepared.packer.height);
        let mut seen: HashSet<i32> = HashSet::with_capacity(prepared.glyphs.len() + prepared.unsupported.len());
        for &cp in &prepared.unsupported {
            seen.insert(cp);
        }
        for g in &prepared.glyphs {
            seen.insert(g.value);
        }
        let (ascii_index, glyph_index, fallback_index) = build_lookup_tables(&prepared.glyphs);
        Self {
            px: prepared.px,
            max_dim: prepared.max_dim,
            packer: prepared.packer,
            pixels_r8: prepared.pixels_r8,
            texture,
            seen,
            unsupported: prepared.unsupported,
            pending: Vec::new(),
            pending_set: HashSet::new(),
            glyphs: prepared.glyphs,
            recs: prepared.recs,
            ascii_index,
            glyph_index,
            fallback_index,
            generation: 1,
        }
    }

    /// Builds a fresh atlas containing `initial_glyphs`, starting at `start_dim`
    /// and doubling up to `max_dim` if needed before uploading once.
    fn build(
        weight: Weight,
        px: u32,
        initial_glyphs: Vec<GlyphInfo>,
        attempted: &[i32],
        start_dim: u32,
        max_dim: u32,
    ) -> Self {
        Self::from_prepared(PreparedAtlas::from_glyphs(weight, px, initial_glyphs, attempted, start_dim, max_dim))
    }

    #[inline]
    fn lookup_index(&self, cp: i32) -> usize {
        if (0..128).contains(&cp) {
            self.ascii_index[cp as usize] as usize
        } else {
            self.glyph_index.get(&cp).copied().unwrap_or(self.fallback_index)
        }
    }

    fn insert_lookup(&mut self, cp: i32, idx: usize) {
        if cp == '?' as i32 {
            self.fallback_index = idx;
            let (ascii, map, fallback) = build_lookup_tables(&self.glyphs);
            self.ascii_index = ascii;
            self.glyph_index = map;
            self.fallback_index = fallback;
            return;
        }
        if (0..128).contains(&cp) && idx <= u16::MAX as usize {
            self.ascii_index[cp as usize] = idx as u16;
        } else {
            self.glyph_index.insert(cp, idx);
        }
    }

    /// Appends `new_glyphs` incrementally with dirty-row batch `UpdateTextureRec`
    /// (at most 1 upload per batch instead of 1 per glyph). On overflow below
    /// `max_dim`, copies existing glyphs directly from `pixels_r8` without
    /// re-rasterizing them; at `max_dim`, recycles with `base_cps + batch`.
    fn append_incremental(
        &mut self,
        weight: Weight,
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
        let mut added = false;
        let mut overflow_at: Option<usize> = None;
        let mut dirty_min_y = u32::MAX;
        let mut dirty_max_y = 0u32;
        let dim = self.packer.width;

        for (idx, g) in new_glyphs.iter_mut().enumerate() {
            let gw = g.image.width.max(0) as u32;
            let gh = g.image.height.max(0) as u32;
            let Some((x, y)) = self.packer.alloc(gw, gh) else {
                overflow_at = Some(idx);
                break;
            };
            let rec = Rectangle { x: x as f32, y: y as f32, width: gw as f32, height: gh as f32 };
            if gw > 0 && gh > 0 {
                blit_glyph_r8(&g.image, &mut self.pixels_r8, dim as usize, x, y);
                dirty_min_y = dirty_min_y.min(y);
                dirty_max_y = dirty_max_y.max(y + gh);
            }
            free_glyph_image(g);
            self.seen.insert(g.value);
            let new_idx = self.glyphs.len();
            self.glyphs.push(*g);
            self.recs.push(rec);
            self.insert_lookup(g.value, new_idx);
            added = true;
        }

        if let Some(start) = overflow_at {
            let prev_gen = self.generation;
            let pending = std::mem::take(&mut self.pending);
            let pending_set = std::mem::take(&mut self.pending_set);
            if self.packer.width < self.max_dim {
                // Zero-rerasterize growth: blit existing glyphs from CPU shadow
                // `pixels_r8` directly into a doubled atlas, then pack remaining
                // newly-rasterized glyphs.
                let mut next_dim = (self.packer.width * 2).min(self.max_dim);
                let old_w = self.packer.width as usize;
                let (new_packer, new_pixels, new_glyphs_out, new_recs_out) = loop {
                    let mut p = ShelfPacker::new(next_dim, next_dim, PADDING as u32);
                    let mut dst = vec![0u8; (next_dim as usize) * (next_dim as usize)];
                    let mut out_g = Vec::with_capacity(self.glyphs.len() + new_glyphs.len() - start);
                    let mut out_r = Vec::with_capacity(out_g.capacity());
                    let mut fits = true;

                    for (g, r) in self.glyphs.iter().zip(&self.recs) {
                        let gw = r.width.round().max(0.0) as u32;
                        let gh = r.height.round().max(0.0) as u32;
                        if let Some((dx, dy)) = p.alloc(gw, gh) {
                            blit_r8_rect(
                                &self.pixels_r8,
                                old_w,
                                r.x.round().max(0.0) as usize,
                                r.y.round().max(0.0) as usize,
                                gw as usize,
                                gh as usize,
                                &mut dst,
                                next_dim as usize,
                                dx as usize,
                                dy as usize,
                            );
                            out_g.push(*g);
                            out_r.push(Rectangle { x: dx as f32, y: dy as f32, width: gw as f32, height: gh as f32 });
                        } else if next_dim < self.max_dim {
                            fits = false;
                            break;
                        }
                    }

                    if fits {
                        for g in &new_glyphs[start..] {
                            let gw = g.image.width.max(0) as u32;
                            let gh = g.image.height.max(0) as u32;
                            if let Some((dx, dy)) = p.alloc(gw, gh) {
                                if gw > 0 && gh > 0 {
                                    blit_glyph_r8(&g.image, &mut dst, next_dim as usize, dx, dy);
                                }
                                let mut clean = *g;
                                clean.image = ffi::Image {
                                    data: std::ptr::null_mut(),
                                    width: 0,
                                    height: 0,
                                    mipmaps: 0,
                                    format: 0,
                                };
                                out_g.push(clean);
                                out_r.push(Rectangle {
                                    x: dx as f32,
                                    y: dy as f32,
                                    width: gw as f32,
                                    height: gh as f32,
                                });
                            } else if next_dim < self.max_dim {
                                fits = false;
                                break;
                            }
                        }
                    }

                    if fits {
                        break (p, dst, out_g, out_r);
                    }
                    next_dim = (next_dim * 2).min(self.max_dim);
                };

                for g in &mut new_glyphs[start..] {
                    free_glyph_image(g);
                }
                let unsupported = std::mem::take(&mut self.unsupported);
                let mut seen: HashSet<i32> = HashSet::with_capacity(new_glyphs_out.len() + unsupported.len());
                for &cp in &unsupported {
                    seen.insert(cp);
                }
                for g in &new_glyphs_out {
                    seen.insert(g.value);
                }
                let (ascii_index, glyph_index, fallback_index) = build_lookup_tables(&new_glyphs_out);
                let texture = upload_gray_alpha_texture(&new_pixels, next_dim, next_dim);
                let grown = Self {
                    px: self.px,
                    max_dim: self.max_dim,
                    packer: new_packer,
                    pixels_r8: new_pixels,
                    texture,
                    seen,
                    unsupported,
                    pending,
                    pending_set,
                    glyphs: new_glyphs_out,
                    recs: new_recs_out,
                    ascii_index,
                    glyph_index,
                    fallback_index,
                    generation: prev_gen.wrapping_add(1),
                };
                *self = grown;
            } else {
                for g in &mut new_glyphs[start..] {
                    free_glyph_image(g);
                }
                let mut reset_cps: Vec<i32> = Vec::with_capacity(base_cps.len() + batch_cps.len());
                let mut dedup = HashSet::with_capacity(base_cps.len() + batch_cps.len());
                for &cp in base_cps.iter().chain(batch_cps.iter()) {
                    if dedup.insert(cp) {
                        reset_cps.push(cp);
                    }
                }
                let rebuilt_glyphs = rasterize_all(&reset_cps);
                let unsupported = std::mem::take(&mut self.unsupported);
                let mut recycled = Self::build(weight, self.px, rebuilt_glyphs, &reset_cps, self.max_dim, self.max_dim);
                recycled.unsupported.extend(unsupported.iter().copied());
                recycled.seen.extend(unsupported);
                recycled.pending = pending;
                recycled.pending_set = pending_set;
                recycled.generation = prev_gen.wrapping_add(1);
                *self = recycled;
            }
            return true;
        }

        // Batch-upload ONLY the dirty horizontal band in a single UpdateTextureRec call.
        if dirty_min_y < dirty_max_y && self.texture.id != 0 {
            let y0 = dirty_min_y;
            let h = dirty_max_y - dirty_min_y;
            let row_start = (y0 as usize) * (dim as usize);
            let row_end = (dirty_max_y as usize) * (dim as usize);
            let mut scratch = Vec::with_capacity((row_end - row_start) * 2);
            expand_r8_to_gray_alpha(&self.pixels_r8[row_start..row_end], &mut scratch);
            let band = Rectangle { x: 0.0, y: y0 as f32, width: dim as f32, height: h as f32 };
            unsafe { ffi::UpdateTextureRec(self.texture, band, scratch.as_ptr().cast()) };
        }
        if added {
            self.generation = self.generation.wrapping_add(1);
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

    /// O(1) per-character text width measurement matching raylib's `MeasureTextEx`
    /// with `spacing = 0.0`.
    fn measure(&self, text: &str, font_size: f32) -> f32 {
        if text.is_empty() || self.glyphs.is_empty() {
            return 0.0;
        }
        let scale_factor = font_size / self.px as f32;
        let mut line_w = 0.0f32;
        let mut max_w = 0.0f32;
        for c in text.chars() {
            if c == '\r' {
                continue;
            }
            if c == '\n' {
                if line_w > max_w {
                    max_w = line_w;
                }
                line_w = 0.0;
                continue;
            }
            let idx = self.lookup_index(if c == '\t' { ' ' as i32 } else { c as i32 });
            let g = &self.glyphs[idx];
            if g.advanceX > 0 {
                line_w += g.advanceX as f32;
            } else {
                line_w += self.recs[idx].width + g.offsetX as f32;
            }
        }
        if line_w > max_w {
            max_w = line_w;
        }
        max_w * scale_factor
    }

    /// O(1) per-character text drawing via a single `RL_QUADS` batch matching
    /// raylib's `DrawTextEx(..., spacing = 0.0)` and returning the measured width
    /// in the same pass (zero `CString`, zero `GetGlyphIndex` linear scan).
    fn draw_quads(&self, text: &str, x: f32, y: f32, font_size: f32, tint: ffi::Color) -> f32 {
        if text.is_empty() || self.glyphs.is_empty() {
            return 0.0;
        }
        let scale_factor = font_size / self.px as f32;
        let pad = PADDING as f32;
        let can_draw = self.texture.id != 0 && tint.a != 0;
        let inv_w = if self.texture.width > 0 { 1.0 / self.texture.width as f32 } else { 0.0 };
        let inv_h = if self.texture.height > 0 { 1.0 / self.texture.height as f32 } else { 0.0 };
        let line_step = font_size + 2.0;

        let mut offset_x = 0.0f32;
        let mut offset_y = 0.0f32;
        let mut measure_line = 0.0f32;
        let mut measure_max = 0.0f32;

        if can_draw {
            unsafe {
                ffi::rlSetTexture(self.texture.id);
                ffi::rlBegin(ffi::RL_QUADS as i32);
                ffi::rlNormal3f(0.0, 0.0, 1.0);
                ffi::rlColor4ub(tint.r, tint.g, tint.b, tint.a);
            }
        }

        for c in text.chars() {
            if c == '\r' {
                continue;
            }
            if c == '\n' {
                if measure_line > measure_max {
                    measure_max = measure_line;
                }
                measure_line = 0.0;
                offset_x = 0.0;
                offset_y += line_step;
                continue;
            }
            let cp = if c == '\t' { ' ' as i32 } else { c as i32 };
            let idx = self.lookup_index(cp);
            let g = &self.glyphs[idx];
            let rec = self.recs[idx];

            if can_draw && c != ' ' && c != '\t' && rec.width > 0.0 && rec.height > 0.0 {
                let x0 = x + offset_x + (g.offsetX as f32 - pad) * scale_factor;
                let y0 = y + offset_y + (g.offsetY as f32 - pad) * scale_factor;
                let x1 = x0 + (rec.width + 2.0 * pad) * scale_factor;
                let y1 = y0 + (rec.height + 2.0 * pad) * scale_factor;
                let u0 = (rec.x - pad) * inv_w;
                let v0 = (rec.y - pad) * inv_h;
                let u1 = (rec.x + rec.width + pad) * inv_w;
                let v1 = (rec.y + rec.height + pad) * inv_h;
                unsafe {
                    ffi::rlCheckRenderBatchLimit(4);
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

            if g.advanceX > 0 {
                let adv = g.advanceX as f32;
                offset_x += adv * scale_factor;
                measure_line += adv;
            } else {
                let adv = rec.width + g.offsetX as f32;
                offset_x += adv * scale_factor;
                measure_line += adv;
            }
        }

        if can_draw {
            unsafe {
                ffi::rlEnd();
                ffi::rlSetTexture(0);
            }
        }

        if measure_line > measure_max {
            measure_max = measure_line;
        }
        measure_max * scale_factor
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
    body_seed_max_bucket: u32,
    faces: HashMap<(Weight, u32), ShelfAtlas>,
    pending_unbuilt: HashMap<(Weight, u32), Vec<i32>>,
    pending_unbuilt_set: HashMap<(Weight, u32), HashSet<i32>>,
    generation: u64,
    initial_atlas_size: u32,
    max_atlas_size: u32,
    #[cfg(not(target_os = "emscripten"))]
    cache_dir: Option<PathBuf>,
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
            body_seed_max_bucket: BODY_SEED_MAX_BUCKET,
            faces: HashMap::new(),
            pending_unbuilt: HashMap::new(),
            pending_unbuilt_set: HashMap::new(),
            generation: 0,
            initial_atlas_size: INITIAL_ATLAS_SIZE,
            max_atlas_size: MAX_ATLAS_SIZE,
            #[cfg(not(target_os = "emscripten"))]
            cache_dir: None,
        };
        for s in seed {
            fonts.ensure(s);
        }
        fonts
    }

    /// Configures a directory where freshly built bucket atlases are cached as
    /// 1-byte `.r8` files for instant subsequent cold/warm startups.
    #[cfg(not(target_os = "emscripten"))]
    pub fn set_cache_dir(&mut self, dir: impl Into<PathBuf>) {
        self.cache_dir = Some(dir.into());
    }

    /// Replaces the non-icon body seed set (e.g. after switching UI language)
    /// and queues newly added characters into active body buckets.
    pub fn reset_seed<'a>(&mut self, seed: impl IntoIterator<Item = &'a str>) {
        self.body_seed.clear();
        for s in seed {
            self.ensure(s);
        }
    }

    /// Sets the maximum pixel bucket that inherits body seed glyphs on creation.
    pub fn set_body_seed_max_bucket(&mut self, px: u32) {
        let b = bucket_px(px).clamp(BODY_SEED_MAX_BUCKET, 38);
        if b > self.body_seed_max_bucket {
            self.body_seed_max_bucket = b;
            for (&(_, bucket), atlas) in self.faces.iter_mut() {
                if bucket <= self.body_seed_max_bucket {
                    for &cp in &self.body_seed {
                        if !atlas.seen.contains(&cp) && atlas.pending_set.insert(cp) {
                            atlas.pending.push(cp);
                        }
                    }
                }
            }
        } else {
            self.body_seed_max_bucket = b;
        }
    }

    /// Adjusts the body seed bucket to cover 24 lu body copy at `(scale, dpi)`
    /// (e.g. `28 px` on 640×480 R36S, `38 px` on 1024×768 R36MAX2).
    pub fn sync_body_bucket_for_scale(&mut self, scale: f32, dpi: f32) {
        let px = (24.0 * scale * dpi).ceil().max(1.0) as u32;
        self.set_body_seed_max_bucket(px);
    }

    /// Bumps whenever any font atlas is created, incrementally updated, grown
    /// or cleared. Prefer [`Fonts::bucket_generation`] for off-screen targets
    /// that only depend on specific buckets.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Monotonic generation counter for the specific `(weight, px)` bucket.
    /// Unrelated buckets (e.g. Toast or page title fonts) do not bump it.
    pub fn bucket_generation(&self, weight: Weight, px: u32) -> u64 {
        let key = self.bucket_key(weight, px);
        self.faces.get(&key).map_or(0, |a| a.generation)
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

    fn start_dim_for(&self, bucket: u32) -> u32 {
        if bucket <= self.body_seed_max_bucket {
            self.initial_atlas_size
        } else {
            self.initial_atlas_size.min(SPARSE_ATLAS_SIZE)
        }
    }

    /// Records the characters of `text` into the shared seed sets (Phosphor
    /// icons for all buckets, other characters for body buckets ≤ `body_seed_max_bucket`)
    /// and queues any missing glyphs into matching already-built buckets.
    pub fn ensure(&mut self, text: &str) -> bool {
        let mut any_new = false;
        let max_body = self.body_seed_max_bucket;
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
                    if bucket <= max_body && !atlas.seen.contains(&cp) && atlas.pending_set.insert(cp) {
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
            let max_body = self.body_seed_max_bucket;
            for c in text.chars() {
                if c.is_control() {
                    continue;
                }
                let cp = c as i32;
                let seeded = self.base_codepoints.contains(&cp)
                    || self.phosphor_seed.contains(&cp)
                    || (key.1 <= max_body && self.body_seed.contains(&cp));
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
        let include_body = bucket <= self.body_seed_max_bucket;
        let mut out = Vec::with_capacity(
            self.base_codepoints.len()
                + self.phosphor_seed.len()
                + if include_body { self.body_seed.len() } else { 0 }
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
        if include_body {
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

    #[cfg(not(target_os = "emscripten"))]
    fn cache_key_for(&self, key: (Weight, u32), cps: &[i32]) -> u64 {
        let mut h = Fnv1a::new();
        h.write_bytes(CACHE_MAGIC);
        if let Some(sys) = &self.system {
            h.write_u64(1);
            sys.face(key.0).fingerprint.hash_into(&mut h);
        } else {
            h.write_u64(if cfg!(feature = "gizlet-os") { 2 } else { 0 });
        }
        h.write_u64(key.0.tag() as u64);
        h.write_u64(key.1 as u64);
        h.write_u64(self.start_dim_for(key.1) as u64);
        h.write_u64(self.max_atlas_size as u64);
        h.write_u64(cps.len() as u64);
        for &cp in cps {
            h.write_u64(cp as u32 as u64);
        }
        h.finish()
    }

    /// Rasterizes and shelf-packs a bucket purely on the CPU (no GL calls).
    pub fn prepare_bucket_cpu(&self, weight: Weight, px: u32, extra: &[char]) -> PreparedAtlas {
        let key = self.bucket_key(weight, px);
        let extra_cps: Vec<i32> = extra.iter().filter(|c| !c.is_control()).map(|&c| c as i32).collect();
        let cps = self.initial_codepoints_for(key.1, &extra_cps);
        let initial = rasterize_glyphs(self.system.as_ref(), key.0, key.1, &cps);
        PreparedAtlas::from_glyphs(key.0, key.1, initial, &cps, self.start_dim_for(key.1), self.max_atlas_size)
    }

    /// Loads a CPU-prepared bucket from `cache_dir` when its fingerprint + seed
    /// hash match, otherwise rasterizes on CPU and atomically writes the `.r8`
    /// cache file. Any dynamic `extra` characters are packed on top in memory
    /// so the on-disk `.r8` key stays deterministic and never thrashes across
    /// different screen visit orders. Safe to run before `InitWindow()` (zero GL calls).
    #[cfg(not(target_os = "emscripten"))]
    pub fn load_or_prepare_bucket_cpu(
        &self,
        cache_dir: &Path,
        weight: Weight,
        px: u32,
        extra: &[char],
    ) -> PreparedAtlas {
        let key = self.bucket_key(weight, px);
        let extra_cps: Vec<i32> = extra.iter().filter(|c| !c.is_control()).map(|&c| c as i32).collect();
        self.load_or_prepare_with_extra(cache_dir, key, &extra_cps)
    }

    #[cfg(not(target_os = "emscripten"))]
    fn load_or_prepare_with_extra(&self, cache_dir: &Path, key: (Weight, u32), extra: &[i32]) -> PreparedAtlas {
        let seed_cps = self.initial_codepoints_for(key.1, &[]);
        let mut prepared = self.load_or_prepare_cps(cache_dir, key, &seed_cps);
        if !extra.is_empty() {
            let mut seen: HashSet<i32> = HashSet::with_capacity(prepared.glyphs.len() + prepared.unsupported.len());
            for g in &prepared.glyphs {
                seen.insert(g.value);
            }
            for &cp in &prepared.unsupported {
                seen.insert(cp);
            }
            let mut missing = Vec::new();
            for &cp in extra {
                if seen.insert(cp) {
                    missing.push(cp);
                }
            }
            if !missing.is_empty() {
                let new_glyphs = rasterize_glyphs(self.system.as_ref(), key.0, key.1, &missing);
                prepared.append_extra(new_glyphs, &missing);
            }
        }
        prepared
    }

    #[cfg(not(target_os = "emscripten"))]
    fn load_or_prepare_cps(&self, cache_dir: &Path, key: (Weight, u32), cps: &[i32]) -> PreparedAtlas {
        let cache_key = self.cache_key_for(key, cps);
        let filename = format!("{cache_key:016x}.r8");
        let path = cache_dir.join(&filename);
        if let Ok(bytes) = std::fs::read(&path) {
            if let Some(prepared) = PreparedAtlas::deserialize(&bytes, cache_key, key.0, key.1) {
                return prepared;
            }
        }
        let initial = rasterize_glyphs(self.system.as_ref(), key.0, key.1, cps);
        let prepared =
            PreparedAtlas::from_glyphs(key.0, key.1, initial, cps, self.start_dim_for(key.1), self.max_atlas_size);
        if std::fs::create_dir_all(cache_dir).is_ok() {
            let tmp = cache_dir.join(format!("{filename}.tmp.{}", std::process::id()));
            if std::fs::write(&tmp, prepared.serialize(cache_key)).is_ok() {
                if std::fs::rename(&tmp, &path).is_err() {
                    let _ = std::fs::remove_file(&tmp);
                } else {
                    prune_cache_dir(cache_dir, &filename);
                }
            }
        }
        prepared
    }

    /// Uploads a CPU-prepared bucket to GPU and installs it into `Fonts`.
    /// Must be called on the GL thread before `BeginDrawing()`.
    pub fn install_prepared(&mut self, prepared: PreparedAtlas) {
        let key = (self.effective_weight(prepared.weight), prepared.px);
        let mut atlas = ShelfAtlas::from_prepared(prepared);
        if let Some(extra) = self.pending_unbuilt.remove(&key) {
            self.pending_unbuilt_set.remove(&key);
            for cp in extra {
                if !atlas.seen.contains(&cp) && atlas.pending_set.insert(cp) {
                    atlas.pending.push(cp);
                }
            }
        }
        if let Some(old) = self.faces.get(&key) {
            atlas.generation = old.generation.wrapping_add(1);
        }
        self.faces.insert(key, atlas);
        self.generation = self.generation.wrapping_add(1);
    }

    fn build_bucket(&mut self, key: (Weight, u32), extra: &[i32]) {
        #[cfg(not(target_os = "emscripten"))]
        let atlas = if let Some(dir) = self.cache_dir.as_deref() {
            let prepared = self.load_or_prepare_with_extra(dir, key, extra);
            ShelfAtlas::from_prepared(prepared)
        } else {
            let cps = self.initial_codepoints_for(key.1, extra);
            let initial = rasterize_glyphs(self.system.as_ref(), key.0, key.1, &cps);
            ShelfAtlas::build(key.0, key.1, initial, &cps, self.start_dim_for(key.1), self.max_atlas_size)
        };
        #[cfg(target_os = "emscripten")]
        let atlas = {
            let cps = self.initial_codepoints_for(key.1, extra);
            let initial = rasterize_glyphs(self.system.as_ref(), key.0, key.1, &cps);
            ShelfAtlas::build(key.0, key.1, initial, &cps, self.start_dim_for(key.1), self.max_atlas_size)
        };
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
            if atlas.append_incremental(weight, new_glyphs, &pending, &base_recycle, |all| {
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

    fn ensure_atlas(&mut self, key: (Weight, u32)) -> &mut ShelfAtlas {
        if !self.faces.contains_key(&key) {
            let extra = self.pending_unbuilt.remove(&key).unwrap_or_default();
            self.pending_unbuilt_set.remove(&key);
            self.build_bucket(key, &extra);
        }
        self.faces.get_mut(&key).unwrap()
    }

    /// The atlas for `weight` rasterized at the snapped bucket for `px` physical pixels.
    pub fn face(&mut self, weight: Weight, px: u32) -> ffi::Font {
        let key = self.bucket_key(weight, px);
        self.ensure_atlas(key).font()
    }

    /// Measures `text` at `font_size` pixels using O(1) Rust glyph lookup
    /// (avoids raylib's O(N) `GetGlyphIndex` scan and CString allocation).
    pub fn measure_text(&mut self, weight: Weight, px: u32, text: &str, font_size: f32) -> f32 {
        let key = self.bucket_key(weight, px);
        self.ensure_atlas(key).measure(text, font_size)
    }

    /// Draws `text` at `(x, y)` in physical/window coordinates using O(1) Rust
    /// glyph lookup in a single `RL_QUADS` batch and returns its measured width.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_text_quads(
        &mut self,
        weight: Weight,
        px: u32,
        text: &str,
        x: f32,
        y: f32,
        font_size: f32,
        tint: ffi::Color,
    ) -> f32 {
        let key = self.bucket_key(weight, px);
        self.ensure_atlas(key).draw_quads(text, x, y, font_size, tint)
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
    #[cfg(not(feature = "gizlet-os"))]
    fn reads_baselines() {
        for font in [INTER_REGULAR, INTER_SEMIBOLD, SPACE_GROTESK_BOLD, DROID_FALLBACK] {
            let b = baseline(font);
            assert!(b > 0.6 && b < 0.95, "{b}");
        }
    }

    #[test]
    #[cfg(not(feature = "gizlet-os"))]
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
        assert_eq!(bucket_px(53), 72);
        assert_eq!(bucket_px(72), 72);
        assert_eq!(bucket_px(120), 72);
    }

    #[test]
    fn shelf_packer_wraps_rows_and_detects_overflow() {
        let mut p = ShelfPacker::new(64, 64, 2);
        assert_eq!(p.alloc(0, 0), Some((2, 2)));
        let a = p.alloc(20, 20).unwrap();
        let b = p.alloc(20, 24).unwrap();
        assert_eq!(a, (6, 2));
        assert_eq!(b, (30, 2));
        let c = p.alloc(20, 20).unwrap();
        assert_eq!(c, (2, 30));
        assert_eq!(p.alloc(60, 40), None);
    }

    #[test]
    #[cfg(not(feature = "gizlet-os"))]
    fn buckets_reuse_atlases_and_keep_large_buckets_free_of_body_seed() {
        let mut fonts = Fonts::new(["正文种子汉字不应进入大字号桶"]);
        let f1 = fonts.face(Weight::Regular, 22);
        let f2 = fonts.face(Weight::Regular, 28);
        assert_eq!(f1.baseSize, 28);
        assert_eq!(f2.baseSize, 28);
        assert_eq!(fonts.faces.len(), 1);
        assert!(fonts.faces[&(Weight::Regular, 28)].seen.contains(&('正' as i32)));

        fonts.ensure_for(Weight::Bold, 44, "游戏");
        assert!(fonts.has_pending());
        assert!(fonts.rebuild_if_needed());
        assert!(!fonts.has_pending());
        let big = &fonts.faces[&(Weight::Bold, 52)];
        assert!(big.seen.contains(&('游' as i32)));
        assert!(big.seen.contains(&('戏' as i32)));
        assert!(!big.seen.contains(&('正' as i32)));
        assert_eq!(big.packer.width, SPARSE_ATLAS_SIZE);
    }

    #[test]
    #[cfg(not(feature = "gizlet-os"))]
    fn scale_aware_body_bucket_seeds_38px_for_1024x768() {
        let mut fonts = Fonts::new(["掌机高清正文"]);
        fonts.sync_body_bucket_for_scale(1.28, 1.0);
        let _ = fonts.face(Weight::Regular, 31);
        assert!(fonts.faces[&(Weight::Regular, 38)].seen.contains(&('掌' as i32)));
    }

    #[test]
    #[cfg(not(feature = "gizlet-os"))]
    fn bucket_generation_isolates_unrelated_buckets() {
        let mut fonts = Fonts::new(std::iter::empty());
        let _ = fonts.face(Weight::Regular, 28);
        let _ = fonts.face(Weight::Bold, 52);
        let g28 = fonts.bucket_generation(Weight::Regular, 28);
        let g52 = fonts.bucket_generation(Weight::Bold, 52);
        fonts.ensure_for(Weight::Bold, 52, "新标题");
        assert!(fonts.rebuild_if_needed());
        assert_eq!(fonts.bucket_generation(Weight::Regular, 28), g28);
        assert!(fonts.bucket_generation(Weight::Bold, 52) > g52);
    }

    #[test]
    #[cfg(not(feature = "gizlet-os"))]
    fn incremental_updates_append_without_clearing_other_buckets_and_grow_on_overflow() {
        let mut fonts = Fonts::new(std::iter::empty());
        fonts.initial_atlas_size = 128;

        let _ = fonts.face(Weight::Regular, 20);
        let _ = fonts.face(Weight::Bold, 38);
        let initial_20_count = fonts.faces[&(Weight::Regular, 20)].glyphs.len();
        let initial_38_count = fonts.faces[&(Weight::Bold, 38)].glyphs.len();
        let initial_38_dim = fonts.faces[&(Weight::Bold, 38)].packer.width;
        let gen0 = fonts.generation();

        let small = "自助大胃王";
        assert!(fonts.ensure_for(Weight::Bold, 38, small));
        assert!(fonts.has_pending_for(Weight::Bold, 38, small));
        assert!(fonts.rebuild_if_needed());
        assert!(fonts.generation() > gen0);
        assert!(!fonts.has_pending());
        assert_eq!(fonts.faces[&(Weight::Bold, 38)].packer.width, initial_38_dim);
        assert_eq!(fonts.faces[&(Weight::Bold, 38)].glyphs.len(), initial_38_count + 5);
        assert!(fonts.measure_text(Weight::Bold, 38, small, 38.0) > 0.0);

        let overflow: String = (0x4E00u32..0x4F20u32).filter_map(char::from_u32).collect();
        let gen1 = fonts.generation();
        assert!(fonts.ensure_for(Weight::Bold, 38, &overflow));
        assert!(fonts.rebuild_if_needed());
        assert!(fonts.generation() > gen1);
        assert!(!fonts.has_pending());
        assert!(!fonts.has_pending_for(Weight::Bold, 38, &overflow));

        let big = &fonts.faces[&(Weight::Bold, 38)];
        assert!(big.packer.width > initial_38_dim, "expected growth beyond {initial_38_dim}");
        assert!(big.glyphs.iter().any(|g| g.value == '?' as i32));
        for ch in small.chars().chain(overflow.chars()) {
            assert!(big.seen.contains(&(ch as i32)));
        }
        assert_eq!(fonts.faces[&(Weight::Regular, 20)].glyphs.len(), initial_20_count);

        assert!(fonts.ensure_for(Weight::Bold, 38, "🚀"));
        fonts.rebuild_if_needed();
        assert!(!fonts.ensure_for(Weight::Bold, 38, "🚀"));
        assert!(!fonts.has_pending());
    }

    #[test]
    #[cfg(not(feature = "gizlet-os"))]
    fn max_capacity_bucket_recycles_for_new_glyphs_while_keeping_unsupported_seen() {
        let mut fonts = Fonts::new(std::iter::empty());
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
        let first_w2 = wave2.chars().next().unwrap() as i32;
        let last_w2 = wave2.chars().last().unwrap() as i32;
        assert!(big.glyphs.iter().any(|g| g.value == first_w2));
        assert!(big.glyphs.iter().any(|g| g.value == last_w2));
        assert!(!fonts.ensure_for(Weight::Bold, 38, "🚀"));
    }

    #[test]
    #[cfg(all(not(target_os = "emscripten"), not(feature = "gizlet-os")))]
    fn disk_cache_roundtrip_restores_exact_prepared_atlas() {
        let dir = std::env::temp_dir().join(format!("rayui-font-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let fonts = Fonts::new(["缓存测试字体"]);
        let p1 = fonts.load_or_prepare_bucket_cpu(&dir, Weight::Regular, 28, &[]);
        let p2 = fonts.load_or_prepare_bucket_cpu(&dir, Weight::Regular, 28, &[]);
        assert_eq!(p1.packer, p2.packer);
        assert_eq!(p1.glyphs.len(), p2.glyphs.len());
        assert_eq!(p1.pixels_r8, p2.pixels_r8);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(all(not(target_os = "emscripten"), not(feature = "gizlet-os")))]
    fn disk_cache_shares_seed_file_across_different_extra_sets() {
        let dir = std::env::temp_dir().join(format!("rayui-font-cache-extra-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let fonts = Fonts::new(["系统设置"]);
        let p1 = fonts.load_or_prepare_bucket_cpu(&dir, Weight::Bold, 38, &['自', '助']);
        let p2 = fonts.load_or_prepare_bucket_cpu(&dir, Weight::Bold, 38, &['大', '胃', '王']);
        let r8_count = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("r8"))
            .count();
        assert_eq!(r8_count, 1, "dynamic extra glyphs must not create duplicate .r8 cache files");
        assert!(p1.glyphs.iter().any(|g| g.value == '自' as i32));
        assert!(p1.glyphs.iter().any(|g| g.value == '助' as i32));
        assert!(!p1.glyphs.iter().any(|g| g.value == '王' as i32));
        assert!(p2.glyphs.iter().any(|g| g.value == '大' as i32));
        assert!(p2.glyphs.iter().any(|g| g.value == '胃' as i32));
        assert!(p2.glyphs.iter().any(|g| g.value == '王' as i32));
        assert!(!p2.glyphs.iter().any(|g| g.value == '自' as i32));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(all(not(target_os = "emscripten"), not(feature = "gizlet-os")))]
    fn cached_build_bucket_reuses_seed_and_grows_on_extra_overflow() {
        let dir = std::env::temp_dir().join(format!("rayui-font-cache-grow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let mut f1 = Fonts::new(["种子"]);
        f1.initial_atlas_size = 128;
        f1.set_cache_dir(&dir);
        f1.ensure_for(Weight::Bold, 38, "商店");
        assert!(f1.rebuild_if_needed());
        assert!(f1.faces[&(Weight::Bold, 38)].seen.contains(&('商' as i32)));
        assert!(f1.measure_text(Weight::Bold, 38, "商店", 38.0) > 0.0);

        let mut f2 = Fonts::new(["种子"]);
        f2.initial_atlas_size = 128;
        f2.set_cache_dir(&dir);
        let overflow: String = (0x4E00u32..0x4EC0u32).filter_map(char::from_u32).collect();
        f2.ensure_for(Weight::Bold, 38, &overflow);
        assert!(f2.rebuild_if_needed());

        let r8_count = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("r8"))
            .count();
        assert_eq!(r8_count, 1, "different extra sets must still share one seed .r8 file");
        let atlas = &f2.faces[&(Weight::Bold, 38)];
        assert!(atlas.packer.width > 128, "expected CPU atlas growth on extra overflow");
        for ch in overflow.chars() {
            assert!(atlas.seen.contains(&(ch as i32)));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(all(not(target_os = "emscripten"), not(feature = "gizlet-os")))]
    fn runtime_fonts_require_a_valid_pair() {
        let dir = std::env::temp_dir().join(format!("rayui-font-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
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
        assert!((valid.face(Weight::Regular).midline - 0.4907).abs() < 1e-3);
        assert!((valid.face(Weight::Bold).midline - 0.4773).abs() < 1e-3);
        assert!((valid.face(Weight::Regular).phosphor_middle - 0.4395).abs() < 1e-3);
        assert!(std::ptr::eq(valid.face(Weight::Bold), valid.face(Weight::Display)));
    }
}
