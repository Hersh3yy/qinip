use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use eframe::egui;

mod playlist_view;

use crate::bpm::detect_bpm;
use crate::decode::DecodedAudio;
use crate::dev;
use crate::eq::{BandWaveform, EqGains, BAND_COLORS, BAND_LABELS};
use crate::file_ops;
use crate::key::detect_key;
use crate::knob::eq_knob;
use crate::media::SystemMedia;
use crate::selection::Selection;
use crate::playback::{PlaybackEngine, StreamEvent};

/// How often the UI tries to reopen a missing audio output.
const AUDIO_RETRY_EVERY: Duration = Duration::from_secs(2);
use crate::kick::BeatGrid;
use crate::playlist::{AnalysisState, Playlist, SortColumn, SortDirection, TrackEntry};
use crate::rekordbox::{self, CrateTrack, Crates, ExportTarget, Setup as RekordboxSetup};
use crate::tags;
use crate::theme::{Palette, ThemeChoice};
use crate::transport::{tempo_indicator, transport_button};
use crate::worker::{AnalysisWorker, WorkerJob, WorkerUpdate};
use souvlaki::MediaControlEvent;

/// What one analysis run found.
struct AnalysisValues {
    bpm: f32,
    beat_offset_secs: f32,
    key: String,
}

struct AnalysisResult {
    path: PathBuf,
    /// `Ok((bpm, key_name))` on success, `Err(message)` if detection failed
    /// or panicked — either way the UI shows it, it never just hangs on
    /// "Analyzing…" forever.
    outcome: Result<AnalysisValues, String>,
}

/// What the EQ knobs and the transport need to stand next to each other.
const CONTROLS_WIDTH: f32 = 1040.0;
/// The speaker button, the volume fader and its percentage.
const VOLUME_WIDTH: f32 = 225.0;

/// User preferences that persist across launches (eframe storage, under
/// ~/Library/Application Support/Qinip on macOS, %APPDATA%\Qinip on Windows).
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Settings {
    volume: f32,
    autoplay: bool,
    /// Opt-in: write analyzed BPM/Key into the MP3's ID3 tags automatically.
    /// Off by default so Qinip never edits someone's files unasked.
    auto_write_tags: bool,
    theme: ThemeChoice,
    repeat: RepeatMode,
    shuffle: bool,
    /// Where the last track was moved to; the context menu offers it again.
    last_move_folder: Option<PathBuf>,
    /// Qinip's rekordbox playlists ("crates"), exported as rekordbox XML.
    crates: Crates,
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// A folder's own name for the menu; the whole path for a drive root.
fn folder_name(folder: &Path) -> String {
    folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| folder.display().to_string())
}

/// Modal state for moving files: a plain alert, or the replace/skip prompt
/// for names the destination already has (asked one by one).
#[derive(Clone)]
enum MoveDialog {
    Alert(String),
    NameCollision(Vec<(PathBuf, PathBuf)>),
}

/// One file that was moved, with its playlist row, so it can be put back.
struct MovedTrack {
    track: TrackEntry,
    now_at: PathBuf,
}

/// How many moves can be undone.
const UNDO_STEPS: usize = 50;

/// What happens when the playing track ends (and what Next does).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum RepeatMode {
    /// Stop after the last track.
    #[default]
    Off,
    /// Wrap from the last track back to the first.
    All,
    /// Play the same track again (manual Next still moves on).
    One,
}

impl RepeatMode {
    fn cycle(self) -> Self {
        match self {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        }
    }

    fn label(self) -> &'static str {
        match self {
            RepeatMode::Off => "Repeat off",
            RepeatMode::All => "Repeat all",
            RepeatMode::One => "Repeat one",
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 0.85,
            autoplay: true,
            auto_write_tags: false,
            theme: ThemeChoice::System,
            repeat: RepeatMode::Off,
            shuffle: false,
            last_move_folder: None,
            crates: Crates::default(),
        }
    }
}

const SETTINGS_KEY: &str = "qinip-settings";
/// Crates live under their own key: a settings file that fails to parse
/// (say after a theme rename) must not take the rekordbox playlists with it.
const CRATES_KEY: &str = "qinip-crates";

pub struct QinipApp {
    playlist: Playlist,
    playback: PlaybackEngine,
    worker: AnalysisWorker,
    updates_rx: Receiver<WorkerUpdate>,
    analysis_tx: Sender<AnalysisResult>,
    analysis_rx: Receiver<AnalysisResult>,
    audio_cache: HashMap<PathBuf, Arc<DecodedAudio>>,
    waveform_cache: HashMap<PathBuf, BandWaveform>,
    /// Anchor row + multi-select set. `selected()` gives the anchor.
    selection: Selection,
    playing_track: Option<usize>,
    volume: f32,
    /// Volume to restore when un-muting via the speaker button.
    volume_before_mute: f32,
    eq: EqGains,
    seek_slider: f64,
    status_message: String,
    autoplay: bool,
    auto_write_tags: bool,
    show_about: bool,
    theme: ThemeChoice,
    /// Colours for this frame (resolved from `theme` + the OS setting).
    palette: Palette,
    /// Last palette pushed into egui, so visuals are only rebuilt on change.
    applied_palette: Option<Palette>,
    repeat: RepeatMode,
    shuffle: bool,
    /// The track the user asked to play that is still decoding.
    pending_play: Option<PathBuf>,
    /// The track Next/autoplay will go to, chosen once so the gapless preload
    /// and the actual advance agree (matters for shuffle). Stored by path so
    /// it survives sorting; cleared whenever the queue context changes.
    upcoming: Option<PathBuf>,
    /// Tracks played since shuffle went on: avoids repeats until every track
    /// had a turn, and lets Previous walk back through the shuffle order.
    history: Vec<PathBuf>,
    crates: Crates,
    /// What we read from rekordbox's settings (refreshed on demand).
    rb_setup: RekordboxSetup,
    rb_target: ExportTarget,
    show_rekordbox: bool,
    /// "New playlist" dialog: name being typed + the tracks to add.
    rb_new: Option<(String, Vec<PathBuf>)>,
    was_playing: bool,
    last_listen_at: Option<f64>,
    /// When set, show a confirm dialog before deleting these files from disk.
    confirm_delete: Option<Vec<PathBuf>>,
    move_dialog: Option<MoveDialog>,
    /// The folder the last track was moved to (kept between launches).
    last_move_folder: Option<PathBuf>,
    /// Moves since launch, newest last; each undo takes one.
    moves: Vec<Vec<MovedTrack>>,
    /// Bring the focused row into view on the next frame.
    scroll_to_selected: bool,
    playlist_sort: Option<(SortColumn, SortDirection)>,
    /// Playlist column widths; the title takes what is left.
    column_widths: playlist_view::Widths,
    /// True once we've queued the upcoming track for gapless autoplay.
    autoplay_preloaded: bool,
    /// `None` if the OS media-controls integration failed to start; the app
    /// works fine without it (no media keys / Now Playing).
    system_media: Option<SystemMedia>,
    /// Set when there is no usable audio output; drives the banner + Retry.
    audio_error: Option<String>,
    /// The track, position and play state when the output device vanished, restored by
    /// `resume_after_audio_loss` once a device is back.
    resume_after_audio: Option<(usize, f64, bool)>,
    audio_retry_at: Option<std::time::Instant>,
    /// Active beat loop size (2/4/8/16), if any.
    loop_beats: Option<u32>,
    loop_start_secs: f64,
    loop_end_secs: f64,
}

