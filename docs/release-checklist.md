# Release checklist

For the maintainer. Part A is the first public release, 1.0.0. Part B is every release after
it. Background is in `docs/decisions.md` ("Updates: the update button, no silent installs" and
"Licensing and release").

How updates reach users: every copy of Overworld reads
`https://github.com/Iupin/overworld/releases/latest/download/latest.json`. GitHub serves that
address from the newest **published** release that is **not a draft and not a pre-release**. The
`latest.json` there names the installer to download and its signature. So a release only reaches
users when it is published as the latest release with exactly the files listed below.

## Part A: release 1.0.0 (first time)

### A1. Before you start

1. **Test with a real game.** Run `docs/manual-checklist.md` on a Windows 11 machine with a real
   game installed. Every line marked "NOT RUN — for the owner" is still open. At least: recording
   starts, the hotkey saves a clip that plays with sound, the microphone and an allowed app are in
   their own tracks, quitting the game stops recording, and the installer's SmartScreen prompt
   behaves as the README says.
2. **FFmpeg is not shipped.** The installer contains no FFmpeg; the app downloads the pinned
   FFmpeg-Builds n9.1 LGPL build on first start (`src-tauri/src/ffmpeg/source.rs`). Before
   publishing, check that the pinned asset still downloads (`curl -sIL <PINNED_URL>` answers
   200 after the redirects) and that README "Codecs and patents" still describes the encoders.
3. **The repository must be public.** It is (since 2026-12-14). The update check and the
   installer download are anonymous: a private repository answers 404 and no copy of Overworld
   could ever update.
4. **The updater key.** The private key is `%USERPROFILE%\.tauri\overworld-updater.key` (no
   password). It matches `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`. Back it up
   somewhere safe and private (an encrypted password manager or an offline drive). If it is
   lost, installed copies can never be updated again. Never commit it, paste it or upload it.

### A2. Build the release files (on your PC)

1. Check out `main` with the 1.0.0 version (`src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`
   and `package.json` all say `1.0.0`) and a clean working tree.
2. For the tests only (the build does not need it and bundles nothing from it): if
   `src-tauri/binaries/` has no FFmpeg yet,
   `powershell -ExecutionPolicy Bypass -File scripts/fetch-ffmpeg.ps1`.
3. Build the signed installer. In PowerShell, from the repository root:

   ```powershell
   $env:TAURI_SIGNING_PRIVATE_KEY = "$env:USERPROFILE\.tauri\overworld-updater.key"
   $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ""
   npm ci
   npm run tauri build
   Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY, Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD
   ```

   The variable holds the key file's **path**; the build reads the key itself. It writes
   `src-tauri\target\release\bundle\nsis\Overworld_1.0.0_x64-setup.exe` and its `.sig`.
   The installer must contain no FFmpeg: `7z l` on it lists no `ffmpeg.exe` (and the unit test
   `bundle_config_matches_the_paths_the_app_uses_and_ships_no_ffmpeg` guards the config).
