// Settings view. Every change goes to updateSettings (or moveClipsDir) and the value the
// backend returns is what is shown, and handed to App through onChange.

import { open } from "@tauri-apps/plugin-dialog";
import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import {
  getAbout,
  listAudioApps,
  listMicrophones,
  moveClipsDir,
  pickFolder,
  updateSettings,
} from "../api";
import { HotkeyInput } from "../components/HotkeyInput";
import { errorMessage } from "../lib/errors";
import type { AudioApp, AudioDevice, AudioSettings, BitratePreset, Settings as AppSettings } from "../types";

const MIN_CLIP_SECONDS = 15;
const MAX_CLIP_SECONDS = 300;
const MAX_HEIGHTS = [720, 1080, 1440, 2160];
const FRAME_RATES = [30, 60];
const BITRATES: { value: BitratePreset; label: string }[] = [
  { value: "low", label: "Low" },
  { value: "medium", label: "Medium" },
  { value: "high", label: "High" },
];
const MAX_ALLOWED_APPS = 6;
/** How often the list of applications with sound is refreshed while Settings is open. */
export const AUDIO_APPS_REFRESH_MS = 3000;
/** Select value for "No microphone" (device ids are never empty). */
const NO_MIC = "";

interface Props {
  settings: AppSettings;
  /** Called with the settings the backend returned after every successful change. */
  onChange: (settings: AppSettings) => void;
}

/** Where a failed change is shown: the top of the view, or inline next to its field. */
type ErrorChannel = "general" | "hotkey" | "apps" | "ignored";

/** Lists loaded when the view opens. Their errors stay until that list loads again. */
type LoadSource = "mics" | "apps" | "about";
const LOAD_ERROR_PREFIX: Record<LoadSource, string> = {
  mics: "Microphones could not be listed",
  apps: "Applications playing sound could not be listed",
  about: "The Windows version could not be checked",
};

const clampSeconds = (n: number) =>
  Math.min(MAX_CLIP_SECONDS, Math.max(MIN_CLIP_SECONDS, Math.round(n)));

const includesName = (list: string[], name: string) =>
  list.some((item) => item.toLowerCase() === name.toLowerCase());

const onEnter = (action: () => void) => (e: KeyboardEvent<HTMLInputElement>) => {
  if (e.key === "Enter") {
    e.preventDefault();
    action();
  }
};