impl QinipApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self::build(cc, false)
    }

    /// For UI tests: silent audio engine, no OS media controls, no Dock icon.
    #[cfg(test)]
    pub(crate) fn new_headless(cc: &eframe::CreationContext<'_>) -> Self {
        Self::build(cc, true)
    }

    fn build(cc: &eframe::CreationContext<'_>, headless: bool) -> Self {
        if dev::enabled() {
            eprintln!("[dev] QINIP_DEV enabled — logging to stderr");
            eprintln!("[dev] tip: use `cargo run --release` for ~18x faster analysis");
        }


        crate::theme::install_fonts(&cc.egui_ctx);

        if !headless {
            crate::macos_icon::set_dock_icon();
        }

        // Never crash at launch over audio: a Mac with no output device (or a
        // Bluetooth device mid-switch) gets a silent engine and a Retry banner.
        let (playback, audio_error) = if headless {
            (PlaybackEngine::silent(), None)
        } else {
            match PlaybackEngine::new() {
                Ok(engine) => (engine, None),
                Err(err) => {
                    dev::log(format!("audio output failed: {err}"));
                    (PlaybackEngine::silent(), Some(err.to_string()))
                }
            }
        };
        let system_media = if headless {
            None
        } else {
            init_system_media(cc)
        };
        let settings: Settings = cc
            .storage
            .and_then(|storage| eframe::get_value(storage, SETTINGS_KEY))
            .unwrap_or_default();
        let volume = settings.volume.clamp(0.0, 1.0);
        let _ = playback.set_volume(volume);

        let rb_setup = RekordboxSetup::detect();
        let crates: Crates = cc
            .storage
            .and_then(|storage| eframe::get_value(storage, CRATES_KEY))
            // Older builds kept them inside Settings.
            .unwrap_or_else(|| settings.crates.clone());

        let (worker, updates_rx) = AnalysisWorker::spawn();
        let (analysis_tx, analysis_rx) = mpsc::channel();

        Self {
            playlist: Playlist::new(),
            playback,
            worker,
            updates_rx,
            analysis_tx,
            analysis_rx,
            audio_cache: HashMap::new(),
            waveform_cache: HashMap::new(),
            selection: Selection::default(),
            playing_track: None,
            volume,
            volume_before_mute: volume,
            eq: EqGains::default(),
            seek_slider: 0.0,
            status_message: "Load a folder or drop MP3s to begin.".to_string(),
            autoplay: settings.autoplay,
            auto_write_tags: settings.auto_write_tags,
            show_about: false,
            theme: settings.theme,
            palette: settings.theme.palette(system_dark(&cc.egui_ctx)),
            applied_palette: None,
            repeat: settings.repeat,
            shuffle: settings.shuffle,
            pending_play: None,
            upcoming: None,
            history: Vec::new(),
            rb_target: rekordbox::export_target(&rb_setup),
            rb_setup,
            crates,
            show_rekordbox: false,
            rb_new: None,
            was_playing: false,
            last_listen_at: None,
            confirm_delete: None,
            move_dialog: None,
            last_move_folder: settings.last_move_folder,
            moves: Vec::new(),
            scroll_to_selected: false,
            playlist_sort: None,
            column_widths: playlist_view::default_widths(),
            autoplay_preloaded: false,
            system_media,
            audio_error,
            resume_after_audio: None,
            audio_retry_at: None,
            loop_beats: None,
            loop_start_secs: 0.0,
            loop_end_secs: 0.0,
        }
    }

    fn poll_worker(&mut self) {
        while let Ok(update) = self.updates_rx.try_recv() {
            match update {
                WorkerUpdate::TrackReady {
                    path,
                    audio,
                    peaks,
                    kicks,
                    autoplay: _,
                } => {
                    let Some(track_index) = self.playlist.index_of(&path) else {
                        continue;
                    };

                    dev::log(format!(
                        "track ready {} — {:.1}s",
                        path.display(),
                        audio.duration_secs()
                    ));

                    self.waveform_cache.insert(path.clone(), peaks);

                    // Tracks whose BPM and key came from their tags are already
                    // Done; this decode was for the waveform and playback only.
                    let needs_analysis = self
                        .playlist
                        .tracks
                        .get(track_index)
                        .is_some_and(|t| t.analysis != AnalysisState::Done);
                    if let Some(track) = self.playlist.tracks.get_mut(track_index) {
                        track.duration_secs = Some(audio.duration_secs());
                        track.set_kicks(kicks);
                        if needs_analysis {
                            track.analysis = AnalysisState::Analyzing;
                        }
                    }

                    let audio = Arc::new(audio);
                    self.audio_cache.insert(path.clone(), Arc::clone(&audio));
                    if needs_analysis {
                        self.spawn_analysis(path.clone(), audio);
                    }

                    // Only the track the user asked for last starts playing; an
                    // earlier, slower request landing now must not hijack playback.
                    if self.pending_play.as_ref() == Some(&path) {
                        self.pending_play = None;
                        self.play_track(track_index, true);
                    }
                }
                WorkerUpdate::Failed { path, message } => {
                    if let Some(track_index) = self.playlist.index_of(&path)
                        && let Some(track) = self.playlist.tracks.get_mut(track_index)
                    {
                        track.analysis = AnalysisState::Failed(message.clone());
                    }
                    self.status_message = format!("{} failed: {message}", path.display());
                    dev::log(format!("track failed {}: {message}", path.display()));
                }
            }
        }

        while let Ok(result) = self.analysis_rx.try_recv() {
            self.apply_analysis_result(result);
        }
    }

    /// Update the matching playlist row with a finished analysis — success
    /// or failure, so a bad file never leaves the row stuck on "Analyzing…".
    fn apply_analysis_result(&mut self, result: AnalysisResult) {
        let Some(track_index) = self.playlist.index_of(&result.path) else {
            return;
        };
        let Some(track) = self.playlist.tracks.get_mut(track_index) else {
            return;
        };

        match result.outcome {
            Ok(values) => {
                dev::log(format!(
                    "analysis done {} — {:.1} BPM, {}",
                    result.path.display(),
                    values.bpm,
                    values.key
                ));
                track.set_analysis_result(values.bpm, values.beat_offset_secs, values.key);
            }
            Err(message) => {
                dev::log(format!("analysis failed {}: {message}", result.path.display()));
                track.analysis = AnalysisState::Failed(message);
            }
        }
        self.prune_audio_cache();
    }

    /// Keep decoded audio only for what is playing, what plays next and what
    /// the user asked to play. A decoded track is ~100 MB; keeping a whole
    /// folder would be gigabytes. Anything else is decoded again on demand.
    fn prune_audio_cache(&mut self) {
        let mut keep: Vec<PathBuf> = self
            .playing_track
            .and_then(|i| self.playlist.tracks.get(i))
            .map(|t| t.path.clone())
            .into_iter()
            .collect();
        keep.extend(self.upcoming.iter().cloned());
        keep.extend(self.pending_play.iter().cloned());
        keep.extend(
            self.playlist
                .tracks
                .iter()
                .filter(|t| matches!(t.analysis, AnalysisState::Loading | AnalysisState::Analyzing))
                .map(|t| t.path.clone()),
        );
        self.audio_cache.retain(|path, _| keep.contains(path));
    }

    /// Decode the track that will play next now, so the gapless swap finds
    /// it ready, then drop decoded audio nothing will use soon.
    fn warm_upcoming(&mut self) {
        if let Some(current) = self.playing_track
            && let Some(next) = self.upcoming_index(current)
            && let Some(track) = self.playlist.tracks.get(next)
            && !self.audio_cache.contains_key(&track.path)
            && matches!(track.analysis, AnalysisState::Done | AnalysisState::Failed(_))
        {
            self.worker.enqueue(WorkerJob::LoadTrack {
                path: track.path.clone(),
                autoplay: false,
            });
        }
        self.prune_audio_cache();
    }

    /// Runs BPM + key detection on a background thread and reports the
    /// result back over `analysis_tx`. Wrapped in `catch_unwind` — a bad file
    /// tripping a panic inside `detect_bpm`/`detect_key` (an FFT size or an
    /// index on odd audio) must only fail that one track, not take down the
    /// thread silently or, worse, the whole app.
    fn spawn_analysis(&self, path: PathBuf, audio: Arc<DecodedAudio>) {
        let tx = self.analysis_tx.clone();
        // Only touch the file when the user opted in (top bar checkbox).
        let write_tags = self.auto_write_tags;
        thread::spawn(move || {
            let start = std::time::Instant::now();
            let outcome = run_bpm_key_analysis(&audio);
            dev::log_timing(&format!("bpm+key {}", path.display()), start);
            if write_tags && let Ok(ref values) = outcome {
                match tags::write_analysis_tags(&path, values.bpm, &values.key) {
                    Ok(true) => {
                        dev::log(format!("wrote missing BPM/Key tags: {}", path.display()));
                    }
                    Ok(false) => {
                        dev::log(format!(
                            "BPM/Key tags already present, left intact: {}",
                            path.display()
                        ));
                    }
                    Err(err) => {
                        dev::log(format!("tag write failed {}: {err}", path.display()));
                    }
                }
            }
            let _ = tx.send(AnalysisResult { path, outcome });
        });
    }

    pub(crate) fn load_folder(&mut self, folder: PathBuf) {
        self.forget_upcoming();
        let added = self.playlist.append_folder(&folder);
        self.apply_playlist_sort();
        self.status_message = if added == 0 {
            format!("No MP3s found in {}", folder.display())
        } else {
            format!("Added {added} track{} from {}", if added == 1 { "" } else { "s" }, folder.display())
        };
        dev::log(format!("folder appended ({added}): {}", folder.display()));
        self.analyze_pending();
    }

    fn load_paths(&mut self, paths: Vec<PathBuf>) {
        self.forget_upcoming();
        let added = self.playlist.append_paths(paths);
        self.apply_playlist_sort();
        self.status_message = if added == 0 {
            "Nothing added: only MP3 files can be loaded.".to_string()
        } else {
            format!("Added {added} track{}", if added == 1 { "" } else { "s" })
        };
        self.analyze_pending();
    }

    fn analyze_pending(&mut self) {
        let jobs: Vec<_> = self
            .playlist
            .tracks
            .iter()
            .filter(|track| !self.audio_cache.contains_key(&track.path))
            .filter(|track| {
                matches!(
                    track.analysis,
                    AnalysisState::Pending | AnalysisState::Failed(_)
                )
            })
            .map(|track| {
                (
                    track.path.clone(),
                    WorkerJob::LoadTrack {
                        path: track.path.clone(),
                        autoplay: false,
                    },
                )
            })
            .collect();

        for (path, _) in &jobs {
            if let Some(index) = self.playlist.index_of(path)
                && let Some(entry) = self.playlist.tracks.get_mut(index)
            {
                entry.analysis = AnalysisState::Loading;
            }
        }

        let count = jobs.len();
        if count == 0 {
            // Everything already carries BPM and key in its tags.
            return;
        }
        for (_, job) in jobs {
            self.worker.enqueue(job);
        }

        self.status_message = format!(
            "{} Analyzing {count} track{} in the background…",
            self.status_message,
            if count == 1 { "" } else { "s" }
        );
        dev::log("queued analyze-pending");
    }

    /// The focused (anchor) row — what single-row actions act on.
    fn selected(&self) -> Option<usize> {
        self.selection.anchor()
    }

    fn select_track(&mut self, index: usize) {
        self.selection.select_only(index);
        if let Some(track) = self.playlist.tracks.get(index) {
            self.status_message = format!("Selected {}", track.display_label());
            dev::log(format!("selected track #{index}"));
        }
    }

    /// Click on a row with the modifiers held at that moment:
    /// Shift extends a range from the anchor, Cmd/Ctrl toggles, plain selects only.
    fn click_track(&mut self, index: usize, modifiers: egui::Modifiers) {
        if modifiers.shift {
            self.selection.extend_to(index);
        } else if modifiers.command {
            self.selection.toggle(index);
        } else {
            self.select_track(index);
            return;
        }
        let n = self.selection.len();
        self.status_message = format!("{n} track{} selected", if n == 1 { "" } else { "s" });
    }

    fn select_all_tracks(&mut self) {
        let n = self.playlist.tracks.len();
        if n == 0 {
            return;
        }
        self.selection.select_all(n);
        self.status_message = format!("{n} tracks selected — Backspace removes them from the list");
        dev::log("select all");
    }

    fn request_play(&mut self, index: usize) {
        self.selection.select_only(index);
        self.scroll_to_selected = true;

        if self
            .playlist
            .tracks
            .get(index)
            .is_some_and(|t| self.audio_cache.contains_key(&t.path))
        {
            self.play_track(index, true);
            return;
        }

        if let Some(track) = self.playlist.tracks.get_mut(index) {
            if track.analysis != AnalysisState::Done && track.analysis != AnalysisState::Analyzing {
                track.analysis = AnalysisState::Loading;
            }
            let path = track.path.clone();
            let label = track.display_label();
            self.pending_play = Some(path.clone());
            self.worker.enqueue(WorkerJob::LoadTrack {
                path,
                autoplay: true,
            });
            self.status_message = format!("Loading {label}…");
            dev::log(format!("request play #{index}: {label}"));
        }
    }

    fn play_track(&mut self, index: usize, restart: bool) {
        let Some(path) = self.playlist.tracks.get(index).map(|t| t.path.clone()) else {
            return;
        };
        // `audio_cache` holds one decoded copy per track; `Arc::clone` here just
        // shares that same buffer with the playback engine (cheap refcount bump),
        // rather than duplicating the multi-megabyte sample data on every play.
        let Some(audio) = self.audio_cache.get(&path).map(Arc::clone) else {
            dev::log(format!("play_track #{index} — not in cache yet"));
            return;
        };

        let _ = self.playback.load(audio);
        if restart {
            let _ = self.playback.seek_secs(0.0);
        }
        let _ = self.playback.set_volume(self.volume);
        let _ = self.playback.set_eq(self.eq);
        let _ = self.playback.play();

        self.playing_track = Some(index);
        self.selection.select_only(index);
        self.pending_play = None;
        self.last_listen_at = None;
        self.autoplay_preloaded = false;
        self.upcoming = None;
        if self.shuffle && self.history.last() != Some(&path) {
            self.history.push(path.clone());
        }
        self.clear_loop();
        self.was_playing = self
            .playlist
            .tracks
            .get(index)
            .is_some_and(|t| t.qualifies_as_played());
        self.status_message = format!("Playing {}", self.playlist.tracks[index].display_label());
        dev::log(format!("playing track #{index}"));
        self.sync_system_media();
        self.warm_upcoming();
    }

    /// Next button / media key: always moves on, even in Repeat one.
    fn play_next(&mut self) {
        self.advance(true);
    }

    /// Go to the upcoming track. `manual` = the user asked (Next button);
    /// otherwise it's autoplay at the end of a track, where Repeat one replays.
    fn advance(&mut self, manual: bool) {
        let Some(current) = self.playing_track.or(self.selected()) else {
            return;
        };
        let next = if manual {
            self.forget_upcoming();
            self.choose_next(current, true)
        } else {
            self.upcoming_index(current)
        };
        if let Some(next) = next {
            dev::log(format!("next → #{next}"));
            self.request_play(next);
        } else {
            self.playing_track = None;
            self.was_playing = false;
            self.status_message = "Playlist finished.".to_string();
            dev::log("playlist finished");
            self.sync_system_media();
        }
    }

    fn play_previous(&mut self) {
        let Some(current) = self.playing_track.or(self.selected()) else {
            return;
        };
        // In shuffle, Previous walks back through what was actually played.
        if self.shuffle && self.history.len() >= 2 {
            self.history.pop(); // the current track
            if let Some(index) = self
                .history
                .pop()
                .and_then(|path| self.playlist.index_of(&path))
            {
                dev::log(format!("previous (shuffle history) → #{index}"));
                self.request_play(index);
                return;
            }
        }
        let len = self.playlist.tracks.len();
        let previous = if current > 0 {
            Some(current - 1)
        } else if self.repeat == RepeatMode::All && len > 0 {
            Some(len - 1)
        } else {
            None
        };
        if let Some(previous) = previous {
            dev::log(format!("previous → #{previous}"));
            self.request_play(previous);
        }
    }

    /// Pick the track after `current` under the repeat/shuffle rules.
    /// `manual` treats Repeat one like Repeat all (the user pressed Next).
    fn choose_next(&mut self, current: usize, manual: bool) -> Option<usize> {
        let tracks = &self.playlist.tracks;
        let played = |i: usize| self.history.contains(&tracks[i].path);
        let pool = next_candidates(current, tracks.len(), self.repeat, self.shuffle, manual, played);
        // Everyone had a turn: start a fresh cycle so "each track once" holds again.
        if self.shuffle && !pool.is_empty() && pool.iter().all(|&i| played(i)) {
            let current_path = tracks.get(current).map(|t| t.path.clone());
            self.history.clear();
            self.history.extend(current_path);
        }
        match pool.len() {
            0 => None,
            1 => Some(pool[0]),
            n => Some(pool[fastrand::usize(..n)]),
        }
    }

    /// The autoplay target, chosen once and remembered (see `upcoming`).
    fn upcoming_index(&mut self, current: usize) -> Option<usize> {
        if let Some(index) = self.upcoming.as_ref().and_then(|p| self.playlist.index_of(p)) {
            return Some(index);
        }
        let next = self.choose_next(current, false)?;
        self.upcoming = Some(self.playlist.tracks[next].path.clone());
        Some(next)
    }

    /// Drop the remembered upcoming track (and any gapless preload of it),
    /// e.g. after shuffle/repeat changes, a sort, or a removal.
    fn forget_upcoming(&mut self) {
        self.upcoming = None;
        if self.autoplay_preloaded {
            let _ = self.playback.clear_queued();
            self.autoplay_preloaded = false;
        }
    }

    fn toggle_shuffle(&mut self) {
        self.shuffle = !self.shuffle;
        self.history.clear();
        if self.shuffle
            && let Some(path) = self
                .playing_track
                .and_then(|i| self.playlist.tracks.get(i))
                .map(|t| t.path.clone())
        {
            self.history.push(path);
        }
        self.forget_upcoming();
        self.status_message = if self.shuffle { "Shuffle on." } else { "Shuffle off." }.to_string();
    }

    fn cycle_repeat(&mut self) {
        self.repeat = self.repeat.cycle();
        self.forget_upcoming();
        self.status_message = format!("{}.", self.repeat.label());
    }

    /// Rows a right-click acts on: the whole selection when the clicked row
    /// is part of a multi-selection, otherwise just that row.
    fn context_targets(&self, index: usize) -> Vec<usize> {
        if self.selection.contains(index) && self.selection.len() > 1 {
            let mut rows = self.selection.indices_desc();
            rows.reverse();
            rows
        } else {
            vec![index]
        }
    }

    fn crate_track(&self, path: &Path) -> Option<CrateTrack> {
        let t = self.playlist.tracks.iter().find(|t| t.path == path)?;
        Some(CrateTrack {
            path: t.path.clone(),
            title: t.title.clone(),
            artist: t.artist.clone(),
            duration_secs: t.duration_secs,
            bpm: t.bpm,
            key: t.key.clone(),
        })
    }

    fn add_to_crate(&mut self, name: &str, paths: &[PathBuf]) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let tracks: Vec<CrateTrack> = paths.iter().filter_map(|p| self.crate_track(p)).collect();
        let added = self.crates.add(name, tracks);
        if self.export_rekordbox() {
            self.status_message = if self.rekordbox_ready() {
                format!(
                    "Added {added} to \"{name}\". In rekordbox: refresh the rekordbox xml list, then right-click \"{name}\" → Import Playlist."
                )
            } else {
                format!("Added {added} to \"{name}\". Finish the one-time rekordbox setup to see it there.")
            };
        }
        if !self.rekordbox_ready() {
            self.show_rekordbox = true;
        }
        dev::log(format!("rekordbox crate {name}: +{added}"));
    }

    /// Re-read rekordbox's settings, pick the export file and write the XML.
    /// Returns false (with a status message) if writing failed.
    fn export_rekordbox(&mut self) -> bool {
        // Tests run on machines with a real rekordbox; never write its file.
        if cfg!(test) {
            return true;
        }
        self.refresh_rekordbox_setup();
        let xml = self.crates.to_xml(env!("CARGO_PKG_VERSION"));
        match rekordbox::write_xml(&self.rb_target.path, &xml) {
            Ok(()) => true,
            Err(err) => {
                self.status_message = format!("Couldn't write the rekordbox file: {err}");
                false
            }
        }
    }

    fn refresh_rekordbox_setup(&mut self) {
        self.rb_setup = RekordboxSetup::detect();
        self.rb_target = rekordbox::export_target(&self.rb_setup);
    }

    /// rekordbox reads our file and shows its "rekordbox xml" list.
    fn rekordbox_ready(&self) -> bool {
        self.rb_target.rekordbox_reads_it && self.rb_setup.xml_list_visible == Some(true)
    }

    fn draw_rekordbox_windows(&mut self, ctx: &egui::Context) {
        if let Some((mut name, paths)) = self.rb_new.take() {
            let mut keep_open = true;
            let mut create = false;
            egui::Window::new("New rekordbox playlist")
                .collapsible(false)
                .resizable(false)
                .open(&mut keep_open)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "Name for the playlist ({} song{}):",
                        paths.len(),
                        if paths.len() == 1 { "" } else { "s" }
                    ));
                    let edit = ui.text_edit_singleline(&mut name);
                    edit.request_focus();
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.button("Create and add").clicked() || enter {
                        create = true;
                    }
                });
            if create && !name.trim().is_empty() {
                self.add_to_crate(&name, &paths);
            } else if keep_open {
                // Enter on an empty name: stay open and wait for a name.
                self.rb_new = Some((name, paths));
            }
        }

        if !self.show_rekordbox {
            return;
        }
        let mut open = true;
        let ok = self.palette.value_done;
        let todo = self.palette.accent_text;
        egui::Window::new("Rekordbox")
            .open(&mut open)
            .collapsible(false)
            .default_width(560.0)
            .show(ctx, |ui| {
                ui.label(
                    "Send songs from Qinip into rekordbox playlists. Right-click songs → \
                     Add to Rekordbox playlist. Qinip never touches your rekordbox library \
                     itself; you import what you want.",
                );
                ui.add_space(8.0);
                ui.heading("One-time setup");

                let step = |ui: &mut egui::Ui, done: bool, text: &str| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(if done { "✓" } else { "●" })
                                .color(if done { ok } else { todo })
                                .strong(),
                        );
                        ui.label(text);
                    });
                };

                let found = self.rb_setup.rekordbox_found();
                step(
                    ui,
                    found,
                    if found {
                        "rekordbox is installed."
                    } else {
                        "rekordbox not found on this computer. Install rekordbox 6 or 7, open it once, then Check again."
                    },
                );

                if self.rb_target.rekordbox_reads_it {
                    step(ui, true, "Qinip writes its playlists to the file rekordbox already reads. Nothing to set.");
                } else {
                    step(
                        ui,
                        false,
                        "Point rekordbox at Qinip's file: rekordbox → Preferences → Advanced → \
                         Database → rekordbox xml → Imported Library → Browse, and pick this file:",
                    );
                    let path = self.rb_target.path.display().to_string();
                    ui.horizontal(|ui| {
                        ui.monospace(&path);
                        if ui.small_button("Copy path").clicked() {
                            ui.ctx().copy_text(path.clone());
                        }
                    });
                }

                match self.rb_setup.xml_list_visible {
                    Some(true) => step(ui, true, "The \"rekordbox xml\" list is switched on in rekordbox."),
                    _ => step(
                        ui,
                        false,
                        "Switch on the list: rekordbox → Preferences → View → Layout → under \
                         Media Browser tick \"rekordbox xml\". (rekordbox saves this when it \
                         quits, so Qinip may only see the tick after you quit rekordbox once.)",
                    ),
                }

                ui.horizontal(|ui| {
                    if cfg!(target_os = "macos")
                        && ui.button("Open rekordbox").clicked()
                        && let Err(err) = file_ops::open_rekordbox()
                    {
                        self.status_message = err;
                    }
                    if ui.button("Check again").clicked() {
                        self.refresh_rekordbox_setup();
                    }
                    if ui.button("Show the file").clicked() {
                        let _ = self.export_rekordbox();
                        if let Err(err) = file_ops::open_enclosing_folder(&self.rb_target.path) {
                            self.status_message = err;
                        }
                    }
                });

                ui.add_space(8.0);
                ui.heading("Each time you add songs");
                ui.label("1. In rekordbox's left column, click the refresh icon on \"rekordbox xml\".");
                ui.label("2. Open rekordbox xml → Playlists → Qinip.");
                ui.label("3. Right-click your playlist → Import Playlist (or drag it onto your Playlists).");
                ui.label(
                    egui::RichText::new(
                        "Imported it before? Delete the old copy in rekordbox first, or you get two. \
                         Songs already in rekordbox keep their old BPM/key unless you select them in \
                         the rekordbox xml playlist and choose Import To Collection.",
                    )
                    .weak(),
                );

                ui.add_space(8.0);
                ui.heading("Your Qinip playlists");
                if self.crates.crates.is_empty() {
                    ui.label(egui::RichText::new("None yet. Right-click a song to start one.").weak());
                }
                let mut remove: Option<String> = None;
                egui::Grid::new("rb_crates").num_columns(3).striped(true).show(ui, |ui| {
                    for c in &self.crates.crates {
                        ui.label(&c.name);
                        ui.label(format!("{} songs", c.tracks.len()));
                        if ui.small_button("Remove").on_hover_text(
                            "Removes it from Qinip's list. Playlists you already imported stay in rekordbox.",
                        ).clicked() {
                            remove = Some(c.name.clone());
                        }
                        ui.end_row();
                    }
                });
                if let Some(name) = remove {
                    self.crates.remove_crate(&name);
                    let _ = self.export_rekordbox();
                }
            });
        if !open {
            self.show_rekordbox = false;
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        self.palette = self.theme.palette(system_dark(ctx));
        if self.applied_palette != Some(self.palette) {
            let theme = if self.palette.is_dark {
                egui::Theme::Dark
            } else {
                egui::Theme::Light
            };
            ctx.set_theme(theme);
            ctx.set_visuals_of(theme, self.palette.visuals());
            self.applied_palette = Some(self.palette);
        }
    }

    fn stop_playback(&mut self) {
        let _ = self.playback.pause();
        let _ = self.playback.seek_secs(0.0);
        self.seek_slider = 0.0;
        self.last_listen_at = None;
        self.status_message = "Stopped.".to_string();
        dev::log("stop");
        self.sync_system_media();
    }

    fn seek_relative(&mut self, delta_secs: f64) {
        let status = self.playback.status();
        let duration = status.duration_secs();
        if duration <= 0.0 {
            return;
        }
        let pos = (self.seek_slider + delta_secs).clamp(0.0, duration);
        self.seek_slider = pos;
        let _ = self.playback.seek_secs(pos);
        dev::log(format!("seek relative {delta_secs:+.0}s → {pos:.1}s"));
    }

    fn has_transport_target(&self) -> bool {
        !self.playlist.tracks.is_empty()
            && (self.playing_track.is_some()
                || self.selected().is_some()
                || self.playback.status().duration_secs() > 0.0)
    }

    fn can_play_or_pause(&self) -> bool {
        !self.playlist.tracks.is_empty()
    }

    fn cycle_sort_for_column(&mut self, column: SortColumn) {
        self.playlist_sort = match self.playlist_sort {
            Some((col, SortDirection::Asc)) if col == column => Some((column, SortDirection::Desc)),
            Some((col, SortDirection::Desc)) if col == column => None,
            _ => Some((column, SortDirection::Asc)),
        };
        self.apply_playlist_sort();
    }

    fn apply_playlist_sort(&mut self) {
        self.forget_upcoming();
        let playing_path = self
            .playing_track
            .and_then(|i| self.playlist.tracks.get(i).map(|t| t.path.clone()));
        // Selection is index-based; carry it across the reorder by path.
        let old_paths: Vec<PathBuf> = self.playlist.tracks.iter().map(|t| t.path.clone()).collect();

        match self.playlist_sort {
            Some((column, direction)) => self.playlist.sort_by(column, direction),
            None => self.playlist.restore_load_order(),
        }

        self.playing_track = playing_path
            .as_ref()
            .and_then(|path| self.playlist.index_of(path));
        let playlist = &self.playlist;
        self.selection
            .remap(|old| old_paths.get(old).and_then(|p| playlist.index_of(p)));
    }

    fn open_track_folder(&mut self, index: usize) {
        let Some(track) = self.playlist.tracks.get(index) else {
            return;
        };
        match file_ops::open_enclosing_folder(&track.path) {
            Ok(()) => self.status_message = format!("Opened {}", track.filename_label()),
            Err(err) => self.status_message = err,
        }
    }

    /// Backspace/Delete: remove every selected row (or just the anchor).
    fn remove_selected(&mut self) {
        let rows = if self.selection.is_empty() {
            self.selected().into_iter().collect()
        } else {
            self.selection.indices_desc()
        };
        self.remove_tracks(&rows);
    }

    fn remove_tracks(&mut self, rows: &[usize]) {
        let removed = self.take_rows(rows);
        self.status_message = match removed.as_slice() {
            [] => return,
            [track] => format!("Removed {} from playlist", track.display_label()),
            tracks => format!("Removed {} tracks from playlist", tracks.len()),
        };
        dev::log(self.status_message.clone());
    }

    /// Take rows out of the playlist. When one of them is playing, the next
    /// track that stays starts, so sorting a folder never goes quiet.
    fn take_rows(&mut self, rows: &[usize]) -> Vec<TrackEntry> {
        let mut rows: Vec<usize> = rows.to_vec();
        rows.sort_unstable();
        rows.dedup();
        rows.retain(|&i| i < self.playlist.tracks.len());
        let Some(&first) = rows.first() else {
            return Vec::new();
        };
        let carry_on = self
            .row_in_play()
            .filter(|row| rows.contains(row))
            .and_then(|row| self.next_staying(row, &rows))
            .map(|i| self.playlist.tracks[i].path.clone());

        // Highest index first so the remaining indices stay valid.
        let mut taken: Vec<TrackEntry> = rows.iter().rev().filter_map(|&i| self.take_row(i)).collect();
        taken.reverse();

        if self.playlist.tracks.is_empty() {
            self.selection.clear();
        } else {
            // Land the focus where the removed block started.
            self.selection.select_only(first.min(self.playlist.tracks.len() - 1));
            self.scroll_to_selected = true;
        }
        if let Some(index) = carry_on.and_then(|path| self.playlist.index_of(&path)) {
            self.request_play(index);
        } else {
            self.sync_system_media();
        }
        taken
    }

    /// The row being heard, or about to be (still decoding).
    fn row_in_play(&self) -> Option<usize> {
        self.pending_play
            .as_ref()
            .and_then(|path| self.playlist.index_of(path))
            .or_else(|| self.playing_track.filter(|_| self.playback.status().is_playing()))
    }

    /// The track to go on with after `current` when all of `leaving` go.
    fn next_staying(&self, current: usize, leaving: &[usize]) -> Option<usize> {
        let len = self.playlist.tracks.len();
        let stays = |i: &usize| !leaving.contains(i);
        if self.shuffle {
            let played = |i: usize| self.history.contains(&self.playlist.tracks[i].path);
            let pool: Vec<usize> = (0..len).filter(stays).collect();
            let fresh: Vec<usize> = pool.iter().copied().filter(|&i| !played(i)).collect();
            let pool = if fresh.is_empty() && self.repeat != RepeatMode::Off { pool } else { fresh };
            return (!pool.is_empty()).then(|| pool[fastrand::usize(..pool.len())]);
        }
        (current + 1..len).find(stays).or_else(|| {
            (self.repeat != RepeatMode::Off)
                .then(|| (0..current).find(stays))
                .flatten()
        })
    }

    fn take_row(&mut self, index: usize) -> Option<TrackEntry> {
        let removed = self.playlist.remove_at(index)?;
        if self.upcoming.as_ref() == Some(&removed.path) {
            self.forget_upcoming();
        }
        if self.pending_play.as_ref() == Some(&removed.path) {
            self.pending_play = None;
        }
        self.history.retain(|p| p != &removed.path);

        self.audio_cache.remove(&removed.path);
        self.waveform_cache.remove(&removed.path);

        if self.playing_track == Some(index) {
            let _ = self.playback.pause();
            self.playing_track = None;
            self.was_playing = false;
        } else if let Some(playing) = self.playing_track
            && playing > index
        {
            self.playing_track = Some(playing - 1);
        }
        self.selection.after_remove(index);
        dev::log(format!("left the playlist: {}", removed.path.display()));
        Some(removed)
    }

    /// Empty the list and stop. Files on disk are untouched.
    fn clear_playlist(&mut self) {
        if self.playlist.tracks.is_empty() {
            return;
        }
        let count = self.playlist.tracks.len();
        let _ = self.playback.unload();
        self.forget_upcoming();
        self.clear_loop();
        self.playlist = Playlist::new();
        self.audio_cache.clear();
        self.waveform_cache.clear();
        self.selection.clear();
        self.history.clear();
        self.playing_track = None;
        self.was_playing = false;
        self.last_listen_at = None;
        self.confirm_delete = None;
        self.move_dialog = None;
        self.rb_new = None;
        self.pending_play = None;
        self.autoplay_preloaded = false;
        self.seek_slider = 0.0;
        self.status_message = format!("Cleared playlist ({count} tracks)");
        dev::log("playlist cleared");
        self.sync_system_media();
    }

    fn delete_from_disk(&mut self, paths: &[PathBuf]) {
        self.confirm_delete = None;
        let mut gone = Vec::new();
        let mut failed = None;
        for path in paths {
            let Some(row) = self.playlist.index_of(path) else {
                continue;
            };
            match std::fs::remove_file(path) {
                Ok(()) => gone.push(row),
                Err(err) => failed = Some(err),
            }
        }
        let gone = self.take_rows(&gone);
        self.status_message = match (gone.as_slice(), failed) {
            (_, Some(err)) => format!(
                "Deleted {} of {} from disk. The rest failed: {err}",
                gone.len(),
                paths.len()
            ),
            ([track], None) => format!("Deleted from disk: {}", track.display_label()),
            (tracks, None) => format!("Deleted {} files from disk", tracks.len()),
        };
        dev::log(self.status_message.clone());
    }

    fn show_move_alert(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.status_message = message.clone();
        self.move_dialog = Some(MoveDialog::Alert(message));
    }

    /// Ask for a folder, then move these rows there.
    fn move_to_folder(&mut self, rows: &[usize]) {
        let Some(folder) = rfd::FileDialog::new()
            .set_title("Move to folder")
            .pick_folder()
        else {
            return;
        };
        self.move_into(rows, &folder);
    }

    /// M: move the selected tracks to the folder used last, or ask for one.
    fn move_selected(&mut self) {
        let Some(index) = self.selected() else {
            return;
        };
        let rows = self.context_targets(index);
        match self.last_move_folder.clone() {
            Some(folder) => self.move_into(&rows, &folder),
            None => self.move_to_folder(&rows),
        }
    }

    /// Move tracks into `folder`. Names that are taken there are asked about
    /// afterwards, so one clash does not hold up the rest.
    pub(crate) fn move_into(&mut self, rows: &[usize], folder: &Path) {
        // The remembered folder may be renamed, deleted or on an unplugged drive.
        if !folder.is_dir() {
            self.show_move_alert(format!("Can't find the folder {}.", folder.display()));
            return;
        }
        let mut moves = Vec::new();
        let mut taken = Vec::new();
        let mut already_there = 0;
        for &row in rows {
            let Some(old) = self.playlist.tracks.get(row).map(|t| t.path.clone()) else {
                continue;
            };
            let Some(name) = old.file_name() else {
                continue;
            };
            let new = folder.join(name);
            if new == old {
                already_there += 1;
            } else if new.exists() {
                taken.push((old, new));
            } else {
                moves.push((old, new));
            }
        }
        if moves.is_empty() && taken.is_empty() {
            if already_there > 0 {
                self.show_move_alert("Already in that folder.");
            }
            return;
        }
        self.move_files(moves);
        if self.move_dialog.is_none() && !taken.is_empty() {
            self.move_dialog = Some(MoveDialog::NameCollision(taken));
        }
    }

    /// Move the files (`file_ops::move_file`: rename, or copy-then-delete
    /// across volumes) and take their rows off the list. They leave on
    /// purpose: "move" is how a DJ files a keeper away.
    fn move_files(&mut self, moves: Vec<(PathBuf, PathBuf)>) {
        let mut done: Vec<(usize, PathBuf)> = Vec::new();
        let mut failed = None;
        let mut in_playlists = false;
        for (old, new) in moves {
            let Some(row) = self.playlist.index_of(&old) else {
                continue;
            };
            // Two selected files can share a name; the first one has it now.
            let result = if new.exists() {
                Err(format!("{} is already there", file_label(&new)))
            } else {
                file_ops::move_file(&old, &new).map_err(|err| err.to_string())
            };
            match result {
                Ok(()) => {
                    dev::log(format!("moved {} to {}", old.display(), new.display()));
                    in_playlists |= self.crates.relocate(&old, &new);
                    done.push((row, new));
                }
                Err(err) => failed = Some(format!("{}: {err}", file_label(&old))),
            }
        }

        if let Some((_, new)) = done.first() {
            self.last_move_folder = new.parent().map(Path::to_path_buf);
            let folder = self.last_move_folder.as_deref().map(folder_name).unwrap_or_default();
            done.sort_unstable_by_key(|(row, _)| *row);
            let rows: Vec<usize> = done.iter().map(|(row, _)| *row).collect();
            let batch: Vec<MovedTrack> = self
                .take_rows(&rows)
                .into_iter()
                .zip(done)
                .map(|(track, (_, now_at))| MovedTrack { track, now_at })
                .collect();
            self.status_message = match batch.as_slice() {
                [one] => format!("Moved {} to {folder}", one.track.display_label()),
                many => format!("Moved {} tracks to {folder}", many.len()),
            };
            self.moves.push(batch);
            if self.moves.len() > UNDO_STEPS {
                self.moves.remove(0);
            }
            if in_playlists {
                self.export_rekordbox();
            }
        }
        if let Some(err) = failed {
            self.show_move_alert(format!("Move failed. {err}"));
        }
    }

    /// Where the newest move went, for the Undo button.
    fn last_move_label(&self) -> Option<String> {
        let batch = self.moves.last()?;
        let folder = batch.first()?.now_at.parent().map(folder_name)?;
        Some(match batch.len() {
            1 => format!("Undo move to {folder}"),
            n => format!("Undo moving {n} to {folder}"),
        })
    }

    /// Put the files of the newest move back where they came from, rows included.
    pub(crate) fn undo_move(&mut self) {
        let Some(batch) = self.moves.pop() else {
            return;
        };
        let mut back = Vec::new();
        let mut failed: Option<String> = None;
        let mut stuck = Vec::new();
        let mut in_playlists = false;
        for moved in batch {
            let home = moved.track.path.clone();
            let result = if home.exists() {
                Err("another file has its old place now".to_string())
            } else {
                file_ops::move_file(&moved.now_at, &home).map_err(|err| err.to_string())
            };
            match result {
                Ok(()) => {
                    in_playlists |= self.crates.relocate(&moved.now_at, &home);
                    let mut track = moved.track;
                    // An analysis that was running lost its row; start it again.
                    if !matches!(track.analysis, AnalysisState::Done | AnalysisState::Failed(_)) {
                        track.analysis = AnalysisState::Pending;
                    }
                    // The folder may have been loaded again in the meantime.
                    if self.playlist.index_of(&home).is_none() {
                        self.playlist.put_back(track);
                    }
                    back.push(home);
                }
                Err(err) => {
                    failed = Some(format!("{}: {err}", file_label(&moved.now_at)));
                    stuck.push(moved);
                }
            }
        }
        if !stuck.is_empty() {
            self.moves.push(stuck);
        }
        self.apply_playlist_sort();
        self.analyze_pending();
        let rows: Vec<usize> = back.iter().filter_map(|p| self.playlist.index_of(p)).collect();
        if let Some((first, rest)) = rows.split_first() {
            self.selection.select_only(*first);
            for row in rest {
                self.selection.toggle(*row);
            }
            self.scroll_to_selected = true;
            self.status_message = match rest.len() {
                0 => format!("Put {} back", self.playlist.tracks[*first].display_label()),
                n => format!("Put {} tracks back", n + 1),
            };
        }
        if in_playlists {
            self.export_rekordbox();
        }
        if let Some(err) = failed {
            self.show_move_alert(format!("Could not undo the move. {err}"));
        }
    }

    fn draw_move_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.move_dialog.clone() else {
            return;
        };

        let mut open = true;
        match dialog {
            MoveDialog::Alert(message) => {
                egui::Window::new("Could not move track")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                    .open(&mut open)
                    .show(ctx, |ui| {
                        ui.label(message);
                        if ui.button("OK").clicked() {
                            self.move_dialog = None;
                        }
                    });
            }
            MoveDialog::NameCollision(mut clashes) => {
                let Some((old, new)) = clashes.first().cloned() else {
                    self.move_dialog = None;
                    return;
                };
                let danger = self.palette.value_failed;
                let folder = new.parent().map(folder_name).unwrap_or_default();
                let mut answer = None;
                egui::Window::new("File already exists")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                    .open(&mut open)
                    .show(ctx, |ui| {
                        ui.label(format!("{folder} already has a file named “{}”.", file_label(&new)));
                        ui.label("This track was not moved and is still in your playlist.");
                        if clashes.len() > 1 {
                            ui.label(format!("{} more after this one.", clashes.len() - 1));
                        }
                        ui.horizontal(|ui| {
                            if ui.button("Leave it here").clicked() {
                                answer = Some(false);
                            }
                            if ui
                                .button(egui::RichText::new("Replace file in folder").color(danger))
                                .clicked()
                            {
                                answer = Some(true);
                            }
                        });
                    });
                if let Some(replace) = answer {
                    clashes.remove(0);
                    self.move_dialog =
                        (!clashes.is_empty()).then_some(MoveDialog::NameCollision(clashes));
                    if replace {
                        match std::fs::remove_file(&new) {
                            Ok(()) => self.move_files(vec![(old, new)]),
                            Err(err) => self
                                .show_move_alert(format!("Could not replace existing file: {err}")),
                        }
                    }
                }
            }
        }

        if !open {
            self.move_dialog = None;
        }
    }

    /// Drop the tagged BPM/key (and any earlier result) and analyze again.
    fn reanalyze_tracks(&mut self, rows: &[usize]) {
        for &index in rows {
            let Some(track) = self.playlist.tracks.get_mut(index) else {
                continue;
            };
            track.mark_for_reanalysis();
            let path = track.path.clone();
            if let Some(audio) = self.audio_cache.get(&path).map(Arc::clone) {
                track.analysis = AnalysisState::Analyzing;
                self.spawn_analysis(path, audio);
            } else {
                track.analysis = AnalysisState::Loading;
                self.worker.enqueue(WorkerJob::LoadTrack {
                    path,
                    autoplay: false,
                });
            }
        }
        self.status_message = match rows {
            [row] => format!("Re-analyzing {}…", self.playlist.tracks[*row].display_label()),
            rows => format!("Re-analyzing {} tracks…", rows.len()),
        };
    }

    fn write_tags_for(&mut self, rows: &[usize]) {
        let (mut wrote, mut had_them, mut not_ready) = (0, 0, 0);
        let mut failed = None;
        for track in rows.iter().filter_map(|&i| self.playlist.tracks.get(i)) {
            let (Some(bpm), Some(key)) = (track.bpm, &track.key) else {
                not_ready += 1;
                continue;
            };
            match tags::write_analysis_tags(&track.path, bpm, key) {
                Ok(true) => wrote += 1,
                Ok(false) => had_them += 1,
                Err(err) => failed = Some(err),
            }
        }
        let mut parts = Vec::new();
        if wrote > 0 {
            parts.push(format!("Wrote BPM/Key tags to {wrote} file{}", plural(wrote)));
        }
        if had_them > 0 {
            parts.push(format!("{had_them} already had them"));
        }
        if not_ready > 0 {
            parts.push(format!("{not_ready} still being analyzed"));
        }
        if let Some(err) = failed {
            parts.push(format!("tag write failed: {err}"));
        }
        self.status_message = format!("{}.", parts.join(", "));
        dev::log(self.status_message.clone());
    }

    fn toggle_playback(&mut self) {
        let status = self.playback.status();
        if status.is_playing() {
            let _ = self.playback.pause();
            self.last_listen_at = None;
        } else if self.playing_track.is_some() {
            let _ = self.playback.play();
        } else if let Some(index) = self.selected() {
            self.request_play(index);
        }
        self.sync_system_media();
    }

    fn clear_loop(&mut self) {
        self.loop_beats = None;
        self.loop_start_secs = 0.0;
        self.loop_end_secs = 0.0;
        let _ = self.playback.clear_loop();
    }

    fn current_beats(&self) -> Option<&BeatGrid> {
        let index = self.playing_track.or(self.selected())?;
        self.playlist.tracks.get(index).map(|t| &t.beats)
    }

    fn current_bpm(&self) -> Option<f32> {
        let index = self.playing_track.or(self.selected())?;
        self.playlist.tracks.get(index)?.bpm
    }

    fn set_beat_loop(&mut self, beats: u32) {
        if self.loop_beats == Some(beats) {
            self.clear_loop();
            self.status_message = "Loop off.".to_string();
            return;
        }

        let Some(bpm) = self.current_bpm().filter(|b| *b > 0.0) else {
            self.status_message = "Loop needs BPM — wait for analysis.".to_string();
            return;
        };

        let position = self.playback.status().position_secs();
        // Start on the beat being heard: on the kick, where there is one.
        let heard = self.playback.status().heard_secs();
        let Some((start, beat_secs)) = self.current_beats().and_then(|grid| {
            let start = grid.beat_before(heard).or_else(|| grid.beat_after(heard))?;
            Some((start, grid.beat_secs()))
        }) else {
            self.status_message = "Loop needs the beats — wait for analysis.".to_string();
            return;
        };
        let end = start + beat_secs * beats as f64;

        let duration = self.playback.status().duration_secs();
        if duration > 0.0 && end > duration {
            self.status_message = "Loop extends past track end.".to_string();
            return;
        }

        self.loop_beats = Some(beats);
        self.loop_start_secs = start;
        self.loop_end_secs = end;
        let _ = self.playback.set_loop_secs(start, end);
        self.seek_slider = start.max(position);
        if position >= end {
            let _ = self.playback.seek_secs(start);
            self.seek_slider = start;
        }
        self.status_message = format!("{beats}-beat loop (quantized @ {bpm:.0} BPM)");
        dev::log(format!("{beats}-beat loop: {start:.3}s..{end:.3}s"));
    }

    /// Try to open the audio output again (after plugging in headphones etc.). `quiet` is
    /// the automatic retry: it says nothing on failure so the status line is not spammed.
    fn retry_audio_output(&mut self, quiet: bool) {
        match PlaybackEngine::new() {
            Ok(engine) => {
                self.playback = engine;
                let _ = self.playback.set_volume(self.volume);
                let _ = self.playback.set_eq(self.eq);
                self.audio_error = None;
                self.audio_retry_at = None;
                self.autoplay_preloaded = false;
                self.upcoming = None;
                self.status_message = "Audio output connected.".to_string();
                dev::log("audio output reconnected");
                self.resume_after_audio_loss();
            }
            Err(err) => {
                self.audio_error = Some(err.to_string());
                if !quiet {
                    self.status_message = format!("Still no audio output: {err}");
                }
            }
        }
    }

    /// After the output came back: reload the track that was playing when the device
    /// vanished, at the same position, and keep playing if it was.
    fn resume_after_audio_loss(&mut self) {
        let Some((index, position, was_playing)) = self.resume_after_audio.take() else {
            self.playing_track = None;
            return;
        };
        let audio = self
            .playlist
            .tracks
            .get(index)
            .and_then(|t| self.audio_cache.get(&t.path))
            .map(Arc::clone);
        let Some(audio) = audio else {
            self.playing_track = None;
            return;
        };
        let _ = self.playback.load(audio);
        let _ = self.playback.seek_secs(position);
        if was_playing {
            let _ = self.playback.play();
        }
        self.playing_track = Some(index);
        self.status_message = "Audio output reconnected — resuming.".to_string();
        dev::log(format!("resumed #{index} at {position:.1}s after audio loss"));
    }

    /// Output-device news from the stream's own threads (see `StreamEvent`). A changed
    /// default device needs nothing: CoreAudio reroutes the running stream. A lost device
    /// paused it for good; the engine drops the dead stream and the UI retries every
    /// `AUDIO_RETRY_EVERY` until an output is back.
    fn handle_stream_events(&mut self, ctx: &egui::Context) {
        match self.playback.take_stream_event() {
            StreamEvent::None => {}
            StreamEvent::DeviceChanged => {
                self.status_message = "Audio output switched to the new default device.".to_string();
                dev::log("audio output rerouted");
            }
            StreamEvent::DeviceLost => {
                let status = self.playback.status();
                self.resume_after_audio = self
                    .playing_track
                    .map(|i| (i, status.position_secs(), status.is_playing()));
                self.playback.drop_output();
                self.audio_error = Some("audio device disconnected".to_string());
                self.audio_retry_at = Some(std::time::Instant::now());
                self.status_message =
                    "Audio device disconnected — reconnecting when one is back…".to_string();
                dev::log("audio output lost");
            }
        }
        if self.audio_error.is_some() {
            if self.audio_retry_at.is_none_or(|t| t.elapsed() >= AUDIO_RETRY_EVERY) {
                self.audio_retry_at = Some(std::time::Instant::now());
                self.retry_audio_output(true);
            }
            ctx.request_repaint_after(AUDIO_RETRY_EVERY);
        }
    }

    fn sync_system_media(&mut self) {
        let status = self.playback.status();
        let (title, artist) = self
            .playing_track
            .and_then(|i| self.playlist.tracks.get(i))
            .map(|t| (t.title.as_str(), t.artist.as_str()))
            .unwrap_or(("Qinip", ""));

        let duration = status.duration_secs();
        let Some(media) = self.system_media.as_mut() else {
            return;
        };
        media.set_metadata(title, artist, duration);
        media.set_playback(status.is_playing(), status.position_secs(), duration);
    }

    fn poll_system_media(&mut self) {
        let Some(media) = self.system_media.as_mut() else {
            return;
        };
        let events = media.poll();
        for event in events {
            match event {
                MediaControlEvent::Play => {
                    if !self.playback.status().is_playing() {
                        self.toggle_playback();
                    }
                }
                MediaControlEvent::Pause => {
                    if self.playback.status().is_playing() {
                        let _ = self.playback.pause();
                        self.last_listen_at = None;
                        self.sync_system_media();
                    }
                }
                MediaControlEvent::Toggle => self.toggle_playback(),
                MediaControlEvent::Next => self.play_next(),
                MediaControlEvent::Previous => self.play_previous(),
                MediaControlEvent::Stop => self.stop_playback(),
                MediaControlEvent::SetPosition(pos) => {
                    let secs = pos.0.as_secs_f64();
                    self.seek_slider = secs;
                    let _ = self.playback.seek_secs(secs);
                    self.sync_system_media();
                }
                _ => {}
            }
        }
    }

    fn handle_keyboard(&mut self, ctx: &egui::Context) {
        // Typing in a dialog (e.g. a playlist name) must not delete tracks or
        // select-all the playlist.
        if ctx.text_edit_focused() {
            return;
        }
        let pressed = |key| ctx.input(|i| i.key_pressed(key));
        // `command` is Cmd on macOS and Ctrl elsewhere.
        let command = ctx.input(|i| i.modifiers.command);

        // A question on screen gets the keyboard to itself.
        if self.confirm_delete.is_some() || self.move_dialog.is_some() {
            if pressed(egui::Key::Escape) {
                self.confirm_delete = None;
                self.move_dialog = None;
            }
            return;
        }
        if ctx.any_popup_open() {
            return;
        }

        // A slider or button keeps the keyboard after a click, and would take
        // Space and the arrows. Only Tab should hand those over.
        if ctx.input(|i| i.pointer.any_released())
            && let Some(id) = ctx.memory(|m| m.focused())
        {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        let on_widget = ctx.memory(|m| m.focused()).is_some();

        if command {
            if pressed(egui::Key::A) {
                self.select_all_tracks();
            }
            if pressed(egui::Key::Z) {
                self.undo_move();
            }
            return;
        }
        if pressed(egui::Key::Escape)
            && self.selection.len() > 1
            && let Some(anchor) = self.selected()
        {
            // Collapse a multi-selection back to just the anchor.
            self.selection.select_only(anchor);
        }
        // macOS delete-key often arrives as Backspace; Delete covers Windows/Linux.
        if pressed(egui::Key::Backspace) || pressed(egui::Key::Delete) {
            self.remove_selected();
        }
        if pressed(egui::Key::M) {
            self.move_selected();
        }
        if on_widget {
            return;
        }
        if pressed(egui::Key::Enter)
            && let Some(index) = self.selected()
        {
            self.request_play(index);
        }
        if pressed(egui::Key::Space) {
            self.toggle_playback();
        }
        if pressed(egui::Key::ArrowUp) {
            self.step_selection(-1);
        }
        if pressed(egui::Key::ArrowDown) {
            self.step_selection(1);
        }
        if pressed(egui::Key::ArrowLeft) {
            self.seek_relative(-10.0);
        }
        if pressed(egui::Key::ArrowRight) {
            self.seek_relative(10.0);
        }
    }

    /// Up/Down: go to the row above or below. While music plays, that track
    /// plays; otherwise it is only selected.
    fn step_selection(&mut self, by: isize) {
        let len = self.playlist.tracks.len();
        if len == 0 {
            return;
        }
        let index = match self.selected() {
            Some(row) => row.saturating_add_signed(by).min(len - 1),
            None => 0,
        };
        if self.selected() == Some(index) && self.selection.len() == 1 {
            return;
        }
        if self.row_in_play().is_some() {
            self.request_play(index);
        } else {
            self.select_track(index);
            self.scroll_to_selected = true;
        }
    }

    /// Count listened seconds from how far the playhead moved, so a throttled
    /// or hidden window still accrues; a seek (big jump either way) does not.
    fn accumulate_listen_time(&mut self) {
        let status = self.playback.status();
        if !status.is_playing() {
            self.last_listen_at = None;
            return;
        }

        let Some(index) = self.playing_track else {
            self.last_listen_at = None;
            return;
        };

        let position = status.position_secs();
        if let Some(last) = self.last_listen_at {
            let dt = position - last;
            if dt > 0.0
                && dt < 5.0
                && let Some(track) = self.playlist.tracks.get_mut(index)
            {
                track.mark_listened(dt);
                if track.qualifies_as_played() {
                    self.was_playing = true;
                }
            }
        }

        self.last_listen_at = Some(position);
    }

    fn maybe_autoplay_next(&mut self) -> bool {
        if self.playback.take_auto_advanced() {
            self.on_auto_advanced_to_next();
            return true;
        }

        let status = self.playback.status();
        let playing = status.is_playing();
        let duration = status.duration_secs();
        let position = status.position_secs();
        let near_end = duration > 0.5 && position >= duration - 0.35;

        if self.was_playing && self.autoplay && near_end && playing {
            self.preload_upcoming_track();
        }

        // Fallback when the next track wasn't preloaded (e.g. not decoded yet).
        let at_end = duration > 0.5 && position >= duration - 0.08;
        if self.was_playing && !playing && at_end && self.autoplay {
            self.was_playing = false;
            self.last_listen_at = None;
            self.autoplay_preloaded = false;
            self.advance(false);
            return true;
        }

        false
    }

    /// Stage the next playlist track in the playback engine before the current one ends.
    fn preload_upcoming_track(&mut self) {
        if self.autoplay_preloaded || !self.autoplay {
            return;
        }
        let Some(current) = self.playing_track else {
            return;
        };
        let Some(next) = self.upcoming_index(current) else {
            return;
        };
        let path = self.playlist.tracks[next].path.clone();
        let Some(audio) = self.audio_cache.get(&path).map(Arc::clone) else {
            return;
        };
        if self.playback.queue_next(audio).is_ok() {
            self.autoplay_preloaded = true;
            dev::log(format!("preloaded next track #{next} for gapless autoplay"));
        }
    }

    /// Audio thread already swapped to the queued track — update UI state to match.
    fn on_auto_advanced_to_next(&mut self) {
        // The audio thread swapped to whatever we preloaded: `upcoming`.
        let Some(next) = self
            .upcoming
            .take()
            .and_then(|path| self.playlist.index_of(&path))
        else {
            return;
        };
        if self.shuffle {
            self.history.push(self.playlist.tracks[next].path.clone());
        }

        self.playing_track = Some(next);
        self.selection.select_only(next);
        self.scroll_to_selected = true;
        self.last_listen_at = None;
        self.autoplay_preloaded = false;
        self.clear_loop();
        self.was_playing = self
            .playlist
            .tracks
            .get(next)
            .is_some_and(|t| t.qualifies_as_played());
        self.status_message = format!(
            "Playing {}",
            self.playlist.tracks[next].display_label()
        );
        dev::log(format!("gapless autoplay → #{next}"));
        self.sync_system_media();
        self.warm_upcoming();
    }

    fn seek_from_waveform_click(&mut self, fraction: f64) {
        let duration = self.playback.status().duration_secs();
        if duration <= 0.0 {
            return;
        }
        let secs = (fraction * duration).clamp(0.0, duration);
        self.seek_slider = secs;
        let _ = self.playback.seek_secs(secs);
        dev::log(format!("waveform seek -> {secs:.1}s"));
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        let mut folders = Vec::new();
        let mut files = Vec::new();

        ctx.input(|input| {
            for dropped in &input.raw.dropped_files {
                let path = dropped.path();
                if path.is_dir() {
                    folders.push(path.to_path_buf());
                } else {
                    files.push(path.to_path_buf());
                }
            }
        });

        // Every dropped folder becomes its own group; loose files come after.
        for folder in folders {
            self.load_folder(folder);
        }
        if !files.is_empty() {
            self.load_paths(files);
        }
    }

    fn draw_eq_knobs(&mut self, ui: &mut egui::Ui) {
        // Side by side when it fits, else the transport goes on its own row.
        let side_by_side = ui.available_width() >= CONTROLS_WIDTH;
        ui.horizontal(|ui| {
            ui.label("EQ");
            ui.add_space(4.0);

            let mut changed = false;
            let mut gains = [
                (&mut self.eq.low, BAND_LABELS[0], BAND_COLORS[0]),
                (&mut self.eq.low_mid, BAND_LABELS[1], BAND_COLORS[1]),
                (&mut self.eq.hi_mid, BAND_LABELS[2], BAND_COLORS[2]),
                (&mut self.eq.hi, BAND_LABELS[3], BAND_COLORS[3]),
            ];

            for (gain, label, color) in &mut gains {
                let (r, g, b) = *color;
                let knob_color = egui::Color32::from_rgb(r, g, b);

                ui.allocate_ui(egui::vec2(56.0, 88.0), |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(
                            // The ring has the band's colour; as text it is
                            // unreadable on a light panel.
                            egui::RichText::new(*label).small(),
                        );
                        if eq_knob(ui, gain, knob_color).changed() {
                            changed = true;
                        }
                        ui.label(format!("{:.0}%", **gain * 100.0));
                    });
                });
            }

            if ui.button("Reset EQ").clicked() {
                self.eq = EqGains::default();
                changed = true;
            }

            if changed {
                let _ = self.playback.set_eq(self.eq);
            }

            if side_by_side {
                ui.separator();
                self.draw_transport_controls(ui);
            }
        });
        if !side_by_side {
            self.draw_transport_controls(ui);
        }
    }

    fn draw_transport_controls(&mut self, ui: &mut egui::Ui) {
        let playing = self.playback.status().is_playing();
        let can_transport = self.has_transport_target();
        let can_play = self.can_play_or_pause();
        let can_loop = self.current_bpm().is_some();

        let green = egui::Color32::from_rgb(45, 198, 83);
        let amber = egui::Color32::from_rgb(232, 150, 4);
        let cyan = egui::Color32::from_rgb(76, 201, 240);
        let magenta = egui::Color32::from_rgb(220, 80, 200);

        ui.vertical(|ui| {
            ui.label(egui::RichText::new("Transport").small().weak());
            ui.horizontal(|ui| {
                if transport_button(ui, "⏮", cyan, can_transport, false) {
                    self.play_previous();
                }
                if transport_button(
                    ui,
                    if playing { "⏸" } else { "▶" },
                    green,
                    can_play,
                    playing,
                ) {
                    self.toggle_playback();
                }
                if transport_button(ui, "⏭", cyan, can_transport, false) {
                    self.play_next();
                }
                if transport_button(ui, "⏹", amber, can_transport, false) {
                    self.stop_playback();
                }
                if transport_button(ui, "−10", cyan, can_transport, false) {
                    self.seek_relative(-10.0);
                }
                if transport_button(ui, "+10", cyan, can_transport, false) {
                    self.seek_relative(10.0);
                }
                if transport_button(ui, "🔀", green, can_play, self.shuffle) {
                    self.toggle_shuffle();
                }
                let repeat_icon = if self.repeat == RepeatMode::One { "🔂" } else { "🔁" };
                if transport_button(
                    ui,
                    repeat_icon,
                    green,
                    can_play,
                    self.repeat != RepeatMode::Off,
                ) {
                    self.cycle_repeat();
                }

                ui.separator();

                for beats in [2u32, 4, 8, 16] {
                    let active = self.loop_beats == Some(beats);
                    if transport_button(
                        ui,
                        &beats.to_string(),
                        magenta,
                        can_loop,
                        active,
                    ) {
                        self.set_beat_loop(beats);
                    }
                }

                ui.separator();

                let heard = self.playback.status().heard_secs();
                let glow = match self.current_beats() {
                    Some(beats) if playing => beats.glow(heard),
                    _ => 0.0,
                };
                tempo_indicator(ui, glow, self.current_bpm(), &self.palette);
            });
        });
    }

    /// Speaker button (mute toggle) + volume fader with a percentage readout.
    fn draw_volume(&mut self, ui: &mut egui::Ui) {
        let muted = self.volume <= 0.001;
        let icon = if muted { "🔇" } else { "🔊" };
        let mut changed = false;
        if ui
            .button(icon)
            .on_hover_text(if muted { "Unmute" } else { "Mute" })
            .clicked()
        {
            if muted {
                self.volume = if self.volume_before_mute > 0.001 {
                    self.volume_before_mute
                } else {
                    0.85
                };
            } else {
                self.volume_before_mute = self.volume;
                self.volume = 0.0;
            }
            changed = true;
        }

        ui.spacing_mut().slider_width = 120.0;
        changed |= ui
            .add(
                egui::Slider::new(&mut self.volume, 0.0..=1.0)
                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                    .trailing_fill(true),
            )
            .changed();
        if changed {
            let _ = self.playback.set_volume(self.volume);
        }
    }

    fn draw_waveform(&mut self, ui: &mut egui::Ui) {
        let index = match self.playing_track.or(self.selected()) {
            Some(i) => i,
            None => return,
        };

        let path = match self.playlist.tracks.get(index) {
            Some(t) => t.path.clone(),
            None => return,
        };

        let Some(bands) = self.waveform_cache.get(&path).cloned() else {
            ui.label("Waveform will appear once the track is decoded…");
            return;
        };

        let label = self.playlist.tracks[index].display_label();
        ui.label(egui::RichText::new(label).strong());

        self.draw_eq_knobs(ui);

        let desired = egui::vec2(ui.available_width(), 110.0);
        let (rect, response) = ui.allocate_exact_size(desired, egui::Sense::CLICK);
        let painter = ui.painter_at(rect);

        painter.rect_filled(rect, 4.0, self.palette.screen_bg);

        let layers = [
            (&bands.low, self.eq.low, BAND_COLORS[0]),
            (&bands.low_mid, self.eq.low_mid, BAND_COLORS[1]),
            (&bands.hi_mid, self.eq.hi_mid, BAND_COLORS[2]),
            (&bands.hi, self.eq.hi, BAND_COLORS[3]),
        ];

        let mid_y = rect.center().y;
        let half_h = rect.height() * 0.45;
        let width = rect.width();
        let n = bands
            .low
            .len()
            .max(bands.low_mid.len())
            .max(bands.hi_mid.len())
            .max(bands.hi.len())
            .max(1);

        for (peaks, gain, (r, g, b)) in layers {
            if gain <= 0.001 || peaks.is_empty() {
                continue;
            }

            let alpha = ((gain / 2.0) * 220.0).clamp(20.0, 220.0) as u8;
            let color = egui::Color32::from_rgba_unmultiplied(r, g, b, alpha);

            for (i, &(min, max)) in peaks.iter().enumerate() {
                let x = rect.left() + (i as f32 / n as f32) * width;
                let y_top = mid_y - (max * gain).clamp(0.0, 1.5).min(1.0) * half_h;
                let y_bot = mid_y - (min * gain).clamp(-1.5, 0.0).max(-1.0) * half_h;
                painter.line_segment(
                    [egui::pos2(x, y_top), egui::pos2(x, y_bot)],
                    egui::Stroke::new(1.0, color),
                );
            }
        }

        let duration = self.playback.status().duration_secs();
        if duration > 0.0 {
            let fraction = (self.seek_slider / duration).clamp(0.0, 1.0) as f32;
            let x = rect.left() + fraction * width;
            painter.line_segment(
                [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                egui::Stroke::new(2.0, self.palette.playhead),
            );

            if self.loop_beats.is_some() {
                let start_frac =
                    (self.loop_start_secs / duration).clamp(0.0, 1.0) as f32;
                let end_frac = (self.loop_end_secs / duration).clamp(0.0, 1.0) as f32;
                let loop_rect = egui::Rect::from_min_max(
                    egui::pos2(rect.left() + start_frac * width, rect.top()),
                    egui::pos2(rect.left() + end_frac * width, rect.bottom()),
                );
                painter.rect_filled(
                    loop_rect,
                    0.0,
                    egui::Color32::from_rgba_unmultiplied(220, 80, 200, 40),
                );
                painter.rect_stroke(
                    loop_rect,
                    0.0,
                    egui::Stroke::new(1.5, egui::Color32::from_rgb(220, 80, 200)),
                    egui::StrokeKind::Inside,
                );
            }
        }

        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos() {
                let fraction = ((pos.x - rect.left()) / width).clamp(0.0, 1.0) as f64;
                self.seek_from_waveform_click(fraction);
            }
    }
}

