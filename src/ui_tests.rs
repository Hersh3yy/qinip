//! Headless UI tests: the real `QinipApp` driven by egui_kittest, with a
//! silent audio engine and no OS integration.
//!
//! Run with `QINIP_UI_RENDER_DIR=<dir> cargo test ui_tests` to also save a
//! PNG of each screen (needs a GPU; uses wgpu).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::app::QinipApp;
use crate::theme::ThemeChoice;

fn render_dir() -> Option<PathBuf> {
    std::env::var_os("QINIP_UI_RENDER_DIR").map(PathBuf::from)
}

/// The app's own window size; `QINIP_UI_SIZE=760x520` for another.
fn render_size() -> egui::Vec2 {
    std::env::var("QINIP_UI_SIZE")
        .ok()
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some(egui::vec2(w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or(egui::vec2(1100.0, 700.0))
}

fn harness<'a>() -> Harness<'a, QinipApp> {
    let mut builder = Harness::builder().with_size(render_size());
    if render_dir().is_some() {
        builder = builder.wgpu();
    }
    builder.build_eframe(|cc| QinipApp::new_headless(cc))
}

fn save_render(harness: &mut Harness<'_, QinipApp>, name: &str) {
    let Some(dir) = render_dir() else {
        return;
    };
    harness.run_steps(2);
    let image = harness.render().expect("render needs the wgpu renderer");
    std::fs::create_dir_all(&dir).unwrap();
    image.save(dir.join(format!("{name}.png"))).unwrap();
}

/// Local-only audio (gitignored): tests that need it skip when absent.
/// `QINIP_UI_FOLDER` points the test at another folder (for renders).
fn test_folder() -> Option<PathBuf> {
    let dir = std::env::var_os("QINIP_UI_FOLDER")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("test_audio_files"));
    let has_mp3 = std::fs::read_dir(&dir)
        .ok()?
        .filter_map(Result::ok)
        .any(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("mp3")));
    has_mp3.then_some(dir)
}

