// First-run setup view: clips folder, save hotkey, clip length, microphone.

import { useEffect, useState, type FormEvent } from "react";
import { completeSetup, listMicrophones, pickFolder } from "../api";
import { HotkeyInput } from "../components/HotkeyInput";
import { AppMark } from "../components/Icons";
import { errorMessage } from "../lib/errors";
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
}

export default function Setup({ onComplete }: Props) {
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
