// Settings view, in sections (Recording, Audio, Games, Hotkey, Storage, About) chosen in a
// side navigation. Every change goes to updateSettings (or moveClipsDir) and the value the
// backend returns is what is shown, and handed to App through onChange.

import { open } from "@tauri-apps/plugin-dialog";
import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import {
  getAbout,
  listAudioApps,
  listMicrophones,
  moveClipsDir,
  pickFolder,
  updateSettings,
} from "../api";
import { HotkeyInput } from "../components/HotkeyInput";
import { useHotkeyStatus } from "../lib/hotkeyStatus";
import MicTest from "../components/MicTest";
import MedalImport from "../components/MedalImport";
import {
  CloseIcon,
  DriveIcon,
  FolderIcon,
  GamepadIcon,
  InfoIcon,
  KeyboardIcon,
  RecordIcon,
  SpeakerIcon,
} from "../components/Icons";
import { errorMessage } from "../lib/errors";
import { isDocumentHidden, onVisibilityChange } from "../lib/visibility";
import type {
  AudioApp,
  AudioDevice,
  AudioSettings,
  BitratePreset,
  MicNoiseGate,
  Settings as AppSettings,
} from "../types";
import About from "./About";
import { FfmpegPanel, useFfmpeg } from "../components/Ffmpeg";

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
/** How often the list of applications with sound is refreshed while Settings is open and visible. */
export const AUDIO_APPS_REFRESH_MS = 3000;
/** Select value for "No microphone" (device ids are never empty). */
const NO_MIC = "";
/** Noise gate threshold range and default (the backend clamps to the same range). */
const GATE_MIN_DB = -70;
const GATE_MAX_DB = -10;
/** Microphone volume in percent: 100 is the microphone as captured, 200 twice its amplitude
 *  (+6 dB, kept below full scale by a limiter; the backend validates the same range). */
const MIC_VOLUME_UNITY = 100;
const MIC_VOLUME_MAX = 200;
const MIC_BOOST_HINT = "Louder than your microphone delivers; a limiter prevents clipping";
const DEFAULT_GATE: MicNoiseGate = { enabled: false, thresholdDb: -45 };
/** The microphone's noise gate; absent in settings from older versions. */
const gateOf = (audio: AudioSettings): MicNoiseGate => audio.micNoiseGate ?? DEFAULT_GATE;

export type SectionId = "recording" | "audio" | "games" | "hotkey" | "storage" | "about";
const SECTIONS: { id: SectionId; label: string; icon: ReactNode }[] = [
  { id: "recording", label: "Recording", icon: <RecordIcon size={18} /> },
  { id: "audio", label: "Audio", icon: <SpeakerIcon size={18} /> },
  { id: "games", label: "Games", icon: <GamepadIcon size={18} /> },
  { id: "hotkey", label: "Hotkey", icon: <KeyboardIcon size={18} /> },
  { id: "storage", label: "Storage", icon: <DriveIcon size={18} /> },
  { id: "about", label: "About", icon: <InfoIcon size={18} /> },
];

interface Props {
  settings: AppSettings;
  /** Called with the settings the backend returned after every successful change. */
  onChange: (settings: AppSettings) => void;
  /** The section shown first. */
  initialSection?: SectionId;
}

/** Where a failed change is shown: the top of the view, or inline next to its field. */
type ErrorChannel = "general" | "hotkey" | "screenshotHotkey" | "apps" | "ignored";

/** The message for a hotkey that is already the other hotkey (as the backend words it). */
export const hotkeyClashMessage = (hotkey: string, otherName: string, name: string) =>
  `${hotkey} is already the ${otherName}. Choose a different combination for the ${name}.`;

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

const appKey = (exe: string) => exe.toLowerCase();

const onEnter = (action: () => void) => (e: KeyboardEvent<HTMLInputElement>) => {
  if (e.key === "Enter") {
    e.preventDefault();
    action();
  }
};

/**
 * The application rows as shown, given the rows before and the rows now. With `sort` the
 * new rows are taken as they come (playing first). Otherwise rows keep their places: new
 * ones go to the end, and gone ones leave — unless `frozen` (the pointer is over the list or
 * a row has focus), when they stay, shown as silent, so no row moves under the cursor.
 */
