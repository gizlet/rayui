//! Running an app: the window, the frame loop, and what an app provides.
//!
//! An app is its state plus [`App::view`], which turns the state into an
//! element tree each frame, and [`App::update`], which applies the messages
//! the elements send. [`run`] drives it on every platform: a loop on
//! desktops and Gizlet OS, the browser's animation frames on the web.
//!
//! A still screen is not redrawn: once input stops and animations settle,
//! frames only poll the controls (and redraw once a second for the clock),
//! which matters on the software-rendered handhelds.

use crate::element::Element;
use crate::geom::Rect;
use crate::layout::{layout, LayoutCx};
use crate::paint::Painter;
use crate::platform::fonts::Fonts;
use crate::platform::input::{Action, Controls, Input};
use crate::platform::sound::{Player, Sfx};
use crate::platform::status::Status;
use crate::runtime::{apply_density, Runtime};
use crate::shell::Strings;
use crate::theme::Theme;
use raylib_sys::{self as ffi, ConfigFlags as F};

/// Without a window system: raylib's DRM platform on the whole panel.
pub const KMS: bool = cfg!(feature = "gizlet-os");
const FPS: i32 = 60;
/// The focus pulses this long after the last input, then fades out.
const PULSE_FOR: f64 = 3.0;
const PULSE_FADE: f32 = 1.0;
/// A still screen is redrawn this often, for the clock.
const STILL_REDRAW: f64 = 1.0;
const STATUS_EVERY: f64 = 5.0;

pub trait App: 'static {
    type Msg: Clone + 'static;

    /// The interface for the current state.
    fn view(&self) -> Element<Self::Msg>;

    /// Applies a message an element sent.
    fn update(&mut self, msg: Self::Msg, cx: &mut Cx);

    /// Colors, type, density and motion; read every frame, so a change applies at once.
    fn theme(&self) -> Theme {
        Theme::default()
    }

    /// How much larger than the default layout everything is drawn, such as
    /// 1.2 for a larger interface; read every frame. The screen then holds
    /// fewer logical units, so layouts that adapt to [`viewport`] show less.
    fn zoom(&self) -> f32 {
        1.0
    }

    fn title(&self) -> String {
        "rayui".into()
    }

    /// Called every frame before `view`, for timers and background work.
    /// Return true when the state changed and the screen should be redrawn.
    fn tick(&mut self, _cx: &mut Cx) -> bool {
        false
    }

    /// Whether interface sounds play.
    fn sounds(&self) -> bool {
        true
    }

    /// Text to rasterize before the first frame, such as every string in the
    /// current language, so the first frames need no atlas rebuild.
    fn seed_text(&self) -> Vec<String> {
        Vec::new()
    }
}

thread_local! {
    static VIEWPORT: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((1280.0, 720.0)) };
}

/// The screen's size in logical units, for views that adapt to it: the short
/// side is 720 and the long side at least 960.
pub fn viewport() -> (f32, f32) {
    VIEWPORT.with(|v| v.get())
}

/// Sets what [`viewport`] returns, before each frame's view.
pub(crate) fn set_viewport(w: f32, h: f32) {
    VIEWPORT.with(|v| v.set((w, h)));
}

/// What `update` and `tick` can ask of the runtime.
pub struct Cx {
    /// Seconds since start.
    pub now: f64,
    pub strings: Strings,
    quit: bool,
    sounds: Vec<Sfx>,
}

impl Cx {
    /// Leaves the app after this frame.
    pub fn quit(&mut self) {
        self.quit = true;
    }

    pub fn play(&mut self, sfx: Sfx) {
        self.sounds.push(sfx);
    }
}

/// Window options, read from the environment by [`run`].
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// `RAYUI_WINDOW` or `GIZLET_WINDOW`: `WIDTHxHEIGHT`, 1280x720 by default.
    pub size: (i32, i32),
    /// `GIZLET_FULLSCREEN=1`.
    pub fullscreen: bool,
    /// `RAYUI_SCRIPT`: scripted input, see [`Script`].
    pub script: Option<String>,
}

