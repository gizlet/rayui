//! Pictures: PNGs from files or from the program, decoded off the main
//! thread, cropped or letterboxed and scaled to the pixels they cover on
//! screen, with their rounded corners baked into the alpha, and then drawn
//! 1:1. On software-rendered handhelds a 1:1 texture is the cheapest thing to
//! draw, and a scissor clips only rectangles.
//!
//! An image is asked for when it is drawn. A missing one is queued and a
//! placeholder drawn; queued work whose image left the screen is dropped, so
//! fast scrolling decodes nothing it does not show. The web build has no
//! threads and does one image per frame on the main thread.

use crate::geom::Rect;
use raylib_sys::{self as ffi, Rectangle, Texture2D};
#[cfg(target_os = "emscripten")]
use std::collections::VecDeque;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

/// Where an image comes from.
#[derive(Clone, Debug)]
pub enum ImageSource {
    /// A PNG file on disk.
    File(PathBuf),
    /// A PNG built into the program, such as `include_bytes!`; `name` is only
    /// a cache key.
    Bytes { name: &'static str, data: &'static [u8] },
}

impl ImageSource {
    pub const fn bytes(name: &'static str, data: &'static [u8]) -> ImageSource {
        ImageSource::Bytes { name, data }
    }

    fn label(&self) -> String {
        match self {
            ImageSource::File(p) => p.display().to_string(),
            ImageSource::Bytes { name, .. } => (*name).to_string(),
        }
    }
}

// Built-in images compare by name and address, not by their bytes, so a
// lookup each frame costs nothing.
impl PartialEq for ImageSource {
    fn eq(&self, o: &Self) -> bool {
        match (self, o) {
            (ImageSource::File(a), ImageSource::File(b)) => a == b,
            (ImageSource::Bytes { name: a, data: x }, ImageSource::Bytes { name: b, data: y }) => {
                a == b && std::ptr::eq(x.as_ptr(), y.as_ptr()) && x.len() == y.len()
            }
            _ => false,
        }
    }
}

impl Eq for ImageSource {}

impl Hash for ImageSource {
    fn hash<H: Hasher>(&self, h: &mut H) {
        match self {
            ImageSource::File(p) => {
                0u8.hash(h);
                p.hash(h);
            }
            ImageSource::Bytes { name, data } => {
                1u8.hash(h);
                name.hash(h);
                data.len().hash(h);
            }
        }
    }
}

impl From<&str> for ImageSource {
    fn from(s: &str) -> Self {
        ImageSource::File(PathBuf::from(s))
    }
}

impl From<&Path> for ImageSource {
    fn from(p: &Path) -> Self {
        ImageSource::File(p.to_path_buf())
    }
}

impl From<PathBuf> for ImageSource {
    fn from(p: PathBuf) -> Self {
        ImageSource::File(p)
    }
}

/// How an image fills a box of another shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Fit {
    /// Fills the box; what sticks out is cropped.
    #[default]
    Cover,
    /// Shows all of it; the rest of the box shows the placeholder color.
    Contain,
    /// Stretched to the box.
    Fill,
}

/// For a `sw`×`sh` image in a `dw`×`dh` box: the part of the image used and
/// where in the box it goes.
pub fn fit_rects(sw: f32, sh: f32, dw: f32, dh: f32, fit: Fit) -> (Rect, Rect) {
    let full_src = Rect::new(0.0, 0.0, sw, sh);
    let full_dst = Rect::new(0.0, 0.0, dw, dh);
    if sw <= 0.0 || sh <= 0.0 || dw <= 0.0 || dh <= 0.0 {
        return (full_src, full_dst);
    }
    match fit {
        Fit::Fill => (full_src, full_dst),
        Fit::Cover => {
            let k = (dw / sw).max(dh / sh);
            let (w, h) = (dw / k, dh / k);
            (Rect::new((sw - w) / 2.0, (sh - h) / 2.0, w, h), full_dst)
        }
        Fit::Contain => {
            let k = (dw / sw).min(dh / sh);
            let (w, h) = (sw * k, sh * k);
            (full_src, Rect::new((dw - w) / 2.0, (dh - h) / 2.0, w, h))
        }
    }
}

/// Which corners are rounded.
pub const ALL_CORNERS: u8 = 0b1111;
pub const TOP_CORNERS: u8 = 0b0011;

