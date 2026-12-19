//! The synthesizer behind [`Sfx`]: warm, mid-range tactile instruments, mixed
//! in stereo in a small wooden room.
//!
//! Every sound is built from the same cohesive console palette tuned to C major
//! pentatonic in the warm mid register (C4–G5 with low-mid body), so sounds
//! stay full and pleasant on small handheld speakers and blend cleanly when
//! overlapping: a felt-mallet marimba with warm second-harmonic body, a hollow
//! tuned wood bar, a rounded resonant bubble, a low-mid button thock, and a
//! soft velvet brush of air for panels and tabs. A dark, tight room widens each
//! voice without bright ringing, and a gentle low-pass + soft warmth stage
//! keeps upper frequencies smooth and fatigue-free.

use super::sound::{Sfx, RATE};
use std::f32::consts::{PI, TAU};

const SR: f32 = RATE as f32;

/// Notes in the warm mid-range C major pentatonic palette, in Hz.
mod note {
    pub const C3: f32 = 130.81;
    pub const G3: f32 = 196.00;
    pub const A3: f32 = 220.00;
    pub const C4: f32 = 261.63;
    pub const D4: f32 = 293.66;
    pub const E4: f32 = 329.63;
    pub const G4: f32 = 392.00;
    pub const A4: f32 = 440.00;
    pub const C5: f32 = 523.25;
    pub const D5: f32 = 587.33;
    pub const E5: f32 = 659.25;
    pub const G5: f32 = 783.99;
}

