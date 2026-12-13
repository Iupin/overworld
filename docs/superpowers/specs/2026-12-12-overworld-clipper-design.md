# Overworld — game clipping app: design

Date: 2026-12-12
Status: awaiting approval

Lines marked **(decided)** are the owner's decisions. Lines marked **(call)** are the
architect's choices and can be overturned.

## 1. Intent

A Windows desktop app for someone who plays games and wants to keep the good moments.
It sits in the background, notices when a game starts, restyles its own window to match
that game, and continuously records the last stretch of gameplay. Pressing a global
hotkey saves that stretch as a video file. Saved clips can be renamed and tagged, then
browsed, filtered and sorted.

The why (architect's reading, not contradicted by the owner): a lighter, better-looking
alternative to the clipping tools bundled with GPU software, that works the same on
NVIDIA and AMD cards.

## 2. Goals

- Detect a running game automatically, with no action from the user. **(decided)**
- Theme the UI around the running game. **(decided)**
- A global keybind saves a clip of a preset duration. **(decided)**
- The user chooses where clips are saved, on first ever launch. **(decided)**
- Clips can be renamed and tagged for browsing and sorting. **(decided)**
- Works on NVIDIA and AMD graphics cards. **(decided)**
- The user chooses which audio goes into clips: the game's audio is always included, their
  selected microphone is included, and they can allow other applications' audio (for
  example voice chat). **(decided, added 2026-12-12 after approval)**
- Each audio source is recorded as its own track. The final clip carries a mix, and the
  user selects which tracks are included in that mix. **(decided, added 2026-12-12)**
- Written in Rust and Tauri. **(decided)**
- ffmpeg is the recording engine, and ffmpeg is bundled inside the application; the
  user never installs it separately. **(decided)**

## 3. Non-goals (first version)

- Trimming, editing, or joining clips.
- Uploading or sharing to any service.
- Webcam, overlays drawn inside the game.
- macOS and Linux.
- Long-form "record the whole session" recording.
- Hand-made per-game themes.

## 4. Anti-goals

- Noticeably hurting game performance. Encoding must happen on the graphics card
  whenever one of the supported encoders works.
- Injecting anything into the game process. Capture is done from outside the game only,
  so anti-cheat systems have nothing to object to.
- Losing a clip silently. If a save fails, the user is told.
- Sending anything about the user to the internet beyond a game's name or store id when
  fetching artwork.

## 5. Constraints

- The app is for public release. **(decided)**
- Windows 11 is the full experience. Windows 10 version 2004 or later is supported with
  two stated differences (section 8.4): clips contain all system sound rather than only
  the game's, and capture is of the game's monitor rather than its window. **(call)**
- Development machine has an NVIDIA RTX 3080. The NVIDIA path is tested on real
  hardware. The AMD path is built and tested as far as possible without hardware
  (encoder selection logic, command construction), and is unverified on a real AMD card
  until the owner or a tester runs it on one. This must be stated in the README.
- The machine has ffmpeg 9.1 (gyan.dev full build), which includes `h264_nvenc`,
  `h264_amf`, `h264_qsv`, and the `gfxcapture` and `ddagrab` capture sources.

## 6. Approaches considered

1. **ffmpeg as the recording engine — chosen by the owner.** One code path for both
   vendors; the vendor difference is one encoder name. Intel and CPU fallbacks come
   free. Costs: installer grows by roughly 140 MB; game audio is captured by the app and
   fed to ffmpeg, which needs care to stay in sync.
2. **Windows' built-in encoder (Media Foundation).** Small installer, but fewer quality
   controls, behaviour varies by driver, and the rolling buffer and file writing would be
   hand-built — the likeliest place for bugs on the AMD card that cannot be tested here.
3. **NVIDIA and AMD toolkits directly.** Best quality and lowest overhead, but two
   engines to write, one untestable here. Ruled out for a first version.

Option 1 was picked because the vendor-specific code is ffmpeg's, which is widely used,
giving the most confidence in AMD support without AMD hardware.

## 7. What the user sees

### First launch
A setup screen with four things: the clips folder (folder picker, required), the save
hotkey (default Ctrl+Shift+F8), the clip length (default 30 seconds), and the microphone
(a list of the PC's microphones plus "No microphone"; the Windows default microphone is
pre-selected **(call)**). A "Finish" button is
disabled until a writable folder is chosen. Setup never appears again once finished;
everything on it is changeable later in Settings.

### Day to day
- The app starts with Windows (toggle in Settings, on by default **(call)**) and lives
  in the system tray. Closing the window hides it to the tray; "Quit" is in the tray menu.
