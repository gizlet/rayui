//! Interface sounds: short stereo sounds synthesized here (see `synth.rs`)
//! and played through raylib's audio device, so apps ship no sound files.
//!
//! They are small, bright and musical, like a game console's: glass bells,
//! wooden taps and bubbles in one pentatonic scale, each placed left or
//! right, in a little room. [`Player::play_at`] also pans a whole sound, so
//! it can come from where the focus is on the screen.
//!
//! The device is opened for the first sound and closed again once the last
//! one has finished and [`IDLE_SECONDS`] more have passed in quiet, so an idle
//! launcher runs no mixing thread and leaves the codec and its amplifier off.
//! On Gizlet OS the sounds play through ALSA's default device at the system
//! volume.

use raylib_sys as ffi;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sfx {
    /// The focus moved: a small glass tick.
    Move,
    /// Something was chosen: two bells rising.
    Confirm,
    /// Going back: two notes falling.
    Back,
    /// The volume was set: one plain bubble, played at the new level.
    Volume,
    /// A panel, menu or page opened: a bubble rising with a rush of air.
    Open,
    /// A panel, menu or page closed: the same falling.
    Close,
    /// A switch turned on: two taps rising.
    On,
    /// A switch turned off: two taps falling.
    Off,
    /// Nothing more that way: a low knock.
    Edge,
    /// A tab or section changed, as with L and R: a flick and a tap.
    Tab,
    /// A game or app is starting: an arpeggio and a shimmer.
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
/// Seconds without a sound after the last one ends before the device is
/// closed. Kept short enough that handheld codecs power down within a second
/// of the last UI click, while long enough to outlast rapid button presses
/// without reopening ALSA.
const IDLE_SECONDS: f64 = 0.6;
/// Seconds before opening a device that failed to open is tried again.
const RETRY_SECONDS: f64 = 30.0;

/// The sound as interleaved 16-bit stereo samples at [`RATE`], starting and
/// ending at silence.
pub fn samples(sfx: Sfx) -> Vec<i16> {
    super::synth::render(sfx)
}

/// How long `samples` lasts, in seconds.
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
    Release(std::sync::mpsc::Sender<()>),
    Shutdown,
}

#[cfg(not(target_os = "emscripten"))]
trait AudioBackend: Send + 'static {
    type Sound: Copy;
    fn is_device_ready(&mut self) -> bool;
    fn init_device(&mut self);
    fn close_device(&mut self);
    /// Loads interleaved stereo samples.
    fn load_sound(&mut self, data: &[i16]) -> Self::Sound;
    fn unload_sound(&mut self, sound: Self::Sound);
    fn play_sound(&mut self, sound: Self::Sound, gain: f32, pan: f32);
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

#[cfg(not(target_os = "emscripten"))]
struct RaylibAudio;

#[cfg(not(target_os = "emscripten"))]
impl AudioBackend for RaylibAudio {
    type Sound = ffi::Sound;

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
    let mut owned_device = false;
    let mut retry_at: Option<Instant> = None;
    let cached: Vec<Vec<i16>> = Sfx::ALL.into_iter().map(samples).collect();
    let lengths: Vec<Duration> = cached.iter().map(|s| Duration::from_secs_f64(seconds(s))).collect();
    // When the sounds played so far have all finished.
    let mut quiet_at = Instant::now();
    let idle = Duration::from_secs_f64(IDLE_SECONDS);
    let retry = Duration::from_secs_f64(RETRY_SECONDS);

