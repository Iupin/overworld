// The hero header: the recorded game's logo or name over its artwork, the live recorder
// status with the "Whole desktop" switch beside it, "Save clip" (the tray and hotkey save)
// and "Don't record this" (not while the whole desktop is recorded).

import { convertFileSrc } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { ignoreCurrentGame, saveClipNow } from "../api";
import { desktopOf } from "../lib/desktop";
import { errorMessage } from "../lib/errors";
import { hotkeyKeys, hotkeyLabel } from "../lib/hotkeys";
import DesktopControls from "./DesktopControls";
import { useFfmpeg } from "./Ffmpeg";
import type { RecorderStatus, Settings, Theme, VideoEncoder } from "../types";
import { EyeOffIcon, MicIcon, RecordIcon } from "./Icons";

const ENCODER_NAMES: Record<VideoEncoder, string> = {
  nvenc: "NVENC",
  amf: "AMF",
  qsv: "Quick Sync",
  cpu: "CPU encoder",
};

function stateLabel(s: RecorderStatus): string {
  switch (s.state) {
    case "buffering":
      return "Buffering";
    case "paused":
      return "Paused";
    case "idle":
      return "Idle";
    case "failed":
      return s.message;
  }
}

function overline(s: RecorderStatus | null): string {
  switch (s?.state) {
    case "buffering":
      return "Now recording";
    case "paused":
      return "Recording paused";
    case "failed":
      return "Recording stopped";
    default:
      return "Overworld";
  }
}

/** The name the muted chip uses for a slot label: the game for its own slot (and for the
 *  whole desktop's, where the muted sound is the game's), an allowed app by its program. */
function mutedName(label: string, gameName: string): string {
  return label === "Game" || label === "System sound" ? gameName : label;
}

interface Props {
  status: RecorderStatus | null;
  statusError: string | null;
  settings: Settings;
  /** The theme on screen; its logo is shown when it belongs to the recorded game. */
  theme: Theme | null;
  onSettingsChange: (settings: Settings) => void;
}

/** The status the engine shows while FFmpeg is missing (engine::FFMPEG_MISSING_MESSAGE). */
export const FFMPEG_MISSING_STATUS = "FFmpeg is needed to record";

