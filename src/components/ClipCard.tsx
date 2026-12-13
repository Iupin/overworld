// A clip tile in the library grid: thumbnail (opens the player), click-to-rename name,
// duration, date, tags, "Show in folder" and delete with confirmation.

import { convertFileSrc } from "@tauri-apps/api/core";
import { useState, type KeyboardEvent } from "react";
import { deleteClip, renameClip, revealClip, setClipTags } from "../api";
import { errorMessage } from "../lib/errors";
import { formatDuration } from "../lib/filter";
import type { Clip } from "../types";
import TagEditor from "./TagEditor";

interface Props {
  clip: Clip;
  /** Known tags, for autocomplete. */
  allTags: string[];
  onOpen: () => void;
  onChanged: (clip: Clip) => void;
  onDeleted: (id: number) => void;
}

const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export default function ClipCard({ clip, allTags, onOpen, onChanged, onDeleted }: Props) {
  const [editing, setEditing] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [error, setError] = useState<string | null>(null);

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
    const done = await run(async () => {
      await deleteClip(clip.id);
      return true;
    });
    if (done) onDeleted(clip.id);
  }

  return (
    <article className="ow-card" aria-label={clip.name}>
      <button type="button" className="ow-thumb" aria-label={`Play ${clip.name}`} onClick={onOpen}>
        {clip.thumbnailPath && <img src={convertFileSrc(clip.thumbnailPath)} alt="" loading="lazy" />}
        <span className="ow-duration">{formatDuration(clip.durationMs)}</span>
      </button>
      <div className="ow-card-body">
        {editing === null ? (
          <button
            type="button"
            className="ow-clip-name"
            title="Click to rename"
            onClick={() => setEditing(clip.name)}
          >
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
        <div className="ow-card-meta ow-muted">
          <span>{clip.gameName}</span>
          <time dateTime={new Date(clip.createdAt * 1000).toISOString()}>
            {dateFormat.format(new Date(clip.createdAt * 1000))}
          </time>
        </div>
        <TagEditor tags={clip.tags} suggestions={allTags} onChange={commitTags} label="Add tag" placeholder="Add tag" />
        {confirmingDelete ? (
          <div className="ow-card-actions" role="group" aria-label="Confirm delete">
            <span>Delete this clip? It goes to the Recycle Bin if the drive has one.</span>
            <button
              type="button"
              className="ow-button ow-button-primary"
              disabled={saving}
              onClick={() => void confirmDelete()}
            >
              Delete
            </button>
            <button type="button" className="ow-button" onClick={() => setConfirmingDelete(false)}>
              Cancel
            </button>
          </div>
        ) : (
          <div className="ow-card-actions">
            <button type="button" className="ow-button" onClick={() => void run(() => revealClip(clip.id))}>
              Show in folder
            </button>
            <button type="button" className="ow-button" onClick={() => setConfirmingDelete(true)}>
              Delete
            </button>
          </div>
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