/// One prepared texture: an image at a pixel size, radius, corners and fit.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub src: ImageSource,
    pub w: u32,
    pub h: u32,
    pub radius: u32,
    pub corners: u8,
    pub fit: Fit,
}

impl Key {
    /// The key for a box of `w`×`h` logical units drawn at `px` pixels per unit.
    pub fn new(src: &ImageSource, w: f32, h: f32, px: f32, radius: f32, corners: u8, fit: Fit) -> Key {
        Key {
            src: src.clone(),
            w: (w * px).round().max(1.0) as u32,
            h: (h * px).round().max(1.0) as u32,
            radius: (radius * px).round().max(0.0) as u32,
            corners,
            fit,
        }
    }
}

/// RGBA pixels for a key, or why there are none.
type Rendered = (Key, Result<Vec<u8>, String>);

/// Decodes, fits, scales and rounds one image into `key.w`×`key.h` RGBA.
fn render(key: &Key) -> Result<Vec<u8>, String> {
    let bytes: std::borrow::Cow<[u8]> = match &key.src {
        ImageSource::File(p) => std::fs::read(p).map_err(|e| e.to_string())?.into(),
        ImageSource::Bytes { data, .. } => (*data).into(),
    };
    let (w, h) = (key.w as usize, key.h as usize);
    let mut out = vec![0u8; w * h * 4];
    unsafe {
        let mut img = ffi::LoadImageFromMemory(c".png".as_ptr(), bytes.as_ptr(), bytes.len() as i32);
        if img.data.is_null() || img.width <= 0 || img.height <= 0 {
            return Err("not a PNG raylib can read".into());
        }
        ffi::ImageFormat(&mut img, ffi::PixelFormat::PIXELFORMAT_UNCOMPRESSED_R8G8B8A8 as i32);
        let (src, dst) = fit_rects(img.width as f32, img.height as f32, w as f32, h as f32, key.fit);
        let crop = Rectangle { x: src.x.round(), y: src.y.round(), width: src.w.round(), height: src.h.round() };
        if crop.width >= 1.0 && crop.height >= 1.0 && (crop.width as i32, crop.height as i32) != (img.width, img.height)
        {
            ffi::ImageCrop(&mut img, crop);
        }
        let (dx, dy) = (dst.x.round() as usize, dst.y.round() as usize);
        let (dw, dh) = ((dst.w.round() as usize).clamp(1, w - dx), (dst.h.round() as usize).clamp(1, h - dy));
        ffi::ImageResize(&mut img, dw as i32, dh as i32);
        let px = std::slice::from_raw_parts(img.data as *const u8, dw * dh * 4);
        for row in 0..dh {
            let to = ((dy + row) * w + dx) * 4;
            out[to..to + dw * 4].copy_from_slice(&px[row * dw * 4..(row + 1) * dw * 4]);
        }
        ffi::UnloadImage(img);
    }
    round_corners(&mut out, w, h, key.radius as f32, key.corners);
    Ok(out)
}

/// Clears the alpha outside rounded corners, smoothly along the curve.
fn round_corners(px: &mut [u8], w: usize, h: usize, r: f32, corners: u8) {
    if r <= 0.0 {
        return;
    }
    let r = r.min(w as f32 / 2.0).min(h as f32 / 2.0);
    let ri = r.ceil() as usize;
    // Top left, top right, bottom right, bottom left.
    let centers = [(r, r), (w as f32 - r, r), (w as f32 - r, h as f32 - r), (r, h as f32 - r)];
    for (k, &(cx, cy)) in centers.iter().enumerate() {
        if corners & (1 << k) == 0 {
            continue;
        }
        let xs = if k == 0 || k == 3 { 0..ri.min(w) } else { w.saturating_sub(ri)..w };
        let ys = if k < 2 { 0..ri.min(h) } else { h.saturating_sub(ri)..h };
        for y in ys {
            for x in xs.clone() {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let outside = match k {
                    0 => fx < cx && fy < cy,
                    1 => fx > cx && fy < cy,
                    2 => fx > cx && fy > cy,
                    _ => fx < cx && fy > cy,
                };
                if outside {
                    let d = (fx - cx).hypot(fy - cy);
                    let cover = (r - d + 0.5).clamp(0.0, 1.0);
                    let a = &mut px[(y * w + x) * 4 + 3];
                    *a = (*a as f32 * cover).round() as u8;
                }
            }
        }
    }
}

