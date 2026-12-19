# Overworld

Overworld is a game-clipping app for Windows. It notices when you start a game, keeps the
last few seconds of the game in a rolling recording, and saves them as an MP4 file when you
press a hotkey. The app's colours follow the game's artwork.

Each clip has a mix track plus one separate audio track per source: the game, your
microphone, and any applications you choose (for example a voice-chat app). In the clip
library you can rename clips, tag them, filter and sort them, and change which sources are in
a clip's mix.

Overworld is built with Rust and Tauri v2, with a React and TypeScript interface. It records
and edits with FFmpeg, a separate open-source program that Overworld downloads from its
publisher the first time it starts (see "FFmpeg" below). FFmpeg is not part of Overworld and
is not included in its installer.

## Status

**Version 1.4.0**: screenshots appear in the library under their games, with a three-way switch (videos, all, screenshots); names and tags are kept when you click away, and full screen stays on across previous/next. 1.3.2: the capture hotkey answers at once (sound and a "Saving clip…" card at the press), and recording keeps trying when the screen can't be captured for a moment instead of stopping. 1.3.1: the microphone volume goes up to 200 %. 1.3.0: the library gained month sections, favourites, multi-select delete, a per-game "Delete all clips", your own game order in the sidebar, and previous/next clip in the player. 1.2.0 added full-level recording and clip loudness normalisation; 1.1.x whole desktop capture, quick trim, a screenshot hotkey, import from Medal and the AMD encoder fix; 1.0.0 was the first public release. See `CHANGELOG.md` and `docs/releases/`.

What has been verified, all on one development machine (an NVIDIA RTX 3080 system on
Windows 11):

- Unit tests: 465 Rust tests and 205 interface tests pass.
- Live tests against the pinned FFmpeg build: recording, saving, re-mixing, restarts, saves while
  stopping, long and non-ASCII paths, and audio capture through Windows.
- An end-to-end test with real window capture and real audio capture. It uses a small test
  window of its own, not a game. It passed 7 times out of 7: recording started about 2 s
  after the window appeared, clips had 60 fps with no dropped frames, and recording stopped
  about 1.3 s after the window closed, with no ffmpeg process left behind.
- An earlier installer (which still contained FFmpeg) was built, installed for the current
  user, and the installed app started and chose the NVIDIA encoder. The 1.0.0 installer
  without FFmpeg, and the first-start download through it, were tested with a debug build
  and a fresh data folder (see the work log), not by installing.

What has **not** been verified:

- Recording a real game. Everything in the manual checklist that needs a game, a
  microphone, a second monitor or other hardware is still to be done
  (`docs/manual-checklist.md`).
- AMD (AMF) and Intel (QSV) encoding. These paths are built from documentation and have not
  run on real hardware. An AMD test by a volunteer is planned after release.
- Windows 10. The Windows 10 behaviour is built but untested.
- The SmartScreen prompt, the About page and the tray menu were not looked at on screen.
- An update from one published release to the next on a real installation: there is no
  second release yet. Discovery, download, signature check and the "What's new" dialog were
  run against a local test server with the real signed 1.0.0 installer, stopping before the
  install (see `docs/work-log.md`).

## Requirements

- **Windows 11** for the full experience: the game's window is recorded, and audio is
  captured per application.
- **Windows 10, version 2004 or later**, with a reduced experience: the monitor the game is
  on is recorded instead of the window, and the audio is all system sound plus the
  microphone. You cannot choose individual applications there. This path is untested.
- 64-bit Windows. The installer is for x64.
- A video encoder. Overworld tries these in order and uses the first one that works in a
  short test encode:
  1. NVIDIA (`h264_nvenc`), tested on an RTX 3080;
  2. AMD (`h264_amf`), untested on hardware;
  3. Intel Quick Sync (`h264_qsv`), untested on hardware;
  4. the CPU, through Windows' own H.264 encoder (`h264_mf` in software mode). This is
     slower and gives larger files at the same quality. Windows "N" editions need the
     Media Feature Pack for it.

  The choice depends on what works, not on the name of your graphics card. The test encode
  gives a graphics-card encoder the same kind of frames the screen capture does (frames on
  the graphics card). If an encoder cannot take those as they are, Overworld tries slower
  ways of handing them over before it moves on: for AMD, converting them on the graphics card
  first, then copying them to memory and converting them there (as for the CPU encoder); for
  NVIDIA and Intel, the copy to memory. A graphics-card encoder this way is still much lighter
  than the CPU encoder. If the chosen way still records nothing once a game is recorded,
  Overworld switches to the next way within a few seconds, and remembers the one that works
  (see "Troubleshooting").

## Install

1. Download `Overworld_<version>_x64-setup.exe` from the project's releases page.
2. Run it. It installs for your user only, without administrator rights, into
   `%LOCALAPPDATA%\Overworld`. It adds a Start-menu shortcut and a desktop shortcut.

### The SmartScreen warning

The installer is **not code-signed**. The project has no code-signing certificate. Because of
this, Windows SmartScreen shows a blue window that says "Windows protected your PC" and names
an unknown publisher.

To continue, click **More info**, then **Run anyway**.

The warning appears because Windows cannot check who made the file. It does not mean that
anything harmful was found. If you prefer not to run an unsigned installer, you can build the
app from source (see below).

To uninstall, use Windows Settings, Apps, Installed apps. The uninstaller removes the app
(`%LOCALAPPDATA%\Overworld`). It offers a checkbox, "Delete the application data", which is
off by default: ticked, it also deletes the data folder `%LOCALAPPDATA%\app.overworld.clipper`
(settings, clip library, thumbnails, the log and the downloaded FFmpeg). Your clips are never
deleted: they are in your clips folder. An update never deletes the data folder.

## First launch

The first time Overworld starts, setup has two steps.

**Step 1: FFmpeg.** Overworld starts downloading FFmpeg at once (about 178 MB, see "FFmpeg"
below) and shows the progress, the speed and the time left. You can **Cancel**, **Retry**,
choose **Use my own ffmpeg.exe**, or choose **Finish later**: the download then continues in
the background, and until FFmpeg is there you can browse your clips but nothing is recorded.
An internet connection is needed once, for this download.

**Step 2** has four choices:

- **Clips folder.** Where clips are saved. Required. The folder must be writable.
- **Save hotkey.** The default is **Ctrl+Shift+F8**. Click the field, then press the key
  combination you want, or a mouse button: the two thumb buttons ("Mouse 4", the back button,
  and "Mouse 5", the forward button) or the middle button, alone or with Ctrl, Alt, Shift or
  Win. The left and right buttons cannot be used.
- **Clip length.** How many seconds a clip holds. The default is 30 seconds; you can choose
  15 to 300.
- **Microphone.** Your Windows default microphone is pre-selected. Choose "No microphone"
  if you do not want it recorded.

Click **Finish**. You can change all of these later in Settings. Setup does not appear again.
Nothing is recorded until setup is finished; a game that is already running is recorded from
then on.

If you updated from a version that included FFmpeg in its installer, Overworld shows the
FFmpeg step once as a dialog and starts the download (nothing is downloaded without showing
it).

Overworld then lives in the system tray. Closing the window hides it to the tray. The tray
menu has **Open**, **Save clip** and **Quit**. By default Overworld starts with Windows,
minimised to the tray.

## FFmpeg