- When a game is detected, the tray tooltip and the window header show the game and a
  "buffering" indicator, and the window takes on that game's theme.
- Pressing the hotkey saves the last N seconds. A short sound plays and a Windows
  notification says "Clip saved — <game>". If the buffer holds less than N seconds, what
  exists is saved. If no game is being recorded, the hotkey does nothing except a
  notification saying no game is being recorded.
- When the game exits, recording stops and the buffer is deleted.

### Library
```
+--------------------------------------------------------------+
| [banner art of running game, tinted]      ● Buffering: Hades |
+-----------+--------------------------------------------------+
| All clips | Search [________]  Tags [boss x] [+]  Sort [Newest v]
| Hades  12 | +--------+ +--------+ +--------+ +--------+      |
| Halo    4 | | thumb  | | thumb  | | thumb  | | thumb  |      |
| ...       | | 0:30   | | 0:30   | | 1:00   | | 0:30   |      |
|           | +--------+ +--------+ +--------+ +--------+      |
| Settings  | name (click to rename)   #boss #funny            |
+-----------+--------------------------------------------------+
```
- Grid of clips with thumbnail, name, duration, date, tags.
- Left rail lists games with clip counts; selecting one filters to it.
- Click a clip to play it in an in-app player. The player lists the clip's audio tracks
  with tick boxes for which are in the mix. Rename inline. Add and remove tags, with
  autocomplete from existing tags. Delete (to the Recycle Bin, with confirmation). "Show
  in folder".
- Filter by game, by one or more tags (clips must have all selected tags), and by text
  in the name. Sort by date, name, or duration, ascending or descending.

### Settings
Clips folder, hotkey, clip length (15 s to 5 min), audio (microphone and its volume;
the list of other applications whose sound is allowed in clips, added from a list of
apps currently playing sound or by executable name; the game itself is shown as always
included and cannot be removed), quality (resolution cap, frame rate
30/60, bitrate preset), start with Windows, manually added games, games to ignore.

## 8. How it works

### 8.1 Shape
A Tauri v2 app. The Rust side owns everything that touches the system; the web side is
only the UI. **(call)** React + TypeScript + Vite for the UI.

Rust modules, each with one job and a narrow interface:

| Module | Job |
|---|---|
| `settings` | Load/save settings (JSON in the app data folder). First-run flag. |
| `detect` | Know the installed games; watch running processes; emit game started / stopped. |
| `theme` | Given a game, produce a theme (colours + artwork paths), cached on disk. |
| `recorder` | Run ffmpeg for a game window; keep the rolling buffer; save a clip on request. |
| `audio` | Capture the game's audio and hand it to the recorder. |
| `encoder` | Decide which ffmpeg video encoder works on this machine. |
| `library` | Database of clips, tags, games; rename, tag, delete, query; folder rescan. |
| `hotkey` | Register the global hotkey; call the recorder. |
| `app` | Tray, autostart, single instance, wiring, Tauri commands and events. |

### 8.2 Game detection
- Installed-games catalogue built from: Steam (`libraryfolders.vdf` and
  `appmanifest_*.acf`), Epic (launcher manifest `.item` files), and the user's manually
  added executables. Rebuilt at startup and every 10 minutes. **(call)** Other launchers
  (GOG, Xbox app, etc.) are covered by manual add in the first version.
- Every 2 seconds, list running processes. A process is a game if its executable path
  is inside a catalogued install folder (or is a manually added executable), it is not on
  the ignore list, and it owns a visible top-level window. If several match, the one
  owning the foreground window wins; otherwise the first found.
- Only one game is recorded at a time. If a second, different game starts while one is
  being recorded, recording stays with the first until it exits. **(call)**
- A "game" is the install folder, not one process. Within a game, the capture target is
  the matching process that owns the foreground window, otherwise the one with the
  largest visible window. This handles launchers that start the real executable from the
  same folder. When the target changes within the same game, the video recording restarts
  on the new window and the buffer is kept. In per-process audio mode a changed game
  process also restarts audio, which clears the buffer. **(call)**
- Events from `detect`: `game-started {game, target}`, `target-changed {target}`,
  `game-stopped`. The UI receives the same events.

### 8.3 Theming
- For Steam games, artwork comes from Steam's public image servers by app id (hero
  banner, cover, logo). No account or key.
- For non-Steam games, look the name up in Steam's public store search and use the best
  match's artwork; if nothing matches, use the executable's icon.
