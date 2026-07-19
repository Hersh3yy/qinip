use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use eframe::egui;

use crate::bpm::detect_bpm;
use crate::decode::DecodedAudio;
use crate::dev;
use crate::eq::{band_waveform_peaks, BandWaveform, EqGains};
use crate::key::detect_key;
use crate::playback::{DeckId, PlaybackEngine};
use crate::playlist::{AnalysisState, Playlist};
use crate::ui::format_clock;
use crate::worker::{AnalysisWorker, WorkerJob, WorkerUpdate};

// ---------------------------------------------------------------------------
// Internal types
// ---------------------------------------------------------------------------

struct AnalysisResult {
    path: PathBuf,
    bpm: f32,
    key: String,
}

/// Per-deck UI state. Decks are identified by path (not playlist index).
pub(crate) struct DeckUi {
    pub(crate) loaded_path: Option<PathBuf>,
    pub(crate) eq: EqGains,
    /// Tempo multiplier. 1.0 = original speed.
    pub(crate) tempo: f32,
    pub(crate) seek_slider: f64,
    /// True once the currently loaded track has been listened to ≥20s.
    pub(crate) was_played: bool,
    pub(crate) last_listen_at: Option<f64>,
}

impl Default for DeckUi {
    fn default() -> Self {
        Self {
            loaded_path: None,
            eq: EqGains::default(),
            tempo: 1.0,
            seek_slider: 0.0,
            was_played: false,
            last_listen_at: None,
        }
    }
}

// ---------------------------------------------------------------------------
// App
// ---------------------------------------------------------------------------

pub struct DjApp {
    pub(crate) playlist: Playlist,
    pub(crate) playback: PlaybackEngine,
    worker: AnalysisWorker,
    updates_rx: Receiver<WorkerUpdate>,
    analysis_tx: Sender<AnalysisResult>,
    analysis_rx: Receiver<AnalysisResult>,
    audio_cache: HashMap<PathBuf, Arc<DecodedAudio>>,
    pub(crate) waveform_cache: HashMap<PathBuf, BandWaveform>,

    /// Per-deck state (indexed by `DeckId as usize`). Engine always has 2; UI may show 1.
    pub(crate) decks: [DeckUi; 2],
    /// How many decks are visible/usable in the UI (1 or 2).
    pub(crate) deck_count: usize,
    /// The deck whose controls / waveform are shown in the main view.
    pub(crate) selected_deck: DeckId,
    /// Map from in-flight decode path → (deck, start playing when ready).
    pending_deck: HashMap<PathBuf, (DeckId, bool)>,

    /// Highlighted playlist row (does NOT affect the waveform display).
    pub(crate) selected: Option<usize>,

    /// Drag-to-reorder state: source row index + accumulated Y delta.
    pub(crate) drag_source: Option<usize>,
    pub(crate) drag_acc_y: f32,

    /// True while the transport seek slider is being dragged.
    scrubbing: bool,
    /// Last time we committed a seek during scrub (seconds, `ctx` time).
    scrub_last_seek_at: f64,

    volume: f32,
    status_message: String,
    autoplay: bool,
    /// When true, tempo changes speed without shifting pitch (WSOLA).
    pub(crate) keep_pitch: bool,
}

impl DjApp {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        if dev::enabled() {
            eprintln!("[dev] DJ_PLAYER_DEV enabled — logging to stderr");
            eprintln!("[dev] tip: use `cargo run --release` for ~18x faster analysis");
        }

