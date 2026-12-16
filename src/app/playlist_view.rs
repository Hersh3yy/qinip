//! The playlist table. Every row is painted by hand at one fixed height, and
//! only the rows on screen are drawn, so a folder of thousands stays quick.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Align2, Color32, FontId, Rect, pos2, vec2};

use super::{QinipApp, folder_name};
use crate::playlist::{AnalysisState, Playlist, SortColumn, SortDirection};
use crate::theme::medium;

const ROW_HEIGHT: f32 = 24.0;
/// Empty space at each side of a cell.
const PAD: f32 = 8.0;
const TEXT_SIZE: f32 = 13.0;
const MIN_COLUMN: f32 = 36.0;
const MIN_TITLE: f32 = 140.0;
const MIN_ARTIST: f32 = 90.0;

struct Column {
    sort: SortColumn,
    label: &'static str,
    width: f32,
    right: bool,
}

const fn column(sort: SortColumn, label: &'static str, width: f32, right: bool) -> Column {
    Column { sort, label, width, right }
}

const COLUMNS: [Column; 9] = [
    column(SortColumn::TrackNumber, "#", 44.0, true),
    column(SortColumn::Artist, "Artist", 210.0, false),
    // The title takes the width that is left.
    column(SortColumn::Title, "Title", 0.0, false),
    column(SortColumn::Year, "Year", 58.0, true),
    column(SortColumn::Duration, "Time", 62.0, true),
    column(SortColumn::Bpm, "BPM", 62.0, true),
    column(SortColumn::Key, "Key", 76.0, false),
    column(SortColumn::Camelot, "Camelot", 80.0, false),
    column(SortColumn::Played, "Played", 68.0, false),
];
const ARTIST: usize = 1;
const TITLE: usize = 2;

pub(super) type Widths = [f32; COLUMNS.len()];

pub(super) fn default_widths() -> Widths {
    COLUMNS.map(|c| c.width)
}

/// Fit the columns into `available`: the title gets the rest, and in a narrow
/// window the artist gives way before the title does.
fn fit(widths: &Widths, available: f32) -> Widths {
    let mut fitted = *widths;
    let fixed: f32 = widths
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != ARTIST && *i != TITLE)
        .map(|(_, w)| w)
        .sum();
    let rest = available - fixed;
    fitted[ARTIST] = widths[ARTIST].min((rest * 0.4).max(MIN_ARTIST));
    fitted[TITLE] = (rest - fitted[ARTIST]).max(MIN_TITLE);
    fitted
}

/// What one line of the table shows.
enum Line {
    Folder(Option<PathBuf>, usize),
    Track(usize),
}

enum Action {
    Click(usize, egui::Modifiers),
    SelectForMenu(usize),
    Play(usize),
    Sort(SortColumn),
    Remove(Vec<usize>),
    Delete(Vec<usize>),
    Move(Vec<usize>),
    MoveTo(Vec<usize>, PathBuf),
    WriteTags(Vec<usize>),
    Reanalyze(Vec<usize>),
    /// `None` = a new playlist.
    Crate(Vec<usize>, Option<String>),
    OpenFolder(usize),
}

