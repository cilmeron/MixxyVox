use crate::model::{
    db_to_linear, linear_to_db, BusMixMode, BusMonoState, BusState, EqBand, EqFilterType,
    HwStripState, IntelliPanMode, KaraokeMode, MeterLevel, TestSignalKind, VirtualStripState,
    CHANNELS_51, CH_FC, CH_FL, CH_FR, CH_LFE, CH_RL, CH_RR, SAMPLE_RATE, SPECTRUM_BINS,
};
use rustfft::{num_complex::Complex, Fft, FftPlanner};
use std::f32::consts::{FRAC_PI_2, TAU};
use std::sync::Arc;

pub type Frame51 = [f32; CHANNELS_51];

pub const SILENT_51: Frame51 = [0.0; CHANNELS_51];

/// Exponential one-pole parameter smoother to eliminate zipper noise / clicks.
#[derive(Debug, Clone)]
pub struct SmoothedValue {
    current: f32,
    coeff: f32,
}

impl SmoothedValue {
    pub fn new(initial: f32, time_ms: f32, sample_rate: f32) -> Self {
        let samples = (time_ms * 0.001 * sample_rate).max(1.0);
        let coeff = (-1.0 / samples).exp();
        Self {
            current: initial,
            coeff,
        }
    }

    #[inline]
    pub fn next(&mut self, target: f32) -> f32 {
        self.current = target + self.coeff * (self.current - target);
        self.current
    }
}

/// Multi-channel Direct Form II Transposed biquad filter (RBJ Audio EQ Cookbook) supporting up to 6ch 5.1.
#[derive(Debug, Clone)]
pub struct MultiBiquad<const N: usize> {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: [f32; N],
    z2: [f32; N],
}

impl<const N: usize> Default for MultiBiquad<N> {
    fn default() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: [0.0; N],
            z2: [0.0; N],
        }
    }
}

impl<const N: usize> MultiBiquad<N> {
    pub fn set_bypass(&mut self) {
        self.b0 = 1.0;
        self.b1 = 0.0;
        self.b2 = 0.0;
        self.a1 = 0.0;
        self.a2 = 0.0;
    }

    pub fn set_params(
        &mut self,
        filter_type: EqFilterType,
        freq_hz: f32,
        gain_db: f32,
        q: f32,
        sample_rate: f32,
    ) {
        let freq = freq_hz.clamp(20.0, sample_rate * 0.46);
        let q = q.clamp(0.15, 18.0);
        let w0 = TAU * freq / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * q);
        let a = 10.0_f32.powf(gain_db.clamp(-24.0, 24.0) / 40.0);

