// First-run setup: step 1 gets FFmpeg (the download starts by itself; it can be finished
// later), step 2 asks for the clips folder, save hotkey, clip length and microphone.

import { useEffect, useState, type FormEvent } from "react";
import { completeSetup, listMicrophones, pickFolder } from "../api";
import { FfmpegPanel } from "../components/Ffmpeg";
import { HotkeyInput } from "../components/HotkeyInput";
import { AppMark } from "../components/Icons";
import { errorMessage } from "../lib/errors";
import { isRunning, type FfmpegStatus } from "../lib/ffmpeg";
import type { AudioDevice, Settings } from "../types";

// Not Alt+F10: NVIDIA's overlay holds it on most NVIDIA systems.
const DEFAULT_HOTKEY = "Ctrl+Shift+F8";
const DEFAULT_CLIP_SECONDS = 30;
const MIN_CLIP_SECONDS = 15;
const MAX_CLIP_SECONDS = 300;
/** Select value for "No microphone" (device ids are never empty). */
const NO_MIC = "";

interface Props {
  onComplete: (settings: Settings) => void;
  /** FFmpeg's status (null until known). */
  ffmpeg: FfmpegStatus | null;
}

export default function Setup({ onComplete, ffmpeg }: Props) {
  const [step, setStep] = useState<"ffmpeg" | "details">("ffmpeg");
  if (step === "ffmpeg") {
    return <FfmpegStep ffmpeg={ffmpeg} onNext={() => setStep("details")} />;
  }
  return <SetupDetails onComplete={onComplete} />;
}

/** Step 1: what FFmpeg is, and its download (started at once). */
function FfmpegStep({ ffmpeg, onNext }: { ffmpeg: FfmpegStatus | null; onNext: () => void }) {
  const ready = ffmpeg?.current != null;
  const running = ffmpeg !== null && isRunning(ffmpeg.job);
  return (
    <main className="ow-setup">
      <div className="ow-setup-card">
        <div className="ow-setup-head">
          <AppMark size={44} />
          <h1 className="ow-setup-title">Welcome to Overworld</h1>
          <p className="ow-muted">Step 1 of 2: FFmpeg</p>
        </div>
        {ffmpeg ? (
          <FfmpegPanel status={ffmpeg} autoStart />
        ) : (
          <p className="ow-muted" role="status">
            Looking for FFmpeg…
          </p>
        )}
        <div className="ow-setup-actions">
          {ready ? (
            <button type="button" className="ow-button ow-button-primary" onClick={onNext}>
              Continue
            </button>
          ) : (
            <>
              <span className="ow-hint">
                {running
                  ? "You can go on: the download continues in the background."
                  : "Without FFmpeg you can browse your clips, but recording is off."}
              </span>
              <button type="button" className="ow-button" onClick={onNext}>
                Finish later
              </button>
            </>
          )}
        </div>
      </div>
    </main>
  );
}

/** Step 2: clips folder, save hotkey, clip length, microphone. */
function SetupDetails({ onComplete }: { onComplete: (settings: Settings) => void }) {
  const [clipsDir, setClipsDir] = useState<string | null>(null);
  const [hotkey, setHotkey] = useState(DEFAULT_HOTKEY);
  const [clipSeconds, setClipSeconds] = useState(String(DEFAULT_CLIP_SECONDS));
  const [mics, setMics] = useState<AudioDevice[]>([]);
  /** undefined until the microphone list has loaded (or failed). */
  const [mic, setMic] = useState<string | undefined>(undefined);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    let cancelled = false;
    listMicrophones()
      .then((devices) => {
        if (cancelled) return;
        setMics(devices);
        setMic(devices.find((d) => d.isDefault)?.id ?? NO_MIC);
      })
      .catch((e) => {
        if (cancelled) return;
        setError(errorMessage(e));
        setMic(NO_MIC);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  async function browse() {
    try {
      const dir = await pickFolder();
      if (dir) setClipsDir(dir);
    } catch (e) {
      setError(errorMessage(e));
    }
  }

  const seconds = Number(clipSeconds);
  const lengthValid =
    Number.isInteger(seconds) && seconds >= MIN_CLIP_SECONDS && seconds <= MAX_CLIP_SECONDS;
  const canFinish = clipsDir !== null && lengthValid && mic !== undefined && !saving;

  async function finish(e: FormEvent) {
    e.preventDefault();
    if (!canFinish || clipsDir === null || mic === undefined) return;
    setSaving(true);
    setError(null);
    try {
      const settings = await completeSetup(clipsDir, hotkey, seconds, mic === NO_MIC ? null : mic);
      onComplete(settings);
    } catch (err) {
      setError(errorMessage(err));
      setSaving(false);
    }
  }

  return (
    <main className="ow-setup">
      <form className="ow-setup-card" onSubmit={finish}>
        <div className="ow-setup-head">
          <AppMark size={44} />
          <h1 className="ow-setup-title">Welcome to Overworld</h1>
          <p className="ow-muted">Step 2 of 2: your clips</p>
          <p>
            Overworld keeps the last moments of your game ready to save with one key. You can
            change all of this later in Settings.
          </p>
        </div>

        <div className="ow-field">
          <span className="ow-label" id="setup-folder-label">
            Clips folder
          </span>
          <div className="ow-folder">
            <span className={clipsDir ? "ow-folder-path" : "ow-folder-path ow-muted"}>
              {clipsDir ?? "No folder chosen"}
            </span>
            <button
              type="button"
              className="ow-button"
              onClick={browse}
              aria-describedby="setup-folder-label"
            >
              Browse
            </button>
          </div>
        </div>

        <div className="ow-field">
          <label className="ow-label" htmlFor="setup-hotkey">
            Save hotkey
          </label>
          <HotkeyInput id="setup-hotkey" value={hotkey} onChange={setHotkey} />
        </div>

        <div className="ow-field">
          <label className="ow-label" htmlFor="setup-length">
            Clip length (seconds)
          </label>
          <input
            id="setup-length"
            className="ow-input"
            type="number"
            min={MIN_CLIP_SECONDS}
            max={MAX_CLIP_SECONDS}
            step={1}
            value={clipSeconds}
            onChange={(e) => setClipSeconds(e.target.value)}
            aria-invalid={!lengthValid}
          />
          {!lengthValid && (
            <span className="ow-hint">
              Between {MIN_CLIP_SECONDS} and {MAX_CLIP_SECONDS} seconds.
            </span>
          )}
        </div>

        <div className="ow-field">
          <label className="ow-label" htmlFor="setup-mic">
            Microphone
          </label>
          <select
            id="setup-mic"
            className="ow-input"
            value={mic ?? NO_MIC}
            disabled={mic === undefined}
            onChange={(e) => setMic(e.target.value)}
          >
            {mics.map((d) => (
              <option key={d.id} value={d.id}>
                {d.name}
              </option>
            ))}
            <option value={NO_MIC}>No microphone</option>
          </select>
        </div>

        {error && (
          <p className="ow-error" role="alert">
            {error}
          </p>
        )}

        <button type="submit" className="ow-button ow-button-primary" disabled={!canFinish}>
          Finish
        </button>
      </form>
    </main>
  );
}
