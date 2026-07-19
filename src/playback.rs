use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Sample, SampleFormat, StreamConfig};
use wsola::TimeStretch;

use crate::decode::DecodedAudio;
use crate::dev;
use crate::eq::{EqGains, LiveEq};

const N_DECKS: usize = 2;
/// How many source frames to push into WSOLA per fill attempt.
const STRETCH_FEED_FRAMES: usize = 2048;

/// Identifies which deck a playback command targets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeckId {
    A = 0,
    B = 1,
}

#[derive(Debug)]
enum PlaybackCommand {
    Load(DeckId, DecodedAudio),
    Play(DeckId),
    Pause(DeckId),
    /// Seek to an absolute time in seconds on the given deck.
    SeekSecs(DeckId, f64),
    SetVolume(f32),
    SetEq(DeckId, EqGains),
    /// Set tempo multiplier (0.5..=2.0).
    SetTempo(DeckId, f32),
    /// When true, tempo changes speed without shifting pitch (WSOLA).
    SetKeepPitch(bool),
}

/// Per-deck streaming time-stretcher state (pitch-preserving tempo).
struct DeckStretchState {
    stretch: TimeStretch,
    /// Next source frame index to feed into the stretcher.
    feed_frame: u64,
}

// ---------------------------------------------------------------------------
// Per-deck shared state (accessed from both UI thread and cpal callback)
// ---------------------------------------------------------------------------

struct TrackBuffer {
    samples: Arc<[f32]>,
    channels: usize,
    duration_frames: u64,
}

struct DeckShared {
    track: Mutex<Option<TrackBuffer>>,
    /// One `LiveEq` per output channel — stateful, must be reset on seek/load.
    eq_filters: Mutex<Vec<LiveEq>>,
    /// Pitch-preserving stretcher; rebuilt on load, reset on seek.
    stretcher: Mutex<Option<DeckStretchState>>,
    /// Fractional playhead stored as `f64::to_bits()` so the audio callback
    /// can advance by non-integer amounts for tempo != 1.0.
    playhead: AtomicU64,
    duration_frames: AtomicU64,
    playing: AtomicBool,
    /// Tempo multiplier as `f32::to_bits()`. 1.0 = original speed.
    tempo: AtomicU32,
    eq_low: AtomicU32,
    eq_low_mid: AtomicU32,
    eq_hi_mid: AtomicU32,
    eq_hi: AtomicU32,
}

impl DeckShared {
    fn new(sample_rate: u32, channels: usize) -> Self {
        let unity = EqGains::default();
        let eq_filters = (0..channels.max(1))
            .map(|_| LiveEq::new(sample_rate))
            .collect();
        Self {
            track: Mutex::new(None),
            eq_filters: Mutex::new(eq_filters),
            stretcher: Mutex::new(None),
            playhead: AtomicU64::new(0.0f64.to_bits()),
            duration_frames: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            tempo: AtomicU32::new(1.0f32.to_bits()),
            eq_low: AtomicU32::new(unity.low.to_bits()),
            eq_low_mid: AtomicU32::new(unity.low_mid.to_bits()),
            eq_hi_mid: AtomicU32::new(unity.hi_mid.to_bits()),
            eq_hi: AtomicU32::new(unity.hi.to_bits()),
        }
    }
}

struct SharedPlayback {
    decks: [DeckShared; N_DECKS],
    master_volume: AtomicU32,
    /// Global: tempo changes keep pitch (WSOLA) vs classic chipmunk resampling.
    keep_pitch: AtomicBool,
    output_channels: usize,
    output_sample_rate: u32,
}

// ---------------------------------------------------------------------------
// Status (UI-readable snapshot, updated each poll())
// ---------------------------------------------------------------------------

pub struct DeckStatus {
    playhead: AtomicU64,      // f64::to_bits() of fractional position
    duration_frames: AtomicU64,
    playing: AtomicBool,
    sample_rate: u64,         // fixed at device open
}