/// Step frames until `done` holds or `timeout` passes (analysis runs on
/// background threads, so real time has to pass).
fn step_until(harness: &mut Harness<'_, QinipApp>, timeout: Duration, done: impl Fn(&QinipApp) -> bool) -> bool {
    let start = Instant::now();
    loop {
        harness.step();
        if done(harness.state()) {
            return true;
        }
        if start.elapsed() > timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

#[test]
fn empty_state_opens_without_panicking() {
    let mut harness = harness();
    harness.run_steps(5);
    assert!(
        harness.state().status().contains("Load a folder"),
        "status was: {}",
        harness.state().status()
    );
    assert_eq!(harness.state().track_count(), 0);
    save_render(&mut harness, "01-empty");
}

#[test]
fn loads_a_folder_analyzes_and_clears() {
    let Some(folder) = test_folder() else {
        eprintln!("no local test audio, skipping");
        return;
    };
    let mut harness = harness();
    harness.run_steps(2);
    harness.state_mut().load_folder(folder);
    harness.run_steps(2);
    assert!(harness.state().track_count() >= 1);
    assert!(harness.state().status().starts_with("Added"), "{}", harness.state().status());

    let analyzed = step_until(&mut harness, Duration::from_secs(90), |app| app.all_analyzed());
    assert!(analyzed, "analysis did not finish");
    let summary = harness.state().track_summary();
    assert!(summary.iter().all(|(_, bpm, cam, _)| bpm.is_some() && cam.is_some()), "{summary:?}");
    save_render(&mut harness, "02-loaded");

    // Select + play through the real path (silent engine), then the waveform shows.
    harness.state_mut().request_play_index(0);
    step_until(&mut harness, Duration::from_secs(5), |_| false);
    save_render(&mut harness, "03-playing");

    for (i, theme) in ThemeChoice::ALL.iter().enumerate() {
        harness.state_mut().set_theme_for_test(*theme);
        harness.run_steps(3);
        let slug = theme.label().to_ascii_lowercase().replace(' ', "-");
        save_render(&mut harness, &format!("theme-{i}-{slug}"));
    }
    harness.state_mut().set_theme_for_test(ThemeChoice::Dark);
    harness.run_steps(3);

    harness.get_by_label("About").click();
    harness.run_steps(3);
    save_render(&mut harness, "07-about");

    harness.get_by_label("Clear Playlist").click();
    harness.run_steps(3);
    assert_eq!(harness.state().track_count(), 0, "{}", harness.state().status());
    assert!(harness.state().status().starts_with("Cleared"));
}

/// Right-click a track's row.
fn right_click(harness: &mut Harness<'_, QinipApp>, track: &str) {
    // Selecting a track can open the waveform, which moves the table.
    harness.run_steps(2);
    harness.get_by_label(track).click_secondary();
    harness.run_steps(4);
}

/// A scratch folder with empty "tracks"; gone when the test ends.
struct Pack {
    root: PathBuf,
    from: PathBuf,
}

impl Pack {
    fn new(name: &str, tracks: &[&str]) -> Self {
        let root = std::env::temp_dir().join(format!("qinip-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let from = root.join("2026");
        std::fs::create_dir_all(&from).unwrap();
        for track in tracks {
            std::fs::write(from.join(format!("{track}.mp3")), b"not really audio").unwrap();
        }
        Self { root, from }
    }

    fn folder(&self, name: &str) -> PathBuf {
        let folder = self.root.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }
}

impl Drop for Pack {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn harness_with<'a>(pack: &Pack) -> Harness<'a, QinipApp> {
    let mut harness = harness();
    harness.run_steps(2);
    harness.state_mut().load_folder(pack.from.clone());
    harness.run_steps(3);
    harness
}

fn press(harness: &mut Harness<'_, QinipApp>, key: egui::Key) {
    harness.key_press(key);
    harness.run_steps(3);
}

#[test]
fn moving_the_playing_track_goes_on_with_the_next() {
    let pack = Pack::new("next", &["a", "b", "c", "d"]);
    let house = pack.folder("House");
    let mut harness = harness_with(&pack);

    harness.state_mut().pretend_playing(1);
    harness.state_mut().move_into(&[1, 2], &house);
    assert_eq!(harness.state().titles(), ["a", "d"]);
    assert_eq!(harness.state().in_play(), Some("d"));

    // Nothing after the last track, and Repeat is off.
    harness.state_mut().pretend_playing(1);
    harness.state_mut().move_into(&[1], &house);
    assert_eq!(harness.state().in_play(), None);
}

#[test]
fn moving_another_track_leaves_the_playing_one_alone() {
    let pack = Pack::new("other", &["a", "b", "c"]);
    let house = pack.folder("House");
    let mut harness = harness_with(&pack);
    harness.state_mut().pretend_playing(2);
    harness.state_mut().move_into(&[0], &house);
    assert_eq!(harness.state().in_play(), Some("c"));
}

#[test]
fn a_move_can_be_undone_and_the_rekordbox_playlist_follows() {
    let pack = Pack::new("undo", &["a", "b", "c"]);
    let house = pack.folder("House");
    let mut harness = harness_with(&pack);
    let crate_path = |harness: &mut Harness<'_, QinipApp>| {
        harness.state_mut().crates_mut().crates[0].tracks[0].path.clone()
    };
    harness.state_mut().crates_mut().add(
        "Picks",
        [crate::rekordbox::CrateTrack {
            path: pack.from.join("b.mp3"),
            title: "b".into(),
            ..Default::default()
        }],
    );

    harness.state_mut().move_into(&[0, 1], &house);
    harness.run_steps(2);
    assert_eq!(harness.state().titles(), ["c"]);
    assert_eq!(crate_path(&mut harness), house.join("b.mp3"));

    harness.get_by_label("Undo moving 2 to House").click();
    harness.run_steps(3);
    assert_eq!(harness.state().titles(), ["a", "b", "c"]);
    assert!(pack.from.join("a.mp3").exists() && pack.from.join("b.mp3").exists());
    assert_eq!(std::fs::read_dir(&house).unwrap().count(), 0);
    assert_eq!(crate_path(&mut harness), pack.from.join("b.mp3"));
    assert!(harness.query_by_label_contains("Undo mov").is_none());
}

#[test]
fn names_that_are_taken_are_asked_about_one_by_one() {
    let pack = Pack::new("taken", &["a", "b", "c"]);
    let house = pack.folder("House");
    for name in ["a.mp3", "b.mp3"] {
        std::fs::write(house.join(name), b"older").unwrap();
    }
    let mut harness = harness_with(&pack);
    harness.state_mut().move_into(&[0, 1, 2], &house);
    harness.run_steps(3);
    assert_eq!(harness.state().titles(), ["a", "b"], "only the free name moved");
    save_render(&mut harness, "10-name-taken");

    harness.get_by_label("Leave it here").click();
    harness.run_steps(3);
    harness.get_by_label("Replace file in folder").click();
    harness.run_steps(3);
    assert_eq!(harness.state().titles(), ["a"]);
    assert_eq!(std::fs::read(house.join("a.mp3")).unwrap(), b"older");
    assert_eq!(std::fs::read(house.join("b.mp3")).unwrap(), b"not really audio");
    assert!(harness.query_by_label("Leave it here").is_none());
}

#[test]
fn the_keyboard_selects_plays_moves_and_undoes() {
    let pack = Pack::new("keys", &["a", "b", "c", "d"]);
    let house = pack.folder("House");
    let mut harness = harness_with(&pack);
    harness.state_mut().select_rows(&[0]);

    press(&mut harness, egui::Key::ArrowDown);
    press(&mut harness, egui::Key::ArrowDown);
    press(&mut harness, egui::Key::ArrowUp);
    assert_eq!(harness.state().focused_title(), Some("b"));
    assert_eq!(harness.state().in_play(), None, "silent: only the selection moves");

    harness.state_mut().pretend_playing(1);
    press(&mut harness, egui::Key::ArrowDown);
    assert_eq!(harness.state().in_play(), Some("c"), "playing: the next track starts");

    // M goes to the folder used last.
    harness.state_mut().move_into(&[0], &house);
    harness.state_mut().select_rows(&[0, 1]);
    press(&mut harness, egui::Key::M);
    assert_eq!(harness.state().titles(), ["d"]);
    assert!(house.join("b.mp3").exists() && house.join("c.mp3").exists());

    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run_steps(3);
    assert_eq!(harness.state().titles(), ["b", "c", "d"]);
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run_steps(3);
    assert_eq!(harness.state().titles(), ["a", "b", "c", "d"]);
}

#[test]
fn the_arrow_keys_scroll_the_row_into_view() {
    let names: Vec<String> = (100..180).map(|n| n.to_string()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let pack = Pack::new("scroll", &names);
    let mut harness = harness_with(&pack);
    harness.state_mut().select_rows(&[0]);
    for (key, last) in [(egui::Key::ArrowDown, "150"), (egui::Key::ArrowUp, "100")] {
        for _ in 0..50 {
            press(&mut harness, key);
        }
        // The scroll is animated.
        harness.run_steps(60);
        assert_eq!(harness.state().focused_title(), Some(last));
        let row = harness.get_by_label(last).rect();
        let list = harness.get_by_label("Year").rect().bottom()..=700.0;
        assert!(list.contains(&row.center().y), "{last}: {row:?} outside {list:?}");
    }
}

#[test]
fn the_menu_acts_on_the_whole_selection() {
    let pack = Pack::new("many", &["a", "b", "c", "d"]);
    let mut harness = harness_with(&pack);

    harness.state_mut().select_rows(&[0, 2]);
    right_click(&mut harness, "c");
    harness.get_by_label("Delete 2 files from disk…").click();
    harness.run_steps(3);
    assert!(pack.from.join("a.mp3").exists(), "it asks first");
    save_render(&mut harness, "09-delete-many");
    harness.get_by_label("Delete 2 files").click();
    harness.run_steps(3);
    assert_eq!(harness.state().titles(), ["b", "d"]);
    assert!(!pack.from.join("a.mp3").exists() && !pack.from.join("c.mp3").exists());

    // A row outside the selection: only that one.
    harness.state_mut().select_rows(&[0]);
    right_click(&mut harness, "d");
    harness.get_by_label("Remove from playlist").click();
    harness.run_steps(3);
    assert_eq!(harness.state().titles(), ["b"]);
    assert!(pack.from.join("d.mp3").exists());
}

#[test]
fn the_year_column_sorts() {
    let pack = Pack::new("year", &["a", "b", "c"]);
    for (name, year) in [("a", "2024"), ("b", "1998")] {
        let mut tag = id3::Tag::new();
        id3::TagLike::set_text(&mut tag, "TDRC", year);
        tag.write_to_path(pack.from.join(format!("{name}.mp3")), id3::Version::Id3v24).unwrap();
    }
    let mut harness = harness_with(&pack);
    harness.get_by_label("Year").click();
    harness.run_steps(3);
    assert_eq!(harness.state().titles(), ["c", "b", "a"], "no year first");
    harness.get_by_label("Year ▲").click();
    harness.run_steps(3);
    assert_eq!(harness.state().titles(), ["a", "b", "c"]);
}

#[test]
fn everything_fits_the_default_window() {
    let pack = Pack::new("width", &["a"]);
    for width in [1100.0, 760.0] {
        let mut harness = Harness::builder()
            .with_size(egui::vec2(width, 700.0))
            .build_eframe(|cc| QinipApp::new_headless(cc));
        harness.run_steps(2);
        harness.state_mut().load_folder(pack.from.clone());
        harness.state_mut().pretend_decoded(0);
        harness.run_steps(3);
        for label in ["About", "Year", "Played", "Reset EQ"] {
            let rect = harness.get_by_label(label).rect();
            assert!(rect.right() <= width, "{label} at {width}: {rect:?}");
        }
        let tempo = harness.get_by_label("Tempo").rect();
        assert!(tempo.left() + 96.0 <= width, "tempo light at {width}: {tempo:?}");
    }
}

#[test]
fn context_menu_offers_the_last_move_folder() {
    let pack = Pack::new("last-folder", &["one", "three", "two"]);
    let (from, to) = (pack.from.clone(), pack.folder("2027 collection"));
    // The shortcut is part of the label.
    const ITEM: &str = "Move to “2027 collection” M";

    let mut harness = harness_with(&pack);
    assert_eq!(harness.state().track_count(), 3);

    // Nothing moved yet: only the folder picker is offered.
    right_click(&mut harness, "one");
    assert!(harness.query_by_label("Move to folder…").is_some());
    assert!(harness.query_by_label(ITEM).is_none());
    harness.key_press(egui::Key::Escape);
    harness.run_steps(3);

    harness.state_mut().move_into(&[0], &to);
    harness.run_steps(3);
    assert_eq!(harness.state().track_count(), 2);

    right_click(&mut harness, "two");
    save_render(&mut harness, "08-move-to-last-folder");
    harness.get_by_label(ITEM).click();
    harness.run_steps(3);
    assert!(to.join("two.mp3").exists() && !from.join("two.mp3").exists());
    assert_eq!(harness.state().track_count(), 1, "{}", harness.state().status());

    // The folder is gone (renamed, or its drive unplugged): the track stays put.
    std::fs::remove_dir_all(&to).unwrap();
    harness.state_mut().move_into(&[0], &to);
    assert!(from.join("three.mp3").exists());
    assert_eq!(harness.state().track_count(), 1);
    assert!(harness.state().status().contains("Can't find the folder"), "{}", harness.state().status());
}