4. Collect the release files:

   ```powershell
   powershell -ExecutionPolicy Bypass -File scripts\make-release.ps1
   ```

   It copies the installer and its `.sig` to `release\v1.0.0\` (not in git), writes
   `release\v1.0.0\latest.json` (version, the notes from `docs/releases/v1.0.0.md`, the date,
   the signature, the download address and the size), checks it, verifies the installer's
   signature with the public key in `tauri.conf.json` (it runs the ignored test
   `release_files_verify_with_our_public_key`), and prints the three files with their
   SHA-256. It never reads the private key.
5. **Mandatory:** the script must end with "Signature verified." and the file list. If it
   stops with "The installer's signature does not verify", do not upload anything: rebuild
   with the right key. (To run the same check by hand:
   `cd src-tauri; cargo test --lib release_files_verify_with_our_public_key -- --ignored`.)

### A3. Create the release on GitHub (web UI)

1. Open <https://github.com/Iupin/overworld/releases/new>.
2. **Choose a tag:** type `v1.0.0` and pick "Create new tag: v1.0.0 on publish". **Target:**
   `main`.
3. **Release title:** `Overworld 1.0.0`.
4. **Description:** paste the whole text of `docs/releases/v1.0.0.md`.
5. **Attach exactly these three files** from `release\v1.0.0\` (drag them in; do not rename
   them):
   - `Overworld_1.0.0_x64-setup.exe`
   - `Overworld_1.0.0_x64-setup.exe.sig`
   - `latest.json`
6. Leave **"Set as a pre-release" unticked** and tick **"Set as the latest release"**.
7. Click **Publish release** (not "Save draft": a draft is not served by `releases/latest`).

Creating the release creates the tag `v1.0.0`. That no longer starts a workflow: the release
workflow runs only by hand (see Part C).

### A4. Check it

1. Open <https://github.com/Iupin/overworld/releases/latest/download/latest.json> in a browser.
   It must download (or show) the `latest.json` you uploaded, with `"version": "1.0.0"`.
2. Its `url` must download the installer:
   <https://github.com/Iupin/overworld/releases/download/v1.0.0/Overworld_1.0.0_x64-setup.exe>.
3. Download the installer from the release page, install it on a clean Windows user account,
   click through SmartScreen ("More info", "Run anyway"), finish setup, and check:
   - setup's first step downloads FFmpeg (about 178 MB) with progress, and recording works
     afterwards without a restart;
   - About shows version 1.0.0, the MIT licence, and the FFmpeg section (version, "Standard
     download", its path under `%LOCALAPPDATA%\app.overworld.clipper\ffmpeg`, its source and
     the LGPL statement);
   - **no** "What's new" appears after setup: a fresh install has nothing new to tell (it
     appears only after an update); About's "What's new in this version" shows the 1.0.0
     notes (the release description);
   - pressing the update button says "You're up to date — version 1.0.0".

### A5. Tell users

Put the SmartScreen note in every announcement (it is in the release notes): the installer is not
code-signed, so Windows says "Windows protected your PC"; click **More info**, then **Run anyway**.
Ask volunteers with an AMD or Intel graphics card, or Windows 10, for reports with
`%LOCALAPPDATA%\app.overworld.clipper\overworld.log` attached.

## Part B: every later release

1. **Bump the version** to the new number (for example `1.0.1`) in three files, and let the
   two lock files follow: `src-tauri/tauri.conf.json` (`version`), `src-tauri/Cargo.toml`
   (`version`, then run any `cargo build` so `Cargo.lock` follows), and `package.json` (then
   `npm install` so `package-lock.json` follows). The app compares versions as semantic versions: the new one
   must be higher.
2. **Write the notes** as `docs/releases/v<version>.md` (user-facing, plain language; this is
   both the GitHub release description and the "What's new" text in the app), and add an entry
   to `CHANGELOG.md`.
3. **Commit** and merge to `main`.
4. **Build** as in A2 step 3, then run `scripts\make-release.ps1` (A2 step 4) and optionally the
   signature test (A2 step 5).
5. **Create the release** as in A3 with tag `v<version>`, title `Overworld <version>`, the notes
   file's text as the description, and exactly the three files from `release\v<version>\`.
   Publish it as the latest release (not a draft, not a pre-release).
6. **Check** `https://github.com/Iupin/overworld/releases/latest/download/latest.json` now shows
   the new version. Installed copies find it within about 6 hours (or at once when the update
   button is pressed): the button lights up, and "Update now" downloads the installer, checks its
   signature and restarts into the new version, never while a game is being recorded, a clip is
   saved or an export runs.
7. **The first time an update goes out (1.0.0 → 1.0.1), check it for real:** start 1.0.0, press
   the update button, check the panel shows 1.0.1 with its notes and size, press "Update now",
   and check the app restarts as 1.0.1 and shows "What's new in 1.0.1" once. Also start a game
   during the download and check the button says "Will install when recording stops" and installs
   after the game exits.

Never upload a new installer to an old release, and never edit an uploaded `latest.json` by
hand: the signature binds the file and its version.

## Part C: the release workflow (optional)

`.github/workflows/release.yml` builds a release on GitHub instead of on your PC. It runs **only
by hand** (Actions tab, "release", "Run workflow", enter the tag such as `v1.0.1`); creating a
release in the web UI does not start it. It needs the repository secret
`TAURI_SIGNING_PRIVATE_KEY` (Settings, Secrets and variables, Actions) holding the content of the
key file, and it has never run, so expect to fix small things on its first run. It creates a
**draft** release with the three files; publish it by hand after checking it.
