//! The synthesizer behind [`Sfx`]: a few small instruments, mixed in stereo
//! in a little room.
//!
//! Every sound is played on the same handful of instruments, tuned to one
//! pentatonic scale, so any two of them sound well together when they
//! overlap: a glass bell whose brightness fades within milliseconds, a
//! wooden bar, a bubble gliding between two pitches, the click of a tap,
//! and a puff of air for what slides in and out. Each voice has its place
//! left or right, and early reflections and a short tail, different on
//! either side, put the sound in a small bright room: it rings and is wide
//! without smearing into the next press.

use super::sound::{Sfx, RATE};
use std::f32::consts::{PI, TAU};

const SR: f32 = RATE as f32;

/// The notes the sounds use, all of the C major pentatonic scale, in Hz.
mod note {
    pub const C4: f32 = 261.63;
    pub const E4: f32 = 329.63;
    pub const C5: f32 = 523.25;
    pub const A5: f32 = 880.00;
    pub const C6: f32 = 1046.50;
    pub const E6: f32 = 1318.51;
    pub const G6: f32 = 1567.98;
    pub const A6: f32 = 1760.00;
    pub const C7: f32 = 2093.00;
    pub const D7: f32 = 2349.32;
    pub const E7: f32 = 2637.02;
    pub const G7: f32 = 3135.96;
}

/// `sfx` as interleaved 16-bit stereo samples at [`RATE`].
pub(crate) fn render(sfx: Sfx) -> Vec<i16> {
    use note::*;
    match sfx {
        // A small glass tick, quiet: it plays on every step.
        Sfx::Move => {
            let mut m = Mix::new(0.4);
            m.tick(0.0, 0.25, 0.0, 4800.0);
            m.bell(0.0, A6, 0.020, 1.0, 0.0, Bright { ratio: 2.0, index: 1.2, blip: 0.05 });
            m.room(0.16);
            m.finish(-15.0)
        }
        // Up a fourth, left to right, with a sparkle on the second note.
        Sfx::Confirm => {
            let mut m = Mix::new(0.8);
            m.tick(0.0, 0.3, -0.2, 5200.0);
            m.bell(0.0, G6, 0.040, 0.8, -0.25, Bright { ratio: 3.0, index: 1.0, blip: 0.06 });
            m.bell(0.055, C7, 0.100, 1.0, 0.25, Bright { ratio: 3.0, index: 1.3, blip: 0.05 });
            m.bell(0.055, G7, 0.060, 0.22, 0.35, Bright { ratio: 1.0, index: 0.6, blip: 0.03 });
            m.room(0.24);
            m.finish(-8.0)
        }
        // Down a fourth, right to left, rounder.
        Sfx::Back => {
            let mut m = Mix::new(0.7);
            m.tick(0.0, 0.2, 0.2, 3600.0);
            m.bell(0.0, E6, 0.030, 0.8, 0.22, Bright { ratio: 2.0, index: 0.7, blip: 0.03 });
            m.pop(0.05, A5 * 1.06, A5, 0.03, 0.075, 1.0, -0.22);
            m.room(0.2);
            m.finish(-10.0)
        }
        // One plain bubble in the middle, the loudest sound: it shows the level.
        Sfx::Volume => {
            let mut m = Mix::new(0.45);
            m.pop(0.0, A5 * 0.9, A5, 0.012, 0.070, 1.0, 0.0);
            m.room(0.14);
            m.finish(-3.0)
        }
        // A bubble rising a fifth while air sweeps across, and a bell as it lands.
        Sfx::Open => {
            let mut m = Mix::new(0.9);
            m.pop(0.0, C6, G6, 0.065, 0.085, 1.0, 0.0);
            m.air(0.0, 0.17, 1200.0, 4200.0, 0.3, -0.45, 0.45);
            m.bell(0.07, C7, 0.090, 0.35, 0.2, Bright { ratio: 3.0, index: 1.0, blip: 0.0 });
            m.room(0.28);
            m.finish(-9.0)
        }
        // The same falling, and the air going back.
        Sfx::Close => {
            let mut m = Mix::new(0.8);
            m.pop(0.0, G6, C6, 0.06, 0.07, 1.0, 0.0);
            m.air(0.0, 0.13, 4200.0, 1200.0, 0.28, 0.45, -0.45);
            m.room(0.22);
            m.finish(-11.0)
        }
        // Two taps rising, the second a bell.
        Sfx::On => {
            let mut m = Mix::new(0.6);
            m.tick(0.0, 0.25, -0.15, 5000.0);
            m.pop(0.0, E6 * 0.9, E6, 0.01, 0.025, 0.8, -0.15);
            m.bell(0.045, A6, 0.070, 1.0, 0.15, Bright { ratio: 2.0, index: 1.0, blip: 0.05 });
            m.room(0.2);
            m.finish(-10.0)
        }
        // Two taps falling, the second wooden.
        Sfx::Off => {
            let mut m = Mix::new(0.55);
            m.tick(0.0, 0.18, 0.15, 3800.0);
            m.pop(0.0, A6 * 1.05, A6, 0.01, 0.02, 0.6, 0.15);
            m.wood(0.045, E6, 0.050, 1.0, -0.15);
            m.room(0.16);
            m.finish(-12.0)
        }
        // A low, short knock: nothing more that way.
        Sfx::Edge => {
            let mut m = Mix::new(0.45);
            m.pop(0.0, E4 * 1.1, C4, 0.035, 0.045, 1.0, 0.0);
            m.wood(0.0, C5, 0.025, 0.45, 0.0);
            m.tick(0.0, 0.1, 0.0, 1800.0);
            m.room(0.08);
            m.finish(-12.0)
        }
        // A flick of air across, then a wooden tap and a bell.
        Sfx::Tab => {
            let mut m = Mix::new(0.6);
            m.air(0.0, 0.08, 2200.0, 6000.0, 0.4, -0.5, 0.5);
            m.wood(0.03, D7, 0.028, 0.7, 0.2);
            m.bell(0.03, A6, 0.05, 0.45, -0.1, Bright { ratio: 2.0, index: 0.8, blip: 0.0 });
            m.room(0.18);
            m.finish(-11.0)
        }
        // A major arpeggio climbing from left to right over a soft low bubble,
        // then a shimmer of two bells a few cents apart, one on either side.
        Sfx::Launch => {
            let mut m = Mix::new(1.25);
            m.tick(0.0, 0.3, 0.0, 5200.0);
            m.pop(0.0, C5 * 0.8, C5, 0.04, 0.14, 0.5, 0.0);
            for (i, (f, pan)) in [(C6, -0.45), (E6, -0.15), (G6, 0.15), (C7, 0.45)].into_iter().enumerate() {
                let tau = if i == 3 { 0.22 } else { 0.07 };
                m.bell(0.042 * i as f32, f, tau, 0.85, pan, Bright { ratio: 3.0, index: 1.1, blip: 0.05 });
            }
            let shimmer = Bright { ratio: 1.0, index: 0.5, blip: 0.0 };
            m.bell(0.17, E7, 0.20, 0.22, -0.3, shimmer);
            m.bell(0.17, E7 * 1.0023, 0.20, 0.22, 0.3, shimmer);
            m.bell(0.21, G7, 0.18, 0.14, 0.0, shimmer);
            m.air(0.05, 0.38, 1000.0, 6500.0, 0.25, -0.6, 0.6);
            m.room(0.36);
            m.finish(-6.0)
        }
    }
}

