//! Media sessions: background audio on Gizlet OS.
//!
//! An app that declares `background = ["audio"]` in its `gizlet.toml` can go
//! home from the FN menu and keep playing. Gizlet OS shows what it plays in
//! the FN menu and on the home screen's Now Playing page, and sends back the
//! commands the player picks there. A [`Session`] reports what plays, and
//! [`Session::poll`] returns those commands.
//!
//! ```no_run
//! use rayui::media::{Action, Command, Info, Item, Session, State};
//! # use std::path::Path;
//! # struct Station { name: String, genre: String }
//! # struct Radio;
//! # impl Radio {
//! #     fn play(&mut self) {}
//! #     fn pause(&mut self) {}
//! #     fn next_station(&mut self) {}
//! #     fn previous_station(&mut self) {}
//! #     fn tune(&mut self, _: usize) {}
//! #     fn stop(&mut self) {}
//! #     fn index(&self) -> usize { 0 }
//! #     fn state(&self) -> State { State::Playing }
//! #     fn position(&self) -> Option<f64> { None }
//! # }
//! # let (mut radio, stations, cover_path) = (Radio, Vec::<Station>::new(), Path::new("/cover.png"));
//! // Does nothing when not on Gizlet OS.
//! let mut media = Session::new();
//! media.set_actions(Action::PLAY | Action::PAUSE | Action::NEXT | Action::PREVIOUS | Action::SKIP_TO | Action::STOP);
//! media.set_info(&Info {
//!     title: "City Night Run Radio",
//!     artist: Some("Lofi · 24 hours"),
//!     art: Some(cover_path), // PNG or JPEG
//!     duration: Some(0.0),   // live: no progress bar
//!     ..Info::default()
//! });
//! // Optional: the list on the right of the Now Playing page.
//! media.set_list("Stations", stations.iter().map(|s| Item::new(&s.name, Some(s.genre.as_str()))));
//! media.set_current(Some(radio.index()));
//! media.set_state(State::Playing, None);
//!
//! // Every frame (`App::tick` in a rayui app); the loop keeps running in the background.
//! while let Some(command) = media.poll() {
//!     match command {
//!         Command::Play => radio.play(),
//!         Command::Pause => radio.pause(),
//!         Command::Next => radio.next_station(),
//!         Command::Previous => radio.previous_station(),
//!         Command::SkipTo(index) => radio.tune(index),
//!         Command::Stop => radio.stop(),
//!         Command::Seek(_) => {}
//!     }
//!     media.set_current(Some(radio.index()));
//!     media.set_state(radio.state(), radio.position());
//! }
//!
//! // A game: leave the music to the app playing in the background, keep the effects.
//! let bgm_on = !rayui::media::other_audio_playing();
//! ```
//!
//! Gizlet runtime 1's raylib provides this (`gizlet_app.h`) and holds the
//! connection to the system, which it opens in `InitWindow`. rayui looks its
//! functions up the first time they are needed instead of linking them, so the
//! same program runs with any raylib: on desktops, in browsers and on older
//! runtimes [`available`] is false, every [`Session`] method does nothing,
//! [`Session::poll`] returns `None`, [`other_audio_playing`] false and
//! [`music_volume`] 1.0.
//!
//! raylib does the rest of the work for the app: it gives up the screen and
//! stops drawing and reading the controls in the background, multiplies its
//! own sound and music by the music volume, and reopens the audio device when
//! the output changes. `IsWindowFocused()` ([`crate::ffi`]) is false while the
//! FN menu is open and `IsWindowHidden()` is true while the app is in the
//! background, for apps that pause or free memory then.

use std::ffi::{c_char, c_int, c_uint, CStr, CString};
use std::marker::PhantomData;
use std::ops::{BitOr, BitOrAssign};
use std::path::Path;

/// Text is cut to this many bytes, at a character boundary, as the system
/// keeps no more of a title.
const MAX_TEXT: usize = 200;
/// The system shows at most this many list items.
const MAX_ITEMS: usize = 200;
/// Polls that may return a command rayui does not know before
/// [`Session::poll`] gives up for this frame.
const MAX_SKIPPED: usize = 64;

