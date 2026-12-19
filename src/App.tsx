// The window: themed backdrop, own title bar, then Setup or the shell (icon sidebar, hero
// header with the recorder status, and the routed view: Library | Settings | About).

import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import {
  getSettings,
  getStatus,
  getTheme,
  onClipSaved,
  onClipSaveFailed,
  onStatusChanged,
  onMainWindowShown,
  onRecordingRestarted,
  onScreenshotFailed,
  onScreenshotNothing,
  onScreenshotSaved,
  onThemeChanged,
  revealScreenshot,
} from "./api";
import Backdrop from "./components/Backdrop";
import { FfmpegBanner, FfmpegDialog, FfmpegProvider, useFfmpegStatus } from "./components/Ffmpeg";
import GameRail from "./components/GameRail";
import Hero from "./components/Hero";
import { InfoIcon, LibraryIcon, SettingsIcon } from "./components/Icons";
import TitleBar from "./components/TitleBar";
import Toasts, { type SavedToast, type ScreenshotToast } from "./components/Toasts";
import TooltipLayer from "./components/TooltipLayer";
import UpdateButton from "./components/UpdateButton";
import WhatsNew from "./components/WhatsNew";
import { recordedGameId as gameOf } from "./lib/desktop";
import { errorMessage } from "./lib/errors";
import { rememberThemeArt } from "./lib/gameArt";
import { keepListening } from "./lib/listeners";
import { isDocumentHidden, onVisibilityChange, setWindowShown, windowShownReports } from "./lib/visibility";
import { whatsNewAtStartup, whatsNewSeen, type ReleaseNotes } from "./lib/updates";
import { takeFfmpegOffer } from "./lib/ffmpeg";
import { readWindowShown } from "./lib/window";
import { applyTheme } from "./theme";
import type { RecorderStatus, Settings as AppSettings, Theme } from "./types";
import About from "./views/About";
import Library from "./views/Library";
import Settings from "./views/Settings";
import Setup from "./views/Setup";

type View = "library" | "settings" | "about";

const NAV: { view: View; label: string; icon: ReactNode }[] = [
  { view: "library", label: "Library", icon: <LibraryIcon size={22} /> },
  { view: "settings", label: "Settings", icon: <SettingsIcon size={22} /> },
  { view: "about", label: "About", icon: <InfoIcon size={22} /> },
];

/** How long a starting game's theme may take before the default theme stands in. */
const THEME_STAND_IN_MS = 400;
/** How long the "Screenshot saved" toast's Open may take before it is let go. */
export const OPEN_SCREENSHOT_MS = 5000;


