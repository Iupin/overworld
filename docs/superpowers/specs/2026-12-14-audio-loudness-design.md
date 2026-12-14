# Clip loudness: full-level capture and normalisation — design

Owner's decisions (2026-12-14): target the same loudness as Medal; Overworld always records
at the full level; a "Normalise" action for clips that have not been normalised yet; 1–4 s of
extra work per save is fine as long as the buffer keeps recording; the "Clip saved" card
shows immediately and does not wait for normalisation. The user who reported quiet clips
uses a 7.1 surround headset.

Background, measurements and sources: `.superpowers/sdd/2026-12-12-overworld-clipper/
audio-loudness-research.md` (git-ignored, local) and the harness beside it. Measured there:
in Process mode only the game's own slider in the Windows volume mixer lowers the capture;
in System mode (whole desktop, Windows 10, legacy capture) the master volume does too;
on 5.1/7.1 output devices the stereo capture is a heavily attenuated mix-down; Overworld's
own chain is level-neutral; Medal clips on the owner's PC have a median of −22.7 LUFS.

## Approaches considered

- Real-time automatic gain in the live mixer — rejected: it pumps the noise floor in quiet
  scenes.
- Only a fixed boost setting — rejected: it does not fix the causes and clips or stays quiet
  depending on the game.
- Chosen: (A) remove the losses Windows adds, live, so what is recorded is the game at full
  level; (B) one constant gain per clip at save time to a loudness target, in the background.

## A. Always record at full level

1. **The game's (and each allowed app's) slider in the Windows volume mixer** is undone
   live in every capture mode: the capture of a process tree is multiplied by the inverse
   of that tree's audio session volume. Rules: read the session volume when the capture
   starts and follow changes (poll or notifications; at most ~250 ms late); gain changes are
   ramped (no clicks); the boost is capped at +30 dB; when the tree has several sessions with
   different volumes, the highest volume is used (never over-boost); a muted session records
   silence and cannot be undone — the banner shows a chip "<name> is muted in the Windows
   volume mixer" while that is so.
2. **The master volume** is undone in System mode only (it does not affect Process mode):
   the endpoint loopback is multiplied by the inverse of the master volume in dB, boost
   capped at +40 dB, ramped, skipped where the research found it must not be applied
   (hardware-volume endpoints).
3. **Surround output devices (5.1/7.1, incl. virtual-surround headsets):** capture in the
   device's channel layout and mix down to stereo in Overworld with a standard matrix that
   does not lose level the way the Windows mix-down does (matrix and normalisation as
   recommended in the research report; LFE handling stated there). Stereo devices are
   unchanged, byte for byte where practical.
4. After these gains a safety limiter keeps every track below full scale (no hard clipping,
   no audible pumping at normal levels).
5. At every recording start the log records: the output device's format (channels, rate),
   the master volume, each captured tree's session volume, and the gains applied; changes
   are logged when they happen (rate-limited).
6. The microphone track and its own processing are unchanged. The per-source volume settings
   in Overworld keep working on top (they are the user's mix, applied after the above).

Not verifiable on the development PC (stereo device): item 3. It ships behind the same
logging so the reporting user's log proves or disproves it; the report must say plainly
what was and was not exercised.

## B. Loudness normalisation at save time

- **What:** the clip's mixed track is brought to **−23 LUFS integrated** (the level of the
  Medal clips measured) with one constant gain per clip: boost at most +15 dB, cuts as needed,
  no change when the clip is quieter than −45 LUFS (near silence) or already within ±0.5 LU;
  a true-peak ceiling of −1 dBTP enforced by a limiter. Only the mixed track is re-encoded
  (same AAC settings as today); the video and the separate tracks are copied untouched.
- **When:** after the clip is saved exactly as today. The clip is complete, in the library
  and playable first; the sound and the "Clip saved" card come at that moment, never later.
  Normalisation then runs as a background job: measure, write a temporary file beside the
  clip, verify, flush, replace the original atomically (the quick-trim replace rules: the
  original survives any failure or crash; no temp file left after a normal failure).
- **Never in the way:** jobs run one at a time at low priority on their own thread and
  process; recording, the buffer and further saves never wait on them. A clip that is open
  in the player, being trimmed, remixed, exported, moved or rescanned is not replaced under
  the user's hands: the job waits or is retried later; the gates of those features and the
  update-install gate know about it. Quitting the app abandons a running job cleanly (the
  clip stays as saved, not normalised).
- **State:** the library records per clip whether its mix is normalised and the measured
  loudness before/after (a migration; old databases open). Clips recorded before this
  version, clips whose job did not finish, and imported clips are "not normalised".
- **Other writers of the mix:** the audio-track switches (remix) and the Editor export
  produce a normalised mix by the same rule when the setting is on. Quick trim copies the
  stream, so a normalised clip stays normalised (its loudness may drift slightly; accepted).
- **Setting:** Settings → Audio → "Normalise clip loudness", on by default, with one line of
  help. Off: clips are saved as recorded (A still applies).

## C. "Normalise" action

- Shown for clips that are not normalised: in the clip preview's details and in the clip
  card's context menu. Runs the same job for that clip (queued with the others), shows a
  busy state, then the clip is marked normalised. Works whether the setting is on or off.
- For imported clips (one audio track) the action normalises that track by the same rule
  if this falls out of the same code path cleanly; otherwise it is not offered for them
  and that is recorded in `docs/decisions.md`.
- No batch action in this version.

## Non-goals

Real-time loudness levelling; a user-selectable target; normalising the separate tracks;
automatic normalisation of the existing library; changes to the microphone chain.