/// How a bell is struck: its modulator at `ratio` times its pitch starts at
/// `index` and fades within 10 ms, so the strike is bright and the ring
/// pure; it starts `blip` (a fraction) below its pitch and rises to it in
/// 12 ms, which gives it a bounce.
#[derive(Clone, Copy)]
struct Bright {
    ratio: f32,
    index: f32,
    blip: f32,
}

/// Both channels of a sound being mixed.
struct Mix {
    l: Vec<f32>,
    r: Vec<f32>,
}

/// The gains that place a voice at `pan`, -1 (left) to 1 (right), at equal power.
fn place(pan: f32) -> (f32, f32) {
    let a = (pan.clamp(-1.0, 1.0) + 1.0) * PI / 4.0;
    (a.cos(), a.sin())
}

/// What a level is multiplied by each sample to fall by e in `tau` seconds.
fn decay(tau: f32) -> f32 {
    (-1.0 / (tau.max(1e-4) * SR)).exp()
}

fn wrap(phase: f32) -> f32 {
    if phase >= TAU {
        phase - TAU
    } else {
        phase
    }
}

/// White noise from -1 to 1, from a xorshift state.
fn noise(state: &mut u32) -> f32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state as f32 / u32::MAX as f32 * 2.0 - 1.0
}

impl Mix {
    fn new(seconds: f32) -> Mix {
        let n = (seconds * SR) as usize;
        Mix { l: vec![0.0; n], r: vec![0.0; n] }
    }