    let close = |backend: &mut B, sounds: &mut Vec<B::Sound>, owned: &mut bool| {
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

    loop {
        if abort_init.load(Ordering::Acquire) {
            break;
        }
        let cmd = if sounds.is_empty() {
            match rx.recv() {
                Ok(cmd) => cmd,
                Err(_) => break,
            }
        } else {
            match rx.recv_timeout(quiet_at.saturating_duration_since(Instant::now()) + idle) {
                Ok(cmd) => cmd,
                Err(RecvTimeoutError::Timeout) => {
                    close(&mut backend, &mut sounds, &mut owned_device);
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        };
        match cmd {
            AudioCmd::Shutdown => break,
            AudioCmd::Release(ack_tx) => {
                close(&mut backend, &mut sounds, &mut owned_device);
                retry_at = None;
                let _ = ack_tx.send(());
            }
            AudioCmd::Play(sfx, gain, pan) => {
                if abort_init.load(Ordering::Acquire) {
                    break;
                }
                if sounds.is_empty() {
                    if retry_at.is_some_and(|at| Instant::now() < at) {
                        continue;
                    }
                    let already_ready = backend.is_device_ready();
                    if !already_ready {
                        if abort_init.load(Ordering::Acquire) {
                            break;
                        }
                        backend.init_device();
                    }
                    if !backend.is_device_ready() {
                        retry_at = Some(Instant::now() + retry);
                        continue;
                    }
                    owned_device = !already_ready;
                    if abort_init.load(Ordering::Acquire) {
                        close(&mut backend, &mut sounds, &mut owned_device);
                        break;
                    }
                    retry_at = None;
                    for data in &cached {
                        sounds.push(backend.load_sound(data));
                    }
                    audio_open.store(true, Ordering::Release);
                }
                let i = sfx as usize;
                backend.play_sound(sounds[i], gain, pan);
                quiet_at = quiet_at.max(Instant::now() + lengths[i]);
            }
        }
    }
    close(&mut backend, &mut sounds, &mut owned_device);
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

    /// Closes the device once it has been quiet for a while (handled by the
    /// background audio thread on native platforms).
    pub fn tick(&mut self, _now: f64) {}

    /// Temporarily pauses UI sound playback and synchronously closes any open
    /// audio device so another tool or process can acquire the PCM device
    /// exclusively. When `paused` is `false`, future [`Player::play`] calls
    /// reopen the device on demand.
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

/// Plays [`Sfx`] on raylib's audio device, which it opens and closes as needed.
#[cfg(target_os = "emscripten")]
#[derive(Default)]
pub struct Player {
    /// One loaded sound per [`Sfx::ALL`] while the device is open.
    sounds: Vec<ffi::Sound>,
    /// Every sound's samples, made the first time the device opens.
    cached: Vec<Vec<i16>>,
    /// When the sounds played so far have all finished.
    quiet_at: f64,
    /// When opening may be tried again after a failure.
    retry_at: Option<f64>,
    paused: bool,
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
        if self.paused {
            return;
        }
        if self.sounds.is_empty() && !self.open(now) {
            return;
        }
        let i = sfx as usize;
        play_raylib(self.sounds[i], gain, pan);
        self.quiet_at = self.quiet_at.max(now + seconds(&self.cached[i]));
    }

    /// Closes the device once the last sound has finished and it has been quiet for a while.
    pub fn tick(&mut self, now: f64) {
        if !self.sounds.is_empty() && now - self.quiet_at >= IDLE_SECONDS {
            self.close();
        }
    }

    /// Temporarily pauses UI sound playback and closes any open audio device.
    /// When `paused` is `false`, future [`Player::play`] calls reopen the device
    /// on demand.
    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        if paused {
            self.close();
        }
    }

    /// Closes the audio device immediately.
    pub fn shutdown_fast(&mut self) {
        self.close();
    }

    fn open(&mut self, now: f64) -> bool {
        if self.retry_at.is_some_and(|at| now < at) {
            return false;
        }
        unsafe {
            ffi::InitAudioDevice();
            if !ffi::IsAudioDeviceReady() {
                self.retry_at = Some(now + RETRY_SECONDS);
                return false;
            }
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
        if self.sounds.is_empty() {
            return;
        }
        unsafe {
            for sound in self.sounds.drain(..) {
                ffi::StopSound(sound);
                ffi::UnloadSound(sound);
            }
            ffi::CloseAudioDevice();
        }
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
        const { assert!(IDLE_SECONDS < 1.0, "the device powers down within a second of the last sound") };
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
