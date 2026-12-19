// A screenshot shown large, in the place the Player opens (the same full view over the stage):
// the image fitted to the room on a dark backdrop (never scaled up past its own size), the
// star (top right, always shown) and the previous / next arrows over it; at the right its
// details and Copy image, Show in folder and Delete (behind the same confirmation as the
// card). Previous / next walk the Library's shown order, clips included (the Library opens
// the Player for a clip). Escape closes (first a question open here); Left / Right go to the
// previous / next item unless the focus is in a control that uses them; Delete asks to delete.
// A file that cannot be shown (gone, unreadable) says so in plain words. The Library keys the
// viewer on the screenshot. Full screen as on the Player: the button at the bottom right of
// the image or a double-click on it; Escape leaves it first; it lasts across previous / next
// (the Library's FullscreenHost), clips included.

import { useEffect, useRef, useState, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent } from "react";
import { copyScreenshot, revealScreenshot, setScreenshotFavourite } from "../api";
import { deleteOneScreenshot } from "../lib/deleteOutcomes";
import { errorMessage } from "../lib/errors";
import { screenshotImageUrl } from "../lib/screenshotUrls";
import type { Screenshot } from "../types";
import { useFullscreen } from "./FullscreenHost";
import { BackIcon, ChevronLeftIcon, ChevronRightIcon, CopyIcon, FolderIcon, StarIcon, TrashIcon } from "./Icons";
import LiveRegion, { announce } from "./LiveRegion";
import { ExitFullscreenIcon, FullscreenIcon } from "./playerIcons";

type Direction = "previous" | "next";

interface Props {
  shot: Screenshot;
  onClose: () => void;
  onChanged: (shot: Screenshot) => void;
  /** Called after the screenshot was deleted (its owner moves on or closes the viewer). */
  onDeleted: (id: number) => void;
  /** Opens the item before / after this one in the Library's shown order; none at the ends. */
  onPrevious?: () => void;
  onNext?: () => void;
  /** The arrows' names ("Previous clip", "Next screenshot"): what they go to. */
  previousLabel?: string;
  nextLabel?: string;
  /** Reached with a previous / next arrow (or key): the focus goes to that arrow. */
  arrivedBy?: Direction;
}

/** How long the arrows stay after the pointer stopped moving over the image. */
const POINTER_IDLE_MS = 2500;
const ANNOUNCE_DELAY_MS = 150;
/** How long "Image copied" shows. */
const COPIED_MS = 2200;

const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

