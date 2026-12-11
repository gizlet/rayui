//! Interface sounds: short tones synthesized here and played through raylib's
//! audio device, so the launcher ships no sound files.
//!
//! The device is opened for the first sound and closed again after
//! [`IDLE_SECONDS`] of quiet, so an idle launcher runs no mixing thread and
//! leaves the codec and its amplifier off. On Gizlet OS the sounds play through
//! ALSA's default device at the system volume.

use raylib_sys as ffi;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sfx {
    /// The focus moved, or a choice or slider changed.
    Move,
    /// A page, menu or keyboard opened, or something was chosen or switched.
    Confirm,
    /// A page, menu or keyboard closed.
    Back,
    /// The volume was set: played at the new level.
    Volume,
}

impl Sfx {
    pub const ALL: [Sfx; 4] = [Sfx::Move, Sfx::Confirm, Sfx::Back, Sfx::Volume];

    /// The notes played in turn: frequency in Hz, seconds and loudness (0–1).
    fn notes(self) -> &'static [(f32, f32, f32)] {
        match self {
            Sfx::Move => &[(1568.0, 0.03, 0.2)],
            Sfx::Confirm => &[(1047.0, 0.04, 0.24), (1568.0, 0.07, 0.24)],
            Sfx::Back => &[(1319.0, 0.04, 0.22), (880.0, 0.07, 0.22)],
            Sfx::Volume => &[(988.0, 0.09, 0.5)],
        }
    }
}

pub const RATE: u32 = 44_100;
/// Seconds without a sound before the device is closed. Kept short enough that
/// handheld codecs power down within a second of the last UI click, while long
/// enough to outlast rapid button presses without reopening ALSA.
const IDLE_SECONDS: f64 = 0.6;
/// Seconds before opening a device that failed to open is tried again.
const RETRY_SECONDS: f64 = 30.0;

/// The sound as mono 16-bit samples at [`RATE`]: each note a sine with a soft
/// second harmonic, a quick attack and an exponential decay that ends at zero.
pub fn samples(sfx: Sfx) -> Vec<i16> {
    let mut out = Vec::new();
    for &(hz, seconds, gain) in sfx.notes() {
        let n = (seconds * RATE as f32) as usize;
        let attack = RATE as f32 * 0.002;
        let release = RATE as f32 * 0.004;
        for i in 0..n {
            let t = i as f32 / RATE as f32;
            let phase = std::f32::consts::TAU * hz * t;
            let tone = phase.sin() + 0.2 * (2.0 * phase).sin();
            let left = (n - i) as f32;
            let envelope = (i as f32 / attack).min(1.0) * (-5.0 * t / seconds).exp() * (left / release).min(1.0);
            out.push((tone / 1.2 * envelope * gain * i16::MAX as f32) as i16);
        }
    }
    out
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
    Play(Sfx, f32),
    Release(std::sync::mpsc::Sender<()>),
    Shutdown,
}

#[cfg(not(target_os = "emscripten"))]
trait AudioBackend: Send + 'static {
    type Sound: Copy;
    fn is_device_ready(&mut self) -> bool;
    fn init_device(&mut self);
    fn close_device(&mut self);
    fn load_sound(&mut self, data: &[i16]) -> Self::Sound;
    fn unload_sound(&mut self, sound: Self::Sound);
    fn play_sound(&mut self, sound: Self::Sound, gain: f32);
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
        let wave = ffi::Wave {
            frameCount: data.len() as u32,
            sampleRate: RATE,
            sampleSize: 16,
            channels: 1,
            data: data.as_ptr() as *mut std::ffi::c_void,
        };
        unsafe { ffi::LoadSoundFromWave(wave) }
    }

    fn unload_sound(&mut self, sound: ffi::Sound) {
        unsafe {
            ffi::StopSound(sound);
            ffi::UnloadSound(sound);
        }
    }

    fn play_sound(&mut self, sound: ffi::Sound, gain: f32) {
        unsafe {
            ffi::SetSoundVolume(sound, gain.clamp(0.0, 1.0));
            ffi::PlaySound(sound);
        }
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
            match rx.recv_timeout(idle) {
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
            AudioCmd::Play(sfx, gain) => {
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
                let i = Sfx::ALL.iter().position(|&s| s == sfx).unwrap_or(0);
                backend.play_sound(sounds[i], gain);
            }
        }
    }
    close(&mut backend, &mut sounds, &mut owned_device);
}

#[cfg(not(target_os = "emscripten"))]
impl Player {
    /// Plays `sfx` at `gain` (0–1); `now` is the time in seconds.
    pub fn play(&mut self, sfx: Sfx, gain: f32, _now: f64) {
        if self.shut_down || self.paused {
            return;
        }
        if self.worker.is_none() {
            self.worker = AudioWorker::spawn();
        }
        if let Some(w) = &self.worker {
            let _ = w.tx.send(AudioCmd::Play(sfx, gain));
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
    last_play: f64,
    /// When opening may be tried again after a failure.
    retry_at: Option<f64>,
    paused: bool,
}

#[cfg(target_os = "emscripten")]
impl Player {
    /// Plays `sfx` at `gain` (0–1); `now` is the time in seconds.
    pub fn play(&mut self, sfx: Sfx, gain: f32, now: f64) {
        if self.paused {
            return;
        }
        if self.sounds.is_empty() && !self.open(now) {
            return;
        }
        self.last_play = now;
        let i = Sfx::ALL.iter().position(|&s| s == sfx).unwrap_or(0);
        let sound = self.sounds[i];
        unsafe {
            ffi::SetSoundVolume(sound, gain.clamp(0.0, 1.0));
            ffi::PlaySound(sound);
        }
    }

    /// Closes the device once it has been quiet for a while.
    pub fn tick(&mut self, now: f64) {
        if !self.sounds.is_empty() && now - self.last_play >= IDLE_SECONDS {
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
        for sfx in Sfx::ALL {
            let mut data = samples(sfx);
            let wave = ffi::Wave {
                frameCount: data.len() as u32,
                sampleRate: RATE,
                sampleSize: 16,
                channels: 1,
                data: data.as_mut_ptr().cast(),
            };
            // raylib copies the samples into its own buffer.
            self.sounds.push(unsafe { ffi::LoadSoundFromWave(wave) });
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
    fn sounds_are_short_and_end_silent() {
        for sfx in Sfx::ALL {
            let s = samples(sfx);
            let seconds = s.len() as f32 / RATE as f32;
            assert!((0.02..0.15).contains(&seconds), "{sfx:?} lasts {seconds} s");
            assert!(
                f64::from(seconds) + 0.25 < IDLE_SECONDS && IDLE_SECONDS < 1.0,
                "idle timeout {IDLE_SECONDS} s should finish {sfx:?} ({seconds} s) yet power down within 1 s"
            );
            assert!(s.iter().any(|&v| v.unsigned_abs() > 2000), "{sfx:?} is audible");
            assert!(
                s.first().unwrap().unsigned_abs() < 200 && s.last().unwrap().unsigned_abs() < 200,
                "{sfx:?} starts and ends without a click"
            );
        }
        let peak = |sfx| samples(sfx).iter().map(|v| v.unsigned_abs()).max().unwrap();
        assert!(peak(Sfx::Volume) > peak(Sfx::Move), "the volume sound is the loudest");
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
            plays: Vec<(usize, f32)>,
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

            fn play_sound(&mut self, sound: usize, gain: f32) {
                let (lock, cvar) = &*self.shared;
                let mut s = lock.lock().unwrap();
                s.plays.push((sound, gain));
                cvar.notify_all();
            }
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