/// The commands an app supports, such as `Action::PLAY | Action::PAUSE`. The
/// system offers only these, and sends no others. None by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Action(u32);

impl Action {
    pub const PLAY: Action = Action(1 << 0);
    pub const PAUSE: Action = Action(1 << 1);
    pub const NEXT: Action = Action(1 << 2);
    pub const PREVIOUS: Action = Action(1 << 3);
    /// Moving within the track, with [`Command::Seek`].
    pub const SEEK: Action = Action(1 << 4);
    /// Playing an item of the list, with [`Command::SkipTo`]. Without it the
    /// list only shows what is there.
    pub const SKIP_TO: Action = Action(1 << 5);
    pub const STOP: Action = Action(1 << 6);

    /// No commands.
    pub const fn empty() -> Action {
        Action(0)
    }

    /// The `GIZLET_ACTION_*` bits of `gizlet_app.h`.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Whether every action in `other` is in `self`.
    pub const fn contains(self, other: Action) -> bool {
        self.0 & other.0 == other.0
    }
}

impl BitOr for Action {
    type Output = Action;

    fn bitor(self, rhs: Action) -> Action {
        Action(self.0 | rhs.0)
    }
}

impl BitOrAssign for Action {
    fn bitor_assign(&mut self, rhs: Action) {
        self.0 |= rhs.0;
    }
}

/// What a session is doing. "Go home, keep playing" appears in the FN menu
/// only while it is `Playing`, so report it as it changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State {
    Playing,
    Paused,
    Stopped,
}

/// A command from the system: the player pressed a button in the FN menu or
/// on the Now Playing page, or the system paused the session because another
/// one started or the headphones were unplugged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Play,
    Pause,
    Next,
    Previous,
    Stop,
    /// Move to this many seconds from the start.
    Seek(f64),
    /// Play this item of the list from [`Session::set_list`].
    SkipTo(usize),
}

/// What plays now. Text is cut to 200 bytes, and control characters become
/// spaces.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Info<'a> {
    /// Empty for none.
    pub title: &'a str,
    pub artist: Option<&'a str>,
    pub album: Option<&'a str>,
    /// The cover: a PNG or JPEG file of at most 2 MiB. A relative path is
    /// taken from the current directory.
    pub art: Option<&'a Path>,
    /// The length in seconds: `None` when unknown, and `Some(0.0)` for a live
    /// stream, which shows "Live" instead of a progress bar.
    pub duration: Option<f64>,
}

/// One row of the list on the Now Playing page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Item<'a> {
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
}

impl<'a> Item<'a> {
    pub fn new(title: &'a str, subtitle: Option<&'a str>) -> Item<'a> {
        Item { title, subtitle }
    }
}

/// The app's media session: what it plays, and the commands the system sends.
///
/// Make one per process and use it on the thread that opened the window, as
/// with raylib. The first [`Session::set_state`] starts the session; it ends
/// with [`Session::end`] or when the `Session` is dropped, which should happen
/// before the window closes (`rayui::run` drops the app first). When the
/// connection to the system comes back after a break, raylib reports the
/// whole session again by itself.
pub struct Session {
    api: Option<&'static Api>,
    /// Something was reported since the last `end`, so dropping ends it.
    live: bool,
    sent: Sent,
    /// The C functions keep their state in raylib, which is not thread-safe.
    _not_send: PhantomData<*const ()>,
}

/// The last values reported, to skip reporting them again unchanged.
#[derive(Default)]
struct Sent {
    actions: Option<c_uint>,
    current: Option<c_int>,
    state: Option<c_int>,
}

impl Default for Session {
    fn default() -> Session {
        Session::new()
    }
}

impl Session {
    pub fn new() -> Session {
        Session::with_api(api())
    }

    fn with_api(api: Option<&'static Api>) -> Session {
        Session { api, live: false, sent: Sent::default(), _not_send: PhantomData }
    }

    /// The commands the app supports; none until this is called.
    pub fn set_actions(&mut self, actions: Action) {
        let Some(api) = self.api else { return };
        if self.sent.actions == Some(actions.0) {
            return;
        }
        // SAFETY: the function was looked up under its `gizlet_app.h` name and type.
        unsafe { (api.set_actions)(actions.0) };
        self.sent.actions = Some(actions.0);
        self.live = true;
    }

