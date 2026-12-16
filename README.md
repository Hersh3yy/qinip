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

- Load folders of MP3s — playlist with sortable columns (BPM, key, Camelot, year, time…)
- Coloured 4-band waveform + EQ knobs — see and shape what's inside each track
- BPM, musical key, and Camelot wheel codes — analyzed in the background
- Transport controls, gapless autoplay, write BPM/key back to file tags
- Right-click tracks — move, tag, open folder, remove from list, delete from disk
- Send keepers to rekordbox playlists, shuffle/repeat, and seven colour themes

---

## Download and install

**Download page: [hersh3yy.github.io/qinip](https://hersh3yy.github.io/qinip/)** (it picks your platform). The files themselves live on **[GitHub Releases](https://github.com/Hersh3yy/qinip/releases/latest)**:

| Platform | File |
|----------|------|
| **macOS** (Apple Silicon, M1 or newer, macOS 11 or newer) | `qinip-macos-arm64.dmg` (or `qinip-macos-arm64.zip`: the same app without the disk image) |
| **Windows** (64-bit, Windows 10 or newer), **beta** | `qinip-setup-x64.exe` (installer) or `qinip-windows-x64.zip` (portable) |

Intel Macs are not supported yet. Linux: no ready-made download, see [Linux](#linux).

**Windows is beta.** The Windows files come out of the same release build as the Mac ones, but nobody has run 1.1.0 on a real Windows PC from start to finish yet. If something goes wrong, please [report it](https://github.com/Hersh3yy/qinip/issues).

**Why the warning.** Qinip is free and not signed with a paid developer certificate, so macOS and Windows both warn the first time you open it. That means "we don't know this developer", not "this is dangerous". The steps below get you past it once. Want to be sure the file is the real one? See [Checking a download](#checking-a-download).

### macOS

1. Download `qinip-macos-arm64.dmg` and double-click it. A window opens with **Qinip** and an **Applications** folder.
2. Drag **Qinip** onto **Applications**. That is where the app lives from now on. You can eject the disk image afterwards (the eject button next to *Qinip* in the Finder sidebar).
3. Open Qinip from Applications, or with Spotlight (⌘ Space, type *Qinip*).

**The first time**, macOS says it can't check Qinip for malware (the exact words differ per macOS version) and only offers **Done** (or **OK**) and **Move to Trash**. Choose **Done**, then:

4. Open **System Settings → Privacy & Security**. On macOS 12 or older: **System Preferences → Security & Privacy → General**.
5. Scroll down to *"Qinip" was blocked* and click **Open Anyway**. The button only shows for about an hour after macOS blocked Qinip; if it is gone, open Qinip once more first.
6. Confirm with your password or Touch ID, then click **Open**.

From then on Qinip opens normally. The same steps are in the file *If macOS blocks Qinip.txt* inside the disk image.

**Update:** quit Qinip, download the new `.dmg`, drag Qinip onto Applications again and choose **Replace**. Your settings stay. macOS may block the new version once; the same Open Anyway steps fix it.

**Uninstall:** quit Qinip and drag it from Applications to the Trash. Your settings and Qinip's rekordbox playlists stay in `~/Library/Application Support/Qinip`; delete that folder too if you want nothing left (Finder → **Go → Go to Folder…**, paste the path).

### Windows, with the installer (beta)

1. Download `qinip-setup-x64.exe`. If your browser says the file "isn't commonly downloaded" and offers to delete it, choose **Keep** (in Edge: the `…` next to the download → **Keep**, then **Keep anyway**).
2. Double-click the file. A blue box says *Windows protected your PC*. Click **More info**, then **Run anyway**.
3. Setup asks whether to install **for me only** (pick this one: no administrator password needed) or for all users. Then it asks where to put Qinip (the default is fine) and whether you want a desktop icon. Click **Install**, then **Finish**. Qinip starts.

Qinip is now in the **Start menu**. Installed for you only, its files are in `C:\Users\<you>\AppData\Local\Programs\Qinip`; for all users, in `C:\Program Files\Qinip`.

**Update:** quit Qinip and run the new installer. It replaces the old version in place and keeps your settings.

**Uninstall:** **Settings → Apps → Installed apps → Qinip → Uninstall** (Windows 10: **Settings → Apps → Apps & features**). Your settings and Qinip's rekordbox playlists stay in `%APPDATA%\Qinip`; delete that folder too if you want nothing left (paste `%APPDATA%` into the Explorer address bar to get there).

### Windows, portable (beta)

1. Download `qinip-windows-x64.zip`, right-click it → **Extract All…** and pick a folder (a USB stick works).
2. Open the folder and double-click `Qinip.exe`. Same blue box as above: **More info**, then **Run anyway**.

Nothing is installed and there is no Start menu entry. **Update:** replace the folder with the new one. **Remove:** delete the folder, and `%APPDATA%\Qinip` if you want the settings gone too.

### Linux

No ready-made download yet. Qinip may build on Linux, but nobody has tried it. To try:

1. Install [Rust](https://rustup.rs).
2. Install the sound and D-Bus development packages. On Ubuntu or Debian:

   ```bash
   sudo apt install build-essential libasound2-dev libdbus-1-dev
   ```

3. Get the code and run it:

   ```bash
   git clone https://github.com/Hersh3yy/qinip && cd qinip && cargo run --release
   ```

Please [tell us](https://github.com/Hersh3yy/qinip/issues) how it went, good or bad.

### Checking a download

Every release lists `SHA256SUMS.txt`. The number next to your file must match the one your computer calculates:

- macOS: `shasum -a 256 ~/Downloads/qinip-macos-arm64.dmg` in Terminal.
- Windows: `Get-FileHash .\Downloads\qinip-setup-x64.exe` in PowerShell.

Qinip makes no network connections, needs no account, and only reads your music files unless you tick the box that lets it write BPM/key tags.

---

## Quick start

1. Click **Load Folder** (or drag a folder / MP3s onto the window).
2. BPM / Key / Camelot show "…" while Qinip listens and appear when done.
3. **Double-click** a track (or select it and press **Enter**) to play.
4. Use the **waveform** to seek; use **EQ knobs** and **Transport** buttons beside them.
5. With **Autoplay** on, the next track starts with minimal gap (once you've listened long enough — see Columns → Played).
6. **Right-click** a track for file actions (move, write tags, delete). **M** moves it to the folder you used last, **Cmd+Z** takes the move back.

---

## Using it

### Playlist

| Action | Result |
|--------|--------|
| **Click** | Select the track (does not start playback) |
| **Shift+click** / **Cmd+click** (Ctrl on Windows) | Extend the selection as a range / toggle one row |
| **Cmd+A** (Ctrl+A) | Select every track; **Esc** collapses back to one |
| **Double-click** or **Enter** | Play the selected track |
| **Space** | Play / pause |
| **↑** / **↓** | Previous / next track; while music is on, it plays right away |
| **←** / **→** | Jump 10 seconds back / forward |
| **M** | Move the selected track(s) to the folder you used last (asks for one the first time) |
| **Cmd+Z** (Ctrl+Z) | Undo the last move: the file goes back and so does its row. The same button is in the top bar |
| **Backspace** (Mac) / **Delete** | Remove the selected track(s) from the playlist only — **never deletes files** |
| **Clear Playlist** | Empties the list and stops playback (files stay on disk) |
| **Load Folder** / drop folders or files | **Adds** to the existing list (skips duplicates). Each folder becomes its own group with a header in the unsorted view; drop several at once and they all load. |
| **Right-click** a row | Context menu (see below) |
| **Column header click** | Sort asc → desc → off (click again to cycle) |
| **Drag column header edge** | Resize column |

### Right-click menu

With several tracks selected, everything except **Play** and **Open enclosing folder** acts on all of them.

| Action | Result |
|--------|--------|
| **Play** | Start the track |
| **Remove from playlist** | Drop from the list only (file stays on disk) |
| **Open enclosing folder** | Opens the containing folder in Finder / Explorer |
| **Move to “…”** | Moves the MP3 to the folder you moved the last one to, without asking where. Shows up after your first move and is remembered between launches |
| **Move to folder…** | Pick a destination; moves the MP3 on disk (works across drives) and removes it from the playlist; if it was playing, the next track starts. A Qinip rekordbox playlist that has the song follows it. If a file with the same name exists there, you're asked whether to replace it |
| **Add to Rekordbox playlist ▸** | Put the song (or the whole selection) in a Qinip playlist that rekordbox can import (see below) |
| **Write BPM/Key tags** | Writes analysis into the file's ID3 tags (`TBPM`, `TKEY` as `Am`/`F#`), only filling missing tags. Requires analysis finished |
| **Re-analyze BPM/Key** | Ignore the BPM/key stored in the file and let Qinip listen again |
| **Delete from disk…** | Permanently deletes the MP3 after a confirm dialog — **cannot be undone** |

### Columns

| Column | Meaning |
|--------|---------|
| **#** | Track number from tags (if present) |
| **Artist** | From tags, or "Unknown Artist" |
| **Title** | From tags, or filename. Hover it for the filename |
| **Year** | From tags; "—" when the file has none |
| **Time** | Length |
| **BPM** | From the file's tag when it has one, else measured by Qinip. Hover the value to see which |
| **Key** | From the file's tag (`Am`, `8A`, `A Minor` are all understood), else detected by Qinip |
| **Camelot** | Same key as Camelot wheel code (e.g. `8A`) |
| **Played** | ✓ after you've listened ≥ ~20 seconds (pauses don't count) |

### Transport

- **Transport buttons** (beside the EQ knobs): Previous · Play/Pause · Next · Stop · ±10s seek · Shuffle · Repeat (click to cycle off → all → one).
- **Shuffle** plays every track once in random order before repeating any; **Previous** steps back through what actually played. **Repeat one** replays the track at its end, but **Next** still moves on.
- **Tempo** light (right of the loop buttons): blinks on the kick drum, with the BPM. Qinip finds the kicks in the track and keeps counting through a breakdown. The 2/4/8/16 loop buttons start on those beats.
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
