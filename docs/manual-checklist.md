# Manual checklist

Run before a release on a real Windows machine with a real game installed. Each line says
what to do and what must happen. The **Result** column records the last run: who, when, and
how it was checked.

Last run: 2026-12-13, by the Task 16 implementer (an automated agent that may not launch,
attach to or interact with any game, and cannot see or click the screen). Every line that
needs a real game, a microphone, a second monitor, Windows 10 or AMD/Intel hardware is
marked **NOT RUN — for the owner**. Lines marked as verified say exactly how.

Development runs can use a throwaway profile: set `OVERWORLD_DATA_DIR` to an empty folder
before starting the app (settings, library, caches, log, recording buffer and the WebView2
profile then live there, and autostart is left alone). The log is
`<data folder>\overworld.log` (`%LOCALAPPDATA%\app.overworld.clipper\overworld.log` normally).

## Start-up and setup

| # | Step | Expected | Result |
|---|------|----------|--------|
| 1 | First launch on a fresh profile | The setup screen appears (clips folder, hotkey, clip length, microphone); no errors in the log | PARTLY VERIFIED — see "Smoke runs" below: the webview's page text was read over the DevTools protocol and showed the setup screen; the log showed no errors. Clicking through setup was NOT RUN — for the owner (needs the folder picker) |
| 2 | Finish setup, quit, launch again | Setup is not shown again; the library is; the hotkey is registered (log: `save hotkey registered`) or a clear "already in use" message | PARTLY VERIFIED — smoke runs 2/2b started with a pre-written settings file marking setup complete: page text showed the Library; with `Alt+F10` the log said it is already in use by another program on this machine; with `Ctrl+Alt+Shift+F11` it said `save hotkey registered`. Completing setup through the UI: NOT RUN — for the owner |
| 3 | Launch a second instance while the first runs | The first window comes to the front; no second tray icon | NOT RUN — for the owner (needs to see the screen) |
| 4 | Tray icon: left click, Open, Save clip (idle), Quit | Window shows; Save clip while idle shows "No game is being recorded"; Quit exits and leaves no `ffmpeg.exe` | NOT RUN — for the owner (needs clicks). Exit stopping the recording is covered by the engine's `shutdown_stops_the_recording` unit test |

## Recording a game