impl DeckStatus {
    pub fn position_secs(&self) -> f64 {
        let rate = self.sample_rate.max(1) as f64;
        f64::from_bits(self.playhead.load(Ordering::Relaxed)) / rate
    }

    pub fn duration_secs(&self) -> f64 {
        let rate = self.sample_rate.max(1) as f64;
        self.duration_frames.load(Ordering::Relaxed) as f64 / rate
    }

    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Relaxed)
    }
}

// ---------------------------------------------------------------------------
// PlaybackEngine — public surface
// ---------------------------------------------------------------------------

pub struct PlaybackEngine {
    shared: Arc<SharedPlayback>,
    cmd_rx: mpsc::Receiver<PlaybackCommand>,
    cmd_tx: mpsc::Sender<PlaybackCommand>,
    status: [Arc<DeckStatus>; N_DECKS],
    _stream: cpal::Stream,
}

impl PlaybackEngine {
    pub fn new() -> anyhow::Result<Self> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| anyhow::anyhow!("no output audio device"))?;

        let default_config = device.default_output_config()?;
        let sample_format = default_config.sample_format();
        let stream_config: StreamConfig = default_config.config();
        let output_channels = stream_config.channels as usize;
        let output_sample_rate = stream_config.sample_rate;

        dev::log(format!(
            "audio output: {output_sample_rate} Hz | {output_channels} channels"
        ));

        let shared = Arc::new(SharedPlayback {
            decks: [
                DeckShared::new(output_sample_rate, output_channels),
                DeckShared::new(output_sample_rate, output_channels),
            ],
            master_volume: AtomicU32::new(0.85f32.to_bits()),
            keep_pitch: AtomicBool::new(true),
            output_channels,
            output_sample_rate,
        });

        let status = [
            Arc::new(DeckStatus {
                playhead: AtomicU64::new(0u64),
                duration_frames: AtomicU64::new(0),
                playing: AtomicBool::new(false),
                sample_rate: output_sample_rate as u64,
            }),
            Arc::new(DeckStatus {
                playhead: AtomicU64::new(0u64),
                duration_frames: AtomicU64::new(0),
                playing: AtomicBool::new(false),
                sample_rate: output_sample_rate as u64,
            }),
        ];

        let err_fn = |err| eprintln!("audio stream error: {err}");

        let stream = {
            let sh = Arc::clone(&shared);
            let s0 = Arc::clone(&status[0]);
            let s1 = Arc::clone(&status[1]);

            match sample_format {
                SampleFormat::F32 => device.build_output_stream(
                    stream_config.clone(),
                    move |data: &mut [f32], _| {
                        render_output_f32(data, &sh, [&*s0, &*s1]);
                    },
                    err_fn,
                    None,
                )?,
                SampleFormat::I16 => device.build_output_stream(
                    stream_config.clone(),
                    move |data: &mut [i16], _| {
                        let mut temp = vec![0.0f32; data.len()];
                        render_output_f32(&mut temp, &sh, [&*s0, &*s1]);
                        for (out, sample) in data.iter_mut().zip(temp) {
                            *out = Sample::from_sample(sample);
                        }
                    },
                    err_fn,
                    None,
                )?,
                SampleFormat::U16 => device.build_output_stream(
                    stream_config,
                    move |data: &mut [u16], _| {
                        let mut temp = vec![0.0f32; data.len()];
                        render_output_f32(&mut temp, &sh, [&*s0, &*s1]);
                        for (out, sample) in data.iter_mut().zip(temp) {
                            *out = Sample::from_sample(sample);
                        }
                    },
                    err_fn,
                    None,
                )?,
                other => anyhow::bail!("unsupported sample format: {other:?}"),
            }
        };

        stream.play()?;
        dev::log("cpal output stream started");

        let (cmd_tx, cmd_rx) = mpsc::channel();

        Ok(Self {
            shared,
            cmd_rx,
            cmd_tx,
            status,
            _stream: stream,
        })
    }

    /// Drain pending commands and sync UI status atomics. Call once per frame from `App::logic`.
    pub fn poll(&self) {
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            self.apply(cmd);
        }

        for deck_idx in 0..N_DECKS {
            let deck = &self.shared.decks[deck_idx];
            let st = &self.status[deck_idx];
            st.playhead
                .store(deck.playhead.load(Ordering::Relaxed), Ordering::Relaxed);
            st.duration_frames.store(
                deck.duration_frames.load(Ordering::Relaxed),
                Ordering::Relaxed,
            );
            st.playing
                .store(deck.playing.load(Ordering::Relaxed), Ordering::Relaxed);
        }
    }

    pub fn status(&self, deck: DeckId) -> Arc<DeckStatus> {
        Arc::clone(&self.status[deck as usize])
    }

    pub fn load(&self, deck: DeckId, audio: DecodedAudio) -> anyhow::Result<()> {
        self.cmd_tx.send(PlaybackCommand::Load(deck, audio))?;
        Ok(())
    }

    pub fn play(&self, deck: DeckId) -> anyhow::Result<()> {
        self.cmd_tx.send(PlaybackCommand::Play(deck))?;
        Ok(())
    }

    pub fn pause(&self, deck: DeckId) -> anyhow::Result<()> {
        self.cmd_tx.send(PlaybackCommand::Pause(deck))?;
        Ok(())
    }

    pub fn seek_secs(&self, deck: DeckId, secs: f64) -> anyhow::Result<()> {
        self.cmd_tx
            .send(PlaybackCommand::SeekSecs(deck, secs.max(0.0)))?;
        Ok(())
    }

    /// Master volume applied to all decks equally.
    pub fn set_volume(&self, volume: f32) -> anyhow::Result<()> {
        self.cmd_tx
            .send(PlaybackCommand::SetVolume(volume.clamp(0.0, 1.0)))?;
        Ok(())
    }

    pub fn set_eq(&self, deck: DeckId, gains: EqGains) -> anyhow::Result<()> {
        self.cmd_tx
            .send(PlaybackCommand::SetEq(deck, gains.clamped()))?;
        Ok(())
    }

    /// Set tempo multiplier. With keep-pitch on, speed changes without pitch shift.
    pub fn set_tempo(&self, deck: DeckId, tempo: f32) -> anyhow::Result<()> {
        self.cmd_tx
            .send(PlaybackCommand::SetTempo(deck, tempo.clamp(0.25, 2.0)))?;
        Ok(())
    }

    /// When `true`, tempo uses WSOLA (pitch preserved). When `false`, classic chipmunk.
    pub fn set_keep_pitch(&self, keep_pitch: bool) -> anyhow::Result<()> {
        self.cmd_tx
            .send(PlaybackCommand::SetKeepPitch(keep_pitch))?;
        Ok(())
    }

    fn apply(&self, cmd: PlaybackCommand) {
        match cmd {
            PlaybackCommand::Load(deck_id, audio) => {
                let deck_idx = deck_id as usize;
                let start = std::time::Instant::now();

                let mut audio = audio;
                if audio.sample_rate != self.shared.output_sample_rate {
                    dev::log(format!(
                        "deck {deck_idx}: resampling {} → {} Hz",
                        audio.sample_rate, self.shared.output_sample_rate
                    ));
                    audio.samples = resample_interleaved(
                        &audio.samples,
                        audio.channels,
                        audio.sample_rate,
                        self.shared.output_sample_rate,
                    );
                    audio.sample_rate = self.shared.output_sample_rate;
                }

                let channels = audio.channels.max(1);
                let duration_frames = (audio.samples.len() / channels) as u64;
                let track = TrackBuffer {
                    samples: Arc::from(audio.samples.into_boxed_slice()),
                    channels,
                    duration_frames,
                };

                let deck = &self.shared.decks[deck_idx];
                deck.duration_frames
                    .store(duration_frames, Ordering::Relaxed);
                deck.playhead.store(0.0f64.to_bits(), Ordering::Relaxed);
                deck.playing.store(false, Ordering::Relaxed);
                self.reset_deck_eq(deck_idx);
                self.reset_deck_stretcher(deck_idx, channels, 0);

                *deck.track.lock().expect("deck track lock") = Some(track);

                dev::log(format!(
                    "deck {deck_idx}: loaded {duration_frames} frames, {channels} ch @ {} Hz",
                    audio.sample_rate
                ));
                dev::log_timing("playback load", start);
            }

            PlaybackCommand::Play(deck_id) => {
                self.shared.decks[deck_id as usize]
                    .playing
                    .store(true, Ordering::Relaxed);
                dev::log(format!("deck {}: play", deck_id as usize));
            }

            PlaybackCommand::Pause(deck_id) => {
                self.shared.decks[deck_id as usize]
                    .playing
                    .store(false, Ordering::Relaxed);
                dev::log(format!("deck {}: pause", deck_id as usize));
            }

            PlaybackCommand::SeekSecs(deck_id, secs) => {
                let deck_idx = deck_id as usize;
                let deck = &self.shared.decks[deck_idx];
                let sr = self.shared.output_sample_rate as f64;
                let duration = deck.duration_frames.load(Ordering::Relaxed) as f64;
                // Keep one frame shy of the end so scrubbing to the right edge
                // does not immediately trip the end-of-track stop.
                let max_frame = (duration - 1.0).max(0.0);
                let target = (secs * sr).clamp(0.0, max_frame);
                deck.playhead.store(target.to_bits(), Ordering::Relaxed);
                self.reset_deck_eq(deck_idx);
                if let Ok(mut guard) = deck.stretcher.lock() {
                    if let Some(state) = guard.as_mut() {
                        state.stretch.reset();
                        state.feed_frame = target as u64;
                    }
                }
            }

            PlaybackCommand::SetVolume(volume) => {
                self.shared
                    .master_volume
                    .store(volume.to_bits(), Ordering::Relaxed);
            }

            PlaybackCommand::SetEq(deck_id, gains) => {
                let deck = &self.shared.decks[deck_id as usize];
                deck.eq_low.store(gains.low.to_bits(), Ordering::Relaxed);
                deck.eq_low_mid
                    .store(gains.low_mid.to_bits(), Ordering::Relaxed);
                deck.eq_hi_mid
                    .store(gains.hi_mid.to_bits(), Ordering::Relaxed);
                deck.eq_hi.store(gains.hi.to_bits(), Ordering::Relaxed);
                dev::log(format!(
                    "deck {}: EQ L={:.2} LM={:.2} HM={:.2} H={:.2}",
                    deck_id as usize,
                    gains.low,
                    gains.low_mid,
                    gains.hi_mid,
                    gains.hi
                ));
            }

            PlaybackCommand::SetTempo(deck_id, tempo) => {
                let deck = &self.shared.decks[deck_id as usize];
                deck.tempo.store(tempo.to_bits(), Ordering::Relaxed);
                // Reset stretcher from the current playhead so a tempo change
                // does not play out stale buffers at the old ratio (clicks / stalls).
                let playhead =
                    f64::from_bits(deck.playhead.load(Ordering::Relaxed)).max(0.0) as u64;
                if let Ok(mut guard) = deck.stretcher.lock() {
                    if let Some(state) = guard.as_mut() {
                        state.stretch.reset();
                        state.feed_frame = playhead;
                        state.stretch.set_tempo(tempo);
                    }
                }
                dev::log(format!("deck {}: tempo={tempo:.3}", deck_id as usize));
            }

            PlaybackCommand::SetKeepPitch(keep_pitch) => {
                self.shared
                    .keep_pitch
                    .store(keep_pitch, Ordering::Relaxed);
                // Re-sync stretchers from the current playhead so mode flips stay continuous.
                for deck_idx in 0..N_DECKS {
                    let deck = &self.shared.decks[deck_idx];
                    let playhead =
                        f64::from_bits(deck.playhead.load(Ordering::Relaxed)).max(0.0) as u64;
                    if let Ok(mut guard) = deck.stretcher.lock() {
                        if let Some(state) = guard.as_mut() {
                            state.stretch.reset();
                            state.feed_frame = playhead;
                        }
                    }
                }
                dev::log(format!("keep_pitch={keep_pitch}"));
            }
        }
    }

    fn reset_deck_eq(&self, deck_idx: usize) {
        if let Ok(mut eqs) = self.shared.decks[deck_idx].eq_filters.lock() {
            for eq in eqs.iter_mut() {
                eq.reset(self.shared.output_sample_rate);
            }
        }
    }

    fn reset_deck_stretcher(&self, deck_idx: usize, channels: usize, feed_frame: u64) {
        let tempo =
            f32::from_bits(self.shared.decks[deck_idx].tempo.load(Ordering::Relaxed));
        let stretch = match TimeStretch::new(
            self.shared.output_sample_rate,
            channels.max(1) as u16,
        ) {
            Ok(mut s) => {
                s.set_tempo(tempo);
                s
            }
            Err(err) => {
                dev::log(format!(
                    "deck {deck_idx}: stretcher init failed ({err}) — chipmunk only"
                ));
                *self.shared.decks[deck_idx]
                    .stretcher
                    .lock()
                    .expect("deck stretcher lock") = None;
                return;
            }
        };
        *self.shared.decks[deck_idx]
            .stretcher
            .lock()
            .expect("deck stretcher lock") = Some(DeckStretchState {
            stretch,
            feed_frame,
        });
    }
}

