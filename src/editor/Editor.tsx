// The Editor view: replaces the Player over the stage. Header (Back, clip name, a "Draft
// restored" notice, Discard changes, Export), the preview with its transport (and zoom editing
// in the picture), the inspector at the right and the timeline (with Undo/Redo) across the
// bottom. Opens the clip's preview media (editor_open), restores a saved draft, autosaves
// changes as a draft and frees the media (editor_close) when it goes. Export opens the export
// dialog unless the owner passes its own `onExport`.

import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { FfmpegNeeded, useFfmpeg } from "../components/Ffmpeg";
import { BackIcon, CloseIcon } from "../components/Icons";
import { errorMessage } from "../lib/errors";
import { isFfmpegMissing } from "../lib/ffmpeg";
import type { Clip } from "../types";
import { discardEditorDraft, openEditor } from "./api";
import { ConfirmDialog } from "./Dialog";
import ExportDialog from "./ExportDialog";
import { ExportIcon } from "./icons";
import Inspector from "./Inspector";
import { normalizeProject } from "./model/project";
import { editorSessions } from "./model/session";
import {
  createEditorStore,
  selectProject,
  selectUnchanged,
  type EditorClipInfo,
  type EditorStore,
} from "./model/store";
import { useDraftAutosave } from "./model/useDraftAutosave";
import { EditorProvider, useEditorDispatch, useEditorState, useEditorStore } from "./model/useEditor";
import EditorPreview from "./preview/EditorPreview";
import PreviewZoomEditor from "./PreviewZoomEditor";
import Timeline from "./Timeline";
import Transport from "./Transport";
import type { EditProject } from "./types";
import { useEditorShortcuts } from "./useEditorShortcuts";
import "../styles/editor.css";

export interface EditorCloseResult {
  /** The edit is kept as a draft (it differs from the clip); the owner may say so. */
  draftKept: boolean;
  /** The user left although the edit could not be saved as a draft: why (for a notice). */
  saveError?: string;
  /**
   * A replacing export could not recycle the original, so the edit was saved as a new clip:
   * the backend's message (naming it) and the clip's id, to open it. The draft is gone.
   */
  keptAsNew?: { message: string; clipId: number | null };
}

export interface EditorProps {
  clip: Clip;
  /** Back: the owner shows the Player again. */
  onClose: (result: EditorCloseResult) => void;
  /** Replaces the built-in export dialog (Export pressed, only when something changed). */
  onExport?: (project: EditProject, store: EditorStore) => void;
  /** An export succeeded: the new clip (or the replaced original, same id). The draft is gone. */
  onExported?: (clip: Clip, result: { replaced: boolean; notNormalised?: boolean }) => void;
}

type Loaded = { media: EditorClipInfo; store: EditorStore; openedWithDraft: boolean };

const NOTHING_TO_EXPORT = "Nothing to export yet — make a change first";

