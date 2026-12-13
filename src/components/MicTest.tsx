// Settings → Audio → "Test microphone": plays the microphone back with the recording's volume,
// noise suppression and gate (in the backend) and shows its level. The test stops when the
// button is pressed again, when this component unmounts (the Audio section or Settings is
// left), when the window is hidden or minimised, and on the backend's own limits (2 minutes,
// a device that fails), which arrive as `mic-test-ended`.

import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { onMicLevel, onMicTestEnded, previewMicThreshold, startMicTest, stopMicTest } from "../api";
import { errorMessage } from "../lib/errors";
import { onVisibilityChange } from "../lib/visibility";
import type { MicLevel } from "../types";

/** The bottom of the meter's scale; quieter levels sit at the bottom. */
export const METER_MIN_DB = -70;
const METER_MAX_DB = 0;
/** Levels at or below this are shown as "Silent". */
const SILENT_DB = -90;

type Phase = "idle" | "starting" | "testing";

/** Position of a level on the meter, 0..100 (%). */
const position = (db: number) =>
  ((Math.min(METER_MAX_DB, Math.max(METER_MIN_DB, db)) - METER_MIN_DB) / (METER_MAX_DB - METER_MIN_DB)) * 100;

interface Props {
  /** No microphone is selected. */
  disabled: boolean;
  gateEnabled: boolean;
  /** The gate threshold as the slider shows it (also while it is being dragged). */
  thresholdDb: number;
}

export default function MicTest({ disabled, gateEnabled, thresholdDb }: Props) {
  const [phase, setPhase] = useState<Phase>("idle");
  const [level, setLevel] = useState<MicLevel | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  // The running test's id; null while none runs or while it is starting.
  const testId = useRef<number | null>(null);
  // Bumped by every start and stop: a start that resolves after a newer start or a stop
  // belongs to a test nobody wants any more.
  const generation = useRef(0);
  // Tests that ended before their start resolved here.
  const endedEarly = useRef(new Set<number>());
  const phaseRef = useRef<Phase>("idle");
  phaseRef.current = phase;

  const stop = useCallback(() => {
    generation.current++;
    const wasRunning = phaseRef.current !== "idle";
    testId.current = null;
    phaseRef.current = "idle";
    setPhase("idle");
    setLevel(null);
    if (wasRunning) void stopMicTest().catch(() => {});
  }, []);

  const start = useCallback(() => {
    const mine = ++generation.current;
    setError(null);
    setNote(null);
    setLevel(null);
    setPhase("starting");
    startMicTest()
      .then((id) => {
        if (mine !== generation.current) {
          // Cancelled while it was starting (stopped, section left, window hidden).
          void stopMicTest().catch(() => {});
          return;
        }
        if (endedEarly.current.has(id)) {
          setPhase("idle");
          return;
        }
        testId.current = id;
        setPhase("testing");
      })
      .catch((e) => {
        if (mine !== generation.current) return;
        setError(errorMessage(e));
        setPhase("idle");
      });
  }, []);

  // Events of the running test; others (an earlier test's end) are ignored.
  useEffect(() => {
    let alive = true;
    const unlisten: (() => void)[] = [];
    const keep = (p: Promise<() => void>) => void p.then((u) => (alive ? unlisten.push(u) : u())).catch(() => {});
    keep(
      onMicLevel((l) => {
        if (l.id === testId.current) setLevel(l);
      }),
    );
    keep(
      onMicTestEnded((ended) => {
        if (ended.id !== testId.current) {
          if (testId.current === null && phaseRef.current === "starting") endedEarly.current.add(ended.id);
          return;
        }
        testId.current = null;
        setPhase("idle");
        setLevel(null);
        if (ended.reason === "error") setError(ended.message ?? "The microphone test stopped.");
        if (ended.reason === "timeout") setNote("The test stopped after 2 minutes.");
      }),
    );
    return () => {
      alive = false;
      unlisten.forEach((u) => u());
    };
  }, []);

  // While the threshold slider is dragged, the running test's gate follows it (not saved
  // until the slider is released).
  useEffect(() => {
    if (phase === "testing" && gateEnabled) void previewMicThreshold(thresholdDb).catch(() => {});
  }, [phase, gateEnabled, thresholdDb]);

  // Never left running unseen: stop on hide and on unmount.
  useEffect(
    () =>
      onVisibilityChange((visible) => {
        if (!visible) stop();
      }),
    [stop],
  );
  useEffect(() => stop, [stop]);

  const running = phase !== "idle";
  const db = level?.db ?? METER_MIN_DB - 1;
  const silent = !level || level.db <= SILENT_DB;
  const shownDb = Math.round(Math.max(METER_MIN_DB, db));
  const gateText = gateEnabled && level ? (level.gateOpen ? "gate open" : "gate closed") : null;
  const valueText = silent ? "Silent" : `${shownDb} dB`;

  return (
    <div className="ow-setting-block ow-mic-test">
      <div className="ow-row">
        <button
          type="button"
          className={running ? "ow-button" : "ow-button ow-button-primary"}
          disabled={disabled && !running}
          aria-pressed={running}
          onClick={running ? stop : start}
        >
          {running ? "Stop test" : "Test microphone"}
        </button>
        <p className="ow-setting-desc">
          {running
            ? "Use headphones to avoid feedback."
            : "Hear yourself as you will be recorded: with the volume, noise suppression and gate above."}
        </p>
      </div>
      {running && (
        <div className="ow-meter-row">
          <div className="ow-meter-column">
            <div
              className={gateEnabled && level && !level.gateOpen ? "ow-meter is-gated" : "ow-meter"}
              role="meter"
              aria-label="Microphone level"
              aria-valuemin={METER_MIN_DB}
              aria-valuemax={METER_MAX_DB}
              aria-valuenow={level ? shownDb : METER_MIN_DB}
              aria-valuetext={gateText ? `${valueText}, ${gateText}` : valueText}
            >
              <div className="ow-meter-fill" style={{ "--level": `${level ? position(db) : 0}%` } as CSSProperties} />
              {level && level.peakDb > METER_MIN_DB && (
                <div className="ow-meter-peak" style={{ left: `${position(level.peakDb)}%` } as CSSProperties} />
              )}
              {gateEnabled && (
                <div
                  className="ow-meter-threshold"
                  style={{ left: `${position(thresholdDb)}%` }}
                  title={`Gate threshold ${Math.round(thresholdDb)} dB`}
                />
              )}
            </div>
            <div className="ow-meter-scale" aria-hidden="true">
              <span>{METER_MIN_DB} dB</span>
              <span>0 dB</span>
            </div>
          </div>
          <span className="ow-meter-value" aria-hidden="true">
            {level ? valueText : "…"}
          </span>
          {gateEnabled && level && (
            <span className={level.gateOpen ? "ow-gate-state is-open" : "ow-gate-state"}>
              {level.gateOpen ? "Gate open" : "Gate closed"}
            </span>
          )}
        </div>
      )}
      {running && level && !level.playback && (
        <p className="ow-note">
          Playback is muted while a recording could capture it (a game recorded with all system sound, or an application
          that started Overworld is recorded), so your voice does not land in the clip twice. The meter still works.
        </p>
      )}
      {note && <p className="ow-note">{note}</p>}
      {error && (
        <p className="ow-error" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