        let (b0, b1, b2, a0, a1, a2) = match filter_type {
            EqFilterType::Peaking => (
                1.0 + alpha * a,
                -2.0 * cos_w0,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos_w0,
                1.0 - alpha / a,
            ),
            EqFilterType::LowShelf => {
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                    a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                    (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                    (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
                )
            }
            EqFilterType::HighShelf => {
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                    a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                    (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                    (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
                )
            }
            EqFilterType::LowPass => (
                (1.0 - cos_w0) * 0.5,
                1.0 - cos_w0,
                (1.0 - cos_w0) * 0.5,
                1.0 + alpha,
                -2.0 * cos_w0,
                1.0 - alpha,
            ),
            EqFilterType::HighPass => (
                (1.0 + cos_w0) * 0.5,
                -(1.0 + cos_w0),
                (1.0 + cos_w0) * 0.5,
                1.0 + alpha,
                -2.0 * cos_w0,
                1.0 - alpha,
            ),
            EqFilterType::Notch => (
                1.0,
                -2.0 * cos_w0,
                1.0,
                1.0 + alpha,
                -2.0 * cos_w0,
                1.0 - alpha,
            ),
        };

        let inv_a0 = 1.0 / a0.max(1e-12);
        self.b0 = b0 * inv_a0;
        self.b1 = b1 * inv_a0;
        self.b2 = b2 * inv_a0;
        self.a1 = a1 * inv_a0;
        self.a2 = a2 * inv_a0;
    }

    #[inline]
    pub fn process_ch(&mut self, ch: usize, x: f32) -> f32 {
        let out = self.b0 * x + self.z1[ch];
        self.z1[ch] = self.b1 * x - self.a1 * out + self.z2[ch];
        self.z2[ch] = self.b2 * x - self.a2 * out;
        out
    }

    #[inline]
    pub fn process_array(&mut self, mut s: [f32; N]) -> [f32; N] {
        for ch in 0..N {
            s[ch] = self.process_ch(ch, s[ch]);
        }
        s
    }

    pub fn magnitude_db(&self, freq_hz: f32, sample_rate: f32) -> f32 {
        let w = TAU * freq_hz / sample_rate;
        let cos_w = w.cos();
        let sin_w = w.sin();
        let cos_2w = (2.0 * w).cos();
        let sin_2w = (2.0 * w).sin();

        let num_re = self.b0 + self.b1 * cos_w + self.b2 * cos_2w;
        let num_im = -(self.b1 * sin_w + self.b2 * sin_2w);
        let den_re = 1.0 + self.a1 * cos_w + self.a2 * cos_2w;
        let den_im = -(self.a1 * sin_w + self.a2 * sin_2w);

        let num_sq = num_re * num_re + num_im * num_im;
        let den_sq = (den_re * den_re + den_im * den_im).max(1e-18);
        10.0 * (num_sq / den_sq).max(1e-12).log10()
    }
}

pub type StereoBiquad = MultiBiquad<2>;
pub type Biquad51 = MultiBiquad<CHANNELS_51>;

/// Evaluate combined frequency response of a 6-band parametric EQ at `freq_hz`.
pub fn evaluate_eq_curve_db(bands: &[EqBand; 6], freq_hz: f32) -> f32 {
    let sr = SAMPLE_RATE as f32;
    let mut total_db = 0.0_f32;
    let mut tmp = StereoBiquad::default();
    for band in bands {
        if !band.enabled {
            continue;
        }
        tmp.set_params(band.filter_type, band.freq_hz, band.gain_db, band.q, sr);
        total_db += tmp.magnitude_db(freq_hz, sr);
    }
    total_db.clamp(-24.0, 24.0)
}

/// Smooth noise gate with hysteresis (matches Voicemeeter Banana 0..10 GATE knob).
#[derive(Debug, Clone)]
pub struct NoiseGate {
    env: f32,
    gain: f32,
    is_open: bool,
    hold_samples: usize,
}

impl Default for NoiseGate {
    fn default() -> Self {
        Self {
            env: 0.0,
            gain: 1.0,
            is_open: true,
            hold_samples: 0,
        }
    }
}

impl NoiseGate {
    pub fn process(&mut self, l: f32, r: f32, knob_0_10: f32, sample_rate: f32) -> (f32, f32, bool) {
        if knob_0_10 <= 0.05 {
            self.gain = 1.0;
            self.is_open = true;
            return (l, r, true);
        }

        let thresh_db = -65.0 + (knob_0_10.clamp(0.0, 10.0) / 10.0) * 53.0;
        let open_thresh = db_to_linear(thresh_db);
        let close_thresh = db_to_linear(thresh_db - 4.0);

        let level = l.abs().max(r.abs());
        let env_coeff = if level > self.env {
            (-1.0 / (0.002 * sample_rate)).exp()
        } else {
            (-1.0 / (0.050 * sample_rate)).exp()
        };
        self.env = level + env_coeff * (self.env - level);

        if self.env >= open_thresh {
            self.is_open = true;
            self.hold_samples = (0.060 * sample_rate) as usize;
        } else if self.env < close_thresh {
            if self.hold_samples > 0 {
                self.hold_samples -= 1;
            } else {
                self.is_open = false;
            }
        }

        let target_gain = if self.is_open { 1.0 } else { 0.0 };
        let g_coeff = if target_gain > self.gain {
            (-1.0 / (0.002 * sample_rate)).exp()
        } else {
            (-1.0 / (0.080 * sample_rate)).exp()
        };
        self.gain = target_gain + g_coeff * (self.gain - target_gain);

        (l * self.gain, r * self.gain, self.is_open)
    }
}

/// Soft-knee auto-makeup voice compressor (matches Voicemeeter Banana 0..10 COMP knob).
#[derive(Debug, Clone)]
pub struct AutoMakeupCompressor {
    env_db: f32,
}

impl Default for AutoMakeupCompressor {
    fn default() -> Self {
        Self { env_db: -60.0 }
    }
}

impl AutoMakeupCompressor {
    pub fn process(&mut self, l: f32, r: f32, knob_0_10: f32, sample_rate: f32) -> (f32, f32, f32) {
        if knob_0_10 <= 0.05 {
            self.env_db = -60.0;
            return (l, r, 0.0);
        }

        let amount = (knob_0_10 / 10.0).clamp(0.0, 1.0);
        let threshold_db = -6.0 - amount * 28.0;
        let ratio = 1.5 + amount * 6.5;
        let knee_db = 6.0;
        let makeup_db = amount * 11.0;

        let peak = l.abs().max(r.abs()).max(1e-6);
        let in_db = 20.0 * peak.log10();

        let coeff = if in_db > self.env_db {
            (-1.0 / (0.006 * sample_rate)).exp()
        } else {
            (-1.0 / (0.140 * sample_rate)).exp()
        };
        self.env_db = in_db + coeff * (self.env_db - in_db);

        let over_db = self.env_db - threshold_db;
        let reduction_db = if over_db <= -knee_db * 0.5 {
            0.0
        } else if over_db < knee_db * 0.5 {
            let x = over_db + knee_db * 0.5;
            ((1.0 - 1.0 / ratio) * x * x) / (2.0 * knee_db)
        } else {
            over_db * (1.0 - 1.0 / ratio)
        };

        let gain = 10.0_f32.powf((makeup_db - reduction_db) / 20.0);
        (l * gain, r * gain, reduction_db)
    }
}

/// Multi-channel linked brickwall limiter (controls peak across all 6 channels).
#[derive(Debug, Clone)]
pub struct BrickwallLimiter51 {
    gain: f32,
}

impl Default for BrickwallLimiter51 {
    fn default() -> Self {
        Self { gain: 1.0 }
    }
}

impl BrickwallLimiter51 {
    pub fn process(&mut self, mut f: Frame51, ceiling_db: f32, sample_rate: f32) -> (Frame51, f32) {
        let ceiling_lin = 10.0_f32.powf(ceiling_db.clamp(-24.0, 0.0) / 20.0);
        let mut peak = 0.0_f32;
        for &s in &f {
            peak = peak.max(s.abs());
        }
        let desired_gain = if peak > ceiling_lin {
            ceiling_lin / peak.max(1e-9)
        } else {
            1.0
        };

        if desired_gain < self.gain {
            self.gain = desired_gain;
        } else {
            let release = (-1.0 / (0.065 * sample_rate)).exp();
            self.gain = desired_gain + release * (self.gain - desired_gain);
        }

        let gr_db = if self.gain < 0.999 {
            -20.0 * self.gain.max(1e-6).log10()
        } else {
            0.0
        };

        for s in &mut f {
            *s = (*s * self.gain).clamp(-ceiling_lin, ceiling_lin);
        }
        (f, gr_db)
    }
}

/// Voicemeeter Banana IntelliPan 2D processor: Color EQ, 3D Surround Position, and Modulation.
#[derive(Debug, Clone)]
pub struct IntelliPanProcessor {
    low_shelf: StereoBiquad,
    mid_bell: StereoBiquad,
    high_shelf: StereoBiquad,
    delay_l: Vec<f32>,
    delay_r: Vec<f32>,
    write_pos: usize,
    lfo_phase: f32,
    last_mode: IntelliPanMode,
    last_x: f32,
    last_y: f32,
}

impl Default for IntelliPanProcessor {
    fn default() -> Self {
        Self {
            low_shelf: StereoBiquad::default(),
            mid_bell: StereoBiquad::default(),
            high_shelf: StereoBiquad::default(),
            delay_l: vec![0.0; 2048],
            delay_r: vec![0.0; 2048],
            write_pos: 0,
            lfo_phase: 0.0,
            last_mode: IntelliPanMode::Color,
            last_x: 99.0,
            last_y: 99.0,
        }
    }
}

impl IntelliPanProcessor {
    fn update_coeffs(&mut self, mode: IntelliPanMode, x: f32, y: f32, sample_rate: f32) {
        if mode == self.last_mode
            && (x - self.last_x).abs() < 1e-4
            && (y - self.last_y).abs() < 1e-4
        {
            return;
        }
        self.last_mode = mode;
        self.last_x = x;
        self.last_y = y;

        if mode == IntelliPanMode::Color {
            let low_db = (-x * 9.0 + y * 3.0).clamp(-12.0, 12.0);
            let mid_db = (y * 8.0).clamp(-12.0, 12.0);
            let high_db = (x * 9.0 + y * 2.0).clamp(-12.0, 12.0);
            self.low_shelf
                .set_params(EqFilterType::LowShelf, 180.0, low_db, 0.707, sample_rate);
            self.mid_bell
                .set_params(EqFilterType::Peaking, 1100.0, mid_db, 0.9, sample_rate);
            self.high_shelf
                .set_params(EqFilterType::HighShelf, 4200.0, high_db, 0.707, sample_rate);
        }
    }

    /// Processes stereo input and returns a 5.1 frame (in 3D Pos mode, Y positions front-to-rear in 5.1!).
    pub fn process_to_51(
        &mut self,
        l: f32,
        r: f32,
        mode: IntelliPanMode,
        x: f32,
        y: f32,
        sample_rate: f32,
    ) -> Frame51 {
        self.update_coeffs(mode, x, y, sample_rate);

        match mode {
            IntelliPanMode::Color => {
                if x.abs() < 0.01 && y.abs() < 0.01 {
                    return [l, r, 0.0, 0.0, 0.0, 0.0];
                }
                let s = self.low_shelf.process_array([l, r]);
                let s = self.mid_bell.process_array(s);
                let s = self.high_shelf.process_array(s);
                [s[0], s[1], 0.0, 0.0, 0.0, 0.0]
            }
            IntelliPanMode::Position3D => {
                // True 5.1 room panner! X = Left/Right, Y = Front (+1) .. Rear (-1)
                let lr_angle = (x.clamp(-1.0, 1.0) * 0.5 + 0.5) * FRAC_PI_2;
                let pan_l = lr_angle.cos() * std::f32::consts::SQRT_2;
                let pan_r = lr_angle.sin() * std::f32::consts::SQRT_2;

                // At y=0 (center): standard front stereo; y<0 blends into RL/RR rear speakers!
                let rear_send = (-y).clamp(0.0, 1.0);
                let front_gain = (1.0 - rear_send * 0.85).clamp(0.15, 1.0);
                let center_send = (y.clamp(0.0, 1.0) * (1.0 - x.abs())).clamp(0.0, 1.0) * 0.5;
                let mono = 0.5 * (l + r);

                [
                    l * pan_l * front_gain,
                    r * pan_r * front_gain,
                    mono * center_send,
                    0.0,
                    l * pan_l * rear_send,
                    r * pan_r * rear_send,
                ]
            }
            IntelliPanMode::Modulation => {
                let depth = ((x * x + y * y).sqrt()).clamp(0.0, 1.0);
                let len = self.delay_l.len();
                self.delay_l[self.write_pos] = l;
                self.delay_r[self.write_pos] = r;

                let (ol, or) = if depth < 0.02 {
                    (l, r)
                } else {
                    let rate_hz = 0.3 + ((x + 1.0) * 0.5) * 4.5;
                    self.lfo_phase = (self.lfo_phase + TAU * rate_hz / sample_rate) % TAU;
                    let mod_l = 0.5 + 0.5 * self.lfo_phase.sin();
                    let mod_r = 0.5 + 0.5 * (self.lfo_phase + FRAC_PI_2).sin();

                    let base_delay = 0.006 * sample_rate;
                    let swing = (0.008 * sample_rate) * depth;
                    let dl = self.read_delay(&self.delay_l, base_delay + mod_l * swing);
                    let dr = self.read_delay(&self.delay_r, base_delay + mod_r * swing);
                    let mix = (depth * 0.55).clamp(0.0, 0.55);
                    (l * (1.0 - mix) + dl * mix, r * (1.0 - mix) + dr * mix)
                };

                self.write_pos = (self.write_pos + 1) % len;
                [ol, or, 0.0, 0.0, 0.0, 0.0]
            }
        }
    }