impl eframe::App for QinipApp {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(
            storage,
            SETTINGS_KEY,
            &Settings {
                volume: self.volume,
                autoplay: self.autoplay,
                auto_write_tags: self.auto_write_tags,
                theme: self.theme,
                repeat: self.repeat,
                shuffle: self.shuffle,
                last_move_folder: self.last_move_folder.clone(),
                crates: Crates::default(),
            },
        );
        eframe::set_value(storage, CRATES_KEY, &self.crates);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.apply_theme(ctx);
        self.playback.poll();
        self.handle_stream_events(ctx);
        self.poll_worker();
        self.poll_system_media();
        self.handle_drops(ctx);
        self.handle_keyboard(ctx);

        self.accumulate_listen_time();
        if self.maybe_autoplay_next() {
            // Apply Load/Play (or detect gapless swap) in the same frame — avoids a
            // visible pause between autoplay commands and the audio thread.
            self.playback.poll();
            ctx.request_repaint();
        }

        let status = self.playback.status();
        if status.is_playing() {
            self.seek_slider = status.position_secs();
            self.sync_system_media();
            // Draw a frame right on the next beat, or the light is up to a
            // frame late. In between, often enough for a smooth fade.
            let heard = status.heard_secs();
            let until_beat = self
                .current_beats()
                .and_then(|beats| beats.beat_after(heard))
                .map_or(f64::INFINITY, |beat| beat - heard + 0.001);
            ctx.request_repaint_after(Duration::from_secs_f64(until_beat.min(1.0 / 30.0)));
        } else if self.autoplay && self.playing_track.is_some() {
            // Keep polling near track boundaries so gapless preload/swap is timely.
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        } else if self.playlist.tracks.iter().any(|t| {
            matches!(
                t.analysis,
                AnalysisState::Loading | AnalysisState::Analyzing
            )
        }) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let status = self.playback.status();

