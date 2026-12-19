//! Interface sounds: short stereo sounds synthesized here (see `synth.rs`)
//! and played through raylib's audio device, so apps ship no sound files.
//!
//! They are warm, mid-range and tactile, like a game console's: felt-mallet
//! marimbas, wooden taps, rounded bubbles and button thocks in one pentatonic
//! scale, each placed left or right, in a small wooden room. [`Player::play_at`]
//! also pans a whole sound, so it can come from where the focus is on the screen.
//!
//! [`Player`] can also stream one looping background music track from memory
//! ([`Player::play_music`], [`Player::set_music_volume`], [`Player::stop_music`])
//! on the same audio device and background thread, so music and interface
//! sounds never race on `InitAudioDevice` / `CloseAudioDevice`.
//!
//! On native platforms the device opens on demand and closes again once any
//! music has stopped and the last sound has finished plus `IDLE_SECONDS` in
//! quiet, so an idle launcher runs no mixing thread and leaves the codec and
//! its amplifier off. On the web (`emscripten`), call [`Player::unlock`] inside
//! a user gesture; once opened, the device stays open so short sounds are not
//! dropped by a re-created suspended `AudioContext`.
//! On Gizlet OS the sounds play through ALSA's default device at the system
//! volume.

use raylib_sys as ffi;
use std::borrow::Cow;
use std::ffi::CString;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sfx {
    /// The focus moved: a crisp, warm wooden tap.
    Move,
    /// Something was chosen: two warm marimba notes rising a fourth.
    Confirm,
    /// Going back: two rounded notes falling.
    Back,
    /// The volume was set: one full mid-range bubble, played at the new level.
    Volume,
    /// A panel, menu or page opened: a rising bubble and warm marimba with soft air.
    Open,
    /// A panel, menu or page closed: the same falling into a soft wooden settle.
    Close,
    /// A switch turned on: two woody taps snapping upward.
    On,
    /// A switch turned off: two woody taps snapping downward.
    Off,
    /// Nothing more that way: a cushioned low-mid knock.
    Edge,
    /// A tab or section changed, as with L and R: a brisk flick and wooden fifth.
    Tab,
    /// A game or app is starting: a warm rising chord over a soft bass cushion.
    Launch,
}

impl Sfx {
    /// Every sound, in the order they are declared.
    pub const ALL: [Sfx; 11] = [
        Sfx::Move,
        Sfx::Confirm,
        Sfx::Back,
        Sfx::Volume,
        Sfx::Open,
        Sfx::Close,
        Sfx::On,
        Sfx::Off,
        Sfx::Edge,
        Sfx::Tab,
        Sfx::Launch,
    ];

    /// Its name, in lowercase: for files and logs.
    pub fn name(self) -> &'static str {
        match self {
            Sfx::Move => "move",
            Sfx::Confirm => "confirm",
            Sfx::Back => "back",
            Sfx::Volume => "volume",
            Sfx::Open => "open",
            Sfx::Close => "close",
            Sfx::On => "on",
            Sfx::Off => "off",
            Sfx::Edge => "edge",
            Sfx::Tab => "tab",
            Sfx::Launch => "launch",
        }
    }
}

pub const RATE: u32 = 44_100;
/// Every sound has two channels, left and right, interleaved.
pub const CHANNELS: u32 = 2;
/// Seconds without a sound after the last one ends (and with no music active)
/// before the native device is closed. Kept short enough that handheld codecs
/// power down within a second of the last UI click, while long enough to
/// outlast rapid button presses without reopening ALSA.
#[cfg(not(target_os = "emscripten"))]
const IDLE_SECONDS: f64 = 0.6;
/// How often the native audio thread refills an active music stream's buffers.
#[cfg(not(target_os = "emscripten"))]
const MUSIC_POLL_MS: u64 = 20;
/// Seconds before opening a device that failed to open is tried again.
const RETRY_SECONDS: f64 = 30.0;

fn clamp_gain(gain: f32) -> f32 {
    if gain.is_finite() {
        gain.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Normalizes a raylib file extension (`".mp3"` or `"mp3"` → `".mp3"`), rejecting
/// empty strings, bare `"."`, and interior NUL bytes.
fn normalize_file_type(file_type: &str) -> Option<CString> {
    if file_type.is_empty() || file_type == "." || file_type.bytes().any(|b| b == 0) {
        return None;
    }
    if file_type.starts_with('.') {
        CString::new(file_type).ok()
    } else {
        CString::new(format!(".{file_type}")).ok()
    }
}

/// Immutable, address-stable backing bytes for a raylib memory music stream.
/// Static slices stay zero-copy; owned buffers live in an `Arc` so moving the
/// handle never invalidates raw pointers held by raylib's decoders.
enum MusicBytes {
    Static(&'static [u8]),
    Owned(Arc<[u8]>),
}

impl From<Cow<'static, [u8]>> for MusicBytes {
    fn from(data: Cow<'static, [u8]>) -> Self {
        match data {
            Cow::Borrowed(s) => Self::Static(s),
            Cow::Owned(v) => Self::Owned(Arc::from(v)),
        }
    }
}

impl MusicBytes {
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Static(s) => s,
            Self::Owned(a) => a,
        }
    }
}

struct ActiveMusic<M> {
    handle: M,
    /// Kept alive until `handle` is explicitly unloaded; raylib's memory
    /// decoders (`drmp3`, `stb_vorbis`, `drwav`) borrow this buffer without copying.
    data: MusicBytes,
}

/// The sound as interleaved 16-bit stereo samples at [`RATE`], starting and
/// ending at silence.
pub fn samples(sfx: Sfx) -> Vec<i16> {
    super::synth::render(sfx)
}

/// How long `samples` lasts, in seconds.
#[cfg(any(not(target_os = "emscripten"), test))]
fn seconds(samples: &[i16]) -> f64 {
    samples.len() as f64 / f64::from(CHANNELS) / f64::from(RATE)
}