impl Options {
    pub fn from_env() -> Options {
        let size = ["RAYUI_WINDOW", "GIZLET_WINDOW"]
            .iter()
            .find_map(|k| std::env::var(k).ok())
            .and_then(|v| {
                let (w, h) = v.split_once('x')?;
                Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
            })
            .unwrap_or((1280, 720));
        Options {
            size,
            fullscreen: std::env::var("GIZLET_FULLSCREEN").is_ok_and(|v| v == "1"),
            script: std::env::var("RAYUI_SCRIPT").ok(),
        }
    }
}

/// Scripted input for screenshots and tests: comma-separated steps, one a
/// frame after the first frames settle. A step is an action (`up`, `down`,
/// `left`, `right`, `a`, `b`, `x`, `y`, `l`, `r`, `start`), `wait:N` frames,
/// `shot:PATH` to save the screen as PNG, or `quit`.
pub struct Script {
    steps: Vec<String>,
    at: usize,
    wait: u32,
}

pub(crate) enum Step {
    Shot(String),
    Quit,
}

impl Script {
    pub fn parse(s: &str) -> Script {
        Script {
            steps: s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
            at: 0,
            wait: 30,
        }
    }

    pub fn running(&self) -> bool {
        self.at < self.steps.len()
    }

    pub(crate) fn step(&mut self, input: &mut Input) -> Option<Step> {
        if self.wait > 0 {
            self.wait -= 1;
            return None;
        }
        let step = self.steps.get(self.at)?.clone();
        self.at += 1;
        // Give each action's effects a few frames to settle.
        self.wait = 12;
        let action = match step.to_ascii_lowercase().as_str() {
            "up" => Action::Move(crate::geom::Dir::Up),
            "down" => Action::Move(crate::geom::Dir::Down),
            "left" => Action::Move(crate::geom::Dir::Left),
            "right" => Action::Move(crate::geom::Dir::Right),
            "a" => Action::Activate,
            "b" => Action::Back,
            "x" => Action::Secondary,
            "y" => Action::Tertiary,
            "l" => Action::Page(-1),
            "r" => Action::Page(1),
            "l2" => Action::Trigger(-1),
            "r2" => Action::Trigger(1),
            "start" => Action::Menu,
            "select" => Action::Select,
            "quit" => return Some(Step::Quit),
            s => {
                if let Some(path) = step.strip_prefix("shot:") {
                    return Some(Step::Shot(path.to_string()));
                }
                if let Some(text) = step.strip_prefix("type:") {
                    for ch in text.chars() {
                        input.text.push(crate::platform::input::TextInput::Char(ch));
                    }
                    return None;
                }
                if let Some(n) = s.strip_prefix("wait:").and_then(|n| n.parse().ok()) {
                    self.wait = n;
                }
                return None;
            }
        };
        input.actions.push(action);
        None
    }
}

#[cfg(not(target_os = "emscripten"))]
#[derive(Default)]
struct Profile {
    since: Option<std::time::Instant>,
    drawn: u32,
    idle: u32,
    ctrl_sum: f64,
    ctrl_max: f64,
    lay_sum: f64,
    lay_max: f64,
    draw_sum: f64,
    draw_max: f64,
    work_sum: f64,
    work_max: f64,
    frame_sum: f64,
    frame_max: f64,
}

#[cfg(not(target_os = "emscripten"))]
impl Profile {
    fn record(&mut self, drew: bool, t: FrameTiming, frame: f64) {
        let since = *self.since.get_or_insert_with(std::time::Instant::now);
        if drew {
            self.drawn += 1;
            self.ctrl_sum += t.ctrl;
            self.ctrl_max = self.ctrl_max.max(t.ctrl);
            self.lay_sum += t.lay;
            self.lay_max = self.lay_max.max(t.lay);
            self.draw_sum += t.draw;
            self.draw_max = self.draw_max.max(t.draw);
            self.work_sum += t.work;
            self.work_max = self.work_max.max(t.work);
            self.frame_sum += frame;
            self.frame_max = self.frame_max.max(frame);
        } else {
            self.idle += 1;
        }
        if since.elapsed().as_secs_f64() >= 3.0 {
            self.flush(1);
        }
    }

