use biquad::{Biquad, Coefficients, DirectForm1, ToHertz, Type, Q_BUTTERWORTH_F32};

/// Four DJ-style band gains. `1.0` = unity, `0.0` = kill that band.
#[derive(Clone, Copy, Debug)]
pub struct EqGains {
    pub low: f32,
    pub low_mid: f32,
    pub hi_mid: f32,
    pub hi: f32,
}

impl Default for EqGains {
    fn default() -> Self {
        Self {
            low: 1.0,
            low_mid: 1.0,
            hi_mid: 1.0,
            hi: 1.0,
        }
    }
}

impl EqGains {
    pub fn clamped(self) -> Self {
        Self {
            low: self.low.clamp(0.0, 2.0),
            low_mid: self.low_mid.clamp(0.0, 2.0),
            hi_mid: self.hi_mid.clamp(0.0, 2.0),
            hi: self.hi.clamp(0.0, 2.0),
        }
    }

    pub fn is_unity(&self) -> bool {
        (self.low - 1.0).abs()
            + (self.low_mid - 1.0).abs()
            + (self.hi_mid - 1.0).abs()
            + (self.hi - 1.0).abs()
            < 0.02
    }
}

/// Crossover points in Hz: low | low-mid | hi-mid | hi.
const LOW_HZ: f32 = 250.0;
const MID_HZ: f32 = 2000.0;
const HI_HZ: f32 = 6000.0;

/// How long a knob change takes to arrive, so turning one never clicks.
const RAMP_SECS: f32 = 0.008;

/// Filter coefficients that can never fail: a cut-off is pulled below the
/// Nyquist limit for low sample rates (an 11 kHz voice memo or an 8 kHz
/// Bluetooth headset would otherwise make the maths refuse and the app die).
fn filter(kind: Type<f32>, sample_rate: u32, cutoff_hz: f32) -> DirectForm1<f32> {
    let fs_hz = (sample_rate as f32).max(1000.0);
    let f0 = cutoff_hz.min(fs_hz * 0.45);
    DirectForm1::new(
        Coefficients::from_params(kind, fs_hz.hz(), f0.hz(), Q_BUTTERWORTH_F32)
            .expect("cut-off is below Nyquist after clamping"),
    )
}

/// One crossover (Linkwitz-Riley, 24 dB per octave): two Butterworth filters
/// in a row each way. Its halves add up to the input at the same level.
pub(crate) struct Crossover {
    low: [DirectForm1<f32>; 2],
    high: [DirectForm1<f32>; 2],
}

impl Crossover {
    pub(crate) fn new(sample_rate: u32, cutoff_hz: f32) -> Self {
        let pair = |kind| {
            [
                filter(kind, sample_rate, cutoff_hz),
                filter(kind, sample_rate, cutoff_hz),
            ]
        };
        Self {
            low: pair(Type::LowPass),
            high: pair(Type::HighPass),
        }
    }

    /// `(below, above)` the cut-off.
    pub(crate) fn run(&mut self, x: f32) -> (f32, f32) {
        let low = self.low[0].run(x);
        let high = self.high[0].run(x);
        (self.low[1].run(low), self.high[1].run(high))
    }
}

/// Splits a signal into Qinip's four bands, which add back up to the original
/// at every frequency.
///
/// A crossover shifts the phase around its own cut-off. Split at 2 kHz first,
/// the lower half never passes the 6 kHz crossover and the upper half never
/// passes the 250 Hz one, so each gets an all-pass with the shift it missed.
/// Without that the bands partly cancel where they meet.
pub struct BandSplitter {
    mid: Crossover,
    low: Crossover,
    hi: Crossover,
    low_align: DirectForm1<f32>,
    hi_align: DirectForm1<f32>,
}

impl BandSplitter {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            mid: Crossover::new(sample_rate, MID_HZ),
            low: Crossover::new(sample_rate, LOW_HZ),
            hi: Crossover::new(sample_rate, HI_HZ),
            low_align: filter(Type::AllPass, sample_rate, HI_HZ),
            hi_align: filter(Type::AllPass, sample_rate, LOW_HZ),
        }
    }

    /// `[low, low_mid, hi_mid, hi]` for one sample. Stateful: call in order.
    pub fn run(&mut self, sample: f32) -> [f32; 4] {
        let (below, above) = self.mid.run(sample);
        let (low, low_mid) = self.low.run(self.low_align.run(below));
        let (hi_mid, hi) = self.hi.run(self.hi_align.run(above));
        [low, low_mid, hi_mid, hi]
    }
}