        if let Some(paths) = self.confirm_delete.clone() {
            let danger = self.palette.value_failed;
            let mut open = true;
            egui::Window::new(match paths.len() {
                1 => "Delete from disk?".to_string(),
                n => format!("Delete {n} files from disk?"),
            })
            .id(egui::Id::new("confirm_delete"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ui.ctx(), |ui| {
                const SHOWN: usize = 8;
                for path in paths.iter().take(SHOWN) {
                    ui.label(file_label(path)).on_hover_text(path.display().to_string());
                }
                if paths.len() > SHOWN {
                    ui.label(format!("and {} more", paths.len() - SHOWN));
                }
                ui.label(egui::RichText::new("This cannot be undone.").color(danger));
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        self.confirm_delete = None;
                    }
                    let label = match paths.len() {
                        1 => "Delete file".to_string(),
                        n => format!("Delete {n} files"),
                    };
                    if ui.button(egui::RichText::new(label).color(danger)).clicked() {
                        self.delete_from_disk(&paths);
                    }
                });
            });
            if !open {
                self.confirm_delete = None;
            }
        }

        self.draw_move_dialog(ui.ctx());
        self.draw_rekordbox_windows(ui.ctx());

        if self.show_about {
            let mut open = true;
            egui::Window::new("About Qinip")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ui.ctx(), |ui| {
                    ui.heading(format!("Qinip {}", env!("CARGO_PKG_VERSION")));
                    ui.label("Free MP3 pack audition player.");
                    ui.add_space(6.0);
                    ui.label(
                        "Qinip is free software under the GNU General Public License v3 \
                         or later. You may use, share and change it. Source code:",
                    );
                    ui.hyperlink(env!("CARGO_PKG_REPOSITORY"));
                    ui.add_space(6.0);
                    ui.label(
                        "Tempo and key detection are Qinip's own. Built with egui, cpal, \
                         symphonia, souvlaki and other open-source crates, and set in the \
                         Inter typeface; their licenses \
                         are in THIRD_PARTY_LICENSES.html next to the app (inside the .app \
                         on macOS) and in the source repository.",
                    );
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new("Qinip makes no network connections.").weak());
                });
            if !open {
                self.show_about = false;
            }
        }

        if let Some(err) = self.audio_error.clone() {
            egui::Panel::top("audio_banner").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "No audio output ({err}). Connect speakers or headphones, then retry."
                        ))
                        .color(self.palette.accent_text),
                    );
                    if ui.button("Retry audio").clicked() {
                        self.retry_audio_output(false);
                    }
                });
            });
        }

        egui::Panel::top("top_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Load Folder").clicked()
                    && let Some(folder) = rfd::FileDialog::new().pick_folder()
                {
                    self.load_folder(folder);
                }

                ui.add_enabled_ui(!self.playlist.tracks.is_empty(), |ui| {
                    if ui.button("Clear Playlist").clicked() {
                        self.clear_playlist();
                    }
                });

                ui.checkbox(&mut self.autoplay, "Autoplay");
                ui.checkbox(&mut self.auto_write_tags, "Write BPM/Key to files")
                    .on_hover_text(
                        "When on, Qinip writes the analyzed BPM and key into each MP3's \
                         ID3 tags (only fills missing tags, never overwrites). Off by \
                         default: your files are not changed unless you turn this on or \
                         use right-click → Write BPM/Key tags.",
                    );
                egui::ComboBox::from_id_salt("theme_picker")
                    .selected_text(self.theme.label())
                    .show_ui(ui, |ui| {
                        for choice in ThemeChoice::ALL {
                            ui.selectable_value(&mut self.theme, choice, choice.label());
                        }
                    })
                    .response
                    .on_hover_text("Colour theme");
                if ui.button("Rekordbox").clicked() {
                    self.refresh_rekordbox_setup();
                    self.show_rekordbox = true;
                }
                if ui.button("About").clicked() {
                    self.show_about = true;
                }

                if let Some(label) = self.last_move_label()
                    && ui
                        .button(label)
                        .on_hover_text(if cfg!(target_os = "macos") { "⌘Z" } else { "Ctrl+Z" })
                        .clicked()
                {
                    self.undo_move();
                }

                ui.add(egui::Label::new(&self.status_message).truncate())
                    .on_hover_text(&self.status_message);

                if dev::enabled() {
                    ui.label(
                        egui::RichText::new("DEV")
                            .color(egui::Color32::YELLOW)
                            .strong(),
                    );
                }
            });
        });

        egui::Panel::bottom("transport").show(ui, |ui| {
            ui.horizontal(|ui| {
                let duration = status.duration_secs();
                ui.label(format!(
                    "{} / {}",
                    format_clock(status.position_secs()),
                    format_clock(duration)
                ));

                // The volume sits at the right end; seeking gets what is left.
                let seek_width = ui.available_width() - VOLUME_WIDTH;
                ui.spacing_mut().slider_width = seek_width.max(100.0);
                let mut seek = self.seek_slider;
                let response = ui.add(
                    egui::Slider::new(&mut seek, 0.0..=duration.max(0.001))
                        .show_value(false)
                        .trailing_fill(true),
                );
                if response.dragged() || response.clicked() {
                    self.seek_slider = seek;
                    let _ = self.playback.seek_secs(seek);
                }
                self.draw_volume(ui);
            });
        });

        egui::CentralPanel::default().show(ui, |ui| {
            self.draw_waveform(ui);
            ui.separator();

            ui.horizontal(|ui| {
                ui.heading("Playlist");
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(
                            "Space play/pause · ↑↓ track · ←→ 10 s · M move to last folder · Backspace remove · Right-click for more",
                        )
                        .small()
                        .weak(),
                    )
                    .truncate(),
                );
            });

            if self.playlist.tracks.is_empty() {
                ui.separator();
                ui.label("Drop a folder of MP3s here, or use Load Folder.");
                return;
            }
            self.draw_playlist(ui);
        });
    }
}

