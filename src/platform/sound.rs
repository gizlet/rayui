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
    shut_down: bool,
}

#[cfg(not(target_os = "emscripten"))]
enum AudioCmd {
    Play(Sfx, f32),
    Shutdown,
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
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;
        let (tx, rx) = std::sync::mpsc::channel();
        let abort_init = Arc::new(AtomicBool::new(false));
        let audio_open = Arc::new(AtomicBool::new(false));
        let a = Arc::clone(&abort_init);
        let o = Arc::clone(&audio_open);
        let handle =
            std::thread::Builder::new().name("rayui-audio".into()).spawn(move || audio_thread(rx, a, o)).ok()?;
        Some(AudioWorker { tx, abort_init, audio_open, handle: Some(handle) })
    }
}

#[cfg(not(target_os = "emscripten"))]
fn audio_thread(
    rx: std::sync::mpsc::Receiver<AudioCmd>,
    abort_init: std::sync::Arc<std::sync::atomic::AtomicBool>,
    audio_open: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::{Duration, Instant};

    let mut sounds: Vec<ffi::Sound> = Vec::new();
    let mut owned_device = false;
    let mut retry_at: Option<Instant> = None;
    let cached: Vec<Vec<i16>> = Sfx::ALL.into_iter().map(samples).collect();
    let idle = Duration::from_secs_f64(IDLE_SECONDS);
    let retry = Duration::from_secs_f64(RETRY_SECONDS);

    let close = |sounds: &mut Vec<ffi::Sound>, owned: &mut bool| {
        if sounds.is_empty() && !*owned {
            return;
        }
        unsafe {
            for sound in sounds.drain(..) {
                ffi::StopSound(sound);
                ffi::UnloadSound(sound);
            }
            if *owned {
                ffi::CloseAudioDevice();
            }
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
                    close(&mut sounds, &mut owned_device);
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        };
        match cmd {
            AudioCmd::Shutdown => break,
            AudioCmd::Play(sfx, gain) => {
                if abort_init.load(Ordering::Acquire) {
                    break;
                }
                if sounds.is_empty() {
                    if retry_at.is_some_and(|at| Instant::now() < at) {
                        continue;
                    }
                    let already_ready = unsafe { ffi::IsAudioDeviceReady() };
                    if !already_ready {
                        if abort_init.load(Ordering::Acquire) {
                            break;
                        }
                        unsafe { ffi::InitAudioDevice() };
                    }
                    if !unsafe { ffi::IsAudioDeviceReady() } {
                        retry_at = Some(Instant::now() + retry);
                        continue;
                    }
                    owned_device = !already_ready;
                    if abort_init.load(Ordering::Acquire) {
                        close(&mut sounds, &mut owned_device);
                        break;
                    }
                    retry_at = None;
                    for data in &cached {
                        let wave = ffi::Wave {
                            frameCount: data.len() as u32,
                            sampleRate: RATE,
                            sampleSize: 16,
                            channels: 1,
                            data: data.as_ptr() as *mut std::ffi::c_void,
                        };
                        sounds.push(unsafe { ffi::LoadSoundFromWave(wave) });
                    }
                    audio_open.store(true, Ordering::Release);
                }
                let i = Sfx::ALL.iter().position(|&s| s == sfx).unwrap_or(0);
                let sound = sounds[i];
                unsafe {
                    ffi::SetSoundVolume(sound, gain.clamp(0.0, 1.0));
                    ffi::PlaySound(sound);
                }
            }
        }
    }
    close(&mut sounds, &mut owned_device);
}

#[cfg(not(target_os = "emscripten"))]
impl Player {
    /// Plays `sfx` at `gain` (0–1); `now` is the time in seconds.
    pub fn play(&mut self, sfx: Sfx, gain: f32, _now: f64) {
        if self.shut_down {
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
}

#[cfg(target_os = "emscripten")]
impl Player {
    /// Plays `sfx` at `gain` (0–1); `now` is the time in seconds.
    pub fn play(&mut self, sfx: Sfx, gain: f32, now: f64) {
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
}