/// Per-channel live EQ.
///
/// Each knob scales its own band and the bands are added up again: flat with
/// the knobs at 100 %, silence with all of them at 0. With every knob near
/// 100 % the sample passes through untouched (bit-identical).
pub struct LiveEq {
    bands: BandSplitter,
    /// The gains in use right now, on their way to what the knobs say.
    gains: [f32; 4],
    /// 0 = untouched sample, 1 = through the bands.
    wet: f32,
    /// False until the first sample, which takes the knobs as they are.
    started: bool,
    ramp: f32,
}

impl LiveEq {
    pub fn new(sample_rate: u32) -> Self {
        let samples = RAMP_SECS * (sample_rate as f32).max(1000.0);
        Self {
            bands: BandSplitter::new(sample_rate),
            gains: [1.0; 4],
            wet: 0.0,
            started: false,
            ramp: 1.0 - (-1.0 / samples).exp(),
        }
    }

    pub fn reset(&mut self, sample_rate: u32) {
        *self = Self::new(sample_rate);
    }

    /// Process one sample. Stateful — call in order, never parallel-map.
    pub fn process(&mut self, sample: f32, gains: EqGains) -> f32 {
        // The filters always run, so they are up to date when a knob moves.
        let bands = self.bands.run(sample);
        let wet = if gains.is_unity() { 0.0 } else { 1.0 };
        let targets = [gains.low, gains.low_mid, gains.hi_mid, gains.hi];

        if self.started {
            glide(&mut self.wet, wet, self.ramp);
            for (gain, target) in self.gains.iter_mut().zip(targets) {
                glide(gain, target, self.ramp);
            }
        } else {
            self.started = true;
            self.wet = wet;
            self.gains = targets;
        }

        if self.wet == 0.0 {
            return sample;
        }
        let shaped: f32 = bands.iter().zip(self.gains).map(|(b, g)| b * g).sum();
        sample * (1.0 - self.wet) + shaped * self.wet
    }
}

/// Move `value` a step towards `target`, landing on it exactly at the end.
fn glide(value: &mut f32, target: f32, ramp: f32) {
    let left = target - *value;
    *value = if left.abs() < 1e-4 { target } else { *value + left * ramp };
}

/// Waveform envelopes per band — min/max peaks for drawing.
#[derive(Clone, Debug, Default)]
pub struct BandWaveform {
    pub low: Vec<(f32, f32)>,
    pub low_mid: Vec<(f32, f32)>,
    pub hi_mid: Vec<(f32, f32)>,
    pub hi: Vec<(f32, f32)>,
}

pub fn band_waveform_peaks(mono: &[f32], sample_rate: u32, num_peaks: usize) -> BandWaveform {
    let mut splitter = BandSplitter::new(sample_rate);
    let chunk_size = (mono.len() / num_peaks.max(1)).max(1);
    let mut peaks = BandWaveform::default();
    for chunk in mono.chunks(chunk_size) {
        let mut range = [(f32::INFINITY, f32::NEG_INFINITY); 4];
        for &sample in chunk {
            for ((min, max), value) in range.iter_mut().zip(splitter.run(sample)) {
                *min = min.min(value);
                *max = max.max(value);
            }
        }
        peaks.low.push(range[0]);
        peaks.low_mid.push(range[1]);
        peaks.hi_mid.push(range[2]);
        peaks.hi.push(range[3]);
    }
    peaks
}

pub const BAND_COLORS: [(u8, u8, u8); 4] = [
    (232, 93, 4),   // Low — orange
    (255, 186, 8),  // Low-mid — gold
    (45, 198, 83),  // Hi-mid — green
    (76, 201, 240), // Hi — cyan
];

