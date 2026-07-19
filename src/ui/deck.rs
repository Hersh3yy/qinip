use eframe::egui;

use crate::app::DjApp;
use crate::dev;
use crate::eq::{BAND_COLORS, BAND_LABELS, EqGains};
use crate::knob::{eq_knob, tempo_fader};
use crate::playback::DeckId;

impl DjApp {
    pub(crate) fn deck_label_for_path(&self, path: &std::path::PathBuf) -> Option<&'static str> {
        for (i, deck) in self.decks.iter().enumerate() {
            if deck.loaded_path.as_ref() == Some(path) {
                return Some(["A", "B"][i]);
            }
        }
        None
    }

    pub(crate) fn draw_deck_panel(&mut self, ui: &mut egui::Ui, deck_id: DeckId) {
        let is_selected = self.selected_deck == deck_id;
        let deck_idx = deck_id as usize;
        let label = ["DECK A", "DECK B"][deck_idx];

        // Change the group's border colour to indicate selection.
        let orig_stroke = ui.visuals().widgets.noninteractive.bg_stroke;
        if is_selected {
            ui.visuals_mut().widgets.noninteractive.bg_stroke =
                egui::Stroke::new(2.0, egui::Color32::from_rgb(220, 180, 40));
        } else {
            ui.visuals_mut().widgets.noninteractive.bg_stroke =
                egui::Stroke::new(1.0, egui::Color32::from_gray(60));
        }

        ui.group(|ui| {
            // Header: deck label (click to select) + track name + play button
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(
                        is_selected,
                        egui::RichText::new(label).strong().size(13.0),
                    )
                    .clicked()
                {
                    self.selected_deck = deck_id;
                }
                ui.separator();

                let track_name = self.decks[deck_idx]
                    .loaded_path
                    .as_ref()
                    .and_then(|p| self.playlist.index_of(p))
                    .and_then(|i| self.playlist.tracks.get(i))
                    .map(|t| t.display_label())
                    .unwrap_or_else(|| "— empty  (double-click a track) —".to_string());

                ui.add(egui::Label::new(&track_name).truncate());

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let st = self.playback.status(deck_id);
                    let play_icon = if st.is_playing() { "⏸" } else { "▶" };
                    if ui.button(play_icon).clicked() {
                        self.toggle_deck_playback(deck_id);
                    }
                    ui.label(
                        egui::RichText::new(format!(
                            "{} / {}",
                            format_clock(st.position_secs()),
                            format_clock(st.duration_secs())
                        ))
                        .small()
                        .weak(),
                    );
                });
            });

            // Body: responsive — side-by-side when ≥900 px, stacked otherwise.
            let avail_w = ui.available_width();
            if avail_w >= 900.0 {
                ui.horizontal(|ui| {
                    let wave_w = avail_w * 0.62;
                    ui.allocate_ui(egui::vec2(wave_w, 120.0), |ui| {
                        self.draw_waveform_for_deck(ui, deck_id);
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        self.draw_deck_controls(ui, deck_id);
                    });
                });
            } else {
                self.draw_deck_controls(ui, deck_id);
                ui.add_space(4.0);
                self.draw_waveform_for_deck(ui, deck_id);
            }
        });

        // Restore stroke so the playlist doesn't inherit the selection colour.
        ui.visuals_mut().widgets.noninteractive.bg_stroke = orig_stroke;
    }

    pub(crate) fn draw_waveform_for_deck(&mut self, ui: &mut egui::Ui, deck_id: DeckId) {
        let deck_idx = deck_id as usize;

        let Some(path) = self.decks[deck_idx].loaded_path.clone() else {
            ui.centered_and_justified(|ui| {
                ui.label(
                    egui::RichText::new("Double-click a playlist track to load").weak(),
                );
            });
            return;
        };

        let bands = self.waveform_cache.get(&path).cloned();
        let Some(bands) = bands else {
            ui.label(egui::RichText::new("Decoding…").weak().italics());
            return;
        };

        let eq = self.decks[deck_idx].eq;
        let status = self.playback.status(deck_id);
        let duration = status.duration_secs();
        let seek_pos = self.decks[deck_idx].seek_slider;

        let desired = egui::vec2(ui.available_width(), 110.0);
        let (rect, response) = ui.allocate_exact_size(desired, egui::Sense::CLICK);
        let painter = ui.painter_at(rect);

        painter.rect_filled(rect, 4.0, egui::Color32::from_gray(22));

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

        let layers = [
            (&bands.low, eq.low, BAND_COLORS[0]),
            (&bands.low_mid, eq.low_mid, BAND_COLORS[1]),
            (&bands.hi_mid, eq.hi_mid, BAND_COLORS[2]),
            (&bands.hi, eq.hi, BAND_COLORS[3]),
        ];

        for (peaks, gain, (r, g, b)) in &layers {
            if *gain <= 0.001 || peaks.is_empty() {
                continue;
            }
            let alpha = ((*gain / 2.0) * 220.0).clamp(20.0, 220.0) as u8;
            let color = egui::Color32::from_rgba_unmultiplied(*r, *g, *b, alpha);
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

        // Playhead
        if duration > 0.0 {
            let frac = (seek_pos / duration).clamp(0.0, 1.0) as f32;
            let x = rect.left() + frac * width;
            painter.line_segment(
                [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                egui::Stroke::new(2.0, egui::Color32::WHITE),
            );
        }

        // Click to seek — also selects this deck.
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let frac = ((pos.x - rect.left()) / width).clamp(0.0, 1.0) as f64;
            let secs = (frac * duration).min((duration - 0.05).max(0.0));
            self.decks[deck_idx].seek_slider = secs;
            let _ = self.playback.seek_secs(deck_id, secs);
            self.selected_deck = deck_id;
            dev::log(format!("deck {deck_idx}: waveform seek → {secs:.1}s"));
        }
    }

    pub(crate) fn draw_deck_controls(&mut self, ui: &mut egui::Ui, deck_id: DeckId) {
        let deck_idx = deck_id as usize;

        // Snapshot BPM hint before borrowing decks mutably below.
        let bpm_hint: Option<f32> = self.decks[deck_idx]
            .loaded_path
            .as_ref()
            .and_then(|p| self.playlist.index_of(p))
            .and_then(|i| self.playlist.tracks.get(i))
            .and_then(|t| t.bpm);

        // Work with local copies so closures don't need &mut self inside them.
        let mut eq = self.decks[deck_idx].eq;
        let mut tempo = self.decks[deck_idx].tempo;
        let mut keep_pitch = self.keep_pitch;
        let mut eq_changed = false;
        let mut tempo_changed = false;
        let mut pitch_mode_changed = false;
        let mut become_selected = false;

        // EQ knobs row
        ui.horizontal(|ui| {
            ui.label("EQ");
            ui.add_space(4.0);

            let gains = [
                (&mut eq.low, BAND_LABELS[0], BAND_COLORS[0]),
                (&mut eq.low_mid, BAND_LABELS[1], BAND_COLORS[1]),
                (&mut eq.hi_mid, BAND_LABELS[2], BAND_COLORS[2]),
                (&mut eq.hi, BAND_LABELS[3], BAND_COLORS[3]),
            ];

            for (gain, label, (r, g, b)) in gains {
                let color = egui::Color32::from_rgb(r, g, b);
                ui.allocate_ui(egui::vec2(62.0, 82.0), |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(egui::RichText::new(label).color(color).small());
                        if eq_knob(ui, gain, color).changed() {
                            eq_changed = true;
                            become_selected = true;
                        }
                        ui.label(
                            egui::RichText::new(format!("{:.0}%", *gain * 100.0)).small(),
                        );
                    });
                });
            }

            if ui.button("Reset EQ").clicked() {
                eq = EqGains::default();
                eq_changed = true;
                become_selected = true;
            }
        });

        // Tempo fader row
        let mut reset_tempo = false;
        let mut sync_tempo = false;
        ui.horizontal(|ui| {
            ui.label("Tempo");
            ui.add_space(4.0);
            if tempo_fader(ui, &mut tempo, bpm_hint).changed() {
                tempo_changed = true;
                become_selected = true;
            }
            if let Some(b) = bpm_hint {
                ui.label(
                    egui::RichText::new(format!("{:.1} BPM", b * tempo))
                        .small()
                        .weak(),
                );
            }
            if ui
                .button("Reset")
                .on_hover_text("Reset tempo to 1.0×")
                .clicked()
            {
                reset_tempo = true;
                become_selected = true;
            }
            if self.deck_count >= 2 {
                let other = if deck_id == DeckId::A {
                    DeckId::B
                } else {
                    DeckId::A
                };
                let other_label = ["A", "B"][other as usize];
                let can_sync = self.deck_source_bpm(deck_id).is_some()
                    && self.deck_effective_bpm(other).is_some();
                let sync_btn = ui
                    .add_enabled(can_sync, egui::Button::new(format!("Sync → {other_label}")))
                    .on_hover_text(format!(
                        "Match this deck's BPM to Deck {other_label} \
                         (uses ×½/×2 if that fits the fader better)"
                    ));
                if sync_btn.clicked() {
                    sync_tempo = true;
                    become_selected = true;
                }
            }
            if ui
                .checkbox(&mut keep_pitch, "Keep pitch")
                .on_hover_text(
                    "On: change speed without chipmunk pitch shift (WSOLA).\n\
                     Off: classic resampling — pitch tracks tempo.",
                )
                .changed()
            {
                pitch_mode_changed = true;
                become_selected = true;
            }
        });

        // Write back and push to engine.
        self.decks[deck_idx].eq = eq;
        self.decks[deck_idx].tempo = tempo;
        self.keep_pitch = keep_pitch;
        if eq_changed {
            let _ = self.playback.set_eq(deck_id, self.decks[deck_idx].eq);
        }
        if tempo_changed {
            let _ = self.playback.set_tempo(deck_id, self.decks[deck_idx].tempo);
        }
        if pitch_mode_changed {
            let _ = self.playback.set_keep_pitch(keep_pitch);
        }
        if reset_tempo {
            self.reset_tempo(deck_id);
        }
        if sync_tempo {
            self.sync_tempo_to_other(deck_id);
        }
        if become_selected {
            self.selected_deck = deck_id;
        }
    }
}

pub fn format_clock(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let minutes = total / 60;
    let seconds = total % 60;
    format!("{minutes}:{seconds:02}")
}
