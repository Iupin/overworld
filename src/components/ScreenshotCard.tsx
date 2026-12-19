// A screenshot tile in the library grid, the twin of ClipCard: its thumbnail (opens the
// viewer; never the full PNG: a neutral camera placeholder until the thumbnail exists), a camera
// badge where a clip shows its length, click-to-rename name, game and date, "Show in folder"
// and delete with confirmation. Right-click, the Menu key, Shift+F10 or the "More" button open
// a menu: Open, Rename, Favourite, Copy image, Show in folder, Delete. Delete on the focused
// card asks to delete it (while items are selected, the selection); Enter opens it. The star
// and the selection checkbox, and the selection gestures (Ctrl/Shift+click, a plain click
// while selecting), are the clip card's. Memoised like it: the callbacks take the id.

import { memo, useCallback, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import { copyScreenshot, renameScreenshot, revealScreenshot, setScreenshotFavourite } from "../api";
import { formatCardDate, longDate } from "../lib/cardDate";
import { deleteOneScreenshot } from "../lib/deleteOutcomes";
import { errorMessage } from "../lib/errors";
import { screenshotThumbnailUrl } from "../lib/screenshotUrls";
import type { Screenshot } from "../types";
import ContextMenu, { type MenuItem } from "./ContextMenu";
import GameIcon from "./GameIcon";
import { CameraIcon, CopyIcon, FolderIcon, MoreIcon, StarIcon, TextIcon, TrashIcon } from "./Icons";
import { showToast } from "./ToastHost";

interface Props {
  shot: Screenshot;
  onOpen: (id: number) => void;
  onChanged: (shot: Screenshot) => void;
  onDeleted: (id: number) => void;
  /** The screenshot is in the library's selection. */
  selected?: boolean;
  /** Items are selected: the checkbox shows, and a plain click toggles instead of opening. */
  selecting?: boolean;
  /** A selection gesture on this screenshot (see ClipCard). Without it the card does not select. */
  onSelect?: (id: number, how: "toggle" | "range") => void;
  /** Delete on the card while items are selected: asks to delete the selection. */
  onDeleteSelection?: () => void;
}

function selectGesture(e: MouseEvent<HTMLElement>, selecting: boolean): "toggle" | "range" | null {
  if (e.shiftKey) return "range";
  if (e.ctrlKey || e.metaKey || selecting) return "toggle";
  return null;
}

/** Copies the screenshot to the clipboard and says so with a toast (or why not). */
export async function copyImage(shot: Pick<Screenshot, "id" | "name">) {
  try {
    await copyScreenshot(shot.id);
    showToast({ title: "Image copied", body: `${shot.name} is on the clipboard.` });
  } catch (e) {
    showToast({ title: "Could not copy the image", body: errorMessage(e), tone: "error" });
  }
}

function ScreenshotCard({ shot, onOpen, onChanged, onDeleted, selected = false, selecting = false, onSelect, onDeleteSelection }: Props) {
  const [editing, setEditing] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [menuAt, setMenuAt] = useState<{ x: number; y: number } | null>(null);
  const [thumbFailed, setThumbFailed] = useState(false);
  const card = useRef<HTMLElement>(null);

  async function run<T>(action: () => Promise<T>): Promise<T | undefined> {
    setError(null);
    setSaving(true);
    try {
      return await action();
    } catch (e) {
      setError(errorMessage(e));
      return undefined;
    } finally {
      setSaving(false);
    }
  }

  async function commitRename() {
    const name = editing?.trim() ?? "";
    if (!name || name === shot.name) {
      setEditing(null);
      return;
    }
    const updated = await run(() => renameScreenshot(shot.id, name));
    if (updated) {
      setEditing(null);
      onChanged(updated);
    }
  }

  function onNameKey(e: KeyboardEvent<HTMLInputElement>) {
    if (e.key === "Enter") {
      e.preventDefault();
      void commitRename();
    } else if (e.key === "Escape") {
      e.preventDefault();
      setEditing(null);
      setError(null);
    }
  }

  async function confirmDelete() {
    const done = await run(async () => {
      await deleteOneScreenshot(shot.id);
      return true;
    });
    if (done) onDeleted(shot.id);
  }

  const closeMenu = useCallback(() => {
    setMenuAt(null);
    card.current?.focus();
  }, []);

  const open = () => onOpen(shot.id);
  const showInFolder = () => void run(() => revealScreenshot(shot.path));

  async function toggleFavourite() {
    const updated = await run(() => setScreenshotFavourite(shot.id, !shot.favourite));
    if (updated) onChanged(updated);
  }

  function onThumbClick(e: MouseEvent<HTMLButtonElement>) {
    const how = onSelect ? selectGesture(e, selecting) : null;
    if (how) {
      e.preventDefault();
      onSelect?.(shot.id, how);
    } else {
      open();
    }
  }

  function onCardClick(e: MouseEvent<HTMLElement>) {
    if (!onSelect) return;
    const target = e.target as HTMLElement;
    if (target.closest("button, input, textarea, select, a, label, [role=menu]") || !e.currentTarget.contains(target)) return;
    const how = selectGesture(e, selecting);
    if (how) onSelect(shot.id, how);
  }

  const menuItems: MenuItem[] = [
    { label: "Open", onSelect: open, icon: <CameraIcon size={16} /> },
    { label: "Rename", onSelect: () => setEditing(shot.name), icon: <TextIcon size={16} /> },
    {
      label: shot.favourite ? "Remove from favourites" : "Add to favourites",
      onSelect: () => void toggleFavourite(),
      icon: <StarIcon size={16} filled={shot.favourite} />,
    },
    { label: "Copy image", onSelect: () => void copyImage(shot), icon: <CopyIcon size={16} /> },
    { label: "Show in folder", onSelect: showInFolder, icon: <FolderIcon size={16} /> },
    { label: "Delete", onSelect: () => setConfirmingDelete(true), danger: true, icon: <TrashIcon size={16} /> },
  ];

  function openMenu(at?: { x: number; y: number }) {
    if (at) {
      setMenuAt(at);
      return;
    }
    const box = card.current?.getBoundingClientRect();
    setMenuAt({ x: (box?.left ?? 0) + 12, y: (box?.top ?? 0) + 12 });
  }

  function onContextMenu(e: MouseEvent<HTMLElement>) {
    if ((e.target as HTMLElement).closest("input, textarea")) return;
    e.preventDefault();
    openMenu({ x: e.clientX, y: e.clientY });
  }

  function onCardKey(e: KeyboardEvent<HTMLElement>) {
    if (e.target !== e.currentTarget) return;
    if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) {
      e.preventDefault();
      openMenu();
    } else if (e.key === "Delete") {
      e.preventDefault();
      if (selecting && onDeleteSelection) onDeleteSelection();
      else setConfirmingDelete(true);
    } else if (e.key === "Enter") {
      e.preventDefault();
      open();
    }
  }

  const date = new Date(shot.createdAt * 1000);
  const thumb = thumbFailed ? null : screenshotThumbnailUrl(shot);
  const cardClass = ["ow-card", "ow-shot-card", selected && "is-selected", selecting && "is-selecting"].filter(Boolean).join(" ");

  return (
    <article
      ref={card}
      className={cardClass}
      aria-label={shot.name}
      aria-roledescription="screenshot"
      data-screenshot-id={shot.id}
      data-item-key={`screenshot:${shot.id}`}
      tabIndex={0}
      onContextMenu={onContextMenu}
      onKeyDown={onCardKey}
      onClick={onCardClick}
    >
      <div className="ow-thumb-wrap">
        <button type="button" className="ow-thumb" aria-label={`Open ${shot.name}`} onClick={onThumbClick}>
          {thumb ? (
            <img src={thumb} alt="" loading="lazy" onError={() => setThumbFailed(true)} />
          ) : (
            <span className="ow-thumb-fallback" aria-hidden="true">
              <CameraIcon size={34} />
            </span>
          )}
          <GameIcon id={shot.gameId} name={shot.gameName} className="ow-thumb-game" />
          <span className="ow-duration ow-shot-badge" data-testid="screenshot-badge">
            <CameraIcon size={13} />
            <span className="ow-sr-only">Screenshot</span>
          </span>
        </button>
        {onSelect && (
          <label className="ow-select" data-tip={selected ? "Deselect" : "Select"} onPointerDown={(e) => e.stopPropagation()}>
            <input
              type="checkbox"
              className="ow-select-box"
              aria-label={`Select ${shot.name}`}
              checked={selected}
              onClick={(e) => {
                e.stopPropagation();
                onSelect(shot.id, e.shiftKey ? "range" : "toggle");
              }}
              onChange={() => {}}
            />
          </label>
        )}
        <button
          type="button"
          className={shot.favourite ? "ow-star is-on" : "ow-star"}
          aria-label={shot.favourite ? `Remove ${shot.name} from favourites` : `Add ${shot.name} to favourites`}
          data-tip={shot.favourite ? "Remove from favourites" : "Add to favourites"}
          onPointerDown={(e) => e.stopPropagation()}
          onDragStart={(e) => e.preventDefault()}
          onClick={(e) => {
            e.stopPropagation();
            void toggleFavourite();
          }}
        >
          <StarIcon size={16} filled={shot.favourite} />
        </button>
      </div>
      <div className="ow-card-body">
        {editing === null ? (
          <button type="button" className="ow-clip-name" title="Click to rename" onClick={() => setEditing(shot.name)}>
            {shot.name}
          </button>
        ) : (
          <input
            className="ow-input ow-clip-name-input"
            aria-label="Screenshot name"
            value={editing}
            autoFocus
            readOnly={saving}
            onChange={(e) => setEditing(e.target.value)}
            onKeyDown={onNameKey}
            onBlur={() => {
              if (saving) return;
              setEditing(null);
              setError(null);
            }}
          />
        )}
        <div className="ow-card-meta">
          <span className="ow-card-meta-text">
            <span>{shot.gameName}</span>
            <time dateTime={date.toISOString()} title={longDate.format(date)}>
              {formatCardDate(date)}
            </time>
          </span>
        </div>
        <div className="ow-card-foot">
          <span className="ow-shot-size">{shot.width > 0 && shot.height > 0 ? `${shot.width} × ${shot.height}` : ""}</span>
          {!confirmingDelete && (
            <span className="ow-card-actions">
              <button type="button" className="ow-icon-button" aria-label="Show in folder" data-tip="Show in folder" onClick={showInFolder}>
                <FolderIcon size={17} />
              </button>
              <button
                type="button"
                className="ow-icon-button is-danger"
                aria-label="Delete"
                data-tip="Delete"
                onClick={() => setConfirmingDelete(true)}
              >
                <TrashIcon size={17} />
              </button>
              <button
                type="button"
                className="ow-icon-button ow-card-more"
                aria-label={`More actions for ${shot.name}`}
                aria-haspopup="menu"
                data-tip="More actions"
                onClick={(e) => {
                  const box = e.currentTarget.getBoundingClientRect();
                  openMenu({ x: box.left, y: box.bottom + 4 });
                }}
              >
                <MoreIcon size={17} />
              </button>
            </span>
          )}
        </div>
        {confirmingDelete && (
          <div className="ow-confirm ow-confirm-danger ow-card-confirm" role="group" aria-label="Confirm delete">
            <span>Delete this screenshot? It goes to the Recycle Bin if the drive has one.</span>
            <div className="ow-row">
              <button type="button" className="ow-button ow-button-small" onClick={() => setConfirmingDelete(false)}>
                Cancel
              </button>
              <button
                type="button"
                className="ow-button ow-button-small ow-button-danger-fill"
                disabled={saving}
                onClick={() => void confirmDelete()}
              >
                Delete
              </button>
            </div>
          </div>
        )}
        {menuAt && <ContextMenu label={`Actions for ${shot.name}`} items={menuItems} x={menuAt.x} y={menuAt.y} onClose={closeMenu} />}
        {error && (
          <p className="ow-error" role="alert">
            {error}
          </p>
        )}
      </div>
    </article>
  );
}

export default memo(ScreenshotCard);