    fn read_delay(&self, buf: &[f32], delay_samples: f32) -> f32 {
        let len = buf.len();
        let read_pos = (self.write_pos as f32 + len as f32 - delay_samples) % len as f32;
        let i0 = read_pos.floor() as usize % len;
        let i1 = (i0 + 1) % len;
        let frac = read_pos - read_pos.floor();
        buf[i0] * (1.0 - frac) + buf[i1] * frac
    }
}

/// Real-time 6-channel (5.1) peak + falling peak-hold meter state.
#[derive(Debug, Clone)]
pub struct MeterTracker51 {
    peaks: [f32; CHANNELS_51],
    hold_db: [f32; CHANNELS_51],
    hold_frames: [usize; CHANNELS_51],
    comp_gr_db: f32,
    limiter_gr_db: f32,
    gate_open: bool,
    pub input_channel_count: u16,
}

impl Default for MeterTracker51 {
    fn default() -> Self {
        Self {
            peaks: [0.0; CHANNELS_51],
            hold_db: [-60.0; CHANNELS_51],
            hold_frames: [0; CHANNELS_51],
            comp_gr_db: 0.0,
            limiter_gr_db: 0.0,
            gate_open: true,
            input_channel_count: 2,
        }
    }
}

impl MeterTracker51 {
    #[inline]
    pub fn push(&mut self, f: &Frame51, comp_gr: f32, lim_gr: f32, gate_open: bool) {
        for ch in 0..CHANNELS_51 {
            self.peaks[ch] = self.peaks[ch].max(f[ch].abs());
        }
        self.comp_gr_db = self.comp_gr_db.max(comp_gr);
        self.limiter_gr_db = self.limiter_gr_db.max(lim_gr);
        self.gate_open = gate_open;
    }

    pub fn snapshot_and_decay(&mut self) -> MeterLevel {
        let mut peak_db = [-60.0; CHANNELS_51];
        for ch in 0..CHANNELS_51 {
            peak_db[ch] = linear_to_db(self.peaks[ch]);
            if peak_db[ch] >= self.hold_db[ch] {
                self.hold_db[ch] = peak_db[ch];
                self.hold_frames[ch] = 90;
            } else if self.hold_frames[ch] > 0 {
                self.hold_frames[ch] -= 1;
            } else {
                self.hold_db[ch] = (self.hold_db[ch] - 0.16).max(-60.0);
            }
            self.peaks[ch] *= 0.72;
        }

        let level = MeterLevel {
            peak_db,
            hold_db: self.hold_db,
            comp_gr_db: self.comp_gr_db,
            limiter_gr_db: self.limiter_gr_db,
            gate_open: self.gate_open,
            input_channel_count: self.input_channel_count,
        };

        self.comp_gr_db *= 0.75;
        self.limiter_gr_db *= 0.75;
        level
    }
}

/// PI-controlled Adaptive Drift-Compensating 5.1 Resampler across asynchronous audio clock domains.
///
/// Smoothly tracks +/-50..500 ppm hardware crystal clock drift between capture devices, the CPU
/// mixer clock, and output DACs (HDMI/TOSLINK/USB/Bluetooth) by nudging the resampling ratio
/// within `1.0 +/- 0.008` (inaudible), eliminating periodic buffer underruns, sample-skip
/// crackles, and hard zero-fill pops.
#[derive(Debug, Clone)]
pub struct AdaptiveRingReader {
    target_fill: f64,
    avg_fill: f64,
    integral: f64,
    frac: f64,
    prev: Frame51,
    curr: Frame51,
    primed: bool,
    fade_gain: f32,
    pub underruns: u64,
    pub overruns: u64,
}

impl AdaptiveRingReader {
    pub fn new(target_fill_frames: usize) -> Self {
        let tf = target_fill_frames.max(256) as f64;
        Self {
            target_fill: tf,
            avg_fill: tf,
            integral: 0.0,
            frac: 0.0,
            prev: SILENT_51,
            curr: SILENT_51,
            primed: false,
            fade_gain: 0.0,
            underruns: 0,
            overruns: 0,
        }
    }

    pub fn set_target_fill(&mut self, target_fill_frames: usize) {
        self.target_fill = target_fill_frames.max(256) as f64;
    }