export default function Hero({
  status,
  statusError,
  settings,
  theme,
  onSettingsChange,
}: Props) {
  const ffmpeg = useFfmpeg();
  const needsFfmpeg =
    status?.state === "failed" && status.message === FFMPEG_MISSING_STATUS;
  const buffering = status?.state === "buffering" ? status : null;
  const game =
    status?.state === "buffering" || status?.state === "paused"
      ? status.game
      : null;
  const desktop = desktopOf(status);
  // Not offered while the whole desktop is recorded: there is no game window to leave out.
  const canIgnore =
    game !== null && !desktop && !(settings.desktopCapture ?? false);
  const [confirmIgnore, setConfirmIgnore] = useState(false);
  const [ignoreError, setIgnoreError] = useState<string | null>(null);
  const [ignoring, setIgnoring] = useState(false);
  const [saving, setSaving] = useState(false);
  const [logoFailed, setLogoFailed] = useState(false);

  // A new or no game closes a pending confirmation.
  const gameId = game?.id ?? null;
  useEffect(() => {
    setConfirmIgnore(false);
    setIgnoreError(null);
  }, [gameId]);

  const logoPath = game && theme?.gameId === game.id ? theme.logoPath : null;
  useEffect(() => setLogoFailed(false), [logoPath]);

  async function ignoreGame() {
    setIgnoring(true);
    try {
      onSettingsChange(await ignoreCurrentGame());
      setConfirmIgnore(false);
      setIgnoreError(null);
    } catch (e) {
      setIgnoreError(errorMessage(e));
    } finally {
      setIgnoring(false);
    }
  }

  async function saveClip() {
    setSaving(true);
    try {
      await saveClipNow();
    } catch {
      // The save flow reports its own failure (clip-save-failed), shown as a toast.
    } finally {
      setSaving(false);
    }
  }

  const statusText = status ? stateLabel(status) : statusError;
  const canSave = buffering !== null && !saving;
  const saveTip = buffering
    ? `Save the last ${settings.clipSeconds} seconds (${hotkeyLabel(settings.hotkey)})`
    : "Nothing is being recorded";

  return (
    <section className="ow-hero" aria-label="Recorder">
      <div className="ow-hero-art" aria-hidden="true">
        <span data-layer="a" />
        <span data-layer="b" />
      </div>
      <div className="ow-hero-main">
        <p className="ow-overline">{overline(status)}</p>
        {game ? (
          logoPath && !logoFailed ? (
            <h2 className="ow-hero-title">
              <img
                className="ow-hero-logo"
                src={convertFileSrc(logoPath)}
                alt={game.name}
                onError={() => setLogoFailed(true)}
              />
            </h2>
          ) : (
            <h2 className="ow-hero-title">{game.name}</h2>
          )
        ) : (
          <h2 className="ow-hero-title is-quiet">No game running</h2>
        )}
        <div className="ow-status-row">
          <div className="ow-status" role="status">
            {statusText && (
              <span
                className="ow-pill"
                data-state={status?.state ?? "failed"}
                data-tip={
                  status?.state === "failed" || !status ? statusText : undefined
                }
              >
                <span className="ow-status-dot" aria-hidden="true" />
                <span className="ow-pill-state">{statusText}</span>
                {buffering && (
                  <>
                    {desktop && (
                      <>
                        <span className="ow-pill-sep" aria-hidden="true" />
                        <span className="ow-pill-detail">Desktop</span>
                      </>
                    )}
                    <span className="ow-pill-sep" aria-hidden="true" />
                    <span className="ow-pill-detail">
                      {ENCODER_NAMES[buffering.encoder]}
                    </span>
                    <span className="ow-pill-sep" aria-hidden="true" />
                    <span className="ow-pill-detail">
                      Last {settings.clipSeconds} s
                    </span>
                  </>
                )}
              </span>
            )}
            {buffering?.interrupted && (
              <span
                className="ow-chip ow-chip-warn"
                data-tip="Nothing new is recorded right now. Overworld keeps trying and records again by itself"
              >
                Capture interrupted — retrying
              </span>
            )}
            {buffering && !buffering.audio && (
              <span className="ow-chip ow-chip-warn">
                {desktop ? "No sound" : "No game audio"}
              </span>
            )}
            {desktop?.monitorMissing && (
              <span
                className="ow-chip ow-chip-warn"
                data-tip="The chosen screen comes back when it is connected again"
              >
                Chosen screen not connected: recording the primary
              </span>
            )}
            {desktop && settings.audio.allowedApps.length > 0 && (
              <span
                className="ow-chip"
                data-tip={`The whole desktop records all sound on one track, ${settings.audio.allowedApps.join(", ")} included`}
              >
                No separate app tracks
              </span>
            )}
            {buffering && buffering.missingAudio.length > 0 && (
              <span className="ow-chip ow-chip-warn">
                Missing: {buffering.missingAudio.join(", ")}
              </span>
            )}
            {buffering?.mutedAudio?.map((label) => (
              <span
                key={label}
                className="ow-chip ow-chip-warn"
                data-tip="Muted sound cannot be recorded. Unmute it in Windows: Settings → System → Sound → Volume mixer"
              >
                {mutedName(label, buffering.game.name)} is muted in the Windows
                volume mixer
              </span>
            ))}
            {buffering?.micLive && (
              <span
                className="ow-mic"
                title="Microphone is being recorded"
                aria-label="Microphone is being recorded"
                role="img"
              >
                <MicIcon size={16} />
              </span>
            )}
          </div>
          <DesktopControls
            settings={settings}
            onSettingsChange={onSettingsChange}
          />
        </div>
      </div>

      <div className="ow-hero-actions">
        {needsFfmpeg && (
          <button
            type="button"
            className="ow-button"
            onClick={ffmpeg.openDialog}
          >
            Get FFmpeg
          </button>
        )}
        <span data-tip={saveTip}>
          <button
            type="button"
            className="ow-button ow-button-primary ow-save"
            disabled={!canSave}
            aria-describedby="hero-save-hint"
            onClick={() => void saveClip()}
          >
            <RecordIcon size={18} />
            Save clip
            <span className="ow-kbd-group" aria-hidden="true">
              {hotkeyKeys(settings.hotkey).map((key) => (
                <kbd key={key} className="ow-kbd">
                  {key}
                </kbd>
              ))}
            </span>
          </button>
        </span>
        <span id="hero-save-hint" className="ow-sr-only">
          {buffering
            ? `Hotkey ${hotkeyLabel(settings.hotkey)}`
            : "Nothing is being recorded"}
        </span>
        {canIgnore && !confirmIgnore && (
          <button
            type="button"
            className="ow-button ow-button-quiet ow-button-small"
            data-tip="Never treat this program as a game"
            onClick={() => setConfirmIgnore(true)}
          >
            <EyeOffIcon size={15} />
            Don't record this
          </button>
        )}
        {canIgnore && game && confirmIgnore && (
          <div
            className="ow-confirm ow-popover"
            role="group"
            aria-label="Stop recording this program?"
          >
            <span>
              Stop recording {game.name} and never treat this program as a game?
            </span>
            <div className="ow-row">
              <button
                type="button"
                className="ow-button ow-button-primary"
                disabled={ignoring}
                onClick={() => void ignoreGame()}
              >
                Don't record
              </button>
              <button
                type="button"
                className="ow-button"
                disabled={ignoring}
                onClick={() => setConfirmIgnore(false)}
              >
                Cancel
              </button>
            </div>
            {ignoreError && (
              <p className="ow-error" role="alert">
                {ignoreError}
              </p>
            )}
          </div>
        )}
      </div>
    </section>
  );
}
