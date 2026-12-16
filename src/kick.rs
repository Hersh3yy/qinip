//! Where the kick drum hits, and the beats that follow from it.
//!
//! The tempo light used to pulse at a fixed rate from one guessed starting
//! point, or from 0:00 when the BPM came from the file's tag. A tag is often
//! rounded (124 for a 124.5 track), so the light drifted off the music. Here
//! the kicks themselves are found, and the tempo and the place of the beat are
//! fitted to them. When a track keeps one tempo, that gives the whole grid.
//! When it does not (a live drummer, an edit), the beats follow the kicks one
//! by one, run on through a breakdown and lock on again after it.

use crate::eq::Crossover;

/// Everything the kick's body has; most of a bass line's movement is above it.
const KICK_HZ: f32 = 110.0;
/// The knock of the beater and the top of the drum's pitch sweep end here;
/// hats and the crack of a snare are above.
const KNOCK_HZ: f32 = 1500.0;
/// The knock lands this many hops after the first hop that sees it coming.
const KNOCK_AT: f32 = 1.0;
/// How often the low-band level is looked at.
const HOP_SECS: f32 = 0.0025;
/// A rise counts as a kick when it is this share of the strongest rise nearby.
const KICK_SHARE: f32 = 0.4;
/// How far (in beats) a kick may be from where it is expected.
const LOCK: f32 = 0.15;
/// A hit this close (in beats) to the beat is on it.
const ON_BEAT: f32 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Kick {
    /// When the hit starts, in seconds.
    pub secs: f32,
    /// How hard it hits, knock and low end together.
    pub strength: f32,
}

/// Find the kick drum hits in a track.
///
/// A kick is two things at once: a sharp knock in the mids, and the low end
/// coming up right behind it. A bass note has the second without much of the
/// first, a clap or a hat the first without the second, so the two rises are
/// multiplied. The knock gives the exact moment.
pub fn find_kicks(mono: &[f32], sample_rate: u32) -> Vec<Kick> {
    let hop = ((sample_rate as f32 * HOP_SECS) as usize).max(1);
    let hop_secs = hop as f32 / sample_rate.max(1) as f32;
    let hops = |secs: f32| ((secs / hop_secs).round() as usize).max(1);
    let mut low_split = Crossover::new(sample_rate, KICK_HZ);
    let mut mid_split = Crossover::new(sample_rate, KNOCK_HZ);
    let (low, mid): (Vec<f32>, Vec<f32>) = mono
        .chunks(hop)
        .map(|chunk| {
            chunk.iter().fold((0.0f32, 0.0f32), |(low, mid), &x| {
                let (l, above) = low_split.run(x);
                let (m, _) = mid_split.run(above);
                (low.max(l.abs()), mid.max(m.abs()))
            })
        })
        .unzip();

    // How far `level` climbs within `after` of hop `i`, over where it was in
    // the 12 ms before. Looking at peaks over a stretch skips the dips the
    // wave itself makes.
    let before = hops(0.012);
    let rise = |level: &[f32], i: usize, after: usize| {
        let was = peak(&level[i.saturating_sub(before)..i]);
        (peak(&level[i..(i + after).min(level.len())]) - was).max(0.0)
    };
    let (knock, body) = (hops(0.005), hops(0.060));
    let hit: Vec<f32> = (0..low.len())
        .map(|i| (rise(&mid, i, knock) * rise(&low, i, body)).sqrt())
        .collect();
    let loudest = peak(&hit);
    if loudest < 1e-3 {
        return Vec::new();
    }

    // The strongest hit per second, so a quiet intro has its own measure.
    let second = hops(1.0);
    let per_second: Vec<f32> = hit.chunks(second).map(peak).collect();
    let nearby = |i: usize| {
        let s = i / second;
        peak(&per_second[s.saturating_sub(3)..(s + 4).min(per_second.len())])
    };

    let apart = hops(0.1);
    let mut kicks = Vec::new();
    for (i, &h) in hit.iter().enumerate() {
        if h < KICK_SHARE * nearby(i) || h < 0.1 * loudest {
            continue;
        }
        let earlier = peak(&hit[i.saturating_sub(apart)..i]);
        let later = peak(&hit[i..(i + apart).min(hit.len())]);
        if earlier < h && later <= h {
            kicks.push(Kick {
                secs: (i as f32 + KNOCK_AT) * hop_secs,
                strength: h,
            });
        }
    }
    kicks
}

fn peak(values: &[f32]) -> f32 {
    values.iter().copied().fold(0.0, f32::max)
}

