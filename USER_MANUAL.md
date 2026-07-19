# DJ Player — User Manual (v2)

A desktop MP3 player for auditioning packs: 1–2 decks, playlist, waveform, EQ, tempo (pitch-lock), BPM/key analysis.

---

## Install & run

Requires a Mac (or other machine with Rust) and speakers/headphones.

```bash
# From the project folder
cargo run --release
```

Optional debug logging in the terminal:

```bash
DJ_PLAYER_DEV=1 cargo run --release
```

---

## Quick start

1. Click **Load Folder** (or drag a folder / MP3s onto the window).
2. Wait for the **Title** bar to fill (decode → analyze). BPM / Key / Camelot appear when done.
3. **Double-click** a track (or select it and press **Enter**) to load it onto the selected deck.
   - With **one deck**: loads and plays.
   - With **two decks**: loads only — press ▶ on the deck to play.
4. Use the **waveform** to seek; use **EQ knobs** to shape the sound; use the **Tempo fader** to nudge speed.
5. With **Autoplay** on, the next track starts on the same deck after the current one ends (if you listened ≥20s).

---

## Decks

Starts with **Deck A** only. Click **＋ Add Deck B** for a second deck; **− Remove Deck B** to hide it again (stops B and clears its state).

| Action | Result |
|--------|--------|
| Click **DECK A** or **DECK B** label | Select that deck (controls + waveform switch to it) |
| Click ▶/⏸ in a deck header | Play or pause that deck independently |
| Double-click a playlist track | Load onto the **selected deck** (auto-plays only if a single deck is active) |
| Both decks can play simultaneously | Audio is mixed; use the master **Vol** to manage headroom |

The selected deck is shown with a **gold border**.

---

## Playlist

| Action | Result |
|--------|--------|
| **Click** | Select the row — does NOT load or change the waveform |
| **Double-click** or **Enter** | Load onto the selected deck (see Decks for play behaviour) |
| **Backspace** (Mac) / **Delete** | Remove from playlist only — **never deletes the file** |
| **Load Folder** / drop files | **Adds** to the existing list (skips duplicates) |
| **Drag** a selected row | Reorder within the playlist |

### Playlist columns

| Column | Meaning |
|--------|---------|
| **#** | Track number from tags (if present) |
| **Artist** | From tags, or "Unknown Artist" |
| **Title** | From tags, or filename; bar fills while loading/analyzing. `[A]` or `[B]` badge if a deck has it loaded |
| **Duration** | Length |
| **BPM** | Estimated tempo |
| **Key** | Estimated musical key |
| **Camelot** | Same key as Camelot wheel code (e.g. `8A`) |
| **Played** | ✓ after you've listened ≥ ~20 seconds (pauses don't count) |

Hover the title to see the original filename.

---

## Deck controls

Each deck has its own:

- **Play/Pause (▶/⏸)** — in the deck header
- **EQ knobs** — four bands: Low · LowMid · HiMid · Hi (0%–200%, default 100%)
  - Drag up/down to adjust. Double-click = reset to 100%. **Reset EQ** = all to 100%.
  - Knob color reflects the waveform band color.
- **Tempo fader** — horizontal fader, range ×0.5–×1.5, default ×1.0
  - Drag left (slower) or right (faster). Double-click or **Reset** = ×1.0.
  - **Keep pitch** (default on): speed changes without chipmunk pitch shift.
  - Uncheck **Keep pitch** for classic resampling (pitch tracks speed).
  - **Sync → A/B** (two decks): match this deck’s effective BPM to the other deck (uses ×½/×2 if that fits the fader better).
  - When BPM analysis is available, the effective BPM is shown next to the fader.

### Responsive layout

- **Wide window (≥900 px):** Waveform and controls sit side-by-side.
- **Narrow window (< 900 px):** Controls stack above the waveform.

---

## Transport (bottom bar)

- **Position / Duration** — for the selected deck.
- **Seek bar** — drag to jump within the selected deck's track.
- **Vol** — master volume (applies to both decks equally).

---

## Waveform

- Colored layers = frequency bands: **Low** (orange) · **LowMid** (gold) · **HiMid** (green) · **Hi** (cyan)
- The waveform always shows the **selected deck's loaded track** — not the playlist highlight.
- **Click the waveform** to seek (also selects that deck).
- EQ knob values change what you hear **and** the layer brightness.

---

## Autoplay

When **Autoplay** is checked, after a deck's track ends (and you've listened ≥20s), the next playlist track is automatically loaded onto **the same deck** that just finished.

---

## Tips

- Prefer **`cargo run --release`** — analysis is much faster than debug builds.
- Large folders analyze in the background; you can play a track as soon as it's decoded.
- Use Deck A to audition; prep Deck B for the next track while A is playing, then **Sync** tempos.
- Removing a track only affects the session playlist — files are never deleted.

---

## Not in v2

- Crossfader / per-deck volume
- Beatgrid / quantize
- Writing analysis back into file tags
- Installer / App Store packaging