Overworld records, saves, re-mixes, exports and makes thumbnails with **FFmpeg**, a separate
open-source program by the FFmpeg project (<https://ffmpeg.org/>), licensed under the LGPL by
its authors. Overworld does not include it: it downloads a Windows build of it from the
FFmpeg-Builds project on GitHub (<https://github.com/FFmpeg-Builds/FFmpeg-Builds>) the first
time it starts.

- **What is downloaded.** One zip file of about 178 MB, the LGPL build
  `ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-9.1.zip` (FFmpeg `n9.1-7-gb19b76de55-20261130`), the
  build Overworld was tested with. Its SHA-256 is built into Overworld and checked before
  anything is used. Only `ffmpeg.exe` (about 138 MB) is taken from the zip; the zip is
  deleted. Overworld then checks that this FFmpeg has every encoder, decoder, format and
  filter it uses, and only then puts it in place.
- **If that build is no longer published**, Overworld downloads the publisher's newest build
  of the same series (`ffmpeg-n9.1-latest-win64-lgpl-9.1.zip`), checks it against the
  checksum file the publisher publishes beside it, and runs the same check. It says that an
  untested build is in use. If the publisher no longer offers the n9.1 series at all, a new
  version of Overworld is needed (or use your own file).
- **Where it is stored.** `%LOCALAPPDATA%\app.overworld.clipper\ffmpeg\ffmpeg.exe`, with
  `ffmpeg.json` beside it (where it was downloaded from, its version, SHA-256 and date). Never
  in the install folder. The download is written to a temporary file in the same folder and
  moved into place only after all checks; temporary files left by a crash are deleted at the
  next start. FFmpeg is not replaced while it is in use: a download that finishes during a
  recording, save, export or clips-folder move waits until that ends.
- **Your own ffmpeg.exe.** In setup, in the FFmpeg dialog and in Settings, Recording,
  **Use my own ffmpeg.exe** lets you choose a file instead. It gets the same check, is used
  where it is (not copied), and is remembered. **Download the standard build** goes back to
  the download. If your file is gone or fails the check at a later start, Overworld says so
  and recording stays off until you choose again or download the standard build.
- **Offline PCs.** Download the zip above on another PC, unpack `bin\ffmpeg.exe` and choose
  it with **Use my own ffmpeg.exe**. The setup step can also be finished later.
- **Without FFmpeg** games are still detected, but nothing is recorded: the header and the
  tray icon's tooltip say "FFmpeg is needed to record", the hotkey plays the failure sound
  with the reason, and the editor, mix changes, exports and new thumbnails say they need
  FFmpeg. A quiet banner offers the download. When FFmpeg arrives, recording (also of a game
  that is already running), the encoder test and the missing thumbnails start without a
  restart.
- **Removing it.** FFmpeg is in Overworld's data folder, so uninstalling removes it only
  when you tick "Delete the application data" in the uninstaller (which also deletes your
  settings and clip library, not your clips). To remove only FFmpeg, delete
  `%LOCALAPPDATA%\app.overworld.clipper\ffmpeg` with Overworld closed; the next start offers
  the download again.
- **Network.** The download is a plain HTTPS request to GitHub (and the GitHub download hosts
  it redirects to) with a generic client name; nothing about you or your PC is sent. It
  happens in setup, when you press **Download FFmpeg** or **Retry**, and once for an install
  updated from a version that included FFmpeg; never in the background otherwise.

### Codecs and patents

Overworld contains no audio or video codec. It drives these encoders and decoders, none of
which it provides:

- **Video encoding (H.264):** the hardware encoders of your graphics card's vendor (NVIDIA
  NVENC, AMD AMF, Intel Quick Sync), reached through FFmpeg and the vendor's driver; or, on
  the CPU, Windows' own H.264 encoder (Windows Media Foundation, part of Windows).
- **Audio encoding (AAC):** FFmpeg's built-in AAC encoder.
- **Decoding** (thumbnails, the editor, re-mixing): FFmpeg's H.264 and AAC decoders.

H.264 and AAC are covered by patents that are licensed through patent pools in some
countries. Overworld grants no patent licence, and neither does FFmpeg's licence. Whether you
need one depends on where you are and what you do with your recordings; you are responsible
for that in your own jurisdiction.

## Everyday use

### The window

Overworld draws its own title bar (drag it to move the window, double-click it to maximise;
the buttons minimise, maximise or restore, and close). Closing hides the window to the tray,
as before; **Quit** in the tray menu ends the app.

- **The sidebar** on the left: **All clips**, one tile per game with its clip count (the
  library only), and at the bottom **Library**, **Settings**, **About** and the **update
  button** (see "Updates" below). A game's tile
  shows its artwork (the same pictures the theme uses), or its initials when it has none.
  Point at a tile for its name. See "The library" below for ordering the games and deleting
  a game's clips.
- **The header** at the top shows the game being recorded, its artwork or logo, the
  recording status, and the **Save clip** button with your hotkey. **Save clip** saves exactly
  like the hotkey and the tray menu; it is greyed out while nothing is being recorded.
- **Colours** follow the current game: its artwork is shown blurred behind the whole window,
  darkened enough to keep text readable, and the colours fade over when the game changes.
  While a game is running the window always wears that game's colours, also when you pick
  another game in the sidebar; when no game runs, the game picked in the sidebar sets them.
- **Pointing at a clip's thumbnail** for a moment plays a silent preview; moving the pointer
  across it scrubs through the clip. There is no preview when Windows' "Animation effects"
  are off.
- **Messages** about a saved or failed clip appear in the window's lower-right corner.

### Games are detected automatically

Overworld knows the games installed through **Steam** and the **Epic Games Launcher**. It
checks running programs every 2 seconds. When a game with a visible window is running, the
header shows the game's name with **Buffering**, and recording starts. When the game exits, recording stops
and the rolling recording is deleted.

A game that is already running when Overworld starts is recorded too; you do not have to
restart it. On the very first launch, recording begins only after Overworld has tested the
video encoders, which usually takes a few seconds and at most about 100 seconds. Later launches
reuse the result.

Only one game is recorded at a time. If a second game starts, recording stays with the first
until it exits.

### Recording the whole desktop

To clip something that is not a detected game, or more than one window, switch on **Whole
desktop** beside the status in the header. Overworld then records a whole screen whenever it
can record (FFmpeg is there and an encoder was chosen), game or no game, until you switch it
off; the setting is kept across restarts. With more than one screen, a picker beside the
switch chooses which one ("Display 2 — 2560 × 1440"; the primary is marked); the primary is
used until you choose.

- **Sound** is everything the PC plays, on one track, with the microphone on its own track as
  usual. Applications chosen under Audio do not get tracks of their own in this mode (their
  sound is in the desktop sound); the header says so.
- **The mouse pointer** is recorded (it is not when a game's window is recorded).
- **Games starting and stopping** do not interrupt the recording: the header shows the
  detected game (or **Desktop** when none is), the colours follow it as usual, and a clip is
  filed under the game detected at the moment you save, or under **Desktop** (its own folder
  and sidebar tile) when none is.
- **Switching it on or off, or choosing another screen**, restarts the recording at once, like
  a change of frame rate: the buffer starts again and a message says so. Off, Overworld
  records only detected games' windows again, exactly as before.
- **If the chosen screen is unplugged**, the primary screen is recorded and the header says
  so; the choice is kept, and that screen is recorded again once it is back (checked every
  few seconds).
- **Don't record this** is not offered while the whole desktop is recorded.
- **If the desktop recording fails** (the header shows the error), Overworld starts it again
  by itself: at once, then further apart while it keeps failing, and also when a game closes.
- **Update now and a change of FFmpeg** do not wait for the desktop recording unless a game
  is detected: the recording stops for the moment FFmpeg is replaced (an update closes
  Overworld anyway) and starts again afterwards.

### Adding a game by hand

For games from other launchers (GOG, the Xbox app, and so on) or games without a launcher:
open **Settings**, go to **Games**, click **Add game** and choose the game's
`.exe` file.

If Overworld treats a program as a game that is not one (a launcher or an overlay tool, for
example), click **Don't record this** under **Save clip** in the header while it is detected,
and confirm: recording stops within a few seconds and that program is never treated as a game
again. You can also type its name under **Ignored executables** in the same section, with or
without `.exe` (a full path is shortened to the file name). Remove it there to undo.

### Saving a clip

Press the save hotkey while the game runs. Overworld saves the last N seconds (your clip
length). If the recording holds less than N seconds, what exists is saved.

- **A sound tells you the result.** Overworld's own short, bright chime plays when the clip is
  saved, and a lower, falling sound when the save fails (not the Windows sounds). You hear
  them during a full-screen game, when Windows hides notifications. They play at your Windows
  system-sounds volume. Turn them off in Settings, **Recording**, "Play a sound when a clip is
  saved".
- **A card over the game.** While a game runs, a small "Clip saved" card with the game's name,
  artwork and clip length appears at the top left of the screen the game is on, in the game's
  colours, for about four seconds (a failed save shows "Clip not saved" and why). It never
  takes the focus from the game, lets clicks through, and is not recorded in clips (Windows
  excludes it from capture; where Windows cannot, on Windows 10 before version 2004, the card
  is not used and you get the notification instead). It shows over windowed, borderless and
  most full-screen games (Windows usually composites "full screen" today). In true exclusive
  full screen it may not be seen: use borderless or windowed full screen in the game's video
  settings to see it; otherwise the sound is your feedback. Turn it off in Settings,
  **Recording**, "Show a notification over the game when a clip is saved".
- **A notification** ("Clip saved — <game>", or why it failed), without a sound of its own,
  appears instead when no game is running or the card is turned off. Windows may hold it back
  while a game is in full screen.
- **In the window**, a saved clip is announced for a few seconds in the lower-right corner. A
  failed save stays there until you dismiss it or the next clip is saved.

Why a save can fail, and what the message says:

- "No game is being recorded": no game is running, or none was detected.
- "Recording is off: No working video encoder" (or "Recording is off: Recording could not
  start: …"): a game is running but Overworld cannot record it; see Troubleshooting.
- "Recording has stopped — nothing new to save: <reason>": the recording stopped because of an
  error (you were told with a "Recording stopped" notification), and what is left in the
  rolling recording is more than 10 seconds old. Overworld does not save old footage as if it
  were new. A recording that is running but whose picture is still (a paused game, see "Known
  limitations") is saved as usual.
- "Finish setup first": setup has not been completed.

You can also save from the tray menu (**Save clip**).

Recording continues while a clip is saved.

If recording stops because of an error while a game is running (for example ffmpeg keeps
failing), a notification titled **Recording stopped** says why. It is shown once, not again
while the problem lasts. The header shows the same message.

### Taking a screenshot

Set a **Screenshot hotkey** in Settings, **Hotkey** (under the save hotkey; it is empty, so
off, until you set one, and the button next to it clears it). It works like the save hotkey:
a key combination or a mouse thumb or middle button, and it cannot be the same as the save
hotkey. Pressing it saves a picture of what is being recorded at that moment, at full
resolution: the game's window while a game is recorded (without the mouse pointer), or the
recorded screen while the whole desktop is recorded (with the pointer). The picture is a PNG
in a `Screenshots` folder in the game's clips folder, named like clips
(`<clips folder>\<Game>\Screenshots\<Game> YYYY-MM-DD HH-mm-ss.png`), and never replaces
another file. The same sound and card over the game as for a clip tell you it worked
("Screenshot saved", or "Screenshot not saved" and why); in the window a "Screenshot saved"
note has **Show in folder**. When nothing is being recorded, the window only notes "Nothing is
being recorded".

Overworld takes the picture itself through Windows' screen capture, in its own process; it
never touches the game. On a screen in HDR mode the picture is made as Windows shows normal
(SDR) content there, using your "SDR content brightness": the game's ordinary colours look
right, and HDR highlights brighter than that become white. Screenshots are not part of the
library (a rescan does not add them); moving the clips folder takes them along.

### The library

The **Library** shows your clips as a grid with a thumbnail, name, game, date, duration and
tags. The game tiles in the sidebar choose one game's clips; **All clips** shows every clip.

- **Game order:** drag a game's tile up or down in the sidebar (a line shows where it goes;
  Escape cancels; near the top or bottom edge the sidebar scrolls). Or right-click the tile
  (or press the Menu key or Shift+F10 on it) and choose **Move up** or **Move down**; with
  the tile focused, **Alt+Up** and **Alt+Down** move it too. The order is kept across
  restarts. **All clips** stays on top, and a game seen for the first time goes to the
  bottom. Until you move a game the games are in name order, as before.
- **Delete all clips of a game:** right-click its tile → **Delete all clips…**. The question
  names the game and how many clips go, e.g. "Delete 12 clips of Ember Run? 3 favourites are
  kept." Favourites are never deleted this way (if every clip is a favourite it says so and
  deletes nothing), and screenshots are not touched. The clips go to the Recycle Bin like a
  single delete; a clip that is open, being exported or being normalised, or whose file
  cannot be moved, is skipped, and a message says "Deleted 10 of 12 clips" with the reasons. A
  clip starred while the question is open is kept too.
  A game left with no clips leaves the sidebar, and the library goes back to **All clips**.

- **Play:** click a thumbnail to open the player. Back, Escape or a click on the empty
  background around the video and panels returns to the library. Under the video, the
  player's bar has play/pause (also Space or a click on the video), the time and length, the
  volume with a mute button, full screen (also a double-click on the video; Escape leaves it)
  and the timeline: click or drag it to move, or use its playhead with the arrow keys (5 s).
- **Previous / next clip:** in the player, move the pointer over the video: arrows at its
  left and right edges open the clip before or after this one, in the order the grid shows
  (same game, filters, favourites switch and sort; the month headings do not interrupt it).
  The Left and Right arrow keys do the same, except while a slider, a field or the timeline
  has the focus (they keep their own arrow keys). There is no wrap-around: at the first or
  last clip that arrow is not shown. It waits while the clip is being trimmed, remixed,
  normalised or deleted, and asks first if you moved the trim handles without trimming. If
  the open clip leaves the grid meanwhile (for example you remove its star while only
  favourites are shown), the arrows go on from the place it had.
- **Rename:** click the clip's name, type the new name and press Enter. The file on disk is
  renamed too. Escape or clicking elsewhere cancels.
- **Tags:** type in a clip's **+ Tag** field. Tags are shared across clips and suggested as you
  type.
- **Filter:** use **Search** for text in the name, and **Filter by tag** for one or more
  tags. A clip must have all the selected tags. The tag filter acts at once: picking a
  suggested tag adds it, and while you type, only clips with a tag containing the text are
  shown (clear the field to drop that). Enter adds the tag you typed when it names a known
  tag (or the only one that contains the text).
- **Sort:** Newest, Oldest, Name (A–Z), Name (Z–A), Longest, Shortest. With Newest and
  Oldest the grid is divided by month (local time), each with a heading such as
  "December 2026 · 12 clips"; months with no clip shown have none.
- **Favourites:** point at a clip (or move the focus to it) and click the star at the top
  right of its thumbnail; it does not open the clip. A favourite keeps a small filled star.
  The player has the same star at the top right of the video, always shown, and the clip menu has **Add to
  favourites** / **Remove from favourites**. The **Favourites** button beside the sort shows
  only favourites. A clip stays a favourite when it is renamed, trimmed, remixed, normalised,
  edited and replaced, or moved with the clips folder (a clip whose file disappeared from the
  folder and came back later is a new clip, without its tags or star).
- **Select several clips:** point at a clip and tick the box at the top left of its
  thumbnail, or Ctrl+click it; Shift+click selects every clip from the last one you ticked
  to this one, in the grid's order; Ctrl+A selects every clip shown (not while you type in a
  field); Escape clears. While clips are selected a bar shows "N selected" with **Delete**,
  **Select all** and **Clear**, every box stays visible, and a plain click on a clip ticks it
  instead of opening it. Only clips the grid shows stay selected: a filter that hides a
  selected clip drops it from the selection (showing it again does not bring it back).
  **Delete** asks once ("Delete 12 clips?") and points out favourites among them ("3 of these
  are favourites"); they are deleted too. The clips go to the Recycle Bin like a single
  delete. A clip that is open in the player or the Editor, being exported or normalised, or
  whose file cannot be moved (for example another program has it open) is skipped and left as
  it was, and a message says "Deleted 10 of 12 clips" with the reasons ("Deleted 12 clips" when
  none was skipped); the skipped clips stay selected. With clips selected, the Delete key on a
  clip asks to delete the selection. While the clips folder is being moved, or while Overworld
  is still starting, nothing is deleted.
- **Show in folder:** the folder button on a clip opens File Explorer with the clip selected.
- **Delete:** the bin button on every clip, the **Delete** button in the player, or the
  Delete key on a selected clip. It asks for confirmation, then deletes the clip. The file goes
  to the Recycle Bin if its drive has one.
- **Clip menu:** right-click a clip, or press the Menu key or Shift+F10 on a selected clip, or
  click its **⋯** button, for Play, Edit, Rename, Edit tags, Add to (or Remove from)
  favourites, Show in folder and Delete. Use the arrow
  keys and Enter to choose; Escape or a click elsewhere closes it. Text fields keep Windows'
  own copy-and-paste menu; elsewhere the browser's right-click menu does not appear.

The library rescans the clips folder when the app starts and when its window gets focus.
Clips you delete by hand disappear from it. MP4 files you put into a game's folder are added
without tags. A clip Overworld made that is found again this way (for example after the
library was reset) gets its audio tracks back, so its mix can be changed; other MP4 files get
no tracks. Overworld's own temporary files are never added.

Clips stay playable after you change the clips folder and choose not to move them: Overworld
lets its player read every folder that holds clips in the library. If a clip cannot be played
(for example its file is gone or its drive is unplugged), the player says "This clip could not
be played" and shows the file's path.

### Changing a clip's mix

In the player, **Audio tracks** lists the clip's source tracks with a switch each. Switch a
source off to remove it from the mix; switch it on to put it back. While the mix is rebuilt
the video keeps its place and size and shows "Updating mix…"; playback continues from the same
point afterwards. Only the mix track is
rebuilt. The video and the source tracks are not changed, so you can always change your mind.
New clips mix every source. With **Normalise clip loudness** on, the new mix is normalised in
the same step (see "Clip loudness"); that adds one measuring pass, about a second for a
short clip.

### Clip loudness

Clips are recorded at the level the game plays at, so a quiet game gives quiet clips and a loud
one loud clips. With **Normalise clip loudness** on (Settings, Audio; on by default), each saved
clip's mix is brought to the same loudness in the background, a few seconds after the save:

- The target is **−23 LUFS** integrated loudness (EBU R 128), measured over the whole mix. One
  gain for the whole clip: the sound's own dynamics are kept, nothing is compressed. A quiet
  clip is turned up by at most 15 dB; a loud one is turned down as far as needed.
- A clip within 0.5 LU of the target, or nearly silent (below −45 LUFS), is left as it is.
- If the gain would push short peaks above −1 dBTP (true peak), a limiter catches only those
  peaks; such a clip may end up to a few LU below the target.
- Only the **mix** track is rewritten (AAC 192 kbit/s, as recorded). The video and the separate
  source tracks are copied bit for bit, so switching tracks off and on later still works. The
  file keeps its name, its creation time and its place in the library.
- The save itself is unchanged: the sound, the "Clip saved" card and the clip in the library
  come as before. Normalising runs afterwards, one clip at a time: one measuring pass, one
  write (with the file's index already at the front), and checks of the result before it
  replaces anything: its file layout, the first and last seconds of the video and the
  separate tracks against the original's (packet for packet), and 6 seconds of its sound.
  A result that fails any check is thrown away and the clip stays as it was.
  While a game is being recorded FFmpeg runs at low CPU, I/O and memory priority (the buffer
  and the game come first); otherwise at normal priority. Short test clips take 1 to 2
  seconds; a 2-minute 1080p60 clip (300 MB) about 6 to 9 seconds on the development PC (35 to
  45 seconds before 2026-12-14's fixes). At low priority, while the disk is busy writing, it
  can take longer.
- Once the measurement shows that the clip must be rewritten, the job checks that the clip can
  be replaced now and that its drive has room for the copy: the clip's size plus **2 GB** to
  spare (for the recording buffer and further saves, if they share the drive; a drive whose
  free space cannot be read counts as full). A clip open in another program, or a drive that
  is too full, waits without anything being written, and is tried again up to **6 times over
  about an hour** (after 30 s, 2, 5, 15 and 40 minutes). Then it is left "Not normalised", the
  **Normalise** action stays offered, and the log says why, once. A finished result that
  could not be put in place because another program opened the clip meanwhile is kept, and
  only the replace is tried again. A clip open in the player or the Editor waits until it is
  closed. Turning the setting off stops saved clips that are still waiting. A trim, a track
  switch, a rename, a delete, an Editor export or a move of the clips folder stops the job on
  that clip; it is done again afterwards. Quitting stops it: the clip stays as it
  was saved, and a leftover temporary file (`.overworld-loudness-….tmp.mp4`) is removed at the
  next start.
- The log has one line per normalised clip, naming it only by its number:
  `clip 12: loudness normalised from -31.2 to -23.0 LUFS (gain +8.2 dB, limiter off) in 2.31 s`.

The player's details show **Loudness**: before and after (`−31.2 LUFS → −23.0 LUFS`), `no
change needed`, `Nearly silent`, `No sound`, or `Not normalised` for clips saved before this
version or with the setting off. A **Normalise** button there, and **Normalise loudness** in a
clip's menu, normalise one clip on request (also with the setting off). Clips imported from
Medal have their one audio track normalised the same way. If the clip is in use by another
program, or its drive is too full, the player says so ("This clip is in use; it will be
normalised later.") and plays the clip as it is; a clip menu's request says it in a toast. The
player never waits longer than 5 minutes for the job (it goes on in the background). The
Editor's exports are normalised as part of the export when the setting is on, at normal
priority: the export's progress bar ends with "Normalising the loudness… x %". If an export's
sound could not be normalised (for example on a nearly full drive), the "Edited clip saved"
message says so; **Normalise loudness** in its menu does it later.

### Trimming a clip

The player's timeline has a handle at each end. Drag them (or select one and use the arrow
keys: 0.1 s, with Shift 1 s) to keep only the part between them; the video shows the frame
under the handle. Play then starts at the left handle and stops at the right one. The handles
stay at least 1 s apart. **Trim to 0:12** (the length you selected) then makes the clip that
short, at once and without a question; **Reset** puts the handles back at the ends.

Trimming keeps the clip's name, tags, game, date and place in the library; its length, size,
thumbnail and hover preview are updated. It does not re-encode anything, so it takes a moment
and keeps the full quality, every audio track and the mix. Because the video is cut without
re-encoding, the trimmed clip starts at the last key frame at or before the left handle: it
can begin up to about a second earlier than you chose (it ends where you chose). The player
then shows the real length. For a frame-exact cut, use the editor. If the clip has unfinished
edits in the editor, Trim asks first, since trimming discards them.

The original file is replaced only once the trimmed file has been written and checked; if
anything goes wrong the clip stays as it was. While a clip is trimmed, its audio switches,
**Edit**, **Show in folder** and **Delete** wait. A trim is refused while the clip is
exported, while clips are moved to a new folder, and while the library is rescanned or a
mix is changed (try again a moment later).

### Editing a clip

Open the editor with the **Edit** button in the player, or with **Edit** in a
clip's menu. Opening a clip first prepares its preview: one audio file per track, waveforms
and a strip of pictures. This takes about a second for a minute of video. The prepared files
are removed when you leave the editor.

- **Timeline:** a ruler, the **Zoom** lane, the **Video** lane with the clip's segments, and
  one lane per audio track with its waveform. Click or drag on the ruler to move the playhead.
  Ctrl+mouse wheel zooms the timeline around the pointer; the wheel scrolls it.
- **Cut:** **S** splits at the playhead. Drag a segment's edge to trim it. Edges snap to the
  playhead, keyframes and other cuts (hold Alt to stop snapping, or switch the magnet off).
  **Delete** removes the selected segment. Escape cancels a drag.
- **Speed:** select a segment and choose 0.25×, 0.5×, 1×, 2× or 4× in the panel on the right,
  or any speed in between with the slider. The sound keeps its pitch.
- **Zoom:** **K**, or a double-click on the Zoom lane, adds a zoom keyframe at the playhead.
  Set its zoom and centre in the panel, or with the mouse wheel and a drag on the picture.
  The zoom moves smoothly from one keyframe to the next.
- **Audio:** switch a track off to leave it out of the export, or change its volume
  (−60 to +12 dB) with the slider in its lane. The preview plays the tracks as they will be mixed.
- **Keys:** Space plays and pauses; ←/→ step one frame, Shift+←/→ one second; Home and End
  go to the start and end; Ctrl+Z undoes and Ctrl+Y or Ctrl+Shift+Z redoes. Tab moves
  through the timeline's items; the arrow keys move between segments.
- **Drafts:** every change is saved as a draft. **Back** keeps it ("Edit saved as a draft");
  opening the clip again restores it, also after a restart. **Discard changes** returns the
  clip to how it was recorded (undo can still bring the changes back while the editor is
  open).
- **Export:** **Export** asks for a name and whether to save the edit as a **new clip**
  (the original stays) or to **replace the original** (the original file goes to the Recycle
  Bin; the clip keeps its place, tags and game). If the clips folder is on a drive without a
  Recycle Bin (a network drive or some USB drives), the original cannot go there: it is kept
  and the edit is saved as a new clip instead. The result has the source's resolution and
  frame rate, a Mix track and the tracks you kept, with their names; its tags, game and date
  are the original's. A progress bar shows the time left; **Cancel** stops the export and
  leaves everything as it was, until the new clip is being saved (from then on the export
  finishes). Only one export runs at a time, and an unchanged clip cannot
  be exported. While a clip is exported it cannot be renamed, deleted or have its mix
  changed.

### Importing clips from Medal

If you used Medal before, **Settings → Storage → Import from Medal…** copies the clips Medal
saved on this PC into your library. Overworld finds Medal's clips folder from Medal's own
settings; you can browse to or paste another folder instead (an old Medal folder on another
drive, for example). FFmpeg must be set up, since every clip is checked before it goes in.

Before anything is copied you see how many new clips there are, from how many games, their
size, the free space on your clips folder's drive, how many were imported before, and which
files will be skipped and why (a file Medal is still writing, an empty file). **Import** then
copies them with a progress bar; **Cancel** stops after throwing away the clip being copied.
At the end a summary says "Imported N of M clips" and lists, separately, the clips imported
before, the ones skipped and the ones that failed (with the reason for each), and the clips
that are only in Medal's cloud. It stays until you close it.

- **Nothing in Medal's folder is changed.** Files are only read (with sharing, so Medal can keep
  running and recording); nothing there is written, moved, renamed or deleted. No Medal
  account or Medal online service is used.
- **Clips only in Medal's cloud are not imported.** Overworld copies only clip files that are on
  this PC. The preview and the summary say how many clips Medal has only in its cloud; to
  import them, download them in Medal, then run the import again.
- Each clip goes in under its game, with Medal's title (or Overworld's usual name when it has
  none or is "Untitled") and Medal's original date. Games are recognised among your installed
  games and the games already in the library, then by an exact name match in the Steam store
  (about one request a second); a game found there gets its artwork. A game that is not
  found keeps Medal's name and has no artwork. Desktop recordings go under **Desktop**.
- Running the import again copies only what is new. Clips you imported and then deleted in
  Overworld are not brought back. A cancelled import continues where it stopped.
- Imported clips carry an **Imported from Medal** mark on their card and in the player. They
  play, quick-trim, rename, tag, show in folder and delete like any clip, but have no audio
  switches and cannot be opened in the editor (Medal saves one audio track, not Overworld's
  separate tracks).
- The import is not started while the clips folder is being moved, and the update install
  waits for it. While a game is being recorded, the copy runs at low priority. A clip in a
  format the player cannot show is still imported; the player then says it cannot be played.
- **Medal's edits come along.** The videos in Medal's `Edits` folder (beside `Clips`) are
  imported the same way and with the same mark; the preview and the summary count them on a
  line of their own ("N clips, of which K edits from Medal's Edits folder"). Their game comes
  from Medal's list when it names one; else from the file name (`MedalTV<GameName><digits>`),
  compared with the games already known (Medal's games, its game folders, your library and
  installed games), then split into words ("EmberRun" → "Ember Run") and looked up like any
  Medal game. An edit whose game cannot be found goes under **Medal edits**, without
  artwork. Edits in another format than MP4 are listed as skipped. If you choose Medal's
  `Clips` folder itself, the folder around it is used, so its edits are included.
- Medal's screenshots, editor projects and other Medal folders are not imported.

### Updates

The round button with a down arrow at the bottom left of the window is the update button.

- **Quiet by default.** Overworld looks for a new version about half a minute after it starts,
  then every 6 hours while it runs (and when you open the window if the last look is older than
  that). It only looks: nothing is downloaded or installed until you say so. You can press the
  button any time to look at once; it then says "You're up to date — version X" or what went
  wrong.
- **When an update is out**, the button turns into the theme's accent colour with a dot and a
  gentle pulse. Press it to see the new version, its release notes and its size, then choose
  **Update now** or **Later**.
- **Update now** downloads the new installer in the background (the button shows the
  progress), checks its signature, closes Overworld, installs the new version without any setup
  pages or administrator prompt, and starts Overworld again. Your settings, clips, library and
  drafts are kept. Each update downloads the whole installer of the new version (about 50 MB);
  there are no partial patches.
- **Never during a game.** If a game is being recorded, a clip is being saved, an export is
  running or the clips folder is being moved, the update waits ("Will install when recording
  stops") and installs as soon as that is over. Pressing the button tries again at once.
  With **Whole desktop** on, the desktop recording alone does not hold the update back (it
  would never end); a game detected while it records does.
- **What's new.** After an update, a "What's new in X" window shows that version's notes once.
  About has **What's new in this version** to read them again.

## Audio sources and tracks

- **Game audio** is always recorded and cannot be removed. On Windows 11 this is the sound
  of the game's own processes only.
- **Microphone:** the one you selected, with its own volume from 0 to 200 %. 100 % is the
  microphone as Windows delivers it; above that it is boosted, up to twice as loud at 200 %
  (+6 dB), for a microphone that sounds quieter than in other recorders. A boosted microphone
  goes through a limiter that keeps it just below full scale, so loud speech is never
  clipped; quieter sound is boosted exactly. At 100 % or below nothing changes from earlier
  versions. The separate microphone track and the mix both get the volume. Volume changes
  apply at once, also during a game. Two optional effects, both off by default and both applied at once, also during a
  game: **Noise suppression** removes steady background noise (fans, hum, keyboard) with
  RNNoise; it makes a stereo microphone mono and delays the microphone track by 10 ms. The
  **Noise gate** silences the microphone while you are not speaking: it opens when your voice is
  louder than the threshold (-70 to -10 dB, default -45) and closes 6 dB lower after a short
  hold, fading in and out so nothing clicks. The order is volume, suppression, gate, so the
  gate compares its threshold with the level after the volume (the level the test below
  shows); if you raise the volume, check the threshold again. Only the microphone is affected.
- **Test microphone** (Settings, Audio) plays your microphone back to you with the volume,
  suppression and gate applied, so you hear what will be recorded, and shows its level in dB
  with a marker at the gate threshold and whether the gate is open. Use headphones. The test
  stops when you press the button again, leave the section or Settings, hide or minimise the
  window, after two minutes, or if a device fails. It does not disturb a recording. Whenever a
  recording could capture the playback (a game recorded with all system sound on Windows 10, or
  a recorded application that started Overworld, such as the launcher you opened it from), the
  playback is muted before that capture starts, so your voice does not end up in the clip
  twice; the meter still works.
- **Other applications** (Windows 11 only): up to 6 programs whose sound is also recorded,
  for example a voice-chat app. Settings, Audio lists every program that has sound on any
  output device, programs playing right now first (marked "playing"). The list refreshes by
  itself while Settings is open and the window is visible; it is re-sorted only when you open
  the section, so rows do not move under the pointer. Switch a program on to record it; switch
  it off to stop. A program
  that is not listed can be added by typing its exe name (for example `discord.exe`). Nothing
  but the game and the microphone is recorded unless you switch it on. A chosen application that
  starts or quits during a game is picked up or dropped within a few seconds. A chosen
  application is recorded with all the processes it starts, whatever their names.

A saved clip contains:

1. the video (H.264);
2. audio track 1: the **mix** of the selected sources. This is the default track, the one
   that most players play;
3. one more track per source, in this order: `Game`, `Microphone` (if one is selected), then
   each allowed application by name.

On Windows 10 the sources are `System sound` (everything you hear) and the microphone.

**Recorded at full level.** Windows can make what a recorder captures quieter than what you
hear, or quieter than the game really is. Overworld undoes that while it records, so the
`Game`, `System sound` and application tracks are the sound at its full level:

- **The game's slider in the Windows volume mixer** (and each chosen application's) is undone:
  a game turned down to 50 % so that voice chat is easier to hear is still recorded at 100 %.
  The boost is at most +30 dB; if a program has several sounds at different volumes, the
  loudest is used, so nothing is boosted above its full level. Changes are followed within a
  quarter of a second and faded in, so nothing clicks. When everything is recorded together
  (the whole desktop, or `System sound` on Windows 10 and with legacy capture), the sliders
  are undone only as far as *every* program that is playing is turned down: with the game at
  10 % and voice chat at 100 %, nothing is added, so chat is never boosted above its full level.
- **The Windows master volume** is undone when the whole desktop is recorded (and on Windows 10
  or with legacy capture), where it would otherwise make the clip quieter (at 50 % about 10 dB).
  At most +40 dB. It does not affect a game recorded on its own. Not on the rare output device
  whose volume is a hardware control (the log says `hardware volume`).
- **Surround output devices** (5.1, 7.1, and "virtual 7.1" headsets that show up in Windows as
  7.1) are recorded in stereo as before: Windows mixes them down, which makes them quieter
  (5 to 16 dB, depending on where the sound is). **Normalise clip loudness** (see "Clip
  loudness") brings the saved clip's mix back up. As an experiment, Settings, Audio,
  **Record surround devices channel by channel (experimental)** (off by default) records them
  in their own channels instead and mixes them down to stereo in Overworld: the centre
  (dialogue), front and surround channels keep their balance and the low-frequency (LFE)
  channel is left out. The mix-down leaves enough headroom that loud sound in every channel at
  once cannot go over full scale, so it is only about 3 dB louder than Windows' own. It applies
  when a recording starts; switching it while a game is recorded restarts the recording.
  Stereo devices are recorded as before either way. *Not yet tested on real hardware; with it
  on, the log shows the level of each channel Windows delivered (lines starting `audio
  channels`) and says so when the channels do not look like real surround sound.*
- **A muted program cannot be recorded.** If the game or a chosen application is muted in the
  volume mixer (or its slider is at zero) and none of its sounds is audible, it is silence for
  every recorder; the header then shows `<name> is muted in the Windows volume mixer` until it
  is unmuted.
- A limiter keeps these tracks below full scale while Overworld adds level (or mixes surround
  down), so the extra level never clips. When nothing is added (sliders at 100 %, a game
  recorded on its own, a stereo device) the tracks are exactly what Windows delivers, as
  before. Your microphone and its volume, noise suppression and gate are not affected.

Adding or removing the microphone or an application, or switching **Record surround devices
channel by channel**, while a game is running restarts the recording, so clips start again from
that moment. Switching to a different microphone does not.

The header shows a microphone symbol while the microphone is being recorded. It shows
`Missing: <source>` when a source has failed (for example an unplugged microphone),
`No game audio` when no audio is being recorded at all, and `<name> is muted in the Windows
volume mixer` while the game or a chosen application is muted there. The other sources keep
recording.

## Settings reference

Settings are changed in the app. They are stored in
`%LOCALAPPDATA%\app.overworld.clipper\settings.json`. The name in brackets is the field
name in that file.

| Setting | Default | Allowed values | Notes |
|---|---|---|---|
| Clips folder (`clipsDir`) | none, chosen at setup | a writable folder | Changing it asks whether to move existing clips. |
| Save hotkey (`hotkey`) | `Ctrl+Shift+F8` | a key with Ctrl, Alt, Shift or Win; F1–F24 may be used alone; or a mouse button `Mouse4` (back thumb button), `Mouse5` (forward thumb button) or `MouseMiddle`, alone or after modifiers (`Ctrl+Mouse5`) | If a key combination is already in use, Settings says so and keeps the old one. A mouse button needs its modifiers held; others may be held too (`Mouse4` also saves while Shift is held to sprint). The button still does its usual job in the game or browser. |
| Screenshot hotkey (`screenshotHotkey`) | none (off) | as the save hotkey, but not the same combination; `null` for none | See "Taking a screenshot". Refused combinations keep the previous one, as for the save hotkey. |
| Clip length (`clipSeconds`) | 30 | 15–300 seconds | Applies at once, also during a game. |
| Maximum height (`maxHeight`) | 1440 | 720, 1080, 1440, 2160 | Window capture only. Applies at once: changing it while a game is recorded restarts the recording, and the buffer starts again from then. |
| Frame rate (`fps`) | 60 | 30, 60 | Applies at once: changing it while a game is recorded restarts the recording, and the buffer starts again from then. |
| Picture quality (`bitrate`) | Medium | Low, Medium, High | NVIDIA and AMD encoders keep a picture quality and use only the data a scene needs, capped at 12, 20 or 35 Mbit/s at 1080p and 60 fps (scaled by picture size, 0.6 times at 30 fps, never above 60 Mbit/s), so calm scenes give smaller clips. Intel and the CPU encoder record at that bitrate. Applies at once: changing it while a game is recorded restarts the recording, and the buffer starts again from then. |
| Microphone (`audio.microphone`) | the Windows default, chosen at setup | a microphone, or none | |
| Microphone volume (`audio.micVolume`) | 100 | 0–200 (%) | Applies at once. 100 is the microphone as captured; above 100 it is boosted (200 = +6 dB) through a limiter that prevents clipping. |
| Noise suppression (`audio.micNoiseSuppression`) | `off` | `off`, `on` | Applies at once. |
| Noise gate (`audio.micNoiseGate`) | `{ "enabled": false, "thresholdDb": -45 }` | threshold -70 to -10 dB | Applies at once. A threshold outside the range is moved to the nearest end. |
| Record surround devices channel by channel (`audio.surroundCapture`) | off | true, false | Experimental: a 5.1/7.1 output device is recorded in its own channels and mixed down by Overworld (see "Recorded at full level"). Applies when a recording starts; switching it while a game is recorded restarts the recording. Settings, Audio. |
| Other applications (`audio.allowedApps`) | none | up to 6 exe names | Windows 11 only. The applications switched on; typed names get `.exe` added if missing. |
| Start with Windows (`autostart`) | on | on, off | Starts minimised to the tray. |
| Save sound (`saveSound`) | on | true, false | A short sound when a clip is saved, a different one when a save fails. Settings, Recording. |
| In-game card (`ingameNotification`) | on | true, false | While a game runs, a "Clip saved" card over the game instead of a Windows notification. Settings, Recording. |
| Normalise clip loudness (`normaliseLoudness`) | on | true, false | Brings each saved clip's mix to −23 LUFS in the background, and the mixes written by the track switches and the Editor (see "Clip loudness"). Settings, Audio. |
| Manually added games (`manualGames`) | none | exe paths | |
| Ignored executables (`ignoredExes`) | none | exe names | Never treated as games. Stored as the file name only, in lower case, with `.exe` added if missing; a full path you paste is shortened to its file name. |
| Whole desktop (`desktopCapture`) | off | true, false | Records a whole screen, game or no game (see "Recording the whole desktop"). Switched in the header; applies at once. |
| Screen (`desktopMonitor`) | none (the primary screen) | a screen's device name, e.g. `\\.\DISPLAY2` | The screen the whole desktop is recorded from. Kept while that screen is unplugged. |
| Legacy capture (`forceLegacyCapture`) | off | true, false | Only in the settings file, for testing. Forces the Windows 10 path (monitor capture, all system sound). Needs an app restart. |

If the settings file is busy (another program, such as a virus scanner or a backup tool, holds
it), Overworld tries again for about a second. If it still cannot read it, it leaves the file
alone, shows a notification asking you to close that program and restart Overworld, and runs
with the defaults for that session. A file that can be read but is damaged is kept as
`settings.json.bad` and the defaults are used.

## Where files live

- **Clips:** `<clips folder>\<Game>\<Game> YYYY-MM-DD HH-mm-ss.mp4`, in local time.
  Characters Windows does not allow in file names are replaced. If a name is taken, " (2)",
  " (3)" and so on is added. While a clip is being written, a temporary file named
  `.overworld-clip-….tmp.mp4` exists in the game's folder (`.overworld-remix-….tmp.mp4` while
  a mix is changed, `.overworld-trim-….tmp.mp4` while a clip is trimmed). Such files left behind by a crash are deleted when Overworld starts.
  Clips of the whole desktop saved while no game was detected go to `<clips folder>\Desktop\`.
- **Screenshots:** `<clips folder>\<Game>\Screenshots\<Game> YYYY-MM-DD HH-mm-ss.png`, named
  like clips.
- **App data:** `%LOCALAPPDATA%\app.overworld.clipper`, which holds:
  - `settings.json`: your settings;
  - `library.db`: the clip library (names, tags, mix choices);
  - `thumbs\`: clip thumbnails;
  - `theme-cache\`: downloaded game artwork and colours;
  - `encoder.json`: which encoder worked, how the frames reach it (`path`: `direct`,
    `gpuConvert` or `download`), and whether in its quality mode or at a constant bitrate, so
    it is not tested again at every start. A file from 1.1.2 or earlier has no `path` and is
    tested again;
  - `overworld.log` and `overworld.log.1`: the log;
  - `ffmpeg\`: the downloaded `ffmpeg.exe` and its `ffmpeg.json` (see "FFmpeg");
  - `whats-new.json`: the release notes of the version just installed by an update, and the
    last version whose "What's new" you have seen;
  - `pending-repoints.json` and `move-in-progress.json`: present only if moving the clips
    folder was interrupted or partly failed. Overworld uses them to repair the library.
- **Rolling recording:** `%TEMP%\overworld-buffer`. It holds about the clip length plus 5
  seconds of recording, and it is deleted when the game exits.
- **The app itself:** `%LOCALAPPDATA%\Overworld`, including
  `resources\THIRD-PARTY-NOTICES.txt` and `resources\LICENSE.txt` (no FFmpeg).

### The log file

The log is `%LOCALAPPDATA%\app.overworld.clipper\overworld.log`. It records start-up, which
encoder was chosen and why any other was rejected, game starts and stops, recording
problems and save failures. When it reaches 1 MiB it is renamed to `overworld.log.1` and a
new file is started.

**When you report a bug, please attach `overworld.log`** (and `overworld.log.1` if it
exists). This matters most for AMD and Intel graphics cards, because those paths have not
been tested on real hardware. The log contains no recordings, but it does contain folder
paths (which may include your Windows user name) and game names. Look through it before you
share it if that concerns you.

## Troubleshooting

**The FFmpeg download fails or stalls.** The message says why. A stalled download continues
where it stopped when you press **Retry**. "Not enough free space" means the drive of the data
folder needs about 400 MB free during the download. If a firewall blocks GitHub, download the
zip elsewhere and use **Use my own ffmpeg.exe** (see "FFmpeg"). A download that did not match
its checksum or lacked something Overworld needs is never used.

**The hotkey does nothing, or Settings says it is already in use.** Another program has
registered the same combination. Overlays from graphics drivers and recording tools often
do. Choose a different combination in Settings. If a combination is taken, Overworld keeps
the previous one. If the hotkey works on the desktop but not in one game, see "Known
limitations": some games swallow hotkeys. The tray menu's **Save clip** works as a fallback.

**A mouse thumb button does nothing as the hotkey, or the field records a key instead.** Many
mice let their own software turn a thumb button into a key press or a macro; Windows then never
sees a mouse button, so Overworld cannot either, and the hotkey field records the key the
software sends. Set the button back to its default ("Back"/"Forward" or "Mouse 4"/"Mouse 5")
in the mouse software, or use the key it sends as the hotkey. If Settings says Windows did not
let Overworld watch the mouse, the previous hotkey stays; restart Overworld or pick another
hotkey.

**The header says "No working video encoder".** No encoder passed the test encode. The log
lists each encoder with the reason it was rejected. Things to try: update your graphics
driver; on a Windows "N" edition, install the Media Feature Pack. Overworld tests the
encoders again when the next game starts and at the next app start. Please report it with
the log attached.

**A "Recording stopped" notification.** The recording of the running game stopped because
of an error. The log has the details (FFmpeg's last lines). Overworld starts the recording
again by itself while the game runs, with the current settings (three times 5 s apart, then
further apart up to every 5 minutes; no further notification), and it starts again when the
game restarts. When the capture itself ends or fails (a window that closed, the desktop that
could not be recorded for a moment: the lock screen, a UAC prompt, Ctrl+Alt+Del, a program
that takes the whole screen), that is not the encoder's fault: Overworld keeps trying the
capture with the same encoder (after 1, 2 and 4 s, then every 5 s; the log says `the capture
ended or failed, not the encoder` for the first tries, then about every 30 s, and `video
records again after the capture was down for …` when it is back), never switches to the CPU
encoder for it and never stops the recording for it. When the capture has been down for 10 s,
the status shows "Capture interrupted — retrying", and a clip saved then is refused ("Capture
is interrupted right now — nothing new to save") instead of saving old footage as new; a clip
saved earlier still gets what was recorded up to the interruption. If the hardware encoder refuses its quality
mode when it opens (some older graphics cards or drivers), Overworld first switches that recording
to a constant bitrate on the same encoder (the log says `retrying with constant bitrate`).
If the graphics-card encoder encodes nothing at all (each attempt ends within a few seconds
without a frame, and FFmpeg names the encoder or its filters as the cause), Overworld tries
the next way of handing it the frames after two such attempts, and then the CPU encoder (the
log says `encoded nothing 2 times in a row … trying …`). Once the way that works has recorded,
it is remembered for this graphics driver (`remembered … later starts begin with it`), so the
next start does not repeat the failures. The CPU encoder is remembered only if the
graphics-card encoder clearly fails its test encode at that moment too; otherwise it is used
until Overworld is restarted. Failures that may pass (the encoder could not open a session or
was busy, memory ran out, the graphics device was reset), and failures FFmpeg does not explain,
never change the remembered choice. After a driver update Overworld tests again. If the hardware encoder
keeps failing after it had recorded, Overworld switches that recording to the CPU encoder once
before it gives up (the log says `retrying with the CPU encoder`); if that works, it keeps
using the CPU encoder until Overworld is restarted, without remembering it. Please report it
with the log attached.

**Recording uses a slower path or the CPU encoder although the graphics card should work.**
Overworld remembers the encoder and path that worked in `encoder.json` in the data folder
`%LOCALAPPDATA%\app.overworld.clipper`. To make it test the encoders again, quit Overworld,
delete `encoder.json`, and start Overworld: the next start tests every encoder as on the first
start.

**The save sound is not heard.** Overworld plays it as a Windows system sound, and the log
says for each save whether Windows started it (`sound: started`), refused it or the sound is
off. If it was started but you hear nothing, open the Windows volume mixer (right-click the
speaker icon, **Volume mixer**) and check **System sounds**: its volume, whether it is muted,
and its own output device (System sounds can be set to play on another device than your
speakers or headset).

**"This clip could not be played".** The player could not open the clip's file. Check that the
file at the path shown still exists and that its drive is connected.

**No audio, or a "Missing: Microphone" chip.** Check that the microphone is plugged in and
selected in Settings, Audio. If it was unplugged, plug it back in; it is retried every few
seconds. If the saved microphone is not connected, Settings shows "Saved microphone (not
connected)". If a chosen application's sound is missing, see "Known limitations". On
Windows 10, clips contain
all system sound and individual applications cannot be chosen.

**Clips are quieter than what I hear.** Open the log (see "The log file") and look for the
lines starting `audio level` written when the recording started (and when a volume changed).
Each names the source and shows:

- `output "<device>" N ch (mask 0x…) 48000 Hz, spatial sound on/off`: your output device's
  format. `8 ch` or `6 ch` means a surround device. A virtual-surround headset that shows
  `2 ch` and `spatial sound on` uses Windows spatial sound (Windows Sonic, Dolby Atmos, DTS)
  instead; please report the log, as that case has not been measured.
- `capture requested stereo, granted stereo`: how the sound was taken from Windows. On a
  surround device it adds `(Windows mixes the device's 8 channels down)`, which costs level;
  you can try **Record surround devices channel by channel (experimental)** in Settings,
  Audio. With it on, the line says `capture requested 8 ch (mask 0x63f), granted 8 ch: mixed
  down to stereo by Overworld`, and lines starting `audio channels` show each channel's level
  for the first 10 seconds and then once a minute. A note `only the front left and right
  channels carry sound so far` is expected for a stereo game; if the game plays in surround,
  Windows delivered a stereo mix in that layout, and you can compare a clip with the setting
  off. A warning `not plausible` means the setting does not work on your device: switch it off
  again. Either way, please send the log.
- `master 50 % (-10.5 dB)`: the Windows volume. With `master compensation +10.5 dB` it is undone
  (whole-desktop recording); a game recorded on its own is not affected by it.
- `sessions [50 %, …]` and `mixer compensation +6.0 dB`: the program's slider in the volume
  mixer and how much was added back (for the whole desktop: every program on the device, and
  only as far as all that play are turned down). `MUTED in the Windows volume mixer` means its
  sound cannot be recorded; unmute it.

If those look right and clips are still quiet, the game itself is quiet; please report it with
the log attached.

**A game is not detected.** Overworld detects Steam and Epic games, and games you add by
hand. Add the game's exe in Settings, Games, **Add game**. Check that the exe is
not under **Ignored executables**. The game needs a visible window. Games protected by some
anti-cheat systems may hide their program path from other programs; Overworld cannot detect
those (see "Known limitations").

**The clips folder is unavailable (drive unplugged or full).** The save fails with a
notification, and recording continues. Reconnect the drive or free some space, then press
the hotkey again; what is still in the rolling recording is saved. To use a different
folder, choose it in Settings. Setup and Settings accept only a folder Overworld can write
to.

## Known limitations

- **A static or minimised game window stops the picture.** Window capture gets no new frames
  while the window does not change or is minimised. A clip saved during that time ends where
  the picture stopped. (Such a save is not refused: the "nothing new to save" refusal applies
  only after the recording has stopped because of an error.)
- **The save sounds follow the system-sounds volume.** If system sounds are muted in the
  Windows volume mixer, the save is silent.
- **The in-game card may not be seen over true exclusive full screen.** It is a separate,
  always-on-top window of Overworld's own (nothing is added to the game, and it never takes
  the focus), so it shows over windowed, borderless and composited full-screen games. A game
  that really owns the screen in exclusive full screen draws over it; there the save sound is
  the feedback (Windows also holds back its notifications then). To see the card, set the
  game to borderless or windowed full screen. If a game behaves oddly when the card appears,
  turn the card off in Settings: saves then get a Windows notification.
- **The in-game card costs some memory.** Its window is created at startup and kept hidden;
  it uses no processor time while hidden, but its page keeps a second WebView2 process
  (tens of MB) resident.
- **Some application sound is not captured.** A chosen application is recorded together with
  every process it started, whatever their names. Sound played by a program it did not start
  (for example a separate background service) is not recorded. A chosen launcher that started
  the game is not recorded through the process that started the game, since that would
  record the game twice; the game's sound is in the Game track. A chosen program started by
  another chosen program is recorded in the track of the one that started it.
- **Monitor capture** (Windows 10, or the fallback when window capture fails for a game)
  records the whole monitor at its native size, with no height cap. It pauses while the
  game is not the window in front, so other windows are not recorded. Its audio is all
  system sound.
- **Exclusive fullscreen and anti-cheat.** Some games in exclusive fullscreen, or with
  aggressive anti-cheat, may not be detected, may not be capturable, or may swallow the
  hotkey.
- **Mouse-button hotkeys and games run as administrator.** A mouse-button hotkey is seen
  through Windows' Raw Input, which sends Overworld's own (invisible) window a copy of the
  mouse's button presses; nothing is added to the game and no program's mouse input is
  delayed or changed. Whether Windows sends that copy while a game that runs as administrator
  is in front is not documented and has not been tested, so a mouse-button hotkey may do
  nothing then. Keyboard hotkeys are registered with Windows and are not affected.
- **HDR games** are recorded as 8-bit standard dynamic range. How they look has not been
  checked; colours may look washed out.
- **The yellow capture border.** No yellow border was seen around the game window in the
  first real-game test on Windows 11; other Windows versions have not been checked.
- **Legacy capture** (`forceLegacyCapture`) takes effect only after the app restarts.
- **Trimming starts at a key frame.** Quick trim does not re-encode, so a trimmed clip starts
  at the key frame at or before the chosen start, up to about a second earlier (Overworld
  records a key frame every second). The editor cuts frame-exactly.
- **Whole desktop:** protected video (some streaming services and players) is recorded as
  black. Only the screens connected to the first graphics adapter Windows lists are offered,
  since FFmpeg's desktop capture opens that adapter; on a PC with screens on two graphics
  cards (or a laptop whose external outputs belong to the second GPU), the others are not in
  the picker. A game in exclusive full screen can interrupt the desktop capture; Overworld
  restarts it as it does after any capture failure. HDR screens are recorded as 8-bit
  standard dynamic range; how they look has not been checked.
- **Import from Medal** copies only clips whose file is on this PC, not clips Medal keeps only
  in its cloud (download them in Medal first), and not Medal's screenshots or editor projects;
  edits in another format than MP4 are skipped. Imported clips
  have no audio switches and cannot be edited in the editor.
- Multiple monitors and display scaling have not been tested.

## Privacy

Overworld has no account and no telemetry. Your recordings stay on your disk. Noise
suppression runs on your PC with a model built into the app. The microphone test plays your
microphone straight back to you and keeps nothing.

The app makes network requests for these things only:

- **Game artwork, from Steam's servers.** For a Steam game, the artwork is requested by its
  Steam app id. For other games, the game's name is sent to Steam's public store search.
  For a game you added by hand, that name is the exe's file name. During an import from
  Medal, the names of the games of the imported clips are looked up the same way (once per
  game, about one request a second); nothing is sent to Medal.
- **Update checks and updates, from GitHub.** A plain download of
  `https://github.com/Iupin/overworld/releases/latest/download/latest.json` (about half a minute
  after start-up, every 6 hours while the app runs, when the window is shown after a long
  time, and when you press the update button), and the installer it names when you press
  **Update now**. Nothing about you, your PC or your settings is sent; the
  only identification is the updater's generic client name.
- **FFmpeg, from GitHub.** The one-time download of FFmpeg from the FFmpeg-Builds project's
  releases (see "FFmpeg"), in setup, once in a dialog when an existing installation has no
  FFmpeg, or when you press Download or Retry. A plain download with
  a generic client name.
- **Release notes, from GitHub's API**, for "What's new" when the notes were not stored by an
  update (for example after a manual install): one request for the running version's release.

Artwork is cached, so a game's artwork is normally downloaded once.

## Building from source

### Prerequisites

- Windows 10 or 11, x64.
- Rust 1.99 or later (the `rust-version` in `src-tauri/Cargo.toml`), with the MSVC
  toolchain.
- The Microsoft C++ build tools and the WebView2 runtime, as described in Tauri's Windows
  prerequisites.
- Node.js and npm. The release workflow uses Node.js 22.
- PowerShell, for the FFmpeg fetch script (tests and development only).

### Steps

From the repository root:

1. For the tests (and for development runs that should not download), fetch the pinned
   FFmpeg build:

   ```powershell
   .\scripts\fetch-ffmpeg.ps1
   ```

   If PowerShell's execution policy blocks the script, run
   `powershell -ExecutionPolicy Bypass -File .\scripts\fetch-ffmpeg.ps1` instead.

   The script downloads the pinned archive, checks its SHA-256 and writes
   `src-tauri\binaries\ffmpeg-x86_64-pc-windows-msvc.exe` (not committed). It does nothing if
   the file is already present with the right hash. This copy is for development only: the
   installer contains no FFmpeg, and a debug build uses this copy only with
   `OVERWORLD_FFMPEG_DEV=1` (otherwise it downloads FFmpeg into its data folder like the
   installed app).

2. Install the npm packages:

   ```powershell
   npm ci
   ```

3. Run the app in development mode (starts the Vite dev server on port 1420, then the app):

   ```powershell
   npm run tauri dev
   ```

4. Build:

   ```powershell
   npm run tauri build
   ```

   This produces the installer
   `src-tauri\target\release\bundle\nsis\Overworld_<version>_x64-setup.exe` and its updater
   signature `.sig`. Because updater artifacts are switched on, this step needs the updater
   private key in the `TAURI_SIGNING_PRIVATE_KEY` environment variable and fails without it.
   Without the key, build only the program with
   `npm run tauri build -- --no-bundle`.

The npm scripts in `package.json` are:

| Script | Command |
|---|---|
| `npm run dev` | `vite` (the interface only) |
| `npm run build` | `tsc && vite build` |
| `npm run preview` | `vite preview` |
| `npm test` | `vitest run` |
| `npm run tauri` | `tauri` (the Tauri CLI) |

### Tests

```powershell
cargo test --manifest-path src-tauri/Cargo.toml
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets
npm test
npm run build
```

### A separate data folder for development

Set the environment variable `OVERWORLD_DATA_DIR` to an empty folder before starting the
app. Settings, library, caches, the log, the rolling recording and the WebView2 profile then
live in that folder, and autostart is not changed. This is a developer and testing switch,
not a user setting. The log says when it is set.

```powershell
$env:OVERWORLD_DATA_DIR = "$env:TEMP\overworld-dev"
npm run tauri dev
```

### Switching game detection off for a test run

Set `OVERWORLD_NO_DETECTION=1` as well (developer and testing switch, logged as a warning, and
the header shows "Detection off (developer switch)"): the app then starts no game watcher, so
no game is detected or recorded in that run. The encoder is still chosen, so **Whole desktop**
records under the switch when it is on (the header then shows the desktop recording instead).
In a debug build, `OVERWORLD_DEBUG_NOTICE=1` together with it shows a sample in-game card and a
sample failure card on the main monitor a few seconds after start (`OVERWORLD_DEBUG_NOTICE=visible`
also lets screenshots see the card, which is otherwise excluded from capture; with
`OVERWORLD_DEBUG_NOTICE_HWND=<window handle>` a third sample goes to that window's monitor).

### Testing updates without installing (debug builds only)

Four switches exist only in debug builds (they are compiled out of release builds):

- `OVERWORLD_UPDATE_ENDPOINT`: another `latest.json` address, e.g. `http://127.0.0.1:8765/latest.json`
  from a local test server;
- `OVERWORLD_UPDATE_DRY_RUN=1`: download and verify the update, but never run the installer;
- `OVERWORLD_UPDATE_PRETEND_VERSION=0.9.0`: compare against this version instead of the app's,
  so the current version's own signed installer can be offered as an update (the version in
  `latest.json` must be the one the installer was signed for);
- `OVERWORLD_RELEASES_API`: another address for the GitHub API used for "What's new".

Use them with `OVERWORLD_DATA_DIR` and `OVERWORLD_NO_DETECTION=1`.

### Testing the FFmpeg download (debug builds only)

These switches exist only in debug builds (compiled out of release builds):

- `OVERWORLD_FFMPEG_DEV=1`: use the copy from `scripts\fetch-ffmpeg.ps1` instead of a download;
- `OVERWORLD_FFMPEG_URL` (and `OVERWORLD_FFMPEG_SHA256`, the zip's SHA-256): another address
  for the pinned zip, e.g. from a local test server on `127.0.0.1` (the only plain-HTTP host
  allowed then);
- `OVERWORLD_FFMPEG_FALLBACK_URL` and `OVERWORLD_FFMPEG_CHECKSUMS_URL`: the newest-build zip
  and its checksum file;
- `OVERWORLD_FFMPEG_PICK`: a path that "Use my own ffmpeg.exe" takes instead of opening the
  file dialog (for scripted tests).

### The save sounds

`src-tauri/sounds/saved.wav` and `failed.wav` are synthesised by `src-tauri/src/chime.rs`;
`cargo run --example gen_sounds` (in `src-tauri`) writes them again, and a unit test checks
that the committed files match.

### Live tests (ignored by default)

Some tests run the pinned FFmpeg build, Windows audio capture or real window capture. They
are marked `#[ignore]` and do not run in a normal `cargo test`. Fetch FFmpeg first. Run them on
an otherwise idle machine; some have tight timing limits.

```powershell
# Recorder: rolling buffer, saves, restarts, re-mix (the fetched FFmpeg with a test pattern; no capture)
cargo test --manifest-path src-tauri/Cargo.toml --lib recorder:: -- --ignored

# Audio: Windows audio capture through the named pipe (one at a time). Includes a test that opens
# the default microphone and output for half a second, playing silence only, and the full-level
# tests (audio::fulllevel_tests): they play a quiet tone (-56 dBFS) from a child process, change
# that tone's own volume-mixer slider and, for a few seconds each, the master volume (read first,
# restored and checked afterwards, also if the test fails).
cargo test --manifest-path src-tauri/Cargo.toml --lib audio:: -- --ignored --test-threads=1 --nocapture

# Clip loudness: normalisation of synthetic clips (quiet, loud, nearly silent, on target,
# clipping-prone, multi-track, imported single-track, remix, A/V sync, a 2-minute 1080p60 clip),
# each measured again with ebur128 and checked stream by stream (MD5 of the packets)
cargo test --manifest-path src-tauri/Cargo.toml --lib loudness::ffmpeg_tests -- --ignored --nocapture
cargo test --manifest-path src-tauri/Cargo.toml --lib editor::export_tests::the_export_mix_is_normalised -- --ignored --nocapture

# Cost of noise suppression per second of audio (release build)
cargo test --manifest-path src-tauri/Cargo.toml --release --lib suppression_cpu_cost -- --ignored --nocapture

# Encoders: real probes (one test needs an NVIDIA card)
cargo test --manifest-path src-tauri/Cargo.toml --lib encoder -- --include-ignored

# End to end: real window capture and audio capture of a test window of its own (Windows 11)
cargo build --manifest-path src-tauri/Cargo.toml --example e2e_window
cargo test --manifest-path src-tauri/Cargo.toml --lib e2e -- --ignored --nocapture
```

The end-to-end test starts a small animated window (`src-tauri/examples/e2e_window.rs`),
registers it as the only game, records about 10 seconds, saves a clip into a temporary
folder, closes the window and checks that recording stops and no FFmpeg process is left. It never
looks for installed games and sends nothing to Steam.

## Releasing (maintainers)

The steps are in `docs/release-checklist.md`. In short: bump the version, write
`docs/releases/v<version>.md`, build the signed installer with `npm run tauri build` (the
updater key's path in `TAURI_SIGNING_PRIVATE_KEY`), run `scripts\make-release.ps1` to collect
the installer, its `.sig` and `latest.json` in `release\v<version>\`, then create and publish
the GitHub release `v<version>` with those three files as the latest release (not a draft, not
a pre-release). Installed copies read
`https://github.com/Iupin/overworld/releases/latest/download/latest.json`.

Update files are signed with the project's own updater key pair (made with
`tauri signer generate`; this is not a code-signing certificate). The public key is
`plugins.updater.pubkey` in `src-tauri/tauri.conf.json`; the private key is kept by the
maintainer outside the repository.

`.github/workflows/release.yml` can build a draft release on GitHub instead, but only when run
by hand (it has never run and needs the `TAURI_SIGNING_PRIVATE_KEY` secret). Creating a release
in the web UI does not start it.

The installer is unsigned on purpose; no certificate steps exist.

## Licences

**Licence.** Overworld's own code is released under the MIT licence: see `LICENSE` at the
root of the repository. The installer puts a copy at
`%LOCALAPPDATA%\Overworld\resources\LICENSE.txt`, and the About screen shows it. The MIT
licence covers Overworld's code only.

**FFmpeg.** Overworld does not include or distribute FFmpeg. It downloads FFmpeg from its
publisher onto your PC (see "FFmpeg" above) and runs it as a separate program; it does not
link to it. FFmpeg is licensed under the LGPL version 3 by its authors; its licence and source
are available from the FFmpeg project (<https://ffmpeg.org/>) and the build's publisher
(<https://github.com/FFmpeg-Builds/FFmpeg-Builds>), and the About screen links to both. The
pinned download address and hashes are in `src-tauri/src/ffmpeg/source.rs` (and, for the
developer copy, `scripts/fetch-ffmpeg.ps1`). See also "Codecs and patents".

**Third-party notices.** `THIRD-PARTY-NOTICES.txt` lists every third-party Rust crate in the
program and every npm package in its interface. For each one it gives the version, licence,
source link and full licence text. Among them is `nnnoiseless`, a Rust port of RNNoise
(BSD-3-Clause), which does the noise suppression. The installer puts the file at
`%LOCALAPPDATA%\Overworld\resources\THIRD-PARTY-NOTICES.txt`, and the About screen shows it
(Show notices). The four MPL-2.0 crates (cssparser, dtoa-short, option-ext, selectors) are
used unmodified; the file links to their source. `scripts/make-third-party-notices.ps1`
generates the file from `Cargo.lock` and `package-lock.json`. Re-run it after any dependency
change: a test fails while the file is out of date.

## More documentation

- `docs/decisions.md`: the decisions behind the design, with reasons and costs.
- `docs/research/2026-12-ffmpeg-capture.md`: the ffmpeg capture experiments the recorder is
  based on.
- `docs/manual-checklist.md`: the checks to run with a real game before a release.
- `docs/release-checklist.md`: the steps for the first public release.
- `docs/work-log.md`: what was built, how it was verified, and what is still open.