// ---------------------------------------------------------------------------
// Audio callback
// ---------------------------------------------------------------------------

fn read_deck_gains(deck: &DeckShared) -> EqGains {
    EqGains {
        low: f32::from_bits(deck.eq_low.load(Ordering::Relaxed)),
        low_mid: f32::from_bits(deck.eq_low_mid.load(Ordering::Relaxed)),
        hi_mid: f32::from_bits(deck.eq_hi_mid.load(Ordering::Relaxed)),
        hi: f32::from_bits(deck.eq_hi.load(Ordering::Relaxed)),
    }
}

fn render_output_f32(
    data: &mut [f32],
    shared: &SharedPlayback,
    status: [&DeckStatus; N_DECKS],
) {
    let out_ch = shared.output_channels.max(1);
    let out_frames = data.len() / out_ch;

    for s in data.iter_mut() {
        *s = 0.0;
    }
    if out_frames == 0 {
        return;
    }

    let volume = f32::from_bits(shared.master_volume.load(Ordering::Relaxed));
    let keep_pitch = shared.keep_pitch.load(Ordering::Relaxed);

    for deck_idx in 0..N_DECKS {
        let deck = &shared.decks[deck_idx];
        if !deck.playing.load(Ordering::Relaxed) {
            continue;
        }

        // Grab Arc clone of the sample buffer then release the lock immediately.
        let track_data = match deck.track.try_lock() {
            Ok(guard) => guard
                .as_ref()
                .map(|t| (Arc::clone(&t.samples), t.channels, t.duration_frames)),
            Err(_) => continue,
        };
        let Some((samples, src_ch, duration_frames)) = track_data else {
            continue;
        };

        let Ok(mut eqs) = deck.eq_filters.try_lock() else {
            continue;
        };

        let tempo =
            (f32::from_bits(deck.tempo.load(Ordering::Relaxed)) as f64).max(0.01_f64);
        let gains = read_deck_gains(deck);
        let src_ch = src_ch.max(1);

        // Keep-pitch always uses WSOLA (including tempo ≈ 1.0) so we never
        // bounce between stretch/resample paths mid-playback.
        if keep_pitch {
            render_deck_stretched(
                data,
                deck,
                status[deck_idx],
                &samples,
                src_ch,
                duration_frames,
                out_ch,
                out_frames,
                tempo as f32,
                gains,
                volume,
                &mut eqs,
            );
        } else {
            render_deck_resampled(
                data,
                deck,
                status[deck_idx],
                &samples,
                src_ch,
                duration_frames,
                out_ch,
                out_frames,
                tempo,
                gains,
                volume,
                &mut eqs,
            );
        }
    }

    // Soft clip: prevent clipping when both decks play at high volume.
    for s in data.iter_mut() {
        *s = s.clamp(-1.0, 1.0);
    }
}