    /// What plays now.
    pub fn set_info(&mut self, info: &Info) {
        let Some(api) = self.api else { return };
        let title = text(info.title);
        let artist = info.artist.map(text);
        let album = info.album.map(text);
        let art = info.art.and_then(art_path);
        let raw = RawInfo {
            title: title.as_ptr(),
            artist: ptr_or_null(artist.as_deref()),
            album: ptr_or_null(album.as_deref()),
            art_path: ptr_or_null(art.as_deref()),
            duration: seconds(info.duration),
        };
        // SAFETY: as above; every pointer lives until the call returns.
        unsafe { (api.set_info)(&raw) };
        self.live = true;
    }

    /// The list on the right of the Now Playing page, such as the stations
    /// or the queue, under `heading`. No items removes it. The system shows
    /// the first 200.
    pub fn set_list<'a>(&mut self, heading: &str, items: impl IntoIterator<Item = Item<'a>>) {
        let Some(api) = self.api else { return };
        let heading = text(heading);
        let texts: Vec<(CString, Option<CString>)> =
            items.into_iter().take(MAX_ITEMS).map(|item| (text(item.title), item.subtitle.map(text))).collect();
        let raw: Vec<RawItem> = texts
            .iter()
            .map(|(title, subtitle)| RawItem {
                title: title.as_ptr(),
                subtitle: subtitle.as_deref().unwrap_or(c"").as_ptr(),
            })
            .collect();
        let items = if raw.is_empty() { std::ptr::null() } else { raw.as_ptr() };
        // SAFETY: as above; `raw` has `raw.len()` items (at most 200), and
        // every pointer lives until the call returns.
        unsafe { (api.set_list)(heading.as_ptr(), items, raw.len() as c_int) };
        self.live = true;
    }

    /// The item of the list that plays now; `None` when it is not in the list.
    pub fn set_current(&mut self, index: Option<usize>) {
        let Some(api) = self.api else { return };
        let index = index.and_then(|i| c_int::try_from(i).ok()).unwrap_or(-1);
        if self.sent.current == Some(index) {
            return;
        }
        // SAFETY: as above.
        unsafe { (api.set_current)(index) };
        self.sent.current = Some(index);
        self.live = true;
    }

    /// Whether it plays, and the position in seconds when known. The first
    /// call starts the session.
    ///
    /// While it plays, the system moves the progress bar on from the last
    /// position reported, so report the position when playback starts,
    /// pauses, seeks or skips, not every frame. A position is always passed
    /// on, even one equal to the last, as it says where playback is now; only
    /// an unchanged state without a position is not reported again.
    pub fn set_state(&mut self, state: State, position: Option<f64>) {
        let Some(api) = self.api else { return };
        let state = match state {
            State::Stopped => 0,
            State::Playing => 1,
            State::Paused => 2,
        };
        let position = seconds(position);
        if position < 0.0 && self.sent.state == Some(state) {
            return;
        }
        // SAFETY: as above.
        unsafe { (api.set_state)(state, position) };
        self.sent.state = Some(state);
        self.live = true;
    }

    /// The next command from the system, if any. Call it until it returns
    /// `None` every frame, also while the app is in the background.
    pub fn poll(&mut self) -> Option<Command> {
        let api = self.api?;
        for _ in 0..MAX_SKIPPED {
            let mut raw = RawCommand { command: 0, seconds: 0.0, index: -1 };
            // SAFETY: as above; `raw` is a valid GizletMediaCommand to fill.
            if !unsafe { (api.poll_command)(&mut raw) } {
                return None;
            }
            if let Some(command) = command(&raw) {
                return Some(command);
            }
        }
        None
    }

    /// Ends the session: it leaves the FN menu and the home screen. A later
    /// [`Session::set_state`] starts a new one.
    pub fn end(&mut self) {
        let Some(api) = self.api else { return };
        // SAFETY: as above.
        unsafe { (api.end)() };
        self.live = false;
        self.sent = Sent::default();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.live {
            self.end();
        }
    }
}

