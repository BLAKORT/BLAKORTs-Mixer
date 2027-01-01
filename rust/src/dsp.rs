//! The mic's sound chain and the output protection. A faithful port of NoiseFilter.cs, VoiceGate.cs, MicFx.cs,
//! SoftClip.cs and the NAudio 3.3.0 effects they use (MIT). `tests` compares it with the C# app's recorded output.
use nnnoiseless::DenoiseState;
use std::f64::consts::PI;

pub const RATE: usize = 48_000;
const FS: f32 = RATE as f32;

fn db(v: f32) -> f32 {
    10f32.powf(v * (1.0 / 20.0))
}

/// Keeps a decaying tail out of the very slow range of tiny numbers.
fn flush(v: f32) -> f32 {
    if v.abs() < 1e-15 { 0.0 } else { v }
}

#[derive(Clone)]
struct Biquad {
    c: [f64; 5],
    x: [f32; 2],
    y: [f32; 2],
}

impl Biquad {
    fn new(a: [f64; 3], b: [f64; 3]) -> Self {
        Self { c: [b[0] / a[0], b[1] / a[0], b[2] / a[0], a[1] / a[0], a[2] / a[0]], x: [0.0; 2], y: [0.0; 2] }
    }

    fn run(&mut self, s: f32) -> f32 {
        let [a0, a1, a2, a3, a4] = self.c;
        let r = a0 * s as f64 + a1 * self.x[0] as f64 + a2 * self.x[1] as f64 - a3 * self.y[0] as f64 - a4 * self.y[1] as f64;
        self.x = [s, self.x[0]];
        self.y = [r as f32, self.y[0]];
        self.y[0]
    }