        let playback = PlaybackEngine::new().expect("failed to start audio output");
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
            decks: [DeckUi::default(), DeckUi::default()],
            deck_count: 1,
            selected_deck: DeckId::A,
            pending_deck: HashMap::new(),
            selected: None,
            drag_source: None,
            drag_acc_y: 0.0,
            scrubbing: false,
            scrub_last_seek_at: 0.0,
            volume: 0.85,
            status_message: "Load a folder or drop MP3s to begin.".to_string(),
            autoplay: true,
            keep_pitch: true,
        }
    }

    // -----------------------------------------------------------------------
    // Background worker polling
    // -----------------------------------------------------------------------

    fn poll_worker(&mut self) {
        while let Ok(update) = self.updates_rx.try_recv() {
            match update {
                WorkerUpdate::TrackReady {
                    path,
                    audio,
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

                    let peak_start = std::time::Instant::now();
                    let mono = audio.downmix_to_mono();
                    let peaks = band_waveform_peaks(&mono, audio.sample_rate, 800);
                    self.waveform_cache.insert(path.clone(), peaks);
                    dev::log_timing("band waveform peaks", peak_start);

                    if let Some(track) = self.playlist.tracks.get_mut(track_index) {
                        track.analysis = AnalysisState::Analyzing;
                        track.duration_secs = Some(audio.duration_secs());
                    }

                    let audio = Arc::new(audio);
                    self.audio_cache.insert(path.clone(), Arc::clone(&audio));
                    self.spawn_analysis(path.clone(), audio);

                    if let Some((deck_id, start_playing)) = self.pending_deck.remove(&path) {
                        self.finalize_load_on_deck(
                            deck_id,
                            track_index,
                            &path.clone(),
                            start_playing,
                        );
                    }
                }
                WorkerUpdate::Failed { path, message } => {
                    self.pending_deck.remove(&path);
                    // Clear deck loaded_path if it was waiting
                    for deck in &mut self.decks {
                        if deck.loaded_path.as_ref() == Some(&path) {
                            deck.loaded_path = None;
                        }
                    }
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
            if let Some(track_index) = self.playlist.index_of(&result.path)
                && let Some(track) = self.playlist.tracks.get_mut(track_index)
            {
                track.set_analysis_result(result.bpm, result.key.clone());
                dev::log(format!(
                    "analysis done {} — {:.1} BPM, {} ({})",
                    result.path.display(),
                    result.bpm,
                    result.key,
                    track.camelot.as_deref().unwrap_or("?")
                ));
            }
        }
    }

    fn spawn_analysis(&self, path: PathBuf, audio: Arc<DecodedAudio>) {
        let tx = self.analysis_tx.clone();
        thread::spawn(move || {
            let start = std::time::Instant::now();
            let bpm_result = detect_bpm(&audio);
            let key_result = detect_key(&audio);
            dev::log_timing(&format!("bpm+key {}", path.display()), start);
            let _ = tx.send(AnalysisResult {
                path,
                bpm: bpm_result.bpm,
                key: key_result.key_name,
            });
        });
    }

    // -----------------------------------------------------------------------
    // Folder / file loading
    // -----------------------------------------------------------------------

    fn load_folder(&mut self, folder: PathBuf) {
        let added = self.playlist.append_folder(&folder);
        self.status_message = format!(
            "Added {added} tracks from {} — analyzing…",
            folder.display()
        );
        dev::log(format!("folder appended ({added}): {}", folder.display()));
        self.analyze_pending();
    }

    fn load_paths(&mut self, paths: Vec<PathBuf>) {
        let added = self.playlist.append_paths(paths);
        self.status_message = format!("Added {added} tracks — analyzing…");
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

        for (_, job) in jobs {
            self.worker.enqueue(job);
        }

        self.status_message = "Analyzing tracks in background…".to_string();
        dev::log("queued analyze-pending");
    }

    // -----------------------------------------------------------------------
    // Deck operations
    // -----------------------------------------------------------------------

    /// With one deck, loads auto-start. With two decks, load only — press Play on the deck.
    fn should_auto_start_on_load(&self) -> bool {
        self.deck_count <= 1
    }

    pub(crate) fn remove_deck_b(&mut self) {
        if self.deck_count < 2 {
            return;
        }
        let _ = self.playback.pause(DeckId::B);
        self.decks[1] = DeckUi::default();
        self.deck_count = 1;
        if self.selected_deck == DeckId::B {
            self.selected_deck = DeckId::A;
        }
        // Drop any in-flight load aimed at B.
        self.pending_deck
            .retain(|_, (deck, _)| *deck != DeckId::B);
        self.status_message = "Deck B removed.".to_string();
        dev::log("deck_count → 1");
    }

    /// Analyzed BPM for the track loaded on a deck (ignores tempo fader).
    pub(crate) fn deck_source_bpm(&self, deck_id: DeckId) -> Option<f32> {
        let path = self.decks[deck_id as usize].loaded_path.as_ref()?;
        let index = self.playlist.index_of(path)?;
        self.playlist.tracks.get(index)?.bpm
    }

    /// Effective BPM = source BPM × tempo multiplier.
    pub(crate) fn deck_effective_bpm(&self, deck_id: DeckId) -> Option<f32> {
        let bpm = self.deck_source_bpm(deck_id)?;
        Some(bpm * self.decks[deck_id as usize].tempo)
    }

    pub(crate) fn reset_tempo(&mut self, deck_id: DeckId) {
        let deck_idx = deck_id as usize;
        self.decks[deck_idx].tempo = 1.0;
        let _ = self.playback.set_tempo(deck_id, 1.0);
        self.selected_deck = deck_id;
        self.status_message = format!("Deck {}: tempo reset to 1.0×", ["A", "B"][deck_idx]);
    }

    /// Set this deck's tempo so its effective BPM matches the other deck
    /// (or half/double if that lands closer to 1.0× within the fader range).
    pub(crate) fn sync_tempo_to_other(&mut self, deck_id: DeckId) {
        if self.deck_count < 2 {
            self.status_message = "Sync needs both decks.".to_string();
            return;
        }
        let other = if deck_id == DeckId::A {
            DeckId::B
        } else {
            DeckId::A
        };
        let Some(my_bpm) = self.deck_source_bpm(deck_id) else {
            self.status_message = "Sync: this deck needs an analyzed BPM.".to_string();
            return;
        };
        let Some(other_eff) = self.deck_effective_bpm(other) else {
            self.status_message = "Sync: other deck needs a loaded track with BPM.".to_string();
            return;
        };
        if my_bpm <= 0.0 || other_eff <= 0.0 {
            return;
        }

        let Some(tempo) = tempo_to_match_bpm(my_bpm, other_eff) else {
            self.status_message = format!(
                "Sync: can't match {other_eff:.1} BPM within ×0.5–×1.5 from {my_bpm:.1}"
            );
            return;
        };

        let deck_idx = deck_id as usize;
        self.decks[deck_idx].tempo = tempo;
        let _ = self.playback.set_tempo(deck_id, tempo);
        self.selected_deck = deck_id;
        let eff = my_bpm * tempo;
        self.status_message = format!(
            "Deck {}: synced → {eff:.1} BPM (×{tempo:.3})",
            ["A", "B"][deck_idx]
        );
        dev::log(format!(
            "deck {deck_idx}: sync tempo={tempo:.3} → {eff:.1} BPM (other {other_eff:.1})"
        ));
    }

    /// Load a playlist track onto a specific deck.
    pub(crate) fn load_onto_deck(&mut self, deck_id: DeckId, playlist_index: usize) {
        let start_playing = self.should_auto_start_on_load();
        self.load_onto_deck_inner(deck_id, playlist_index, start_playing);
    }

    /// Load and always start playback (autoplay-next chain).
    fn load_onto_deck_and_play(&mut self, deck_id: DeckId, playlist_index: usize) {
        self.load_onto_deck_inner(deck_id, playlist_index, true);
    }

    fn load_onto_deck_inner(
        &mut self,
        deck_id: DeckId,
        playlist_index: usize,
        start_playing: bool,
    ) {
        let deck_idx = deck_id as usize;
        if deck_idx >= self.deck_count {
            return;
        }
        let Some(track) = self.playlist.tracks.get(playlist_index) else {
            return;
        };
        let path = track.path.clone();
        self.selected = Some(playlist_index);
        self.selected_deck = deck_id;

        if let Some(audio) = self.audio_cache.get(&path).map(|a| (**a).clone()) {
            self.apply_loaded_track(deck_id, playlist_index, path, audio, start_playing);
        } else {
            if let Some(t) = self.playlist.tracks.get_mut(playlist_index) {
                t.analysis = AnalysisState::Loading;
            }
            self.pending_deck
                .insert(path.clone(), (deck_id, start_playing));
            self.worker.enqueue(WorkerJob::LoadTrack {
                path: path.clone(),
                autoplay: true,
            });
            self.decks[deck_idx].loaded_path = Some(path);
            self.status_message = format!("Loading for deck {}…", ["A", "B"][deck_idx]);
            dev::log(format!("deck {deck_idx}: decoding #{playlist_index}"));
        }
    }

    /// Called from `poll_worker` once a decode completes for a pending deck load.
    fn finalize_load_on_deck(
        &mut self,
        deck_id: DeckId,
        playlist_index: usize,
        path: &PathBuf,
        start_playing: bool,
    ) {
        let Some(audio) = self.audio_cache.get(path).map(|a| (**a).clone()) else {
            return;
        };
        self.apply_loaded_track(
            deck_id,
            playlist_index,
            path.clone(),
            audio,
            start_playing,
        );
    }

    fn apply_loaded_track(
        &mut self,
        deck_id: DeckId,
        playlist_index: usize,
        path: PathBuf,
        audio: DecodedAudio,
        start_playing: bool,
    ) {
        let deck_idx = deck_id as usize;
        let eq = self.decks[deck_idx].eq;
        let tempo = self.decks[deck_idx].tempo;
        let _ = self.playback.load(deck_id, audio);
        let _ = self.playback.seek_secs(deck_id, 0.0);
        let _ = self.playback.set_eq(deck_id, eq);
        let _ = self.playback.set_tempo(deck_id, tempo);
        let _ = self.playback.set_keep_pitch(self.keep_pitch);
        if start_playing {
            let _ = self.playback.play(deck_id);
        } else {
            let _ = self.playback.pause(deck_id);
        }
        self.decks[deck_idx].loaded_path = Some(path);
        self.decks[deck_idx].seek_slider = 0.0;
        self.decks[deck_idx].last_listen_at = None;
        self.decks[deck_idx].was_played = self
            .playlist
            .tracks
            .get(playlist_index)
            .is_some_and(|t| t.qualifies_as_played());
        let label = self
            .playlist
            .tracks
            .get(playlist_index)
            .map(|t| t.display_label())
            .unwrap_or_default();
        let verb = if start_playing { "playing" } else { "loaded" };
        self.status_message = format!("Deck {}: {label} ({verb})", ["A", "B"][deck_idx]);
        dev::log(format!(
            "deck {deck_idx}: {verb} #{playlist_index}"
        ));
    }

    pub(crate) fn toggle_deck_playback(&mut self, deck_id: DeckId) {
        let deck_idx = deck_id as usize;
        let status = self.playback.status(deck_id);
        if status.is_playing() {
            let _ = self.playback.pause(deck_id);
            self.decks[deck_idx].last_listen_at = None;
        } else if self.decks[deck_idx].loaded_path.is_some() {
            let _ = self.playback.play(deck_id);
        } else if let Some(pl_idx) = self.selected {
            // Play button implies intent to hear it, even with two decks.
            self.load_onto_deck_and_play(deck_id, pl_idx);
        }
    }

    fn play_next_on_deck(&mut self, deck_id: DeckId) {
        let deck_idx = deck_id as usize;
        let Some(path) = self.decks[deck_idx].loaded_path.clone() else {
            return;
        };
        let Some(current_idx) = self.playlist.index_of(&path) else {
            return;
        };
        let next = current_idx + 1;
        if next < self.playlist.tracks.len() {
            dev::log(format!("autoplay next: deck {deck_idx} → #{next}"));
            self.load_onto_deck_and_play(deck_id, next);
        } else {
            self.status_message = format!("Deck {}: playlist finished", ["A", "B"][deck_idx]);
            dev::log(format!("deck {deck_idx}: playlist finished"));
        }
    }

    // -----------------------------------------------------------------------
    // Playlist management
    // -----------------------------------------------------------------------

    pub(crate) fn select_track(&mut self, index: usize) {
        self.selected = Some(index);
        if let Some(track) = self.playlist.tracks.get(index) {
            self.status_message = format!("Selected: {}", track.display_label());
            dev::log(format!("selected track #{index}"));
        }
    }

    fn remove_selected(&mut self) {
        let Some(index) = self.selected else {
            return;
        };
        let Some(removed) = self.playlist.remove_at(index) else {
            return;
        };

        self.audio_cache.remove(&removed.path);
        self.waveform_cache.remove(&removed.path);
        self.pending_deck.remove(&removed.path);

        for deck_idx in 0..self.deck_count {
            let deck_id = if deck_idx == 0 { DeckId::A } else { DeckId::B };
            if self.decks[deck_idx].loaded_path.as_ref() == Some(&removed.path) {
                let _ = self.playback.pause(deck_id);
                self.decks[deck_idx].loaded_path = None;
                self.decks[deck_idx].was_played = false;
                self.decks[deck_idx].last_listen_at = None;
            }
        }

        if self.playlist.tracks.is_empty() {
            self.selected = None;
        } else {
            self.selected = Some(index.min(self.playlist.tracks.len() - 1));
        }

        self.status_message = format!("Removed {} from playlist", removed.display_label());
        dev::log(format!("removed: {}", removed.path.display()));
    }

    // -----------------------------------------------------------------------
    // Time tracking
    // -----------------------------------------------------------------------

    fn accumulate_listen_time(&mut self, now: f64) {
        for deck_idx in 0..self.deck_count {
            let deck_id = if deck_idx == 0 { DeckId::A } else { DeckId::B };
            let is_playing = self.playback.status(deck_id).is_playing();

            if !is_playing {
                self.decks[deck_idx].last_listen_at = None;
                continue;
            }

            let Some(path) = self.decks[deck_idx].loaded_path.clone() else {
                continue;
            };
            let Some(track_idx) = self.playlist.index_of(&path) else {
                continue;
            };

            if let Some(last) = self.decks[deck_idx].last_listen_at {
                let dt = now - last;
                if dt > 0.0 && dt < 1.0 {
                    if let Some(track) = self.playlist.tracks.get_mut(track_idx) {
                        track.mark_listened(dt);
                        if track.qualifies_as_played() {
                            self.decks[deck_idx].was_played = true;
                        }
                    }
                }
            }
            self.decks[deck_idx].last_listen_at = Some(now);
        }
    }

    fn maybe_autoplay_next(&mut self) {
        for deck_idx in 0..self.deck_count {
            let deck_id = if deck_idx == 0 { DeckId::A } else { DeckId::B };
            let status = self.playback.status(deck_id);
            let playing = status.is_playing();
            let duration = status.duration_secs();
            let position = status.position_secs();
            let near_end = duration > 0.5 && position >= duration - 0.08;
            let was_played = self.decks[deck_idx].was_played;

            if was_played && !playing && near_end && self.autoplay {
                self.decks[deck_idx].was_played = false;
                self.decks[deck_idx].last_listen_at = None;
                self.play_next_on_deck(deck_id);
            }
        }
    }

    // -----------------------------------------------------------------------
    // Input
    // -----------------------------------------------------------------------

    fn handle_keyboard(&mut self, ctx: &egui::Context) {
        let enter = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        let remove = ctx.input(|i| {
            i.key_pressed(egui::Key::Backspace) || i.key_pressed(egui::Key::Delete)
        });

        if enter {
            if let Some(index) = self.selected {
                let deck = self.selected_deck;
                self.load_onto_deck(deck, index);
            }
        }
        if remove {
            self.remove_selected();
        }
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        let mut folders = Vec::new();
        let mut files = Vec::new();

        ctx.input(|input| {
            for dropped in &input.raw.dropped_files {
                if let Some(path) = &dropped.path {
                    if path.is_dir() {
                        folders.push(path.clone());
                    } else {
                        files.push(path.clone());
                    }
                }
            }
        });

        if let Some(folder) = folders.into_iter().next() {
            self.load_folder(folder);
        } else if !files.is_empty() {
            self.load_paths(files);
        }
    }
}

// ---------------------------------------------------------------------------
// eframe::App
// ---------------------------------------------------------------------------

impl eframe::App for DjApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.playback.poll();
        self.poll_worker();
        self.handle_drops(ctx);
        self.handle_keyboard(ctx);

        let now = ctx.input(|i| i.time);
        self.accumulate_listen_time(now);
        self.maybe_autoplay_next();

        // Sync seek sliders from playback positions (not while scrubbing).
        let mut any_playing = false;
        for deck_idx in 0..self.deck_count {
            let deck_id = if deck_idx == 0 { DeckId::A } else { DeckId::B };
            let status = self.playback.status(deck_id);
            if status.is_playing() {
                if !self.scrubbing {
                    self.decks[deck_idx].seek_slider = status.position_secs();
                }
                any_playing = true;
            }
        }

        if any_playing {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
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
        // Top bar
        egui::Panel::top("top_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Load Folder").clicked()
                    && let Some(folder) = rfd::FileDialog::new().pick_folder()
                {
                    self.load_folder(folder);
                }

                if ui.button("▶ Play/Pause").clicked() {
                    let deck = self.selected_deck;
                    self.toggle_deck_playback(deck);
                }

                ui.checkbox(&mut self.autoplay, "Autoplay");
                ui.label(&self.status_message);

                if dev::enabled() {
                    ui.label(
                        egui::RichText::new("DEV")
                            .color(egui::Color32::YELLOW)
                            .strong(),
                    );
                }
            });
        });

        // Bottom bar — transport for the selected deck
        egui::Panel::bottom("transport").show(ui, |ui| {
            ui.horizontal(|ui| {
                let sel = self.selected_deck;
                let sel_idx = sel as usize;
                let status = self.playback.status(sel);
                let duration = status.duration_secs();
                let position = status.position_secs();

                ui.label(format!(
                    "{} / {}",
                    format_clock(position),
                    format_clock(duration)
                ));

                let mut seek = self.decks[sel_idx].seek_slider;
                let max_seek = (duration - 0.05).max(0.0);
                let resp = ui.add(
                    egui::Slider::new(&mut seek, 0.0..=max_seek.max(0.001))
                        .show_value(false)
                        .trailing_fill(true),
                );
                if resp.dragged() {
                    self.scrubbing = true;
                    self.decks[sel_idx].seek_slider = seek;
                    // Throttle engine seeks — rapid resets of WSOLA/EQ sound like a pause.
                    let now = ui.input(|i| i.time);
                    if now - self.scrub_last_seek_at >= 0.05 {
                        let _ = self.playback.seek_secs(sel, seek);
                        self.scrub_last_seek_at = now;
                    }
                } else if resp.drag_stopped() {
                    self.scrubbing = false;
                    self.decks[sel_idx].seek_slider = seek;
                    let _ = self.playback.seek_secs(sel, seek);
                } else if resp.clicked() {
                    self.decks[sel_idx].seek_slider = seek;
                    let _ = self.playback.seek_secs(sel, seek);
                }

                ui.separator();
                ui.label("Vol");
                if ui
                    .add(egui::Slider::new(&mut self.volume, 0.0..=1.0).show_value(false))
                    .changed()
                {
                    let _ = self.playback.set_volume(self.volume);
                }
            });
        });

        // Central panel — decks + playlist
        egui::CentralPanel::default().show(ui, |ui| {
            self.draw_deck_panel(ui, DeckId::A);

            if self.deck_count >= 2 {
                ui.add_space(4.0);
                self.draw_deck_panel(ui, DeckId::B);
                ui.add_space(2.0);
                if ui
                    .button("− Remove Deck B")
                    .on_hover_text("Hide Deck B and stop its playback")
                    .clicked()
                {
                    self.remove_deck_b();
                }
            } else {
                ui.add_space(4.0);
                if ui
                    .button("＋ Add Deck B")
                    .on_hover_text("Enable a second deck for cueing / mixing")
                    .clicked()
                {
                    self.deck_count = 2;
                    self.status_message =
                        "Deck B added — double-click loads without auto-play.".to_string();
                    dev::log("deck_count → 2");
                }
            }

            ui.separator();
            self.draw_playlist(ui);
        });
    }
}

/// Tempo multiplier so `my_bpm * tempo` matches `other_effective` (or ×½ / ×2).
fn tempo_to_match_bpm(my_bpm: f32, other_effective: f32) -> Option<f32> {
    const MIN: f32 = 0.5;
    const MAX: f32 = 1.5;
    let candidates = [
        other_effective / my_bpm,
        (other_effective * 0.5) / my_bpm,
        (other_effective * 2.0) / my_bpm,
    ];
    candidates
        .into_iter()
        .filter(|r| (MIN..=MAX).contains(r))
        .min_by(|a, b| {
            (a - 1.0)
                .abs()
                .partial_cmp(&(b - 1.0).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
}
