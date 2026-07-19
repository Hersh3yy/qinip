# DJ Player — Developer / LLM README

Rust desktop MP3 audition tool (egui + cpal + symphonia + aubio).  
**v2 shipped** (1–2 decks, tempo + pitch lock, EQ knobs, sync).  
End-user docs: [`USER_MANUAL.md`](./USER_MANUAL.md).

---

## Commands

```bash
cargo run --release                 # GUI (default binary: dj_player)
DJ_PLAYER_DEV=1 cargo run --release # stderr [dev] logs
cargo run --release --bin analyze   # terminal analysis demo (single hardcoded path)
cargo build --release
cargo test
```

**Always prefer `--release` for analysis/playback demos** — debug is ~10–20× slower on DSP.

Apple Silicon aubio: use crate features `bindgen` + `builtin` (bundled C). Do not rely on Homebrew `aubio.h` layout with `pkg-config` alone.

---

## Architecture (v2)

```
UI thread (eframe App::logic / App::ui)
  ├── playlist state, 1–2 visible decks (add Deck B), EQ/tempo/selection, autoplay
  ├── polls worker + analysis channels
  └── PlaybackEngine::poll() applies deck-scoped commands

Worker thread
  └── decode MP3 → TrackReady → UI caches audio + band waveform
      └── spawn BPM/key analysis → AnalysisComplete

cpal audio callback (single stream)
  └── for each deck: fractional playhead + LiveEq → mix → soft-clip → device
```

### Tempo
The tempo fader (×0.5–×1.5) changes playback speed. **Keep pitch** (default on) uses WSOLA (`wsola` crate) so speed changes without the chipmunk pitch shift. Uncheck it for classic resampling (pitch tracks tempo). **Reset** returns to 1.0×; **Sync → A/B** matches this deck’s effective BPM to the other deck (prefers ×½/×2 if that stays in range nearer 1.0×). Position / duration are always reported in source-file seconds.

### Core types

| Type | Role |
|------|------|
| `DecodedAudio` | Interleaved `f32` samples + rate + channels |
| `DeckId` | `A = 0` / `B = 1` — indexes per-deck state everywhere |
| `DeckUi` | Per-deck UI state: loaded path, EQ, tempo, seek slider, listen tracking |
| `DeckStatus` | UI-readable snapshot of playhead/duration/playing for one deck |
| `TrackEntry` | Playlist row: path, tags, BPM/key/camelot, analysis state, listened_secs/played |
| `EqGains` / `LiveEq` | 4-band gains; band-sum EQ (0% all = silence; ~100% all = dry passthrough) |
| `BandWaveform` | Per-band min/max peaks for colored waveform |
| `PlaybackEngine` | Facade over 2-deck shared state + command channel; callback mixes both decks |

### Established patterns (do not reinvent)

1. **`DecodedAudio`** is the unit of analysis input — never pass naked sample slices without rate/channels.
2. **`downmix_to_mono()`** for mono-only analysis; share helpers instead of duplicating.
3. **Biquads are stateful** — `.run()` sample-by-sample in order; never `rayon` over filter state.
4. **Chunk-and-summarize** for waveforms / band heatmaps.
5. **Identity by `PathBuf`** in caches/workers (not playlist index) so append/remove stay coherent.
6. **`played` / autoplay chain**: accumulate `listened_secs` per `DeckUi` while cpal is playing; threshold **20s** (`TrackEntry::PLAYED_THRESHOLD_SECS`). Autoplay chains on the **same deck** that finished.
7. **Playlist load appends**; never wipe on second folder load.
8. **Click = select row only** (no waveform change), **double-click / Enter = load onto selected deck** (auto-plays only when a single deck is active), **Backspace/Delete = remove from list only**, **drag title cell = reorder**.
9. **Waveform source = selected deck's loaded path** — not the playlist highlight.
10. **`pending_deck: HashMap<PathBuf, DeckId>`** bridges the decode worker (path-keyed) to deck assignment; cleared on TrackReady or Failed.

---

## Module map

| File | Responsibility |
|------|----------------|
| `src/main.rs` | `eframe::run_native` |
| `src/app.rs` | App state, worker/deck orchestration, autoplay, shell layout |
| `src/ui/deck.rs` | Deck panel, waveform, EQ/tempo controls |
| `src/ui/playlist.rs` | Playlist grid, title cell, drag-reorder |
| `src/playlist.rs` | Scan/append MP3s, `TrackEntry`, Camelot via key helper, `reorder()` |
| `src/decode.rs` | Symphonia decode + ID3 probe (title/artist/track#) |
| `src/playback.rs` | `DeckId`, `DeckStatus`, 2-deck mixer, tempo (WSOLA / chipmunk), cpal, live EQ |
| `src/eq.rs` | `EqGains`, `LiveEq`, `band_waveform_peaks`, band colors |
| `src/knob.rs` | Physical EQ knob widget + horizontal tempo fader |
| `src/worker.rs` | Background decode jobs (path-keyed) |
| `src/bpm.rs` | aubio tempo |
| `src/key.rs` | Chroma / Krumhansl-style key + `to_camelot` |
| `src/bands.rs` | Offline band filter helpers (ASCII / analysis) |
| `src/waveform.rs` | Mono peak helpers |
| `src/dev.rs` | `DJ_PLAYER_DEV` logging |
| `src/bin/analyze.rs` | Headless analysis smoke test |

---

## Tech stack

- **GUI:** egui / eframe **0.35** — `App::logic` + `App::ui` (not old `update`-only). Panels: `egui::Panel::{top,bottom}`, `CentralPanel::show(ui, …)`.
- **Audio I/O:** cpal 0.18  
- **Decode:** symphonia (`mp3`)  
- **DSP:** biquad; BPM via `aubio-rs`  
- **Key:** rustfft chroma (libKeyFinder still planned, not integrated)

---

## Conventions for agents

- Address code changes minimally; match existing style.
- Explain Rust ownership/`Result` when non-obvious (owner is backend-experienced, new to Rust).
- Verify crate APIs against installed versions before inventing methods.
- Prefer FFI to proven DSP libs for BPM/key over greenfield algorithms (product decision).
- Do not commit unless asked.
- Persona/voice: Zazu (formal, slightly panicky) per project rules — keep docs themselves plain.

---

## Known v2 limitations

- Tempo is chipmunk-mode only (pitch tracks speed); no true timestretch DSP.
- No per-deck volume / crossfader — single master Vol.
- No persistence / tag write-back.
- Band EQ uses overlapping filters; unity uses dry passthrough to avoid coloration.
- Short tracks (&lt;20s) never get `played` ✓ and won’t chain autoplay under current rule.
- Soft clip at ±1.0 prevents hard clipping when both decks play hot, but may colour loud mixes.

---

## Version roadmap (high level)

| Version | Focus |
|---------|--------|
| **v1** | Folder playlist, playback, waveform+EQ, BPM/key/Camelot, autoplay |
| **v2** | Two-deck mixer, tempo (chipmunk), physical controls, responsive layout, selection vs waveform, drag-reorder |
| **v3+** | True timestretch, per-deck volume/crossfader, tag write-back, Rekordbox export, installable release |

---

## Handoff prompt for v2

Copy the block in the chat reply titled **“Prompt for tomorrow (v2)”**, or ask the user for it. Do not start multi-deck work until that session unless explicitly requested.