    fn flush(&mut self, min_drawn: u32) {
        if self.drawn < min_drawn && self.idle == 0 {
            return;
        }
        let n = self.drawn.max(1) as f64;
        let frame_avg = self.frame_sum / n * 1000.0;
        let fps = if self.drawn > 0 && frame_avg > 0.0 { 1000.0 / frame_avg } else { 0.0 };
        eprintln!(
            "profile: {} drawn, {} idle; work {:.2} ms avg ({:.2} worst) [ctrl {:.2}/{:.2}, lay {:.2}/{:.2}, draw {:.2}/{:.2}]; frame {:.2} ms avg ({:.2} worst, {:.1} fps)",
            self.drawn,
            self.idle,
            self.work_sum / n * 1000.0,
            self.work_max * 1000.0,
            self.ctrl_sum / n * 1000.0,
            self.ctrl_max * 1000.0,
            self.lay_sum / n * 1000.0,
            self.lay_max * 1000.0,
            self.draw_sum / n * 1000.0,
            self.draw_max * 1000.0,
            frame_avg,
            self.frame_max * 1000.0,
            fps,
        );
        *self = Profile { since: Some(std::time::Instant::now()), ..Profile::default() };
    }
}

#[cfg(not(target_os = "emscripten"))]
#[derive(Clone, Copy, Default)]
struct FrameTiming {
    ctrl: f64,
    lay: f64,
    draw: f64,
    work: f64,
}

struct Runner<A: App> {
    app: A,
    rt: Runtime,
    painter: Painter,
    controls: Controls,
    player: Player,
    script: Option<Script>,
    strings: Strings,
    status: Status,
    status_at: f64,
    last: f64,
    drawn_at: Option<f64>,
    active_at: f64,
    last_moving: bool,
    quit: bool,
    #[cfg(not(target_os = "emscripten"))]
    timing: FrameTiming,
}

#[cfg(all(target_os = "macos", not(feature = "gizlet-os")))]
mod macos_bg {
    use std::ffi::{c_char, c_void};

    // NSActivityUserInitiatedAllowingIdleSystemSleep | NSActivityLatencyCritical
    const ACTIVITY_OPTIONS: u64 = 0x00FF_FFFF | 0xFF_0000_0000;

    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
        fn objc_retain(obj: *mut c_void) -> *mut c_void;
        fn objc_release(obj: *mut c_void);
    }

    pub(crate) struct ActivityGuard {
        process_info: *mut c_void,
        activity: *mut c_void,
    }

    impl ActivityGuard {
        pub(crate) fn begin() -> Self {
            unsafe {
                let pool = objc_autoreleasePoolPush();
                let msg0: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
                    std::mem::transmute(objc_msgSend as *const ());
                let msg_str: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_char) -> *mut c_void =
                    std::mem::transmute(objc_msgSend as *const ());
                let msg_begin: unsafe extern "C" fn(*mut c_void, *mut c_void, u64, *mut c_void) -> *mut c_void =
                    std::mem::transmute(objc_msgSend as *const ());

                let cls = objc_getClass(c"NSProcessInfo".as_ptr());
                let process_info = msg0(cls, sel_registerName(c"processInfo".as_ptr()));
                let str_cls = objc_getClass(c"NSString".as_ptr());
                let reason = msg_str(
                    str_cls,
                    sel_registerName(c"stringWithUTF8String:".as_ptr()),
                    c"Gizlet background rendering".as_ptr(),
                );
                let (retained_info, retained_activity) = if !process_info.is_null() && !reason.is_null() {
                    let activity = msg_begin(
                        process_info,
                        sel_registerName(c"beginActivityWithOptions:reason:".as_ptr()),
                        ACTIVITY_OPTIONS,
                        reason,
                    );
                    if !activity.is_null() {
                        (objc_retain(process_info), objc_retain(activity))
                    } else {
                        (std::ptr::null_mut(), std::ptr::null_mut())
                    }
                } else {
                    (std::ptr::null_mut(), std::ptr::null_mut())
                };
                objc_autoreleasePoolPop(pool);
                Self { process_info: retained_info, activity: retained_activity }
            }
        }
    }

    impl Drop for ActivityGuard {
        fn drop(&mut self) {
            if self.process_info.is_null() || self.activity.is_null() {
                return;
            }
            unsafe {
                let pool = objc_autoreleasePoolPush();
                let msg_ptr: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) =
                    std::mem::transmute(objc_msgSend as *const ());
                msg_ptr(self.process_info, sel_registerName(c"endActivity:".as_ptr()), self.activity);
                objc_release(self.activity);
                objc_release(self.process_info);
                objc_autoreleasePoolPop(pool);
            }
        }
    }

    pub(crate) fn order_window_back(ns_window: *mut c_void) {
        if ns_window.is_null() {
            return;
        }
        unsafe {
            let msg_ptr: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) =
                std::mem::transmute(objc_msgSend as *const ());
            msg_ptr(ns_window, sel_registerName(c"orderBack:".as_ptr()), std::ptr::null_mut());
        }
    }
}