    pub fn pull<FPop>(&mut self, occ: usize, out: &mut [Frame51], mut pop_one: FPop)
    where
        FPop: FnMut() -> Option<Frame51>,
    {
        if out.is_empty() {
            return;
        }

        if !self.primed {
            if (occ as f64) < self.target_fill * 0.60 {
                out.fill(SILENT_51);
                return;
            }
            self.primed = true;
            self.avg_fill = occ as f64;
            if let Some(f0) = pop_one() {
                self.prev = f0;
                self.curr = f0;
            }
            self.frac = 0.0;
            self.fade_gain = 0.0;
        }

        let mut cur_occ = occ;
        let max_safe = (self.target_fill * 3.5) as usize;
        if cur_occ > max_safe {
            let drop = cur_occ - self.target_fill as usize;
            for _ in 0..drop {
                if pop_one().is_none() {
                    break;
                }
            }
            cur_occ = self.target_fill as usize;
            self.avg_fill = self.target_fill;
            self.overruns += 1;
        }

        let alpha = 0.015;
        self.avg_fill = self.avg_fill * (1.0 - alpha) + (cur_occ as f64) * alpha;

        let err = ((self.avg_fill - self.target_fill) / self.target_fill).clamp(-1.0, 1.0);
        self.integral = (self.integral + err * 0.00025).clamp(-0.004, 0.004);
        let ratio = (1.0 + err * 0.0045 + self.integral).clamp(0.992, 1.008);

        let mut starved_this_block = false;
        for slot in out.iter_mut() {
            self.frac += ratio;
            let mut got_sample = true;
            while self.frac >= 1.0 {
                if let Some(next) = pop_one() {
                    self.prev = self.curr;
                    self.curr = next;
                    self.frac -= 1.0;
                } else {
                    got_sample = false;
                    self.frac = 0.0;
                    break;
                }
            }

            if got_sample {
                self.fade_gain = (self.fade_gain + 1.0 / 64.0).min(1.0);
            } else {
                starved_this_block = true;
                self.fade_gain = (self.fade_gain - 1.0 / 64.0).max(0.0);
            }

            let t = self.frac as f32;
            let g = self.fade_gain;
            for c in 0..CHANNELS_51 {
                slot[c] = (self.prev[c] * (1.0 - t) + self.curr[c] * t) * g;
            }
        }

        if starved_this_block {
            self.underruns += 1;
            if self.fade_gain <= 0.001 {
                self.primed = false;
                self.integral *= 0.5;
            }
        }
    }
}

/// Complete DSP chain for a Hardware Input strip (1..3), outputting native 5.1 frames.
pub struct HwStripDsp {
    gate: NoiseGate,
    comp: AutoMakeupCompressor,
    intellipan: IntelliPanProcessor,
    limiter: BrickwallLimiter51,
    gain_smooth: SmoothedValue,
    pub meter: MeterTracker51,
}

impl Default for HwStripDsp {
    fn default() -> Self {
        Self {
            gate: NoiseGate::default(),
            comp: AutoMakeupCompressor::default(),
            intellipan: IntelliPanProcessor::default(),
            limiter: BrickwallLimiter51::default(),
            gain_smooth: SmoothedValue::new(1.0, 10.0, SAMPLE_RATE as f32),
            meter: MeterTracker51::default(),
        }
    }
}

impl HwStripDsp {
    pub fn process_block(
        &mut self,
        input: &[Frame51],
        output: &mut [Frame51],
        state: &HwStripState,
        muted_by_solo: bool,
    ) {
        let sr = SAMPLE_RATE as f32;
        let target_gain = if state.mute || muted_by_solo {
            0.0
        } else {
            db_to_linear(state.gain_db)
        };

        for i in 0..input.len() {
            let mut l = input[i][CH_FL];
            let mut r = input[i][CH_FR];

            let (gl, gr, gate_open) = self.gate.process(l, r, state.gate, sr);
            l = gl;
            r = gr;

            let (cl, cr, comp_gr) = self.comp.process(l, r, state.comp, sr);
            l = cl;
            r = cr;

            if state.mono {
                let m = 0.5 * (l + r);
                l = m;
                r = m;
            }

            let mut f = self
                .intellipan
                .process_to_51(l, r, state.intellipan_mode, state.pan_x, state.pan_y, sr);

            // Preserve any discrete FC/LFE/RL/RR if the user selected a 5.1 source on a HW strip
            if state.intellipan_mode != IntelliPanMode::Position3D {
                f[CH_FC] += input[i][CH_FC];
                f[CH_LFE] += input[i][CH_LFE];
                f[CH_RL] += input[i][CH_RL];
                f[CH_RR] += input[i][CH_RR];
            }

            let g = self.gain_smooth.next(target_gain);
            for s in &mut f {
                *s *= g;
            }

            let (limited, lim_gr) = self.limiter.process(f, state.limiter_db, sr);
            output[i] = limited;
            self.meter.push(&limited, comp_gr, lim_gr, gate_open);
        }
    }
}

/// Complete 6-channel (5.1) DSP chain for Virtual / App Input strips (VAIO, AUX).
pub struct VirtualStripDsp {
    eq_bass: Biquad51,
    eq_mid: Biquad51,
    eq_treble: Biquad51,
    karaoke_lp: StereoBiquad,
    karaoke_hp: StereoBiquad,
    limiter: BrickwallLimiter51,
    gain_smooth: SmoothedValue,
    last_eq: (f32, f32, f32),
    has_native_rear: bool,
    front_only_samples: u32,
    pub meter: MeterTracker51,
}

impl Default for VirtualStripDsp {
    fn default() -> Self {
        let sr = SAMPLE_RATE as f32;
        let mut karaoke_lp = StereoBiquad::default();
        let mut karaoke_hp = StereoBiquad::default();
        karaoke_lp.set_params(EqFilterType::LowPass, 220.0, 0.0, 0.707, sr);
        karaoke_hp.set_params(EqFilterType::HighPass, 220.0, 0.0, 0.707, sr);
        let mut meter = MeterTracker51::default();
        meter.input_channel_count = 6;
        Self {
            eq_bass: Biquad51::default(),
            eq_mid: Biquad51::default(),
            eq_treble: Biquad51::default(),
            karaoke_lp,
            karaoke_hp,
            limiter: BrickwallLimiter51::default(),
            gain_smooth: SmoothedValue::new(1.0, 10.0, sr),
            last_eq: (99.0, 99.0, 99.0),
            has_native_rear: false,
            front_only_samples: 0,
            meter,
        }
    }
}

impl VirtualStripDsp {
    pub fn process_block(
        &mut self,
        input: &[Frame51],
        output: &mut [Frame51],
        state: &VirtualStripState,
        muted_by_solo: bool,
    ) {
        let sr = SAMPLE_RATE as f32;
        if (state.eq_bass_db - self.last_eq.0).abs() > 1e-3
            || (state.eq_mid_db - self.last_eq.1).abs() > 1e-3
            || (state.eq_treble_db - self.last_eq.2).abs() > 1e-3
        {
            self.last_eq = (state.eq_bass_db, state.eq_mid_db, state.eq_treble_db);
            self.eq_bass
                .set_params(EqFilterType::LowShelf, 120.0, state.eq_bass_db, 0.707, sr);
            self.eq_mid
                .set_params(EqFilterType::Peaking, 1000.0, state.eq_mid_db, 0.85, sr);
            self.eq_treble
                .set_params(EqFilterType::HighShelf, 8000.0, state.eq_treble_db, 0.707, sr);
        }

        let target_gain = if state.mute || muted_by_solo {
            0.0
        } else {
            db_to_linear(state.gain_db)
        };

        // 5.1 Panpot balance: X = Left/Right balance, Y = Front (+1) / Rear (-1) fader balance
        let lr_angle = (state.pan_x.clamp(-1.0, 1.0) * 0.5 + 0.5) * FRAC_PI_2;
        let left_scale = (lr_angle.cos() * std::f32::consts::SQRT_2).min(1.414);
        let right_scale = (lr_angle.sin() * std::f32::consts::SQRT_2).min(1.414);
        let front_scale = (1.0 + state.pan_y.min(0.0)).clamp(0.0, 1.0);
        let rear_scale = (1.0 - state.pan_y.max(0.0)).clamp(0.0, 1.0);

        for i in 0..input.len() {
            let mut f = input[i];

            // 1. 3-Band EQ across all 5 full-bandwidth channels (keep LFE untouched except bass shelf!)
            let lfe_orig = f[CH_LFE];
            f = self.eq_bass.process_array(f);
            let lfe_after_bass = f[CH_LFE];
            f = self.eq_mid.process_array(f);
            f = self.eq_treble.process_array(f);
            f[CH_LFE] = if state.eq_bass_db.abs() > 0.05 {
                lfe_after_bass
            } else {
                lfe_orig
            };

            // 2. M.C. (Mute Center channel 3 — dialog muting in 5.1 movies, per Banana Help XML!)
            if state.mid_cut {
                f[CH_FC] = 0.0;
            }

            // 3. Karaoke voice cancellation
            match state.karaoke {
                KaraokeMode::Off => {}
                KaraokeMode::CenterCancel => {
                    let diff = (f[CH_FL] - f[CH_FR]) * 0.7;
                    f[CH_FL] = diff;
                    f[CH_FR] = -diff;
                    f[CH_FC] = 0.0;
                }
                KaraokeMode::VocalBand => {
                    let low = self.karaoke_lp.process_array([f[CH_FL], f[CH_FR]]);
                    let hi = self.karaoke_hp.process_array([f[CH_FL], f[CH_FR]]);
                    let side_hi = (hi[0] - hi[1]) * 0.7;
                    f[CH_FL] = low[0] + side_hi;
                    f[CH_FR] = low[1] - side_hi;
                    f[CH_FC] *= 0.15;
                }
            }

            // Track whether the raw strip input contains native rear surround audio (RL/RR)
            let raw_rear_peak = f[CH_RL].abs().max(f[CH_RR].abs());
            let raw_front_peak = f[CH_FL].abs().max(f[CH_FR].abs());
            if raw_rear_peak > 1e-4 {
                self.has_native_rear = true;
                self.front_only_samples = 0;
            } else if self.has_native_rear && raw_front_peak > 1e-4 {
                self.front_only_samples = self.front_only_samples.saturating_add(1);
                if self.front_only_samples >= SAMPLE_RATE * 3 {
                    self.has_native_rear = false;
                }
            }

            // 4. 5.1 Multichannel Panpot (L/R balance + Front/Rear spatial pan)
            if state.pan_x.abs() > 0.005 || state.pan_y.abs() > 0.005 {
                if self.has_native_rear {
                    // True 5.1 source: attenuate front vs rear room balance while preserving discrete stems
                    f[CH_FL] *= left_scale * front_scale;
                    f[CH_FR] *= right_scale * front_scale;
                    f[CH_FC] *= front_scale;
                    f[CH_RL] *= left_scale * rear_scale;
                    f[CH_RR] *= right_scale * rear_scale;
                } else {
                    // 2.0 stereo source: dragging down toward RL/RR spatially pans FL/FR into RL/RR
                    // instead of muting FL/FR into empty rear channels!
                    let fl_bal = (f[CH_FL] * left_scale).clamp(-1.0, 1.0);
                    let fr_bal = (f[CH_FR] * right_scale).clamp(-1.0, 1.0);
                    if state.pan_y < 0.0 {
                        let t = (-state.pan_y).clamp(0.0, 1.0) * FRAC_PI_2;
                        let fg = t.cos();
                        let rg = t.sin();
                        f[CH_FL] = fl_bal * fg;
                        f[CH_FR] = fr_bal * fg;
                        f[CH_FC] *= fg;
                        f[CH_RL] = (f[CH_RL] + fl_bal * rg).clamp(-1.0, 1.0);
                        f[CH_RR] = (f[CH_RR] + fr_bal * rg).clamp(-1.0, 1.0);
                    } else {
                        f[CH_FL] = fl_bal;
                        f[CH_FR] = fr_bal;
                    }
                }
            }

            // 5. Gain Fader
            let g = self.gain_smooth.next(target_gain);
            for s in &mut f {
                *s *= g;
            }

            // 6. 6-Channel Linked Brickwall Limiter
            let (limited, lim_gr) = self.limiter.process(f, state.limiter_db, sr);
            output[i] = limited;
            self.meter.push(&limited, 0.0, lim_gr, true);
        }
    }
}

/// Master Bus 5.1 DSP: 6-Band Full Parametric EQ (all 6 channels) + 5.1 Bus Mix Mode + Mono/Swap + Fader.
pub struct BusDsp {
    eq_filters: [Biquad51; 6],
    last_bands: [EqBand; 6],
    lfe_crossover: StereoBiquad,
    gain_smooth: SmoothedValue,
    ch_gate_smooth: [SmoothedValue; CHANNELS_51],
    auto_surround_detected: bool,
    auto_stereo_only_samples: u32,
    auto_upmix_wet: f32,
    pub meter: MeterTracker51,
}

impl Default for BusDsp {
    fn default() -> Self {
        let sr = SAMPLE_RATE as f32;
        let mut lfe_crossover = StereoBiquad::default();
        lfe_crossover.set_params(EqFilterType::LowPass, 120.0, 0.0, 0.707, sr);
        let mut meter = MeterTracker51::default();
        meter.input_channel_count = 6;
        Self {
            eq_filters: std::array::from_fn(|_| Biquad51::default()),
            last_bands: EqBand::default_6_bands(),
            lfe_crossover,
            gain_smooth: SmoothedValue::new(1.0, 10.0, sr),
            ch_gate_smooth: std::array::from_fn(|_| SmoothedValue::new(1.0, 3.0, sr)),
            auto_surround_detected: false,
            auto_stereo_only_samples: 0,
            auto_upmix_wet: 1.0,
            meter,
        }
    }
}

impl BusDsp {
    /// True when `AutoUpMix51` is currently upmixing a 2.0 stereo source; false when native 5.1 is passing through.
    pub fn auto_upmix_active(&self) -> bool {
        self.auto_upmix_wet > 0.5
    }