    /// Adds `voice`, given each sample's time from `at`, for `len` seconds at `pan`.
    fn add(&mut self, at: f32, len: f32, pan: f32, mut voice: impl FnMut(f32) -> f32) {
        let start = (at * SR) as usize;
        let n = ((len * SR) as usize).min(self.l.len().saturating_sub(start));
        let (gl, gr) = place(pan);
        for i in 0..n {
            let v = voice(i as f32 / SR);
            self.l[start + i] += v * gl;
            self.r[start + i] += v * gr;
        }
    }

    /// A glass bell at `f` Hz, struck as `strike` says, ringing with time constant `tau`.
    fn bell(&mut self, at: f32, f: f32, tau: f32, gain: f32, pan: f32, strike: Bright) {
        let (k, k2, ki, kb) = (decay(tau), decay(tau * 0.5), decay(0.010), decay(0.012));
        let (mut env, mut env2, mut index, mut low) = (gain, gain * 0.15, strike.index, strike.blip);
        let (mut carrier, mut modulator) = (0.0f32, 0.0f32);
        self.add(at, tau * 7.0, pan, move |t| {
            let fc = f * (1.0 - low);
            carrier = wrap(carrier + TAU * fc / SR);
            modulator = wrap(modulator + TAU * fc * strike.ratio / SR);
            let v = (carrier + index * modulator.sin()).sin() * env + (2.0 * carrier).sin() * env2;
            (env, env2, index, low) = (env * k, env2 * k2, index * ki, low * kb);
            v * (t / 0.0015).min(1.0)
        });
    }

    /// A bubble: a sine gliding from `f0` to `f1` in `glide` seconds, with a
    /// little of its octave, fading with time constant `tau`.
    #[allow(clippy::too_many_arguments)]
    fn pop(&mut self, at: f32, f0: f32, f1: f32, glide: f32, tau: f32, gain: f32, pan: f32) {
        let step = (f1 / f0).powf(1.0 / (glide.max(1e-3) * SR));
        let k = decay(tau);
        let (mut f, mut env, mut phase) = (f0, gain, 0.0f32);
        self.add(at, glide + tau * 7.0, pan, move |t| {
            f = if t < glide { f * step } else { f1 };
            phase = wrap(phase + TAU * f / SR);
            let v = (phase.sin() + 0.12 * (2.0 * phase).sin()) * env;
            env *= k;
            v * (t / 0.001).min(1.0)
        });
    }

    /// A wooden bar at `f`: its fundamental and the overtones of a tuned bar
    /// near 4 and 9 times it, which die away much sooner.
    fn wood(&mut self, at: f32, f: f32, tau: f32, gain: f32, pan: f32) {
        const PARTIALS: [(f32, f32, f32); 3] = [(1.0, 1.0, 1.0), (3.93, 0.35, 0.25), (9.2, 0.10, 0.1)];
        let k = PARTIALS.map(|(_, _, t)| decay(tau * t));
        let mut env = PARTIALS.map(|(_, a, _)| a * gain);
        let mut phase = [0.0f32; 3];
        self.add(at, tau * 7.0, pan, move |t| {
            let mut v = 0.0;
            for (j, &(ratio, _, _)) in PARTIALS.iter().enumerate() {
                if f * ratio < SR * 0.45 {
                    phase[j] = wrap(phase[j] + TAU * f * ratio / SR);
                    v += phase[j].sin() * env[j];
                }
                env[j] *= k[j];
            }
            v * (t / 0.0006).min(1.0)
        });
    }

    /// The contact of a tap: a few milliseconds of a high sine at `hz` and a
    /// hiss of noise.
    fn tick(&mut self, at: f32, gain: f32, pan: f32, hz: f32) {
        let (k1, k2) = (decay(0.0015), decay(0.0008));
        let (mut tone, mut hiss) = (gain, gain * 0.6);
        let (mut phase, mut state, mut last) = (0.0f32, 0x9e37_79b9u32, 0.0f32);
        self.add(at, 0.012, pan, move |t| {
            phase = wrap(phase + TAU * hz / SR);
            let n = noise(&mut state);
            // The difference of successive samples: noise without its low end.
            let v = phase.sin() * tone + (n - last) * 0.5 * hiss;
            last = n;
            (tone, hiss) = (tone * k1, hiss * k2);
            v * (t / 0.0003).min(1.0)
        });
    }