    fn low_pass(rate: f32, hz: f32, q: f32) -> Self {
        let (sin, cos) = (2.0 * PI * hz as f64 / rate as f64).sin_cos();
        let alpha = sin / (2.0 * q) as f64;
        Self::new([1.0 + alpha, -2.0 * cos, 1.0 - alpha], [(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0])
    }

    fn band_pass(hz: f32, q: f32) -> Self {
        let (sin, cos) = (2.0 * PI * hz as f64 / FS as f64).sin_cos();
        let alpha = sin / (2.0 * q) as f64;
        Self::new([1.0 + alpha, -2.0 * cos, 1.0 - alpha], [alpha, 0.0, -alpha])
    }

    fn band(kind: Band, gain_db: f32) -> Self {
        let gain = 10f64.powf((gain_db / 40.0) as f64);
        let a = gain;
        match kind {
            Band::Peak(hz, q) => {
                let (sin, cos) = (2.0 * PI * hz as f64 / FS as f64).sin_cos();
                let alpha = sin / (2.0 * q) as f64;
                Self::new([1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a], [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a])
            }
            Band::Low(hz) => {
                let (sin, cos) = (2.0 * PI * hz as f64 / FS as f64).sin_cos();
                let t = 2.0 * a.sqrt() * (sin / 2.0 * 2f64.sqrt());
                Self::new(
                    [(a + 1.0) + (a - 1.0) * cos + t, -2.0 * ((a - 1.0) + (a + 1.0) * cos), (a + 1.0) + (a - 1.0) * cos - t],
                    [a * ((a + 1.0) - (a - 1.0) * cos + t), 2.0 * a * ((a - 1.0) - (a + 1.0) * cos), a * ((a + 1.0) - (a - 1.0) * cos - t)],
                )
            }
            Band::High(hz) => {
                let (sin, cos) = (2.0 * PI * hz as f64 / FS as f64).sin_cos();
                let t = 2.0 * a.sqrt() * (sin / 2.0 * 2f64.sqrt());
                Self::new(
                    [(a + 1.0) - (a - 1.0) * cos + t, 2.0 * ((a - 1.0) - (a + 1.0) * cos), (a + 1.0) - (a - 1.0) * cos - t],
                    [a * ((a + 1.0) + (a - 1.0) * cos + t), -2.0 * a * ((a - 1.0) + (a + 1.0) * cos), a * ((a + 1.0) + (a - 1.0) * cos - t)],
                )
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Band {
    Peak(f32, f32),
    Low(f32),
    High(f32),
}

/// Lo .. Hi tone (3 bands), brightness (2), clarity.
const BANDS: [Band; 6] = [Band::Low(220.0), Band::Peak(3500.0, 0.7), Band::High(4000.0), Band::Peak(4500.0, 1.0), Band::High(10_000.0), Band::Peak(3000.0, 1.0)];
const FADE: usize = RATE / 100; // a moved knob blends over 10 ms

/// One band of one channel. A new setting is a second filter that is faded in.
struct Fading {
    active: Biquad,
    next: Option<(Biquad, usize)>,
}

impl Fading {
    fn run(&mut self, s: f32) -> f32 {
        let a = self.active.run(s);
        let Some((next, at)) = &mut self.next else { return a };
        let out = a + (next.run(s) - a) * (*at as f32 / FADE as f32);
        *at += 1;
        if *at >= FADE {
            self.active = self.next.take().unwrap().0;
        }
        out
    }
}

/// RNNoise on the mic. The left channel (Windows doubles a mono mic) in 10 ms frames, written to both channels.
/// Knob 0..2 blends it in; 2..10 also turns leftover noise down between words, up to 30 dB.
pub struct NoiseFilter {
    state: Box<DenoiseState<'static>>,
    input: Vec<f32>,
    previous: [f32; FRAME],
    hold: u32,
    closed_db: f32,
}
const FRAME: usize = DenoiseState::FRAME_SIZE;

impl NoiseFilter {
    pub fn new() -> Self {
        Self { state: DenoiseState::new(), input: Vec::with_capacity(FRAME), previous: [0.0; FRAME], hold: 0, closed_db: 0.0 }
    }

    /// A voice was heard in the last 250 ms, not just typing or a fan.
    pub fn hears_voice(&self) -> bool {
        self.hold > 0
    }

    /// Appends the stereo samples that are ready to `out`.
    pub fn run(&mut self, stereo: &[f32], knob: f32, out: &mut Vec<f32>) {
        let knob = knob.clamp(0.0, 10.0);
        let mix = (knob / 2.0).min(1.0);
        let max_db = if knob <= 2.0 { 0.0 } else { 30.0 * (knob - 2.0) / 8.0 };
        for pair in stereo.chunks_exact(2) {
            self.input.push(pair[0] * 32768.0);
            if self.input.len() < FRAME {
                continue;
            }
            let mut clean = [0f32; FRAME];
            // The voice detector sees speech one frame before it plays, so words open on time.
            if self.state.process_frame(&mut clean, &self.input) >= 0.6 {
                self.hold = 25; // stays open 250 ms
            }
            let start = self.closed_db;
            self.closed_db = if self.hold > 0 { 0.0 } else { max_db.min(self.closed_db + 2.0) };
            self.hold = self.hold.saturating_sub(1);
            for (j, clean) in clean.iter().enumerate() {
                let gain = 10f32.powf(-(start + (self.closed_db - start) * j as f32 / FRAME as f32) / 20.0);
                let v = gain * (mix * clean + (1.0 - mix) * self.previous[j]) / 32768.0;
                out.extend([v, v]);
            }
            self.previous.copy_from_slice(&self.input);
            self.input.clear();
        }
    }
}

/// The knobs on the Mic effects panel, 0..10; the pad is tone_x -1..1 and echo 0..1.
#[derive(Clone, Copy, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Fx {
    pub gate: f32,
    pub comp: f32,
    pub audibility: f32,
    pub delay: f32,
    pub tone_x: f32,
    pub echo: f32,
}

/// An app strip's FX: tone -1..1, bright 0..1, echo 0..10.
#[derive(Clone, Copy, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MusicFx {
    pub on: bool,
    pub tone: f32,
    pub bright: f32,
    pub echo: f32,
}

/// Listens to a band around 1 kHz only; opens in 1 ms, holds 200 ms, closes over 150 ms to -30 dB.
struct Gate {
    band: Biquad,
    envelope: f32,
    gain_db: f32,
    hold: u32,
    open: bool,
}

impl Gate {
    fn run(&mut self, voice: &mut [f32], knob: f32) {
        if knob <= 0.0 {
            (self.gain_db, self.open) = (0.0, true);
            return;
        }
        let open_at = 10f32.powf((-60.0 + 4.5 * knob) / 20.0);
        let close_at = open_at * 10f32.powf(-6.0 / 20.0);
        let release = (-1.0 / (0.02 * FS)).exp();
        let (up, down) = (30.0 / (1.0 / 1000.0 * FS), 30.0 / (150.0 / 1000.0 * FS));
        for s in voice.chunks_exact_mut(2) {
            let level = self.band.run((s[0] + s[1]) / 2.0).abs();
            self.envelope = if level > self.envelope { level } else { self.envelope * release + level * (1.0 - release) };
            if self.envelope >= open_at {
                (self.open, self.hold) = (true, RATE as u32 / 5);
            } else if self.hold > 0 {
                self.hold -= 1;
            } else if self.envelope < close_at {
                self.open = false;
            }
            self.gain_db = if self.open { (self.gain_db + up).min(0.0) } else { (self.gain_db - down).max(-30.0) };
            let gain = if self.gain_db == 0.0 { 1.0 } else { 10f32.powf(self.gain_db / 20.0) };
            s[0] *= gain;
            s[1] *= gain;
        }
    }
}

struct Compressor {
    ratio: f32,
    threshold: f32,
    make_up: f32,
    envelope: f32,
    mix: f32,
    on: bool,
}

impl Compressor {
    fn run(&mut self, voice: &mut [f32]) {
        const KNEE: f32 = 10.0;
        let target = if self.on { 1.0 } else { 0.0 };
        let smooth = 1.0 - (-1.0 / (10.0 * 0.001 * FS)).exp();
        let (attack, release) = ((-1.0 / (8.0 * 0.001 * FS)).exp(), (-1.0 / (150.0 * 0.001 * FS)).exp());
        let make_up = db(self.make_up);
        let settled = (self.mix - target).abs() <= 1e-4; // decided once per block, like NAudio
        for s in voice.chunks_exact_mut(2) {
            let key = s[0].abs().max(s[1].abs());
            let over = 20.0 * key.max(1e-9).log10() - self.threshold;
            let reduction = if 2.0 * over <= -KNEE {
                0.0
            } else if 2.0 * over >= KNEE {
                over - over / self.ratio
            } else {
                let x = over + KNEE * 0.5;
                (1.0 - 1.0 / self.ratio) * x * x / (2.0 * KNEE)
            };
            let c = if reduction > self.envelope { attack } else { release };
            self.envelope = flush(reduction + c * (self.envelope - reduction));
            let gain = db(-self.envelope) * make_up;
            if settled {
                if self.mix >= 1.0 {
                    s[0] *= gain;
                    s[1] *= gain;
                } else if self.mix > 0.0 {
                    let m = self.mix;
                    s.iter_mut().for_each(|v| *v += (*v * gain - *v) * m);
                }
                continue;
            }
            self.mix += smooth * (target - self.mix);
            if (target - self.mix).abs() <= 1e-4 {
                self.mix = target;
            }
            let m = self.mix;
            s.iter_mut().for_each(|v| *v += (*v * gain - *v) * m);
        }
    }
}

/// Repeating echo, 350 ms.
struct Delay {
    line: Vec<[f32; 2]>,
    at: usize,
    damp: [f32; 2],
    feedback: f32,
}

impl Delay {
    fn run(&mut self, wet: &mut [f32]) {
        const DAMP: f32 = 1.0 - 0.4 * 0.95;
        for s in wet.chunks_exact_mut(2) {
            let old = self.line[self.at];
            for c in 0..2 {
                self.damp[c] += DAMP * (old[c] - self.damp[c]);
                self.line[self.at][c] = flush(s[c] + self.damp[c] * self.feedback);
                s[c] = old[c];
            }
            self.at = (self.at + 1) % self.line.len();
        }
    }
}

/// Freeverb: 8 combs and 4 all-passes per side.
struct Reverb {
    combs: [Vec<(Vec<f32>, usize, f32)>; 2],
    passes: [Vec<(Vec<f32>, usize)>; 2],
    room: f32,
}

impl Reverb {
    fn new() -> Self {
        let size = |n: usize, side: usize| ((n + side * 23) as f32 * (FS / 44_100.0)) as usize;
        Self {
            combs: [0, 1].map(|side| [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617].map(|n| (vec![0.0; size(n, side)], 0, 0.0)).into()),
            passes: [0, 1].map(|side| [556, 441, 341, 225].map(|n| (vec![0.0; size(n, side)], 0)).into()),
            room: 0.35,
        }
    }

    fn run(&mut self, wet: &mut [f32]) {
        let feedback = self.room * 0.28 + 0.7;
        let damp = (0.5f32 * 0.4).powf(44_100.0 / FS);
        for s in wet.chunks_exact_mut(2) {
            let input = (s[0] + s[1]) * 0.015;
            for side in 0..2 {
                let mut out = 0.0;
                for (buffer, at, store) in &mut self.combs[side] {
                    let old = buffer[*at];
                    *store = flush(old * (1.0 - damp) + *store * damp);
                    buffer[*at] = input + *store * feedback;
                    *at = (*at + 1) % buffer.len();
                    out += old;
                }
                for (buffer, at) in &mut self.passes[side] {
                    let old = buffer[*at];
                    buffer[*at] = flush(out + old * 0.5);
                    *at = (*at + 1) % buffer.len();
                    out = old - out;
                }
                s[side] = out;
            }
        }
    }
}

/// The tone: BANDS for left and right.
struct Eq([Vec<Fading>; 2]);

impl Eq {
    fn new() -> Self {
        Self([0, 1].map(|_| BANDS.map(|b| Fading { active: Biquad::band(b, 0.0), next: None }).into()))
    }
    fn run(&mut self, audio: &mut [f32]) {
        for s in audio.chunks_exact_mut(2) {
            for (v, bands) in s.iter_mut().zip(&mut self.0) {
                *v = bands.iter_mut().fold(*v, |v, b| b.run(v));
            }
        }
    }
    fn set(&mut self, x: f32, bright: f32, audibility: f32) {
        let gains = [
            if x < 0.0 { -8.0 * x } else { -6.0 * x },
            if x > 0.0 { 5.0 * x } else { 2.0 * x },
            if x > 0.0 { 7.0 * x } else { 5.0 * x },
            8.0 * bright,
            8.0 * bright,
            1.2 * audibility,
        ];
        for bands in &mut self.0 {
            for (i, b) in bands.iter_mut().enumerate() {
                b.next = Some((Biquad::band(BANDS[i], gains[i]), 0));
            }
        }
    }
}

/// An app's FX: the mic's tone, and a stronger echo than the mic has. More echo does not make the music louder.
pub struct AppFx {
    applied: Option<MusicFx>,
    eq: Eq,
    reverb: Reverb,
    want: [f32; 2], // echo, and the level of the whole
    now: [f32; 2],  // glides there, so a moved knob does not click
    scratch: Vec<f32>,
}

impl AppFx {
    pub fn new() -> Self {
        Self { applied: None, eq: Eq::new(), reverb: Reverb::new(), want: [0.0, 1.0], now: [0.0, 1.0], scratch: Vec::new() }
    }

    pub fn run(&mut self, music: &mut [f32], k: MusicFx) {
        if self.applied != Some(k) {
            self.applied = Some(k);
            self.eq.set(k.tone, k.bright, 0.0);
            let much = k.echo / 10.0; // the user chose the sound at 10 by ear
            self.reverb.room = 0.35 + 0.495 * much;
            let (send, feedback) = (0.95 * much, self.reverb.room * 0.28 + 0.7);
            self.want = [send, (1.0 + 0.13 * send * send / (1.0 - feedback * feedback)).sqrt().recip()]; // 0.13: measured with music
        }
        self.eq.run(music);
        self.scratch.clear();
        self.scratch.extend_from_slice(music);
        self.reverb.run(&mut self.scratch);
        for (s, wet) in music.chunks_exact_mut(2).zip(self.scratch.chunks_exact(2)) {
            for (now, want) in self.now.iter_mut().zip(self.want) {
                *now += (want - *now) * 0.002; // about 10 ms
            }
            s.iter_mut().zip(wet).for_each(|(v, w)| *v = (*v + self.now[0] * w) * self.now[1]);
        }
    }
}

/// Order: gate, compressor, tone; then echo and reverb are added on top, so they never make the voice quieter.
pub struct MicFx {
    applied: Option<Fx>,
    gate: Gate,
    comp: Compressor,
    eq: Eq,
    delay: Delay,
    reverb: Reverb,
    delay_send: f32,
    reverb_send: f32,
    scratch: Vec<f32>,
}

impl MicFx {
    pub fn new() -> Self {
        Self {
            applied: None,
            gate: Gate { band: Biquad::band_pass(1000.0, 0.92), envelope: 0.0, gain_db: 0.0, hold: 0, open: false },
            comp: Compressor { ratio: 4.0, threshold: -18.0, make_up: 0.0, envelope: 0.0, mix: 1.0, on: true },
            eq: Eq::new(),
            delay: Delay { line: vec![[0.0; 2]; RATE * 350 / 1000], at: 0, damp: [0.0; 2], feedback: 0.4 },
            reverb: Reverb::new(),
            delay_send: 0.0,
            reverb_send: 0.0,
            scratch: Vec::new(),
        }
    }

    pub fn run(&mut self, voice: &mut [f32], fx: Fx) {
        if self.applied != Some(fx) {
            self.configure(fx);
        }
        self.gate.run(voice, fx.gate);
        self.comp.run(voice);
        self.eq.run(voice);
        // Always run, also at 0, so tails stay whole.
        for reverb in [false, true] {
            self.scratch.clear();
            self.scratch.extend_from_slice(voice);
            let amount = if reverb {
                self.reverb.run(&mut self.scratch);
                self.reverb_send
            } else {
                self.delay.run(&mut self.scratch);
                self.delay_send
            };
            if amount > 0.0 {
                voice.iter_mut().zip(&self.scratch).for_each(|(v, w)| *v += amount * w);
            }
        }
    }

    fn configure(&mut self, k: Fx) {
        self.applied = Some(k);
        self.comp.on = k.comp > 0.0;
        self.comp.ratio = 1.0 + 0.7 * k.comp;
        self.comp.threshold = -6.0 - 2.4 * k.comp;
        self.comp.make_up = 0.6 * -self.comp.threshold * (1.0 - 1.0 / self.comp.ratio);
        self.eq.set(k.tone_x, (2.0 * k.echo).min(1.0), k.audibility);
        self.delay_send = 0.08 * k.delay;
        self.delay.feedback = 0.25 + 0.035 * k.delay;
        let top = (2.0 * k.echo - 1.0).max(0.0);
        self.reverb_send = 0.3 * top;
        self.reverb.room = 0.35 + 0.25 * top;
    }
}

/// Fader position to gain: up to 100% plain volume; above it 200% = +10 dB, 300% = +20 dB.
pub fn fader_gain(fader: f32) -> f32 {
    if fader <= 1.0 { fader } else { 10f32.powf((fader - 1.0) * 10.0 / 20.0) }
}

/// What every output ends with: a limiter that sees peaks 5 ms ahead, then a soft clipper as the last safety net.
pub struct Protect {
    up: [[Biquad; 2]; 2], // 4x oversampling, to see peaks between the samples
    line: [[f32; 2]; AHEAD],
    window: std::collections::VecDeque<(f32, u64)>,
    at: u64,
    gain: f32,
}
const AHEAD: usize = RATE * 5 / 1000;

impl Protect {
    pub fn new() -> Self {
        let filter = || Biquad::low_pass(FS * 4.0, FS * 0.5 * 0.9, 0.707);
        Self { up: [0, 1].map(|_| [filter(), filter()]), line: [[0.0; 2]; AHEAD], window: Default::default(), at: 0, gain: 1.0 }
    }

    pub fn run(&mut self, audio: &mut [f32]) {
        let ceiling = db(-2.5);
        let release = (-1.0 / (80.0 * 0.001 * FS)).exp();
        for s in audio.chunks_exact_mut(2) {
            let mut peak = 0f32;
            for (v, [a, b]) in s.iter().zip(&mut self.up) {
                peak = peak.max(v.abs());
                for k in 0..4 {
                    peak = peak.max(b.run(a.run(if k == 0 { v * 4.0 } else { 0.0 })).abs());
                }
            }
            let need = if peak > ceiling { ceiling / peak } else { 1.0 };
            while self.window.back().is_some_and(|w| w.0 >= need) {
                self.window.pop_back();
            }
            self.window.push_back((need, self.at));
            while self.window[0].1 + (AHEAD as u64) < self.at {
                self.window.pop_front();
            }
            let least = self.window[0].0;
            self.gain = if least < self.gain { least } else { least + (self.gain - least) * release };
            let slot = &mut self.line[self.at as usize % AHEAD];
            let old = std::mem::replace(slot, [flush(s[0]), flush(s[1])]);
            for (v, old) in s.iter_mut().zip(old) {
                *v = soft_clip(old * self.gain);
            }
            self.at += 1;
        }
    }
}

fn soft_clip(x: f32) -> f32 {
    const KNEE: f32 = 0.8;
    let a = x.abs();
    if a <= KNEE { x } else { x.signum() * (KNEE + (1.0 - KNEE) * ((a - KNEE) / (1.0 - KNEE)).tanh()) }
}

/// Meter height 0..1 for a peak, on a -60..0 dB scale.
pub fn meter_height(peak: f32) -> f32 {
    if peak <= 0.001 { 0.0 } else { ((20.0 * peak.log10() + 60.0) / 60.0).clamp(0.0, 1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(name: &str) -> Vec<f32> {
        let bytes = std::fs::read(format!("{}/tests/golden/{name}.f32", env!("CARGO_MANIFEST_DIR"))).expect("run tests/golden first");
        bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect()
    }

    /// How far the difference is below the original's own level, in dB.
    fn compare(name: &str, ours: &[f32], least_db: f64) {
        let theirs = load(name);
        assert_eq!(ours.len(), theirs.len(), "{name}: length");
        let power = |v: &mut dyn Iterator<Item = f64>| v.map(|x| x * x).sum::<f64>().max(1e-30);
        let ratio = 10.0 * (power(&mut theirs.iter().map(|v| *v as f64)) / power(&mut ours.iter().zip(&theirs).map(|(a, b)| (a - b) as f64))).log10();
        let worst = ours.iter().zip(&theirs).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        println!("{name}: difference {ratio:.0} dB below the sound, largest {worst:.6}");
        assert!(ratio >= least_db, "{name}: only {ratio:.1} dB below");
    }

    fn effects(fx: Fx) -> Vec<f32> {
        let mut out = load("voice");
        let mut chain = MicFx::new();
        out.chunks_mut(960).for_each(|b| chain.run(b, fx));
        out
    }

    #[test]
    fn effects_match_the_original() {
        let z = Fx::default();
        for (name, fx) in [
            ("off", z),
            ("gate", Fx { gate: 5.47, ..z }),
            ("comp", Fx { comp: 6.0, ..z }),
            ("clarity", Fx { audibility: 7.0, ..z }),
            ("delay", Fx { delay: 8.0, ..z }),
            ("lo", Fx { tone_x: -0.8, echo: 0.3, ..z }),
            ("hi", Fx { tone_x: 0.9, echo: 1.0, ..z }),
            ("yours", Fx { gate: 5.4701037, comp: 1.0061706, tone_x: -0.27443138, ..z }),
        ] {
            compare(name, &effects(fx), 80.0);
        }
    }

    #[test]
    fn protection_matches_the_original() {
        let mut out: Vec<f32> = load("voice").iter().map(|v| v * fader_gain(3.0)).collect();
        let mut protect = Protect::new();
        out.chunks_mut(1920).for_each(|b| protect.run(b));
        compare("protect", &out, 80.0);
        assert!(out.iter().all(|v| v.abs() <= 1.0));
    }

    #[test]
    fn app_fx_fade_smoothly_and_do_not_get_louder() {
        let mut seed = 1u32;
        let clean: Vec<f32> = (0..RATE * 6).map(|i| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if i < RATE * 4 { (seed >> 16) as f32 / 65_536.0 * 0.2 - 0.1 } else { 0.0 } // 2 s of noise, then 1 s of silence
        }).collect();
        let play = |k: MusicFx| {
            let (mut fx, mut out) = (AppFx::new(), clean.clone());
            out.chunks_mut(960).for_each(|c| fx.run(c, k));
            out
        };
        let level = |a: &[f32]| 10.0 * (a.iter().map(|s| s * s).sum::<f32>() / a.len() as f32 + 1e-20).log10();
        let on = MusicFx { on: true, ..Default::default() };
        let plain = play(on);
        assert!(plain.iter().zip(&clean).all(|(a, b)| (a - b).abs() < 1e-4), "nothing set: the music stays as it is");
        let (music, mut tail) = (RATE * 2..RATE * 4, 0.0);
        for echo in [2.0, 5.0, 10.0] {
            let out = play(MusicFx { echo, ..on });
            let change = level(&out[music.clone()]) - level(&clean[music.clone()]);
            assert!(change.abs() < 3.0, "echo {echo}: {change} dB");
            let fade: Vec<_> = out[RATE * 4..].chunks(RATE / 5).map(level).collect();
            assert!(fade.windows(2).all(|w| w[1] < w[0]), "it must fade, not repeat: {fade:?}");
            assert!(fade[2] - level(&clean[music.clone()]) > tail - 100.0, "more echo lasts longer");
            tail = fade[2] - level(&clean[music.clone()]) + 100.0;
        }
    }

    #[test]
    fn a_voice_is_told_from_typing_and_hiss() {
        // How much of the time a voice is heard.
        let heard = |sound: &[f32]| {
            let (mut filter, mut out) = (NoiseFilter::new(), Vec::new());
            let all = sound.chunks(960).map(|c| {
                filter.run(c, 5.0, &mut out);
                filter.hears_voice() as u32 as f32
            });
            all.sum::<f32>() / (sound.len() / 960) as f32
        };
        let mut seed = 1u32;
        let mut random = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed as f32 / u32::MAX as f32 * 2.0 - 1.0
        };
        let hiss: Vec<f32> = (0..RATE * 4).map(|_| random() * 0.1).collect();
        // A key every 150 ms: a short click that fades in about 5 ms.
        let typing: Vec<f32> = (0..RATE * 4).map(|i| random() * 0.6 * (-((i % 7200) as f32) / 240.0).exp()).collect();
        let both = |mono: &[f32]| mono.iter().flat_map(|s| [*s, *s]).collect::<Vec<_>>();
        let (voice, hiss, typing) = (heard(&load("voice")), heard(&both(&hiss)), heard(&both(&typing)));
        assert!(voice > 0.4 && hiss < 0.15 && typing < 0.15, "voice {voice}, hiss {hiss}, typing {typing}");
    }

    #[test]
    fn noise_removal_matches_the_original() {
        let input = load("voice");
        for (name, knob) in [("noise0", 0.0), ("noise2", 2.0), ("noise6", 6.483262), ("noise10", 10.0)] {
            let (mut filter, mut out) = (NoiseFilter::new(), Vec::new());
            input.chunks(882).for_each(|c| filter.run(c, knob, &mut out));
            // nnnoiseless is a Rust port of the same network as rnnoise.dll, not the same build: close, not equal.
            compare(name, &out, if knob == 0.0 { 100.0 } else { 30.0 });
            let level = |v: &[f32]| 10.0 * (v.iter().map(|x| (x * x) as f64).sum::<f64>() / v.len() as f64).max(1e-12).log10();
            for (a, b) in out.chunks(19_200).zip(load(name).chunks(19_200)) {
                assert!((level(a) - level(b)).abs() < 1.5, "{name}: loudness {:.1} against {:.1} dB", level(a), level(b));
            }
        }
    }
}