/// `sfx` as interleaved 16-bit stereo samples at [`RATE`].
pub(crate) fn render(sfx: Sfx) -> Vec<i16> {
    use note::*;
    match sfx {
        // Tactile mid-range wooden key "tok": snappy, rounded, substantial, never shrill.
        Sfx::Move => {
            let mut m = Mix::new(0.24);
            m.thock(0.0, 0.62, -0.07, 980.0, 215.0);
            m.marimba(0.0, G4, 0.021, 0.95, 0.07, Mallet { warmth: 0.30, strike: 0.18, blip: -0.05 });
            m.room(0.16);
            m.warm_filter(2800.0);
            m.finish(-11.5)
        }
        // Warm Switch-style rising fourth (G4 -> C5) with solid mid-low body.
        Sfx::Confirm => {
            let mut m = Mix::new(0.54);
            m.thock(0.0, 0.58, -0.18, 1020.0, 230.0);
            m.marimba(0.0, G4, 0.038, 0.85, -0.20, Mallet { warmth: 0.30, strike: 0.18, blip: -0.04 });
            m.thock(0.043, 0.32, 0.18, 1180.0, 260.0);
            m.marimba(0.043, C5, 0.092, 1.00, 0.22, Mallet { warmth: 0.32, strike: 0.18, blip: 0.05 });
            m.pop(0.043, C4 * 0.95, C4, 0.014, 0.072, 0.28, 0.08);
            m.marimba(0.047, G5, 0.052, 0.17, 0.30, Mallet { warmth: 0.12, strike: 0.0, blip: 0.0 });
            m.room(0.17);
            m.warm_filter(3200.0);
            m.finish(-7.5)
        }
        // Soft, cushioned descending fourth (A4 -> E4), agile and gentler than Confirm.
        Sfx::Back => {
            let mut m = Mix::new(0.44);
            m.thock(0.0, 0.44, 0.16, 760.0, 195.0);
            m.marimba(0.0, A4, 0.032, 0.78, 0.20, Mallet { warmth: 0.26, strike: 0.10, blip: -0.04 });
            m.pop(0.042, E4 * 1.07, E4, 0.025, 0.068, 1.00, -0.20);
            m.pop(0.042, A3 * 1.03, A3, 0.022, 0.050, 0.22, -0.12);
            m.room(0.14);
            m.warm_filter(2400.0);
            m.finish(-9.5)
        }
        // Full, rounded mid-range bubble with warm octave body; loudest to show level.
        Sfx::Volume => {
            let mut m = Mix::new(0.40);
            m.thock(0.0, 0.30, -0.07, 860.0, 215.0);
            m.pop(0.0, A4 * 0.88, A4, 0.015, 0.066, 1.00, 0.06);
            m.pop(0.0, A3 * 0.92, A3, 0.015, 0.050, 0.28, -0.06);
            m.room(0.20);
            m.warm_filter(2600.0);
            m.finish(-3.0)
        }
        // Cozy drawer sliding open: low-mid velvet brush + rising bubble + warm marimba landing.
        Sfx::Open => {
            let mut m = Mix::new(0.56);
            m.thock(0.0, 0.32, -0.25, 780.0, 190.0);
            m.pop(0.0, C4, G4, 0.058, 0.078, 0.90, -0.10);
            m.air(0.0, 0.14, 340.0, 1380.0, 0.28, -0.42, 0.42);
            m.marimba(0.058, C5, 0.092, 0.74, 0.22, Mallet { warmth: 0.30, strike: 0.12, blip: 0.04 });
            m.pop(0.058, C4 * 0.96, C4, 0.015, 0.068, 0.25, 0.10);
            m.room(0.19);
            m.warm_filter(2900.0);
            m.finish(-8.5)
        }
        // Drawer tucking shut: reverse velvet brush + falling bubble + soft wood settle.
        Sfx::Close => {
            let mut m = Mix::new(0.48);
            m.air(0.0, 0.12, 1280.0, 300.0, 0.26, 0.42, -0.42);
            m.pop(0.0, G4, C4, 0.054, 0.064, 0.95, 0.10);
            m.wood(0.044, C4, 0.042, 0.50, -0.20);
            m.room(0.16);
            m.warm_filter(2300.0);
            m.finish(-10.0)
        }
        // Tactile Switch-like toggle ON: crisp woody double-snap stepping up (E4 -> A4).
        Sfx::On => {
            let mut m = Mix::new(0.38);
            m.thock(0.0, 0.52, -0.16, 980.0, 215.0);
            m.wood(0.0, E4, 0.022, 0.72, -0.16);
            m.thock(0.036, 0.46, 0.16, 1220.0, 250.0);
            m.marimba(0.036, A4, 0.052, 1.00, 0.18, Mallet { warmth: 0.30, strike: 0.20, blip: 0.05 });
            m.room(0.15);
            m.warm_filter(3000.0);
            m.finish(-9.0)
        }
        // Tactile Switch-like toggle OFF: crisp woody double-snap stepping down (A4 -> D4).
        Sfx::Off => {
            let mut m = Mix::new(0.36);
            m.thock(0.0, 0.42, 0.16, 860.0, 200.0);
            m.wood(0.0, A4, 0.020, 0.56, 0.16);
            m.thock(0.036, 0.48, -0.16, 700.0, 175.0);
            m.wood(0.036, D4, 0.042, 0.95, -0.18);
            m.room(0.14);
            m.warm_filter(2300.0);
            m.finish(-10.5)
        }
        // Soft cushioned low-mid boundary bump: damped hollow knock audible on small speakers.
        Sfx::Edge => {
            let mut m = Mix::new(0.32);
            m.pop(0.0, 235.0, 145.0, 0.030, 0.038, 1.00, 0.0);
            m.wood(0.0, C4, 0.026, 0.56, -0.14);
            m.thock(0.0, 0.42, 0.14, 680.0, 175.0);
            m.room(0.15);
            m.warm_filter(1900.0);
            m.finish(-10.5)
        }
        // Tactile L/R bumper tab flip: brisk velvet flick + resonant wood-marimba fifth.
        Sfx::Tab => {
            let mut m = Mix::new(0.34);
            m.air(0.0, 0.058, 520.0, 1550.0, 0.30, -0.45, 0.45);
            m.thock(0.018, 0.55, 0.18, 1080.0, 225.0);
            m.wood(0.018, D5, 0.028, 0.68, 0.22);
            m.marimba(0.020, G4, 0.046, 0.72, -0.14, Mallet { warmth: 0.28, strike: 0.14, blip: -0.04 });
            m.room(0.15);
            m.warm_filter(2800.0);
            m.finish(-9.5)
        }
        // Warm console launch jingle: deep velvet bass cushion + lush mid-range
        // marimba chord climbing left to right with a gentle stereo fifth halo.
        Sfx::Launch => {
            let mut m = Mix::new(1.18);
            m.thock(0.0, 0.48, 0.0, 980.0, 215.0);
            m.pop(0.0, C3 * 0.92, C3, 0.040, 0.24, 0.42, 0.0);
            m.pop(0.0, G3 * 0.94, G3, 0.040, 0.20, 0.28, 0.0);
            let chord = [
                (C4, -0.42, 0.095, 0.78),
                (E4, -0.18, 0.095, 0.82),
                (G4, 0.08, 0.105, 0.88),
                (C5, 0.30, 0.190, 0.96),
                (E5, 0.42, 0.230, 0.72),
            ];
            for (i, (f, pan, tau, gain)) in chord.into_iter().enumerate() {
                m.marimba(0.044 * i as f32, f, tau, gain, pan, Mallet { warmth: 0.32, strike: 0.16, blip: 0.03 });
            }
            let halo = Mallet { warmth: 0.15, strike: 0.0, blip: 0.0 };
            m.marimba(0.20, G5, 0.24, 0.28, -0.32, halo);
            m.marimba(0.20, G5 * 1.0025, 0.24, 0.28, 0.32, halo);
            m.air(0.04, 0.34, 380.0, 1900.0, 0.20, -0.55, 0.55);
            m.room(0.24);
            m.warm_filter(3200.0);
            m.finish(-5.5)
        }
    }
}