/// The beats of a track, in seconds, in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BeatGrid {
    beats: Vec<f32>,
    /// Length of a beat in seconds, fitted to the kicks.
    period: f32,
    /// False when the kicks gave no answer and the beats are evenly spaced.
    from_kicks: bool,
}

impl BeatGrid {
    /// Beats at `bpm`, put on the kicks where there are any. `offset_secs` is
    /// the first beat to count from when the kicks say nothing.
    pub fn new(kicks: &[Kick], bpm: f32, offset_secs: f32, duration_secs: f32) -> Self {
        if bpm <= 0.0 || duration_secs.is_nan() || duration_secs <= 0.0 {
            return Self::default();
        }
        let period = 60.0 / bpm;
        let even = |period: f32, offset: f32| {
            let first = offset.rem_euclid(period);
            let count = ((duration_secs - first) / period).max(0.0) as usize + 1;
            (0..count).map(|k| first + k as f32 * period).collect()
        };
        let Some(fit) = fit(kicks, period) else {
            return Self {
                beats: even(period, offset_secs),
                period,
                from_kicks: false,
            };
        };
        let beats = if fit.is_steady(kicks) {
            even(fit.period, fit.phase * fit.period)
        } else {
            let on = |k: &&Kick| fit.off(k.secs).abs() < ON_BEAT;
            let anchor = kicks
                .iter()
                .filter(on)
                .max_by(|a, b| a.strength.total_cmp(&b.strength))
                .map_or(0.0, |k| k.secs);
            follow(kicks, fit.period, anchor, duration_secs)
        };
        Self {
            beats,
            period: fit.period,
            from_kicks: true,
        }
    }

    pub fn beat_secs(&self) -> f64 {
        self.period as f64
    }

    pub fn is_from_kicks(&self) -> bool {
        self.from_kicks
    }

    /// The last beat at or before `secs`.
    pub fn beat_before(&self, secs: f64) -> Option<f64> {
        let i = self.beats.partition_point(|&b| b as f64 <= secs);
        i.checked_sub(1).map(|i| self.beats[i] as f64)
    }

    /// The first beat after `secs`.
    pub fn beat_after(&self, secs: f64) -> Option<f64> {
        let i = self.beats.partition_point(|&b| b as f64 <= secs);
        self.beats.get(i).map(|&b| b as f64)
    }

    /// 1 on the beat, falling to 0 before the next one. 0 before the first.
    pub fn glow(&self, secs: f64) -> f32 {
        let (Some(last), true) = (self.beat_before(secs), self.period > 0.0) else {
            return 0.0;
        };
        let phase = ((secs - last) / self.beat_secs()).clamp(0.0, 1.0) as f32;
        (1.0 - phase).powi(3)
    }
}

/// What the kicks of a whole track agree on.
struct Fit {
    period: f32,
    /// Where the beat is, as a share of `period` from 0:00.
    phase: f32,
}

impl Fit {
    /// Distance from the beat, in beats: -0.5 to 0.5.
    fn off(&self, secs: f32) -> f32 {
        let d = (secs / self.period - self.phase).rem_euclid(1.0);
        if d > 0.5 { d - 1.0 } else { d }
    }

    /// Share of these kicks (by strength) that sit on the beat.
    fn share_on_beat(&self, kicks: &[Kick]) -> f32 {
        let total: f32 = kicks.iter().map(|k| k.strength).sum();
        let on: f32 = kicks
            .iter()
            .filter(|k| self.off(k.secs).abs() < ON_BEAT)
            .map(|k| k.strength)
            .sum();
        if total > 0.0 { on / total } else { 0.0 }
    }

    /// The same tempo and the same beat from start to end, as in music made
    /// on a computer: every quarter of the track that has a drum agrees.
    fn is_steady(&self, kicks: &[Kick]) -> bool {
        let quarter = kicks.len().div_ceil(4).max(1);
        kicks
            .chunks(quarter)
            .filter(|part| part.len() >= 4)
            .all(|part| self.share_on_beat(part) > 0.3)
    }
}

