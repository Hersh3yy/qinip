# Qinip

Free MP3 pack audition player for macOS and Windows — playlist, coloured waveform, 4-band EQ, BPM/key analysis, gapless autoplay.

<p align="center">
  <img src="assets/qinip-screenshot-readme.png" alt="Qinip — playlist, waveform, EQ knobs, and transport controls" width="900">
</p>

---

## Why Qinip?

<p align="center">
  <img src="assets/qinip-fruit-readme.png" alt="A bunch of qinip fruit — green shells cracked open to show the orange pulp inside" width="240">
</p>

**Qinip** is how I say *guinep* — the small Caribbean fruit that grows in bunches. You crack one open to see the juicy bit inside.

Same idea here: load a bunch of songs, crack one open, see the waveform inside. I built it because **Clementine** died on Apple Silicon and **Strawberry** wants €10/month. This one's free.

---

## Features

- Load folders of MP3s — playlist with sortable columns (BPM, key, Camelot, duration…)
- Coloured 4-band waveform + EQ knobs — see and shape what's inside each track
- BPM, musical key, and Camelot wheel codes — analyzed in the background
- Transport controls, gapless autoplay, write BPM/key back to file tags
- Right-click tracks — move, tag, open folder, remove from list, delete from disk
- Send keepers to rekordbox playlists, shuffle/repeat, and seven colour themes

---

## Download and install

