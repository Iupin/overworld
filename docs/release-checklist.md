# First public release: checklist

For the maintainer. Work through the steps in order. Background for each step is in
`docs/decisions.md` ("Licensing and release") and in the README's "Releasing" section.

1. **Test with a real game.** Run `docs/manual-checklist.md` on a Windows 11 machine with a
   real game installed. Every line marked "NOT RUN — for the owner" is still open. At least:
   recording starts, the hotkey saves a clip that plays with sound, the microphone and an
   allowed app are in their own tracks, quitting the game stops recording, and the installer's
   SmartScreen prompt behaves as the README says. Fix what fails before going on.

2. **Choose the app's licence.** Overworld's own licence has not been chosen. Pick one, add a
   `LICENSE` file at the repository root, and replace the "Licences" paragraph in `README.md`
   that says no licence is chosen. The bundled ffmpeg stays under its own LGPL v3 licence either
   way.

3. **Check the bundled encoders legally.** The bundled `ffmpeg.exe` contains H.264 encoders
   (including `libopenh264`, which the app does not use) and an AAC encoder. Get advice on
   distributing them. Also decide whether the GPL v3 text should be shipped next to the LGPL v3
   text (the LGPL v3 refers to it; the pinned archive includes only the LGPL text).

4. **Create the GitHub repository** and push the code. Do not push the updater private key (see
   step 6).

5. **Set the updater endpoint.** In `src-tauri/tauri.conf.json`, field
   `plugins.updater.endpoints`, replace the empty list `[]` with:

   ```json
   "endpoints": ["https://github.com/<OWNER>/<REPO>/releases/latest/download/latest.json"]
   ```

   Use the real owner and repository names. This is the only place to change. Do not put a
   placeholder text there: a value that is not a URL stops the app from starting. Commit the
   change.

6. **Add the updater signing key as a secret.**
   - The private key is the file `overworld-updater.key` in the `.tauri` folder of the
     maintainer's user profile (`%USERPROFILE%\.tauri\overworld-updater.key`). It has no
     password. It matches the public key in `plugins.updater.pubkey` in `tauri.conf.json`.
   - In the GitHub repository, go to Settings, Secrets and variables, Actions, and add a
     repository secret named `TAURI_SIGNING_PRIVATE_KEY`. Its value is the content of that key
     file.
   - **Never commit the key file**, and never paste it into an issue, a log or a chat.
   - **Back it up** somewhere safe and private (for example an encrypted password manager or an
     offline drive). If it is lost, installed copies of Overworld can never be updated again:
     users would have to download and install a new build by hand.

7. **Optional: mirror the pinned ffmpeg archive.** The archive is hosted by a third party and
   could be deleted. Upload the same zip (same SHA-256 as `$ZipSha256` in
   `scripts/fetch-ffmpeg.ps1`) as a release asset in your repository, and put its download URL in
   `$MirrorUrl` in that script. The script tries the mirror only when the primary URL fails, with
   the same hash check.

8. **Tag the release.**
   - Check the version in `src-tauri/tauri.conf.json` (`version`, currently `0.1.0`). Keep
     `package.json` and `src-tauri/Cargo.toml` at the same version.
   - Push a tag `v<version>`, for example `v0.1.0`. The workflow
     `.github/workflows/release.yml` refuses a tag that does not match `tauri.conf.json`.
   - The workflow has two jobs: `build` (read-only token; runs the tests, builds the installer,
     signs the update file with the `TAURI_SIGNING_PRIVATE_KEY` secret, uploads the files as a
     workflow artifact) and `release` (write token; downloads that artifact and creates the
     draft release).
   - The workflow has never run on GitHub. Watch the first run and fix what breaks. The `build`
     job fails at the build step if the `TAURI_SIGNING_PRIVATE_KEY` secret is missing.

9. **Check the draft release.** The `release` job creates a draft with three files: the installer
   `Overworld_<version>_x64-setup.exe`, its `.sig`, and `latest.json`. Download the installer,
   install it on a clean Windows user account, and check that it starts. Then publish the draft.
   The update address in `latest.json` works only once the release is published.

10. **Check auto-update** with the next release: install the published version, release a newer
    one the same way, start the older install, and check that the "Install / Later" prompt
    appears about 15 seconds after start (not while a game is being recorded) and that the update
    downloads, installs and restarts the app. Also check the postponed case: answer "Install",
    start a game before the download ends, and check the log says `update postponed: a game is
    being recorded` and the update is offered again at the next app start.

11. **Ask volunteers for test reports** on hardware and systems that have not been tested:
    - an AMD graphics card (an AMD test is already planned after release);
    - an Intel GPU;
    - Windows 10, version 2004 or later.

    Ask them to attach `%LOCALAPPDATA%\app.overworld.clipper\overworld.log` (and
    `overworld.log.1` if present), which records the encoder chosen and why others were
    rejected. Add the results to `docs/manual-checklist.md`.

12. **Tell early users about SmartScreen.** Put this in the release notes and wherever you
    announce the release: the installer is not code-signed, so Windows SmartScreen says
    "Windows protected your PC" and names an unknown publisher; to install, click **More info**,
    then **Run anyway**. Say that the warning is about the missing signature, not about anything
    found in the file, and link to the source so people can build it themselves if they prefer.