/// Opens the window and runs `app` until it quits or the window closes.
pub fn run<A: App>(app: A) {
    crate::platform::status::prewarm_battery();
    let opts = Options::from_env();
    let (w, h) = if KMS { (0, 0) } else { opts.size };
    let background = !KMS
        && !cfg!(target_os = "emscripten")
        && (std::env::var_os("GIZLET_BACKGROUND_MODE").is_some_and(|v| v == "1")
            || std::env::var_os("GIZLET_VIRTUAL_INPUT").is_some_and(|v| !v.is_empty()));
    let mut flags = if background { 0 } else { F::FLAG_VSYNC_HINT as u32 };
    if !KMS {
        flags |= F::FLAG_MSAA_4X_HINT as u32;
    }
    let hidden = !KMS
        && !cfg!(target_os = "emscripten")
        && ["RAYUI_HIDDEN", "GIZLET_HIDDEN"].iter().any(|k| std::env::var_os(k).is_some_and(|v| v == "1"));
    // In a browser the page sizes the canvas (see `web::fit_canvas`), not the window.
    if !KMS && !cfg!(target_os = "emscripten") {
        flags |= F::FLAG_WINDOW_RESIZABLE as u32 | F::FLAG_WINDOW_HIGHDPI as u32;
        if hidden {
            flags |= F::FLAG_WINDOW_HIDDEN as u32;
        }
        if background {
            flags |= F::FLAG_WINDOW_UNFOCUSED as u32 | F::FLAG_WINDOW_ALWAYS_RUN as u32;
        }
        if hidden || background {
            #[cfg(all(target_os = "macos", not(feature = "gizlet-os")))]
            unsafe {
                extern "C" {
                    fn glfwInitHint(hint: std::ffi::c_int, value: std::ffi::c_int);
                }
                // GLFW_COCOA_MENUBAR off: GLFW leaves the activation policy alone.
                glfwInitHint(0x0005_1002, 0);
            }
        }
    }
    #[cfg(all(target_os = "macos", not(feature = "gizlet-os")))]
    let _bg_activity = background.then(macos_bg::ActivityGuard::begin);
    let title = std::ffi::CString::new(app.title().replace('\0', "")).unwrap_or_default();
    unsafe {
        let level = if KMS { ffi::TraceLogLevel::LOG_INFO } else { ffi::TraceLogLevel::LOG_ERROR };
        ffi::SetTraceLogLevel(level as i32);
        ffi::SetConfigFlags(flags);
        ffi::InitWindow(w, h, title.as_ptr());
        if !ffi::IsWindowReady() {
            eprintln!("rayui: the display could not be opened");
            std::process::exit(1);
        }
        #[cfg(all(target_os = "macos", not(feature = "gizlet-os")))]
        if background && !hidden {
            macos_bg::order_window_back(ffi::GetWindowHandle());
        }
        if KMS {
            // Keep DISPLAY/DRM/EGL init logs above, then silence per-glyph FONT
            // and per-texture INFO/WARNING UART chatter during runtime.
            ffi::SetTraceLogLevel(ffi::TraceLogLevel::LOG_ERROR as i32);
        }
        ffi::SetExitKey(0);
        if !cfg!(target_os = "emscripten") {
            ffi::SetTargetFPS(FPS);
        }
        if !KMS && !cfg!(target_os = "emscripten") {
            ffi::SetWindowMinSize(320, 240);
            if opts.fullscreen {
                ffi::ToggleBorderlessWindowed();
            }
        }
    }
    let mut seed = app.seed_text();
    let strings = Strings::current();
    seed.push(format!(
        "{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}ABC拼音かなSELECT0123456789:%×←→‹›•…+",
        strings.select,
        strings.back,
        strings.change,
        strings.switch_tab,
        strings.cancel,
        strings.ok,
        strings.space,
        strings.done,
        strings.delete,
        strings.browse,
        strings.ime_switch(),
        strings.ime_commit(),
        strings.ime_choose(),
        strings.ime_pages(),
        strings.ime_too_long(),
        strings.ime_pinyin_hint(),
        strings.ime_romaji_hint(),
    ));
    let fonts = Fonts::new(seed.iter().map(String::as_str));
    let theme = app.theme();
    let now = unsafe { ffi::GetTime() };
    let runner = Runner {
        app,
        rt: Runtime::new(),
        painter: Painter::new(fonts, theme),
        controls: Controls::default(),
        player: Player::default(),
        script: opts.script.as_deref().map(Script::parse),
        strings,
        status: Status::default(),
        status_at: f64::NEG_INFINITY,
        last: now,
        drawn_at: None,
        active_at: now,
        last_moving: true,
        quit: false,
        #[cfg(not(target_os = "emscripten"))]
        timing: FrameTiming::default(),
    };
    #[cfg(target_os = "emscripten")]
    {
        web::run(runner);
    }
    #[cfg(not(target_os = "emscripten"))]
    {
        // Multi-buffer render batch prevents Panfrost mid-frame VBO sync stalls
        // whenever scissor or texture switches flush a batch mid-frame.
        // Use `paint::load_render_batch` so the VAOs bind `vertexNormal` (loc 2),
        // which `UiShader` relies on for analytical SDF parameters.
        let mut device_batch = KMS.then(|| Box::new(unsafe { crate::paint::load_render_batch(24, 4096) }));
        if let Some(batch) = &mut device_batch {
            unsafe { ffi::rlSetRenderBatchActive(batch.as_mut()) };
        }
        let mut runner = runner;
        let profiling = std::env::var("RAYUI_PROFILE").is_ok_and(|v| v == "1");
        let mut profile = Profile::default();
        while !runner.quit && !unsafe { ffi::WindowShouldClose() } {
            let start = std::time::Instant::now();
            let drew = runner.frame();
            if profiling {
                profile.record(drew, runner.timing, start.elapsed().as_secs_f64());
            }
            if !drew {
                unsafe { ffi::PollInputEvents() };
                std::thread::sleep(std::time::Duration::from_secs_f64(1.0 / FPS as f64));
            }
        }
        if profiling {
            profile.flush(5);
        }
        drop(runner);
        unsafe {
            if let Some(batch) = device_batch {
                ffi::rlSetRenderBatchActive(std::ptr::null_mut());
                ffi::rlUnloadRenderBatch(*batch);
            }
            ffi::CloseWindow();
        }
    }
}