/// Load the app window icon from the bundled PNG/JPEG asset.
pub fn load_app_icon() -> egui::IconData {
    let bytes = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(bytes).expect("app icon must decode");
    let img = img.to_rgba8();
    let (width, height) = img.dimensions();
    egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    }
}

/// Which tracks may come after `current`. Empty = stop. Sequential play
/// yields exactly one; shuffle yields every eligible track (caller picks one
/// at random). `played(i)` = track `i` already had its turn this shuffle cycle.
fn next_candidates(
    current: usize,
    len: usize,
    repeat: RepeatMode,
    shuffle: bool,
    manual: bool,
    played: impl Fn(usize) -> bool,
) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }
    if repeat == RepeatMode::One && !manual {
        return vec![current];
    }
    let wrap = repeat != RepeatMode::Off;

    if shuffle {
        if len == 1 {
            return if wrap { vec![current] } else { Vec::new() };
        }
        let unplayed: Vec<usize> = (0..len).filter(|&i| i != current && !played(i)).collect();
        if !unplayed.is_empty() {
            return unplayed;
        }
        // Everyone had a turn: a fresh cycle if wrapping, else stop.
        return if wrap {
            (0..len).filter(|&i| i != current).collect()
        } else {
            Vec::new()
        };
    }

    if current + 1 < len {
        vec![current + 1]
    } else if wrap {
        vec![0]
    } else {
        Vec::new()
    }
}