pub const BAND_LABELS: [&str; 4] = ["Low", "LowMid", "HiMid", "Hi"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_sample_rates_do_not_panic() {
        for rate in [8_000, 11_025, 12_000, 16_000, 22_050, 44_100, 96_000] {
            let _ = LiveEq::new(rate);
            let mono = vec![0.1f32; rate as usize];
            let peaks = band_waveform_peaks(&mono, rate, 50);
            assert!(!peaks.low.is_empty(), "{rate}");
        }
    }

    /// Level of a steady tone after the EQ, in dB against the tone itself.
    fn level_db(hz: f32, gains: EqGains) -> f32 {
        let rate = 44_100;
        let mut eq = LiveEq::new(rate);
        let (mut before, mut after) = (0.0f64, 0.0f64);
        for i in 0..rate {
            let x = (i as f32 * hz * std::f32::consts::TAU / rate as f32).sin() * 0.5;
            let y = eq.process(x, gains);
            if i > rate / 2 {
                before += (x * x) as f64;
                after += (y * y) as f64;
            }
        }
        10.0 * (after.max(1e-12) / before).log10() as f32
    }

    fn tones() -> impl Iterator<Item = f32> {
        (0..=72).map(|n| 40.0 * 400.0f32.powf(n as f32 / 72.0))
    }

    #[test]
    fn a_touched_knob_leaves_the_other_bands_alone() {
        // 1.x dipped 29 dB near 350 Hz as soon as any knob left 100 %.
        let gains = EqGains { hi: 1.03, ..Default::default() };
        for hz in tones() {
            let db = level_db(hz, gains);
            assert!((-0.1..0.4).contains(&db), "{hz:.0} Hz: {db:.2} dB");
        }
    }

    #[test]
    fn boost_and_cut_stay_between_their_neighbours() {
        let off = |band: usize| {
            let mut g = [1.0f32; 4];
            g[band] = 0.0;
            EqGains { low: g[0], low_mid: g[1], hi_mid: g[2], hi: g[3] }
        };
        // The middle of every band: well down when its knob is at 0, untouched
        // (within 1 dB) by the knobs two or more bands away.
        for (band, hz) in [60.0, 700.0, 3500.0, 14_000.0].into_iter().enumerate() {
            assert!(level_db(hz, off(band)) < -15.0, "{hz} Hz stays at {}", level_db(hz, off(band)));
            for other in (0..4usize).filter(|o| o.abs_diff(band) > 1) {
                assert!(level_db(hz, off(other)).abs() < 1.0, "{hz} Hz, knob {other}");
            }
        }
        // Nothing sticks out above the knob that is turned up most.
        let up = EqGains { low: 2.0, ..Default::default() };
        for hz in tones() {
            let db = level_db(hz, up);
            assert!((-0.6..6.2).contains(&db), "{hz:.0} Hz: {db:.2} dB");
        }
    }

    #[test]
    fn unity_is_bit_identical_and_all_off_is_silence() {
        let mut eq = LiveEq::new(44_100);
        let off = EqGains { low: 0.0, low_mid: 0.0, hi_mid: 0.0, hi: 0.0 };
        let wave = |i: usize| (i as f32 * 0.05).sin();
        for i in 0..1000 {
            assert_eq!(eq.process(wave(i), EqGains::default()), wave(i));
        }
        for i in 1000..10_000 {
            let _ = eq.process(wave(i), off);
        }
        assert_eq!(eq.process(wave(10_000), off), 0.0);
        for i in 10_001..20_000 {
            let _ = eq.process(wave(i), EqGains::default());
        }
        assert_eq!(eq.process(wave(20_000), EqGains::default()), wave(20_000));
    }

    #[test]
    fn a_knob_jump_does_not_click() {
        // A slow tone moves at most 0.005 per sample; a hard switch would jump 0.5.
        let mut eq = LiveEq::new(44_100);
        let wave = |i: usize| (i as f32 * 0.01).sin() * 0.5;
        let mut last = 0.0f32;
        for i in 0..20_000 {
            let low = if i < 10_000 { 1.0 } else { 0.0 };
            let y = eq.process(wave(i), EqGains { low, ..Default::default() });
            assert!((y - last).abs() < 0.02, "sample {i}: {last} to {y}");
            last = y;
        }
    }
}