    /// A puff of air: noise through a band-pass sweeping from `f0` to `f1`,
    /// swelling and fading over `len` while it moves from `pan0` to `pan1`.
    /// Each side has its own noise, so it is wide.
    #[allow(clippy::too_many_arguments)]
    fn air(&mut self, at: f32, len: f32, f0: f32, f1: f32, gain: f32, pan0: f32, pan1: f32) {
        let start = (at * SR) as usize;
        let n = ((len * SR) as usize).min(self.l.len().saturating_sub(start));
        let mut state = [0x1234_5679u32, 0x8765_4321u32];
        // A state-variable filter per side, run twice a sample to stay stable
        // up high: its low-pass and band-pass outputs.
        let mut svf = [(0.0f32, 0.0f32); 2];
        let damp = 0.8;
        for i in 0..n {
            let x = i as f32 / n as f32;
            let fc = f0 * (f1 / f0).powf(x);
            let g = 2.0 * (PI * fc / (2.0 * SR)).sin();
            let env = (PI * x).sin().powi(2) * gain;
            let (gl, gr) = place(pan0 + (pan1 - pan0) * x);
            for (side, (low, band)) in svf.iter_mut().enumerate() {
                let input = noise(&mut state[side]);
                for _ in 0..2 {
                    let high = input - *low - damp * *band;
                    *band += g * high;
                    *low += g * *band;
                }
                if side == 0 {
                    self.l[start + i] += *band * env * gl;
                } else {
                    self.r[start + i] += *band * env * gr;
                }
            }
        }
    }

    /// Puts the sound in a small bright room, at `wet`: early reflections off
    /// either side, at different delays left and right, which widens it, and a
    /// short diffuse tail, both a little darker than the sound itself.
    fn room(&mut self, wet: f32) {
        const EARLY: [[(f32, f32); 4]; 2] = [
            [(0.0113, 0.50), (0.0231, 0.34), (0.0367, 0.24), (0.0529, 0.16)],
            [(0.0131, 0.50), (0.0287, 0.34), (0.0409, 0.24), (0.0607, 0.16)],
        ];
        const COMBS: [[f32; 2]; 2] = [[0.0297, 0.0371], [0.0313, 0.0411]];
        const ALLPASS: [f32; 2] = [0.0051, 0.0067];
        let n = self.l.len();
        let a = 1.0 - (-TAU * 5500.0 / SR).exp();
        let mut lp = 0.0;
        let heard: Vec<f32> = (0..n)
            .map(|i| {
                lp += a * ((self.l[i] + self.r[i]) * 0.5 - lp);
                lp
            })
            .collect();
        for side in 0..2 {
            let mut out = vec![0.0f32; n];
            for &(delay, g) in &EARLY[side] {
                let d = (delay * SR) as usize;
                for i in d..n {
                    out[i] += heard[i - d] * g;
                }
            }
            // Two damped combs for the tail, then an all-pass to diffuse it.
            let mut tail = vec![0.0f32; n];
            for &delay in &COMBS[side] {
                let d = (delay * SR) as usize;
                let mut y = vec![0.0f32; n];
                let mut damped = 0.0f32;
                for i in 0..n {
                    let back = if i >= d { y[i - d] } else { 0.0 };
                    damped += 0.45 * (back - damped);
                    let fed = 0.6 * damped;
                    y[i] = heard[i] + fed;
                    tail[i] += fed;
                }
            }
            let d = (ALLPASS[side] * SR) as usize;
            let mut diffused = vec![0.0f32; n];
            for i in 0..n {
                let (x_d, y_d) = if i >= d { (tail[i - d], diffused[i - d]) } else { (0.0, 0.0) };
                diffused[i] = -0.5 * tail[i] + x_d + 0.5 * y_d;
                out[i] += 0.5 * diffused[i];
            }
            let channel = if side == 0 { &mut self.l } else { &mut self.r };
            for (c, o) in channel.iter_mut().zip(&out) {
                *c += wet * o;
            }
        }
    }

    /// The mix as interleaved 16-bit stereo with its loudest sample at
    /// `peak_db` dBFS, cut once it has fallen 48 dB below that, and faded out
    /// over its last 10 ms so it ends without a click.
    fn finish(self, peak_db: f32) -> Vec<i16> {
        let peak = self.l.iter().chain(&self.r).fold(0.0f32, |m, v| m.max(v.abs())).max(1e-9);
        let quiet = peak * 0.004;
        let last = (0..self.l.len()).rev().find(|&i| self.l[i].abs() > quiet || self.r[i].abs() > quiet).unwrap_or(0);
        let fade = (0.010 * SR) as usize;
        let n = (last + fade).min(self.l.len());
        let k = 10f32.powf(peak_db / 20.0) * i16::MAX as f32 / peak;
        let mut out = Vec::with_capacity(n * 2);
        for i in 0..n {
            let left = (n - i) as f32 / fade as f32;
            let g = if left < 1.0 { 0.5 - 0.5 * (PI * left).cos() } else { 1.0 };
            out.push((self.l[i] * k * g).round() as i16);
            out.push((self.r[i] * k * g).round() as i16);
        }
        out
    }
}