- From the artwork, extract a small palette (dominant, accent, a dark surface colour)
  in Rust, then adjust so text contrast meets WCAG AA. Themes are cached per game in the
  app data folder, so the network is used once per game.
- The UI applies a theme by setting CSS variables; all components use only those
  variables. No game running → neutral dark default theme. In the library, a selected
  game's section uses that game's theme.
- No network → default theme, retry next time the game is seen.

### 8.4 Recording
- **Bundling:** `ffmpeg.exe` ships inside the app as a Tauri sidecar binary. The app
  only ever uses its own copy, pinned to one known version. **(call)** Because the app
  is released publicly, prefer an LGPL build of ffmpeg if one has everything needed
  (`h264_nvenc`, `h264_amf`, `h264_qsv`, `gfxcapture`, `ddagrab`, AAC, and some CPU
  H.264 fallback); otherwise bundle a GPL build. Either way ffmpeg stays a separate
  executable, and the installer and an About screen carry its licence text, exact
  version, and a link to the matching source. Which build is used, and why, is recorded
  in `docs/decisions.md`.
- **Encoder choice (`encoder`):** at startup, run a one-second test encode with each
  candidate in order — `h264_nvenc`, `h264_amf`, `h264_qsv`, then `h264_mf` in software mode (CPU; Windows' own encoder, because the bundled LGPL ffmpeg has no `libx264`) — and
  use the first that succeeds. The result is cached and re-tested when the graphics
  driver version changes. The choice is by what works, never by the card's name.
- **Video capture:** ffmpeg captures the game's window itself using its Windows
  Graphics Capture source (`gfxcapture`), keeping frames on the graphics card through to
  the encoder where the encoder allows it. Fallback if window capture fails for a game:
  capture the monitor the game is on (`ddagrab`).
- **Audio capture (`audio`):** the Rust side captures each chosen source separately —
  the game's processes (always), every running process of each allowed application
  (Windows per-process loopback), and the selected microphone — and keeps each as its
  own track. **(call on mechanism)** Each source has a fixed slot (game, microphone,
  then one per allowed application); the app sends all slots to ffmpeg sample-aligned
  through one named pipe, and ffmpeg encodes each slot as a separate AAC track in the
  buffer. An allowed application that starts or exits mid-game is picked up within a
  few seconds (its slot is silent while it is not running). Changing the microphone
  volume applies immediately; changing which microphone or which applications are
  recorded mid-game restarts the recording and the buffer starts again. At most 6
  allowed applications. **(call)** If one source fails (microphone unplugged, an app's capture refused), the
  others continue and the UI shows which source is missing. If all audio fails,
  recording continues video-only with a warning.
- **Tracks and the mix (call on details):** a saved clip contains the video, a mix
  track first (the one every player plays), and then each source track separately,
  labelled (Game, Microphone, the application's name). On save, the mix includes every
  track. In the library, a clip shows its tracks with a tick box each; changing the
  ticks rebuilds only the mix track (video and source tracks are untouched, so it takes
  a moment, not a re-encode of the video) and the choice is remembered per clip. The
  source tracks stay in the file, so the choice can always be changed back.
- The window header shows a microphone indicator whenever the microphone is being
  recorded. **(call)**
- **Rolling buffer:** ffmpeg writes short segments (1 second each, one keyframe per
  second) to a buffer folder in the app's temp area, and the recorder deletes segments
  older than the clip length plus a margin.
- **Saving a clip:** on hotkey, wait for the current segment to close (at most ~1
  second), take the segments covering the last N seconds, and join them without
  re-encoding into an MP4 at
  `<clips folder>\<Game>\<Game> YYYY-MM-DD HH-mm-ss.mp4`. Then grab a thumbnail frame,
  add the clip to the library, and notify. Recording continues uninterrupted during a
  save.
- **Windows 10 path (call):** the app checks the Windows build at startup. Where
  Windows cannot hide its yellow capture border or capture one process's audio (builds
  before 22000, i.e. Windows 10), monitor capture (`ddagrab`) is the primary video
  method, with the foreground pause described below, and audio is whole-system
  loopback plus the selected microphone. Choosing individual applications is not
  possible there; Settings shows a plain note on those machines that clips include all
  system sound. The opening experiment must confirm the exact build numbers.
- **What "the last N seconds" means (call):** wall-clock time. With window capture,
  only the game's window is ever recorded, so alt-tabbing never leaks other windows; a
  minimised game simply shows its last frame. With the monitor fallback, buffering
  pauses whenever the game is not the foreground window, so nothing else on that monitor
  is recorded; a clip then contains only the footage from before and after the gap.
- **HDR (call):** clips are standard dynamic range. If the opening experiment shows
  ffmpeg can convert an HDR game's picture to SDR on the card cheaply, do that;
  otherwise HDR games are recorded as-is and the README says colours may look washed
  out. HDR output is not in the first version.
- **Defaults (call):** H.264, game's native resolution capped at 1440p (window capture; monitor capture records at native size), 60 fps, about
  20 Mbit/s at 1080p60; 30-second clip.
- **Failure handling:** if ffmpeg exits unexpectedly, restart it up to 3 times with
  backoff, then stop and tell the user. If the disk is full or the clips folder is
  missing at save time, tell the user straight away. The buffer keeps rolling as normal, so pressing the
  hotkey again after fixing the problem saves what is still in it. There is no
  "pending clip" that survives the game exiting. **(call)**

### 8.5 Library
- SQLite database in the app data folder. Tables: `games`, `clips` (file path, game,
  display name, created at, duration, size, thumbnail path), `tags`, `clip_tags`.
- Renaming a clip renames the file on disk and the display name together. Names are
  cleaned of characters Windows forbids; a clash gets " (2)" appended.
- Tags are free text, case-insensitive, trimmed, stored once and shared across clips.
- On startup and when the window is focused, rescan the clips folder: files that
  vanished are dropped from the library; MP4 files that appeared in a game subfolder are
  added without tags.
- Changing the clips folder in Settings asks whether to move existing clips.
- Thumbnails live in the app data folder, not beside the clips.

### 8.6 Hotkey
- Registered system-wide through Tauri's global shortcut plugin. Default Ctrl+Shift+F8 (not Alt+F10, which
  NVIDIA's overlay holds on most NVIDIA systems). If
  the chosen combination is already taken, Settings says so and keeps the old one.
- Known limit, to state in the README: a few games running in exclusive fullscreen or
  with aggressive anti-cheat can swallow global hotkeys.

### 8.7 Release (call, except that release is public)
- An NSIS installer built by Tauri, installed per user, no administrator rights needed.
- Auto-update through Tauri's updater plugin, with update files and their signatures
  hosted as GitHub Releases. The app checks on startup, asks before installing, and
  never updates while a game is being recorded.
- Code signing: none. The owner decided to ship without a code-signing certificate, so
  the installer is unsigned and Windows SmartScreen warns on install; the README says so.
- The updater needs its own signing key pair, generated once by the owner and kept out
  of the repository.
- A privacy note in the README and About screen: the only network traffic is artwork
  lookups (game name or store id) and update checks. No accounts, no telemetry.
- Owed by the owner before the first public release, none of which block the build: a
  GitHub repository for releases, the app's own licence, a test with real games, and
  test runs on an AMD card (by a volunteer after release) and on Windows 10.

## 9. Testing

- Unit tests (written first) for everything that is pure logic: launcher file parsing,
  process-to-game matching, palette extraction and contrast adjustment, ffmpeg command
  construction per encoder, encoder selection order, segment selection for a save, file
  name cleaning and clash handling, tag rules, library queries, folder rescan.
- Integration tests that run the bundled ffmpeg against a synthetic test pattern in
  place of a game window: buffer rolls, a save produces a playable MP4 of the right
  length with audio.
- A manual checklist on real hardware for: first launch, detection of a real Steam game,
  theme change, hotkey in game, clip plays, rename, tag, filter, sort. Run on NVIDIA
  here on Windows 11; the AMD run and the Windows 10 run are owed before public release.
  The Windows 10 code path can be forced on by a debug setting so it is exercised on
  this machine too.

## 10. Team and documentation

- The architect (lead) owns the design, the plan, review of every piece, and
  integration.
- Dev agents work on separate modules in parallel once the shared interfaces are fixed:
  (a) recorder, audio, encoder; (b) detect, theme; (c) library, settings, hotkey, app
  shell; (d) the UI.
- One documentation agent keeps `docs/` current: this design, a decisions log
  (`docs/decisions.md`), research notes (`docs/research/`), and the README.

## 11. Left to the builder

- Exact ffmpeg arguments, to be settled by a short experiment at the start of the build
  (window capture source options, keeping frames on the card for each encoder, segment
  format, audio/video sync through the pipe). Findings go in `docs/research/`.
- Crate choices for process listing, audio loopback, colour extraction, and SQLite.
- Visual design details of the UI within the layout above.
- Database schema details and Tauri command names.