impl<A: App> Runner<A> {
    /// One frame; false when nothing was drawn (the caller polls the controls).
    fn frame(&mut self) -> bool {
        let now = unsafe { ffi::GetTime() };
        let dt = ((now - self.last) as f32).clamp(0.0, 0.1);
        self.last = now;
        self.painter.zoom = self.app.zoom();
        let resized = self.painter.resize();
        let had_pending_fonts = self.painter.fonts.has_pending();
        self.painter.begin_frame();
        let theme = self.app.theme();
        let themed = theme != self.painter.theme;
        self.painter.theme = theme;

        let mut input = self.controls.read(dt, now, self.painter.scale);
        let mut shot = None;
        if let Some(script) = &mut self.script {
            match script.step(&mut input) {
                Some(Step::Shot(path)) => shot = Some(path),
                Some(Step::Quit) => self.quit = true,
                None => {}
            }
        }
        let status_changed = if now - self.status_at >= STATUS_EVERY {
            self.status_at = now;
            let status = Status::read(self.controls.gamepads().len());
            if status != self.status {
                self.status = status;
                self.drawn_at = None;
                true
            } else {
                false
            }
        } else {
            false
        };
        #[cfg(not(target_os = "emscripten"))]
        let t_ctrl = unsafe { ffi::GetTime() };
        let mut cx = Cx { now, strings: self.strings, quit: false, sounds: Vec::new() };
        let ticked = self.app.tick(&mut cx);
        let pictures = self.painter.images.poll(now);
        self.player.tick(now);
        if cx.quit {
            self.quit = true;
        }
        let script_running = self.script.as_ref().is_some_and(Script::running);
        let pre_busy = !input.is_empty()
            || had_pending_fonts
            || ticked
            || self.last_moving
            || themed
            || resized
            || pictures
            || status_changed
            || shot.is_some()
            || self.drawn_at.is_none();
        if pre_busy || script_running {
            self.active_at = now;
        }
        let quiet = (now - self.active_at - PULSE_FOR) as f32;
        self.painter.pulse = 1.0 - (quiet / PULSE_FADE).clamp(0.0, 1.0);
        let stale = self.drawn_at.is_none_or(|at| now - at >= STILL_REDRAW);
        if !pre_busy && self.painter.pulse == 0.0 && !stale {
            if !cx.sounds.is_empty() && self.app.sounds() {
                for sfx in cx.sounds.drain(..) {
                    self.player.play(sfx, 0.6, now);
                }
            }
            return false;
        }

        let screen = Rect::new(0.0, 0.0, self.painter.w, self.painter.h);
        set_viewport(screen.w, screen.h);
        let mut el = self.app.view();
        apply_density(&mut el, &theme);
        // Reuse the first layout when no messages changed the view.
        let l = {
            let rt = &self.rt;
            let offset = |id| rt.offset(id);
            let mut lcx = LayoutCx { theme: &theme, measure: &mut self.painter, offset: &offset };
            layout(&el, screen, &mut lcx)
        };
        let msgs = self.rt.process(&l, &input, &theme, now);
        let changed = !msgs.is_empty();
        let l = if changed {
            drop(l);
            for m in msgs {
                self.app.update(m, &mut cx);
            }
            el = self.app.view();
            apply_density(&mut el, &theme);
            let rt = &self.rt;
            let offset = |id| rt.offset(id);
            let mut lcx = LayoutCx { theme: &theme, measure: &mut self.painter, offset: &offset };
            layout(&el, screen, &mut lcx)
        } else {
            l
        };
        // Incrementally upload any glyphs newly discovered during layout ahead
        // of prepare_targets() and BeginDrawing(), re-running layout once so
        // first-frame text measurements use exact glyph widths.
        let fonts_updated = self.painter.fonts.rebuild_if_needed();
        let l = if fonts_updated {
            drop(l);
            let rt = &self.rt;
            let offset = |id| rt.offset(id);
            let mut lcx = LayoutCx { theme: &theme, measure: &mut self.painter, offset: &offset };
            layout(&el, screen, &mut lcx)
        } else {
            l
        };
        self.rt.validate_focus(&l, now);
        let moving = self.rt.step(&l, &theme, now, dt);
        self.last_moving = moving;

        let sounds = self.app.sounds();
        for sfx in self.rt.take_sounds().into_iter().chain(cx.sounds.drain(..)) {
            if sounds {
                self.player.play(sfx, 0.6, now);
            }
        }
        if cx.quit {
            self.quit = true;
        }

        let busy = pre_busy || changed || fonts_updated || moving;
        if busy || script_running {
            self.active_at = now;
        }
        let quiet = (now - self.active_at - PULSE_FOR) as f32;
        self.painter.pulse = 1.0 - (quiet / PULSE_FADE).clamp(0.0, 1.0);
        if !busy && self.painter.pulse == 0.0 && !stale {
            return false;
        }
        self.drawn_at = Some(now);
        self.painter.time = now;
        let hints = self.rt.hints(&l, &self.strings);
        #[cfg(not(target_os = "emscripten"))]
        let t_draw = unsafe { ffi::GetTime() };
        // Paint off-screen carousel targets ahead of BeginDrawing() so tile-based
        // GPUs (Panfrost) do not split the main render pass mid-frame.
        self.rt.prepare_targets(&mut self.painter, &l, &self.status, &hints, self.controls.swap_ab, now);
        unsafe {
            ffi::BeginDrawing();
            ffi::ClearBackground(theme.colors.background_bottom);
        }
        self.rt.draw(&mut self.painter, &l, &self.status, &hints, self.controls.swap_ab, now);
        self.painter.images.end_frame();
        self.painter.end_targets();
        #[cfg(not(target_os = "emscripten"))]
        {
            let t_end = unsafe { ffi::GetTime() };
            self.timing =
                FrameTiming { ctrl: t_ctrl - now, lay: t_draw - t_ctrl, draw: t_end - t_draw, work: t_end - now };
        }
        unsafe { ffi::EndDrawing() };
        if let Some(path) = shot {
            save_screen(&path);
        }
        true
    }
}

