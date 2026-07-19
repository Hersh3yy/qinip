use eframe::egui;

use crate::app::DjApp;
use crate::dev;
use crate::playlist::AnalysisState;

impl DjApp {
    pub(crate) fn draw_title_cell(
        &self,
        ui: &mut egui::Ui,
        index: usize,
        width: f32,
    ) -> egui::Response {
        let track = &self.playlist.tracks[index];
        let selected = self.selected == Some(index);
        let drag_active = self.drag_source == Some(index);

        // Show deck badge if either deck has this track loaded.
        let deck_badge = self.deck_label_for_path(&track.path);
        let label = match deck_badge {
            Some(badge) => format!("[{badge}] {}", track.title),
            None => track.title.clone(),
        };

        let fill = match &track.analysis {
            AnalysisState::Failed(_) => egui::Color32::from_rgb(90, 30, 30),
            AnalysisState::Done => egui::Color32::from_rgb(35, 70, 45),
            AnalysisState::Loading | AnalysisState::Analyzing => {
                egui::Color32::from_rgb(80, 70, 20)
            }
            AnalysisState::Pending => egui::Color32::from_gray(45),
        };
        let progress = track.analysis_progress();
        let animate = matches!(
            track.analysis,
            AnalysisState::Loading | AnalysisState::Analyzing
        );

        let desired = egui::vec2(width, 22.0);
        let (rect, response) = ui.allocate_exact_size(desired, egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);

        painter.rect_filled(rect, 3.0, egui::Color32::from_gray(28));
        let filled = egui::Rect::from_min_size(
            rect.min,
            egui::vec2(rect.width() * progress, rect.height()),
        );
        painter.rect_filled(filled, 3.0, fill);

        if selected {
            painter.rect_stroke(
                rect,
                3.0,
                egui::Stroke::new(1.5, egui::Color32::WHITE),
                egui::StrokeKind::Inside,
            );
        }

        if drag_active {
            painter.rect_stroke(
                rect,
                3.0,
                egui::Stroke::new(1.5, egui::Color32::from_rgb(100, 180, 255)),
                egui::StrokeKind::Inside,
            );
        }

        if animate {
            let pulse = ((ui.input(|i| i.time) as f32 * 3.0).sin() * 0.5 + 0.5) * 40.0;
            painter.rect_stroke(
                rect,
                3.0,
                egui::Stroke::new(1.0, egui::Color32::from_gray(120 + pulse as u8)),
                egui::StrokeKind::Outside,
            );
        }

        painter.text(
            rect.left_center() + egui::vec2(8.0, 0.0),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(13.0),
            egui::Color32::WHITE,
        );

        response.on_hover_text(track.filename_label())
    }

    pub(crate) fn draw_playlist(&mut self, ui: &mut egui::Ui) {
        ui.heading("Playlist");
        let load_hint = if self.deck_count <= 1 {
            "Double-click / Enter = load + play"
        } else {
            "Double-click / Enter = load onto selected deck (press ▶ to play)"
        };
        ui.label(
            egui::RichText::new(format!(
                "Click = select · {load_hint} · Drag = reorder · Backspace = remove"
            ))
            .small()
            .weak(),
        );
        ui.separator();

        if self.playlist.tracks.is_empty() {
            ui.label("Drop a folder of MP3s here, or use Load Folder.");
            return;
        }

        let mut pending_select: Option<usize> = None;
        let mut pending_play: Option<usize> = None;

        let avail = ui.available_width();
        let spacing = 12.0;
        let fixed = 36.0 // #
            + 160.0 // Artist
            + 56.0 // Duration
            + 48.0 // BPM
            + 80.0 // Key
            + 64.0 // Camelot
            + 52.0 // Played
            + spacing * 7.0;
        let title_w = (avail - fixed).max(220.0);

        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_width(avail);
                egui::Grid::new("playlist_grid")
                    .num_columns(8)
                    .spacing([spacing, 6.0])
                    .striped(true)
                    .min_col_width(36.0)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("#").strong());
                        ui.label(egui::RichText::new("Artist").strong());
                        ui.label(egui::RichText::new("Title").strong());
                        ui.label(egui::RichText::new("Duration").strong());
                        ui.label(egui::RichText::new("BPM").strong());
                        ui.label(egui::RichText::new("Key").strong());
                        ui.label(egui::RichText::new("Camelot").strong());
                        ui.label(egui::RichText::new("Played").strong());
                        ui.end_row();

                        for index in 0..self.playlist.tracks.len() {
                            let track = &self.playlist.tracks[index];
                            ui.label(track.track_number_label());
                            ui.add(egui::Label::new(&track.artist).truncate());

                            let response = self.draw_title_cell(ui, index, title_w);

                            // Playback / selection intent
                            if response.double_clicked() {
                                pending_play = Some(index);
                            } else if response.clicked() {
                                pending_select = Some(index);
                            }

                            // Drag-to-reorder
                            if response.drag_started() && self.drag_source.is_none() {
                                self.drag_source = Some(index);
                                self.drag_acc_y = 0.0;
                                pending_select = Some(index);
                            }
                            if let Some(src) = self.drag_source {
                                if src == index && response.dragged() {
                                    self.drag_acc_y += response.drag_delta().y;
                                }
                                if src == index && response.drag_stopped() {
                                    let n = self.playlist.tracks.len();
                                    if n > 1 {
                                        let rows = (self.drag_acc_y / 28.0).round() as i32;
                                        let target =
                                            (src as i32 + rows).clamp(0, n as i32 - 1) as usize;
                                        if target != src {
                                            self.playlist.reorder(src, target);
                                            if self.selected == Some(src) {
                                                self.selected = Some(target);
                                            }
                                            dev::log(format!(
                                                "playlist reorder {src} → {target}"
                                            ));
                                        }
                                    }
                                    self.drag_source = None;
                                }
                            }

                            let track = &self.playlist.tracks[index];
                            ui.label(track.duration_label());

                            let value_color = match &track.analysis {
                                AnalysisState::Failed(_) => egui::Color32::RED,
                                AnalysisState::Done => egui::Color32::LIGHT_GREEN,
                                AnalysisState::Loading | AnalysisState::Analyzing => {
                                    egui::Color32::YELLOW
                                }
                                AnalysisState::Pending => egui::Color32::GRAY,
                            };

                            ui.label(
                                egui::RichText::new(track.bpm_label()).color(value_color),
                            );
                            ui.label(
                                egui::RichText::new(track.key_label()).color(value_color),
                            );
                            ui.label(
                                egui::RichText::new(track.camelot_label())
                                    .color(value_color)
                                    .strong(),
                            );
                            ui.label(if track.played { "✓" } else { "—" });
                            ui.end_row();
                        }
                    });
            });

        if let Some(index) = pending_play {
            let deck = self.selected_deck;
            self.load_onto_deck(deck, index);
        } else if let Some(index) = pending_select {
            self.select_track(index);
        }
    }
}
