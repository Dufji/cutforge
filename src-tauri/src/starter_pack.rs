//! The CutForge Starter Pack: a small set of sound effects and loops that are
//! synthesized on first launch, so the library has usable, public-domain (CC0)
//! content even before a Freesound key or a local folder is added.
//!
//! Every sound here is generated from math in this file; no third-party audio is
//! involved, which is what makes the CC0 dedication possible.

use std::f32::consts::PI;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const SR: f32 = 44_100.0;
/// Bump when the synthesis changes so existing installs regenerate the files.
pub const PACK_VERSION: &str = "v1";

pub struct PackSound {
    pub file: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    pub tags: &'static [&'static str],
    generate: fn() -> Vec<f32>,
}

pub fn sounds() -> Vec<PackSound> {
    vec![
        PackSound { file: "retro_coin_pickup", title: "Retro Coin Pickup", category: "Minecraft / Gaming", tags: &["Pop", "Retro"], generate: coin },
        PackSound { file: "retro_level_up", title: "Retro Level Up", category: "Minecraft / Gaming", tags: &["Retro"], generate: level_up },
        PackSound { file: "retro_jump", title: "Retro Jump", category: "Minecraft / Gaming", tags: &["Retro"], generate: jump },
        PackSound { file: "retro_hurt", title: "Retro Hurt", category: "Minecraft / Gaming", tags: &["Impact", "Retro"], generate: hurt },
        PackSound { file: "8bit_explosion", title: "8-Bit Explosion", category: "Minecraft / Gaming", tags: &["Impact", "Retro"], generate: explosion_8bit },
        PackSound { file: "sparkle_chime", title: "Sparkle Chime", category: "Minecraft / Gaming", tags: &["Pop", "Chill"], generate: sparkle },
        PackSound { file: "air_whoosh", title: "Air Whoosh", category: "Transitions", tags: &["Whoosh"], generate: whoosh },
        PackSound { file: "tension_riser", title: "Tension Riser", category: "Transitions", tags: &["Tension", "Whoosh"], generate: riser },
        PackSound { file: "sub_drop", title: "Sub Drop", category: "SFX", tags: &["Impact", "Sub Bass"], generate: sub_drop },
        PackSound { file: "cartoon_bonk", title: "Cartoon Bonk", category: "SFX", tags: &["Impact", "Pop"], generate: bonk },
        PackSound { file: "deep_impact_hit", title: "Deep Impact Hit", category: "SFX", tags: &["Impact", "Sub Bass"], generate: deep_hit },
        PackSound { file: "soft_ui_click", title: "Soft UI Click", category: "UI & Clicks", tags: &["Pop"], generate: click },
        PackSound { file: "notification_blip", title: "Notification Blip", category: "UI & Clicks", tags: &["Pop"], generate: blip },
        PackSound { file: "menu_select", title: "Menu Select", category: "UI & Clicks", tags: &["Retro"], generate: menu_select },
        PackSound { file: "cave_drone_ambience", title: "Cave Drone Ambience", category: "Ambience", tags: &["Tension"], generate: cave_drone },
        PackSound { file: "soft_wind_ambience", title: "Soft Wind Ambience", category: "Ambience", tags: &["Chill"], generate: wind },
        PackSound { file: "chill_pad_loop", title: "Chill Pad Loop", category: "Music", tags: &["Chill"], generate: chill_pad },
        PackSound { file: "chase_pulse_loop", title: "Chase Pulse Loop", category: "Music", tags: &["Tension", "Retro"], generate: chase_loop },
    ]
}

/// Generate any missing files and return the folder that holds them.
pub fn ensure(data_dir: &Path) -> Result<PathBuf, String> {
    let dir = data_dir.join(format!("starter-pack-{PACK_VERSION}"));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for s in sounds() {
        let path = dir.join(format!("{}.wav", s.file));
        if !path.exists() {
            let samples = (s.generate)();
            write_wav(&path, &normalize(samples, 0.89))?;
        }
    }
    Ok(dir)
}

/// Length of a generated pack file, read from its size (16-bit mono, 44-byte header).
pub fn wav_duration(path: &Path) -> f64 {
    fs::metadata(path)
        .map(|m| m.len().saturating_sub(44) as f64 / 2.0 / SR as f64)
        .unwrap_or(0.0)
}