/// Seconds a texture may go undrawn before it is let go.
const KEEP_SECONDS: f64 = 10.0;

/// The textures, the work queued for them and what failed.
pub struct Images {
    ready: HashMap<Key, (Texture2D, f64)>,
    pending: HashSet<Key>,
    failed: HashSet<Key>,
    warned: HashSet<ImageSource>,
    /// Keys asked for in the frame being drawn.
    asked: HashSet<Key>,
    now: f64,
    #[cfg(not(target_os = "emscripten"))]
    worker: Option<Worker>,
    #[cfg(target_os = "emscripten")]
    queue: VecDeque<Key>,
}

#[cfg(not(target_os = "emscripten"))]
struct Worker {
    jobs: std::sync::mpsc::Sender<Key>,
    done: std::sync::mpsc::Receiver<Rendered>,
    /// Keys on screen in the last drawn frame; queued work for others is dropped.
    wanted: std::sync::Arc<std::sync::Mutex<HashSet<Key>>>,
}

impl Default for Images {
    fn default() -> Self {
        Images {
            ready: HashMap::new(),
            pending: HashSet::new(),
            failed: HashSet::new(),
            warned: HashSet::new(),
            asked: HashSet::new(),
            now: 0.0,
            #[cfg(not(target_os = "emscripten"))]
            worker: None,
            #[cfg(target_os = "emscripten")]
            queue: VecDeque::new(),
        }
    }
}

impl Images {
    /// The texture for `key` when it is ready; otherwise queues it.
    pub fn get(&mut self, key: &Key) -> Option<Texture2D> {
        self.asked.insert(key.clone());
        if let Some((tex, at)) = self.ready.get_mut(key) {
            *at = self.now;
            return Some(*tex);
        }
        if !self.pending.contains(key) && !self.failed.contains(key) {
            self.pending.insert(key.clone());
            self.queue(key.clone());
        }
        None
    }

    #[cfg(not(target_os = "emscripten"))]
    fn queue(&mut self, key: Key) {
        let w = self.worker.get_or_insert_with(|| {
            let (jobs, rx) = std::sync::mpsc::channel::<Key>();
            let (tx, done) = std::sync::mpsc::channel::<Rendered>();
            let wanted = std::sync::Arc::new(std::sync::Mutex::new(HashSet::new()));
            let still = wanted.clone();
            std::thread::Builder::new()
                .name("rayui-images".into())
                .spawn(move || {
                    for key in rx {
                        let on_screen = still.lock().map(|s: std::sync::MutexGuard<HashSet<Key>>| s.contains(&key));
                        let result = if on_screen.unwrap_or(true) { render(&key) } else { Err(String::new()) };
                        if tx.send((key, result)).is_err() {
                            break;
                        }
                    }
                })
                .ok();
            Worker { jobs, done, wanted }
        });
        if let Ok(mut s) = w.wanted.lock() {
            s.insert(key.clone());
        }
        let _ = w.jobs.send(key);
    }

    #[cfg(target_os = "emscripten")]
    fn queue(&mut self, key: Key) {
        self.queue.push_back(key);
    }