/// How a warm felt-mallet marimba note is shaped:
/// - `warmth`: level of the smooth 2nd harmonic (gives body on small speakers),
/// - `strike`: short-lived 3rd harmonic wooden knock on attack (fades in ~9 ms),
/// - `blip`: initial fractional pitch offset (`+` rises into pitch for bounce,
///   `-` settles down from a crisp mallet impact) decaying in ~9 ms.
#[derive(Clone, Copy)]
struct Mallet {
    warmth: f32,
    strike: f32,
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

    /// A warm felt-mallet marimba / console resonator at `f` Hz, ringing with
    /// time constant `tau`. Fundamental + warm 2nd harmonic + brief woody 3rd
    /// harmonic transient, with no metallic FM sidebands.
    fn marimba(&mut self, at: f32, f: f32, tau: f32, gain: f32, pan: f32, mallet: Mallet) {
        let (k1, k2, k3, kb) = (decay(tau), decay(tau * 0.55), decay(0.009), decay(0.009));
        let (mut e1, mut e2, mut e3, mut pitch_off) = (gain, gain * mallet.warmth, gain * mallet.strike, mallet.blip);
        let mut phase = 0.0f32;
        self.add(at, tau * 7.0, pan, move |t| {
            let fc = f * (1.0 - pitch_off);
            phase = wrap(phase + TAU * fc / SR);
            let v = phase.sin() * e1 + (2.0 * phase).sin() * e2 + (3.0 * phase).sin() * e3;
            (e1, e2, e3, pitch_off) = (e1 * k1, e2 * k2, e3 * k3, pitch_off * kb);
            // Smooth 2 ms felt-mallet attack eliminates sharp digital edges.
            v * (t / 0.002).min(1.0)
        });
    }

    /// A rounded console bubble: a warm sine gliding from `f0` to `f1` in
    /// `glide` seconds, enriched with a soft second harmonic, fading with `tau`.
    #[allow(clippy::too_many_arguments)]
    fn pop(&mut self, at: f32, f0: f32, f1: f32, glide: f32, tau: f32, gain: f32, pan: f32) {
        let step = (f1 / f0).powf(1.0 / (glide.max(1e-3) * SR));
        let (k1, k2) = (decay(tau), decay(tau * 0.55));
        let (mut f, mut e1, mut e2, mut phase) = (f0, gain, gain * 0.22, 0.0f32);
        self.add(at, glide + tau * 7.0, pan, move |t| {
            f = if t < glide { f * step } else { f1 };
            phase = wrap(phase + TAU * f / SR);
            let v = phase.sin() * e1 + (2.0 * phase).sin() * e2;
            (e1, e2) = (e1 * k1, e2 * k2);
            v * (t / 0.0018).min(1.0)
        });
    }