impl QinipApp {
    pub(super) fn draw_playlist(&mut self, ui: &mut egui::Ui) {
        let mut widths = self.column_widths;
        let mut actions = Vec::new();

        egui::ScrollArea::horizontal()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let shown = fit(&widths, ui.available_width());
                ui.set_width(shown.iter().sum());
                ui.spacing_mut().item_spacing.y = 0.0;
                self.draw_header(ui, &shown, &mut widths, &mut actions);

                let lines = self.lines();
                let scroll_to = std::mem::take(&mut self.scroll_to_selected)
                    .then(|| self.selected())
                    .flatten()
                    .and_then(|row| {
                        lines.iter().position(|l| matches!(l, Line::Track(i) if *i == row))
                    });
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, ROW_HEIGHT, lines.len(), |ui, range| {
                        if let Some(line) = scroll_to {
                            let below = (line as f32 - range.start as f32) * ROW_HEIGHT;
                            let top = ui.max_rect().left_top() + vec2(0.0, below);
                            let row = Rect::from_min_size(top, vec2(1.0, ROW_HEIGHT));
                            ui.scroll_to_rect(row, None);
                        }
                        for line in &lines[range] {
                            match line {
                                Line::Folder(source, count) => {
                                    draw_folder(ui, source.as_deref(), *count);
                                }
                                Line::Track(index) => {
                                    self.draw_row(ui, *index, &shown, &mut actions);
                                }
                            }
                        }
                    });
            });

        self.column_widths = widths;
        for action in actions {
            self.run(action);
        }
    }

    /// The tracks, with a line above each folder. Those only make sense in
    /// load order (sorting mixes the folders) and with more than one folder.
    fn lines(&self) -> Vec<Line> {
        let tracks = &self.playlist.tracks;
        if self.playlist_sort.is_some() || self.playlist.distinct_source_count() < 2 {
            return (0..tracks.len()).map(Line::Track).collect();
        }
        let mut counts: HashMap<Option<&Path>, usize> = HashMap::new();
        for track in tracks {
            *counts.entry(track.source_folder.as_deref()).or_default() += 1;
        }
        let mut lines = Vec::with_capacity(tracks.len() + counts.len());
        let mut previous = None;
        for (index, track) in tracks.iter().enumerate() {
            let source = track.source_folder.as_deref();
            if previous != Some(source) {
                lines.push(Line::Folder(source.map(Path::to_path_buf), counts[&source]));
                previous = Some(source);
            }
            lines.push(Line::Track(index));
        }
        lines
    }

    /// Click a name to sort (up, down, off). Drag an edge to resize.
    fn draw_header(
        &self,
        ui: &mut egui::Ui,
        shown: &Widths,
        widths: &mut Widths,
        actions: &mut Vec<Action>,
    ) {
        let size = vec2(shown.iter().sum(), ROW_HEIGHT);
        let (strip, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let weak = self.palette.text_weak;
        ui.painter().hline(
            strip.x_range(),
            strip.bottom() - 0.5,
            egui::Stroke::new(1.0, weak.gamma_multiply(0.4)),
        );

        let mut left = strip.left();
        for (i, col) in COLUMNS.iter().enumerate() {
            let rect = Rect::from_min_size(pos2(left, strip.top()), vec2(shown[i], ROW_HEIGHT));
            left = rect.right();

            let sorted = self.playlist_sort.filter(|(by, _)| *by == col.sort);
            let text = match sorted {
                Some((_, SortDirection::Asc)) => format!("{} ▲", col.label),
                Some((_, SortDirection::Desc)) => format!("{} ▼", col.label),
                None => col.label.to_string(),
            };
            let header = ui
                .interact(rect, ui.id().with(("header", col.label)), egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            header.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &text)
            });
            if header.clicked() {
                actions.push(Action::Sort(col.sort));
            }
            let color = match sorted {
                Some(_) => self.palette.accent_text,
                None if header.hovered() => self.palette.text,
                None => weak,
            };
            cell_text(ui, rect, &text, medium(12.0), color, col.right);
        }

        // The edges, on top of the names. Left of the title an edge sizes the
        // column before it, right of the title the one after it, so the edge
        // always follows the mouse.
        let mut edge = strip.left();
        for i in 0..COLUMNS.len() - 1 {
            edge += shown[i];
            let grip = Rect::from_center_size(pos2(edge, strip.center().y), vec2(8.0, ROW_HEIGHT));
            let handle = ui
                .interact(grip, ui.id().with(("edge", i)), egui::Sense::drag())
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            let strength = if handle.hovered() || handle.dragged() { 1.0 } else { 0.35 };
            ui.painter().vline(
                edge,
                strip.shrink2(vec2(0.0, 5.0)).y_range(),
                egui::Stroke::new(1.0, weak.gamma_multiply(strength)),
            );
            let by = handle.drag_delta().x;
            if by != 0.0 {
                let (column, by) = if i < TITLE { (i, by) } else { (i + 1, -by) };
                widths[column] = (shown[column] + by).clamp(MIN_COLUMN, 600.0);
            }
        }
    }

    fn draw_row(
        &self,
        ui: &mut egui::Ui,
        index: usize,
        widths: &Widths,
        actions: &mut Vec<Action>,
    ) {
        let track = &self.playlist.tracks[index];
        let palette = &self.palette;
        let size = vec2(widths.iter().sum(), ROW_HEIGHT);
        let (row, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let response = ui
            .interact(row, ui.id().with(&track.path), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);

        let selected = self.selection.contains(index);
        let playing = self.playing_track == Some(index);
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                true,
                selected,
                track.display_label(),
            )
        });

        let painter = ui.painter();
        if selected {
            painter.rect_filled(row, 3.0, palette.accent.gamma_multiply(0.28));
        } else if response.hovered() {
            painter.rect_filled(row, 3.0, palette.text.gamma_multiply(0.08));
        } else if index % 2 == 1 {
            painter.rect_filled(row, 0.0, palette.text.gamma_multiply(0.03));
        }
        if self.selected() == Some(index) && self.selection.len() > 1 {
            // Which of the selected rows the arrow keys go on from.
            painter.rect_stroke(
                row,
                3.0,
                egui::Stroke::new(1.0, palette.accent_text),
                egui::StrokeKind::Inside,
            );
        }

        let busy = matches!(track.analysis, AnalysisState::Loading | AnalysisState::Analyzing);
        let error = match &track.analysis {
            AnalysisState::Failed(message) => Some(message.as_str()),
            _ => None,
        };
        let value = match (error, busy) {
            (Some(_), _) => palette.value_failed,
            (_, true) => palette.text_weak,
            _ => palette.row_text,
        };
        let mut left = row.left();
        for (col, width) in COLUMNS.iter().zip(widths) {
            let rect = Rect::from_min_size(pos2(left, row.top()), vec2(*width, ROW_HEIGHT));
            left = rect.right();
            let regular = FontId::proportional(TEXT_SIZE);
            let (text, font, color) = match col.sort {
                SortColumn::TrackNumber if playing => {
                    ("▶".to_string(), regular, palette.accent_text)
                }
                SortColumn::TrackNumber => {
                    (track.track_number_label(), regular, palette.text_weak)
                }
                SortColumn::Artist => (track.artist.clone(), regular, palette.text),
                SortColumn::Title if playing => {
                    (track.title.clone(), medium(TEXT_SIZE), palette.accent_text)
                }
                SortColumn::Title => (track.title.clone(), medium(TEXT_SIZE), palette.row_text),
                SortColumn::Year => (track.year_label(), regular, palette.text),
                SortColumn::Duration => (track.duration_label(), regular, palette.text),
                SortColumn::Bpm if error.is_some() => ("failed".to_string(), regular, value),
                SortColumn::Bpm => (track.bpm_label(), regular, value),
                SortColumn::Key => (track.key_label(), regular, value),
                SortColumn::Camelot => (track.camelot_label(), regular, value),
                SortColumn::Played => {
                    let mark = if track.played { "✓" } else { "" };
                    (mark.to_string(), regular, palette.text_weak)
                }
            };
            let elided = cell_text(ui, rect, &text, font, color, col.right);

            if response.hover_pos().is_some_and(|p| rect.contains(p)) {
                let tip = match col.sort {
                    SortColumn::Title => Some(track.filename_label()),
                    SortColumn::Bpm | SortColumn::Key | SortColumn::Camelot => {
                        Some(error.unwrap_or(track.analysis_source_label()).to_string())
                    }
                    _ => elided.then_some(text),
                };
                if let Some(tip) = tip {
                    response.clone().on_hover_text_at_pointer(tip);
                }
            }
        }

        if response.double_clicked() {
            actions.push(Action::Play(index));
        } else if response.clicked() {
            actions.push(Action::Click(index, ui.input(|i| i.modifiers)));
        }
        // Show which row the menu is about, as file managers do.
        if response.secondary_clicked() && !selected {
            actions.push(Action::SelectForMenu(index));
        }
        response.context_menu(|ui| self.row_menu(ui, index, actions));
    }

    /// Everything here except Play and Open acts on the whole selection.
    fn row_menu(&self, ui: &mut egui::Ui, index: usize, actions: &mut Vec<Action>) {
        let rows = self.context_targets(index);
        let many = rows.len();
        let label = |one: &str, several: &str| match many {
            1 => one.to_string(),
            n => several.replace("{n}", &n.to_string()),
        };
        let mut pick = None;

        if ui.button("Play").clicked() {
            pick = Some(Action::Play(index));
        }
        if ui
            .button(label("Remove from playlist", "Remove {n} tracks from playlist"))
            .clicked()
        {
            pick = Some(Action::Remove(rows.clone()));
        }
        ui.separator();
        ui.menu_button(
            label("Add to Rekordbox playlist", "Add {n} tracks to Rekordbox playlist"),
            |ui| {
                let names = self.crates.names();
                for name in &names {
                    if ui.button(name).clicked() {
                        pick = Some(Action::Crate(rows.clone(), Some(name.clone())));
                    }
                }
                if !names.is_empty() {
                    ui.separator();
                }
                if ui.button("New playlist…").clicked() {
                    pick = Some(Action::Crate(rows.clone(), None));
                }
            },
        );
        ui.separator();
        if ui.button("Open enclosing folder").clicked() {
            pick = Some(Action::OpenFolder(index));
        }
        ui.separator();
        if let Some(folder) = &self.last_move_folder {
            let name = folder_name(folder);
            let button = egui::Button::new(label(
                &format!("Move to “{name}”"),
                &format!("Move {{n}} tracks to “{name}”"),
            ))
            .shortcut_text("M");
            if ui
                .add(button)
                .on_hover_text(folder.display().to_string())
                .clicked()
            {
                pick = Some(Action::MoveTo(rows.clone(), folder.clone()));
            }
        }
        if ui
            .button(label("Move to folder…", "Move {n} tracks to folder…"))
            .clicked()
        {
            pick = Some(Action::Move(rows.clone()));
        }
        if ui
            .button(label("Write BPM/Key tags", "Write BPM/Key tags to {n} files"))
            .clicked()
        {
            pick = Some(Action::WriteTags(rows.clone()));
        }
        if ui
            .button(label("Re-analyze BPM/Key", "Re-analyze BPM/Key of {n} tracks"))
            .on_hover_text("Ignore the BPM/key stored in the file and let Qinip listen again.")
            .clicked()
        {
            pick = Some(Action::Reanalyze(rows.clone()));
        }
        ui.separator();
        let delete = label("Delete from disk…", "Delete {n} files from disk…");
        if ui
            .button(egui::RichText::new(delete).color(self.palette.value_failed))
            .clicked()
        {
            pick = Some(Action::Delete(rows.clone()));
        }

        if let Some(action) = pick {
            actions.push(action);
            ui.close();
        }
    }

    fn run(&mut self, action: Action) {
        let paths = |app: &Self, rows: &[usize]| -> Vec<PathBuf> {
            rows.iter()
                .filter_map(|&i| app.playlist.tracks.get(i).map(|t| t.path.clone()))
                .collect()
        };
        match action {
            Action::Click(index, modifiers) => self.click_track(index, modifiers),
            Action::SelectForMenu(index) => self.selection.select_only(index),
            Action::Play(index) => self.request_play(index),
            Action::Sort(column) => self.cycle_sort_for_column(column),
            Action::Remove(rows) => self.remove_tracks(&rows),
            Action::Delete(rows) => self.confirm_delete = Some(paths(self, &rows)),
            Action::Move(rows) => self.move_to_folder(&rows),
            Action::MoveTo(rows, folder) => self.move_into(&rows, &folder),
            Action::WriteTags(rows) => self.write_tags_for(&rows),
            Action::Reanalyze(rows) => self.reanalyze_tracks(&rows),
            Action::Crate(rows, Some(name)) => {
                let paths = paths(self, &rows);
                self.add_to_crate(&name, &paths);
            }
            Action::Crate(rows, None) => {
                self.rb_new = Some(("Qinip picks".to_string(), paths(self, &rows)));
            }
            Action::OpenFolder(index) => self.open_track_folder(index),
        }
    }
}