export default function Editor({ clip, onClose, onExport, onExported }: EditorProps) {
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  // Opening was refused because FFmpeg is missing: it opens by itself once FFmpeg is there.
  const [needsFfmpeg, setNeedsFfmpeg] = useState(false);
  const ffmpegReady = useFfmpeg().ready;
  useEffect(() => {
    if (needsFfmpeg && ffmpegReady) setAttempt((n) => n + 1);
  }, [needsFfmpeg, ffmpegReady]);
  const rootRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    rootRef.current?.focus();
  }, []);

  useEffect(() => {
    let cancelled = false;
    setError(null);
    setNeedsFfmpeg(false);
    openEditor(clip.id).then(
      (media) => {
        // Left while preparing: free what was prepared (unless another editor holds it).
        if (cancelled) return editorSessions.closeIfUnused(clip.id);
        const { project: draft, ...info } = media;
        const project = normalizeProject(draft, media);
        setLoaded({ media: info, store: createEditorStore(info, project), openedWithDraft: draft !== null });
      },
      (e) => {
        if (cancelled) return;
        setNeedsFfmpeg(isFfmpegMissing(e));
        setError(errorMessage(e));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [clip.id, attempt]);

  const [saveError, setSaveError] = useState<string | null>(null);
  // Back found that the edit could not be saved: the user stays or leaves without it.
  const [leaveError, setLeaveError] = useState<string | null>(null);
  const finalSave = useRef<Promise<unknown> | null>(null);
  const autosave = useDraftAutosave(loaded?.store ?? null, loaded?.openedWithDraft ?? false, {
    onError: (e) => setSaveError(errorMessage(e)),
    onSaved: () => setSaveError(null),
    onUnmount: (p) => (finalSave.current = p),
  });
  useEditorShortcuts(loaded?.store ?? null);

  // The cached preview media goes with the editor, after the final draft save (declared after
  // the autosave hook, so that save has started when this cleanup runs).
  useEffect(() => {
    const session = editorSessions.begin(clip.id);
    return () => session.endAfter(finalSave.current ?? Promise.resolve());
  }, [clip.id]);

  const leave = useCallback(async () => {
    const store = loaded?.store;
    const a = autosave.current;
    const saved = a ? await a.flush() : ({ ok: true } as const);
    const unchanged = store ? selectUnchanged(store.getState()) : true;
    if (!saved.ok && !unchanged) {
      setLeaveError(errorMessage(saved.error));
      return;
    }
    onClose({ draftKept: !unchanged && (a?.hasDraft() ?? false) });
  }, [loaded, autosave, onClose]);

  // The edit lives on as a new clip: the original's draft would only offer it again.
  const leaveKeptAsNew = useCallback(
    async (kept: { message: string; clipId: number | null }) => {
      await autosave.current?.flush();
      // The backend drops it too; asking again is harmless.
      await Promise.resolve(discardEditorDraft(clip.id)).catch(() => {});
      onClose({ draftKept: false, keptAsNew: kept });
    },
    [autosave, clip.id, onClose],
  );

  return (
    <div ref={rootRef} className="ow-editor" role="region" aria-label={`Editing ${clip.name}`} tabIndex={-1}>
      {loaded ? (
        <EditorProvider store={loaded.store}>
          <Workspace
            clip={clip}
            media={loaded.media}
            openedWithDraft={loaded.openedWithDraft}
            onBack={() => void leave()}
            onKeptAsNew={(kept) => void leaveKeptAsNew(kept)}
            onExport={onExport}
            onExported={onExported}
            beforeExport={async () => autosave.current?.flush()}
          />
          {leaveError ? (
            <div className="ow-confirm ow-confirm-danger ow-editor-save-error" role="alert">
              <span>Your edit could not be saved as a draft: {leaveError}</span>
              <div className="ow-row">
                <button type="button" className="ow-button ow-button-small" onClick={() => setLeaveError(null)}>
                  Stay
                </button>
                <button
                  type="button"
                  className="ow-button ow-button-small ow-button-danger-fill"
                  onClick={() => onClose({ draftKept: false, saveError: leaveError })}
                >
                  Leave without saving
                </button>
              </div>
            </div>
          ) : (
            saveError && (
              <p className="ow-error ow-editor-save-error" role="alert">
                Could not keep the draft: {saveError}
              </p>
            )
          )}
        </EditorProvider>
      ) : (
        <>
          <Header clip={clip} onBack={() => onClose({ draftKept: false })} />
          <div className="ow-editor-state">
            {needsFfmpeg ? (
              <div className="ow-editor-error" role="alert">
                <FfmpegNeeded what="Editing" />
              </div>
            ) : error ? (
              <div className="ow-editor-error" role="alert">
                <p className="ow-error">Could not open the clip for editing: {error}</p>
                <button type="button" className="ow-button" onClick={() => setAttempt((n) => n + 1)}>
                  Try again
                </button>
              </div>
            ) : (
              <span className="ow-editor-loading" role="status">
                <span className="ow-spinner" aria-hidden="true" />
                Preparing the clip…
              </span>
            )}
          </div>
        </>
      )}
    </div>
  );
}

function Header({ clip, onBack, children }: { clip: Clip; onBack: () => void; children?: ReactNode }) {
  return (
    <div className="ow-editor-head">
      <button
        type="button"
        className="ow-icon-button ow-player-back"
        aria-label="Back"
        data-tip="Back to the player"
        onClick={onBack}
      >
        <BackIcon size={18} />
      </button>
      <div className="ow-player-heading">
        <h2 className="ow-player-title">{clip.name}</h2>
        <span className="ow-player-sub">Editing · {clip.gameName}</span>
      </div>
      {children}
    </div>
  );
}

function Workspace({
  clip,
  media,
  openedWithDraft,
  onBack,
  onKeptAsNew,
  onExport,
  onExported,
  beforeExport,
}: {
  clip: Clip;
  media: EditorClipInfo;
  openedWithDraft: boolean;
  onBack: () => void;
  onKeptAsNew: (kept: { message: string; clipId: number | null }) => void;
  onExport?: EditorProps["onExport"];
  onExported?: EditorProps["onExported"];
  beforeExport: () => Promise<unknown>;
}) {
  const dispatch = useEditorDispatch();
  const unchanged = useEditorState(selectUnchanged);
  const store = useEditorStore();
  const stageRef = useRef<HTMLDivElement>(null);
  const [dialog, setDialog] = useState<"export" | "discard" | null>(null);
  const [draftNotice, setDraftNotice] = useState(openedWithDraft);

  function openExport() {
    if (onExport) {
      onExport(selectProject(store.getState()), store);
      return;
    }
    dispatch({ type: "setPlaying", playing: false });
    setDialog("export");
  }

  return (
    <>
      <Header clip={clip} onBack={onBack}>
        {draftNotice && !unchanged && (
          <div className="ow-editor-draft" role="status">
            <span>Draft restored</span>
            <button
              type="button"
              className="ow-icon-button ow-editor-draft-close"
              aria-label="Dismiss"
              onClick={() => setDraftNotice(false)}
            >
              <CloseIcon size={14} />
            </button>
          </div>
        )}
        <div className="ow-editor-actions">
          <button
            type="button"
            className="ow-button ow-button-quiet"
            disabled={unchanged}
            onClick={() => setDialog("discard")}
          >
            Discard changes
          </button>
          {/* A disabled button gets no hover, so the reason's tip sits on a wrapper. */}
          <span data-tip={unchanged ? NOTHING_TO_EXPORT : undefined} className="ow-editor-export-wrap">
            <button
              type="button"
              className="ow-button ow-button-primary"
              disabled={unchanged}
              aria-describedby={unchanged ? "ow-editor-export-hint" : undefined}
              onClick={openExport}
            >
              <ExportIcon size={16} />
              Export
            </button>
          </span>
          {unchanged && (
            <span id="ow-editor-export-hint" className="ow-sr-only">
              {NOTHING_TO_EXPORT}
            </span>
          )}
        </div>
      </Header>
      <div className="ow-editor-body">
        <div ref={stageRef} className="ow-editor-stage">
          <EditorPreview media={media} clip={clip} />
          <Transport />
          <PreviewZoomEditor stage={stageRef} />
        </div>
        <Inspector media={media} />
      </div>
      <Timeline />
      {dialog === "discard" && (
        <ConfirmDialog
          title="Discard your changes?"
          body="The clip goes back to how it was recorded and the saved draft is removed. Undo can still bring the changes back while the editor is open."
          confirmLabel="Discard changes"
          cancelLabel="Keep editing"
          onCancel={() => setDialog(null)}
          onConfirm={() => {
            setDialog(null);
            setDraftNotice(false);
            dispatch({ type: "reset" });
          }}
        />
      )}
      {dialog === "export" && (
        <ExportDialog
          clip={clip}
          media={media}
          store={store}
          beforeExport={beforeExport}
          onClose={() => setDialog(null)}
          onExported={(result, how) => {
            setDialog(null);
            onExported?.(result, how);
          }}
          onKeptAsNew={onKeptAsNew}
        />
      )}
    </>
  );
}
