// Routing between Setup | Library | Settings | About, and the header with the recorder status.

import { Fragment, useCallback, useEffect, useRef, useState } from "react";
import {
  getSettings,
  getStatus,
  getTheme,
  ignoreCurrentGame,
  onClipSaved,
  onClipSaveFailed,
  onStatusChanged,
  onThemeChanged,
} from "./api";
import { errorMessage } from "./lib/errors";
import { keepListening } from "./lib/listeners";
import GameRail from "./components/GameRail";
import { applyTheme } from "./theme";
import type { RecorderStatus, Settings as AppSettings } from "./types";
import About from "./views/About";
import Library from "./views/Library";
import Settings from "./views/Settings";
import Setup from "./views/Setup";

type View = "library" | "settings" | "about";

const NAV: { view: View; label: string }[] = [
  { view: "library", label: "Library" },
  { view: "settings", label: "Settings" },
  { view: "about", label: "About" },
];

export default function App() {
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [status, setStatus] = useState<RecorderStatus | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);
  // The last failed save (hotkey, tray or button), shown until dismissed or a clip is saved.
  // Windows may hide the toast during a game; this stays.
  const [saveError, setSaveError] = useState<string | null>(null);
  const [view, setView] = useState<View>("library");
  // Once an event has arrived, the initial fetch is stale and must not overwrite it.
  const statusEventSeen = useRef(false);
  const themeEventSeen = useRef(false);
  // The game picked in the Library's rail (null = All clips). While one is picked its theme
  // stays applied; live theme changes apply again once All clips is picked.
  const [railGame, setRailGame] = useState<string | null>(null);
  const railGameRef = useRef<string | null>(null);
  const themeRequest = useRef(0);
  const [railReload, setRailReload] = useState(0);

  const selectRailGame = useCallback((gameId: string | null) => {
    if (gameId === railGameRef.current) return;
    railGameRef.current = gameId;
    setRailGame(gameId);
    const request = ++themeRequest.current;
    // getTheme(null) is the live theme. A failed theme keeps the current colours.
    getTheme(gameId)
      .then((t) => request === themeRequest.current && applyTheme(t))
      .catch(() => {});
  }, []);
  const reloadRail = useCallback(() => setRailReload((n) => n + 1), []);

  useEffect(() => {
    let cancelled = false;
    getSettings()
      .then((s) => !cancelled && setSettings(s))
      .catch((e) => !cancelled && setLoadError(errorMessage(e)));
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    // A failed subscription only means no live updates; the initial fetch still shows state.
    const stopListening = keepListening([
      onStatusChanged((s) => {
        statusEventSeen.current = true;
        setStatus(s);
      }),
      onClipSaveFailed((f) => setSaveError(f.message)),
      onClipSaved(() => setSaveError(null)),
      onThemeChanged((t) => {
        themeEventSeen.current = true;
        if (railGameRef.current !== null) return;
        themeRequest.current++; // newer than any pending getTheme(null)
        applyTheme(t);
      }),
    ]);

    getStatus().then(
      (s) => {
        if (cancelled) return;
        if (!statusEventSeen.current) setStatus(s);
        const game = s.state === "buffering" || s.state === "paused" ? s.game.id : null;
        getTheme(game).then(
          (t) => {
            if (!cancelled && !themeEventSeen.current && railGameRef.current === null) applyTheme(t);
          },
          // A theme that fails to load keeps the current colours; it is not a status error.
          () => {},
        );
      },
      (e) => {
        if (!cancelled && !statusEventSeen.current) setStatusError(errorMessage(e));
      },
    );

    return () => {
      cancelled = true;
      stopListening();
    };
  }, []);

  if (loadError) {
    return (
      <main className="ow-centered">
        <p className="ow-error" role="alert">
          Could not load settings: {loadError}
        </p>
      </main>
    );
  }
  if (!settings) return <main className="ow-centered" aria-busy="true" />;
  if (!settings.setupComplete) return <Setup onComplete={setSettings} />;

  return (
    <div className="ow-shell">
      <Header
        status={status}
        statusError={statusError}
        saveError={saveError}
        onDismissSaveError={() => setSaveError(null)}
        onSettingsChange={setSettings}
      />
      <nav className="ow-rail" aria-label="Main">
        {NAV.map(({ view: v, label }) => (
          <Fragment key={v}>
            <button
              type="button"
              className={`ow-rail-item ow-rail-${v}`}
              aria-current={view === v ? "page" : undefined}
              onClick={() => setView(v)}
            >
              {label}
            </button>
            {v === "library" && view === "library" && (
              <GameRail selected={railGame} onSelect={selectRailGame} reloadKey={railReload} />
            )}
          </Fragment>
        ))}
      </nav>
      <main className="ow-main">
        {view === "library" && <Library gameId={railGame} onLibraryMutated={reloadRail} />}
        {view === "settings" && <Settings settings={settings} onChange={setSettings} />}
        {view === "about" && <About />}
      </main>
    </div>
  );
}