/// OS media keys / Now Playing. On Windows souvlaki needs the Win32 window
/// handle and panics without one, so no handle means no media keys there.
fn init_system_media(cc: &eframe::CreationContext<'_>) -> Option<SystemMedia> {
    let hwnd = window_hwnd(cc);
    if cfg!(windows) && hwnd.is_none() {
        dev::log("no window handle; media keys disabled");
        return None;
    }
    match SystemMedia::new(cc.egui_ctx.clone(), hwnd) {
        Ok(media) => Some(media),
        Err(err) => {
            dev::log(format!("system media controls unavailable: {err}"));
            None
        }
    }
}

#[cfg(windows)]
fn window_hwnd(cc: &eframe::CreationContext<'_>) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = cc.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win) => Some(win.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}

#[cfg(not(windows))]
fn window_hwnd(_cc: &eframe::CreationContext<'_>) -> Option<*mut std::ffi::c_void> {
    None
}

/// The OS light/dark preference, if the platform reports one.
fn system_dark(ctx: &egui::Context) -> Option<bool> {
    ctx.system_theme().map(|theme| theme == egui::Theme::Dark)
}

/// Runs the actual BPM + key detection, catching any panic so a single
/// malformed/unusual track can never kill the analysis thread out from
/// under the app (mirrors the `catch_unwind` guard already used for decode
/// in `worker.rs`).
fn run_bpm_key_analysis(audio: &DecodedAudio) -> Result<AnalysisValues, String> {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let bpm_result = detect_bpm(audio);
        let key_result = detect_key(audio);
        AnalysisValues {
            bpm: bpm_result.bpm,
            beat_offset_secs: bpm_result.beat_offset_secs,
            key: key_result.key_name,
        }
    }));

    result.map_err(|_| "BPM/key analysis panicked".to_string())
}