// ---------------------------------------------------------------------------
// WAV output
// ---------------------------------------------------------------------------

fn write_wav(path: &Path, samples: &[f32]) -> Result<(), String> {
    let data_len = (samples.len() * 2) as u32;
    let mut buf: Vec<u8> = Vec::with_capacity(44 + data_len as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_len).to_le_bytes());
    buf.extend_from_slice(b"WAVEfmt ");
    buf.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&1u16.to_le_bytes()); // mono
    buf.extend_from_slice(&(SR as u32).to_le_bytes());
    buf.extend_from_slice(&((SR as u32) * 2).to_le_bytes()); // byte rate
    buf.extend_from_slice(&2u16.to_le_bytes()); // block align
    buf.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        buf.extend_from_slice(&v.to_le_bytes());
    }
    let tmp = path.with_extension("wav.part");
    let mut f = fs::File::create(&tmp).map_err(|e| e.to_string())?;
    f.write_all(&buf).map_err(|e| e.to_string())?;
    drop(f);
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn normalize(mut s: Vec<f32>, peak: f32) -> Vec<f32> {
    let max = s.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    if max > 0.0 {
        let g = peak / max;
        s.iter_mut().for_each(|v| *v *= g);
    }
    // 2 ms fade at both ends so nothing clicks when it starts or stops.
    let fade = (0.002 * SR) as usize;
    let n = s.len();
    for i in 0..fade.min(n) {
        let g = i as f32 / fade as f32;
        s[i] *= g;
        s[n - 1 - i] *= g;
    }
    s
}

// ---------------------------------------------------------------------------
// Building blocks
// ---------------------------------------------------------------------------

fn len(secs: f32) -> usize {
    (secs * SR) as usize
}