/// Classic chipmunk path: advance playhead by `tempo` with linear interpolation.
fn render_deck_resampled(
    data: &mut [f32],
    deck: &DeckShared,
    status: &DeckStatus,
    samples: &[f32],
    src_ch: usize,
    duration_frames: u64,
    out_ch: usize,
    out_frames: usize,
    tempo: f64,
    gains: EqGains,
    volume: f32,
    eqs: &mut [LiveEq],
) {
    let mut playhead = f64::from_bits(deck.playhead.load(Ordering::Relaxed));
    let mut rendered = 0u64;
    let mut reached_end = false;

    'frames: for out_frame in 0..out_frames {
        let frame_i = playhead as u64;
        if frame_i >= duration_frames {
            deck.playing.store(false, Ordering::Relaxed);
            reached_end = true;
            break 'frames;
        }

        let frac = (playhead - playhead.floor()) as f32;
        let base0 = frame_i as usize * src_ch;
        let base1 = ((frame_i + 1).min(duration_frames - 1) as usize) * src_ch;

        for ch in 0..out_ch {
            let s_ch = ch % src_ch;
            let a = samples.get(base0 + s_ch).copied().unwrap_or(0.0);
            let b = samples.get(base1 + s_ch).copied().unwrap_or(a);
            let dry = a + (b - a) * frac;
            let eq_idx = ch.min(eqs.len().saturating_sub(1));
            let wet = eqs[eq_idx].process(dry, gains);
            data[out_frame * out_ch + ch] += wet * volume;
        }

        playhead += tempo;
        rendered += 1;
    }

    if rendered > 0 {
        let ph_bits = playhead.to_bits();
        deck.playhead.store(ph_bits, Ordering::Relaxed);
        status.playhead.store(ph_bits, Ordering::Relaxed);
    }

    if reached_end || playhead as u64 >= duration_frames {
        deck.playing.store(false, Ordering::Relaxed);
        status.playing.store(false, Ordering::Relaxed);
    }
}