fn format_clock(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let minutes = total / 60;
    let seconds = total % 60;
    format!("{minutes}:{seconds:02}")
}

#[cfg(test)]
impl QinipApp {
    pub(crate) fn track_count(&self) -> usize {
        self.playlist.tracks.len()
    }

    pub(crate) fn status(&self) -> &str {
        &self.status_message
    }

    pub(crate) fn all_analyzed(&self) -> bool {
        self.playlist
            .tracks
            .iter()
            .all(|t| matches!(t.analysis, AnalysisState::Done | AnalysisState::Failed(_)))
    }

    pub(crate) fn track_summary(&self) -> Vec<(String, Option<f32>, Option<String>, bool)> {
        self.playlist
            .tracks
            .iter()
            .map(|t| (t.title.clone(), t.bpm, t.camelot.clone(), t.tagged_bpm && t.tagged_key))
            .collect()
    }

    pub(crate) fn request_play_index(&mut self, index: usize) {
        self.request_play(index);
    }

    /// Make this row count as playing (the test engine has no output).
    pub(crate) fn pretend_playing(&mut self, index: usize) {
        self.playing_track = Some(index);
        self.playback.pretend_playing();
    }

    /// Give a row a waveform, which brings up the EQ and the transport.
    pub(crate) fn pretend_decoded(&mut self, index: usize) {
        let path = self.playlist.tracks[index].path.clone();
        let peaks = crate::eq::band_waveform_peaks(&vec![0.5; 4096], 44_100, 64);
        self.waveform_cache.insert(path, peaks);
        self.selection.select_only(index);
    }