    /// Call each frame before drawing: uploads finished images and lets go of
    /// textures not drawn for a while. True when an image became ready, so
    /// the screen needs drawing.
    pub fn poll(&mut self, now: f64) -> bool {
        self.now = now;
        let mut done: Vec<Rendered> = Vec::new();
        #[cfg(not(target_os = "emscripten"))]
        if let Some(w) = &self.worker {
            done.extend(w.done.try_iter());
        }
        #[cfg(target_os = "emscripten")]
        while let Some(key) = self.queue.pop_front() {
            if self.asked.contains(&key) || self.pending.contains(&key) {
                let r = render(&key);
                done.push((key, r));
                break;
            }
        }
        let mut uploaded = false;
        for (key, result) in done {
            self.pending.remove(&key);
            match result {
                Ok(px) => {
                    let img = ffi::Image {
                        data: px.as_ptr() as *mut std::ffi::c_void,
                        width: key.w as i32,
                        height: key.h as i32,
                        mipmaps: 1,
                        format: ffi::PixelFormat::PIXELFORMAT_UNCOMPRESSED_R8G8B8A8 as i32,
                    };
                    let tex = unsafe { ffi::LoadTextureFromImage(img) };
                    if tex.id != 0 {
                        unsafe {
                            ffi::SetTextureFilter(tex, ffi::TextureFilter::TEXTURE_FILTER_BILINEAR as i32);
                            ffi::SetTextureWrap(tex, ffi::TextureWrap::TEXTURE_WRAP_CLAMP as i32);
                        }
                        self.ready.insert(key, (tex, now));
                        uploaded = true;
                    }
                }
                // Dropped because it left the screen: asked for again when it returns.
                Err(e) if e.is_empty() => {}
                Err(e) => {
                    if self.warned.insert(key.src.clone()) {
                        eprintln!("rayui: image {} could not be loaded: {e}", key.src.label());
                    }
                    self.failed.insert(key);
                }
            }
        }
        let stale: Vec<Key> =
            self.ready.iter().filter(|(_, (_, at))| now - at > KEEP_SECONDS).map(|(k, _)| k.clone()).collect();
        for k in stale {
            if let Some((tex, _)) = self.ready.remove(&k) {
                unsafe { ffi::UnloadTexture(tex) };
            }
        }
        uploaded
    }

    /// Call after drawing a frame: what it asked for is what is on screen.
    pub fn end_frame(&mut self) {
        let asked = std::mem::take(&mut self.asked);
        #[cfg(not(target_os = "emscripten"))]
        if let Some(w) = &self.worker {
            if let Ok(mut s) = w.wanted.lock() {
                *s = asked.iter().filter(|k| self.pending.contains(*k)).cloned().collect();
            }
        }
        #[cfg(target_os = "emscripten")]
        {
            let keep = asked;
            self.queue.retain(|k| keep.contains(k));
            self.pending.retain(|k| keep.contains(k));
        }
    }

    /// Lets go of every texture; call before the window closes.
    pub fn clear(&mut self) {
        for (_, (tex, _)) in self.ready.drain() {
            unsafe { ffi::UnloadTexture(tex) };
        }
    }

    /// Whether work is queued, so the caller keeps polling.
    pub fn busy(&self) -> bool {
        !self.pending.is_empty()
    }
}

impl Drop for Images {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_crop_letterbox_and_stretch() {
        let (s, d) = fit_rects(100.0, 100.0, 160.0, 90.0, Fit::Cover);
        assert_eq!((s, d), (Rect::new(0.0, 21.875, 100.0, 56.25), Rect::new(0.0, 0.0, 160.0, 90.0)));
        let (s, d) = fit_rects(100.0, 100.0, 160.0, 90.0, Fit::Contain);
        assert_eq!((s, d), (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(35.0, 0.0, 90.0, 90.0)));
        let (s, d) = fit_rects(256.0, 144.0, 80.0, 90.0, Fit::Fill);
        assert_eq!((s, d), (Rect::new(0.0, 0.0, 256.0, 144.0), Rect::new(0.0, 0.0, 80.0, 90.0)));
    }

    #[test]
    fn keys_follow_the_pixels_drawn() {
        let src = ImageSource::bytes("a", b"x");
        let at_1 = Key::new(&src, 240.0, 135.0, 2.0 / 3.0, 14.0, ALL_CORNERS, Fit::Cover);
        let zoomed = Key::new(&src, 240.0, 135.0, 0.8, 14.0, ALL_CORNERS, Fit::Cover);
        assert_eq!((at_1.w, at_1.h, at_1.radius), (160, 90, 9));
        assert_ne!(at_1, zoomed);
        assert_eq!(at_1, Key::new(&src.clone(), 240.0, 135.0, 2.0 / 3.0, 14.0, ALL_CORNERS, Fit::Cover));
    }

    #[test]
    fn corners_are_cleared_only_where_asked() {
        let (w, h) = (10, 10);
        let mut px = vec![255u8; w * h * 4];
        round_corners(&mut px, w, h, 4.0, TOP_CORNERS);
        assert_eq!(px[3], 0, "top left is cleared");
        assert_eq!(px[(w - 1) * 4 + 3], 0, "top right is cleared");
        assert_eq!(px[((h - 1) * w) * 4 + 3], 255, "bottom left stays");
        assert_eq!(px[(5 * w + 5) * 4 + 3], 255, "the middle stays");
    }
}