/// Whether the system takes media sessions: the program runs on Gizlet OS
/// with a runtime that has them.
pub fn available() -> bool {
    api().is_some()
}

/// Whether another app or service is playing, so a game can leave out its
/// background music. False when not [`available`].
pub fn other_audio_playing() -> bool {
    other_audio_playing_with(api())
}

/// The app's music volume from the FN menu, 0.0 to 1.0; 1.0 when not
/// [`available`]. raylib already applies it to the sounds and music it plays,
/// so only audio played some other way needs it.
pub fn music_volume() -> f32 {
    music_volume_with(api())
}

fn other_audio_playing_with(api: Option<&Api>) -> bool {
    // SAFETY: the function was looked up under its `gizlet_app.h` name and type.
    api.is_some_and(|api| unsafe { (api.is_other_audio_playing)() })
}

fn music_volume_with(api: Option<&Api>) -> f32 {
    let Some(api) = api else { return 1.0 };
    // SAFETY: as above.
    let volume = unsafe { (api.get_music_volume)() };
    if volume.is_nan() {
        1.0
    } else {
        volume.clamp(0.0, 1.0)
    }
}

/// `s` for the system: NULs dropped, other control characters (which would
/// break its line protocol) turned into spaces, cut to [`MAX_TEXT`] bytes.
fn text(s: &str) -> CString {
    let mut out = String::with_capacity(s.len().min(MAX_TEXT));
    for c in s.chars() {
        let c = match c {
            '\0' => continue,
            c if c.is_control() => ' ',
            c => c,
        };
        if out.len() + c.len_utf8() > MAX_TEXT {
            break;
        }
        out.push(c);
    }
    CString::new(out).unwrap_or_default()
}

/// The cover's absolute path, or `None` when it cannot be passed on: empty,
/// or with a NUL or a line break in it.
fn art_path(path: &Path) -> Option<CString> {
    let path = std::path::absolute(path).ok()?;
    #[cfg(unix)]
    let bytes = std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()).to_vec();
    #[cfg(not(unix))]
    let bytes = path.to_str()?.as_bytes().to_vec();
    if bytes.iter().any(|&b| b == b'\n' || b == b'\r') {
        return None;
    }
    CString::new(bytes).ok()
}

/// Seconds for the C API, where a negative value means unknown.
fn seconds(s: Option<f64>) -> f64 {
    match s {
        Some(s) if s.is_finite() && s >= 0.0 => s,
        _ => -1.0,
    }
}

fn ptr_or_null(s: Option<&CStr>) -> *const c_char {
    s.map_or(std::ptr::null(), CStr::as_ptr)
}

/// A `GizletMediaCommand`, or `None` for one rayui does not know.
fn command(raw: &RawCommand) -> Option<Command> {
    Some(match raw.command {
        1 => Command::Play,
        2 => Command::Pause,
        3 => Command::Next,
        4 => Command::Previous,
        5 if raw.seconds.is_finite() => Command::Seek(raw.seconds.max(0.0)),
        6 => Command::SkipTo(usize::try_from(raw.index).ok()?),
        7 => Command::Stop,
        _ => return None,
    })
}

/// `GizletMediaInfo`.
#[repr(C)]
struct RawInfo {
    title: *const c_char,
    artist: *const c_char,
    album: *const c_char,
    art_path: *const c_char,
    duration: f64,
}

/// `GizletMediaItem`.
#[repr(C)]
struct RawItem {
    title: *const c_char,
    subtitle: *const c_char,
}

/// `GizletMediaCommand`.
#[repr(C)]
#[derive(Clone, Copy)]
struct RawCommand {
    command: c_int,
    seconds: f64,
    index: c_int,
}

/// The `gizlet_app.h` functions of Gizlet runtime 1's raylib.
struct Api {
    set_actions: unsafe extern "C" fn(c_uint),
    set_info: unsafe extern "C" fn(*const RawInfo),
    set_list: unsafe extern "C" fn(*const c_char, *const RawItem, c_int),
    set_current: unsafe extern "C" fn(c_int),
    set_state: unsafe extern "C" fn(c_int, f64),
    end: unsafe extern "C" fn(),
    poll_command: unsafe extern "C" fn(*mut RawCommand) -> bool,
    is_other_audio_playing: unsafe extern "C" fn() -> bool,
    get_music_volume: unsafe extern "C" fn() -> f32,
}