export function mergeAppRows(before: AudioApp[], now: AudioApp[], frozen: boolean, sort: boolean): AudioApp[] {
  if (sort) return now;
  const byKey = new Map(now.map((a) => [appKey(a.exe), a]));
  const kept: AudioApp[] = [];
  for (const row of before) {
    const fresh = byKey.get(appKey(row.exe));
    if (fresh) kept.push(fresh);
    else if (frozen) kept.push({ ...row, playing: false });
  }
  const seen = new Set(kept.map((a) => appKey(a.exe)));
  return [...kept, ...now.filter((a) => !seen.has(appKey(a.exe)))];
}

export default function Settings({ settings, onChange, initialSection = "recording" }: Props) {
  const [section, setSection] = useState<SectionId>(initialSection);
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
  const [screenshotHotkeyError, setScreenshotHotkeyError] = useState<string | null>(null);
  const { problem: hotkeyProblem, screenshotProblem } = useHotkeyStatus();
  const [appsError, setAppsError] = useState<string | null>(null);
  const [ignoredError, setIgnoredError] = useState<string | null>(null);
  const [mics, setMics] = useState<AudioDevice[] | null>(null);
  const [audioApps, setAudioApps] = useState<AudioApp[] | null>(null);
  const [legacy, setLegacy] = useState(false);
  const [lengthDraft, setLengthDraft] = useState(String(settings.clipSeconds));
  const [volumeDraft, setVolumeDraft] = useState(settings.audio.micVolume);
  const [thresholdDraft, setThresholdDraft] = useState(gateOf(settings.audio).thresholdDb);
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
  const savedThreshold = gateOf(settings.audio).thresholdDb;
  useEffect(() => setThresholdDraft(savedThreshold), [savedThreshold]);

  /** Queues a change; resolves true when it was saved (or there was nothing to save). */
  const run = useCallback(
    (op: (current: AppSettings) => Promise<AppSettings> | null, channel: ErrorChannel = "general") => {
      const setChannelError = {
        general: setError,
        hotkey: setHotkeyError,
        screenshotHotkey: setScreenshotHotkeyError,
        apps: setAppsError,
        ignored: setIgnoredError,
      }[channel];
      const next = queue.current.then(async () => {
        try {
          // Inside the try: an op that throws synchronously must not break the queue.
          const pending = op(confirmed.current);
          if (!pending) return true;
          const result = await pending;
          confirmed.current = result;
          setChannelError(null);
          onChange(result);
          return true;
        } catch (e) {
          setChannelError(errorMessage(e));
          return false;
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

  // ---- Applications with sound ----
  // One refresh at a time; a response only applies if no newer refresh started meanwhile.
  const appsInFlight = useRef(false);
  const appsSeq = useRef(0);
  const loadAudioApps = useCallback(() => {
    if (appsInFlight.current) return;
    appsInFlight.current = true;
    const seq = ++appsSeq.current;
    listAudioApps()
      .then((apps) => {
        if (seq !== appsSeq.current) return;
        setAudioApps(apps);
        setLoadError("apps", null);
      })
      .catch((e) => seq === appsSeq.current && setLoadError("apps", e))
      .finally(() => {
        if (seq === appsSeq.current) appsInFlight.current = false;
      });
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

  // The applications with sound: now, every few seconds while this view is open and the
  // window can be seen, and whenever the window gains focus or comes back into view.
  useEffect(() => {
    let timer = 0;
    const start = () => {
      window.clearInterval(timer);
      timer = window.setInterval(loadAudioApps, AUDIO_APPS_REFRESH_MS);
    };
    loadAudioApps();
    if (!isDocumentHidden()) start();
    const stopWatching = onVisibilityChange((visible) => {
      window.clearInterval(timer);
      if (visible) {
        loadAudioApps();
        start();
      }
    });
    window.addEventListener("focus", loadAudioApps);
    return () => {
      window.clearInterval(timer);
      stopWatching();
      window.removeEventListener("focus", loadAudioApps);
      appsSeq.current++; // a response still on its way is dropped
      appsInFlight.current = false;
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

  /** Changes the noise gate (keeping its other field). */
  const setGate = (patch: Partial<MicNoiseGate>) =>
    update((s) => {
      const gate = gateOf(s.audio);
      const next = { ...gate, ...patch };
      return next.enabled === gate.enabled && next.thresholdDb === gate.thresholdDb
        ? s
        : { ...s, audio: { ...s.audio, micNoiseGate: next } };
    });

  function commitThreshold() {
    void setGate({ thresholdDb: thresholdDraft }).then(() =>
      setThresholdDraft(gateOf(confirmed.current.audio).thresholdDb),
    );
  }

  // ---- Lists ----

  const allowed = settings.audio.allowedApps;
  const appsFull = allowed.length >= MAX_ALLOWED_APPS;

  function addAllowed(exe: string) {
    const name = exe.trim();
    if (!name) return Promise.resolve(true);
    return update(
      (s) =>
        includesName(s.audio.allowedApps, name) || s.audio.allowedApps.length >= MAX_ALLOWED_APPS
          ? s
          : { ...s, audio: { ...s.audio, allowedApps: [...s.audio.allowedApps, name] } },
      "apps",
    );
  }

  // The typed text stays in the field when the backend rejects it, so it can be corrected.
  function addTypedApp() {
    const name = exeDraft.trim();
    if (!name || includesName(allowed, name)) return;
    void addAllowed(name).then((saved) => saved && setExeDraft((d) => (d.trim() === name ? "" : d)));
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
    ).then((saved) => saved && setIgnoreDraft((d) => (d.trim() === name ? "" : d)));
  }

  const mic = settings.audio.microphone;
  const micMissing = mic !== null && mics !== null && !mics.some((d) => d.id === mic);
  const lengthValue = Number(lengthDraft);
  const sliderLength = Number.isFinite(lengthValue) ? clampSeconds(lengthValue) : settings.clipSeconds;

  const tabIds = useId();
  const tabRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  function onTabKey(e: KeyboardEvent<HTMLDivElement>) {
    const at = SECTIONS.findIndex((s) => s.id === section);
    let next = -1;
    if (e.key === "ArrowDown" || e.key === "ArrowRight") next = (at + 1) % SECTIONS.length;
    else if (e.key === "ArrowUp" || e.key === "ArrowLeft") next = (at - 1 + SECTIONS.length) % SECTIONS.length;
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = SECTIONS.length - 1;
    if (next < 0) return;
    e.preventDefault();
    setSection(SECTIONS[next].id);
    tabRefs.current[SECTIONS[next].id]?.focus();
  }

  const current = SECTIONS.find((s) => s.id === section) ?? SECTIONS[0];

  return (
    <div className="ow-settings">
      <div className="ow-settings-aside">
        <h1 className="ow-view-title">Settings</h1>
        <div
          className="ow-section-nav"
          role="tablist"
          aria-label="Settings sections"
          aria-orientation="vertical"
          onKeyDown={onTabKey}
        >
          {SECTIONS.map((s) => (
            <button
              key={s.id}
              ref={(el) => {
                tabRefs.current[s.id] = el;
              }}
              type="button"
              role="tab"
              id={`${tabIds}-tab-${s.id}`}
              aria-selected={section === s.id}
              aria-controls={`${tabIds}-panel`}
              tabIndex={section === s.id ? 0 : -1}
              className="ow-section-tab"
              onClick={() => setSection(s.id)}
            >
              {s.icon}
              {s.label}
            </button>
          ))}
        </div>
      </div>

      <div
        className="ow-settings-panel"
        role="tabpanel"
        id={`${tabIds}-panel`}
        aria-labelledby={`${tabIds}-tab-${section}`}
        key={section}
      >
        <h2>{current.label}</h2>
        <div className="ow-settings-alerts">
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
        </div>

        {section === "recording" && (
          <>
            <div className="ow-card-group">
              <Setting
                label={
                  <>
                    Clip length<span className="ow-sr-only"> (seconds)</span>
                  </>
                }
                htmlFor="settings-length"
                description={`How much of the game is kept ready to save, ${MIN_CLIP_SECONDS} to ${MAX_CLIP_SECONDS} seconds.`}
                wide
              >
                <input
                  className="ow-range"
                  type="range"
                  aria-label="Clip length"
                  min={MIN_CLIP_SECONDS}
                  max={MAX_CLIP_SECONDS}
                  step={1}
                  value={sliderLength}
                  style={{ "--fill": `${((sliderLength - MIN_CLIP_SECONDS) / (MAX_CLIP_SECONDS - MIN_CLIP_SECONDS)) * 100}%` } as CSSProperties}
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
              </Setting>
            </div>

            <div className="ow-card-group">
              <h3 className="ow-card-group-title">Quality</h3>
              <Setting label="Maximum height" description="Larger games are scaled down to this height.">
                <Segmented
                  label="Maximum height"
                  name="settings-height"
                  value={String(settings.maxHeight)}
                  options={MAX_HEIGHTS.map((h) => ({ value: String(h), label: `${h}p` }))}
                  onChange={(v) => void setField("maxHeight", Number(v))}
                />
              </Setting>
              <Setting label="Frame rate">
                <Segmented
                  label="Frame rate"
                  name="settings-fps"
                  value={String(settings.fps)}
                  options={FRAME_RATES.map((f) => ({ value: String(f), label: `${f} fps` }))}
                  onChange={(v) => void setField("fps", Number(v))}
                />
              </Setting>
              <Setting
                label="Picture quality"
                description="Higher keeps more detail and makes larger files. With NVIDIA and AMD graphics, calm scenes take less space than busy ones."
              >
                <Segmented
                  label="Picture quality"
                  name="settings-bitrate"
                  value={settings.bitrate}
                  options={BITRATES}
                  onChange={(v) => void setField("bitrate", v as BitratePreset)}
                />
              </Setting>
              <p className="ow-note">
                Changing these while a game is being recorded restarts the recording: the buffer starts again from
                then.
              </p>
            </div>

            <div className="ow-card-group">
              <h3 className="ow-card-group-title">General</h3>
              <SwitchSetting
                id="settings-autostart"
                label="Start with Windows"
                description="Overworld starts in the tray when you sign in."
                checked={settings.autostart}
                onChange={(on) => void setField("autostart", on)}
              />
              <SwitchSetting
                id="settings-sound"
                label="Play a sound when a clip is saved (or a save fails)"
                checked={settings.saveSound ?? true}
                onChange={(on) => void setField("saveSound", on)}
              />
              <SwitchSetting
                id="settings-ingame-notification"
                label="Show a notification over the game when a clip is saved"
                description="A small card at the top left of the game's screen. Shows over windowed, borderless and most full-screen games; in true exclusive full screen it may not be seen (use borderless or windowed full screen). Off: a Windows notification instead."
                checked={settings.ingameNotification ?? true}
                onChange={(on) => void setField("ingameNotification", on)}
              />
            </div>
          </>
        )}

        {section === "recording" && <FfmpegSetting />}

        {section === "audio" && (
          <div className="ow-card-group">
            <h3 className="ow-card-group-title">Clips</h3>
            <SwitchSetting
              id="settings-normalise-loudness"
              label="Normalise clip loudness"
              description="Each saved clip's sound is brought to the same loudness in the background, a few seconds after the save; quiet clips get louder, loud ones quieter. The separate tracks stay as recorded."
              checked={settings.normaliseLoudness ?? true}
              onChange={(on) => void setField("normaliseLoudness", on)}
            />
          </div>
        )}
        {section === "audio" && (
          <AudioSection
            settings={settings}
            mics={mics}
            micMissing={micMissing}
            audioApps={audioApps}
            legacy={legacy}
            appsFull={appsFull}
            appsError={appsError}
            exeDraft={exeDraft}
            setExeDraft={setExeDraft}
            volumeDraft={volumeDraft}
            setVolumeDraft={setVolumeDraft}
            onMicrophone={(id) => void setAudio("microphone", id)}
            onCommitVolume={commitVolume}
            onSuppression={(on) => void setAudio("micNoiseSuppression", on ? "on" : "off")}
            onGate={(enabled) => void setGate({ enabled })}
            thresholdDraft={thresholdDraft}
            setThresholdDraft={setThresholdDraft}
            onCommitThreshold={commitThreshold}
            onAllow={(exe) => void addAllowed(exe)}
            onDisallow={removeAllowed}
            onAddTyped={addTypedApp}
            onSurround={(on) => void setAudio("surroundCapture", on)}
          />
        )}

        {section === "games" && (
          <>
            <div className="ow-card-group">
              <div className="ow-setting-block ow-field">
                <div className="ow-setting-text">
                  <span className="ow-setting-label">Manually added games</span>
                  <p className="ow-setting-desc">Programs that are always treated as games, even if no store lists them.</p>
                </div>
                {settings.manualGames.length > 0 && (
                  <ul className="ow-list">
                    {settings.manualGames.map((path) => (
                      <li key={path} className="ow-list-item">
                        <span className="ow-list-text ow-selectable">{path}</span>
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
            </div>

            <div className="ow-card-group">
              <div className="ow-setting-block ow-field">
                <div className="ow-setting-text">
                  <span className="ow-setting-label">Ignored executables</span>
                  <p className="ow-note">Programs listed here are never treated as games.</p>
                </div>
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
            </div>
          </>
        )}

        {section === "hotkey" && (
          <div className="ow-card-group">
            <div className="ow-setting">
              <div className="ow-setting-text">
                <label className="ow-setting-label" htmlFor="settings-hotkey">
                  Save hotkey
                </label>
                <p className="ow-setting-desc">
                  Click the field, then press the new combination, or a mouse thumb or middle button (Esc
                  cancels). Works while a game has focus.
                </p>
              </div>
              <div className="ow-setting-control is-wide">
                <HotkeyInput
                  id="settings-hotkey"
                  value={settings.hotkey}
                  onChange={(hotkey) => {
                    if (hotkey === confirmed.current.screenshotHotkey) {
                      setHotkeyError(hotkeyClashMessage(hotkey, "screenshot hotkey", "save hotkey"));
                      return Promise.resolve(false);
                    }
                    return setField("hotkey", hotkey, "hotkey");
                  }}
                  suspendAppHotkey
                />
              </div>
            </div>
            {hotkeyError && (
              <p className="ow-error" role="alert" style={{ marginBottom: 16 }}>
                {hotkeyError}
              </p>
            )}
            {hotkeyProblem && !hotkeyError && (
              <p className="ow-error" role="alert" style={{ marginBottom: 16 }}>
                {hotkeyProblem}
              </p>
            )}
            <div className="ow-setting">
              <div className="ow-setting-text">
                <label className="ow-setting-label" htmlFor="settings-screenshot-hotkey">
                  Screenshot hotkey
                </label>
                <p className="ow-setting-desc">
                  Saves a picture of what is being recorded (the game, or the screen in desktop capture) to a
                  Screenshots folder next to the game's clips. Off when empty.
                </p>
              </div>
              <div className="ow-setting-control is-wide">
                <HotkeyInput
                  id="settings-screenshot-hotkey"
                  name="screenshot hotkey"
                  value={settings.screenshotHotkey ?? ""}
                  onChange={(hotkey) => {
                    if (hotkey === confirmed.current.hotkey) {
                      setScreenshotHotkeyError(hotkeyClashMessage(hotkey, "save hotkey", "screenshot hotkey"));
                      return Promise.resolve(false);
                    }
                    return setField("screenshotHotkey", hotkey, "screenshotHotkey");
                  }}
                  suspendAppHotkey
                />
                {settings.screenshotHotkey && (
                  <button
                    type="button"
                    className="ow-icon-button"
                    aria-label="Clear the screenshot hotkey"
                    data-tip="Clear"
                    onClick={() => void setField("screenshotHotkey", null, "screenshotHotkey")}
                  >
                    <CloseIcon size={16} />
                  </button>
                )}
              </div>
            </div>
            {screenshotHotkeyError && (
              <p className="ow-error" role="alert" style={{ marginBottom: 16 }}>
                {screenshotHotkeyError}
              </p>
            )}
            {screenshotProblem && !screenshotHotkeyError && (
              <p className="ow-error" role="alert" style={{ marginBottom: 16 }}>
                {screenshotProblem}
              </p>
            )}
          </div>
        )}

        {section === "storage" && (
          <div className="ow-card-group">
            <div className="ow-setting-block ow-field">
              <div className="ow-setting-text">
                <span className="ow-setting-label" id="settings-folder-label">
                  Clips folder
                </span>
                <p className="ow-setting-desc">Where saved clips go, one folder per game.</p>
              </div>
              <div className="ow-folder">
                <span className={settings.clipsDir ? "ow-folder-path" : "ow-folder-path ow-muted"}>
                  <FolderIcon size={16} />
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
            <MedalImportSetting disabled={!settings.clipsDir || pendingDir !== null} />
          </div>
        )}

        {section === "about" && <About embedded />}
      </div>
    </div>
  );
}

/** "Import from Medal…": copies Medal's clips into the library (see `MedalImport`). */
function MedalImportSetting({ disabled }: { disabled: boolean }) {
  const [showing, setShowing] = useState(false);
  return (
    <div className="ow-setting-block ow-field">
      <div className="ow-setting-text">
        <span className="ow-setting-label" id="settings-medal-label">
          Clips from Medal
        </span>
        <p className="ow-setting-desc">
          Copies the clips Medal saved on this PC into your library. Medal's own files are left as they are.
        </p>
      </div>
      <div className="ow-row">
        <button
          type="button"
          className="ow-button"
          onClick={() => setShowing(true)}
          disabled={disabled}
          aria-describedby="settings-medal-label"
        >
          Import from Medal…
        </button>
      </div>
      {showing && <MedalImport onClose={() => setShowing(false)} />}
    </div>
  );
}

/** FFmpeg: which one is in use, the download, "Use my own ffmpeg.exe" and back to the standard build. */
function FfmpegSetting() {
  const { status } = useFfmpeg();
  if (!status) return null;
  return (
    <div className="ow-card-group">
      <div className="ow-setting-block" role="group" aria-labelledby="settings-ffmpeg-label">
        <div className="ow-setting-text">
          <span className="ow-setting-label" id="settings-ffmpeg-label">
            FFmpeg
          </span>
          {status.current && (
            <p className="ow-setting-desc">
              {status.current.kind === "custom" ? "Your own file: " : "Standard download: "}
              <span className="ow-path">{status.current.path}</span>
            </p>
          )}
        </div>
        <FfmpegPanel status={status} settings />
      </div>
    </div>
  );
}

// ---- Rows ----

function Setting({
  label,
  htmlFor,
  description,
  descriptionId,
  wide = false,
  children,
}: {
  label: ReactNode;
  htmlFor?: string;
  description?: string;
  descriptionId?: string;
  wide?: boolean;
  children: ReactNode;
}) {
  return (
    <div className="ow-setting">
      <div className="ow-setting-text">
        {htmlFor ? (
          <label className="ow-setting-label" htmlFor={htmlFor}>
            {label}
          </label>
        ) : (
          <span className="ow-setting-label">{label}</span>
        )}
        {description && (
          <p className="ow-setting-desc" id={descriptionId}>
            {description}
          </p>
        )}
      </div>
      <div className={wide ? "ow-setting-control is-wide" : "ow-setting-control"}>{children}</div>
    </div>
  );
}

function SwitchSetting({
  id,
  label,
  description,
  checked,
  disabled = false,
  onChange,
}: {
  id: string;
  label: string;
  description?: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (on: boolean) => void;
}) {
  return (
    <div className="ow-setting">
      <div className="ow-setting-text">
        <label className="ow-setting-label" htmlFor={id}>
          {label}
        </label>
        {description && (
          <p className="ow-setting-desc" id={`${id}-desc`}>
            {description}
          </p>
        )}
      </div>
      <div className="ow-setting-control">
        <input
          id={id}
          type="checkbox"
          className="ow-switch"
          checked={checked}
          disabled={disabled}
          aria-describedby={description ? `${id}-desc` : undefined}
          onChange={(e) => onChange(e.target.checked)}
        />
      </div>
    </div>
  );
}

function Segmented({
  label,
  name,
  value,
  options,
  onChange,
}: {
  label: string;
  name: string;
  value: string;
  options: { value: string; label: string }[];
  onChange: (value: string) => void;
}) {
  return (
    <div className="ow-segmented" role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <label key={o.value} className="ow-segment">
          <input
            type="radio"
            name={name}
            value={o.value}
            checked={value === o.value}
            onChange={() => onChange(o.value)}
          />
          <span>{o.label}</span>
        </label>
      ))}
    </div>
  );
}

// ---- Audio ----

function AudioSection({
  settings,
  mics,
  micMissing,
  audioApps,
  legacy,
  appsFull,
  appsError,
  exeDraft,
  setExeDraft,
  volumeDraft,
  setVolumeDraft,
  onMicrophone,
  onCommitVolume,
  onSuppression,
  onGate,
  thresholdDraft,
  setThresholdDraft,
  onCommitThreshold,
  onAllow,
  onDisallow,
  onAddTyped,
  onSurround,
}: {
  settings: AppSettings;
  mics: AudioDevice[] | null;
  micMissing: boolean;
  audioApps: AudioApp[] | null;
  legacy: boolean;
  appsFull: boolean;
  appsError: string | null;
  exeDraft: string;
  setExeDraft: (s: string) => void;
  volumeDraft: number;
  setVolumeDraft: (n: number) => void;
  onMicrophone: (id: string | null) => void;
  onCommitVolume: () => void;
  onSuppression: (on: boolean) => void;
  onGate: (enabled: boolean) => void;
  thresholdDraft: number;
  setThresholdDraft: (db: number) => void;
  onCommitThreshold: () => void;
  onAllow: (exe: string) => void;
  onDisallow: (exe: string) => void;
  onAddTyped: () => void;
  onSurround: (on: boolean) => void;
}) {
  const mic = settings.audio.microphone;
  const allowed = settings.audio.allowedApps;
  const gate = gateOf(settings.audio);
  const thresholdFill = ((thresholdDraft - GATE_MIN_DB) / (GATE_MAX_DB - GATE_MIN_DB)) * 100;

  // Every application with sound (playing ones first, as listed), then allowed ones that
  // have none right now, so they can still be switched off.
  const fresh: AudioApp[] | null = audioApps && [
    ...audioApps,
    ...allowed
      .filter((exe) => !audioApps.some((a) => appKey(a.exe) === appKey(exe)))
      .map((exe) => ({ exe, name: exe, playing: false })),
  ];

  // The rows on screen. They are sorted when this section opens (the first list after it);
  // later lists keep every row in place (see mergeAppRows).
  const [rows, setRows] = useState<AudioApp[]>([]);
  const sorted = useRef(false);
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const frozen = hovered || focused;
  const freshKey = JSON.stringify(fresh);
  useEffect(() => {
    if (!fresh) return;
    const sortNow = !sorted.current;
    sorted.current = true;
    setRows((before) => mergeAppRows(before, fresh, frozen, sortNow));
    // `fresh` is rebuilt every render; its serialised form says when it really changed.
  }, [freshKey, frozen]);

  return (
    <>
      <div className="ow-card-group">
        <ul className="ow-list" style={{ margin: "16px 0 4px" }}>
          <li className="ow-list-item ow-list-fixed">
            <GamepadIcon size={18} />
            Game audio — always included
          </li>
        </ul>
        <Setting label="Microphone" htmlFor="settings-mic">
          <select
            id="settings-mic"
            className="ow-input"
            style={{ width: 260 }}
            value={mic ?? NO_MIC}
            disabled={mics === null}
            onChange={(e) => onMicrophone(e.target.value === NO_MIC ? null : e.target.value)}
          >
            {mics?.map((d) => (
              <option key={d.id} value={d.id}>
                {d.name}
              </option>
            ))}
            {micMissing && mic !== null && <option value={mic}>Saved microphone (not connected)</option>}
            <option value={NO_MIC}>No microphone</option>
          </select>
        </Setting>
        <Setting
          label="Microphone volume"
          htmlFor="settings-volume"
          description={volumeDraft > MIC_VOLUME_UNITY ? MIC_BOOST_HINT : undefined}
          descriptionId="settings-volume-hint"
          wide
        >
          <div className="ow-range-marked">
            <input
              id="settings-volume"
              className="ow-range"
              type="range"
              min={0}
              max={MIC_VOLUME_MAX}
              step={1}
              value={volumeDraft}
              aria-valuetext={`${volumeDraft} %`}
              aria-describedby={
                volumeDraft > MIC_VOLUME_UNITY ? "settings-volume-mark settings-volume-hint" : "settings-volume-mark"
              }
              style={{ "--fill": `${(volumeDraft / MIC_VOLUME_MAX) * 100}%` } as CSSProperties}
              disabled={mic === null}
              onChange={(e) => setVolumeDraft(Number(e.target.value))}
              onPointerUp={onCommitVolume}
              onKeyUp={onCommitVolume}
              onBlur={onCommitVolume}
            />
            <span
              id="settings-volume-mark"
              className="ow-range-mark"
              style={{ left: `${(MIC_VOLUME_UNITY / MIC_VOLUME_MAX) * 100}%` }}
            >
              100 % — as recorded
            </span>
          </div>
          <span className="ow-range-value ow-range-percent">{volumeDraft} %</span>
        </Setting>
        <SwitchSetting
          id="settings-noise-suppression"
          label="Noise suppression"
          description="Removes steady background noise such as fans, hum and keyboard clatter from your voice."
          checked={settings.audio.micNoiseSuppression === "on"}
          disabled={mic === null}
          onChange={onSuppression}
        />
        <SwitchSetting
          id="settings-noise-gate"
          label="Noise gate"
          description="Silences the microphone while you are not speaking: it opens when your voice is louder than the threshold."
          checked={gate.enabled}
          disabled={mic === null}
          onChange={onGate}
        />
        <Setting label="Gate threshold" htmlFor="settings-gate-threshold" wide>
          <input
            id="settings-gate-threshold"
            className="ow-range"
            type="range"
            min={GATE_MIN_DB}
            max={GATE_MAX_DB}
            step={1}
            value={thresholdDraft}
            aria-valuetext={`${thresholdDraft} dB`}
            style={{ "--fill": `${thresholdFill}%` } as CSSProperties}
            disabled={mic === null || !gate.enabled}
            onChange={(e) => setThresholdDraft(Number(e.target.value))}
            onPointerUp={onCommitThreshold}
            onKeyUp={onCommitThreshold}
            onBlur={onCommitThreshold}
          />
          <span className="ow-range-value ow-range-db">{thresholdDraft} dB</span>
        </Setting>
        <MicTest disabled={mic === null} gateEnabled={gate.enabled} thresholdDb={thresholdDraft} />
      </div>

      <fieldset className="ow-card-group" disabled={legacy}>
        <legend className="ow-card-group-title">Other applications</legend>
        <div className="ow-setting-block">
          <p className="ow-note">
            Game audio and the selected microphone are always recorded. Other applications are recorded only
            when switched on.
          </p>
          {legacy && <p className="ow-note">On this version of Windows, clips include all system sound.</p>}
          {rows.length > 0 ? (
            <ul
              className="ow-list ow-app-list"
              aria-label="Applications"
              onPointerEnter={() => setHovered(true)}
              onPointerLeave={() => setHovered(false)}
              onFocus={() => setFocused(true)}
              onBlur={(e) => {
                if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setFocused(false);
              }}
            >
              {rows.map((app) => {
                const isAllowed = allowed.some((a) => appKey(a) === appKey(app.exe));
                return (
                  <li key={appKey(app.exe)} className="ow-list-item">
                    <label className="ow-check ow-app">
                      <input
                        type="checkbox"
                        className="ow-switch"
                        checked={isAllowed}
                        disabled={!isAllowed && appsFull}
                        onChange={(e) => (e.target.checked ? onAllow(app.exe) : onDisallow(app.exe))}
                      />
                      <span className="ow-list-text">{app.name}</span>
                      {app.name.toLowerCase() !== app.exe.toLowerCase() && (
                        <span className="ow-muted ow-app-exe">{app.exe}</span>
                      )}
                      {app.playing && <span className="ow-chip-playing">playing</span>}
                    </label>
                  </li>
                );
              })}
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
              onKeyDown={onEnter(onAddTyped)}
            />
            <button
              type="button"
              className="ow-button"
              disabled={appsFull || exeDraft.trim() === ""}
              onClick={onAddTyped}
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
        </div>
      </fieldset>

      <div className="ow-card-group">
        <h3 className="ow-card-group-title">Surround</h3>
        <SwitchSetting
          id="settings-surround-capture"
          label="Record surround devices channel by channel (experimental)"
          description="For 5.1/7.1 and virtual-surround headsets whose clips are too quiet. Not yet tested on real hardware."
          checked={settings.audio.surroundCapture ?? false}
          onChange={onSurround}
        />
      </div>

      <p className="ow-note">
        Adding or removing the microphone or applications, or switching surround recording, while a game is running
        restarts the recording buffer.
      </p>
    </>
  );
}