/// The beat length near `period`, and the place of the beat, that the kicks
/// agree on most. `None` if they agree on nothing.
fn fit(kicks: &[Kick], period: f32) -> Option<Fit> {
    if kicks.len() < 8 {
        return None;
    }
    let length = kicks.last()?.secs - kicks[0].secs;
    // Each kick is an arrow pointing at its place within the beat; at the
    // right period the arrows add up. Hits on the half and quarter beats point
    // the other way, so those divisions are added up as well. A tag rounded to
    // a whole number is at most 0.7 % off.
    let agreement = |p: f32| {
        let mut sums = [(0.0f32, 0.0f32); 3];
        for k in kicks {
            let (mut sin, mut cos) = (std::f32::consts::TAU * (k.secs / p).fract()).sin_cos();
            for (x, y) in &mut sums {
                *x += k.strength * cos;
                *y += k.strength * sin;
                // Twice the angle for the next division.
                (sin, cos) = (2.0 * sin * cos, cos * cos - sin * sin);
            }
        }
        sums.iter().map(|(x, y)| x.hypot(*y)).sum::<f32>()
    };
    let step = (0.02 * period / length.max(period)).min(0.001);
    let steps = (0.01 / step).ceil() as i32;
    let period = (-steps..=steps)
        .map(|s| period * (1.0 + s as f32 * step))
        .map(|p| (p, agreement(p)))
        .max_by(|a, b| a.1.total_cmp(&b.1))?
        .0;

    // The beat is where most of the drum lands.
    let phase = (0..200)
        .map(|i| i as f32 / 200.0)
        .map(|phase| (phase, Fit { period, phase }.share_on_beat(kicks)))
        .max_by(|a, b| a.1.total_cmp(&b.1))?
        .0;
    let mut fit = Fit { period, phase };
    // A drifting tempo smears the hits over a whole track; they can still be
    // followed one by one then, so the bar is low.
    if fit.share_on_beat(kicks) < 0.2 {
        return None;
    }
    // Centre it on those hits.
    let mut offs: Vec<f32> = kicks
        .iter()
        .map(|k| fit.off(k.secs))
        .filter(|off| off.abs() < ON_BEAT)
        .collect();
    offs.sort_by(f32::total_cmp);
    fit.phase += offs[offs.len() / 2];
    Some(fit)
}

/// Walk from the anchor to both ends of the track, beat by beat.
fn follow(kicks: &[Kick], period: f32, anchor: f32, duration: f32) -> Vec<f32> {
    // Walking back is walking forward through mirrored time.
    let mirrored: Vec<Kick> = kicks
        .iter()
        .rev()
        .map(|k| Kick { secs: -k.secs, strength: k.strength })
        .collect();
    let mut beats: Vec<f32> = walk(&mirrored, period, -anchor, 0.0)
        .into_iter()
        .skip(1)
        .map(|b| -b)
        .collect();
    beats.reverse();
    beats.extend(walk(kicks, period, anchor, duration));
    beats
}