fn draw_folder(ui: &mut egui::Ui, source: Option<&Path>, count: usize) {
    let size = vec2(ui.available_width(), ROW_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let name = source.map_or("Dropped files".to_string(), Playlist::source_folder_label);
    let color = ui.visuals().warn_fg_color;
    cell_text(ui, rect, &format!("{name}  ·  {count}"), medium(TEXT_SIZE), color, false);
    if let Some(folder) = source {
        response.on_hover_text(folder.display().to_string());
    }
}

/// Paint one line of text into a cell, cut off with "…" when it is too long.
/// Returns whether it was cut.
fn cell_text(
    ui: &egui::Ui,
    cell: Rect,
    text: &str,
    font: FontId,
    color: Color32,
    right: bool,
) -> bool {
    let cell = cell.shrink2(vec2(PAD, 0.0));
    let painter = ui.painter();
    if right && text.ends_with(|c: char| c.is_ascii_digit()) {
        paint_number(painter, cell, text, font, color);
        return false;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(cell.width());
    let galley = painter.layout_job(job);
    let cut = galley.elided;
    let align = if right { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER };
    let place = align.align_size_within_rect(galley.size(), cell);
    painter.galley(place.min, galley, color);
    cut
}

/// Right-aligned digits that all take the same room, so the numbers of a
/// column line up. Inter's own digits have different widths, and egui cannot
/// ask the font for its fixed-width set.
fn paint_number(painter: &egui::Painter, cell: Rect, text: &str, font: FontId, color: Color32) {
    let glyph = |c: char| painter.layout_no_wrap(c.to_string(), font.clone(), color);
    let digit = glyph('0').size().x;
    let mut right = cell.right();
    for c in text.chars().rev() {
        let galley = glyph(c);
        let size = galley.size();
        let width = if c.is_ascii_digit() { digit } else { size.x };
        let at = pos2(
            right - (width + size.x) / 2.0,
            cell.center().y - size.y / 2.0,
        );
        painter.galley(at, galley, color);
        right -= width;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_fill_the_window_and_the_title_keeps_the_most() {
        let widths = default_widths();
        for available in [720.0, 1060.0, 1600.0] {
            let fitted = fit(&widths, available);
            let total: f32 = fitted.iter().sum();
            assert!((total - available).abs() < 0.5, "{available}: {total}");
            assert!(fitted[TITLE] > fitted[ARTIST], "{available}: {fitted:?}");
        }
        // Too narrow for everything: keep the minimums and scroll sideways.
        let fitted = fit(&widths, 400.0);
        assert_eq!((fitted[ARTIST], fitted[TITLE]), (MIN_ARTIST, MIN_TITLE));
    }
}
