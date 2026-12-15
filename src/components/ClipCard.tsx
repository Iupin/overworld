// A clip tile in the library grid: thumbnail (opens the player) with a hover preview,
// click-to-rename name, game and date, tags, "Show in folder" and delete with confirmation.
// Right-click, the Menu key, Shift+F10 or the "More" button open a menu with the same
// actions; Delete on the focused card asks to delete it (while clips are selected, the selection).
// Over the thumbnail, while the pointer is on the card or it has focus: a star (top right) that
// makes the clip a favourite (a favourite's filled star shows at all times) and a checkbox (top
// left; shown at all times while clips are selected) that selects it. Ctrl+click toggles the
// selection, Shift+click selects a range, and while a selection exists a plain click on the
// card toggles it instead of opening the clip (the Library keeps the selection).
// Memoised: the callbacks take the clip's id, so the Library passes the same ones to every card
// and a selection change re-renders only the cards it changes.

import { thumbnailUrl } from "../lib/clipUrls";
import {
  memo,
  useCallback,
  useRef,
  useState,
  type CSSProperties,
  type FocusEvent,
  type KeyboardEvent,
  type MouseEvent,
} from "react";
import { deleteClip, normaliseClip, renameClip, revealClip, setClipFavourite, setClipTags } from "../api";
import { errorMessage } from "../lib/errors";
import { formatDuration } from "../lib/filter";
import { canNormalise, useNormalising } from "../lib/loudness";
import type { Clip } from "../types";
import ContextMenu, { type MenuItem } from "./ContextMenu";
import { useFfmpeg } from "./Ffmpeg";
import GameIcon from "./GameIcon";
import { useHoverPreview } from "./useHoverPreview";
import { FolderIcon, MoreIcon, PlayIcon, SpeakerIcon, StarIcon, TagIcon, TextIcon, TrashIcon } from "./Icons";
import TagEditor from "./TagEditor";
import { ScissorsIcon } from "../editor/icons";

interface Props {
  clip: Clip;
  /** Known tags, for autocomplete. */
  allTags: string[];
  onOpen: (id: number) => void;
  /** Opens the clip in the Editor; without it the menu has no Edit item. */
  onEdit?: (id: number) => void;
  onChanged: (clip: Clip) => void;
  onDeleted: (id: number) => void;
  /** The clip is in the library's selection. */
  selected?: boolean;
  /** Clips are selected: the checkbox shows, and a plain click toggles instead of opening. */
  selecting?: boolean;
  /** A selection gesture on this clip: "toggle" (Ctrl+click, the checkbox, a plain click while
   *  selecting) or "range" (Shift+click). Without it the card does not select. */
  onSelect?: (id: number, how: "toggle" | "range") => void;
  /** Delete on the card while clips are selected: asks to delete the selection. */
  onDeleteSelection?: () => void;
}

const shortDate = new Intl.DateTimeFormat(undefined, {
  month: "short",
  day: "numeric",
  hour: "numeric",
  minute: "2-digit",
});
const longDate = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
/** "Dec 12, 20:15"; the year only when it is not this year. */
const formatDate = (d: Date) => (d.getFullYear() === new Date().getFullYear() ? shortDate : longDate).format(d);

/** A click that selects rather than opens: what it does, or null to open. */
function selectGesture(e: MouseEvent<HTMLElement>, selecting: boolean): "toggle" | "range" | null {
  if (e.shiftKey) return "range";
  if (e.ctrlKey || e.metaKey || selecting) return "toggle";
  return null;
}