    pub fn process_block(&mut self, buf: &mut [Frame51], state: &BusState) {
        let sr = SAMPLE_RATE as f32;
        if state.eq_enabled {
            for (idx, band) in state.eq_bands.iter().enumerate() {
                if *band != self.last_bands[idx] {
                    self.last_bands[idx] = *band;
                    if band.enabled {
                        self.eq_filters[idx].set_params(
                            band.filter_type,
                            band.freq_hz,
                            band.gain_db,
                            band.q,
                            sr,
                        );
                    } else {
                        self.eq_filters[idx].set_bypass();
                    }
                }
            }
        }

        let target_gain = if state.mute {
            0.0
        } else {
            db_to_linear(state.gain_db)
        };

        for frame in buf.iter_mut() {
            let mut f = *frame;

            // 1. 6-Band Full Parametric Master EQ across all full-bandwidth channels
            if state.eq_enabled {
                let lfe_saved = f[CH_LFE];
                for (idx, band) in state.eq_bands.iter().enumerate() {
                    if band.enabled {
                        f = self.eq_filters[idx].process_array(f);
                    }
                }
                // Keep sub LFE clean below crossover unless low-shelf band 0 is active
                if !state.eq_bands[0].enabled || state.eq_bands[0].gain_db.abs() < 0.05 {
                    f[CH_LFE] = lfe_saved;
                }
            }

            // 2. Voicemeeter Banana 5.1 Bus Mix Modes (exact equations from VoicemeeterBanana_Help.xml!)
            match state.mix_mode {
                BusMixMode::Normal => {}
                BusMixMode::AutoUpMix51 => {
                    // Smart Auto 5.1:
                    //   - Native 5.1 source (any energy > -80 dBFS on FC/LFE/RL/RR) -> fast 15ms fade to bit-pure Normal 5.1!
                    //   - Pure 2.0 stereo source (3.0s continuous active FL/FR with silent FC/LFE/RL/RR) -> smooth 150ms fade to UpMix 5.1!
                    let l = f[CH_FL];
                    let r = f[CH_FR];
                    let sub_lr = self.lfe_crossover.process_array([l, r]);

                    let surr_peak = f[CH_FC]
                        .abs()
                        .max(f[CH_LFE].abs())
                        .max(f[CH_RL].abs())
                        .max(f[CH_RR].abs());
                    let front_peak = l.abs().max(r.abs());

                    const DETECT_THRESH: f32 = 1e-4; // -80 dBFS
                    const HOLD_STEREO_SAMPLES: u32 = SAMPLE_RATE * 3; // 3.0s active stereo hold prevents pumping in quiet 5.1 movie scenes

                    if surr_peak > DETECT_THRESH {
                        self.auto_surround_detected = true;
                        self.auto_stereo_only_samples = 0;
                    } else if self.auto_surround_detected && front_peak > DETECT_THRESH {
                        self.auto_stereo_only_samples =
                            self.auto_stereo_only_samples.saturating_add(1);
                        if self.auto_stereo_only_samples >= HOLD_STEREO_SAMPLES {
                            self.auto_surround_detected = false;
                        }
                    }

                    if self.auto_surround_detected {
                        self.auto_upmix_wet = (self.auto_upmix_wet - 1.0 / (0.015 * sr)).max(0.0);
                    } else {
                        self.auto_upmix_wet = (self.auto_upmix_wet + 1.0 / (0.150 * sr)).min(1.0);
                    }

                    let w = self.auto_upmix_wet;
                    if w > 1e-5 {
                        let sub = 0.5 * (sub_lr[0] + sub_lr[1]);
                        f[CH_FC] = (f[CH_FC] + w * 0.25 * (l + r)).clamp(-1.0, 1.0);
                        f[CH_LFE] = (f[CH_LFE] + w * 0.65 * sub).clamp(-1.0, 1.0);
                        f[CH_RL] = (f[CH_RL] + w * 0.65 * (l - r)).clamp(-1.0, 1.0);
                        f[CH_RR] = (f[CH_RR] + w * 0.65 * (r - l)).clamp(-1.0, 1.0);
                    }
                }
                BusMixMode::UpMix51Tv => {
                    // TV Mix 5.1: turns stereo sources into rich 5.1 (preserves existing surround too)
                    let l = f[CH_FL];
                    let r = f[CH_FR];
                    let sub_lr = self.lfe_crossover.process_array([l, r]);
                    let sub = 0.5 * (sub_lr[0] + sub_lr[1]);
                    f[CH_FC] = (f[CH_FC] + 0.25 * (l + r)).clamp(-1.0, 1.0);
                    f[CH_LFE] = (f[CH_LFE] + 0.65 * sub).clamp(-1.0, 1.0);
                    f[CH_RL] = (f[CH_RL] + 0.65 * (l - r)).clamp(-1.0, 1.0);
                    f[CH_RR] = (f[CH_RR] + 0.65 * (r - l)).clamp(-1.0, 1.0);
                }
                BusMixMode::UpMix21 => {
                    let sub_lr = self.lfe_crossover.process_array([f[CH_FL], f[CH_FR]]);
                    f[CH_LFE] = (f[CH_LFE] + 0.65 * (sub_lr[0] + sub_lr[1]) * 0.5).clamp(-1.0, 1.0);
                }
                BusMixMode::MixDownA => {
                    // LEFT = FL + 0.70*FC + LFE + RL, RIGHT = FR + 0.70*FC + LFE + RR (normalized)
                    let l = (f[CH_FL] + 0.707 * f[CH_FC] + 0.5 * f[CH_LFE] + 0.707 * f[CH_RL])
                        * 0.75;
                    let r = (f[CH_FR] + 0.707 * f[CH_FC] + 0.5 * f[CH_LFE] + 0.707 * f[CH_RR])
                        * 0.75;
                    f = [l, r, 0.0, 0.0, 0.0, 0.0];
                }
                BusMixMode::MixDownB => {
                    let l = (f[CH_FL] + 0.707 * f[CH_FC] + 0.5 * f[CH_LFE] + 0.5 * f[CH_RL])
                        * 0.75;
                    let r = (f[CH_FR] + 0.707 * f[CH_FC] + 0.5 * f[CH_LFE] + 0.5 * f[CH_RR])
                        * 0.75;
                    f = [l, r, 0.0, 0.0, 0.0, 0.0];
                }
                BusMixMode::StereoRepeat => {
                    f[CH_RL] = f[CH_FL];
                    f[CH_RR] = f[CH_FR];
                    f[CH_FC] = 0.5 * (f[CH_FL] + f[CH_FR]);
                }
                BusMixMode::CenterOnly => {
                    let c = f[CH_FC];
                    f = [c, c, c, 0.0, 0.0, 0.0];
                }
                BusMixMode::LfeOnly => {
                    let sub = f[CH_LFE];
                    f = [sub, sub, 0.0, sub, 0.0, 0.0];
                }
                BusMixMode::RearOnly => {
                    f = [f[CH_RL], f[CH_RR], 0.0, 0.0, f[CH_RL], f[CH_RR]];
                }
            }

            // 3. Dedicated MONO / Swap L-R toggle
            match state.mono_state {
                BusMonoState::Stereo => {}
                BusMonoState::Mono => {
                    let m = 0.5 * (f[CH_FL] + f[CH_FR]);
                    f[CH_FL] = m;
                    f[CH_FR] = m;
                    let rm = 0.5 * (f[CH_RL] + f[CH_RR]);
                    f[CH_RL] = rm;
                    f[CH_RR] = rm;
                }
                BusMonoState::SwapLR => {
                    f.swap(CH_FL, CH_FR);
                    f.swap(CH_RL, CH_RR);
                }
            }

            // 4. Per-Speaker Isolation (Solo) & Mute (post-MixMode so you can isolate any of L, R, C, LFE, RL, RR!)
            let any_ch_solo = state.channel_solo.iter().any(|&s| s);
            for ch in 0..CHANNELS_51 {
                let active = !state.channel_mute[ch] && (!any_ch_solo || state.channel_solo[ch]);
                let cg = self.ch_gate_smooth[ch].next(if active { 1.0 } else { 0.0 });
                f[ch] *= cg;
            }

            // 5. Master Bus Gain + Safety Soft Limiter
            let g = self.gain_smooth.next(target_gain);
            for s in &mut f {
                *s = (*s * g).clamp(-1.0, 1.0);
            }

            *frame = f;
            self.meter.push(&f, 0.0, 0.0, true);
        }
    }
}

/// Downmixes a 5.1 frame to stereo (ITU-R BS.775) for stereo shared endpoints or stereo WAV.
#[inline]
pub fn downmix_51_to_stereo(f: &Frame51) -> (f32, f32) {
    let l = (f[CH_FL] + 0.7071 * f[CH_FC] + 0.5 * f[CH_LFE] + 0.7071 * f[CH_RL]).clamp(-1.0, 1.0);
    let r = (f[CH_FR] + 0.7071 * f[CH_FC] + 0.5 * f[CH_LFE] + 0.7071 * f[CH_RR]).clamp(-1.0, 1.0);
    (l, r)
}

/// Real-time 1024-pt Hann-windowed FFT spectrum analyzer for the 6-Band Parametric EQ window.
pub struct SpectrumAnalyzer {
    fft: Arc<dyn Fft<f32>>,
    ring: Vec<f32>,
    pos: usize,
    window: Vec<f32>,
    scratch: Vec<Complex<f32>>,
    smoothed_db: [f32; SPECTRUM_BINS],
}

impl Default for SpectrumAnalyzer {
    fn default() -> Self {
        const N: usize = 1024;
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(N);
        let window = (0..N)
            .map(|i| 0.5 * (1.0 - (TAU * i as f32 / (N - 1) as f32).cos()))
            .collect();
        Self {
            fft,
            ring: vec![0.0; N],
            pos: 0,
            window,
            scratch: vec![Complex::new(0.0, 0.0); N],
            smoothed_db: [-90.0; SPECTRUM_BINS],
        }
    }
}

impl SpectrumAnalyzer {
    pub fn push_block(&mut self, frames: &[Frame51]) {
        let n = self.ring.len();
        for f in frames {
            let (l, r) = downmix_51_to_stereo(f);
            self.ring[self.pos] = 0.5 * (l + r);
            self.pos = (self.pos + 1) % n;
        }
    }