**Download page: [hersh3yy.github.io/qinip](https://hersh3yy.github.io/qinip/)** (picks your platform). The files themselves live on **[GitHub Releases](https://github.com/Hersh3yy/qinip/releases/latest)**:

| Platform | File |
|----------|------|
| **macOS** (Apple Silicon, macOS 11 or newer) | `qinip-macos-arm64.dmg` |
| **Windows** (64-bit, Windows 10 or newer) | `qinip-setup-x64.exe` (installer) or `qinip-windows-x64.zip` (portable) |

Qinip is free and not signed with a paid developer certificate, so both systems show a warning the first time. That is them saying "we don't know this developer", not "this is dangerous". The steps below get you past it once.

### macOS

1. Open the `.dmg` and drag **Qinip** onto the **Applications** folder shown next to it.
2. Open Qinip from Applications. macOS says it can't check it for malicious software. Click **Done**.
3. Open **System Settings → Privacy & Security**, scroll down to the line *"Qinip" was blocked*, click **Open Anyway**, confirm with your password or Touch ID, then **Open**.

From then on Qinip opens normally. **Update:** drag the new version over the old one. **Uninstall:** drag Qinip from Applications to the Trash.

### Windows (installer)

1. Download `qinip-setup-x64.exe`. Your browser may say the file "isn't commonly downloaded" and offer to delete it: choose **Keep** (in Edge: the `…` menu on the download → **Keep** → **Keep anyway**).
2. Double-click the file. SmartScreen shows *Windows protected your PC*. Click **More info**, then **Run anyway**.
3. The installer asks where to put Qinip (the default is fine; it installs for your user only, no administrator password needed) and whether you want a desktop icon. Click **Install**, then **Finish**. Qinip starts.

Afterwards Qinip is in the **Start menu** like any other app. **Update:** run the new installer; it replaces the old version in place and keeps your settings. **Uninstall:** **Settings → Apps → Installed apps → Qinip → Uninstall**.

### Windows (portable)

Unzip `qinip-windows-x64.zip` anywhere (a USB stick works) and run `Qinip.exe`. Same SmartScreen step as above. Nothing is installed; delete the folder to remove it.

### Checking a download

Every release lists `SHA256SUMS.txt`. The number next to your file must match the one your computer calculates:

- macOS: `shasum -a 256 ~/Downloads/qinip-macos-arm64.dmg` in Terminal.
- Windows: `Get-FileHash .\Downloads\qinip-setup-x64.exe` in PowerShell.

Qinip makes no network connections, needs no account, and only reads your music files unless you tick the box that lets it write BPM/key tags.

---

## Quick start

1. Click **Load Folder** (or drag a folder / MP3s onto the window).
2. Wait for the **Title** bar to fill (decode → analyze). BPM / Key / Camelot appear when done.
3. **Double-click** a track (or select it and press **Enter**) to play.
4. Use the **waveform** to seek; use **EQ knobs** and **Transport** buttons beside them.
5. With **Autoplay** on, the next track starts with minimal gap (once you've listened long enough — see Columns → Played).
6. **Right-click** a track title for file actions (move, write tags, delete).

---

## Using it

### Playlist

| Action | Result |
|--------|--------|
| **Click** | Select the track (does not start playback) |
| **Shift+click** / **Cmd+click** (Ctrl on Windows) | Extend the selection as a range / toggle one row |
| **Cmd+A** (Ctrl+A) | Select every track; **Esc** collapses back to one |
| **Double-click** or **Enter** | Play the selected track |
| **Backspace** (Mac) / **Delete** | Remove the selected track(s) from the playlist only — **never deletes files** |
| **Clear Playlist** | Empties the list and stops playback (files stay on disk) |
| **Load Folder** / drop folders or files | **Adds** to the existing list (skips duplicates). Each folder becomes its own group with a header in the unsorted view; drop several at once and they all load. |
| **Right-click** title | Context menu (see below) |
| **Column header click** | Sort asc → desc → off (click again to cycle) |
| **Drag column header edge** | Resize column |

### Right-click menu

| Action | Result |
|--------|--------|
| **Play** | Start the track |
| **Remove from playlist** | Drop from the list only (file stays on disk) |
| **Open enclosing folder** | Opens the containing folder in Finder / Explorer |
| **Move to folder…** | Pick a destination; moves the MP3 on disk (works across drives) and removes it from the playlist. If a file with the same name exists there, you're asked whether to replace it |
| **Add to Rekordbox playlist ▸** | Put the song (or the whole selection) in a Qinip playlist that rekordbox can import (see below) |
| **Write BPM/Key tags** | Writes analysis into the file's ID3 tags (`TBPM`, `TKEY` as `Am`/`F#`), only filling missing tags. Requires analysis finished |
| **Re-analyze BPM/Key** | Ignore the BPM/key stored in the file and let Qinip listen again |
| **Delete from disk…** | Permanently deletes the MP3 after a confirm dialog — **cannot be undone** |

### Columns

| Column | Meaning |
|--------|---------|
| **#** | Track number from tags (if present) |
| **Artist** | From tags, or "Unknown Artist" |
| **Title** | From tags, or filename; bar fills while loading/analyzing |
| **Duration** | Length |
| **BPM** | From the file's tag when it has one, else measured by Qinip. Hover the value to see which |
| **Key** | From the file's tag (`Am`, `8A`, `A Minor` are all understood), else detected by Qinip |
| **Camelot** | Same key as Camelot wheel code (e.g. `8A`) |
| **Played** | ✓ after you've listened ≥ ~20 seconds (pauses don't count) |

Hover the title to see the original filename.

### Transport

- **Transport buttons** (beside the EQ knobs): Previous · Play/Pause · Next · Stop · ±10s seek · Shuffle · Repeat (click to cycle off → all → one).
- **Shuffle** plays every track once in random order before repeating any; **Previous** steps back through what actually played. **Repeat one** replays the track at its end, but **Next** still moves on.
- **Tempo** light (right of the loop buttons): pulses on every beat Qinip heard, with the BPM. The 2/4/8/16 loop buttons snap to that beat grid.
- **Seek bar** (bottom): drag to jump in time.
- **Volume** (right of the transport buttons): fader with % readout; the speaker button mutes and unmutes. Volume is remembered between launches.
- **Autoplay**: when on, plays the next playlist row after the current track finishes (gapless when the next file is already decoded), but only if that track was "played" (20 s listened, or 80 % of a track shorter than 25 s).

### Themes

Pick a theme from the dropdown in the top bar: **Match system** (follows your OS light/dark setting), **Dark**, **Light**, **Red**, **Forest Green**, **Solarized Dark** or **Solarized Light**. The waveform keeps its dark screen in every theme so the band colours stay easy to read. Your choice is remembered.

### Waveform & EQ

- Colored layers = frequency bands: **Low** (orange) · **LowMid** (gold) · **HiMid** (green) · **Hi** (cyan).
- **Click the waveform** to seek.
- **EQ knobs** (0%–200%, default 100%): change what you hear **and** how visible that colour is on the waveform. All knobs at **0%** → silence. Double-click or right-click a knob to reset that band to 100%; **Reset EQ** resets all bands.

### Send songs to rekordbox

Right-click a song (or a selection) → **Add to Rekordbox playlist** → pick a playlist or **New playlist…**. Qinip writes a rekordbox XML file (the import format rekordbox 6 and 7 read); it never touches your rekordbox library directly, you choose what to import.

The **Rekordbox** button in the top bar shows a checklist of the one-time setup. Usually it's one tick: in rekordbox, **Preferences → View → Layout → Media Browser → tick "rekordbox xml"**. Qinip writes to the file rekordbox already reads, so no file path to set, unless another tool already uses that file (then the window shows which file to choose).

Each time you add songs, in rekordbox:

1. Click the refresh icon on **rekordbox xml** in the left column.
2. Open **rekordbox xml → Playlists → Qinip**.
3. Right-click your playlist → **Import Playlist** (or drag it onto your own Playlists).

Imported that playlist before? Delete the old copy first, or you get two. Songs that were already in rekordbox keep their old BPM/key unless you select them in the rekordbox xml playlist and choose **Import To Collection**.

### Verifying BPM/Key tag writes

Qinip writes `TBPM` and `TKEY` into the MP3. **macOS Finder Get Info doesn't show these fields.** To verify a write:

- Use **Mp3tag**, **Rekordbox**, or **Serato**, or
- Terminal: `id3info yourtrack.mp3 | grep -E 'TBPM|TKEY'`

### Your files are left alone

Qinip only reads your MP3s, unless you ask it to change them. Writing BPM/Key into the files happens only through right-click → **Write BPM/Key tags**, or automatically if you tick **Write BPM/Key to files** in the top bar (off by default). Even then it only fills tags that are missing and never overwrites existing ones. Settings (volume, autoplay, this toggle) are remembered between launches.

### Not yet in Qinip

Tempo/pitch or multi-deck mixing · a bar counter / metronome (the tempo light follows the beat; where each bar starts is next) · Apple notarization / Windows Authenticode (Gatekeeper / SmartScreen may warn) · Camelot/custom tag writing (BPM + Key only).

---

## Build from source

Requires [Rust](https://rustup.rs):

```bash
cargo run --release
```

`--release` matters — analysis is much faster than debug. Dev logging: `QINIP_DEV=1 cargo run --release`.

Package installers locally:

```bash
bash scripts/package-macos.sh    # → target/release/bundle/{osx/Qinip.app, qinip-macos-arm64.dmg, qinip-macos-arm64.zip}
bash scripts/package-windows.sh  # → target/release/qinip-windows-x64.zip (on Windows)
```

A plain run is ad-hoc signed (fine on your own Mac). For a signed + notarized release, set `SIGN_IDENTITY` and `NOTARY_PROFILE`; the header of `scripts/package-macos.sh` explains both.

Architecture, roadmap, and dev notes live in [`PROJECT.md`](./PROJECT.md).

---

## License

Qinip is free software under the [GNU General Public License v3.0 or later](./LICENSE). Licenses of all bundled open-source libraries are in [`assets/THIRD_PARTY_LICENSES.html`](./assets/THIRD_PARTY_LICENSES.html), which also ships inside the app. Click **About** in the app for the short version.

## Support

Qinip is free — download, use, share. If it saves you time or money, tips are welcome in the form of information, knowledge, and/or compliments *(donation link coming soon)*.