fn walk(kicks: &[Kick], period: f32, start: f32, end: f32) -> Vec<f32> {
    let near = |secs: f32, tolerance: f32| {
        let from = kicks.partition_point(|k| k.secs < secs - tolerance);
        kicks[from..]
            .iter()
            .take_while(|k| k.secs <= secs + tolerance)
            .min_by(|a, b| (a.secs - secs).abs().total_cmp(&(b.secs - secs).abs()))
            .map(|k| k.secs)
    };
    let steady = |secs: f32| (1..=3).all(|n| near(secs + n as f32 * period, 0.06 * period).is_some());

    let mut beats = vec![start];
    let mut last = start;
    loop {
        let expected = last + period;
        let found = near(expected, LOCK * period);
        // The drum came back somewhere else (an edit, or drift during a long
        // break): four kicks a beat apart overrule the count.
        let moved = found.is_none().then(|| {
            let from = kicks.partition_point(|k| k.secs < last + 0.5 * period);
            kicks[from..]
                .iter()
                .take_while(|k| k.secs < last + 1.5 * period)
                .map(|k| k.secs)
                .find(|&secs| steady(secs) && !steady(expected))
        });
        let beat = found.or(moved.flatten()).unwrap_or(expected);
        if beat > end {
            return beats;
        }
        beats.push(beat);
        // One early or late hit does not drag the count along all the way.
        last = match found {
            Some(_) => expected + 0.6 * (beat - expected),
            None => beat,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 44_100;

    /// A drum machine kick (a falling sine with a click) at each time, over an
    /// off-beat bass note and noisy hats.
    fn track(hits: &[f32], period: f32, secs: f32) -> Vec<f32> {
        let n = (secs * RATE as f32) as usize;
        let mut out = vec![0.0f32; n];
        let mut seed = 1u32;
        for (i, s) in out.iter_mut().enumerate() {
            let t = i as f32 / RATE as f32;
            let eighth = (t / (period / 2.0)).fract() * period / 2.0;
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = seed as f32 / u32::MAX as f32 - 0.5;
            *s += 0.15 * noise * (-eighth * 60.0).exp();
            let since = (t / period + 0.5).fract() * period;
            let bass = (since * 30.0).min(1.0) * (1.0 - since / period);
            *s += 0.15 * bass * (std::f32::consts::TAU * 60.0 * t).sin();
        }
        for &hit in hits {
            let from = (hit * RATE as f32) as usize;
            let mut phase = 0.0f32;
            for (k, s) in out.iter_mut().skip(from).take(RATE as usize / 4).enumerate() {
                let t = k as f32 / RATE as f32;
                phase += (50.0 + 150.0 * (-t * 40.0).exp()) / RATE as f32;
                *s += 0.7 * (-t * 14.0).exp() * (std::f32::consts::TAU * phase).sin();
            }
        }
        out
    }

    fn grid_of(hits: &[f32], band_period: f32, secs: f32, bpm: f32) -> BeatGrid {
        BeatGrid::new(&find_kicks(&track(hits, band_period, secs), RATE), bpm, 0.0, secs)
    }

    fn worst_miss(grid: &BeatGrid, hits: &[f32]) -> f32 {
        hits.iter()
            .map(|h| {
                grid.beats
                    .iter()
                    .map(|b| (b - h).abs())
                    .fold(f32::INFINITY, f32::min)
            })
            .fold(0.0, f32::max)
    }

    #[test]
    fn kicks_are_found_where_they_start() {
        let hits: Vec<f32> = (0..60).map(|k| 0.31 + k as f32 * 0.48).collect();
        let kicks = find_kicks(&track(&hits, 0.48, 28.9), RATE);
        assert_eq!(kicks.len(), hits.len());
        for (kick, hit) in kicks.iter().zip(&hits) {
            assert!((kick.secs - hit).abs() < 0.010, "{} for {hit}", kick.secs);
        }
    }

    #[test]
    fn a_rounded_tag_does_not_drift() {
        // 124.5 BPM tagged as 124: after five minutes a plain count is more
        // than a second behind.
        let period = 60.0 / 124.5;
        let hits: Vec<f32> = (0..600).map(|k| 0.9 + k as f32 * period).collect();
        let grid = grid_of(&hits, period, 295.0, 124.0);
        assert!(grid.is_from_kicks());
        assert!((60.0 / grid.period - 124.5).abs() < 0.02, "{}", 60.0 / grid.period);
        assert!(worst_miss(&grid, &hits) < 0.012, "{}", worst_miss(&grid, &hits));
    }

    #[test]
    fn beats_run_on_through_a_breakdown_and_lock_on_again() {
        let period = 60.0 / 128.0;
        // No drum for 32 beats, then back a third of a beat late.
        let before = (0..64).map(|k| 0.2 + k as f32 * period);
        let after = (96..160).map(|k| 0.2 + (k as f32 + 0.33) * period);
        let hits: Vec<f32> = before.chain(after).collect();
        let grid = grid_of(&hits, period, 76.0, 128.0);
        assert!(worst_miss(&grid, &hits) < 0.012, "{}", worst_miss(&grid, &hits));
        let quiet = grid.beats.iter().filter(|b| (31.0..44.0).contains(*b)).count();
        assert!((26..=29).contains(&quiet), "{quiet}");
    }

    #[test]
    fn a_live_drummer_is_followed() {
        let mut hits = vec![0.5f32];
        for k in 0..240 {
            let bpm = 120.0 + 3.0 * (k as f32 / 40.0).sin();
            hits.push(hits[k] + 60.0 / bpm);
        }
        // The band follows the drummer, so no bass at a fixed tempo here.
        let grid = grid_of(&hits, 1e6, 121.0, 120.0);
        assert!(worst_miss(&grid, &hits) < 0.012, "{}", worst_miss(&grid, &hits));
    }

    #[test]
    fn without_kicks_the_beats_are_evenly_spaced() {
        let grid = BeatGrid::new(&[], 120.0, 0.25, 10.0);
        assert!(!grid.is_from_kicks());
        assert_eq!(grid.beat_before(1.0), Some(0.75));
        assert_eq!(grid.beat_after(1.0), Some(1.25));
        assert_eq!(grid.beat_before(0.1), None);
        assert_eq!(grid.glow(0.1), 0.0);
        assert!((grid.glow(0.75) - 1.0).abs() < 1e-6 && grid.glow(1.2) < 0.01);
        assert_eq!(BeatGrid::new(&[], 0.0, 0.0, 10.0), BeatGrid::default());
        assert_eq!(BeatGrid::default().glow(1.0), 0.0);
    }
}