    pub fn compute_bins(&mut self) -> [f32; SPECTRUM_BINS] {
        let n = self.ring.len();
        for i in 0..n {
            let sample = self.ring[(self.pos + i) % n] * self.window[i];
            self.scratch[i] = Complex::new(sample, 0.0);
        }
        self.fft.process(&mut self.scratch);

        let sr = SAMPLE_RATE as f32;
        let min_f = 20.0_f32;
        let max_f = 20_000.0_f32;
        let ratio = (max_f / min_f).ln();

        for b in 0..SPECTRUM_BINS {
            let f0 = min_f * (ratio * b as f32 / SPECTRUM_BINS as f32).exp();
            let f1 = min_f * (ratio * (b + 1) as f32 / SPECTRUM_BINS as f32).exp();
            let k0 = ((f0 * n as f32 / sr).floor() as usize).clamp(1, n / 2 - 1);
            let k1 = ((f1 * n as f32 / sr).ceil() as usize).clamp(k0 + 1, n / 2);

            let mut max_mag = 0.0_f32;
            for k in k0..k1 {
                let mag = self.scratch[k].norm() / (n as f32 * 0.25);
                if mag > max_mag {
                    max_mag = mag;
                }
            }
            let db = if max_mag <= 1e-5 {
                -90.0
            } else {
                (20.0 * max_mag.log10()).clamp(-90.0, 6.0)
            };
            self.smoothed_db[b] = self.smoothed_db[b] * 0.72 + db * 0.28;
        }
        self.smoothed_db
    }
}

/// Built-in 5.1 surround test generator (including 6-speaker sweep FL->C->FR->RR->RL->LFE).
#[derive(Debug, Clone)]
pub struct TestSignalGenerator {
    phase: f64,
    sweep_sample: u64,
    b0: f32,
    b1: f32,
    b2: f32,
    rng_state: u32,
}

impl Default for TestSignalGenerator {
    fn default() -> Self {
        Self {
            phase: 0.0,
            sweep_sample: 0,
            b0: 0.0,
            b1: 0.0,
            b2: 0.0,
            rng_state: 0x1234_5678,
        }
    }
}

impl TestSignalGenerator {
    fn next_white(&mut self) -> f32 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng_state = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    /// Fills `out` with 5.1 test audio and returns the active speaker label if running 5.1 sweep.
    pub fn fill_block(&mut self, kind: TestSignalKind, out: &mut [Frame51]) -> Option<&'static str> {
        let sr = SAMPLE_RATE as f64;
        let mut active_speaker = None;