fn save_screen(path: &str) {
    if let Ok(c) = std::ffi::CString::new(path) {
        unsafe {
            let image = ffi::LoadImageFromScreen();
            ffi::ExportImage(image, c.as_ptr());
            ffi::UnloadImage(image);
        }
    }
}

#[cfg(target_os = "emscripten")]
mod web {
    use super::{App, Runner};
    use std::ffi::c_void;
    use std::os::raw::c_int;

    extern "C" {
        fn emscripten_cancel_main_loop();
        fn emscripten_get_element_css_size(target: *const std::os::raw::c_char, w: *mut f64, h: *mut f64) -> c_int;
        fn emscripten_get_device_pixel_ratio() -> f64;
        fn emscripten_set_main_loop_arg(
            func: extern "C" fn(*mut c_void),
            arg: *mut c_void,
            fps: c_int,
            simulate_infinite_loop: c_int,
        );
    }

    /// Sizes the drawing buffer to the canvas as the page lays it out, in
    /// device pixels so text stays sharp on high-density screens.
    fn fit_canvas() {
        let (mut w, mut h) = (0.0, 0.0);
        if unsafe { emscripten_get_element_css_size(c"#canvas".as_ptr(), &mut w, &mut h) } != 0 || w < 1.0 || h < 1.0 {
            return;
        }
        let dpr = unsafe { emscripten_get_device_pixel_ratio() }.clamp(1.0, 3.0);
        let (w, h) = ((w * dpr).round() as i32, (h * dpr).round() as i32);
        if unsafe { (raylib_sys::GetScreenWidth(), raylib_sys::GetScreenHeight()) } != (w, h) {
            unsafe { raylib_sys::SetWindowSize(w, h) };
        }
    }

    extern "C" fn frame<A: App>(arg: *mut c_void) {
        fit_canvas();
        let runner = unsafe { &mut *(arg as *mut Runner<A>) };
        if !runner.frame() {
            unsafe { raylib_sys::PollInputEvents() };
        }
        if runner.quit {
            // The page stays; the app stops and lets go of its resources.
            unsafe {
                emscripten_cancel_main_loop();
                drop(Box::from_raw(arg as *mut Runner<A>));
            }
        }
    }

    /// Hands the runner to the browser, which calls it every animation frame.
    pub(super) fn run<A: App>(runner: Runner<A>) {
        let arg = Box::into_raw(Box::new(runner)) as *mut c_void;
        unsafe { emscripten_set_main_loop_arg(frame::<A>, arg, 0, 1) };
    }
}