export default function Settings({ settings, onChange }: Props) {
  // Errors of changes (and of the folder and exe pickers); cleared by the next success.
  const [error, setError] = useState<string | null>(null);
  // Errors of the lists loaded on open, kept apart so a successful change does not hide them.
  const [loadErrors, setLoadErrors] = useState<Partial<Record<LoadSource, string>>>({});
  const setLoadError = useCallback((source: LoadSource, e: unknown | null) => {
    setLoadErrors((current) => {
      const next = { ...current };
      if (e === null) delete next[source];
      else next[source] = errorMessage(e);
      return next;
    });
  }, []);
  const [hotkeyError, setHotkeyError] = useState<string | null>(null);
  const [appsError, setAppsError] = useState<string | null>(null);
  const [ignoredError, setIgnoredError] = useState<string | null>(null);
  const [mics, setMics] = useState<AudioDevice[] | null>(null);
  const [audioApps, setAudioApps] = useState<AudioApp[]>([]);
  const [legacy, setLegacy] = useState(false);
  const [lengthDraft, setLengthDraft] = useState(String(settings.clipSeconds));
  const [volumeDraft, setVolumeDraft] = useState(settings.audio.micVolume);
  const [pendingDir, setPendingDir] = useState<string | null>(null);
  const [moving, setMoving] = useState(false);
  const [exeDraft, setExeDraft] = useState("");
  const [ignoreDraft, setIgnoreDraft] = useState("");

  // Changes run one after another, each applied to the latest settings the backend returned,
  // so quick successive changes never overwrite each other.
  const confirmed = useRef(settings);
  const queue = useRef<Promise<unknown>>(Promise.resolve());
  useEffect(() => {
    confirmed.current = settings;
  }, [settings]);
  useEffect(() => setLengthDraft(String(settings.clipSeconds)), [settings.clipSeconds]);
  useEffect(() => setVolumeDraft(settings.audio.micVolume), [settings.audio.micVolume]);

  const run = useCallback(
    (op: (current: AppSettings) => Promise<AppSettings> | null, channel: ErrorChannel = "general") => {
      const setChannelError = { general: setError, hotkey: setHotkeyError, apps: setAppsError, ignored: setIgnoredError }[
        channel
      ];
      const next = queue.current.then(async () => {
        try {
          // Inside the try: an op that throws synchronously must not break the queue.
          const pending = op(confirmed.current);
          if (!pending) return;
          const result = await pending;
          confirmed.current = result;
          setChannelError(null);
          onChange(result);
        } catch (e) {
          setChannelError(errorMessage(e));
        }
      });
      queue.current = next;
      return next;
    },
    [onChange],
  );

  /** `patch` returns its argument unchanged when there is nothing to save. */
  const update = useCallback(
    (patch: (s: AppSettings) => AppSettings, channel?: ErrorChannel) =>
      run((s) => {
        const next = patch(s);
        return next === s ? null : updateSettings(next);
      }, channel),
    [run],
  );

  const setField = <K extends keyof AppSettings>(key: K, value: AppSettings[K], channel?: ErrorChannel) =>
    update((s) => (s[key] === value ? s : { ...s, [key]: value }), channel);

  const setAudio = <K extends keyof AudioSettings>(key: K, value: AudioSettings[K]) =>
    update((s) => (s.audio[key] === value ? s : { ...s, audio: { ...s.audio, [key]: value } }));

  const loadAudioApps = useCallback(() => {
    listAudioApps()
      .then((apps) => {
        setAudioApps(apps);
        setLoadError("apps", null);
      })
      .catch((e) => setLoadError("apps", e));
  }, [setLoadError]);

  useEffect(() => {
    let cancelled = false;
    listMicrophones()
      .then((devices) => !cancelled && setMics(devices))
      .catch((e) => {
        if (cancelled) return;
        setMics([]);
        setLoadError("mics", e);
      });
    getAbout()
      .then((a) => !cancelled && setLegacy(a.legacyCapture))
      .catch((e) => !cancelled && setLoadError("about", e));
    return () => {
      cancelled = true;
    };
  }, [setLoadError]);

  // The applications with sound: now, every few seconds while this view is open, and
  // whenever the window gains focus.
  useEffect(() => {
    loadAudioApps();
    const timer = window.setInterval(loadAudioApps, AUDIO_APPS_REFRESH_MS);
    window.addEventListener("focus", loadAudioApps);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", loadAudioApps);
    };
  }, [loadAudioApps]);

  // ---- Clips folder ----

  async function browse() {
    try {
      const dir = await pickFolder();
      if (dir && dir !== settings.clipsDir) setPendingDir(dir);
    } catch (e) {
      setError(errorMessage(e));
    }
  }

  async function changeFolder(moveFiles: boolean) {
    if (pendingDir === null) return;
    const dir = pendingDir;
    setMoving(true);
    await run(() => moveClipsDir(dir, moveFiles));
    setMoving(false);
    setPendingDir(null);
  }

  // ---- Clip length and microphone volume (saved on commit, not on every slider step) ----

  function commitLength() {
    const n = Number(lengthDraft);
    const seconds = lengthDraft.trim() !== "" && Number.isFinite(n) ? clampSeconds(n) : settings.clipSeconds;
    setLengthDraft(String(seconds));
    void setField("clipSeconds", seconds).then(() =>
      setLengthDraft(String(confirmed.current.clipSeconds)),
    );
  }

  function commitVolume() {
    void setAudio("micVolume", volumeDraft).then(() => setVolumeDraft(confirmed.current.audio.micVolume));
  }

  // ---- Lists ----

  const allowed = settings.audio.allowedApps;
  const appsFull = allowed.length >= MAX_ALLOWED_APPS;
  // Every application with sound (playing ones first, as listed), then allowed ones that
  // have none right now, so they can still be unticked.
  const appRows: (AudioApp & { allowed: boolean })[] = [
    ...audioApps.map((a) => ({ ...a, allowed: includesName(allowed, a.exe) })),
    ...allowed
      .filter((exe) => !audioApps.some((a) => a.exe.toLowerCase() === exe.toLowerCase()))
      .map((exe) => ({ exe, name: exe, playing: false, allowed: true })),
  ];

  function addAllowed(exe: string) {
    const name = exe.trim();
    if (!name) return;
    void update(
      (s) =>
        includesName(s.audio.allowedApps, name) || s.audio.allowedApps.length >= MAX_ALLOWED_APPS
          ? s
          : { ...s, audio: { ...s.audio, allowedApps: [...s.audio.allowedApps, name] } },
      "apps",
    );
  }

  function addTypedApp() {
    const name = exeDraft.trim();
    if (!name || includesName(allowed, name)) return;
    addAllowed(name);
    setExeDraft("");
  }

  function removeAllowed(exe: string) {
    void update(
      (s) =>
        includesName(s.audio.allowedApps, exe)
          ? {
              ...s,
              audio: {
                ...s.audio,
                allowedApps: s.audio.allowedApps.filter((a) => a.toLowerCase() !== exe.toLowerCase()),
              },
            }
          : s,
      "apps",
    );
  }

  async function addManualGame() {
    try {
      const path = await open({ filters: [{ name: "Programs", extensions: ["exe"] }], multiple: false });
      if (!path) return;
      void update((s) =>
        includesName(s.manualGames, path) ? s : { ...s, manualGames: [...s.manualGames, path] },
      );
    } catch (e) {
      setError(errorMessage(e));
    }
  }

  function addIgnored() {
    const name = ignoreDraft.trim();
    if (!name) return;
    void update(
      (s) => (includesName(s.ignoredExes, name) ? s : { ...s, ignoredExes: [...s.ignoredExes, name] }),
      "ignored",
    );
    setIgnoreDraft("");
  }

  const mic = settings.audio.microphone;
  const micMissing = mic !== null && mics !== null && !mics.some((d) => d.id === mic);
  const lengthValue = Number(lengthDraft);

  return (
    <div className="ow-page">
      <h1 className="ow-view-title">Settings</h1>
      {(Object.keys(LOAD_ERROR_PREFIX) as LoadSource[]).map(
        (source) =>
          loadErrors[source] && (
            <p key={source} className="ow-error" role="alert">
              {LOAD_ERROR_PREFIX[source]}: {loadErrors[source]}
            </p>
          ),
      )}
      {error && (
        <p className="ow-error" role="alert">
          {error}
        </p>
      )}

      <section className="ow-section" aria-labelledby="settings-recording">
        <h2 className="ow-section-title" id="settings-recording">
          Clips
        </h2>

        <div className="ow-field">
          <span className="ow-label" id="settings-folder-label">
            Clips folder
          </span>
          <div className="ow-folder">
            <span className={settings.clipsDir ? "ow-folder-path" : "ow-folder-path ow-muted"}>
              {settings.clipsDir ?? "No folder chosen"}
            </span>
            <button
              type="button"
              className="ow-button"
              onClick={browse}
              disabled={pendingDir !== null}
              aria-describedby="settings-folder-label"
            >
              Browse
            </button>
          </div>
          {pendingDir !== null && (
            <div className="ow-confirm" role="group" aria-label="Move existing clips to the new folder?">
              <span>Move existing clips to the new folder?</span>
              <span className="ow-folder-path">{pendingDir}</span>
              <div className="ow-row">
                <button
                  type="button"
                  className="ow-button ow-button-primary"
                  disabled={moving}
                  onClick={() => void changeFolder(true)}
                >
                  Move clips
                </button>
                <button type="button" className="ow-button" disabled={moving} onClick={() => void changeFolder(false)}>
                  Don't move
                </button>
                <button type="button" className="ow-button" disabled={moving} onClick={() => setPendingDir(null)}>
                  Cancel
                </button>
              </div>
            </div>
          )}
        </div>

        <div className="ow-field">
          <label className="ow-label" htmlFor="settings-hotkey">
            Save hotkey
          </label>
          <HotkeyInput
            id="settings-hotkey"
            value={settings.hotkey}
            onChange={(hotkey) => void setField("hotkey", hotkey, "hotkey")}
          />
          {hotkeyError && (
            <p className="ow-error" role="alert">
              {hotkeyError}
            </p>
          )}
        </div>

        <div className="ow-field">
          <label className="ow-label" htmlFor="settings-length">
            Clip length (seconds)
          </label>
          <div className="ow-row">
            <input
              className="ow-range"
              type="range"
              aria-label="Clip length"
              min={MIN_CLIP_SECONDS}
              max={MAX_CLIP_SECONDS}
              step={1}
              value={Number.isFinite(lengthValue) ? clampSeconds(lengthValue) : settings.clipSeconds}
              onChange={(e) => setLengthDraft(e.target.value)}
              onPointerUp={commitLength}
              onKeyUp={commitLength}
              onBlur={commitLength}
            />
            <input
              id="settings-length"
              className="ow-input ow-number"
              type="number"
              min={MIN_CLIP_SECONDS}
              max={MAX_CLIP_SECONDS}
              step={1}
              value={lengthDraft}
              onChange={(e) => setLengthDraft(e.target.value)}
              onBlur={commitLength}
              onKeyDown={onEnter(commitLength)}
            />
          </div>
        </div>
      </section>

      <section className="ow-section" aria-labelledby="settings-quality">
        <h2 className="ow-section-title" id="settings-quality">
          Quality
        </h2>
        <div className="ow-field">
          <label className="ow-label" htmlFor="settings-height">
            Maximum height
          </label>
          <select
            id="settings-height"
            className="ow-input"
            value={String(settings.maxHeight)}
            onChange={(e) => void setField("maxHeight", Number(e.target.value))}
          >
            {MAX_HEIGHTS.map((h) => (
              <option key={h} value={String(h)}>
                {h}p
              </option>
            ))}
          </select>
        </div>
        <div className="ow-field">
          <label className="ow-label" htmlFor="settings-fps">
            Frame rate
          </label>
          <select
            id="settings-fps"
            className="ow-input"
            value={String(settings.fps)}
            onChange={(e) => void setField("fps", Number(e.target.value))}
          >
            {FRAME_RATES.map((f) => (
              <option key={f} value={String(f)}>
                {f} fps
              </option>
            ))}
          </select>
        </div>
        <div className="ow-field">
          <label className="ow-label" htmlFor="settings-bitrate">
            Bitrate
          </label>
          <select
            id="settings-bitrate"
            className="ow-input"
            value={settings.bitrate}
            onChange={(e) => void setField("bitrate", e.target.value as BitratePreset)}
          >
            {BITRATES.map((b) => (
              <option key={b.value} value={b.value}>
                {b.label}
              </option>
            ))}
          </select>
        </div>
      </section>

      <section className="ow-section" aria-labelledby="settings-audio">
        <h2 className="ow-section-title" id="settings-audio">
          Audio
        </h2>
        <ul className="ow-list">
          <li className="ow-list-item">Game audio — always included</li>
        </ul>

        <div className="ow-field">
          <label className="ow-label" htmlFor="settings-mic">
            Microphone
          </label>
          <select
            id="settings-mic"
            className="ow-input"
            value={mic ?? NO_MIC}
            disabled={mics === null}
            onChange={(e) => void setAudio("microphone", e.target.value === NO_MIC ? null : e.target.value)}
          >
            {mics?.map((d) => (
              <option key={d.id} value={d.id}>
                {d.name}
              </option>
            ))}
            {micMissing && <option value={mic}>Saved microphone (not connected)</option>}
            <option value={NO_MIC}>No microphone</option>
          </select>
        </div>

        <div className="ow-field">
          <label className="ow-label" htmlFor="settings-volume">
            Microphone volume
          </label>
          <div className="ow-row">
            <input
              id="settings-volume"
              className="ow-range"
              type="range"
              min={0}
              max={100}
              step={1}
              value={volumeDraft}
              disabled={mic === null}
              onChange={(e) => setVolumeDraft(Number(e.target.value))}
              onPointerUp={commitVolume}
              onKeyUp={commitVolume}
              onBlur={commitVolume}
            />
            <span className="ow-range-value">{volumeDraft}</span>
          </div>
        </div>

        <fieldset className="ow-fieldset" disabled={legacy}>
          <legend className="ow-label">Other applications</legend>
          <p className="ow-note">
            Game audio and the selected microphone are always recorded. Other applications are recorded only
            when ticked.
          </p>
          {legacy && <p className="ow-note">On this version of Windows, clips include all system sound.</p>}
          {appRows.length > 0 ? (
            <ul className="ow-list ow-app-list" aria-label="Applications">
              {appRows.map((app) => (
                <li key={app.exe.toLowerCase()} className="ow-list-item">
                  <label className="ow-check ow-app">
                    <input
                      type="checkbox"
                      checked={app.allowed}
                      disabled={!app.allowed && appsFull}
                      onChange={(e) => (e.target.checked ? addAllowed(app.exe) : removeAllowed(app.exe))}
                    />
                    <span className="ow-list-text">{app.name}</span>
                    {app.name.toLowerCase() !== app.exe.toLowerCase() && (
                      <span className="ow-muted ow-app-exe">{app.exe}</span>
                    )}
                    {app.playing && <span className="ow-chip ow-chip-playing">playing</span>}
                  </label>
                </li>
              ))}
            </ul>
          ) : (
            <p className="ow-note">No application is using sound right now.</p>
          )}
          <div className="ow-row">
            <input
              className="ow-input"
              aria-label="Executable name"
              placeholder="Not listed? Type its name, e.g. discord.exe"
              spellCheck={false}
              value={exeDraft}
              disabled={appsFull}
              onChange={(e) => setExeDraft(e.target.value)}
              onKeyDown={onEnter(addTypedApp)}
            />
            <button
              type="button"
              className="ow-button"
              disabled={appsFull || exeDraft.trim() === ""}
              onClick={addTypedApp}
            >
              Add executable
            </button>
          </div>
          {appsFull && <p className="ow-note">Up to 6 applications</p>}
          {appsError && (
            <p className="ow-error" role="alert">
              {appsError}
            </p>
          )}
        </fieldset>

        <p className="ow-note">
          Adding or removing the microphone or applications while a game is running restarts the recording buffer.
        </p>
      </section>

      <section className="ow-section" aria-labelledby="settings-system">
        <h2 className="ow-section-title" id="settings-system">
          Games and startup
        </h2>
        <label className="ow-check">
          <input
            type="checkbox"
            checked={settings.autostart}
            onChange={(e) => void setField("autostart", e.target.checked)}
          />
          Start with Windows
        </label>
        <label className="ow-check">
          <input
            type="checkbox"
            checked={settings.saveSound ?? true}
            onChange={(e) => void setField("saveSound", e.target.checked)}
          />
          Play a sound when a clip is saved (or a save fails)
        </label>

        <div className="ow-field">
          <span className="ow-label">Manually added games</span>
          {settings.manualGames.length > 0 && (
            <ul className="ow-list">
              {settings.manualGames.map((path) => (
                <li key={path} className="ow-list-item">
                  <span className="ow-list-text">{path}</span>
                  <button
                    type="button"
                    className="ow-button ow-button-small"
                    aria-label={`Remove ${path}`}
                    onClick={() =>
                      void update((s) => ({ ...s, manualGames: s.manualGames.filter((g) => g !== path) }))
                    }
                  >
                    Remove
                  </button>
                </li>
              ))}
            </ul>
          )}
          <div className="ow-row">
            <button type="button" className="ow-button" onClick={() => void addManualGame()}>
              Add game
            </button>
          </div>
        </div>

        <div className="ow-field">
          <span className="ow-label">Ignored executables</span>
          <p className="ow-note">Programs listed here are never treated as games.</p>
          {settings.ignoredExes.length > 0 && (
            <ul className="ow-list">
              {settings.ignoredExes.map((exe) => (
                <li key={exe} className="ow-list-item">
                  <span className="ow-list-text">{exe}</span>
                  <button
                    type="button"
                    className="ow-button ow-button-small"
                    aria-label={`Stop ignoring ${exe}`}
                    onClick={() =>
                      void update((s) => ({ ...s, ignoredExes: s.ignoredExes.filter((x) => x !== exe) }), "ignored")
                    }
                  >
                    Remove
                  </button>
                </li>
              ))}
            </ul>
          )}
          <div className="ow-row">
            <input
              className="ow-input"
              aria-label="Executable to ignore"
              placeholder="e.g. launcher.exe or launcher"
              spellCheck={false}
              value={ignoreDraft}
              onChange={(e) => setIgnoreDraft(e.target.value)}
              onKeyDown={onEnter(addIgnored)}
            />
            <button type="button" className="ow-button" disabled={ignoreDraft.trim() === ""} onClick={addIgnored}>
              Ignore
            </button>
          </div>
          {ignoredError && (
            <p className="ow-error" role="alert">
              {ignoredError}
            </p>
          )}
        </div>
      </section>
    </div>
  );
}