/// The functions, looked up once.
fn api() -> Option<&'static Api> {
    static API: std::sync::OnceLock<Option<Api>> = std::sync::OnceLock::new();
    API.get_or_init(resolve).as_ref()
}

/// Looks the functions up in the libraries already loaded. A raylib without
/// all of them is not Gizlet runtime 1's.
#[cfg(target_os = "linux")]
fn resolve() -> Option<Api> {
    // SAFETY: each type is the one `gizlet_app.h` declares for the name.
    unsafe {
        Some(Api {
            set_actions: load(c"GizletMediaSetActions")?,
            set_info: load(c"GizletMediaSetInfo")?,
            set_list: load(c"GizletMediaSetList")?,
            set_current: load(c"GizletMediaSetCurrent")?,
            set_state: load(c"GizletMediaSetState")?,
            end: load(c"GizletMediaEnd")?,
            poll_command: load(c"GizletMediaPollCommand")?,
            is_other_audio_playing: load(c"GizletIsOtherAudioPlaying")?,
            get_music_volume: load(c"GizletGetMusicVolume")?,
        })
    }
}

/// Desktops other than Linux and the web have no Gizlet runtime.
#[cfg(not(target_os = "linux"))]
fn resolve() -> Option<Api> {
    None
}

/// The function `name` from the libraries already loaded, if one has it.
///
/// # Safety
///
/// `F` must be the `extern "C" fn` type of the function called `name`.
#[cfg(target_os = "linux")]
unsafe fn load<F: Copy>(name: &CStr) -> Option<F> {
    const { assert!(size_of::<F>() == size_of::<*mut std::ffi::c_void>()) };
    // SAFETY: `name` is a C string; dlsym only reads it.
    let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    if p.is_null() {
        return None;
    }
    // SAFETY: the caller guarantees `F` is the function's pointer type, and
    // the sizes match.
    Some(unsafe { std::mem::transmute_copy::<*mut std::ffi::c_void, F>(&p) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    #[test]
    fn actions_are_the_header_bits() {
        let all =
            [Action::PLAY, Action::PAUSE, Action::NEXT, Action::PREVIOUS, Action::SEEK, Action::SKIP_TO, Action::STOP];
        for (i, action) in all.iter().enumerate() {
            assert_eq!(action.bits(), 1 << i);
        }
        let mut set = Action::PLAY | Action::PAUSE;
        set |= Action::STOP;
        assert_eq!(set.bits(), 0b100_0011);
        assert!(set.contains(Action::PLAY | Action::STOP));
        assert!(!set.contains(Action::PLAY | Action::NEXT));
        assert!(set.contains(Action::empty()));
        assert_eq!(Action::default(), Action::empty());
    }

    #[test]
    fn text_is_safe_for_the_protocol() {
        assert_eq!(text("城市夜跑电台").to_str().unwrap(), "城市夜跑电台");
        assert_eq!(text("a\0b").to_str().unwrap(), "ab");
        assert_eq!(text("one\ntwo\tthree\r\x7f").to_str().unwrap(), "one two three  ");
        assert_eq!(text("").to_bytes(), b"");
        // Cut at a character boundary: 199 bytes of ASCII leave no room for a
        // three-byte character.
        let long = format!("{}城", "a".repeat(199));
        assert_eq!(text(&long).to_str().unwrap(), "a".repeat(199));
        assert_eq!(text(&"城".repeat(100)).as_bytes().len(), 198);
        assert_eq!(text(&"a".repeat(300)).as_bytes().len(), MAX_TEXT);
    }

    #[cfg(unix)]
    #[test]
    fn art_paths_are_absolute() {
        assert_eq!(art_path(Path::new("/data/cover.png")).unwrap().to_str().unwrap(), "/data/cover.png");
        let relative = art_path(Path::new("art/cover.png")).unwrap();
        let expected = std::env::current_dir().unwrap().join("art/cover.png");
        assert_eq!(relative.to_str().unwrap(), expected.to_str().unwrap());
        assert_eq!(art_path(Path::new("")), None);
        assert_eq!(art_path(Path::new("/data/a\0b.png")), None);
        assert_eq!(art_path(Path::new("/data/a\nb.png")), None);
    }

    #[test]
    fn seconds_are_negative_when_unknown() {
        assert_eq!(seconds(None), -1.0);
        assert_eq!(seconds(Some(0.0)), 0.0);
        assert_eq!(seconds(Some(12.5)), 12.5);
        assert_eq!(seconds(Some(-3.0)), -1.0);
        assert_eq!(seconds(Some(f64::NAN)), -1.0);
        assert_eq!(seconds(Some(f64::INFINITY)), -1.0);
    }

    #[test]
    fn commands_decode() {
        let raw = |command, seconds, index| RawCommand { command, seconds, index };
        assert_eq!(command(&raw(0, 0.0, -1)), None);
        assert_eq!(command(&raw(1, 0.0, -1)), Some(Command::Play));
        assert_eq!(command(&raw(2, 0.0, -1)), Some(Command::Pause));
        assert_eq!(command(&raw(3, 0.0, -1)), Some(Command::Next));
        assert_eq!(command(&raw(4, 0.0, -1)), Some(Command::Previous));
        assert_eq!(command(&raw(5, 42.5, -1)), Some(Command::Seek(42.5)));
        assert_eq!(command(&raw(5, -1.0, -1)), Some(Command::Seek(0.0)));
        assert_eq!(command(&raw(5, f64::NAN, -1)), None);
        assert_eq!(command(&raw(6, 0.0, 3)), Some(Command::SkipTo(3)));
        assert_eq!(command(&raw(6, 0.0, -1)), None);
        assert_eq!(command(&raw(7, 0.0, -1)), Some(Command::Stop));
        assert_eq!(command(&raw(8, 0.0, -1)), None);
    }

    #[test]
    fn without_the_runtime_nothing_happens() {
        let mut media = Session::with_api(None);
        media.set_actions(Action::PLAY | Action::PAUSE);
        media.set_info(&Info { title: "Song", duration: Some(10.0), ..Info::default() });
        media.set_list("Queue", [Item::new("Song", None)]);
        media.set_current(Some(0));
        media.set_state(State::Playing, Some(1.0));
        assert_eq!(media.poll(), None);
        assert!(!media.live);
        media.end();
        assert!(!other_audio_playing_with(None));
        assert_eq!(music_volume_with(None), 1.0);
    }

    // The test binary links a desktop raylib, which has no Gizlet functions.
    #[cfg(not(feature = "gizlet-os"))]
    #[test]
    fn desktop_raylib_has_no_sessions() {
        assert!(!available());
        assert!(!other_audio_playing());
        assert_eq!(music_volume(), 1.0);
        let mut media = Session::new();
        media.set_state(State::Playing, None);
        assert_eq!(media.poll(), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn loads_functions_by_name() {
        // SAFETY: strlen's C type.
        let strlen = unsafe { load::<unsafe extern "C" fn(*const c_char) -> usize>(c"strlen") }.unwrap();
        // SAFETY: a C string.
        assert_eq!(unsafe { strlen(c"abc".as_ptr()) }, 3);
        // SAFETY: never called.
        assert!(unsafe { load::<unsafe extern "C" fn()>(c"GizletNoSuchFunction") }.is_none());
    }

    /// A call to the fake runtime, with the C arguments read back.
    #[derive(Debug, PartialEq)]
    enum Call {
        Actions(u32),
        Info {
            title: Option<String>,
            artist: Option<String>,
            album: Option<String>,
            art: Option<String>,
            duration: f64,
        },
        List {
            heading: String,
            items: Option<Vec<(String, String)>>,
        },
        Current(i32),
        State(i32, f64),
        End,
    }

    thread_local! {
        static CALLS: RefCell<Vec<Call>> = const { RefCell::new(Vec::new()) };
        static QUEUE: RefCell<VecDeque<RawCommand>> = const { RefCell::new(VecDeque::new()) };
        static OTHER_AUDIO: Cell<bool> = const { Cell::new(false) };
        static VOLUME: Cell<f32> = const { Cell::new(1.0) };
    }

    fn take_calls() -> Vec<Call> {
        CALLS.with(|c| c.take())
    }

    fn record(call: Call) {
        CALLS.with(|c| c.borrow_mut().push(call));
    }

    unsafe fn string(p: *const c_char) -> Option<String> {
        (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_owned())
    }

    unsafe extern "C" fn fake_set_actions(actions: c_uint) {
        record(Call::Actions(actions));
    }

    unsafe extern "C" fn fake_set_info(info: *const RawInfo) {
        let info = unsafe { &*info };
        record(unsafe {
            Call::Info {
                title: string(info.title),
                artist: string(info.artist),
                album: string(info.album),
                art: string(info.art_path),
                duration: info.duration,
            }
        });
    }

    unsafe extern "C" fn fake_set_list(heading: *const c_char, items: *const RawItem, count: c_int) {
        let items = (!items.is_null()).then(|| {
            let items = unsafe { std::slice::from_raw_parts(items, count as usize) };
            items.iter().map(|i| unsafe { (string(i.title).unwrap(), string(i.subtitle).unwrap()) }).collect()
        });
        assert_eq!(items.as_ref().map_or(0, Vec::len), count as usize);
        record(Call::List { heading: unsafe { string(heading) }.unwrap(), items });
    }

    unsafe extern "C" fn fake_set_current(index: c_int) {
        record(Call::Current(index));
    }

    unsafe extern "C" fn fake_set_state(state: c_int, position: f64) {
        record(Call::State(state, position));
    }

    unsafe extern "C" fn fake_end() {
        record(Call::End);
    }

    unsafe extern "C" fn fake_poll_command(command: *mut RawCommand) -> bool {
        match QUEUE.with(|q| q.borrow_mut().pop_front()) {
            Some(next) => {
                unsafe { *command = next };
                true
            }
            None => false,
        }
    }

    unsafe extern "C" fn fake_is_other_audio_playing() -> bool {
        OTHER_AUDIO.with(Cell::get)
    }

    unsafe extern "C" fn fake_get_music_volume() -> f32 {
        VOLUME.with(Cell::get)
    }

    static FAKE: Api = Api {
        set_actions: fake_set_actions,
        set_info: fake_set_info,
        set_list: fake_set_list,
        set_current: fake_set_current,
        set_state: fake_set_state,
        end: fake_end,
        poll_command: fake_poll_command,
        is_other_audio_playing: fake_is_other_audio_playing,
        get_music_volume: fake_get_music_volume,
    };

    #[test]
    fn a_session_reaches_the_runtime() {
        let mut media = Session::with_api(Some(&FAKE));
        media.set_actions(Action::PLAY | Action::PAUSE | Action::SKIP_TO);
        media.set_actions(Action::PLAY | Action::PAUSE | Action::SKIP_TO);
        media.set_info(&Info {
            title: "City\nNight",
            artist: Some("Lofi\0 · 24 hours"),
            art: Some(Path::new("/covers/night.png")),
            duration: Some(0.0),
            ..Info::default()
        });
        media.set_info(&Info::default());
        media.set_list("Stations", [Item::new("One", Some("Jazz")), Item::new("Two", None)]);
        media.set_list("Stations", std::iter::empty());
        media.set_current(Some(1));
        media.set_current(Some(1));
        media.set_current(None);
        media.set_current(Some(usize::MAX));
        media.set_state(State::Playing, None);
        media.set_state(State::Playing, None);
        media.set_state(State::Paused, Some(12.5));
        media.set_state(State::Stopped, Some(f64::NAN));
        assert_eq!(
            take_calls(),
            [
                Call::Actions(0b10_0011),
                Call::Info {
                    title: Some("City Night".into()),
                    artist: Some("Lofi · 24 hours".into()),
                    album: None,
                    art: Some("/covers/night.png".into()),
                    duration: 0.0,
                },
                Call::Info { title: Some(String::new()), artist: None, album: None, art: None, duration: -1.0 },
                Call::List {
                    heading: "Stations".into(),
                    items: Some(vec![("One".into(), "Jazz".into()), ("Two".into(), String::new())]),
                },
                Call::List { heading: "Stations".into(), items: None },
                Call::Current(1),
                Call::Current(-1),
                Call::State(1, -1.0),
                Call::State(2, 12.5),
                Call::State(0, -1.0),
            ]
        );

        // Ending forgets what was reported, so the next session gets it all.
        media.end();
        media.set_current(None);
        media.set_state(State::Stopped, None);
        assert_eq!(take_calls(), [Call::End, Call::Current(-1), Call::State(0, -1.0)]);
        drop(media);
        assert_eq!(take_calls(), [Call::End]);

        // A session that reported nothing, or already ended, does not end again.
        drop(Session::with_api(Some(&FAKE)));
        let mut ended = Session::with_api(Some(&FAKE));
        ended.set_state(State::Playing, None);
        ended.end();
        drop(ended);
        assert_eq!(take_calls(), [Call::State(1, -1.0), Call::End]);
    }

    #[test]
    fn a_repeated_position_is_reported_again() {
        // Playing from 30 s, then seeking back to 30 s: the system has moved
        // the progress on since the first report and must hear the second.
        let mut media = Session::with_api(Some(&FAKE));
        media.set_state(State::Playing, Some(30.0));
        media.set_state(State::Playing, Some(30.0));
        media.set_state(State::Playing, None);
        media.set_state(State::Paused, None);
        media.set_state(State::Paused, None);
        media.set_state(State::Paused, Some(45.0));
        media.set_state(State::Paused, Some(45.0));
        assert_eq!(
            take_calls(),
            [
                Call::State(1, 30.0),
                Call::State(1, 30.0),
                Call::State(2, -1.0),
                Call::State(2, 45.0),
                Call::State(2, 45.0),
            ]
        );
        drop(media);
        assert_eq!(take_calls(), [Call::End]);
    }

    #[test]
    fn lists_stop_at_200_items() {
        let mut media = Session::with_api(Some(&FAKE));
        let titles: Vec<String> = (0..250).map(|i| i.to_string()).collect();
        media.set_list("Queue", titles.iter().map(|t| Item::new(t, None)));
        let calls = take_calls();
        let Call::List { items: Some(items), .. } = &calls[0] else { panic!("{calls:?}") };
        assert_eq!(items.len(), MAX_ITEMS);
        assert_eq!(items[199].0, "199");
        drop(media);
    }

    #[test]
    fn commands_come_back_in_order() {
        let mut media = Session::with_api(Some(&FAKE));
        QUEUE.with(|q| {
            q.borrow_mut().extend([
                RawCommand { command: 2, seconds: 0.0, index: -1 },
                RawCommand { command: 0, seconds: 0.0, index: -1 },
                RawCommand { command: 99, seconds: 0.0, index: -1 },
                RawCommand { command: 6, seconds: 0.0, index: 4 },
                RawCommand { command: 5, seconds: 30.0, index: -1 },
            ])
        });
        assert_eq!(media.poll(), Some(Command::Pause));
        assert_eq!(media.poll(), Some(Command::SkipTo(4)));
        assert_eq!(media.poll(), Some(Command::Seek(30.0)));
        assert_eq!(media.poll(), None);

        // A runtime that only returns unknown commands cannot hold up the frame.
        QUEUE.with(|q| {
            q.borrow_mut().extend((0..MAX_SKIPPED + 1).map(|_| RawCommand { command: 0, seconds: 0.0, index: -1 }))
        });
        assert_eq!(media.poll(), None);
        assert_eq!(media.poll(), None);
        assert!(take_calls().is_empty());
    }

    #[test]
    fn audio_status_is_read_and_clamped() {
        assert!(!other_audio_playing_with(Some(&FAKE)));
        OTHER_AUDIO.with(|o| o.set(true));
        assert!(other_audio_playing_with(Some(&FAKE)));
        for (raw, expected) in [(0.25, 0.25), (1.5, 1.0), (-0.5, 0.0), (f32::NAN, 1.0)] {
            VOLUME.with(|v| v.set(raw));
            assert_eq!(music_volume_with(Some(&FAKE)), expected);
        }
    }
}