| # | Step | Expected | Result |
|---|------|----------|--------|
| 5 | Start a Steam game | Within ~5 s the header shows `Buffering: <game>` and the colours change to the game's theme | NOT RUN — for the owner. The same path was run end to end with a test window of our own instead of a game (see "End-to-end test"): buffering ~2 s after the window appeared, first 1-s segment ~2.5 s |
| 6 | Press the hotkey in game | Overworld's save chime plays; the in-game card (N1) appears, or a (silent) notification when the card is off; the clip appears in the library and plays with sound | NOT RUN — for the owner. Saving through the same engine call the hotkey uses was run in the end-to-end test (clip written, added to the library) |
| 7 | Change the clip length (e.g. 30 → 60 s) while a game runs, wait 60 s, save | The clip is ~60 s long | NOT RUN — for the owner. The wiring (`Recorder::set_clip_seconds` on change) is covered by the unit test `clip_length_applies_at_once_and_audio_goes_to_the_recorder` |
| 8 | Change frame rate, maximum height or picture quality while a game runs (see Q8) | The recording restarts at once with the new settings; the toast "Recording restarted with the new settings. The buffer starts again from now." shows | NOT RUN — for the owner. Covered by the engine unit tests `each_video_setting_restarts_a_running_recording_at_once`, `other_setting_changes_do_not_restart`, `several_changes_saved_together_restart_once` |
| 9 | Alt-tab to other windows during recording, then save | Other windows never appear in the clip (window capture) | NOT RUN — for the owner |
| 10 | Resize the game window (or change its resolution) mid-recording, then save across the change (Review Focus 3) | Recording continues; the clip plays across the change | NOT RUN — for the owner |
| 11 | Quit the game | Header returns to `Idle`, the default theme returns, no `ffmpeg.exe` is left | NOT RUN — for the owner with a game. With the test window: idle 1.2–1.4 s after the window closed, default theme emitted, both ffmpeg processes gone (end-to-end test) |
| 12 | A game window that stays static (paused menu) for a while, then save | Known limit: window capture delivers no frames while the picture does not change; the clip ends where the picture stopped | NOT RUN — for the owner (the test window animates continuously by design) |
| 13 | Exclusive-fullscreen game | Recording works; the hotkey still saves (some games swallow hotkeys) | NOT RUN — for the owner |
| 14a | Press the hotkey in a full-screen game | **Do you hear the save sound in game? Does the toast appear** (on screen, or only later in the notification centre)? Note both answers; the sound is the one that must work | NOT RUN — for the owner |
| 14b | In Settings untick "Play a sound when a clip is saved", save again | No sound; the clip is saved | NOT RUN — for the owner |
| 14c | **Pull the plug on recording** while a game runs: in Task Manager end every `ffmpeg.exe` each time one appears, until none comes back (about 10 times over half a minute: Overworld retries after 1, 2 and 4 s, then once more with the CPU encoder) | **Is a failure reported?** One "Recording stopped" notification with the reason; the header shows it; the log says `retrying with the CPU encoder` first if the encoder was a hardware one. Then press the hotkey after 15 s: "Recording has stopped — nothing new to save: …" with the failure sound, and the message also at the top of the Overworld window | NOT RUN — for the owner. Covered by unit tests (`a_failure_is_reported_once_while_it_lasts_and_again_after_a_recovery`, `a_stopped_recorder_refuses_only_old_footage`) and the ignored recorder test `a_failing_hardware_encoder_falls_back_to_cpu_for_the_rest_of_the_run` |
| 14d | Before finishing setup on a fresh profile, choose **Save clip** in the tray | "Finish setup first"; nothing is recorded while setup is open, even with a game running | NOT RUN — for the owner. Covered by engine unit tests |
| 14 | Watch for a yellow capture border around the game window, or a capture permission prompt | No prompt. Border: unknown (ffmpeg's `display_border` is off by default; whether Windows honours that for an unpackaged app is unverified) | NOT RUN — for the owner. The end-to-end test recorded without any prompt blocking it (segments arrived ~0.4 s after start); whether a border was drawn could not be seen |

## Audio

| # | Step | Expected | Result |
|---|------|----------|--------|
| 15 | With a microphone selected, talk during a game, save | Speech is audible in the clip; the header shows the microphone indicator | NOT RUN — for the owner (needs a microphone) |
| 16 | Allow a voice-chat or music app; have a browser play a video (not allowed) | The allowed app's sound is in the clip; the browser's is not | NOT RUN — for the owner |
| 16a | In Settings, Audio, check the application list while a music player plays and a voice-chat app is open | Both are listed without typing; the music player is marked "playing" and listed first; a paused player stays listed; the list updates within a few seconds when a program starts | NOT RUN — for the owner |
| 16b | Tick one app (for example a voice-chat app) and leave another one playing music unticked; record a game and save | The ticked app's sound is in its own track and the mix; the unticked music is in no track at all. In the app's player, untick the ticked app's track: exactly that sound disappears, nothing else changes and nothing sounds doubled | NOT RUN — for the owner |
| 16c | While a program that is not a game (for example an overlay tool) is detected, click **Don't record this** in the header and confirm | Recording stops within a few seconds; the header returns to Idle (or to another running game); Settings lists the program under Ignored executables; removing it there makes it detectable again | NOT RUN — for the owner |
| 16d | Type a program name without `.exe` under Ignored executables | It is stored and shown as `<name>.exe`; an invalid entry such as `.exe` shows an error next to the field | NOT RUN — for the owner (covered by UI and unit tests) |
| 17 | Allow a new app mid-game | The buffer restarts once; the next clip includes the app | NOT RUN — for the owner |
| 18 | Open a saved clip in VLC (or another player) | Track 1 is the mix (default), then one labelled track per source (`Game`, `Microphone`, app names) | PARTLY VERIFIED — in the end-to-end test the clip's streams were read with the pinned FFmpeg build: video h264, audio 0 `Mix` (default), audio 1 `Game`. Checking in VLC: NOT RUN — for the owner |
| 19 | In the app's player untick `Microphone`, then tick it again | Voice gone, then back; position and pause state kept | NOT RUN — for the owner (needs a clip with a microphone and the screen). The reload with a cache-busting URL is covered by the UI test `loads the rewritten file under a new URL after every mix change` |
| 20 | Unplug the microphone mid-game | `Missing: Microphone` chip; clips still save | NOT RUN — for the owner |
| 21 | A game with no sound for part of the clip | The clip keeps audio and video in sync | PARTLY VERIFIED — the end-to-end test window plays no sound: the `Game` track was recorded as silence for the whole clip, duration matching the video. With a real game: NOT RUN — for the owner |
| 21a | Record a game, save a clip (A). In the Windows volume mixer turn **the game's own slider** down to 50 %, wait a few seconds, save another clip (B). Then mute the game there | A and B sound equally loud (the `Game` track; ±1 dB by ear or with a loudness meter). While muted the header shows `<game> is muted in the Windows volume mixer`, and the chip goes when it is unmuted. Log: `audio level Game (pid …)` lines with `sessions [100 %]` then `sessions [50 %]`, `mixer compensation +6.0 dB`, then `MUTED` | NOT RUN — for the owner. Measured with a test tone through the app's own capture (`audio::fulllevel_tests`, see the implementer reports): 50 % and 25 % sliders recorded within ±0.5 dB of 100 % in process-tree mode. In System mode (whole desktop, Windows 10) the slider is undone only when every playing program is turned down: with another program playing at 100 % nothing is added (by design, review I2) |
| 21b | Turn **Whole desktop** on, play something (a video or a game), save a clip (A) at master volume 100 %; set the Windows master volume to 50 %, wait a few seconds, save another (B); put the volume back | A and B equally loud. Log: `audio level System sound (endpoint loopback)` with `master 50 % (-10.5 dB)` and `master compensation +10.5 dB` | NOT RUN — for the owner. Measured with the test tone: master 50 % and 25 % recorded within ±0.5 dB of 100 % |
| 21c | **On a 5.1 / 7.1 output device or a virtual-surround headset** (the owner's tester or the reporting user). (1) With Settings, Audio, **Record surround devices channel by channel (experimental)** off (the default): record a game with dialogue, save clip A. (2) Switch it on (the recording restarts), save clip B of the same scene. Compare both with what was heard and with a Medal clip | (1) Recorded as 1.1.3: log at the start `output "<device>" 8 ch (mask 0x63f) …` (or 6 ch, 0x3f / 0x60f) and `capture requested stereo, granted stereo (Windows mixes the device's 8 channels down); surround channel by channel off`; no `audio channels` lines. (2) `capture requested 8 ch (mask 0x63f), granted 8 ch: mixed down to stereo by Overworld (LFE dropped, 9.9 dB headroom); surround channel by channel on`, then 5 `audio channels` lines in the first 10 s (each channel's peak and RMS) and one a minute after. B is not distorted and about 3 dB louder than A before normalisation; with normalisation on both mixes end near −23 LUFS. Send the log either way. A warning `not plausible` means the surround path does not work on this device: note it, switch the setting off. A note (not a warning) `only the front left and right channels carry sound so far` is expected for a stereo game; with a game that plays in surround it means Windows delivered stereo in the surround layout: compare B with A and note which sounds right. If the log says `2 ch` and `spatial sound on`, the headset uses Windows spatial sound and the setting changes nothing | NOT RUN — no surround device on the development PC. Default path: 1.1.3's stereo request, checked on this PC's stereo device (`audio::fulllevel_tests`, layout test). Surround path: the mix-down (with its headroom, worst case exactly full scale), the per-channel meter and its checks are covered by unit tests on synthetic 5.1/7.1 buffers only |
| 21d | **What to read in the log** for a "clips are too quiet" report: find the `audio level` lines at the recording's start | The line names the output device and its channels and rate, spatial sound on/off, the master volume, each captured program's mixer slider(s) (for `System sound`: every program on the device), the capture layout requested and granted and who mixed down (`capture requested … granted …; surround channel by channel on/off`), and the gains added (`mixer compensation`, `master compensation`). README, Troubleshooting, "Clips are quieter than what I hear" explains each part | NOT RUN — for the owner |

## Library

| # | Step | Expected | Result |
|---|------|----------|--------|
| 22 | Rename a clip, tag it, filter by the tag, sort by each key | All work; the file is renamed on disk | NOT RUN — for the owner (needs clicks; covered by UI and library unit tests) |
| 23 | Delete a clip | The confirmation says it goes to the Recycle Bin if the drive has one; it does | NOT RUN — for the owner |
| 23a | Right-click a clip card; also select a card with Tab and press the Menu key (or Shift+F10); also click its ⋯ button | Overworld's own menu (Play, Rename, Edit tags, Show in folder, Delete) opens inside the window; arrows and Enter choose; Escape or a click elsewhere closes it; "Show in folder" opens Explorer with the file selected. Right-click anywhere else shows no Back/Reload/Inspect menu; right-click in a text field still offers copy and paste | NOT RUN — for the owner (covered by UI tests) |
| 23b | Delete a clip from the card's Delete button, from the player's Delete button, and with the Delete key on a selected card | Each asks for confirmation first; the clip goes to the Recycle Bin | NOT RUN — for the owner (covered by UI tests) |
| 24 | Clips folder on a drive that is unplugged or full at save time (Review Focus 2) | Failure notification; recording continues; the next save works once fixed | NOT RUN — for the owner |
| 25 | Move the clips folder (with and without moving files) | Clips follow; the library points at the new files |
| 25a | Change the clips folder with **Don't move**, restart Overworld, play an old clip | It plays (it does not show a blank player) | NOT RUN — for the owner. The folder list is unit-tested (`playable_folders_are_the_existing_parents_of_the_clips_game_folders`) | NOT RUN — for the owner |

## Interface (UI refresh, 2026-12-13)

The layout was checked in a browser harness with mocked app calls (screenshots at 1280×800,
1920×1080 and 960×600). Text contrast over a very bright and a very dark artwork was measured
there (every enabled text run at WCAG AA). What needs the real window is listed here.

| # | Step | Expected | Result |
|---|------|----------|--------|
| U1 | Drag the window by its title bar; double-click the title bar; drag it to the top edge and to a side edge; press Win+Left/Right/Up | It moves; double-click maximises and restores; edge drags snap (full screen, half screen); Win+arrows snap | NOT RUN — for the owner |
| U2 | Resize the window from each edge and corner; check the outline | Every edge and corner resizes (down to 900×600); the window has the Windows 11 shadow, border and rounded corners | NOT RUN — for the owner |
| U2a | Maximise the window (button or double-click), on the main monitor and on a second monitor if there is one | The maximised frameless window fills the work area: it does not cover the taskbar, and no edge (title bar, sidebar, scrollbars, right or bottom edge) is cut off | NOT RUN — for the owner |
| U3 | Title bar buttons: minimise, maximise (icon changes to restore), restore, close; then Open from the tray | Each does what it says; close hides the window to the tray (the app keeps recording), it does not quit; Tab reaches the buttons with a visible focus ring and each shows its name on hover | NOT RUN — for the owner |
| U4 | Start a game with artwork while the window is open; quit it; start another | The header and the blurred backdrop fade to the game's colours and artwork (about 0.7 s), and back to the default when it exits; no flash | NOT RUN — for the owner |
| U5 | Hover a clip thumbnail for half a second; move the pointer across it; leave; hover another; hide the window to the tray while a preview plays | A silent preview starts and follows the pointer; it stops on leaving; only one plays at a time; hiding the window stops it. With Windows "Animation effects" off, no preview starts | NOT RUN — for the owner |
| U6 | Press **Save clip** in the header during a game, and while idle; also press the hotkey during a game with the window open | A clip saves exactly as with the hotkey; a "Clip saved" message appears at the lower right and fades after a few seconds; a failed save shows "Clip not saved" there until dismissed; idle, the button is greyed out with a tooltip | NOT RUN — for the owner |
| U7 | With a bright game artwork (snow, desert, a white logo) and a dark one, read the header, the sidebar counts, card dates and Settings notes | All text is easy to read; the logo or game name in the header is legible | NOT RUN — for the owner (measured in the harness; see above) |
| U8 | In the player, switch a track off and on, also several times quickly | The video keeps its size and last picture with "Updating mix…" shown; afterwards it continues from the same point in the same paused/playing state; the final mix matches the last switch positions | NOT RUN — for the owner (covered by UI tests) |

## Owner test 2 (2026-12-13)

Checked in unit tests and the browser harness (screenshots in
`.superpowers/sdd/2026-12-12-overworld-clipper/owner-test-2-shots/`). The app was not started
in this round. Development runs can add `OVERWORLD_NO_DETECTION=1` (no detection, no
recording) and, in a debug build, `OVERWORLD_DEBUG_NOTICE=1` (sample cards on the main monitor).

| # | Step | Expected | Result |
|---|------|----------|--------|
| N1 | Save (hotkey, tray and header button) during a windowed or borderless game | A "Clip saved" card with the game's artwork, name and clip length appears at the top left of the game's screen in the game's colours, slides in, stays ~4 s, slides out; no Windows notification for that save | PARTLY VERIFIED — real desktop, debug build with detection off and sample cards (2026-12-13): the card renders with transparent corners at (20,20) 400×140 on the 100 % primary monitor and is hidden again after 4.3 s; with a real game and real saves: NOT RUN — for the owner |
| N2 | While the card shows: keep playing, click where the card is, press Alt+Tab | The game keeps the focus and keyboard/mouse input (no flicker, no minimise); the click reaches the game; the card is not in the Alt-Tab list or the taskbar | PARTLY VERIFIED — real desktop with own test windows: the foreground window was the same before and after each show; a real click at the card reached the window beneath; extended styles include no-activate, tool window (not in Alt-Tab), topmost, transparent, layered; with a game: NOT RUN — for the owner |
| N3 | Save twice within two seconds | One card, updated, stays ~4 s after the second save | PARTLY VERIFIED — real desktop: a second sample 2 s after the first was confirmed by the page and kept the window up until 4.3 s after it (6.4 s in all); with real saves: NOT RUN — for the owner |
| N4 | Save a clip, then open it (and, with `forceLegacyCapture` on, a monitor-capture clip) | The card does not appear anywhere in the clip | PARTLY VERIFIED — real desktop: display affinity 0x11 (exclude from capture), and a screen grab of the card's rectangle shows only the window beneath; in a real clip: NOT RUN — for the owner |
| N5 | Game on a second monitor, and at 125 %/150 % display scaling | The card appears at the top left of the game's monitor, the right size and sharp | PARTLY VERIFIED — real desktop: placed at (-1900,20) on the 100 % second monitor for a window there; 125/150 %: unit tests only; NOT RUN — for the owner |
| N6 | A game set to **exclusive full screen** in its video settings: save | The sound plays. Note whether the card is seen (it is seen if Windows composites the game; not seen if the game really owns the screen). No Windows notification for that save. The log line for the save ends with `notice: in-game card (Windows state: …)`; note the state | NOT RUN — for the owner |
| N6b | The same game in **borderless** (windowed full screen): save | The card shows at the top left of the game's screen; the sound plays; no Windows notification; the log line names the state (`busy`, `d3d-fullscreen` or `accepts`) | NOT RUN — for the owner |
| N6c | In both modes of N6/N6b, while the card appears: keep playing, then press Alt+Tab and come back | The game keeps the focus and keyboard/mouse input when the card appears; it does not minimise, flicker, change resolution or leave full screen; Alt+Tab works as without Overworld and the card is not in its list. If a game reacts badly, turning off "Show a notification over the game…" must stop it (saves then get a Windows notification) | NOT RUN — for the owner |
| N7 | Turn off "Show a notification over the game when a clip is saved"; save; also save with no game running | No card; the Windows notification as before | NOT RUN — for the owner |
| N8 | Make a save fail during a game (for example unplug the clips drive) | A "Clip not saved" card with the reason, in the warning style | NOT RUN — for the owner |
| N9 | Listen to the save sounds | Saved: a short, bright two-note rising chime, not harsh; failed: a lower falling pair; neither is a Windows sound; "Play a sound…" off silences both | NOT RUN — for the owner (files: `src-tauri/sounds/saved.wav`, `failed.wav`) |
| N10 | While a game runs, pick another game in the sidebar and open one of its clips; then quit the game | The theme stays the running game's while it runs; after it quits, the picked game's theme fades in; starting a game switches to its theme at once | PARTLY VERIFIED — UI tests and harness shot `02-theme-lock-running-game-keeps-theme.png`; with a real game: NOT RUN — for the owner |
| N11 | Look at the sidebar game tiles and the small game badge on clip cards | Games with artwork show it cropped to the tile; others show their initials | PARTLY VERIFIED — harness shots; in the installed app (asset protocol): NOT RUN — for the owner |
| N12 | Library: in **Filter by tag** type part of a tag; pick a suggestion with the mouse, and with the arrow keys and Enter; clear the field; press Enter on text that is no tag | The list narrows while typing; a picked suggestion becomes a filter chip at once; clearing restores the list; Enter on unknown text does nothing else | PARTLY VERIFIED — UI tests; the real datalist pick in WebView2: NOT RUN — for the owner |
| N13 | In the player, click the empty background beside the video and below the panels; drag from the video's scrubber out onto the background; click the background while the delete confirmation is open | A plain click returns to the library; the drag does not; with the confirmation open the click only closes the confirmation | PARTLY VERIFIED — UI tests; in the real window: NOT RUN — for the owner |

## Microphone effects and test (2026-12-13)

Checked with unit tests on synthetic signals, the browser harness (screenshots in
`.superpowers/sdd/2026-12-12-overworld-clipper/mic-shots/`) and one ignored test that opened the
real default microphone and output while playing silence. Nothing was heard. In fix round 1 a
debug build ran with a temporary data folder, detection off and the test's playback forced
silent (`OVERWORLD_MIC_TEST_SILENT=1`), driven over WebView2's DevTools protocol (results in M1,
M5, M7). Use headphones for M1–M4.

| # | Step | Expected | Result |
|---|------|----------|--------|
| M1 | Settings → Audio, pick your microphone, press **Test microphone** and speak for the full 2 minutes, once with a game running | You hear yourself in the headphones without crackle or dropouts; the bar moves with your voice, with a peak tick and the dB value; "Use headphones to avoid feedback." shows | PARTLY VERIFIED — debug app, silent playback: `mic-level` arrives at 25 a second in the real page and the meter moves (shot `real-app-testing.png`); playout simulated without underruns at +-0.5 % drift and 9 ms late wake-ups; hearing yourself, crackle over 2 minutes: NOT RUN — for the owner |
| M2 | During the test, judge the delay between speaking and hearing | Short enough not to be distracting (designed for 50–80 ms, about 10 ms of it from suppression) | NOT RUN — for the owner |
| M3 | During the test, with a fan, hum or keyboard noise, switch **Noise suppression** on and off | With it on the noise drops clearly and the voice stays natural; switching makes no click (a tiny 10 ms repeat or skip of your voice is expected) | PARTLY VERIFIED — synthetic noise drops 14–43 dB in unit tests; by ear: NOT RUN — for the owner |
| M4 | Switch **Noise gate** on, then move **Gate threshold** while silent and while speaking | A white marker on the bar follows the slider, and "Gate open"/"Gate closed" follows it during the drag; "Gate closed" while silent (your voice is not heard, the bar dims), "Gate open" while speaking above the marker; no clicks or chopped word starts | PARTLY VERIFIED — gate unit tests (attack, hold, hysteresis, no jumps); harness shots `mic-test-running-gate-*.png`; by ear: NOT RUN — for the owner |
| M5 | Start the test, then: open another Settings section; start it again and open the Library; start it again and minimise; start it again and close the window to the tray; start it again and reload the page (Ctrl+R) | Each time the test stops at once (no sound continues); back in Audio the button reads "Test microphone" | VERIFIED in the debug app (silent playback) for another section, a page reload, minimise and close to tray: each logged "ended: Stopped" and the button went back to "Test microphone"; leaving Settings for the Library: UI tests only |
| M6 | Start the test and wait two minutes | It stops by itself and says "The test stopped after 2 minutes." | PARTLY VERIFIED — unit test with a short limit; NOT RUN — for the owner |
| M7 | Start the test and unplug a USB microphone; also try with a microphone another program holds exclusively | The test stops and the reason shows in the Audio section | PARTLY VERIFIED — debug app: a saved microphone that is not connected shows "The microphone is not connected." inline (shot `real-app-error.png`); unit tests and harness shot `mic-test-error-1280.png`; unplugging and an exclusive holder: NOT RUN — for the owner |
| M8 | With a game recording, turn on suppression and the gate, talk with pauses, save a clip | The clip's Microphone track has the noise removed and is silent in the pauses; the Game track has no trace of the microphone test if one ran during the game | NOT RUN — for the owner |
| M9 | With a game recording, start the microphone test, then stop it | The recording keeps going (header still "Buffering", microphone symbol still shown); a clip saved afterwards has a normal Microphone track | NOT RUN — for the owner (the test opens its own capture; the recorder's stream is not touched by design) |
| M10 | Switch on, as an allowed app, the program you started Overworld from (for example the Steam client, if you start Overworld through it); start a game, then the microphone test | Playback is muted with the note "Playback is muted while a recording could capture it…"; the meter still moves. Switch the app off again afterwards | NOT RUN — for the owner |

## Smaller clips and live video settings (2026-12-13)

Compare against the previous installed version (keep one of its clips of each scene). The file
size is in the library card; `ffmpeg -i clip.mp4` prints the bitrate.

| # | Step | Expected | Result |
|---|------|----------|--------|
| Q1 | At Medium, record the same ~60 s of a **calm** scene (menu, slow walk, HUD) with the old and the new version; save both | The new clip is smaller, typically 15–35 % (on a very busy scene about the same size) | PARTLY VERIFIED — the pinned FFmpeg build with NVENC on a synthetic easy scene through the real arguments, segments and join: 37 % smaller (unit test `bundled_nvenc_quality_mode_joins_plays_and_is_no_larger_than_constant_bitrate`); a real game: NOT RUN — for the owner |
| Q2 | The same with a **busy** scene (foliage, particles, fast motion, film grain) | About the same size as before (at the cap); not noticeably larger | PARTLY VERIFIED — synthetic full-screen noise: +0.8 % (both modes saturate at the cap; see decisions.md); a real game: NOT RUN — for the owner |
| Q3 | Play the old and the new clips of Q1/Q2 side by side in the app, also at Low and High | No visible loss of detail in the new clips | NOT RUN — for the owner (research: equal VMAF within 0.35 points) |
| Q4 | Frame-time overlay in a demanding game for ~5 min each: recording off, old version, new version | Game frame times are the same with the old and the new version | NOT RUN — for the owner (research: no measurable encoder cost) |
| Q5 | Look at the log after the first start of the new version | `encoder chosen: h264_nvenc (direct path, Quality rate control)`; if the GPU rejects the quality mode, `encoder h264_nvenc on the direct path failed in its quality mode (trying constant bitrate next)` then `encoder chosen: h264_nvenc (direct path, Constant rate control)` | NOT RUN — for the owner |
| Q6 | **AMD (untested on hardware):** start the new version on an AMD GPU, record and save | The log shows `h264_amf with Quality rate control` (or the quality mode rejected, then constant bitrate); the clip plays. **Calibrate:** record the same few seconds at Low / Medium / High (QVBR 32 / 28 / 23) and with the old version (constant bitrate). Confirm **High > Medium > Low in both file size and visible detail**. If the order is inverted (High is the smallest or blurriest), report the three file sizes and a note on which looked sharpest: the level scale then runs the other way and must be reversed for AMD. If `qvbr` is rejected, note the log lines (`-rc hqvbr` is the alternative to try) | NOT RUN — for the AMD tester |
| Q7 | **Intel (untested on hardware):** the same on an Intel GPU | Unchanged from the old version: QSV keeps constant bitrate (`with Constant rate control`) | NOT RUN — for an Intel tester |
| Q8 | While a game is recorded, change the frame rate (60 → 30), then the maximum height (e.g. 1440 → 720), each time wait ~10 s and save; also change two of them at once | Each change shows the toast once (two changed at once: one toast) and the header returns to `Buffering`; each clip starts after the change and has the new frame rate / height (`ffmpeg -i clip.mp4`: `30 fps`, `…x720`); the game keeps running smoothly | NOT RUN — for the owner. Engine unit tests and the FFmpeg test `a_save_in_progress_finishes_on_the_old_footage_when_video_settings_restart_the_recording` cover the restart and a save that was running |
| Q9 | Press the save hotkey and change the frame rate within a second | The clip is saved (with the footage from before the change) and the recording restarts | NOT RUN — for the owner (covered by the FFmpeg test above) |

## AMD encoder paths and save log (after 1.1.2)

| # | Step | Expected | Result |
|---|------|----------|--------|
| A1 | **AMD machine:** first start of the new version, then open `overworld.log` | One line `encoder chosen: h264_amf (<path> path, <mode> rate control)`, where `<path>` is `direct`, `GPU conversion` or `download`. Lines `encoder h264_amf on the … path failed in …` before it name each path that failed in the test encode, with the encoder's own error line kept | NOT RUN — for the AMD tester |
| A2 | Start a game, wait 15 s, save | A clip that plays. If the log shows `video with h264_amf on the direct path encoded nothing 2 times in a row … trying h264_amf on the GPU conversion path` (and so on), the step happened within about 5–10 s of the game start, not 40 s; then `… works where the earlier path encoded nothing` and `remembered h264_amf (… path, …) for this graphics driver` | NOT RUN — for the AMD tester |
| A3 | Quit Overworld, start it again, start the game | No probe runs (`encoder chosen:` shows the remembered path at once) and no `encoded nothing` lines: recording starts first time | NOT RUN — for the AMD tester |
| A4 | If the path is `GPU conversion` or `download`: compare a clip's colours with the game (and with a CPU-encoder clip if available) | Same colours and brightness (BT.709 limited range); no washed-out or crushed blacks | NOT RUN — for the AMD tester |
| A5 | Any machine: save a clip and take a screenshot | One info line each, e.g. `clip saved (<game>, 30.0 s); sound: started (Windows system sounds); notice: in-game card`. If the sound is not heard although the line says `started`, check **System sounds** in the Windows volume mixer (volume, mute, output device) | NOT RUN — for the owner |
| A6 | NVIDIA machine: first start of the new version | `encoder chosen: h264_nvenc (direct path, Quality rate control)`; recording as before | NOT RUN — for the owner |

## Clip editor (2026-12-14)

The integration run (debug app, temporary profile and synthetic sample clips with a flash and a
beep each second; details in `docs/work-log.md`) checked these by measurement. What only a
person can judge is left for the owner.

| # | Step | Expected | Result |
|---|------|----------|--------|
| E1 | Open a real game clip in the editor (**Edit** in the player and in the clip menu); play it at 1×, then set a segment to 0.25×, 0.5×, 2× and 4× and play across the boundaries | Sound and picture stay together by ear and eye at every speed (a gunshot or a footstep against its picture); every track is heard; the speed changes at the cut without a jump | PARTLY VERIFIED — sample clips, audio element vs video time during playback: 1× mean −2 ms (p95 23 ms); 0.25× −20 ms of real time; 0.5× +16 ms; 2× ±23 ms; 4× ±30 ms (p95 about 45 ms of real time at 2×); each track's analyser showed its tone at its level. By ear and eye on a real clip: NOT RUN — for the owner |
| E2 | Add two zoom keyframes (1× and 2–4×, a few seconds apart) on a real clip; play the stretch, then export and play the result | The zoom moves smoothly in the preview and in the exported clip, without steps or a jump at either keyframe | PARTLY VERIFIED — preview scale sampled each frame rose linearly from 1 to 4 with no jumps (frame time p95 8 ms); the export's zoomed frame was checked. Smoothness by eye: NOT RUN — for the owner |
| E3 | While a game is recorded, export an edit of an older clip | The game keeps running smoothly and the recording continues (header still "Buffering"); the export finishes; a clip saved meanwhile is complete | NOT RUN — for the owner (no game may be run by the agent) |
| E4 | Export an edit with **Replace the original** | The clip keeps its place, tags and game; the player and the card show the new content and thumbnail at once; the old file is in the Recycle Bin; reopening the editor shows no draft | VERIFIED in the debug app on a sample clip (id and tag kept, 10 s result played, old file in the Recycle Bin, draft gone, thumbnail refreshed); on a real clip: NOT RUN — for the owner |
| E5 | Edit a clip, press **Back**; open it again; quit Overworld from the tray and start it again; open it again; then **Discard changes** | "Edit saved as a draft" appears after Back; the draft is restored each time ("Draft restored"); Discard asks, then the clip is as recorded | VERIFIED in the debug app (toast, restore after a restart, Discard with confirmation, undo afterwards); with a real clip: NOT RUN — for the owner |
| E6 | Start an export and press **Cancel** at once, and once halfway | "Export cancelled. Nothing was changed."; no new clip; the original untouched | VERIFIED in the debug app (both; the immediate cancel needed a fix, see the work log) |
| E7 | After a replacing export (E4), open the same clip in the editor again, then go back to the library and rest the pointer on its card | The editor's preview plays the new (edited) video, matching its new length and waveforms; the card's hover preview shows the new video too, never the pre-edit picture | NOT RUN — for the owner (the URLs now carry the file's size and length; checked by unit tests only) |
| H1 | In Settings, click the hotkey field (it records), then switch to another program with Alt+Tab or a click and press the save hotkey there; come back and leave Settings | While the field records, the hotkey does not save a clip (it is free); after leaving the field or Settings it saves again | PARTLY VERIFIED — while recording, `RegisterHotKey` for the same keys from another process succeeded (suspended); after leaving Settings it failed (held by Overworld again). Switching programs while recording and pressing it in a game: NOT RUN — for the owner |
| H2 | In Settings, click the hotkey field and press a mouse thumb button; start a real game (windowed, borderless, then exclusive fullscreen) and press that button in it | The field shows "Mouse 4 (back thumb button)" (or Mouse 5); in every mode the save chime plays and a clip is saved; the log says `save hotkey pressed (mouse button)` | NOT RUN — for the owner. Covered only by unit tests with fakes and by the ignored test `real_watcher_reports_one_synthetic_thumb_button_press` (one synthetic Mouse4 press through `SendInput`, received through Raw Input while another process was in front; run 2026-12-14). The debug-app end-to-end run was NOT done (the installed app was running) |
| H3 | Set `Ctrl+Mouse5` (hold Ctrl, press the forward thumb button in the field); in a game press Mouse 5 alone, then Ctrl+Mouse 5. Then set `Mouse4` and press it while holding Shift (sprint) | Mouse 5 alone saves nothing; Ctrl+Mouse 5 saves once per press; Mouse 4 with Shift held saves | NOT RUN — for the owner (the rules are unit-tested) |
| H4 | With a thumb button as the hotkey, use it in the game for what it normally does (and in a browser, Back) | The button still does its normal job in the game and the browser, and also saves a clip | NOT RUN — for the owner |
| H5 | With a thumb button as the hotkey, set a key combination again in Settings | The key combination saves clips; the thumb button no longer does (the log has no `save hotkey pressed (mouse button)`) | NOT RUN — for the owner. Switching is covered only by unit tests with fakes; the debug-app end-to-end run was NOT done |

## Whole desktop (2026-12-14, 1.1.0)

Engine behaviour (switching, attribution, screen fallback) is covered by the unit tests in
`src-tauri/src/engine/tests/desktop.rs`; the ignored test
`e2e_desktop_capture_records_the_screen_and_games_change_only_the_attribution` recorded the
primary screen with the real ddagrab capture and system sound (run 2026-12-14). The app itself
was NOT run (the installed app was running).

| # | Step | Expected | Result |
|---|------|----------|--------|
| D1 | With no game running, switch on **Whole desktop** in the header; wait ~10 s, move the pointer, play a sound, press the hotkey | Header: "Now recording", title **Desktop**, the status pill says Desktop; the clip shows the whole screen at its native size with the pointer, the sound is in it; it is filed under **Desktop** (its own sidebar tile with a screen icon, folder `Desktop`) | PARTLY VERIFIED — the e2e test above: native size, `System sound` track, clip in `Desktop`. Pointer, header and sidebar by eye: NOT RUN — for the owner |
| D2 | With Whole desktop on, start a real game, play ~30 s, save; quit the game, save again | No "Recording restarted" toast at the game's start or stop; the title and colours follow the game, then go back to Desktop; the first clip is filed under the game and runs across the game's start without a break, the second under Desktop | PARTLY VERIFIED — the e2e test with a fake game event (no restart, filed under the game, then Desktop). With a real game: NOT RUN — for the owner |
| D3 | **Two monitors:** with Whole desktop on, open the screen picker, choose the other screen, save after ~10 s | The picker lists "Display 1 — W × H (primary)" and "Display 2 — W × H"; the "Recording restarted" toast shows once; the clip shows the chosen screen | NOT RUN — for the owner (needs two monitors) |
| D4 | **Two monitors:** with the second screen chosen, unplug it (or switch it off so Windows drops it); wait ~10 s; plug it back in | Within a few seconds of unplugging: the chip "Chosen screen not connected: recording the primary" and a restart toast; the primary is recorded. Plugged back: the chosen screen is recorded again (another toast), the chip goes away; Settings still has the screen | NOT RUN — for the owner. Covered by the unit test `an_unplugged_screen_falls_back_to_the_primary_and_comes_back_when_plugged_in` |
| D5 | Switch Whole desktop off while a game runs, then while none runs | With a game: the toast, then the game's window is recorded as before (no pointer, other windows not in the clip). Without: the header returns to "No game running" | NOT RUN — for the owner (engine unit tests cover both) |
| D6 | **Exclusive fullscreen:** with Whole desktop on, play a game in exclusive full screen for a few minutes, alt-tab out and back, save | Recording continues or recovers by itself (the log may show `video ffmpeg exited` and a restart); the clip has the game | NOT RUN — for the owner |
| D7 | **HDR:** with HDR on in Windows, record the desktop and a game in Whole desktop mode | Note how the colours look (8-bit SDR is recorded; washed out or clipped colours are a known limit) | NOT RUN — for the owner (needs an HDR screen) |
| D8 | Play a protected video (a streaming service in a browser) with Whole desktop on, save | The video area is black in the clip (known limit); the rest of the screen is recorded | NOT RUN — for the owner |
| D9 | With an application ticked under Audio and Whole desktop on | The header shows "No separate app tracks"; the app's sound is in the single desktop sound track | NOT RUN — for the owner (UI test covers the chip) |
| D10 | Quit Overworld with Whole desktop on and start it again | Whole desktop is still on and recording starts by itself once the encoder is ready, with no game | NOT RUN — for the owner (setting round-trip unit-tested) |
| D11 | With Whole desktop on and no game running, click **Update now** when an update is offered; then try again while a game is detected | Without a game the update installs at once (the desktop recording stops for it and comes back after the restart); with a game it waits like during any game ("Will install when recording stops") | NOT RUN — for the owner (unit test `a_desktop_recording_without_a_game_does_not_keep_an_update_or_ffmpeg_switch_waiting`) |
| D12 | With Whole desktop on and no game running, switch FFmpeg in Settings (the standard download, or a file of your own) | The switch goes through without waiting; the desktop recording stops for it and starts again by itself afterwards (a "Recording restarted" notice at most once); a clip saved a few seconds later plays | NOT RUN — for the owner (engine unit tests) |
| D13 | With Whole desktop on, end the `ffmpeg.exe` processes in Task Manager each time they appear, about 10 times over half a minute; then stop and wait | One "Recording stopped" notice, not one per try; the recording comes back by itself within a few minutes once nothing ends it any more; with the switch off nothing restarts | NOT RUN — for the owner (unit tests of `engine/revive.rs` and the engine) |

## Quick trim (2026-12-14)

Design: `docs/superpowers/specs/2026-12-14-desktop-trim-screenshot-design.md`, section 2.
The agent could not run the app (the installed Overworld was running), so nothing below was
seen in the app. Covered by unit tests, FFmpeg tests on synthetic clips (`trim::tests::ffmpeg`,
ignored by default) and headless Chromium opening and seeking trimmed sample files.

| # | Step | Expected | Result |
|---|------|----------|--------|
| T1 | Open a real game clip; play, pause (button, Space, click on the video), drag the timeline, change and mute the volume, go full screen (button and double-click) and leave it with Escape | Everything the old browser controls did still works; the bar looks right over the game's theme; in full screen the bar stays under the video | NOT RUN — for the owner |
| T2 | Drag the start handle to about 0:05 and the end handle to about 0:15 on a 30 s clip; then use Tab and the arrow keys (and Shift) on each handle | The video shows the frame under a dragged handle; "Trim to 0:10" and Reset appear; play starts at the left handle and stops at the right one; the handles stay 1 s apart | NOT RUN — for the owner (component tests only) |
| T3 | Press **Trim to …** | "Trimming…" briefly; the clip loads from its start, the handles are back at the ends; Length, size, thumbnail and the card's hover preview show the new clip; name, tags, game, date and place in the library are unchanged; it starts at most about 1 s before the chosen start and ends where chosen; every audio track and the mix are kept and in sync by ear and eye | NOT RUN — for the owner. On synthetic clips (CPU and NVENC): start at the key frame at or before the chosen start, end at the chosen end, A/V in sync (flash vs beep), all tracks and their titles kept |
| T4 | Trim a clip that has an Editor draft (Edit, change something, Back) | Trim asks "This clip has unfinished edits in the Editor. Trimming discards them."; Cancel changes nothing; confirming trims and opening the editor shows no draft. A clip without a draft is trimmed with no question | NOT RUN — for the owner |
| T5 | Open the clip's file in another player (so it is in use) and trim it in Overworld | A clear error that the clip could not be replaced; the clip plays as before; no `.overworld-trim-….tmp.mp4` left in the folder | NOT RUN — for the owner (unit-tested with a locked file) |
| T6 | While a game is recorded, trim an older clip | The game and recording continue smoothly; the trim finishes | NOT RUN — for the owner |

## Screenshot hotkey (2026-12-14)

Design: `docs/superpowers/specs/2026-12-14-desktop-trim-screenshot-design.md`, section 3.
The agent could not run the app (the installed Overworld was running), so nothing below was
seen in the app. Covered by unit tests, and by ignored tests that captured a test window of
their own through Windows Graphics Capture (320x200 PNG, about 17–19 ms a frame after the
first), the primary screen (about 25–30 ms) and the FFmpeg fallback (about 0.5–0.7 s), on an
SDR screen.

| # | Step | Expected | Result |
|---|------|----------|--------|
| S1 | Settings, Hotkey: set a screenshot hotkey (a key), then try to give it the save hotkey's combination, then give the save hotkey the screenshot hotkey's combination; finally clear it with its button | Empty ("Not set") at first; each clash is refused with "<combination> is already the … hotkey. Choose a different combination for the … hotkey." and the old value stays; clearing empties it and the key no longer takes screenshots | NOT RUN — for the owner (component and unit tests only) |
| S2 | A real game in **windowed** mode: press the screenshot hotkey | Chime and "Screenshot saved" card over the game; `<clips folder>\<game>\Screenshots\<game> <date> <time>.png` at the game's full resolution, only the game's picture (no title bar, no pointer, no yellow border); the game does not hitch; the recording continues | NOT RUN — for the owner |
| S3 | The same game **borderless** and in **exclusive full screen** | As S2 (the card is used in both; in true exclusive full screen it may not be seen, as for clips, see N6); the picture is the game, not black | NOT RUN — for the owner |
| S4 | Whole desktop recording on (no game): press the screenshot hotkey | The recorded screen at its full resolution, with the pointer, in `Desktop\Screenshots`; a notification "Screenshot saved — Desktop"; in the window "Screenshot saved" with **Show in folder** selecting the file | NOT RUN — for the owner |
| S5 | **HDR** on in Windows, a game in HDR and one in SDR: take screenshots | Neither looks washed out or too dark compared with the screen; HDR highlights may be white (documented) | NOT RUN — for the owner (no HDR screen here) |
| S6 | **Two monitors**: the game on the second screen, then desktop recording of the second screen | The game's window / the second screen is captured, not the first | NOT RUN — for the owner (unit tests: target selection) |
| S7 | A **mouse thumb button** as the screenshot hotkey (and another as the save hotkey) | Each button does its own job; with `Mouse4` and `Ctrl+Mouse4` both set, Ctrl+thumb takes only the one with Ctrl | NOT RUN — for the owner (unit tests: dispatch) |
| S8 | Press the screenshot hotkey with nothing recorded; then press it fast five times during a game | First: no sound, only "Nothing is being recorded" in the window. Then: some screenshots (each a separate file), no crash; a dropped press shows "Screenshot not saved: the screenshots before it are still being saved…" in the window | NOT RUN — for the owner |
| S9 | Move the clips folder (Settings, Storage, answer yes) after taking screenshots, also for a game without clips | The `Screenshots` folders move with the games; Rescan does not list the pictures as clips | NOT RUN — for the owner (unit tests) |

## Import from Medal (2026-12-14)

Design: `docs/superpowers/specs/2026-12-14-desktop-trim-screenshot-design.md`, section 4.
The agent could not run the app (the installed Overworld was running), so nothing below was
seen in the app. Covered by unit tests on synthetic Medal folders, an FFmpeg test on synthetic
H.264 and HEVC clips (`medal_import::flow::tests`, ignored by default), component tests of the
dialog, and one read-only run of the import code against the Medal install on this PC into a
temporary library (`medal_import::real_check`, see the report; Medal's folder and list files
were unchanged before and after).

| # | Step | Expected | Result |
|---|------|----------|--------|
| M1 | Settings → Storage → **Import from Medal…** with Medal installed | The dialog shows Medal's clips folder "Found from Medal's settings"; Next shows the preview: new clips, games, size, space needed and free, imported before, skipped files with reasons, and (if any) "N clips are only in Medal's cloud and will not be imported — download them in Medal first…" | NOT RUN — for the owner |
| M2 | Import; watch the progress; keep using the library meanwhile | Progress bar and "Copying clip X of N"; clips appear under their games with Medal's titles and dates, artwork for matched games, thumbnails and hover previews; the summary ("Imported N of M clips", then already imported / skipped / failed / cloud-only lines) stays until **Close** | NOT RUN — for the owner |
| M3 | Open an imported clip; then its card's menu | "Imported from Medal" in the player's heading and on the card; no audio switches; no **Edit** (button or menu); play, quick trim, rename, tags, Show in folder and Delete work | NOT RUN — for the owner (component tests only) |
| M4 | Run the import again; then delete one imported clip in Overworld and run it again | "No new clips to import" with "N clips were imported before…"; the deleted clip is not brought back | NOT RUN — for the owner (unit tests) |
| M5 | Start an import and press **Cancel import** in the middle of a large clip; then import again | The summary says Cancelled with the clips not imported; no `.overworld-import-….tmp.mp4` left in the game folder; the second import brings in the rest | NOT RUN — for the owner (unit tests) |
| M6 | Compare Medal's clips folder (file count, sizes, dates) before and after an import, with Medal running and recording | Nothing in Medal's folder changed; Medal keeps recording and its library still plays its clips | NOT RUN in the app — read-only check of the backend done by the agent |
| M7 | While a game is recorded, import a few large clips | The game and recording continue smoothly (the copy runs at low priority) | NOT RUN — for the owner |
| M8 | Try **Browse** to a folder inside the Overworld clips folder; and import with too little free space (a nearly full drive) | Clear refusals ("Medal's folder and Overworld's clips folder must not be inside each other." / "Not enough free space on the clips folder's drive…" with Import unavailable); nothing copied | NOT RUN — for the owner (unit tests) |
| M9 | Clips folder with clips added outside Overworld (copy an mp4 into a game folder), then focus the window | The rescan adds it and it gets a thumbnail shortly after, also when FFmpeg was already set up at start-up | NOT RUN — for the owner (unit test of the fill; the app path not run) |
| M10 | Start a large import, go to the Library, then back to Settings → Storage → Import from Medal… | The dialog shows the running import with its progress and **Cancel import**; when it ends, its summary (also if it ended while the dialog was closed, until **Close**) | NOT RUN — for the owner (component tests only) |
| M11 | Save or export a few edits in Medal (one trim, one from the editor if you use it), then Settings → Storage → **Import from Medal…** | The preview shows "N clips, of which K edits from Medal's Edits folder (… new)"; edits in another format than MP4 are listed as skipped with "Overworld imports MP4 video files only." | NOT RUN — for the owner (unit tests; the owner's `Edits` folder was empty) |
| M12 | Import; then look at where the edits went | Each edit is under its game (artwork for matched games), with Medal's title or "<Game> date time"; one whose game cannot be told goes under **Medal edits** without artwork; edits carry "Imported from Medal"; the summary has the edits line "(… imported)" and the numbers add up to the headline's total | NOT RUN — for the owner (unit tests) |
| M13 | Compare Medal's `Edits` folder (names, sizes, dates) before and after, then import again | Nothing in `Edits` changed; the second import brings in no edit again | NOT RUN in the app — read-only check of the backend done by the agent (with an empty `Edits`) |

## Clip loudness (2026-12-14)

Settings → Audio → **Normalise clip loudness** is on by default. The implementer's FFmpeg tests
on synthetic clips are in `docs/decisions.md` ("Clip loudness normalisation").

| # | Step | Expected | Result |
|---|------|----------|--------|
| L1 | In a game, save a clip and watch the in-game card and the save sound; then open the library | The sound and the "Clip saved" card come exactly as before (no delay). A few seconds later the clip's player shows **Loudness** `−x LUFS → −23.0 LUFS` (or `no change needed`). Log: one line per finished clip, e.g. `clip 12: loudness normalised from -31.2 to -23.0 LUFS (gain +8.2 dB, limiter off) in 2.31 s` (or `… on target, left as it is`, `… nearly silent, left as it is`); the line names only the clip's id, never the file or the game. A wait or a failure adds its own line | NOT RUN — for the owner (needs a game). Save path not blocked: proven by the Rust test `a_save_during_a_running_job_is_as_fast_as_without_one`; the line's wording by `a_finished_normalisation_is_logged_with_its_numbers_and_no_names` |
| L2 | Save clips in a quiet game and a loud game; play them one after another; compare with a Medal clip of the same games | They sound about equally loud, and like the Medal clips; the loud game is not distorted | NOT RUN — for the owner |
| L3 | Save two clips quickly one after another (hotkey twice within a few seconds) during a game | Both save normally; recording never stops; both end up normalised | NOT RUN — for the owner |
| L4 | Save a clip, open it in the player at once | The player shows `Waiting to normalise` (the clip waits while open); pressing **Normalise** shows "Normalising loudness…" over the frame, then plays the normalised clip. Closing the player instead lets it run in the background | NOT RUN — for the owner (UI tests cover the states) |
| L5 | Open a clip from before this version: player **Normalise**; another: clip menu → **Normalise loudness**; an imported Medal clip: the same | Each ends normalised; the card shows "Normalising…" meanwhile; with the clip open in another program (e.g. a video player) it waits and is done once that program closes | NOT RUN — for the owner |
| L6 | Turn the setting off, save a clip; switch a track off and on in the player; export from the Editor | Off: the clip shows `Not normalised`, and the remix and export are written as before. On: the switched mix and the export are normalised (`→ −23.0 LUFS`) | NOT RUN — for the owner (remix and export are covered by ignored FFmpeg tests) |
| L7 | Quit Overworld from the tray right after a save (within a second or two) | It quits at once; the clip plays and is complete (as saved); at the next start no `.overworld-loudness-…` file is left in the game's folder | NOT RUN — for the owner (start-up sweep unit-tested) |
| L8 | Open a clip not yet normalised in another video player (e.g. Windows Media Player). In Overworld open the same clip and press **Normalise** | Within about 2 s the video plays again, trim and the track switches work, and the details say "This clip is in use; it will be normalised later." No `.overworld-loudness-…` file appears. Close the other player and the Overworld player: the clip is normalised at its next try (30 s, then 2, 5, 15, 40 min). Left open for over an hour: the log has one `given up after 6 tries` line and the action is still offered | NOT RUN — for the owner (unit tests: the real sharing check, the retries, the kept result, the Player states) |
| L9 | With the setting on, export an edit from the Editor (a clip of a minute or more) | The bar runs to about 85 %, then shows "Normalising the loudness… x %" until the dialog closes; it never sits at "Finishing…" for long. The new clip shows `→ −23.0 LUFS`; the log has `export of clip <id>: loudness normalised …`. If its sound could not be normalised (e.g. a nearly full drive), the "Edited clip saved" toast says so and that **Normalise loudness** is in its menu | NOT RUN — for the owner (UI test for the label; the export's normalising is covered by an ignored FFmpeg test) |

## Sidebar: game order and delete all (2026-12-15)

| # | Step | Expected | Result |
|---|------|----------|--------|
| G1 | In the library with several games, drag a game tile to another place in the sidebar; then quit Overworld from the tray and start it again | While dragging, the tile dims, a line shows the drop place and no tooltip pops up; on release the game is there at once. After the restart the order is the same; **All clips** is still on top | NOT RUN — for the owner (UI and Rust tests cover the order, the drop line and persistence) |
| G2 | Press on a game tile and release without moving; then start a drag and press Escape before releasing | The click picks the game as before. Escape puts the tile back and nothing changes; the release then picks nothing | NOT RUN — for the owner |
| G3 | With more games than fit the sidebar (or a small window), drag a game towards the bottom or top edge and hold it there | The sidebar scrolls while the pointer stays near the edge, and the game can be dropped at a place that was out of view | NOT RUN — for the owner |
| G4 | Right-click a game tile: **Move up** / **Move down**. Then Tab to a game tile and press Alt+Up / Alt+Down. With a screen reader (Narrator) on, do it again | The game moves one place each time and keeps the keyboard focus; the first game has no **Move up**, the last no **Move down**; **All clips** has no menu. Narrator says e.g. "Ember Run moved to position 2 of 5." | NOT RUN — for the owner |
| G5 | After ordering the games, save a clip of a game that has none in the library yet (or import one from Medal) | The new game appears at the bottom of the sidebar; the others keep their order. A rescan (focus the window) or moving the clips folder changes nothing in the order | NOT RUN — for the owner |
| G6 | Mark two clips of a game as favourites. Right-click its tile → **Delete all clips…** | The dialog says "Delete N clips of <game>? 2 favourites are kept." **Cancel** has the focus; Cancel and Escape delete nothing. **Delete N clips** moves those clips to the Recycle Bin; the favourites stay; a message says "Deleted N of N clips"; screenshots of the game are still in its folder | NOT RUN — for the owner |
| G7 | Open one clip of a game in another program that keeps the file open (e.g. a video player), then delete all clips of that game in Overworld | That clip is skipped and stays whole; the others go; the message says "Deleted N of M clips" and "Not deleted: 1 could not go to the Recycle Bin (…)" | NOT RUN — for the owner |
| G8 | Show only one game in the library, delete all its clips (none a favourite) | The game leaves the sidebar and the library shows **All clips**. With a game whose clips are all favourites the dialog says "Nothing to delete" and offers only OK. Works the same on the **Desktop** tile and on a game with only imported Medal clips | NOT RUN — for the owner |

## Library: months, favourites, multi-select, previous / next (2026-12-15)

| # | Step | Expected | Result |
|---|------|----------|--------|
| Q1 | Library sorted by Newest, with clips from several months (and from December and January of two years); switch to Oldest, then to Name and Longest; then scroll a large library quickly | Newest/Oldest: a heading per month ("December 2026 · 12 clips") in that order, months by local time (a clip saved just after midnight on the 1st is in the new month); Name/Longest: one grid without headings. Scrolling stays as smooth as before; thumbnails still load as they come into view | NOT RUN — for the owner (needs the real window and a real library). Grouping, local-time month boundaries (also across years and time zones) and the headings are covered by `sections.test.ts` and `LibraryQol.test.tsx` |
| Q2 | Point at a clip: click the star at its top right; then Tab to another clip and press Space on its star; also hover a favourite slowly across its thumbnail | The star shows only while pointing at (or focused on) the card; clicking it never opens the clip; a favourite keeps a small filled star at all times; the hover preview keeps scrubbing while the pointer is over the star; the tooltip says "Add to favourites" / "Remove from favourites" | NOT RUN — for the owner |
| Q3 | Open a clip, star it in the player (top right of the video), then Back; turn on **Favourites** beside the sort; un-star a clip there | The star in the player shows on pointer movement and does not cover the "Trimming…" or "Updating mix…" note (top left) or the bar; the grid shows the star at once; with Favourites on only favourites are shown, and an un-starred clip leaves the grid | NOT RUN — for the owner |
| Q4 | Star a clip, then rename it, trim it, switch a track off, normalise it, edit it in the Editor and replace it, and move the clips folder | It stays a favourite through each | NOT RUN — for the owner. Covered by `library::favourite_tests` |
| Q5 | Tick a clip's box (top left of the thumbnail), Ctrl+click another, Shift+click a third; then a plain click on a fourth; press Escape; then Ctrl+A (outside the search field), and Ctrl+A inside the search field | The bar shows "N selected" with Delete, Select all and Clear; boxes stay visible while selecting; Shift selects the range in the grid's order (across month headings); the plain click ticks instead of opening; Escape clears; Ctrl+A selects every clip shown, and in the search field selects its text only | NOT RUN — for the owner |
| Q6 | Select clips including two favourites, then filter so some of them are hidden; clear the filter | Hidden clips leave the selection and do not come back | NOT RUN — for the owner |
| Q7 | Select 3 clips including a favourite, press **Delete** in the bar; Cancel; then again and confirm. Repeat with one of them open in another video player (which keeps it open) | The dialog asks once ("Delete 3 clips?"), shows "1 of these is a favourite." highlighted, Cancel has the focus. Confirmed: the files are in the Recycle Bin; a message says "Deleted 3 of 3 clips", or "Deleted 2 of 3 clips" with "1 clip could not go to the Recycle Bin (…)" while the other program has it; that clip stays whole and selected | NOT RUN — for the owner (needs the real Recycle Bin). Batch outcomes, including a refused Recycle Bin, are covered by `library::delete_many` tests with a stand-in remover |
| Q8 | Start a clips-folder move, and while it runs delete selected clips | Nothing is deleted; the dialog says the clips folder is being moved | NOT RUN — for the owner |
| Q9 | Open a clip in the middle of the grid; use the arrows at the video's left and right edges, then the Left / Right keys; go to the last and first clip; with the focus on the volume slider, the timeline, a trim handle or a track switch press Left / Right | Each goes to the neighbour in the grid's order (also across month headings and with filters on); at the ends the arrow is not shown and the key does nothing; the new clip plays at once; Narrator says "Next clip: <name>"; the sliders, handles and switches keep their own arrow keys | NOT RUN — for the owner |
| Q10 | Move the trim handles without trimming, press Right; choose Stay, then press Right again and choose Go. Also press Right while a trim or a track change runs | Asked first ("Your trim selection is not applied…"); Stay keeps the handles; Go opens the next clip. While busy the arrows are dimmed and the key does nothing | NOT RUN — for the owner |
| Q11 | Open a clip, press Right a few times quickly, then save a clip in a game (its normalisation runs) while the player shows another clip | The clip the player shows is never normalised under it; the one left behind is normalised once it is no longer open (log: no "in use" errors) | NOT RUN — for the owner. The backend's open clip on every switch is covered by `LibraryQol.test.tsx` |

## Platform and hardware

| # | Step | Expected | Result |
|---|------|----------|--------|
| 26 | `forceLegacyCapture` on (settings file) | Monitor capture; video pauses while the game is not in front; audio is system-wide | NOT RUN — for the owner |
| 27 | Windows 10 machine | Monitor capture and system sound; Settings shows the legacy note | NOT RUN — for the owner (no Windows 10 machine) |
| 28 | AMD or Intel GPU | The log shows `encoder chosen: h264_amf` / `h264_qsv`, or each rejected encoder with its exit code and ffmpeg's last lines, then a working fallback | NOT RUN — for the owner (development machine is NVIDIA only). On this machine the log showed `encoder chosen: h264_nvenc` |
| 29 | Second monitor: game on the second monitor | Recording follows the game's window | NOT RUN — for the owner |
| 30 | No working encoder (e.g. the encoders all fail) | Header shows `No working video encoder`; the probes run again in the background when the next game starts (and at the next app start); if an encoder then works, that game is recorded | VERIFIED in release smoke run 3 (with the bundled build of then, no ffmpeg beside the exe): page text showed the message, the log showed each encoder rejected with its reason; nothing is cached for a failure (unit test `none_result_is_not_cached`) |

## FFmpeg download (2026-12-14)

FFmpeg is not in the installer any more; it is downloaded on first start (README "FFmpeg").
Runs below used a debug build with a fresh `OVERWORLD_DATA_DIR` and `OVERWORLD_NO_DETECTION=1`,
driven over WebView2 DevTools; screenshots in the work-log entry's folder.

| # | Step | Expected | Result |
|---|------|----------|--------|
| F1 | Fresh install, first start: setup step 1 | The download starts by itself with bytes, percent, speed and time left; Cancel works; then the FFmpeg arrives (zip SHA-256, exe SHA-256, capability check) and recording would start without a restart | VERIFIED (debug build, real download from GitHub): 178,485,182 bytes in about 24 s at ~18 MB/s including the checks; files left: `ffmpeg.exe`, `ffmpeg.json`, `offered`. With a real game (recording after the download, no restart): NOT RUN — for the owner |
| F2 | Without FFmpeg (Finish later), then download from the banner | Banner "FFmpeg is not installed…"; clip cards "Thumbnail needs FFmpeg"; the editor "Editing needs FFmpeg" with a button; after the download the editor opens by itself, the thumbnail and duration appear, the banner goes | VERIFIED (debug build, generated test clip): all of it, without a restart; the header text and tray tooltip "FFmpeg is needed to record" are unit-tested (the run had detection off, so the header said "Detection off") |
| F3 | Update from a version that contained FFmpeg (setup complete, no FFmpeg) | The FFmpeg dialog shows once and the download starts with it; on the next start no dialog, only the banner | VERIFIED (debug build, local server). A real upgrade from an installed earlier build: NOT RUN — for the owner |
| F4 | Offline first start | The download fails with a plain message and Retry; "Finish later" works; browsing clips works; recording stays off | Failure paths VERIFIED against a local server (stall: after 45 s "The FFmpeg download stalled… press Retry", Retry resumed with a Range request; bad checksum refused; a zip with `../../evil.exe` refused; nothing left behind). A truly offline PC: NOT RUN — for the owner |
| F5 | Settings → Recording → FFmpeg → Use my own ffmpeg.exe… | A wrong file is refused with the reason; a real ffmpeg.exe is used in place ("Your own file: …"), remembered in settings; "Download the standard build" returns; if the file is deleted, the next start says it was not found and recording stays off | VERIFIED (debug build, scripted file choice): refused `where.exe` ("this file is not a working ffmpeg.exe"), accepted a real one, `ffmpegCustomPath` stored; deleted file at the next start gave the notice. The real file dialog: NOT RUN — for the owner |
| F6 | The publisher's tested build is gone (404) | The newest n9.1 build is downloaded, checked against the publisher's `checksums.sha256`, and marked "untested" in setup, About and the log | VERIFIED against a local server (404 → fallback with checksum line, installed with `tested: false` and the notice) |
| F7 | Remove FFmpeg: delete `%LOCALAPPDATA%\app.overworld.clipper\ffmpeg` with Overworld closed, start it | Same as an update from an older version: the dialog once, the download | Covered by F3 (same state); NOT RUN on an installed copy — for the owner |

## Installer and updates

| # | Step | Expected | Result |
|---|------|----------|--------|
| 31 | Run `Overworld_<version>_x64-setup.exe` (from `npm run tauri build` or a release) | SmartScreen warns "unknown publisher" (the installer is unsigned by decision); after "Run anyway" it installs without an administrator prompt into `%LOCALAPPDATA%\Overworld` with a Start-menu entry; the install folder contains **no** `ffmpeg.exe` | PARTLY VERIFIED: an earlier installer (Task 17, 2026-12-13, which still contained FFmpeg) installed silently for the current user with shortcuts and an uninstall entry. The signed 1.0.0 installer (6,985,278 bytes, final rebuild) was unpacked and listed: overworld.exe, uninstall.exe, LICENSE.txt, THIRD-PARTY-NOTICES.txt and the NSIS/WebView2 helpers, **no** `ffmpeg.exe` (2026-12-14, see the work log); installing it and the SmartScreen prompt: NOT RUN — for the owner |
| 32 | Start the installed app (fresh user) | Setup step 1 downloads FFmpeg into `%LOCALAPPDATA%\app.overworld.clipper\ffmpeg\`; log `downloading FFmpeg from https://github.com/FFmpeg-Builds/…`, `FFmpeg n9.1-7-gb19b76de55-20261130 installed at …`, then (with detection on) `encoder chosen` | PARTLY VERIFIED with a debug build and a fresh `OVERWORLD_DATA_DIR` (row F1); the installed app: NOT RUN — for the owner |
| 33 | About | FFmpeg section: version `n9.1-7-gb19b76de55-20261130`, "Standard download", its path, where it was downloaded from, "licensed under the GNU Lesser General Public License (LGPL) version 3 by its authors and is not part of Overworld", links to ffmpeg.org and the publisher; no "bundled" anywhere | VERIFIED with a debug build (2026-12-14): text read over DevTools, screenshots `ffmpeg-dl-shots/about-ffmpeg-*.png`. In the installed app: NOT RUN — for the owner |
| 34 | Update button, no update out (1.0.0 is the latest) | Muted button; pressing it spins briefly, then "You're up to date — version 1.0.0" for a few seconds | VERIFIED locally (debug build, local server, pretend version 0.9.0): idle, checking and up-to-date states and their tooltips; screenshots in `update-shots/`. Against GitHub: NOT RUN — for the owner after publishing |
| 34a | A newer release is published | Within about half a minute of start (or at once when pressing the button) the button turns accent-coloured with a dot and a gentle pulse; the panel shows the version, date, size and notes; nothing downloads before **Update now** | VERIFIED locally (automatic check found 1.0.0 after ~20 s; server log shows only the `latest.json` GET until Update now). With a real 1.0.1: NOT RUN — for the owner |
| 34b | Update now | Progress in the button ring and the panel; signature checked; Overworld closes, installs without pages or an admin prompt, restarts in the new version; settings, clips, library and drafts kept; "What's new" shows once | Download, progress and signature VERIFIED locally with the real signed 1.0.0 installer (dry run, not installed); a tampered byte gives "did not pass its signature check". The real install and restart: NOT RUN — for the owner with 1.0.1 |
| 34c | Update now while a game is recorded (or a clip saves, an export runs, the folder moves) | "Will install when recording stops"; installs by itself once the game is closed; pressing **Install now** tries again | Gate unit-tested (Rust `flow` tests); the waiting panel was shown with an injected state only. Real game: NOT RUN — for the owner |
| 34d | What's new | After an update: shown once after setup, never again for that version; About, "What's new in this version" opens it any time; a failed automatic check shows nothing | VERIFIED locally: stored notes shown at start, "Got it" recorded `acknowledged: 1.0.0`, not shown after a reload; About fetched the notes from the (local) releases API when none were stored |

## End-to-end test (no game)

`cargo test --lib e2e -- --ignored --nocapture` (after `cargo build --example e2e_window`, or
a full `cargo test`, which builds it). It starts `examples/e2e_window.rs`, a small window of
its own with a moving bar repainted ~60 times a second, registers that exe as the only
manual game in a temporary profile, and runs the real watcher → engine → recorder (Windows
Graphics Capture of the window through the pinned FFmpeg build, WASAPI process loopback), records
~10 s, saves into a temporary clips folder, adds the clip to a library, then kills the
window and checks the recorder returns to Idle with no ffmpeg left.


Last results (2026-12-13, NVIDIA RTX, Windows build 26300): 7 runs, all passed. Window start
→ `Buffering` 2.11 s; → first 1-s video segment 2.42–2.51 s; clip 9.00–10.00 s, 540–600
decoded frames (60 fps, no dropped frames with the animated window); streams: H.264 video,
audio 0 `Mix` (default), audio 1 `Game`; window closed → `Idle` 1.2–1.4 s; both ffmpeg
processes gone; no consent prompt. A yellow capture border could not be observed.

## Smoke runs (2026-12-13, all with `OVERWORLD_DATA_DIR` set to a temporary folder)

The app was started by process id and stopped by process id. Nobody looked at or clicked
the window: the page was read over WebView2's DevTools protocol
(`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=…`, page reloaded with
logging on), plus the log file and the process output.

| Run | Build | Profile | Observed |
|-----|-------|---------|----------|
| 1 | debug + Vite dev server | empty | Setup screen rendered (microphones listed); log: library opened, `encoder chosen: h264_nvenc`, watcher started; no panics, no capability or CSP errors; only console error: `favicon.ico` 404 from the dev server (harmless). WebView2 profile created inside the temporary folder |
| 2 | debug + Vite | setup complete, hotkey `Alt+F10` | Library rendered, status `Idle`; log: `save hotkey Alt+F10 not registered: hotkey Alt+F10 is already in use` (another program on this machine holds Alt+F10, the default at the time; NVIDIA's overlay holds it on most NVIDIA systems, so the default is now `Ctrl+Shift+F8`) and a notification was requested; autostart left unchanged |
| 2b | debug + Vite | same, hotkey `Ctrl+Alt+Shift+F11` | log: `save hotkey registered: Ctrl+Alt+Shift+F11`; encoder taken from the cache |
| 3 | release (`tauri build --no-bundle`), Vite stopped, no ffmpeg beside the exe | setup complete | Page served from `http://tauri.localhost/` with the configured CSP header; zero console errors; header shows `No working video encoder`; log lists each rejected encoder with its reason, then the error |
| 3b/3c | release | same | An image in the thumbnails folder loads through `http://asset.localhost/…` under the CSP, also with a `?v=` query (the player's cache-busting form) |