    /// The title of the track that plays or is about to.
    pub(crate) fn in_play(&self) -> Option<&str> {
        self.row_in_play().map(|i| self.playlist.tracks[i].title.as_str())
    }

    pub(crate) fn focused_title(&self) -> Option<&str> {
        self.selected().map(|i| self.playlist.tracks[i].title.as_str())
    }

    pub(crate) fn titles(&self) -> Vec<&str> {
        self.playlist.tracks.iter().map(|t| t.title.as_str()).collect()
    }

    pub(crate) fn select_rows(&mut self, rows: &[usize]) {
        self.selection.clear();
        for &row in rows {
            self.selection.toggle(row);
        }
    }

    pub(crate) fn crates_mut(&mut self) -> &mut Crates {
        &mut self.crates
    }

    pub(crate) fn set_theme_for_test(&mut self, theme: ThemeChoice) {
        self.theme = theme;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE_PLAYED: fn(usize) -> bool = |_| false;

    #[test]
    fn sequential_stops_at_end_unless_repeat_all() {
        assert_eq!(next_candidates(1, 3, RepeatMode::Off, false, false, NONE_PLAYED), vec![2]);
        assert!(next_candidates(2, 3, RepeatMode::Off, false, false, NONE_PLAYED).is_empty());
        assert_eq!(next_candidates(2, 3, RepeatMode::All, false, false, NONE_PLAYED), vec![0]);
    }

    #[test]
    fn repeat_one_replays_on_autoplay_but_next_moves_on() {
        assert_eq!(next_candidates(1, 3, RepeatMode::One, false, false, NONE_PLAYED), vec![1]);
        assert_eq!(next_candidates(1, 3, RepeatMode::One, false, true, NONE_PLAYED), vec![2]);
        // Manual Next on the last track with Repeat one wraps like Repeat all.
        assert_eq!(next_candidates(2, 3, RepeatMode::One, false, true, NONE_PLAYED), vec![0]);
    }

    #[test]
    fn shuffle_skips_current_and_already_played() {
        let played = |i: usize| i == 0 || i == 3;
        assert_eq!(next_candidates(1, 5, RepeatMode::Off, true, false, played), vec![2, 4]);
    }

    #[test]
    fn shuffle_cycle_ends_or_restarts() {
        let all_played = |_: usize| true;
        assert!(next_candidates(1, 4, RepeatMode::Off, true, false, all_played).is_empty());
        assert_eq!(next_candidates(1, 4, RepeatMode::All, true, false, all_played), vec![0, 2, 3]);
    }
}