struct Noise(u32);
impl Noise {
    fn new(seed: u32) -> Self {
        Noise(seed.max(1))
    }
    fn next(&mut self) -> f32 {
        // xorshift32
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

fn square(phase: f32, duty: f32) -> f32 {
    if phase.fract() < duty { 1.0 } else { -1.0 }
}

fn tri(phase: f32) -> f32 {
    let p = phase.fract();
    if p < 0.5 { 4.0 * p - 1.0 } else { 3.0 - 4.0 * p }
}

fn saw(phase: f32) -> f32 {
    2.0 * phase.fract() - 1.0
}

fn midi(note: f32) -> f32 {
    440.0 * 2f32.powf((note - 69.0) / 12.0)
}

/// RBJ biquad filter with coefficients that can be updated while running.
#[derive(Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

#[derive(Clone, Copy)]
enum Mode {
    Low,
    High,
    Band,
}

impl Biquad {
    fn new(mode: Mode, freq: f32, q: f32) -> Self {
        let mut f = Biquad::default();
        f.set(mode, freq, q);
        f
    }
    fn set(&mut self, mode: Mode, freq: f32, q: f32) {
        let freq = freq.clamp(10.0, SR * 0.45);
        let w0 = 2.0 * PI * freq / SR;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha;
        let (b0, b1, b2) = match mode {
            Mode::Low => ((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0),
            Mode::High => ((1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0),
            Mode::Band => (alpha, 0.0, -alpha),
        };
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = -2.0 * cos / a0;
        self.a2 = (1.0 - alpha) / a0;
    }
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// Render a sequence of square-wave notes: (midi note, seconds, duty).
fn chip_notes(notes: &[(f32, f32, f32)], decay: f32) -> Vec<f32> {
    let mut out = Vec::new();
    let mut phase = 0.0f32;
    for &(note, secs, duty) in notes {
        let f = midi(note);
        let n = len(secs);
        for i in 0..n {
            let t = i as f32 / SR;
            phase += f / SR;
            out.push(square(phase, duty) * 0.5 * (-t * decay).exp());
        }
    }
    out
}

// ---------------------------------------------------------------------------
// The sounds
// ---------------------------------------------------------------------------

fn coin() -> Vec<f32> {
    // Two quick notes, the second held and fading: B5 -> E6.
    let mut out = Vec::new();
    let mut phase = 0.0f32;
    let total = len(0.32);
    for i in 0..total {
        let t = i as f32 / SR;
        let f = if t < 0.065 { midi(83.0) } else { midi(88.0) };
        phase += f / SR;
        let env = if t < 0.065 { 1.0 } else { (-(t - 0.065) * 9.0).exp() };
        out.push(square(phase, 0.5) * 0.5 * env);
    }
    out
}

fn level_up() -> Vec<f32> {
    let mut out = chip_notes(
        &[(72.0, 0.08, 0.5), (76.0, 0.08, 0.5), (79.0, 0.08, 0.5), (84.0, 0.08, 0.5)],
        0.0,
    );
    // Held top note with vibrato.
    let mut phase = 0.0f32;
    for i in 0..len(0.6) {
        let t = i as f32 / SR;
        let f = midi(84.0) * (1.0 + 0.012 * (2.0 * PI * 7.0 * t).sin());
        phase += f / SR;
        out.push(square(phase, 0.5) * 0.5 * (-t * 4.5).exp());
    }
    out
}

fn jump() -> Vec<f32> {
    let n = len(0.3);
    let mut phase = 0.0f32;
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            let f = 260.0 + 700.0 * (t / 0.3).powf(0.6);
            phase += f / SR;
            square(phase, 0.25) * 0.5 * (1.0 - t / 0.3).powf(1.4)
        })
        .collect()
}

fn hurt() -> Vec<f32> {
    let n = len(0.35);
    let mut phase = 0.0f32;
    let mut noise = Noise::new(7);
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            let f = 420.0 * (-t * 5.5).exp() + 90.0;
            phase += f / SR;
            let env = (-t * 7.0).exp();
            (square(phase, 0.5) * 0.45 + noise.next() * 0.25 * (-t * 18.0).exp()) * env
        })
        .collect()
}

fn explosion_8bit() -> Vec<f32> {
    // Sample-and-hold noise whose update rate falls over time (bit-crushed rumble).
    let n = len(1.3);
    let mut noise = Noise::new(99);
    let mut held = 0.0f32;
    let mut counter = 0.0f32;
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            let rate = 9000.0 * (-t * 2.2).exp() + 500.0;
            counter += rate / SR;
            if counter >= 1.0 {
                counter -= 1.0;
                held = (noise.next() * 4.0).round() / 4.0;
            }
            held * (-t * 3.2).exp()
        })
        .collect()
}

fn sparkle() -> Vec<f32> {
    let n = len(1.1);
    let notes = [(0.0f32, 88.0f32), (0.07, 92.0), (0.14, 95.0), (0.21, 100.0)];
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            notes
                .iter()
                .filter(|(start, _)| t >= *start)
                .map(|(start, note)| {
                    let lt = t - start;
                    let f = midi(*note);
                    let env = (-lt * 6.0).exp();
                    ((2.0 * PI * f * lt).sin() + 0.35 * (2.0 * PI * f * 2.76 * lt).sin() * (-lt * 14.0).exp()) * env * 0.3
                })
                .sum::<f32>()
        })
        .collect()
}

fn whoosh() -> Vec<f32> {
    let n = len(0.95);
    let mut noise = Noise::new(1234);
    let mut bp = Biquad::new(Mode::Band, 500.0, 1.2);
    let mut lp = Biquad::new(Mode::Low, 6000.0, 0.7);
    (0..n)
        .map(|i| {
            let p = i as f32 / n as f32;
            if i % 32 == 0 {
                // Centre frequency rises then falls like something passing by.
                let c = 350.0 + 2600.0 * (PI * p).sin().powf(1.6);
                bp.set(Mode::Band, c, 1.4);
            }
            let env = (PI * p).sin().powf(2.2);
            lp.run(bp.run(noise.next())) * env * 3.0
        })
        .collect()
}