function formatSize(bytes: number): string {
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

/** Whether Left / Right / Delete belong to the focused element (fields, sliders, menus). */
function keysAreTheControls(target: EventTarget | null): boolean {
  return (
    target instanceof Element &&
    target.closest("input, select, textarea, [role=slider], [role=menu], [role=menuitem], [role=radio], [contenteditable=''], [contenteditable='true']") !==
      null
  );
}

export default function ScreenshotViewer({
  shot,
  onClose,
  onChanged,
  onDeleted,
  onPrevious,
  onNext,
  previousLabel = "Previous",
  nextLabel = "Next",
  arrivedBy,
}: Props) {
  const dialogRef = useRef<HTMLDivElement>(null);
  const frameRef = useRef<HTMLDivElement>(null);
  const { fullscreen, toggle: toggleFullscreen } = useFullscreen(frameRef);
  const previousRef = useRef<HTMLButtonElement>(null);
  const nextRef = useRef<HTMLButtonElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const [broken, setBroken] = useState(false);
  const [natural, setNatural] = useState<{ width: number; height: number } | null>(null);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(0);
  const [pointerActive, setPointerActive] = useState(arrivedBy !== undefined);
  const pointerTimer = useRef(0);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    if (arrivedBy) pointerTimer.current = window.setTimeout(() => setPointerActive(false), POINTER_IDLE_MS);
    return () => {
      mounted.current = false;
      window.clearTimeout(pointerTimer.current);
    };
    // Once, for the screenshot it arrived at (the viewer is keyed on it).
  }, []);

  // The latest state for the key handler, which is attached once.
  const keys = useRef<(e: KeyboardEvent) => void>(() => {});
  useEffect(() => {
    const arrow = arrivedBy === "previous" ? previousRef.current : arrivedBy === "next" ? nextRef.current : null;
    (arrow ?? dialogRef.current)?.focus();
    const onKey = (e: KeyboardEvent) => keys.current(e);
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);

  useEffect(() => {
    if (!arrivedBy) return;
    const said = `${arrivedBy === "next" ? "Next" : "Previous"} screenshot: ${shot.name}`;
    const timer = window.setTimeout(() => announce(said), ANNOUNCE_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, []);

  useEffect(() => {
    if (confirmingDelete) cancelRef.current?.focus();
  }, [confirmingDelete]);

  useEffect(() => {
    if (copied === 0) return;
    const timer = window.setTimeout(() => setCopied(0), COPIED_MS);
    return () => window.clearTimeout(timer);
  }, [copied]);

  const canGo = !confirmingDelete && !deleting;
  const goTo = (direction: Direction) => (direction === "previous" ? onPrevious : onNext);
  function go(direction: Direction) {
    if (canGo) goTo(direction)?.();
  }

  keys.current = (e: KeyboardEvent) => {
    if (e.defaultPrevented || e.ctrlKey || e.altKey || e.metaKey) return;
    // Not while a menu or another dialog (over this one) is open.
    const dialogs = Array.from(document.querySelectorAll("[role=dialog], [role=alertdialog]"));
    if (document.querySelector("[role=menu]") || dialogs.some((d) => d !== dialogRef.current)) return;
    if (e.key === "Escape") {
      if (confirmingDelete) setConfirmingDelete(false);
      // In full screen Escape only leaves it (where the webview lets the page see the key).
      else if (document.fullscreenElement) void document.exitFullscreen?.().catch(() => {});
      else onClose();
      return;
    }
    if (e.shiftKey || keysAreTheControls(e.target)) return;
    if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      const direction: Direction = e.key === "ArrowLeft" ? "previous" : "next";
      if (!goTo(direction)) return;
      e.preventDefault();
      go(direction);
    } else if (e.key === "Delete" && !deleting) {
      e.preventDefault();
      // The question is in the side panel, which full screen hides: leave full screen first.
      if (document.fullscreenElement) void document.exitFullscreen?.().catch(() => {});
      setConfirmingDelete(true);
    }
  };

  async function confirmDelete() {
    setDeleting(true);
    setError(null);
    try {
      await deleteOneScreenshot(shot.id);
      onDeleted(shot.id);
    } catch (e) {
      if (mounted.current) setError(`Could not delete the screenshot: ${errorMessage(e)}`);
    } finally {
      if (mounted.current) setDeleting(false);
    }
  }

  async function toggleFavourite() {
    setError(null);
    try {
      const updated = await setScreenshotFavourite(shot.id, !shot.favourite);
      if (mounted.current) onChanged(updated);
    } catch (e) {
      if (mounted.current) setError(`Could not change the favourite: ${errorMessage(e)}`);
    }
  }

  async function copy() {
    setError(null);
    try {
      await copyScreenshot(shot.id);
      if (mounted.current) setCopied((n) => n + 1);
    } catch (e) {
      if (mounted.current) setError(`Could not copy the image: ${errorMessage(e)}`);
    }
  }

  function showInFolder() {
    setError(null);
    revealScreenshot(shot.path).catch((e) => mounted.current && setError(errorMessage(e)));
  }

  function onFramePointerMove() {
    setPointerActive(true);
    window.clearTimeout(pointerTimer.current);
    pointerTimer.current = window.setTimeout(() => setPointerActive(false), POINTER_IDLE_MS);
  }

  function arrow(direction: Direction) {
    if (!goTo(direction)) return null;
    const label = direction === "previous" ? previousLabel : nextLabel;
    return (
      <button
        ref={direction === "previous" ? previousRef : nextRef}
        type="button"
        className={`ow-player-nav is-${direction}`}
        aria-label={label}
        data-tip={label}
        aria-disabled={!canGo}
        onClick={() => go(direction)}
      >
        {direction === "previous" ? <ChevronLeftIcon size={26} /> : <ChevronRightIcon size={26} />}
      </button>
    );
  }

  // A plain click that starts and ends on the empty background closes the viewer, like Back
  // (as on the Player); while the delete question is open it only dismisses that.
  const pressOnEmpty = useRef(false);
  const isEmpty = (target: EventTarget | null) => target instanceof HTMLElement && target.matches(".ow-player, .ow-player-body");
  function onBackgroundPointerDown(e: ReactPointerEvent<HTMLDivElement>) {
    const plain = e.button === 0 && !e.ctrlKey && !e.shiftKey && !e.altKey && !e.metaKey;
    pressOnEmpty.current = plain && isEmpty(e.target) && !document.querySelector("[role=menu]");
  }
  function onBackgroundClick(e: ReactMouseEvent<HTMLDivElement>) {
    const pressed = pressOnEmpty.current;
    pressOnEmpty.current = false;
    if (!pressed || !isEmpty(e.target) || e.button !== 0) return;
    if (confirmingDelete) setConfirmingDelete(false);
    else onClose();
  }

  const date = new Date(shot.createdAt * 1000);
  const width = shot.width || natural?.width || 0;
  const height = shot.height || natural?.height || 0;

  return (
    <div
      ref={dialogRef}
      className="ow-player ow-viewer"
      role="dialog"
      aria-modal="true"
      aria-label={shot.name}
      tabIndex={-1}
      onPointerDown={onBackgroundPointerDown}
      onClick={onBackgroundClick}
    >
      <LiveRegion />
      <div className="ow-player-head">
        <button type="button" className="ow-icon-button ow-player-back" aria-label="Close" data-tip="Back to the library (Esc)" onClick={onClose}>
          <BackIcon size={18} />
        </button>
        <div className="ow-player-heading">
          <h2 className="ow-player-title">{shot.name}</h2>
          <span className="ow-player-sub">
            {shot.gameName} · {dateFormat.format(date)}
          </span>
        </div>
      </div>

      <div className="ow-player-body">
        <div
          ref={frameRef}
          className={pointerActive ? "ow-video-frame ow-viewer-frame is-pointer-active" : "ow-video-frame ow-viewer-frame"}
          data-testid="viewer-frame"
          onPointerMove={onFramePointerMove}
          onPointerLeave={() => {
            window.clearTimeout(pointerTimer.current);
            setPointerActive(false);
          }}
        >
          {broken ? (
            <p className="ow-error ow-video-error" role="alert">
              This screenshot could not be shown: <span className="ow-path">{shot.path}</span>
            </p>
          ) : (
            <img
              className="ow-viewer-image"
              src={screenshotImageUrl(shot)}
              alt={shot.name}
              draggable={false}
              onDoubleClick={toggleFullscreen}
              onLoad={(e) => setNatural({ width: e.currentTarget.naturalWidth, height: e.currentTarget.naturalHeight })}
              onError={() => setBroken(true)}
            />
          )}
          {arrow("previous")}
          {arrow("next")}
          <button
            type="button"
            className={shot.favourite ? "ow-star ow-player-star is-on" : "ow-star ow-player-star"}
            aria-label={shot.favourite ? `Remove ${shot.name} from favourites` : `Add ${shot.name} to favourites`}
            data-tip={shot.favourite ? "Remove from favourites" : "Add to favourites"}
            onClick={() => void toggleFavourite()}
          >
            <StarIcon size={18} filled={shot.favourite} />
          </button>
          <button
            type="button"
            className="ow-viewer-fullscreen"
            aria-label={fullscreen ? "Exit full screen" : "Full screen"}
            data-tip={fullscreen ? "Exit full screen (Esc)" : "Full screen (double-click the image)"}
            onClick={toggleFullscreen}
          >
            {fullscreen ? <ExitFullscreenIcon size={18} /> : <FullscreenIcon size={18} />}
          </button>
          {/* Full screen hides the side panel: its error shows over the image instead. */}
          {fullscreen && error && (
            <div className="ow-fullscreen-errors">
              <p className="ow-error" role="alert">
                {error}
              </p>
            </div>
          )}
          {copied > 0 && (
            <span className="ow-video-busy ow-viewer-copied" key={copied}>
              Image copied
            </span>
          )}
        </div>

        <aside className="ow-player-side" aria-label="Screenshot details">
          <section className="ow-panel" aria-label="Details">
            <span className="ow-panel-title" aria-hidden="true">
              Details
            </span>
            <dl className="ow-facts-compact">
              {width > 0 && height > 0 && (
                <>
                  <dt>Size</dt>
                  <dd>
                    {width} × {height}
                  </dd>
                </>
              )}
              <dt>File</dt>
              <dd>{formatSize(shot.sizeBytes)}</dd>
              <dt>Saved</dt>
              <dd>{dateFormat.format(date)}</dd>
            </dl>
            {confirmingDelete ? (
              <div className="ow-confirm ow-confirm-danger" role="group" aria-label="Confirm delete">
                <span>Delete this screenshot? It goes to the Recycle Bin if the drive has one.</span>
                <div className="ow-row">
                  <button ref={cancelRef} type="button" className="ow-button ow-button-small" disabled={deleting} onClick={() => setConfirmingDelete(false)}>
                    Cancel
                  </button>
                  <button
                    type="button"
                    className="ow-button ow-button-small ow-button-danger-fill"
                    disabled={deleting}
                    onClick={() => void confirmDelete()}
                  >
                    Delete
                  </button>
                </div>
              </div>
            ) : (
              <div className="ow-player-actions">
                <button type="button" className="ow-button" onClick={() => void copy()}>
                  <CopyIcon size={16} />
                  Copy image
                </button>
                <button type="button" className="ow-button" onClick={showInFolder}>
                  <FolderIcon size={16} />
                  Show in folder
                </button>
                <button type="button" className="ow-button ow-button-danger" onClick={() => setConfirmingDelete(true)}>
                  <TrashIcon size={16} />
                  Delete
                </button>
              </div>
            )}
            <span className="ow-sr-only" role="status">
              {copied > 0 ? "Image copied" : ""}
            </span>
            {!fullscreen && error && (
              <p className="ow-error" role="alert">
                {error}
              </p>
            )}
          </section>
        </aside>
      </div>
    </div>
  );
}