/// Plays [`Sfx`] on raylib's audio device, which it opens and closes as needed.
///
/// On native platforms, audio device open/close and playback run on a dedicated
/// background thread so ALSA / miniaudio initialization (~85 ms on handhelds)
/// and idle shutdown (~10 ms) never stall the render loop. On the web, audio
/// runs directly on the main thread.
#[cfg(not(target_os = "emscripten"))]
#[derive(Default)]
pub struct Player {
    worker: Option<AudioWorker>,
    paused: bool,
    shut_down: bool,
}

#[cfg(not(target_os = "emscripten"))]
enum AudioCmd {
    /// A sound, its gain and its pan.
    Play(Sfx, f32, f32),
    /// Replace any active background track with a new looping stream at `gain`.
    PlayMusic {
        file_type: CString,
        data: MusicBytes,
        gain: f32,
    },
    SetMusicVolume(f32),
    StopMusic,
    Release(std::sync::mpsc::Sender<()>),
    Shutdown,
}

#[cfg(not(target_os = "emscripten"))]
trait AudioBackend: Send + 'static {
    type Sound: Copy;
    type Music: Copy;
    fn is_device_ready(&mut self) -> bool;
    fn init_device(&mut self);
    fn close_device(&mut self);
    /// Loads interleaved stereo samples.
    fn load_sound(&mut self, data: &[i16]) -> Self::Sound;
    fn unload_sound(&mut self, sound: Self::Sound);
    fn play_sound(&mut self, sound: Self::Sound, gain: f32, pan: f32);
    /// Loads and starts a looping music stream borrowing `data` until `unload_music`.
    fn load_music(&mut self, file_type: &std::ffi::CStr, data: &[u8], gain: f32) -> Option<Self::Music>;
    fn set_music_volume(&mut self, music: Self::Music, gain: f32);
    fn update_music(&mut self, music: Self::Music);
    fn unload_music(&mut self, music: Self::Music);
}

/// A raylib wave over interleaved stereo `data`, which raylib copies when it loads it.
fn wave(data: &[i16]) -> ffi::Wave {
    ffi::Wave {
        frameCount: (data.len() / CHANNELS as usize) as u32,
        sampleRate: RATE,
        sampleSize: 16,
        channels: CHANNELS,
        data: data.as_ptr() as *mut std::ffi::c_void,
    }
}

/// Plays `sound` at `gain` (0–1), panned to `pan` (-1 left, 0 middle, 1 right).
///
/// raylib 6 takes the pan in this same range, 0 centered (raylib.h:
/// `SetSoundPan ... (-1.0 left, 0.0 center, 1.0 right)`), and so do both
/// raylibs in Gizlet runtime 1 (6.0 and 6.2). raylib 5 used 0..1 with 0.5
/// centered; rayui does not link raylib 5, so the value passes through as is.
fn play_raylib(sound: ffi::Sound, gain: f32, pan: f32) {
    unsafe {
        ffi::SetSoundVolume(sound, gain.clamp(0.0, 1.0));
        ffi::SetSoundPan(sound, pan.clamp(-1.0, 1.0));
        ffi::PlaySound(sound);
    }
}

fn load_music_raylib(file_type: &std::ffi::CStr, data: &[u8], gain: f32) -> Option<ffi::Music> {
    let len = i32::try_from(data.len()).ok().filter(|&n| n > 0)?;
    unsafe {
        let mut music = ffi::LoadMusicStreamFromMemory(file_type.as_ptr(), data.as_ptr(), len);
        if !ffi::IsMusicValid(music) {
            return None;
        }
        music.looping = true;
        ffi::SetMusicVolume(music, clamp_gain(gain));
        ffi::PlayMusicStream(music);
        ffi::UpdateMusicStream(music);
        Some(music)
    }
}

fn unload_music_raylib(music: ffi::Music) {
    unsafe {
        ffi::UnloadMusicStream(music);
    }
}

#[cfg(not(target_os = "emscripten"))]
struct RaylibAudio;

#[cfg(not(target_os = "emscripten"))]
impl AudioBackend for RaylibAudio {
    type Sound = ffi::Sound;
    type Music = ffi::Music;

    fn is_device_ready(&mut self) -> bool {
        unsafe { ffi::IsAudioDeviceReady() }
    }

    fn init_device(&mut self) {
        unsafe { ffi::InitAudioDevice() };
    }

    fn close_device(&mut self) {
        unsafe { ffi::CloseAudioDevice() };
    }

    fn load_sound(&mut self, data: &[i16]) -> ffi::Sound {
        unsafe { ffi::LoadSoundFromWave(wave(data)) }
    }

    fn unload_sound(&mut self, sound: ffi::Sound) {
        unsafe {
            ffi::StopSound(sound);
            ffi::UnloadSound(sound);
        }
    }

    fn play_sound(&mut self, sound: ffi::Sound, gain: f32, pan: f32) {
        play_raylib(sound, gain, pan);
    }

    fn load_music(&mut self, file_type: &std::ffi::CStr, data: &[u8], gain: f32) -> Option<ffi::Music> {
        load_music_raylib(file_type, data, gain)
    }

    fn set_music_volume(&mut self, music: ffi::Music, gain: f32) {
        unsafe { ffi::SetMusicVolume(music, clamp_gain(gain)) };
    }

    fn update_music(&mut self, music: ffi::Music) {
        unsafe { ffi::UpdateMusicStream(music) };
    }

    fn unload_music(&mut self, music: ffi::Music) {
        unload_music_raylib(music);
    }
}

#[cfg(not(target_os = "emscripten"))]
struct AudioWorker {
    tx: std::sync::mpsc::Sender<AudioCmd>,
    abort_init: std::sync::Arc<std::sync::atomic::AtomicBool>,
    audio_open: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

#[cfg(not(target_os = "emscripten"))]
impl AudioWorker {
    fn spawn() -> Option<AudioWorker> {
        Self::spawn_with(RaylibAudio)
    }