fn riser() -> Vec<f32> {
    let secs = 3.0;
    let n = len(secs);
    let mut noise = Noise::new(77);
    let mut hp = Biquad::new(Mode::High, 200.0, 0.7);
    let mut phase = 0.0f32;
    (0..n)
        .map(|i| {
            let p = i as f32 / n as f32;
            if i % 64 == 0 {
                hp.set(Mode::High, 200.0 + 5000.0 * p * p, 0.8);
            }
            let f = 180.0 * 2f32.powf(p * 3.0);
            phase += f / SR;
            let tone = (2.0 * PI * phase).sin() * 0.5 + saw(phase * 1.005) * 0.15;
            let env = p.powf(2.4);
            (tone + hp.run(noise.next()) * 0.6) * env
        })
        .collect()
}

fn sub_drop() -> Vec<f32> {
    let n = len(2.6);
    let mut phase = 0.0f32;
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            let f = 30.0 + 85.0 * (-t * 2.4).exp();
            phase += f / SR;
            let s = (2.0 * PI * phase).sin();
            // Gentle saturation adds harmonics so it reads on small speakers.
            (s * 1.6).tanh() * (-t * 1.3).exp()
        })
        .collect()
}

fn bonk() -> Vec<f32> {
    let n = len(0.42);
    let mut phase = 0.0f32;
    let mut noise = Noise::new(4242);
    let mut bp = Biquad::new(Mode::Band, 1800.0, 2.0);
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            let f = 260.0 + 700.0 * (-t * 38.0).exp();
            phase += f / SR;
            let body = ((2.0 * PI * phase).sin() + 0.3 * tri(phase * 2.0)) * (-t * 11.0).exp();
            let knock = bp.run(noise.next()) * (-t * 90.0).exp() * 2.0;
            body * 0.8 + knock
        })
        .collect()
}

fn deep_hit() -> Vec<f32> {
    let n = len(1.7);
    let mut noise = Noise::new(31337);
    let mut lp = Biquad::new(Mode::Low, 2500.0, 0.7);
    let mut phase = 0.0f32;
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            if i % 64 == 0 {
                lp.set(Mode::Low, 300.0 + 3000.0 * (-t * 6.0).exp(), 0.7);
            }
            let f = 48.0 + 60.0 * (-t * 9.0).exp();
            phase += f / SR;
            let thump = (2.0 * PI * phase).sin() * (-t * 2.6).exp();
            let crack = lp.run(noise.next()) * (-t * 7.0).exp() * 1.4;
            ((thump + crack) * 1.3).tanh()
        })
        .collect()
}

fn click() -> Vec<f32> {
    let n = len(0.06);
    let mut noise = Noise::new(5);
    let mut hp = Biquad::new(Mode::High, 2500.0, 0.7);
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            let tone = (2.0 * PI * 2100.0 * t).sin() * (-t * 140.0).exp();
            let tick = hp.run(noise.next()) * (-t * 600.0).exp();
            tone * 0.7 + tick * 0.6
        })
        .collect()
}

fn blip() -> Vec<f32> {
    let mut out = Vec::new();
    for (note, secs) in [(81.0f32, 0.11f32), (88.0, 0.24)] {
        let f = midi(note);
        for i in 0..len(secs) {
            let t = i as f32 / SR;
            let env = (-t * 14.0).exp();
            out.push(((2.0 * PI * f * t).sin() + 0.2 * (2.0 * PI * f * 2.0 * t).sin()) * env * 0.5);
        }
    }
    out
}

fn menu_select() -> Vec<f32> {
    chip_notes(&[(84.0, 0.035, 0.125), (91.0, 0.09, 0.125)], 18.0)
}

fn cave_drone() -> Vec<f32> {
    let secs = 20.0;
    let n = len(secs);
    let mut noise = Noise::new(2024);
    let mut lp = Biquad::new(Mode::Low, 180.0, 0.7);
    let mut drip_bp = Biquad::new(Mode::Band, 1400.0, 12.0);
    let mut brown = 0.0f32;
    let drips = [3.1f32, 7.8, 11.4, 15.9, 18.2];
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            brown = (brown + noise.next() * 0.02) * 0.998;
            let rumble = lp.run(brown) * 6.0;
            let lfo = 0.75 + 0.25 * (2.0 * PI * 0.07 * t).sin();
            let drone = ((2.0 * PI * 55.0 * t).sin() * 0.25 + (2.0 * PI * 82.4 * t).sin() * 0.12) * lfo;
            // Occasional water drip: a resonant ping.
            let mut drip_in = 0.0;
            for d in drips {
                if (t - d).abs() < 1.0 / SR {
                    drip_in = 1.0;
                }
            }
            let drip = drip_bp.run(drip_in) * 4.0;
            let fade = (t / 2.0).min(1.0) * ((secs - t) / 2.0).min(1.0);
            (rumble + drone + drip) * fade
        })
        .collect()
}

