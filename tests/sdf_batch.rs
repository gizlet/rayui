//! GPU verification that custom multi-buffer render batches created via
//! [`rayui::paint::load_render_batch`] bind `vertexNormal` (location 2) on
//! every VAO so `UiShader`'s analytical SDF branches render cleanly across
//! every buffer slot in the ring.
//!
//! Runs on the main thread (required by macOS Cocoa/GLFW). Opt-in via
//! `RAYUI_GPU_TEST=1 cargo test --locked --test sdf_batch` so headless CI
//! without a display passes cleanly.

use rayui::ffi::{self, Color};
use rayui::paint::{load_render_batch, Painter};
use rayui::platform::fonts::Fonts;
use rayui::theme::Theme;

fn render_and_count(painter: &mut Painter, target_slot: usize) -> (usize, usize, usize, usize, usize, usize, usize) {
    let blue = Color { r: 30, g: 140, b: 255, a: 255 };
    let green = Color { r: 40, g: 210, b: 100, a: 255 };
    let red = Color { r: 240, g: 50, b: 50, a: 255 };
    let yellow = Color { r: 250, g: 210, b: 40, a: 255 };
    let cyan = Color { r: 40, g: 220, b: 230, a: 255 };
    let orange = Color { r: 250, g: 130, b: 30, a: 255 };
    let magenta = Color { r: 220, g: 60, b: 220, a: 255 };

    let tex = painter.paint_target((1, target_slot), 320, 240, (0.0, 0.0), 1.0, |p| {
        // Rounded rect (MODE_ROUND_BOX)
        p.rect(10.0, 10.0, 80.0, 50.0, 16.0, blue);
        // Outline / focus ring (MODE_OUTLINE_BASE + stroke)
        p.outline(110.0, 10.0, 80.0, 50.0, 14.0, 4.0, green);
        // Circle (MODE_ROUND_BOX)
        p.circle(240.0, 35.0, 22.0, red);
        // Partial arc (MODE_ARC)
        p.ring(60.0, 140.0, 18.0, 28.0, -90.0, 90.0, yellow);
        // Triangle (MODE_TRIANGLE)
        p.triangle((230.0, 110.0), (290.0, 110.0), (260.0, 160.0), cyan);
        // Oriented line (MODE_ROUND_BOX)
        p.line(20.0, 200.0, 120.0, 220.0, 6.0, orange);
        // Sharp passthrough rect (radius = 0 -> ShapeAtlas passthrough)
        p.rect(140.0, 110.0, 60.0, 40.0, 0.0, magenta);
    });
    let mut img = unsafe { ffi::LoadImageFromTexture(tex) };
    unsafe {
        ffi::ImageFormat(&mut img, ffi::PixelFormat::PIXELFORMAT_UNCOMPRESSED_R8G8B8A8 as i32);
        ffi::ImageFlipVertical(&mut img);
    }
    let len = (img.width * img.height * 4) as usize;
    let bytes = unsafe { std::slice::from_raw_parts(img.data as *const u8, len) };
    let count_in = |x0: i32, y0: i32, x1: i32, y1: i32, pred: fn(u8, u8, u8, u8) -> bool| -> usize {
        let mut n = 0usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y * img.width + x) * 4) as usize;
                if pred(bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]) {
                    n += 1;
                }
            }
        }
        n
    };
    let blue_n = count_in(10, 10, 90, 60, |r, _g, b, a| a > 200 && b > 200 && r < 80);
    let green_n = count_in(110, 10, 190, 60, |r, g, b, a| a > 200 && g > 160 && r < 80 && b < 140);
    let red_n = count_in(215, 10, 265, 60, |r, g, b, a| a > 200 && r > 200 && g < 90 && b < 90);
    let yellow_n = count_in(55, 110, 95, 175, |r, g, b, a| a > 200 && r > 200 && g > 160 && b < 90);
    let cyan_n = count_in(230, 110, 290, 160, |r, g, b, a| a > 200 && r < 80 && g > 180 && b > 180);
    let orange_n = count_in(15, 190, 130, 230, |r, g, b, a| a > 200 && r > 200 && g > 100 && b < 80);
    let magenta_n = count_in(140, 110, 200, 150, |r, g, b, a| a > 200 && r > 180 && g < 100 && b > 180);
    unsafe { ffi::UnloadImage(img) };
    (blue_n, green_n, red_n, yellow_n, cyan_n, orange_n, magenta_n)
}

fn main() {
    if std::env::var("RAYUI_GPU_TEST").as_deref() != Ok("1") {
        return;
    }
    unsafe {
        ffi::SetTraceLogLevel(ffi::TraceLogLevel::LOG_WARNING as i32);
        ffi::SetConfigFlags(ffi::ConfigFlags::FLAG_WINDOW_HIDDEN as u32);
        ffi::InitWindow(320, 240, c"rayui-sdf-batch-test".as_ptr());
        assert!(ffi::IsWindowReady(), "hidden GL window failed to initialize");
    }

    let mut fixed_batch = Box::new(unsafe { load_render_batch(4, 256) });
    unsafe { ffi::rlSetRenderBatchActive(fixed_batch.as_mut()) };
    let mut painter = Painter::new(Fonts::new(std::iter::empty()), Theme::default());

    // Exercise all 4 VAO ring slots in the custom batch (each paint_target flushes).
    for slot in 0..4 {
        let counts = render_and_count(&mut painter, slot);
        assert!(counts.0 > 3000, "slot {slot}: rounded rect missing: {counts:?}");
        assert!(counts.1 > 700, "slot {slot}: outline missing: {counts:?}");
        assert!(counts.2 > 1200, "slot {slot}: circle missing: {counts:?}");
        assert!(counts.3 > 500, "slot {slot}: arc missing: {counts:?}");
        assert!(counts.4 > 1000, "slot {slot}: triangle missing: {counts:?}");
        assert!(counts.5 > 400, "slot {slot}: line missing: {counts:?}");
        assert!(counts.6 > 2000, "slot {slot}: sharp passthrough rect missing: {counts:?}");
    }

    drop(painter);
    unsafe {
        ffi::rlSetRenderBatchActive(std::ptr::null_mut());
        ffi::rlUnloadRenderBatch(*fixed_batch);
        ffi::CloseWindow();
    }
}