    /// A warm hollow wooden block / bar at `f`: strong fundamental, warm octave
    /// cavity, and a short damped wood overtone near 2.8× that fades quickly.
    fn wood(&mut self, at: f32, f: f32, tau: f32, gain: f32, pan: f32) {
        const PARTIALS: [(f32, f32, f32); 3] = [(1.0, 1.0, 1.0), (2.0, 0.28, 0.45), (2.82, 0.20, 0.16)];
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
            v * (t / 0.0012).min(1.0)
        });
    }

    /// A tactile wooden/button-cap "thock": a damped mid-range knock at
    /// `click_hz`, a warm low-mid body thump dropping from `body_hz` to
    /// `0.62 * body_hz`, and a tiny band-passed contact impulse (no high hiss).
    fn thock(&mut self, at: f32, gain: f32, pan: f32, click_hz: f32, body_hz: f32) {
        let (k_click, k_body, k_noise, k_pitch) = (decay(0.0032), decay(0.011), decay(0.0022), decay(0.007));
        let (mut e_click, mut e_body, mut e_noise, mut pitch_env) = (gain * 0.55, gain * 0.72, gain * 0.35, 1.0f32);
        let (mut p_click, mut p_body) = (0.0f32, 0.0f32);
        let mut state = 0x9e37_79b9u32;
        // Band-pass state-variable filter centered near click_hz so the contact
        // snap stays woody and never sizzles above 2.5 kHz.
        let g = 2.0 * (PI * click_hz / (2.0 * SR)).sin();
        let damp = 0.75;
        let (mut low, mut band) = (0.0f32, 0.0f32);
        self.add(at, 0.045, pan, move |t| {
            let f_body = body_hz * (0.62 + 0.38 * pitch_env);
            p_click = wrap(p_click + TAU * click_hz / SR);
            p_body = wrap(p_body + TAU * f_body / SR);
            let n = noise(&mut state);
            for _ in 0..2 {
                let high = n - low - damp * band;
                band += g * high;
                low += g * band;
            }
            let v = p_click.sin() * e_click + p_body.sin() * e_body + band * e_noise;
            e_click *= k_click;
            e_body *= k_body;
            e_noise *= k_noise;
            pitch_env *= k_pitch;
            v * (t / 0.0008).min(1.0)
        });
    }

    /// A soft velvet brush of air: noise through a warm band-pass sweeping from
    /// `f0` to `f1`, swelling and fading over `len` while panning `pan0..pan1`.
    #[allow(clippy::too_many_arguments)]
    fn air(&mut self, at: f32, len: f32, f0: f32, f1: f32, gain: f32, pan0: f32, pan1: f32) {
        let start = (at * SR) as usize;
        let n = ((len * SR) as usize).min(self.l.len().saturating_sub(start));
        let mut state = [0x1234_5679u32, 0x8765_4321u32];
        let mut svf = [(0.0f32, 0.0f32); 2];
        let damp = 0.95;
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

    /// Places the sound in a small, cozy wooden room, at `wet`: asymmetric
    /// early reflections widen the stereo image, pre-darkened at 1800 Hz so the
    /// space adds warmth without bright bathroom-tile ringing.
    fn room(&mut self, wet: f32) {
        const EARLY: [[(f32, f32); 4]; 2] = [
            [(0.0089, 0.48), (0.0183, 0.30), (0.0291, 0.19), (0.0417, 0.11)],
            [(0.0111, 0.48), (0.0227, 0.30), (0.0343, 0.19), (0.0489, 0.11)],
        ];
        const COMBS: [[f32; 2]; 2] = [[0.0241, 0.0307], [0.0263, 0.0337]];
        const ALLPASS: [f32; 2] = [0.0047, 0.0061];
        let n = self.l.len();
        let a = 1.0 - (-TAU * 1800.0 / SR).exp();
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
            let mut tail = vec![0.0f32; n];
            for &delay in &COMBS[side] {
                let d = (delay * SR) as usize;
                let mut y = vec![0.0f32; n];
                let mut damped = 0.0f32;
                for i in 0..n {
                    let back = if i >= d { y[i - d] } else { 0.0 };
                    damped += 0.32 * (back - damped);
                    let fed = 0.48 * damped;
                    y[i] = heard[i] + fed;
                    tail[i] += fed;
                }
            }
            let d = (ALLPASS[side] * SR) as usize;
            let mut diffused = vec![0.0f32; n];
            for i in 0..n {
                let (x_d, y_d) = if i >= d { (tail[i - d], diffused[i - d]) } else { (0.0, 0.0) };
                diffused[i] = -0.45 * tail[i] + x_d + 0.45 * y_d;
                out[i] += 0.42 * diffused[i];
            }
            let channel = if side == 0 { &mut self.l } else { &mut self.r };
            for (c, o) in channel.iter_mut().zip(&out) {
                *c += wet * o;
            }
        }
    }

    /// Smooths upper frequencies above `cutoff_hz` with a gentle cascaded
    /// one-pole low-pass so transients feel rounded and never pierce on small
    /// handheld speakers.
    fn warm_filter(&mut self, cutoff_hz: f32) {
        let a = 1.0 - (-TAU * cutoff_hz / SR).exp();
        for ch in [&mut self.l, &mut self.r] {
            let (mut s1, mut s2) = (0.0f32, 0.0f32);
            for v in ch.iter_mut() {
                s1 += a * (*v - s1);
                s2 += a * (s1 - s2);
                *v = s2;
            }
        }
    }

    /// The mix as interleaved 16-bit stereo with gentle analog warmth and its
    /// loudest sample at `peak_db` dBFS, trimmed once it falls 48 dB below peak
    /// and cosine-faded over its last 10 ms.
    fn finish(mut self, peak_db: f32) -> Vec<i16> {
        let raw_peak = self.l.iter().chain(&self.r).fold(0.0f32, |m, v| m.max(v.abs())).max(1e-9);
        // Subtle soft-saturation adds perceived body without clipping harshness.
        let drive = 1.18 / raw_peak;
        let norm = 1.0 / 1.18f32.tanh();
        for ch in [&mut self.l, &mut self.r] {
            for v in ch.iter_mut() {
                *v = (*v * drive).tanh() * norm;
            }
        }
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