function ClipCard({
  clip,
  allTags,
  onOpen,
  onEdit,
  onChanged,
  onDeleted,
  selected = false,
  selecting = false,
  onSelect,
  onDeleteSelection,
}: Props) {
  const [editing, setEditing] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [menuAt, setMenuAt] = useState<{ x: number; y: number } | null>(null);
  const [thumbFailed, setThumbFailed] = useState(false);
  // No thumbnail yet because FFmpeg is missing (made when it arrives).
  const ffmpegReady = useFfmpeg().ready;
  const card = useRef<HTMLElement>(null);
  const preview = useHoverPreview(clip);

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
    if (!name || name === clip.name) {
      setEditing(null);
      return;
    }
    const updated = await run(() => renameClip(clip.id, name));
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

  async function commitTags(tags: string[]): Promise<boolean> {
    const updated = await run(() => setClipTags(clip.id, tags));
    if (updated) onChanged(updated);
    return updated !== undefined;
  }

  async function confirmDelete() {
    preview.stop();
    const done = await run(async () => {
      await deleteClip(clip.id);
      return true;
    });
    if (done) onDeleted(clip.id);
  }

  // Focus goes back to the card; a chosen item may then move it on (Rename, Edit tags).
  const closeMenu = useCallback(() => {
    setMenuAt(null);
    card.current?.focus();
  }, []);

  function open() {
    preview.stop();
    onOpen(clip.id);
  }

  function showInFolder() {
    void run(() => revealClip(clip.id));
  }

  async function toggleFavourite() {
    const updated = await run(() => setClipFavourite(clip.id, !clip.favourite));
    if (updated) onChanged(updated);
  }

  function onThumbClick(e: MouseEvent<HTMLButtonElement>) {
    const how = onSelect ? selectGesture(e, selecting) : null;
    if (how) {
      e.preventDefault();
      preview.stop();
      onSelect?.(clip.id, how);
    } else {
      open();
    }
  }

  // A click on the card's own empty space (not a control in it) selects like the thumbnail. A
  // label is a control: the checkbox's box toggles through its input's click (a click on the
  // label is passed on to the input).
  function onCardClick(e: MouseEvent<HTMLElement>) {
    if (!onSelect) return;
    const target = e.target as HTMLElement;
    if (target.closest("button, input, textarea, select, a, label, [role=menu]") || !e.currentTarget.contains(target)) return;
    const how = selectGesture(e, selecting);
    if (how) onSelect(clip.id, how);
  }

  function normalise() {
    // Runs in the background; how it ends comes as a clip-loudness event (the Library shows a
    // failure as a toast, and reloads the clip when it is done).
    void run(() => normaliseClip(clip.id, false));
  }

  function editTags() {
    card.current?.querySelector<HTMLInputElement>(".ow-tag-input")?.focus();
  }

  // A clip imported from Medal cannot be opened in the Editor (the backend refuses it too).
  const imported = clip.origin === "medal";
  const normalising = useNormalising().has(clip.id);
  const menuItems: MenuItem[] = [
    { label: "Play", onSelect: open, icon: <PlayIcon size={15} /> },
    ...(onEdit && !imported
      ? [
          {
            label: "Edit",
            onSelect: () => {
              preview.stop();
              onEdit(clip.id);
            },
            icon: <ScissorsIcon size={16} />,
          },
        ]
      : []),
    { label: "Rename", onSelect: () => setEditing(clip.name), icon: <TextIcon size={16} /> },
    { label: "Edit tags", onSelect: editTags, icon: <TagIcon size={16} /> },
    {
      label: clip.favourite ? "Remove from favourites" : "Add to favourites",
      onSelect: () => void toggleFavourite(),
      icon: <StarIcon size={16} filled={clip.favourite} />,
    },
    ...(canNormalise(clip) && !normalising
      ? [{ label: "Normalise loudness", onSelect: normalise, icon: <SpeakerIcon size={16} /> }]
      : []),
    { label: "Show in folder", onSelect: showInFolder, icon: <FolderIcon size={16} /> },
    { label: "Delete", onSelect: () => setConfirmingDelete(true), danger: true, icon: <TrashIcon size={16} /> },
  ];

  /** Opens the menu at the card's top-left corner (keyboard), or at `at` (pointer). */
  function openMenu(at?: { x: number; y: number }) {
    preview.stop();
    if (at) {
      setMenuAt(at);
      return;
    }
    const box = card.current?.getBoundingClientRect();
    setMenuAt({ x: (box?.left ?? 0) + 12, y: (box?.top ?? 0) + 12 });
  }

  function onContextMenu(e: MouseEvent<HTMLElement>) {
    // Text fields keep the system's edit menu (copy, paste).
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
      preview.stop();
      if (selecting && onDeleteSelection) onDeleteSelection();
      else setConfirmingDelete(true);
    } else if (e.key === "Enter") {
      e.preventDefault();
      open();
    }
  }

  // Keyboard focus on the card itself (or its thumbnail) plays the preview; focus inside
  // the card's fields does not.
  function onFocus(e: FocusEvent<HTMLElement>) {
    if (e.target === e.currentTarget || (e.target as HTMLElement).classList.contains("ow-thumb")) {
      if ((e.target as HTMLElement).matches?.(":focus-visible")) preview.startFromFocus();
    }
  }
  function onBlur(e: FocusEvent<HTMLElement>) {
    if (!e.currentTarget.contains(e.relatedTarget as Node | null)) preview.stopFocus();
  }

  const date = new Date(clip.createdAt * 1000);
  const showThumb = clip.thumbnailPath && !thumbFailed;

  const cardClass = ["ow-card", selected && "is-selected", selecting && "is-selecting"].filter(Boolean).join(" ");

  return (
    <article
      ref={card}
      className={cardClass}
      aria-label={clip.name}
      data-clip-id={clip.id}
      tabIndex={0}
      onContextMenu={onContextMenu}
      onKeyDown={onCardKey}
      onFocus={onFocus}
      onBlur={onBlur}
      onPointerDown={preview.stop}
      onClick={onCardClick}
    >
      {/* The preview follows the pointer over the whole thumbnail, the star and checkbox too. */}
      <div
        className="ow-thumb-wrap"
        onPointerEnter={preview.onPointerEnter}
        onPointerMove={preview.onPointerMove}
        onPointerLeave={preview.onPointerLeave}
      >
      <button
        type="button"
        className={preview.active ? "ow-thumb is-previewing" : "ow-thumb"}
        aria-label={`Play ${clip.name}`}
        onClick={onThumbClick}
      >
        {showThumb ? (
          <img
            src={thumbnailUrl(clip) ?? undefined}
            alt=""
            loading="lazy"
            onError={() => setThumbFailed(true)}
          />
        ) : (
          <span className="ow-thumb-fallback" aria-hidden="true">
            <PlayIcon size={36} />
            {!clip.thumbnailPath && !ffmpegReady && <span className="ow-thumb-note">Thumbnail needs FFmpeg</span>}
          </span>
        )}
        {preview.video}
        <GameIcon id={clip.gameId} name={clip.gameName} className="ow-thumb-game" />
        <span className="ow-thumb-play" aria-hidden="true">
          <PlayIcon size={18} />
        </span>
        <span className="ow-duration">{formatDuration(clip.durationMs)}</span>
        {preview.active && preview.mode === "scrub" && (
          <span className="ow-scrub" aria-hidden="true" style={{ "--at": preview.at } as CSSProperties}>
            <span />
          </span>
        )}
      </button>
      {onSelect && (
        <label className="ow-select" data-tip={selected ? "Deselect" : "Select"} onPointerDown={(e) => e.stopPropagation()}>
          <input
            type="checkbox"
            className="ow-select-box"
            aria-label={`Select ${clip.name}`}
            checked={selected}
            onClick={(e) => {
              e.stopPropagation();
              preview.stop();
              onSelect(clip.id, e.shiftKey ? "range" : "toggle");
            }}
            // The Library owns the state; onClick above changes it.
            onChange={() => {}}
          />
        </label>
      )}
      <button
        type="button"
        className={clip.favourite ? "ow-star is-on" : "ow-star"}
        aria-label={clip.favourite ? `Remove ${clip.name} from favourites` : `Add ${clip.name} to favourites`}
        data-tip={clip.favourite ? "Remove from favourites" : "Add to favourites"}
        // Pressing it neither stops the preview nor starts a drag or a selection.
        onPointerDown={(e) => e.stopPropagation()}
        onDragStart={(e) => e.preventDefault()}
        onClick={(e) => {
          e.stopPropagation();
          void toggleFavourite();
        }}
      >
        <StarIcon size={16} filled={clip.favourite} />
      </button>
      </div>
      <div className="ow-card-body">
        {editing === null ? (
          <button type="button" className="ow-clip-name" title="Click to rename" onClick={() => setEditing(clip.name)}>
            {clip.name}
          </button>
        ) : (
          <input
            className="ow-input ow-clip-name-input"
            aria-label="Clip name"
            value={editing}
            autoFocus
            readOnly={saving}
            onChange={(e) => setEditing(e.target.value)}
            onKeyDown={onNameKey}
            // Only Enter renames; clicking away cancels like Escape.
            onBlur={() => {
              if (saving) return;
              setEditing(null);
              setError(null);
            }}
          />
        )}
        <div className="ow-card-meta">
          <span className="ow-card-meta-text">
            <span>{clip.gameName}</span>
            <time dateTime={date.toISOString()} title={longDate.format(date)}>
              {formatDate(date)}
            </time>
          </span>
          {imported && <span className="ow-origin-mark">Imported from Medal</span>}
          {normalising && (
            <span className="ow-origin-mark" role="status">
              Normalising…
            </span>
          )}
        </div>
        <div className="ow-card-foot">
          <TagEditor
            tags={clip.tags}
            suggestions={allTags}
            onChange={commitTags}
            label="Add tag"
            placeholder="+ Tag"
          />
          {!confirmingDelete && (
            <span className="ow-card-actions">
              <button
                type="button"
                className="ow-icon-button"
                aria-label="Show in folder"
                data-tip="Show in folder"
                onClick={showInFolder}
              >
                <FolderIcon size={17} />
              </button>
              <button
                type="button"
                className="ow-icon-button is-danger"
                aria-label="Delete"
                data-tip="Delete"
                onClick={() => {
                  preview.stop();
                  setConfirmingDelete(true);
                }}
              >
                <TrashIcon size={17} />
              </button>
              <button
                type="button"
                className="ow-icon-button ow-card-more"
                aria-label={`More actions for ${clip.name}`}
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
            <span>Delete this clip? It goes to the Recycle Bin if the drive has one.</span>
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
        {menuAt && (
          <ContextMenu
            label={`Actions for ${clip.name}`}
            items={menuItems}
            x={menuAt.x}
            y={menuAt.y}
            onClose={closeMenu}
          />
        )}
        {error && (
          <p className="ow-error" role="alert">
            {error}
          </p>
        )}
      </div>
    </article>
  );
}

export default memo(ClipCard);