        // Clockwise room sweep order: FL -> Center -> FR -> RR -> RL -> LFE Sub
        const SWEEP_ORDER: [(usize, &'static str, f64); 6] = [
            (CH_FL, "Front Left (FL)", 440.0),
            (CH_FC, "Center (FC)", 523.25),
            (CH_FR, "Front Right (FR)", 659.25),
            (CH_RR, "Rear Right (RR)", 587.33),
            (CH_RL, "Rear Left (RL)", 392.00),
            (CH_LFE, "Subwoofer (LFE 65 Hz)", 65.0),
        ];
        const STEP_SAMPLES: u64 = SAMPLE_RATE as u64 * 2; // 2 seconds per speaker

        for frame in out.iter_mut() {
            *frame = SILENT_51;
            match kind {
                TestSignalKind::Surround51Sweep => {
                    let step = ((self.sweep_sample / STEP_SAMPLES) % 6) as usize;
                    let pos_in_step = (self.sweep_sample % STEP_SAMPLES) as f64 / STEP_SAMPLES as f64;
                    let (ch, label, freq) = SWEEP_ORDER[step];
                    active_speaker = Some(label);

                    // Smooth raised-cosine envelope with 25% silence gap between speakers
                    let env = if pos_in_step < 0.05 {
                        (pos_in_step / 0.05) as f32
                    } else if pos_in_step < 0.72 {
                        1.0
                    } else if pos_in_step < 0.80 {
                        ((0.80 - pos_in_step) / 0.08) as f32
                    } else {
                        0.0
                    };
                    let amp = if ch == CH_LFE { 0.42 } else { 0.28 };
                    let s = ((self.phase * freq * std::f64::consts::TAU).sin() as f32) * amp * env;
                    frame[ch] = s;
                    self.phase = (self.phase + 1.0 / sr) % 10.0;
                    self.sweep_sample = self.sweep_sample.wrapping_add(1);
                }
                TestSignalKind::Sine440 => {
                    let s = ((self.phase * 440.0 * std::f64::consts::TAU).sin() as f32) * 0.25;
                    frame[CH_FL] = s;
                    frame[CH_FR] = s;
                    self.phase = (self.phase + 1.0 / sr) % 1.0;
                }
                TestSignalKind::WarmChord => {
                    let t = self.phase;
                    let env = (0.65 + 0.35 * (t * std::f64::consts::TAU * 0.4).sin()) as f32;
                    let f1 = (t * std::f64::consts::TAU * 220.0).sin() as f32;
                    let f2 = (t * std::f64::consts::TAU * 261.63).sin() as f32;
                    let f3 = (t * std::f64::consts::TAU * 329.63).sin() as f32;
                    let f4 = (t * std::f64::consts::TAU * 493.88).sin() as f32;
                    frame[CH_FL] = (0.35 * f1 + 0.30 * f2 + 0.20 * f3 + 0.15 * f4) * 0.28 * env;
                    frame[CH_FR] = (0.35 * f1 + 0.20 * f2 + 0.30 * f3 + 0.15 * f4) * 0.28 * env;
                    self.phase = (self.phase + 1.0 / sr) % 10.0;
                }
                TestSignalKind::PinkNoise => {
                    let white = self.next_white();
                    self.b0 = 0.99765 * self.b0 + white * 0.0990460;
                    self.b1 = 0.96300 * self.b1 + white * 0.2965164;
                    self.b2 = 0.57000 * self.b2 + white * 1.0526913;
                    let pink = (self.b0 + self.b1 + self.b2 + white * 0.1848) * 0.06;
                    frame[CH_FL] = pink;
                    frame[CH_FR] = pink;
                }
            }
        }
        active_speaker
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_biquad_peaking_boosts_target_frequency() {
        let mut eq = StereoBiquad::default();
        eq.set_params(EqFilterType::Peaking, 1000.0, 6.0, 1.4, SAMPLE_RATE as f32);
        let at_1k = eq.magnitude_db(1000.0, SAMPLE_RATE as f32);
        let at_100 = eq.magnitude_db(100.0, SAMPLE_RATE as f32);
        assert!((at_1k - 6.0).abs() < 0.2, "expected ~+6 dB at 1kHz, got {at_1k}");
        assert!(at_100.abs() < 0.5, "expected ~0 dB at 100Hz, got {at_100}");
    }

    #[test]
    fn test_brickwall_limiter_clamps_51_peaks() {
        let mut lim = BrickwallLimiter51::default();
        let ceiling_db = -6.0;
        let ceiling_lin = db_to_linear(ceiling_db);
        for _ in 0..512 {
            let (out, gr) = lim.process(
                [0.95, -0.95, 0.8, 0.9, -0.7, 0.85],
                ceiling_db,
                SAMPLE_RATE as f32,
            );
            for s in out {
                assert!(s.abs() <= ceiling_lin + 1e-5);
            }
            assert!(gr > 4.0);
        }
    }

    #[test]
    fn test_virtual_strip_preserves_discrete_51_and_mutes_center() {
        let mut dsp = VirtualStripDsp::default();
        let mut st = VirtualStripState::new(20, 1, Some(1));
        let input = vec![[0.2, 0.3, 0.6, 0.4, 0.15, 0.25]; 256];
        let mut out = vec![SILENT_51; 256];

        // Normal pass-through preserves all 6 channels
        for _ in 0..8 {
            dsp.process_block(&input, &mut out, &st, false);
        }
        assert!((out[255][CH_FC] - 0.6).abs() < 0.02);
        assert!((out[255][CH_LFE] - 0.4).abs() < 0.02);
        assert!((out[255][CH_RL] - 0.15).abs() < 0.02);

        // M.C. mutes discrete Center channel only
        st.mid_cut = true;
        dsp.process_block(&input, &mut out, &st, false);
        assert!(out[255][CH_FC].abs() < 1e-5, "Center should be muted");
        assert!((out[255][CH_FL] - 0.2).abs() < 0.02, "FL should remain intact");
    }

    #[test]
    fn test_bus_upmix_51_creates_center_lfe_and_surrounds() {
        let mut bus_dsp = BusDsp::default();
        let mut bus = BusState::new(1, 1);
        bus.mix_mode = BusMixMode::UpMix51Tv;

        // Stereo input with 80 Hz bass + stereo difference
        let mut frames = vec![SILENT_51; 512];
        for (i, f) in frames.iter_mut().enumerate() {
            let t = i as f32 / SAMPLE_RATE as f32;
            let bass = (t * TAU * 80.0).sin() * 0.4;
            let lead_l = (t * TAU * 600.0).sin() * 0.3;
            f[CH_FL] = bass + lead_l;
            f[CH_FR] = bass - lead_l;
        }
        bus_dsp.process_block(&mut frames, &bus);

        let max_fc = frames.iter().map(|f| f[CH_FC].abs()).fold(0.0_f32, f32::max);
        let max_lfe = frames.iter().map(|f| f[CH_LFE].abs()).fold(0.0_f32, f32::max);
        let max_rl = frames.iter().map(|f| f[CH_RL].abs()).fold(0.0_f32, f32::max);
        assert!(max_fc > 0.1, "expected Center dialog energy");
        assert!(max_lfe > 0.1, "expected low-passed LFE energy");
        assert!(max_rl > 0.1, "expected Surround RL energy");
    }

    #[test]
    fn test_bus_auto_upmix_51_switches_between_20_and_51() {
        let mut bus_dsp = BusDsp::default();
        let mut bus = BusState::new(1, 1);
        bus.mix_mode = BusMixMode::AutoUpMix51;

        // 1. Pure 2.0 stereo source -> should upmix immediately into Center, LFE, and Surrounds
        let mut stereo_blk = vec![SILENT_51; 512];
        for (i, f) in stereo_blk.iter_mut().enumerate() {
            let t = i as f32 / SAMPLE_RATE as f32;
            let bass = (t * TAU * 80.0).sin() * 0.4;
            let lead = (t * TAU * 600.0).sin() * 0.3;
            f[CH_FL] = bass + lead;
            f[CH_FR] = bass - lead;
        }
        bus_dsp.process_block(&mut stereo_blk, &bus);
        assert!(bus_dsp.auto_upmix_active(), "2.0 source should engage UpMix");
        assert!(
            stereo_blk.iter().map(|f| f[CH_RL].abs()).fold(0.0_f32, f32::max) > 0.1,
            "2.0 source should produce surround RL energy"
        );

        // 2. Real 5.1 source arrives (FL=0.4, FR=-0.4, FC=0.5, LFE=0.0, RL=0.0, RR=0.0)
        //    Within 20 ms (~960 samples), upmix must crossfade completely to 0.0 so LFE/RL/RR stay 0.0!
        let mut five1_blk = vec![[0.4, -0.4, 0.5, 0.0, 0.0, 0.0]; 1200];
        bus_dsp.process_block(&mut five1_blk, &bus);
        assert!(
            !bus_dsp.auto_upmix_active(),
            "Real 5.1 source should disengage UpMix rapidly"
        );
        let tail = five1_blk[1199];
        assert!((tail[CH_FC] - 0.5).abs() < 1e-4, "FC must pass untouched: {}", tail[CH_FC]);
        assert!(tail[CH_RL].abs() < 1e-5, "RL must stay pure 0.0 in 5.1 passthrough: {}", tail[CH_RL]);
        assert!(tail[CH_LFE].abs() < 1e-5, "LFE must stay pure 0.0 in 5.1 passthrough: {}", tail[CH_LFE]);

        // 3. Momentary 1.0s stereo-only moment in a 5.1 movie should stay in pure 5.1 (no pumping)
        let mut short_stereo = vec![[0.3, -0.3, 0.0, 0.0, 0.0, 0.0]; SAMPLE_RATE as usize];
        bus_dsp.process_block(&mut short_stereo, &bus);
        assert!(
            !bus_dsp.auto_upmix_active(),
            "1s stereo pause during 5.1 movie must hold Normal 5.1"
        );

        // 4. After 2.5s more continuous 2.0-only audio (> 3.0s total), smoothly re-engages UpMix 5.1
        let mut long_stereo = vec![[0.3, -0.3, 0.0, 0.0, 0.0, 0.0]; (SAMPLE_RATE as usize) * 3];
        bus_dsp.process_block(&mut long_stereo, &bus);
        assert!(
            bus_dsp.auto_upmix_active(),
            "Sustained 2.0 stereo source should smoothly re-engage UpMix 5.1"
        );
        assert!(
            long_stereo.last().unwrap()[CH_RL].abs() > 0.25,
            "Re-engaged UpMix should feed surrounds again"
        );
    }

    #[test]
    fn test_virtual_strip_51_panpot_moves_stereo_to_rears() {
        let mut dsp = VirtualStripDsp::default();
        let mut st = VirtualStripState::new(20, 1, Some(1));
        // Drag 5.1 PANPOT to Rear Left (RL: pan_x = -1.0, pan_y = -1.0)
        st.pan_x = -1.0;
        st.pan_y = -1.0;

        let input = vec![[0.5, 0.5, 0.0, 0.0, 0.0, 0.0]; 256];
        let mut out = vec![SILENT_51; 256];
        for _ in 0..4 {
            dsp.process_block(&input, &mut out, &st, false);
        }
        assert!(out[255][CH_RL] > 0.4, "RL should receive panned stereo audio: {}", out[255][CH_RL]);
        assert!(out[255][CH_FL].abs() < 1e-4, "FL should be panned out: {}", out[255][CH_FL]);
        assert!(out[255][CH_RR].abs() < 1e-4, "RR should be quiet when panned hard left: {}", out[255][CH_RR]);

        // Drag 5.1 PANPOT to Rear Right (RR: pan_x = +1.0, pan_y = -1.0)
        st.pan_x = 1.0;
        st.pan_y = -1.0;
        for _ in 0..4 {
            dsp.process_block(&input, &mut out, &st, false);
        }
        assert!(out[255][CH_RR] > 0.4, "RR should receive panned stereo audio: {}", out[255][CH_RR]);
        assert!(out[255][CH_RL].abs() < 1e-4, "RL should be quiet when panned hard right: {}", out[255][CH_RL]);
    }

    #[test]
    fn test_bus_channel_isolation_and_mute() {
        let mut bus_dsp = BusDsp::default();
        let mut bus = BusState::new(1, 1);
        bus.mix_mode = BusMixMode::Normal;

        // 1. Isolate LFE only
        bus.channel_solo[CH_LFE] = true;
        let mut frames = vec![[0.5, 0.5, 0.5, 0.4, 0.5, 0.5]; 2048];
        bus_dsp.process_block(&mut frames, &bus);
        let tail = frames[2047];
        assert!((tail[CH_LFE] - 0.4).abs() < 1e-3, "LFE should pass at unity");
        for ch in [CH_FL, CH_FR, CH_FC, CH_RL, CH_RR] {
            assert!(tail[ch].abs() < 1e-3, "non-soloed channel {ch} should be silent");
        }

        // 2. Isolate both Rear speakers (RL + RR)
        bus.clear_channel_filters();
        bus.channel_solo[CH_RL] = true;
        bus.channel_solo[CH_RR] = true;
        let mut frames2 = vec![[0.5, 0.5, 0.5, 0.4, 0.6, 0.7]; 2048];
        bus_dsp.process_block(&mut frames2, &bus);
        let t2 = frames2[2047];
        assert!((t2[CH_RL] - 0.6).abs() < 1e-3 && (t2[CH_RR] - 0.7).abs() < 1e-3);
        assert!(t2[CH_FL].abs() < 1e-3 && t2[CH_FR].abs() < 1e-3 && t2[CH_FC].abs() < 1e-3 && t2[CH_LFE].abs() < 1e-3);

        // 3. Mute Center only (no solos active)
        bus.clear_channel_filters();
        bus.channel_mute[CH_FC] = true;
        let mut frames3 = vec![[0.5, 0.5, 0.5, 0.4, 0.6, 0.7]; 2048];
        bus_dsp.process_block(&mut frames3, &bus);
        let t3 = frames3[2047];
        assert!(t3[CH_FC].abs() < 1e-3, "Center should be muted");
        assert!((t3[CH_FL] - 0.5).abs() < 1e-3 && (t3[CH_RR] - 0.7).abs() < 1e-3);
    }

    #[test]
    fn test_adaptive_ring_reader_absorbs_clock_drift_without_glitches() {
        use std::collections::VecDeque;

        for drift_ppm in [300.0_f64, -300.0_f64] {
            let mut q: VecDeque<Frame51> = VecDeque::with_capacity(8192);
            let target = 1440usize;
            for _ in 0..target {
                q.push_back([0.25; 6]);
            }
            let mut reader = AdaptiveRingReader::new(target);
            let mut out = [SILENT_51; 256];
            let prod_per_tick = 256.0 * (1.0 + drift_ppm / 1_000_000.0);
            let mut prod_acc = 0.0_f64;

            for _ in 0..1875 {
                prod_acc += prod_per_tick;
                let n_push = prod_acc.floor() as usize;
                prod_acc -= n_push as f64;
                for _ in 0..n_push {
                    q.push_back([0.25; 6]);
                }
                let occ = q.len();
                reader.pull(occ, &mut out, || q.pop_front());
            }

            assert_eq!(reader.underruns, 0, "drift {drift_ppm}ppm caused underruns");
            assert_eq!(reader.overruns, 0, "drift {drift_ppm}ppm caused overruns");
            let final_fill = q.len() as isize;
            assert!(
                (final_fill - target as isize).abs() < 350,
                "drift {drift_ppm}ppm left fill at {final_fill} (target {target})"
            );
        }
    }
}