fn wind() -> Vec<f32> {
    let secs = 20.0;
    let n = len(secs);
    let mut noise = Noise::new(888);
    let mut bp = Biquad::new(Mode::Band, 600.0, 0.9);
    let mut lp = Biquad::new(Mode::Low, 3000.0, 0.7);
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            if i % 64 == 0 {
                let c = 450.0 + 350.0 * (2.0 * PI * 0.11 * t).sin() + 200.0 * (2.0 * PI * 0.037 * t).sin();
                bp.set(Mode::Band, c, 0.9);
            }
            let gust = 0.55 + 0.3 * (2.0 * PI * 0.09 * t).sin() + 0.15 * (2.0 * PI * 0.23 * t).sin();
            let fade = (t / 2.0).min(1.0) * ((secs - t) / 2.0).min(1.0);
            lp.run(bp.run(noise.next())) * gust * fade * 2.5
        })
        .collect()
}

fn chill_pad() -> Vec<f32> {
    // Cmaj7 - Am7 - Fmaj7 - G6, four seconds each; loops cleanly.
    let chords: [[f32; 4]; 4] = [
        [48.0, 55.0, 59.0, 64.0],
        [45.0, 52.0, 55.0, 60.0],
        [41.0, 48.0, 52.0, 57.0],
        [43.0, 50.0, 52.0, 59.0],
    ];
    let bar = 4.0f32;
    let n = len(bar * 4.0);
    let mut lp = Biquad::new(Mode::Low, 1400.0, 0.6);
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            let idx = ((t / bar) as usize).min(3);
            let lt = t - idx as f32 * bar;
            let env = (lt / 0.6).min(1.0) * ((bar - lt) / 0.5).min(1.0);
            let mut s = 0.0;
            for note in chords[idx] {
                let f = midi(note + 12.0);
                for detune in [-0.004f32, 0.004] {
                    let ph = f * (1.0 + detune) * t;
                    s += (2.0 * PI * ph).sin() * 0.6 + tri(ph) * 0.25;
                }
            }
            let wobble = 1.0 + 0.05 * (2.0 * PI * 0.25 * t).sin();
            lp.run(s * 0.12 * env * wobble)
        })
        .collect()
}

fn chase_loop() -> Vec<f32> {
    // 140 BPM, 4 bars in A minor: driving square bass, sine kick, noise hats.
    let bpm = 140.0f32;
    let beat = 60.0 / bpm;
    let eighth = beat / 2.0;
    let bars = 4.0;
    let total = beat * 4.0 * bars;
    let n = len(total);
    let bass_line = [45.0f32, 45.0, 57.0, 45.0, 48.0, 45.0, 55.0, 47.0];
    let mut noise = Noise::new(140);
    let mut hp = Biquad::new(Mode::High, 7000.0, 0.7);
    let mut phase = 0.0f32;
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            let e = (t / eighth) as usize;
            let et = t - e as f32 * eighth;
            let bar_idx = (t / (beat * 4.0)) as usize;
            let shift = if bar_idx == 3 { -2.0 } else { 0.0 };
            let f = midi(bass_line[e % 8] + shift);
            phase += f / SR;
            let bass = square(phase, 0.3) * 0.28 * (-et * 6.0).exp();

            let bt = t % beat;
            let kick_f = 50.0 + 120.0 * (-bt * 30.0).exp();
            let kick = (2.0 * PI * kick_f * bt).sin() * (-bt * 9.0).exp() * 0.8;

            let hat_on = e % 2 == 1;
            let hat = if hat_on { hp.run(noise.next()) * (-et * 45.0).exp() * 0.5 } else { hp.run(0.0) };
            bass + kick + hat
        })
        .collect()
}
