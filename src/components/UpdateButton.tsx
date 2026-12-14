// The update button at the bottom of the sidebar: a down arrow in a circle. Muted while there is
// nothing to do; accent, filled, with a dot and a gentle pulse when an update is available. A
// press checks GitHub at once, or opens a small panel with the new version, its notes and
// "Update now" / "Later". The states come from Rust (`update-state`, see src-tauri/src/updater).

import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { errorMessage } from "../lib/errors";
import { keepListening } from "../lib/listeners";
import { Markdown } from "../lib/markdown";
import { buttonView, formatSize, panelView, type ButtonView } from "../lib/updateView";
import {
  checkForUpdate,
  getUpdateState,
  installUpdate,
  onUpdateState,
  postponeUpdate,
  type UpdateState,
} from "../lib/updates";
import { UpdateIcon } from "./Icons";

/** How long "You're up to date" shows after a check the user asked for. */
export const UP_TO_DATE_MS = 4000;

/** What a screen reader hears when the state changes, if anything. */
function announcement(s: UpdateState, v: ButtonView): string {
  switch (s.state) {
    case "available":
    case "waiting":
    case "installing":
    case "error":
      return v.label;
    case "upToDate":
      return v.confirmation ?? "";
    default:
      return "";
  }
}

export default function UpdateButton() {
  const [state, setState] = useState<UpdateState>({ state: "idle" });
  const [open, setOpen] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [snoozed, setSnoozed] = useState<string | null>(null);
  const eventSeen = useRef(false);
  const wrap = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const titleId = useId();

  useEffect(() => {
    let cancelled = false;
    const stop = keepListening([
      onUpdateState((s) => {
        eventSeen.current = true;
        setState(s);
      }),
    ]);
    getUpdateState().then(
      (s) => !cancelled && !eventSeen.current && setState(s),
      () => {},
    );
    return () => {
      cancelled = true;
      stop();
    };
  }, []);

  useEffect(() => {
    if (!confirming) return;
    const timer = window.setTimeout(() => setConfirming(false), UP_TO_DATE_MS);
    return () => window.clearTimeout(timer);
  }, [confirming]);

  const view = buttonView(state, {
    confirming: confirming && state.state === "upToDate",
    snoozed: state.state === "available" && snoozed === state.info.version,
  });
  const panel = panelView(state);
  const showPanel = open && panel !== null;

  const close = useCallback((refocus: boolean) => {
    setOpen(false);
    if (refocus) button.current?.focus();
  }, []);

  // A click outside closes the panel.
  useEffect(() => {
    if (!showPanel) return;
    const onDown = (e: PointerEvent) => {
      if (wrap.current && e.target instanceof Node && !wrap.current.contains(e.target)) setOpen(false);
    };
    document.addEventListener("pointerdown", onDown);
    return () => document.removeEventListener("pointerdown", onDown);
  }, [showPanel]);

  // Focus moves into the panel when it opens.
  useEffect(() => {
    if (!showPanel) return;
    const target =
      panelRef.current?.querySelector<HTMLElement>("[data-autofocus]") ??
      panelRef.current?.querySelector<HTMLElement>("button");
    target?.focus();
    // Only when it opens, not on every progress report.
  }, [showPanel]);

  const install = () => {
    installUpdate().catch((e) => setState({ state: "error", message: errorMessage(e), info: "info" in state ? state.info : null }));
  };

  const check = () => {
    setConfirming(false);
    setOpen(false);
    checkForUpdate().then(
      (s) => {
        setState(s);
        if (s.state === "upToDate") setConfirming(true);
      },
      (e) => setState({ state: "error", message: errorMessage(e), info: null }),
    );
  };

  const press = () => {
    switch (view.action) {
      case "check":
        check();
        break;
      case "panel":
        setOpen((o) => !o);
        break;
      case "install":
        install();
        setOpen(true);
        break;
      case "none":
        if (panel) setOpen((o) => !o);
        break;
    }
  };

  const onPanelKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close(true);
    }
  };

  const secondary = () => {
    if (state.state === "available") setSnoozed(state.info.version);
    if (state.state === "waiting") {
      // Really put off: it no longer installs when the game closes.
      const version = state.info.version;
      setSnoozed(version);
      postponeUpdate().then(setState, (e) =>
        setState({ state: "error", message: errorMessage(e), info: "info" in state ? state.info : null }),
      );
    }
    close(true);
  };

  const progressPct = view.progress === null ? null : Math.floor(view.progress * 100);

  return (
    <div className="ow-update" ref={wrap}>
      <button
        ref={button}
        type="button"
        className="ow-tile ow-update-button"
        data-tone={view.tone}
        data-attention={view.attention || undefined}
        aria-label={view.label}
        aria-haspopup={panel ? "dialog" : undefined}
        aria-expanded={panel ? showPanel : undefined}
        aria-busy={view.spinner || undefined}
        data-tip={view.tip}
        data-tip-side="right"
        onClick={press}
      >
        <UpdateIcon size={20} />
        {view.badge && <span className="ow-update-dot" aria-hidden="true" />}
        {view.spinner && <span className="ow-update-spinner" aria-hidden="true" />}
        {view.progress !== null && (
          <svg className="ow-update-ring" viewBox="0 0 40 40" aria-hidden="true">
            <circle cx="20" cy="20" r="17" pathLength={100} strokeDasharray={`${progressPct} 100`} />
          </svg>
        )}
      </button>
      {view.confirmation && (
        <p className="ow-update-bubble" aria-hidden="true">
          {view.confirmation}
        </p>
      )}
      <span className="ow-sr-only" aria-live="polite" aria-atomic="true">
        {announcement(state, view)}
      </span>
      {showPanel && panel && (
        <div
          ref={panelRef}
          className="ow-update-panel"
          role="dialog"
          aria-labelledby={titleId}
          onKeyDown={onPanelKey}
        >
          <h2 className="ow-update-title" id={titleId}>
            {panel.title}
          </h2>
          <p className="ow-update-meta">{panel.meta}</p>
          {panel.downloaded !== null && (
            <div className="ow-update-progress">
              <div
                className="ow-update-bar"
                role="progressbar"
                aria-label="Download"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={progressPct ?? undefined}
              >
                <span style={{ width: `${progressPct ?? 0}%` }} />
              </div>
              <span className="ow-update-progress-text">
                {formatSize(panel.downloaded)}
                {state.state === "downloading" && state.total ? ` of ${formatSize(state.total)}` : ""}
              </span>
            </div>
          )}
          {panel.status && (
            <p className={state.state === "error" ? "ow-update-status ow-update-status-error" : "ow-update-status"}>
              {panel.status}
            </p>
          )}
          {panel.notes ? (
            <div className="ow-update-notes" tabIndex={0} role="region" aria-label="Release notes">
              <Markdown text={panel.notes} baseLevel={3} />
            </div>
          ) : (
            <p className="ow-muted">No release notes were published with this version.</p>
          )}
          <p className="ow-update-foot">
            Overworld downloads the update, checks its signature, then closes and restarts in the new version.
            Your settings and clips stay as they are.
          </p>
          <div className="ow-update-actions">
            {/* Focus starts here, not on the primary: a double Enter must not start an update. */}
            <button type="button" className="ow-button" data-autofocus onClick={secondary}>
              {panel.secondary}
            </button>
            {panel.primary && (
              <button type="button" className="ow-button ow-button-primary" onClick={install}>
                {panel.primary}
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