/// Pitch-preserving tempo via WSOLA streaming stretcher.
fn render_deck_stretched(
    data: &mut [f32],
    deck: &DeckShared,
    status: &DeckStatus,
    samples: &[f32],
    src_ch: usize,
    duration_frames: u64,
    out_ch: usize,
    out_frames: usize,
    tempo: f32,
    gains: EqGains,
    volume: f32,
    eqs: &mut [LiveEq],
) {
    let Ok(mut stretch_guard) = deck.stretcher.try_lock() else {
        // Lock contended (seek/tempo on UI thread) — skip this buffer, stay playing.
        return;
    };
    let Some(state) = stretch_guard.as_mut() else {
        // No stretcher — fall back so audio never goes silent.
        render_deck_resampled(
            data,
            deck,
            status,
            samples,
            src_ch,
            duration_frames,
            out_ch,
            out_frames,
            tempo.max(0.01) as f64,
            gains,
            volume,
            eqs,
        );
        return;
    };

    // Re-sync if a seek / mode flip left the feeder behind the reported playhead.
    let playhead = f64::from_bits(deck.playhead.load(Ordering::Relaxed)).max(0.0);
    let buffered_frames = state.stretch.buffered() / src_ch.max(1);
    let estimated = state.feed_frame.saturating_sub(buffered_frames as u64) as f64;
    if (estimated - playhead).abs() > 64.0 {
        state.stretch.reset();
        state.feed_frame = playhead as u64;
        state.stretch.set_tempo(tempo);
    }

    let needed = out_frames * src_ch;
    let mut at_source_end = false;

    // Fill until we can cover this callback (or the source is exhausted).
    // Cap iterations so a pathological stretcher cannot spin forever.
    for _ in 0..32 {
        if state.stretch.available() >= needed {
            break;
        }
        if state.feed_frame >= duration_frames {
            at_source_end = true;
            break;
        }
        let frames_left = (duration_frames - state.feed_frame) as usize;
        let n_frames = STRETCH_FEED_FRAMES.min(frames_left).max(1);
        let start = state.feed_frame as usize * src_ch;
        let end = start + n_frames * src_ch;
        if end > samples.len() {
            state.feed_frame = duration_frames;
            at_source_end = true;
            break;
        }
        state.stretch.push(&samples[start..end]);
        state.feed_frame += n_frames as u64;
    }

    let mut pulled = state.stretch.pull(needed);
    if at_source_end && pulled.len() < needed {
        let tail = state.stretch.flush();
        let missing = needed - pulled.len();
        pulled.extend_from_slice(&tail[..missing.min(tail.len())]);
    }

    let produced_frames = pulled.len() / src_ch;

    for out_frame in 0..produced_frames.min(out_frames) {
        let base = out_frame * src_ch;
        for ch in 0..out_ch {
            let s_ch = ch % src_ch;
            let dry = pulled.get(base + s_ch).copied().unwrap_or(0.0);
            let eq_idx = ch.min(eqs.len().saturating_sub(1));
            let wet = eqs[eq_idx].process(dry, gains);
            data[out_frame * out_ch + ch] += wet * volume;
        }
    }

    let buffered_frames = state.stretch.buffered() / src_ch.max(1);
    let source_pos = state.feed_frame.saturating_sub(buffered_frames as u64) as f64;
    let ph_bits = source_pos.to_bits();
    deck.playhead.store(ph_bits, Ordering::Relaxed);
    status.playhead.store(ph_bits, Ordering::Relaxed);

    // Only stop when the *source* is exhausted and the stretcher has nothing left.
    // A short pull (tempo-change underrun) must NOT pause the deck.
    let drained = at_source_end
        && produced_frames == 0
        && state.stretch.available() == 0
        && state.feed_frame >= duration_frames;
    if drained {
        deck.playing.store(false, Ordering::Relaxed);
        status.playing.store(false, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------------------
// Load-time sample-rate conversion (unchanged from v1)
// ---------------------------------------------------------------------------

fn resample_interleaved(
    samples: &[f32],
    channels: usize,
    from_rate: u32,
    to_rate: u32,
) -> Vec<f32> {
    if from_rate == to_rate || channels == 0 {
        return samples.to_vec();
    }

    let in_frames = samples.len() / channels;
    let out_frames =
        ((in_frames as f64 * to_rate as f64 / from_rate as f64).round() as usize).max(1);
    let mut out = vec![0.0f32; out_frames * channels];

    for out_frame in 0..out_frames {
        let src_pos = out_frame as f64 * from_rate as f64 / to_rate as f64;
        let src_frame = src_pos.floor() as usize;
        let frac = (src_pos - src_frame as f64) as f32;

        for ch in 0..channels {
            let a = samples
                .get(src_frame * channels + ch)
                .copied()
                .unwrap_or(0.0);
            let b = samples
                .get((src_frame + 1) * channels + ch)
                .copied()
                .unwrap_or(a);
            out[out_frame * channels + ch] = a + (b - a) * frac;
        }
    }

    out
}