function statusText(s: RecorderStatus): string {
  switch (s.state) {
    case "buffering":
      return `Buffering: ${s.game.name}`;
    case "paused":
      return `Paused: ${s.game.name}`;
    case "idle":
      return "Idle";
    case "failed":
      return s.message;
  }
}

function Header({
  status,
  statusError,
  saveError,
  onDismissSaveError,
  onSettingsChange,
}: {
  status: RecorderStatus | null;
  statusError: string | null;
  saveError: string | null;
  onDismissSaveError: () => void;
  onSettingsChange: (settings: AppSettings) => void;
}) {
  const buffering = status?.state === "buffering" ? status : null;
  const text = status ? statusText(status) : statusError;
  const game = status?.state === "buffering" || status?.state === "paused" ? status.game : null;
  const [confirmIgnore, setConfirmIgnore] = useState(false);
  const [ignoreError, setIgnoreError] = useState<string | null>(null);
  const [ignoring, setIgnoring] = useState(false);
  // A new or no game closes a pending confirmation.
  const gameId = game?.id ?? null;
  useEffect(() => {
    setConfirmIgnore(false);
    setIgnoreError(null);
  }, [gameId]);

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

  return (
    <header className="ow-header">
      <span className="ow-brand">Overworld</span>
      <div className="ow-status" role="status">
        {buffering && !buffering.audio && <span className="ow-chip ow-chip-warn">No game audio</span>}
        {buffering && buffering.missingAudio.length > 0 && (
          <span className="ow-chip ow-chip-warn">Missing: {buffering.missingAudio.join(", ")}</span>
        )}
        {buffering?.micLive && (
          <span
            className="ow-mic"
            title="Microphone is being recorded"
            aria-label="Microphone is being recorded"
            role="img"
          >
            <MicIcon />
          </span>
        )}
        {text && (
          <span className="ow-status-text" data-state={status?.state ?? "failed"}>
            <span className="ow-status-dot" aria-hidden="true" />
            {text}
          </span>
        )}
        {game && !confirmIgnore && (
          <button
            type="button"
            className="ow-button ow-button-small"
            title="Never treat this program as a game"
            onClick={() => setConfirmIgnore(true)}
          >
            Don't record this
          </button>
        )}
      </div>
      {game && confirmIgnore && (
        <div className="ow-confirm ow-header-confirm" role="group" aria-label="Stop recording this program?">
          <span>Stop recording {game.name} and never treat this program as a game?</span>
          <div className="ow-row">
            <button
              type="button"
              className="ow-button ow-button-primary"
              disabled={ignoring}
              onClick={() => void ignoreGame()}
            >
              Don't record
            </button>
            <button type="button" className="ow-button" disabled={ignoring} onClick={() => setConfirmIgnore(false)}>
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
      {saveError && (
        <p className="ow-error ow-save-error" role="alert">
          <span>{saveError}</span>
          <button type="button" className="ow-button" onClick={onDismissSaveError}>
            Dismiss
          </button>
        </p>
      )}
    </header>
  );
}

function MicIcon() {
  return (
    <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" focusable="false">
      <path
        fill="currentColor"
        d="M12 14a3 3 0 0 0 3-3V5a3 3 0 0 0-6 0v6a3 3 0 0 0 3 3Zm5-3a5 5 0 0 1-10 0H5a7 7 0 0 0 6 6.92V21h2v-3.08A7 7 0 0 0 19 11h-2Z"
      />
    </svg>
  );
}