export default function App() {
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [status, setStatus] = useState<RecorderStatus | null>(null);
  const [statusError, setStatusError] = useState<string | null>(null);
  // The last failed save (hotkey, tray or button), shown until dismissed or a clip is saved.
  // Windows may hide the toast during a game; this stays.
  const [saveError, setSaveError] = useState<string | null>(null);
  const [savedToast, setSavedToast] = useState<SavedToast | null>(null);
  // Id of the "recording restarted with the new settings" notice while it shows.
  const [restartedToast, setRestartedToast] = useState<number | null>(null);
  const [screenshotToast, setScreenshotToast] = useState<ScreenshotToast | null>(null);
  const [view, setView] = useState<View>("library");
  const [theme, setTheme] = useState<Theme | null>(null);
  // Once an event has arrived, the initial fetch is stale and must not overwrite it.
  const statusEventSeen = useRef(false);
  const themeEventSeen = useRef(false);
  // The game picked in the Library's rail (null = All clips).
  const [railGame, setRailGame] = useState<string | null>(null);
  // The engine's live theme (theme-changed): a game's theme while that game runs, else the
  // default theme.
  const [liveTheme, setLiveTheme] = useState<Theme | null>(null);
  // The game the recorder reports (buffering or paused).
  const [statusGame, setStatusGame] = useState<string | null>(null);
  const themeRequest = useRef(0);
  const shownTheme = useRef<Theme | null>(null);
  const [railReload, setRailReload] = useState(0);
  // "What's new in X", shown once after an update (never before setup is complete).
  const [whatsNew, setWhatsNew] = useState<ReleaseNotes | null>(null);
  const setupComplete = settings?.setupComplete === true;
  // FFmpeg: its status, and the dialog (an existing install's one-time offer, or opened from
  // the banner or the header).
  const ffmpeg = useFfmpegStatus();
  const [ffmpegDialog, setFfmpegDialog] = useState(false);
  const ffmpegOfferAsked = useRef(false);
  const openFfmpegDialog = useCallback(() => setFfmpegDialog(true), []);

  const showTheme = useCallback((t: Theme) => {
    shownTheme.current = t;
    applyTheme(t);
    setTheme(t);
  }, []);

  // Theme lock: while a game runs (the recorder reports it, or the engine's live theme is a
  // game's), the whole window wears that game's theme, whatever the rail shows. Otherwise
  // the rail's game, else the live (default) theme.
  const runningGame = statusGame ?? liveTheme?.gameId ?? null;
  useEffect(() => {
    const request = ++themeRequest.current;
    if (runningGame !== null && liveTheme?.gameId === runningGame) {
      showTheme(liveTheme);
      return;
    }
    const wanted = runningGame ?? railGame;
    if (wanted === null) {
      if (liveTheme) showTheme(liveTheme);
      return;
    }
    if (shownTheme.current?.gameId === wanted) return;
    // A game that has just started: its theme at once (cached, else fetched), before the
    // engine's theme event. If that takes a while (a first fetch), the default theme stands
    // in, so another game's theme does not stay meanwhile. A failed theme keeps the current
    // colours.
    // Also when one game hands straight over to another (the live theme is then still the
    // previous game's).
    const standIn =
      runningGame !== null
        ? window.setTimeout(() => {
            if (request !== themeRequest.current) return;
            if (liveTheme?.gameId === null) {
              showTheme(liveTheme);
            } else {
              getTheme(null)
                .then((t) => request === themeRequest.current && showTheme(t))
                .catch(() => {});
            }
          }, THEME_STAND_IN_MS)
        : undefined;
    getTheme(wanted)
      .then((t) => request === themeRequest.current && showTheme(t))
      .catch(() => {});
    return () => window.clearTimeout(standIn);
  }, [runningGame, railGame, liveTheme, showTheme]);

  const selectRailGame = useCallback((gameId: string | null) => setRailGame(gameId), []);
  const reloadRail = useCallback(() => setRailReload((n) => n + 1), []);
  const expireSavedToast = useCallback(
    (id: number) => setSavedToast((t) => (t?.id === id ? null : t)),
    [],
  );
  const expireScreenshotToast = useCallback(
    (id: number) => setScreenshotToast((t) => (t?.id === id ? null : t)),
    [],
  );
  const showScreenshot = useCallback((path: string) => {
    revealScreenshot(path).catch((e) =>
      setScreenshotToast((t) => ({ id: (t?.id ?? 0) + 1, kind: "failed", message: errorMessage(e) })),
    );
  }, []);
  // The "Screenshot saved" toast's Open: the Library, with that screenshot in its viewer.
  // The request lives only for its moment: it is dropped when the Library is left or after
  // OPEN_SCREENSHOT_MS, so it can never open a screenshot later, unasked.
  const [openShotRequest, setOpenShotRequest] = useState<{ path: string; seq: number } | null>(null);
  const openShotSeq = useRef(0);
  const openShotToast = useRef<number | null>(null);
  const openSavedScreenshot = useCallback((path: string, toastId: number) => {
    const seq = ++openShotSeq.current;
    openShotToast.current = toastId;
    setView("library");
    setOpenShotRequest({ path, seq });
    window.setTimeout(() => setOpenShotRequest((r) => (r?.seq === seq ? null : r)), OPEN_SCREENSHOT_MS);
  }, []);
  useEffect(() => {
    if (view !== "library") setOpenShotRequest(null);
  }, [view]);
  // Opened: the toast goes. Not opened: the toast stays and says why.
  const openShotDone = useCallback(
    (outcome: "opened" | "missing" | "busy") => {
      setOpenShotRequest(null);
      const toastId = openShotToast.current;
      openShotToast.current = null;
      if (toastId === null) return;
      if (outcome === "opened") return expireScreenshotToast(toastId);
      const note =
        outcome === "busy" ? "Close the clip or screenshot that is open, then try again." : "It is not in the library yet.";
      setScreenshotToast((t) => (t?.id === toastId && t.kind === "saved" ? { ...t, note } : t));
    },
    [expireScreenshotToast],
  );
  const expireRestartedToast = useCallback(
    (id: number) => setRestartedToast((t) => (t === id ? null : t)),
    [],
  );

  // CSS pauses every animation while the window is hidden (see styles/base.css).
  useEffect(() => {
    const mark = (visible: boolean) => document.documentElement.toggleAttribute("data-hidden", !visible);
    mark(!isDocumentHidden());
    return onVisibilityChange(mark);
  }, []);

  // The app reports hiding and showing as events (main-window-shown), but nothing says that it
  // started hidden in the tray, so ask once. A report that arrives while asking is newer and
  // wins. Focus means the window is on screen, so a missed event cannot leave the page paused.
  useEffect(() => {
    let cancelled = false;
    const reportsBefore = windowShownReports();
    void readWindowShown().then((shown) => {
      if (!cancelled && shown !== null && windowShownReports() === reportsBefore) setWindowShown(shown);
    });
    const onFocus = () => setWindowShown(true);
    window.addEventListener("focus", onFocus);
    return () => {
      cancelled = true;
      window.removeEventListener("focus", onFocus);
    };
  }, []);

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
    let toastId = 0;
    // A failed subscription only means no live updates; the initial fetch still shows state.
    const stopListening = keepListening([
      onStatusChanged((s) => {
        statusEventSeen.current = true;
        setStatus(s);
        setStatusGame(gameOf(s));
      }),
      onClipSaveFailed((f) => setSaveError(f.message)),
      onClipSaved((clip) => {
        setSaveError(null);
        setSavedToast({ id: ++toastId, clipName: clip.name, gameName: clip.gameName });
      }),
      onMainWindowShown(setWindowShown),
      onRecordingRestarted(() => setRestartedToast(++toastId)),
      onScreenshotSaved((s) => setScreenshotToast({ id: ++toastId, kind: "saved", path: s.path, gameName: s.gameName })),
      onScreenshotFailed((f) => setScreenshotToast({ id: ++toastId, kind: "failed", message: f.message })),
      onScreenshotNothing(() => setScreenshotToast({ id: ++toastId, kind: "nothing" })),
      onThemeChanged((t) => {
        themeEventSeen.current = true;
        rememberThemeArt(t);
        setLiveTheme(t);
      }),
    ]);

    getStatus().then(
      (s) => {
        if (cancelled) return;
        if (!statusEventSeen.current) {
          setStatus(s);
          setStatusGame(gameOf(s));
        }
        getTheme(gameOf(s)).then(
          (t) => {
            if (!cancelled && !themeEventSeen.current) setLiveTheme(t);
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

  useEffect(() => {
    if (!setupComplete) return;
    let cancelled = false;
    whatsNewAtStartup().then(
      (notes) => !cancelled && notes && setWhatsNew(notes),
      // Nothing to show is not an error worth a word: it is tried again at the next start.
      () => {},
    );
    return () => {
      cancelled = true;
    };
  }, [setupComplete]);

  // An install that was set up before FFmpeg was downloaded (an upgrade from a version that
  // bundled it, or a deleted download): once, the dialog opens and the download starts.
  const ffmpegKnownMissing = ffmpeg !== null && ffmpeg.job.state !== "checking" && ffmpeg.current === null;
  useEffect(() => {
    if (!setupComplete || !ffmpegKnownMissing || ffmpegOfferAsked.current) return;
    ffmpegOfferAsked.current = true;
    takeFfmpegOffer().then(
      (show) => show && setFfmpegDialog(true),
      () => {},
    );
  }, [setupComplete, ffmpegKnownMissing]);

  const closeWhatsNew = () => {
    if (whatsNew) void whatsNewSeen(whatsNew.version).catch(() => {});
    setWhatsNew(null);
  };

  let content: ReactNode;
  if (loadError) {
    content = (
      <main className="ow-centered">
        <p className="ow-error" role="alert">
          Could not load settings: {loadError}
        </p>
      </main>
    );
  } else if (!settings) {
    content = <main className="ow-centered" aria-busy="true" />;
  } else if (!settings.setupComplete) {
    content = <Setup onComplete={setSettings} ffmpeg={ffmpeg} />;
  } else {
    content = (
      <div className="ow-shell">
        <nav className="ow-sidebar" aria-label="Main">
          <div className="ow-sidebar-games">
            {view === "library" && (
              <GameRail selected={railGame} onSelect={selectRailGame} reloadKey={railReload} />
            )}
          </div>
          <div className="ow-sidebar-nav">
            {NAV.map(({ view: v, label, icon }) => (
              <button
                key={v}
                type="button"
                className={`ow-tile ow-rail-item ow-rail-${v}`}
                aria-label={label}
                aria-current={view === v ? "page" : undefined}
                data-tip={label}
                data-tip-side="right"
                onClick={() => setView(v)}
              >
                {icon}
              </button>
            ))}
          </div>
          <div className="ow-sidebar-update">
            <UpdateButton />
          </div>
        </nav>
        <div className="ow-stage">
          <Hero
            status={status}
            statusError={statusError}
            settings={settings}
            theme={theme}
            onSettingsChange={setSettings}
          />
          <FfmpegBanner />
          <main className="ow-main">
            <div className="ow-view" key={view}>
              {view === "library" && (
                <Library
                  gameId={railGame}
                  onLibraryMutated={reloadRail}
                  openScreenshot={openShotRequest}
                  onOpenScreenshotDone={openShotDone}
                />
              )}
              {view === "settings" && <Settings settings={settings} onChange={setSettings} />}
              {view === "about" && <About />}
            </div>
          </main>
        </div>
      </div>
    );
  }

  return (
    <FfmpegProvider status={ffmpeg} openDialog={openFfmpegDialog}>
      <Backdrop />
      <div className="ow-window">
        <TitleBar />
        {content}
      </div>
      <Toasts
        saved={savedToast}
        onSavedExpired={expireSavedToast}
        restarted={restartedToast}
        onRestartedExpired={expireRestartedToast}
        saveError={saveError}
        onDismissSaveError={() => setSaveError(null)}
        screenshot={screenshotToast}
        onScreenshotExpired={expireScreenshotToast}
        onShowScreenshot={showScreenshot}
        onOpenScreenshot={openSavedScreenshot}
      />
      {whatsNew && <WhatsNew notes={whatsNew} onClose={closeWhatsNew} />}
      {ffmpegDialog && ffmpeg && <FfmpegDialog status={ffmpeg} onClose={() => setFfmpegDialog(false)} />}
      <TooltipLayer />
    </FfmpegProvider>
  );
}