    fn spawn_with<B: AudioBackend>(backend: B) -> Option<AudioWorker> {
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;
        let (tx, rx) = std::sync::mpsc::channel();
        let abort_init = Arc::new(AtomicBool::new(false));
        let audio_open = Arc::new(AtomicBool::new(false));
        let a = Arc::clone(&abort_init);
        let o = Arc::clone(&audio_open);
        let handle = std::thread::Builder::new()
            .name("rayui-audio".into())
            .spawn(move || audio_thread(rx, a, o, backend))
            .ok()?;
        Some(AudioWorker { tx, abort_init, audio_open, handle: Some(handle) })
    }
}

#[cfg(not(target_os = "emscripten"))]
fn audio_thread<B: AudioBackend>(
    rx: std::sync::mpsc::Receiver<AudioCmd>,
    abort_init: std::sync::Arc<std::sync::atomic::AtomicBool>,
    audio_open: std::sync::Arc<std::sync::atomic::AtomicBool>,
    mut backend: B,
) {
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::{Duration, Instant};

    let mut sounds: Vec<B::Sound> = Vec::new();
    let mut music: Option<ActiveMusic<B::Music>> = None;
    let mut owned_device = false;
    let mut retry_at: Option<Instant> = None;
    let cached: Vec<Vec<i16>> = Sfx::ALL.into_iter().map(samples).collect();
    let lengths: Vec<Duration> = cached.iter().map(|s| Duration::from_secs_f64(seconds(s))).collect();
    // When the sounds played so far have all finished.
    let mut quiet_at = Instant::now();
    let mut last_music_update = Instant::now();
    let idle = Duration::from_secs_f64(IDLE_SECONDS);
    let music_poll = Duration::from_millis(MUSIC_POLL_MS);
    let retry = Duration::from_secs_f64(RETRY_SECONDS);

    let stop_active = |backend: &mut B, active: ActiveMusic<B::Music>| {
        // Unload raylib's stream before dropping the borrowed backing bytes.
        backend.unload_music(active.handle);
        drop(active.data);
    };

    let close =
        |backend: &mut B, sounds: &mut Vec<B::Sound>, music: &mut Option<ActiveMusic<B::Music>>, owned: &mut bool| {
            if let Some(active) = music.take() {
                stop_active(backend, active);
            }
            if sounds.is_empty() && !*owned {
                return;
            }
            for sound in sounds.drain(..) {
                backend.unload_sound(sound);
            }
            if *owned {
                backend.close_device();
            }
            *owned = false;
            audio_open.store(false, Ordering::Release);
        };

    enum Open {
        Ready,
        Unavailable,
        Abort,
    }

    let ensure_open = |backend: &mut B,
                       sounds: &mut Vec<B::Sound>,
                       music: &mut Option<ActiveMusic<B::Music>>,
                       owned: &mut bool,
                       retry_at: &mut Option<Instant>|
     -> Open {
        if !sounds.is_empty() {
            return Open::Ready;
        }
        if retry_at.is_some_and(|at| Instant::now() < at) {
            return Open::Unavailable;
        }
        let already_ready = backend.is_device_ready();
        if !already_ready {
            if abort_init.load(Ordering::Acquire) {
                return Open::Abort;
            }
            backend.init_device();
        }
        if !backend.is_device_ready() {
            *retry_at = Some(Instant::now() + retry);
            return Open::Unavailable;
        }
        *owned = !already_ready;
        if abort_init.load(Ordering::Acquire) {
            close(backend, sounds, music, owned);
            return Open::Abort;
        }
        *retry_at = None;
        for data in &cached {
            sounds.push(backend.load_sound(data));
        }
        audio_open.store(true, Ordering::Release);
        Open::Ready
    };

    loop {
        if abort_init.load(Ordering::Acquire) {
            break;
        }
        let cmd = if let Some(ref active) = music {
            let wait = music_poll.saturating_sub(last_music_update.elapsed());
            match rx.recv_timeout(wait) {
                Ok(cmd) => cmd,
                Err(RecvTimeoutError::Timeout) => {
                    backend.update_music(active.handle);
                    last_music_update = Instant::now();
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else if !sounds.is_empty() || owned_device {
            match rx.recv_timeout(quiet_at.saturating_duration_since(Instant::now()) + idle) {
                Ok(cmd) => cmd,
                Err(RecvTimeoutError::Timeout) => {
                    close(&mut backend, &mut sounds, &mut music, &mut owned_device);
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(cmd) => cmd,
                Err(_) => break,
            }
        };
        match cmd {
            AudioCmd::Shutdown => break,
            AudioCmd::Release(ack_tx) => {
                close(&mut backend, &mut sounds, &mut music, &mut owned_device);
                retry_at = None;
                let _ = ack_tx.send(());
            }
            AudioCmd::Play(sfx, gain, pan) => {
                if abort_init.load(Ordering::Acquire) {
                    break;
                }
                match ensure_open(&mut backend, &mut sounds, &mut music, &mut owned_device, &mut retry_at) {
                    Open::Ready => {}
                    Open::Unavailable => continue,
                    Open::Abort => break,
                }
                let i = sfx as usize;
                backend.play_sound(sounds[i], gain, pan);
                quiet_at = quiet_at.max(Instant::now() + lengths[i]);
            }
            AudioCmd::PlayMusic { file_type, data, gain } => {
                if abort_init.load(Ordering::Acquire) {
                    break;
                }
                match ensure_open(&mut backend, &mut sounds, &mut music, &mut owned_device, &mut retry_at) {
                    Open::Ready => {}
                    Open::Unavailable => continue,
                    Open::Abort => break,
                }
                if let Some(old) = music.take() {
                    stop_active(&mut backend, old);
                }
                if let Some(handle) = backend.load_music(&file_type, data.as_slice(), gain) {
                    music = Some(ActiveMusic { handle, data });
                    last_music_update = Instant::now();
                } else {
                    quiet_at = quiet_at.max(Instant::now());
                }
            }
            AudioCmd::SetMusicVolume(gain) => {
                if let Some(ref active) = music {
                    backend.set_music_volume(active.handle, gain);
                }
            }
            AudioCmd::StopMusic => {
                if let Some(old) = music.take() {
                    stop_active(&mut backend, old);
                    quiet_at = quiet_at.max(Instant::now());
                }
            }
        }
        // Keep streaming during steady bursts of commands (such as volume fades).
        if let Some(ref active) = music {
            if last_music_update.elapsed() >= music_poll {
                backend.update_music(active.handle);
                last_music_update = Instant::now();
            }
        }
    }
    close(&mut backend, &mut sounds, &mut music, &mut owned_device);
}

#[cfg(not(target_os = "emscripten"))]
impl Player {
    /// Plays `sfx` at `gain` (0–1), in the middle; `now` is the time in seconds.
    pub fn play(&mut self, sfx: Sfx, gain: f32, now: f64) {
        self.play_at(sfx, gain, 0.0, now);
    }

    /// Plays `sfx` at `gain` (0–1), panned to `pan`: -1 left, 0 the middle, 1
    /// right, so it can come from where the focus is on the screen.
    pub fn play_at(&mut self, sfx: Sfx, gain: f32, pan: f32, _now: f64) {
        if self.shut_down || self.paused {
            return;
        }
        if self.worker.is_none() {
            self.worker = AudioWorker::spawn();
        }
        if let Some(w) = &self.worker {
            let _ = w.tx.send(AudioCmd::Play(sfx, gain, pan));
        }
    }

    /// Starts (or replaces) a looping background music track decoded from `data`
    /// (such as `".mp3"`, `".ogg"` or `".wav"`) at `gain` (0–1). The device stays
    /// open until [`Player::stop_music`], [`Player::set_paused`] or shutdown.
    pub fn play_music(&mut self, file_type: &str, data: impl Into<Cow<'static, [u8]>>, gain: f32, _now: f64) {
        if self.shut_down || self.paused {
            return;
        }
        let Some(file_type) = normalize_file_type(file_type) else {
            return;
        };
        let data = data.into();
        if data.is_empty() || i32::try_from(data.len()).is_err() {
            return;
        }
        if self.worker.is_none() {
            self.worker = AudioWorker::spawn();
        }
        if let Some(w) = &self.worker {
            let _ = w.tx.send(AudioCmd::PlayMusic { file_type, data: data.into(), gain: clamp_gain(gain) });
        }
    }

    /// Sets the volume (`0–1`) of the currently playing background music track.
    pub fn set_music_volume(&mut self, gain: f32) {
        if self.shut_down || self.paused {
            return;
        }
        if let Some(w) = &self.worker {
            let _ = w.tx.send(AudioCmd::SetMusicVolume(clamp_gain(gain)));
        }
    }

    /// Stops and unloads the active background music track, allowing the native
    /// audio device to close again after the idle timeout.
    pub fn stop_music(&mut self) {
        if self.shut_down {
            return;
        }
        if let Some(w) = &self.worker {
            let _ = w.tx.send(AudioCmd::StopMusic);
        }
    }

    /// No-op on native platforms; on the web, call inside a user gesture handler
    /// to open WebAudio synchronously.
    pub fn unlock(&mut self, _now: f64) {}

    /// Advances active music streams and handles idle shutdown (both run on the
    /// background audio thread on native platforms).
    pub fn tick(&mut self, _now: f64) {}

    /// Temporarily pauses audio playback (both interface sounds and any active
    /// background music) and synchronously closes any open audio device so
    /// another tool or process can acquire the PCM device exclusively. When
    /// `paused` is `false`, future [`Player::play`] or [`Player::play_music`]
    /// calls reopen the device on demand.
    pub fn set_paused(&mut self, paused: bool) {
        if self.shut_down || self.paused == paused {
            return;
        }
        self.paused = paused;
        if paused {
            if let Some(w) = &self.worker {
                let (ack_tx, ack_rx) = std::sync::mpsc::channel();
                if w.tx.send(AudioCmd::Release(ack_tx)).is_ok() {
                    let _ = ack_rx.recv_timeout(std::time::Duration::from_secs(2));
                }
            }
        }
    }

    /// Shuts down the audio worker without blocking on an in-flight
    /// `InitAudioDevice()` call (e.g. right before exiting to launch a game).
    /// When the audio device is already open, closes it cleanly so the next
    /// process can acquire the PCM device immediately. Further [`Player::play`]
    /// calls on this player are ignored so no second worker can race with an
    /// in-flight teardown.
    pub fn shutdown_fast(&mut self) {
        use std::sync::atomic::Ordering;
        self.shut_down = true;
        if let Some(mut w) = self.worker.take() {
            w.abort_init.store(true, Ordering::Release);
            let _ = w.tx.send(AudioCmd::Shutdown);
            if w.audio_open.load(Ordering::Acquire) {
                if let Some(handle) = w.handle.take() {
                    let _ = handle.join();
                }
            }
        }
    }
}

#[cfg(not(target_os = "emscripten"))]
impl Drop for Player {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering;
        if let Some(mut w) = self.worker.take() {
            w.abort_init.store(true, Ordering::Release);
            let _ = w.tx.send(AudioCmd::Shutdown);
            if let Some(handle) = w.handle.take() {
                let _ = handle.join();
            }
        }
    }
}

/// Plays [`Sfx`] and optional looping background music on raylib's audio device.
/// Once opened on the web, the device stays open until paused or shut down so
/// short UI sounds do not suffer from re-creating a suspended `AudioContext`.
#[cfg(target_os = "emscripten")]
#[derive(Default)]
pub struct Player {
    /// One loaded sound per [`Sfx::ALL`] while the device is open.
    sounds: Vec<ffi::Sound>,
    /// Active looping background music stream and its borrowed backing bytes.
    music: Option<ActiveMusic<ffi::Music>>,
    /// Every sound's samples, made the first time the device opens.
    cached: Vec<Vec<i16>>,
    /// True when this player called `InitAudioDevice` itself.
    owned_device: bool,
    /// When opening may be tried again after a failure.
    retry_at: Option<f64>,
    paused: bool,
    shut_down: bool,
}

#[cfg(target_os = "emscripten")]
impl Player {
    /// Plays `sfx` at `gain` (0–1), in the middle; `now` is the time in seconds.
    pub fn play(&mut self, sfx: Sfx, gain: f32, now: f64) {
        self.play_at(sfx, gain, 0.0, now);
    }

    /// Plays `sfx` at `gain` (0–1), panned to `pan`: -1 left, 0 the middle, 1
    /// right, so it can come from where the focus is on the screen.
    pub fn play_at(&mut self, sfx: Sfx, gain: f32, pan: f32, now: f64) {
        if self.shut_down || self.paused {
            return;
        }
        if self.sounds.is_empty() && !self.open(now) {
            return;
        }
        play_raylib(self.sounds[sfx as usize], gain, pan);
    }

    /// Starts (or replaces) a looping background music track decoded from `data`
    /// (such as `".mp3"`, `".ogg"` or `".wav"`) at `gain` (0–1). Call
    /// [`Player::tick`] each frame to keep the stream fed on the web.
    pub fn play_music(&mut self, file_type: &str, data: impl Into<Cow<'static, [u8]>>, gain: f32, now: f64) {
        if self.shut_down || self.paused {
            return;
        }
        let Some(file_type) = normalize_file_type(file_type) else {
            return;
        };
        let data: MusicBytes = data.into().into();
        if data.as_slice().is_empty() || i32::try_from(data.as_slice().len()).is_err() {
            return;
        }
        if self.sounds.is_empty() && !self.open(now) {
            return;
        }
        self.stop_music();
        if let Some(handle) = load_music_raylib(&file_type, data.as_slice(), gain) {
            self.music = Some(ActiveMusic { handle, data });
        }
    }

    /// Sets the volume (`0–1`) of the currently playing background music track.
    pub fn set_music_volume(&mut self, gain: f32) {
        if self.shut_down || self.paused {
            return;
        }
        if let Some(ref active) = self.music {
            unsafe { ffi::SetMusicVolume(active.handle, clamp_gain(gain)) };
        }
    }

    /// Stops and unloads the active background music track.
    pub fn stop_music(&mut self) {
        if let Some(active) = self.music.take() {
            unload_music_raylib(active.handle);
            drop(active.data);
        }
    }

    /// Opens the WebAudio device synchronously inside a user gesture handler.
    pub fn unlock(&mut self, now: f64) {
        if !self.shut_down && !self.paused && self.sounds.is_empty() {
            let _ = self.open(now);
        }
    }

    /// Keeps any active music stream fed. Unlike native platforms, the browser
    /// audio device is kept open once unlocked instead of closing when idle.
    pub fn tick(&mut self, _now: f64) {
        if let Some(ref active) = self.music {
            unsafe { ffi::UpdateMusicStream(active.handle) };
        }
    }

    /// Temporarily pauses audio playback and closes any open audio device.
    /// When `paused` is `false`, future [`Player::play`] or [`Player::play_music`]
    /// calls reopen the device on demand.
    pub fn set_paused(&mut self, paused: bool) {
        if self.shut_down || self.paused == paused {
            return;
        }
        self.paused = paused;
        if paused {
            self.close();
        }
    }

    /// Closes the audio device immediately and ignores further playback calls.
    pub fn shutdown_fast(&mut self) {
        self.shut_down = true;
        self.close();
    }

    fn open(&mut self, now: f64) -> bool {
        if self.retry_at.is_some_and(|at| now < at) {
            return false;
        }
        unsafe {
            let already_ready = ffi::IsAudioDeviceReady();
            if !already_ready {
                ffi::InitAudioDevice();
            }
            if !ffi::IsAudioDeviceReady() {
                self.retry_at = Some(now + RETRY_SECONDS);
                return false;
            }
            self.owned_device = !already_ready;
        }
        self.retry_at = None;
        if self.cached.is_empty() {
            self.cached = Sfx::ALL.into_iter().map(samples).collect();
        }
        for data in &self.cached {
            // raylib copies the samples into its own buffer.
            self.sounds.push(unsafe { ffi::LoadSoundFromWave(wave(data)) });
        }
        true
    }

    fn close(&mut self) {
        self.stop_music();
        if self.sounds.is_empty() && !self.owned_device {
            return;
        }
        unsafe {
            for sound in self.sounds.drain(..) {
                ffi::StopSound(sound);
                ffi::UnloadSound(sound);
            }
            if self.owned_device {
                ffi::CloseAudioDevice();
            }
        }
        self.owned_device = false;
    }
}

#[cfg(target_os = "emscripten")]
impl Drop for Player {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_has_its_place_in_all() {
        for (i, sfx) in Sfx::ALL.into_iter().enumerate() {
            assert_eq!(sfx as usize, i, "{sfx:?}");
        }
        let names: std::collections::HashSet<_> = Sfx::ALL.iter().map(|s| s.name()).collect();
        assert_eq!(names.len(), Sfx::ALL.len());
    }

    #[test]
    fn sounds_are_short_stereo_and_end_silent() {
        #[cfg(not(target_os = "emscripten"))]
        const {
            assert!(IDLE_SECONDS < 1.0, "the device powers down within a second of the last sound")
        };
        for sfx in Sfx::ALL {
            let s = samples(sfx);
            assert_eq!(s.len() % CHANNELS as usize, 0, "{sfx:?} has whole frames");
            let secs = seconds(&s);
            let longest = if sfx == Sfx::Launch { 1.3 } else { 0.7 };
            assert!((0.04..longest).contains(&secs), "{sfx:?} lasts {secs} s");
            assert!(s.iter().any(|&v| v.unsigned_abs() > 2000), "{sfx:?} is audible");
            assert!(s.iter().all(|&v| v > i16::MIN), "{sfx:?} does not clip");
            let (first, last) = (&s[..2], &s[s.len() - 2..]);
            assert!(
                first.iter().chain(last).all(|v| v.unsigned_abs() < 200),
                "{sfx:?} starts and ends without a click: {first:?} … {last:?}"
            );
        }
        let peak = |sfx| samples(sfx).iter().map(|v| v.unsigned_abs()).max().unwrap();
        for sfx in Sfx::ALL {
            assert!(peak(Sfx::Volume) >= peak(sfx), "the volume sound is the loudest, not {sfx:?}");
        }
        assert!(peak(Sfx::Move) < peak(Sfx::Confirm), "a step is quieter than a choice");
    }

    /// Voices placed left and right, and the room's reflections, which differ
    /// on either side, make the two channels differ.
    #[test]
    fn sounds_are_wide() {
        for sfx in Sfx::ALL {
            let s = samples(sfx);
            let (mut ll, mut rr, mut lr) = (0.0f64, 0.0f64, 0.0f64);
            for &[l, r] in s.as_chunks::<2>().0 {
                let (l, r) = (f64::from(l), f64::from(r));
                (ll, rr, lr) = (ll + l * l, rr + r * r, lr + l * r);
            }
            let correlation = lr / (ll * rr).sqrt();
            assert!(correlation < 0.995, "{sfx:?}: left and right are the same ({correlation})");
            assert!(correlation > 0.2, "{sfx:?}: left and right hardly agree ({correlation})");
        }
    }

    #[test]
    fn normalize_file_type_handles_dots_and_rejects_invalid() {
        assert_eq!(normalize_file_type(".mp3").as_deref(), Some(c".mp3"));
        assert_eq!(normalize_file_type("mp3").as_deref(), Some(c".mp3"));
        assert_eq!(normalize_file_type("ogg").as_deref(), Some(c".ogg"));
        assert_eq!(normalize_file_type(""), None);
        assert_eq!(normalize_file_type("."), None);
        assert_eq!(normalize_file_type("mp3\0"), None);
    }

    #[test]
    fn clamp_gain_rejects_non_finite_and_bounds_range() {
        assert_eq!(clamp_gain(0.5), 0.5);
        assert_eq!(clamp_gain(-1.0), 0.0);
        assert_eq!(clamp_gain(2.0), 1.0);
        assert_eq!(clamp_gain(f32::NAN), 0.0);
        assert_eq!(clamp_gain(f32::INFINITY), 0.0);
    }

    #[test]
    fn a_wave_is_stereo() {
        let s = samples(Sfx::Confirm);
        let w = wave(&s);
        assert_eq!((w.channels, w.sampleRate, w.sampleSize), (2, RATE, 16));
        assert_eq!(w.frameCount as usize * 2, s.len());
    }

    #[cfg(not(target_os = "emscripten"))]
    mod native {
        use super::*;
        use std::sync::atomic::Ordering;
        use std::sync::{Arc, Condvar, Mutex};
        use std::time::Duration;

        #[derive(Default)]
        struct MockState {
            device_ready: bool,
            external_ready: bool,
            init_calls: usize,
            close_calls: usize,
            loaded_sounds: usize,
            unloaded_sounds: usize,
            plays: Vec<(usize, f32, f32)>,
            music_loads: Vec<(String, usize, f32)>,
            music_volumes: Vec<(usize, f32)>,
            music_updates: usize,
            music_unloads: Vec<usize>,
            reject_music: bool,
            next_id: usize,
            in_init: bool,
            init_gate: Option<Arc<(Mutex<bool>, Condvar)>>,
        }

        #[derive(Clone, Default)]
        struct MockAudio {
            shared: Arc<(Mutex<MockState>, Condvar)>,
        }

        impl MockAudio {
            fn with_external_ready() -> Self {
                let mock = Self::default();
                mock.shared.0.lock().unwrap().external_ready = true;
                mock
            }

            fn with_init_gate(gate: Arc<(Mutex<bool>, Condvar)>) -> Self {
                let mock = Self::default();
                mock.shared.0.lock().unwrap().init_gate = Some(gate);
                mock
            }

            fn wait_until(&self, mut pred: impl FnMut(&MockState) -> bool) {
                let (lock, cvar) = &*self.shared;
                let guard = lock.lock().unwrap();
                let (guard, timeout) = cvar.wait_timeout_while(guard, Duration::from_secs(2), |s| !pred(s)).unwrap();
                assert!(!timeout.timed_out(), "timed out waiting for mock audio state");
                drop(guard);
            }

            fn snapshot<T>(&self, f: impl FnOnce(&MockState) -> T) -> T {
                f(&self.shared.0.lock().unwrap())
            }
        }

        impl AudioBackend for MockAudio {
            type Sound = usize;
            type Music = usize;

            fn is_device_ready(&mut self) -> bool {
                let s = self.shared.0.lock().unwrap();
                s.device_ready || s.external_ready
            }

            fn init_device(&mut self) {
                let gate = {
                    let (lock, cvar) = &*self.shared;
                    let mut s = lock.lock().unwrap();
                    s.in_init = true;
                    cvar.notify_all();
                    s.init_gate.clone()
                };
                if let Some(gate) = gate {
                    let (lock, cvar) = &*gate;
                    let guard = lock.lock().unwrap();
                    let (guard, timeout) =
                        cvar.wait_timeout_while(guard, Duration::from_secs(2), |open| !*open).unwrap();
                    drop(guard);
                    assert!(!timeout.timed_out(), "timed out waiting on mock init gate");
                }
                let (lock, cvar) = &*self.shared;
                let mut s = lock.lock().unwrap();
                s.in_init = false;
                s.device_ready = true;
                s.init_calls += 1;
                cvar.notify_all();
            }

            fn close_device(&mut self) {
                let (lock, cvar) = &*self.shared;
                let mut s = lock.lock().unwrap();
                s.device_ready = false;
                s.close_calls += 1;
                cvar.notify_all();
            }

            fn load_sound(&mut self, _data: &[i16]) -> usize {
                let (lock, cvar) = &*self.shared;
                let mut s = lock.lock().unwrap();
                s.next_id += 1;
                s.loaded_sounds += 1;
                let id = s.next_id;
                cvar.notify_all();
                id
            }

            fn unload_sound(&mut self, _sound: usize) {
                let (lock, cvar) = &*self.shared;
                let mut s = lock.lock().unwrap();
                s.unloaded_sounds += 1;
                cvar.notify_all();
            }

            fn play_sound(&mut self, sound: usize, gain: f32, pan: f32) {
                let (lock, cvar) = &*self.shared;
                let mut s = lock.lock().unwrap();
                s.plays.push((sound, gain, pan));
                cvar.notify_all();
            }

            fn load_music(&mut self, file_type: &std::ffi::CStr, data: &[u8], gain: f32) -> Option<usize> {
                let (lock, cvar) = &*self.shared;
                let mut s = lock.lock().unwrap();
                s.music_loads.push((file_type.to_string_lossy().into_owned(), data.len(), gain));
                if s.reject_music {
                    cvar.notify_all();
                    return None;
                }
                s.next_id += 1;
                let id = s.next_id;
                cvar.notify_all();
                Some(id)
            }

            fn set_music_volume(&mut self, music: usize, gain: f32) {
                let (lock, cvar) = &*self.shared;
                let mut s = lock.lock().unwrap();
                s.music_volumes.push((music, gain));
                cvar.notify_all();
            }

            fn update_music(&mut self, _music: usize) {
                let (lock, cvar) = &*self.shared;
                let mut s = lock.lock().unwrap();
                s.music_updates += 1;
                cvar.notify_all();
            }

            fn unload_music(&mut self, music: usize) {
                let (lock, cvar) = &*self.shared;
                let mut s = lock.lock().unwrap();
                s.music_unloads.push(music);
                cvar.notify_all();
            }
        }

        #[test]
        fn play_at_passes_the_pan_and_play_plays_in_the_middle() {
            let mock = MockAudio::default();
            let mut player = Player { worker: AudioWorker::spawn_with(mock.clone()), ..Player::default() };
            player.play_at(Sfx::Tab, 0.5, -0.7, 0.0);
            player.play(Sfx::Move, 0.4, 0.1);
            mock.wait_until(|s| s.plays.len() == 2);
            mock.snapshot(|s| {
                // Sounds load in the order of Sfx::ALL, from 1.
                assert_eq!(s.plays[0], (Sfx::Tab as usize + 1, 0.5, -0.7));
                assert_eq!(s.plays[1], (Sfx::Move as usize + 1, 0.4, 0.0));
            });
        }

        #[test]
        fn paused_prevents_spawning_and_shutdown_locks_out_set_paused() {
            let mut player = Player::default();
            player.set_paused(true);
            assert!(player.paused);
            player.set_paused(true);
            player.play(Sfx::Move, 0.6, 0.0);
            assert!(player.worker.is_none(), "paused player must not spawn audio worker");

            player.set_paused(false);
            assert!(!player.paused);
            player.set_paused(false);

            player.shutdown_fast();
            assert!(player.shut_down);
            player.set_paused(true);
            assert!(!player.paused, "set_paused is a no-op after shutdown_fast");
            player.play(Sfx::Confirm, 0.6, 0.1);
            assert!(player.worker.is_none(), "shut down player must not spawn worker");
        }

        #[test]
        fn set_paused_closes_device_synchronously_and_resumes_on_unpause() {
            let mock = MockAudio::default();
            let mut player = Player { worker: AudioWorker::spawn_with(mock.clone()), ..Player::default() };

            player.play(Sfx::Confirm, 0.75, 0.0);
            mock.wait_until(|s| s.plays.len() == 1);
            assert!(player.worker.as_ref().unwrap().audio_open.load(Ordering::Acquire));
            mock.snapshot(|s| {
                assert!(s.device_ready);
                assert_eq!(s.init_calls, 1);
                assert_eq!(s.loaded_sounds, Sfx::ALL.len());
            });

            player.set_paused(true);
            assert!(!player.worker.as_ref().unwrap().audio_open.load(Ordering::Acquire));
            mock.snapshot(|s| {
                assert!(!s.device_ready, "device must be closed before set_paused(true) returns");
                assert_eq!(s.close_calls, 1);
                assert_eq!(s.unloaded_sounds, Sfx::ALL.len());
            });

            // Idempotent pause and play while paused must not reopen or queue plays.
            player.set_paused(true);
            player.play(Sfx::Back, 0.5, 0.1);

            player.set_paused(false);
            mock.snapshot(|s| {
                assert!(!s.device_ready, "unpausing alone stays lazy until next play");
                assert_eq!(s.init_calls, 1);
                assert_eq!(s.plays.len(), 1);
            });

            player.play(Sfx::Back, 0.5, 0.2);
            mock.wait_until(|s| s.plays.len() == 2);
            mock.snapshot(|s| {
                assert!(s.device_ready);
                assert_eq!(s.init_calls, 2);
                assert_eq!(s.plays.len(), 2);
            });

            player.set_paused(true);
            mock.snapshot(|s| {
                assert!(!s.device_ready);
                assert_eq!(s.close_calls, 2);
            });

            player.shutdown_fast();
            assert!(player.worker.is_none());
            player.set_paused(false);
            player.play(Sfx::Move, 0.6, 0.3);
            assert!(player.worker.is_none());
            mock.snapshot(|s| {
                assert_eq!(s.init_calls, 2);
                assert_eq!(s.plays.len(), 2);
            });
        }

        #[test]
        fn set_paused_waits_for_in_flight_init_and_closes_device() {
            let gate = Arc::new((Mutex::new(false), Condvar::new()));
            let mock = MockAudio::with_init_gate(Arc::clone(&gate));
            let mut player = Player { worker: AudioWorker::spawn_with(mock.clone()), ..Player::default() };

            player.play(Sfx::Move, 0.6, 0.0);
            mock.wait_until(|s| s.in_init);

            let (started_tx, started_rx) = std::sync::mpsc::channel();
            let handle = std::thread::spawn(move || {
                started_tx.send(()).unwrap();
                player.set_paused(true);
                player
            });

            started_rx.recv().unwrap();
            std::thread::sleep(Duration::from_millis(20));
            {
                let (lock, cvar) = &*gate;
                *lock.lock().unwrap() = true;
                cvar.notify_all();
            }

            let player = handle.join().unwrap();
            assert!(!player.worker.as_ref().unwrap().audio_open.load(Ordering::Acquire));
            mock.snapshot(|s| {
                assert_eq!(s.init_calls, 1);
                assert_eq!(s.close_calls, 1);
                assert!(!s.device_ready);
                assert_eq!(s.unloaded_sounds, Sfx::ALL.len());
            });
        }

        #[test]
        fn release_unloads_sounds_without_closing_external_device() {
            let mock = MockAudio::with_external_ready();
            let mut player = Player { worker: AudioWorker::spawn_with(mock.clone()), ..Player::default() };

            player.play(Sfx::Volume, 0.9, 0.0);
            mock.wait_until(|s| s.plays.len() == 1);

            player.set_paused(true);
            assert!(!player.worker.as_ref().unwrap().audio_open.load(Ordering::Acquire));
            mock.snapshot(|s| {
                assert_eq!(s.init_calls, 0);
                assert_eq!(s.close_calls, 0);
                assert_eq!(s.unloaded_sounds, Sfx::ALL.len());
            });
        }

        #[test]
        fn music_keeps_device_open_pumps_updates_and_closes_after_stop() {
            let mock = MockAudio::default();
            let mut player = Player { worker: AudioWorker::spawn_with(mock.clone()), ..Player::default() };

            // Invalid inputs are ignored without opening the device.
            player.play_music("", &[1, 2, 3][..], 0.3, 0.0);
            player.play_music("mp3", &[][..], 0.3, 0.0);
            player.play_music("mp3", &[1, 2, 3, 4][..], 0.25, 0.0);
            mock.wait_until(|s| s.music_loads.len() == 1);
            let first_id = Sfx::ALL.len() + 1;
            mock.snapshot(|s| {
                assert_eq!(s.init_calls, 1);
                assert_eq!(s.music_loads[0], (".mp3".into(), 4, 0.25));
                assert_eq!(s.close_calls, 0);
            });

            // Wait past IDLE_SECONDS: device must stay open and keep streaming.
            mock.wait_until(|s| s.music_updates >= 2);
            std::thread::sleep(Duration::from_millis(750));
            mock.snapshot(|s| {
                assert!(s.device_ready, "active music must keep the audio device open");
                assert_eq!(s.close_calls, 0);
            });

            // Volume changes clamp to 0..=1.
            player.set_music_volume(1.5);
            player.set_music_volume(f32::NAN);
            mock.wait_until(|s| s.music_volumes.len() == 2);
            mock.snapshot(|s| {
                assert_eq!(s.music_volumes, [(first_id, 1.0), (first_id, 0.0)]);
            });

            // Replacing the track unloads the old stream before loading the new one.
            player.play_music(".ogg", vec![9u8; 8], 0.4, 1.0);
            mock.wait_until(|s| s.music_loads.len() == 2);
            let second_id = first_id + 1;
            mock.snapshot(|s| {
                assert_eq!(s.music_unloads, [first_id]);
                assert_eq!(s.music_loads[1], (".ogg".into(), 8, 0.4));
            });

            // Stopping unloads the active stream; the idle timeout then closes the device.
            player.stop_music();
            mock.wait_until(|s| s.music_unloads.len() == 2);
            assert_eq!(mock.snapshot(|s| s.music_unloads.clone()), [first_id, second_id]);
            mock.wait_until(|s| !s.device_ready && s.close_calls == 1);
        }

        #[test]
        fn set_paused_unloads_active_music_synchronously() {
            let mock = MockAudio::default();
            let mut player = Player { worker: AudioWorker::spawn_with(mock.clone()), ..Player::default() };

            player.play_music(".mp3", &[1, 2, 3][..], 0.5, 0.0);
            mock.wait_until(|s| s.music_loads.len() == 1);
            player.set_paused(true);
            mock.snapshot(|s| {
                assert!(!s.device_ready);
                assert_eq!(s.music_unloads.len(), 1);
                assert_eq!(s.close_calls, 1);
            });

            // Music calls while paused or shut down are ignored.
            player.play_music(".mp3", &[4, 5][..], 0.5, 0.1);
            player.set_paused(false);
            player.shutdown_fast();
            player.play_music(".mp3", &[6, 7][..], 0.5, 0.2);
            assert!(player.worker.is_none());
            mock.snapshot(|s| assert_eq!(s.music_loads.len(), 1));
        }

        #[test]
        fn rejected_music_leaves_device_free_to_close_when_idle() {
            let mock = MockAudio::default();
            mock.shared.0.lock().unwrap().reject_music = true;
            let mut player = Player { worker: AudioWorker::spawn_with(mock.clone()), ..Player::default() };

            player.play_music(".mp3", &[0xff, 0x00][..], 0.5, 0.0);
            mock.wait_until(|s| s.music_loads.len() == 1);
            mock.wait_until(|s| !s.device_ready && s.close_calls == 1);
            mock.snapshot(|s| assert_eq!(s.music_unloads.len(), 0));
        }

        #[test]
        fn drop_while_paused_stops_worker_cleanly() {
            let mock = MockAudio::default();
            let mut player = Player { worker: AudioWorker::spawn_with(mock.clone()), ..Player::default() };

            player.play(Sfx::Confirm, 0.6, 0.0);
            mock.wait_until(|s| s.plays.len() == 1);
            player.set_paused(true);
            drop(player);

            mock.snapshot(|s| {
                assert!(!s.device_ready);
                assert_eq!(s.close_calls, 1);
            });
        }
    }
}
