// The Editor view: replaces the Player over the stage. Header (Back, clip name, Undo/Redo,
// Discard changes, Export), the preview with its transport, the inspector at the right and the
// timeline across the bottom. Opens the clip's preview media (editor_open), restores a saved
// draft, autosaves changes as a draft and frees the media (editor_close) when it goes.

import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { BackIcon } from "../components/Icons";
import { errorMessage } from "../lib/errors";
import type { Clip } from "../types";
import { closeEditor, openEditor } from "./api";
import { formatTime } from "./format";
import { ExportIcon, RedoIcon, UndoIcon } from "./icons";
import Inspector from "./Inspector";
import { normalizeProject } from "./model/project";
import {
  createEditorStore,
  selectCanRedo,
  selectCanUndo,
  selectProject,
  selectTotal,
  selectUnchanged,
  type EditorClipInfo,
  type EditorStore,
} from "./model/store";
import { useDraftAutosave } from "./model/useDraftAutosave";
import { EditorProvider, useEditorDispatch, useEditorState, useEditorStore } from "./model/useEditor";
import EditorPreview from "./preview/EditorPreview";
import Timeline from "./Timeline";
import Transport from "./Transport";
import type { EditProject } from "./types";
import { useEditorShortcuts } from "./useEditorShortcuts";
import "../styles/editor.css";

export interface EditorCloseResult {
  /** The edit is kept as a draft (it differs from the clip); the owner may say so. */
  draftKept: boolean;
}

export interface EditorProps {
  clip: Clip;
  /** Back: the owner shows the Player again. */
  onClose: (result: EditorCloseResult) => void;
  /** Export was pressed (only when something changed). Part 2: the export dialog. */
  onExport?: (project: EditProject, store: EditorStore) => void;
}

type Loaded = { media: EditorClipInfo; store: EditorStore; openedWithDraft: boolean };

export default function Editor({ clip, onClose, onExport }: EditorProps) {
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const rootRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    rootRef.current?.focus();
  }, []);

  useEffect(() => {
    let cancelled = false;
    setError(null);
    openEditor(clip.id).then(
      (media) => {
        if (cancelled) return;
        const { project: draft, ...info } = media;
        const project = normalizeProject(draft, media);
        setLoaded({ media: info, store: createEditorStore(info, project), openedWithDraft: draft !== null });
      },
      (e) => !cancelled && setError(errorMessage(e)),
    );
    return () => {
      cancelled = true;
    };
  }, [clip.id, attempt]);

  // The cached preview media goes with the editor.
  useEffect(() => () => void closeEditor(clip.id).catch(() => {}), [clip.id]);

  const [saveError, setSaveError] = useState<string | null>(null);
  const autosave = useDraftAutosave(loaded?.store ?? null, loaded?.openedWithDraft ?? false, (e) =>
    setSaveError(errorMessage(e)),
  );
  useEditorShortcuts(loaded?.store ?? null);

  const leave = useCallback(async () => {
    const store = loaded?.store;
    const a = autosave.current;
    if (a) await a.flush();
    const unchanged = store ? selectUnchanged(store.getState()) : true;
    onClose({ draftKept: !unchanged && (a?.hasDraft() ?? false) });
  }, [loaded, autosave, onClose]);

  return (
    <div ref={rootRef} className="ow-editor" role="region" aria-label={`Editing ${clip.name}`} tabIndex={-1}>
      {loaded ? (
        <EditorProvider store={loaded.store}>
          <Workspace clip={clip} media={loaded.media} onBack={() => void leave()} onExport={onExport} />
          {saveError && (
            <p className="ow-error ow-editor-save-error" role="alert">
              Could not keep the draft: {saveError}
            </p>
          )}
        </EditorProvider>
      ) : (
        <>
          <Header clip={clip} onBack={() => onClose({ draftKept: false })} />
          <div className="ow-editor-state">
            {error ? (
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
  onBack,
  onExport,
}: {
  clip: Clip;
  media: EditorClipInfo;
  onBack: () => void;
  onExport?: EditorProps["onExport"];
}) {
  const dispatch = useEditorDispatch();
  const canUndo = useEditorState(selectCanUndo);
  const canRedo = useEditorState(selectCanRedo);
  const unchanged = useEditorState(selectUnchanged);
  const project = useEditorState(selectProject);
  const total = useEditorState(selectTotal);
  const store = useEditorStore();

  return (
    <>
      <Header clip={clip} onBack={onBack}>
        <span className="ow-editor-length" aria-live="polite">
          {unchanged ? "No changes" : `New length ${formatTime(total)}`}
        </span>
        <div className="ow-editor-actions">
          <button
            type="button"
            className="ow-icon-button"
            aria-label="Undo"
            data-tip="Undo (Ctrl+Z)"
            disabled={!canUndo}
            onClick={() => dispatch({ type: "undo" })}
          >
            <UndoIcon size={18} />
          </button>
          <button
            type="button"
            className="ow-icon-button"
            aria-label="Redo"
            data-tip="Redo (Ctrl+Y)"
            disabled={!canRedo}
            onClick={() => dispatch({ type: "redo" })}
          >
            <RedoIcon size={18} />
          </button>
          <button
            type="button"
            className="ow-button ow-button-quiet"
            disabled={unchanged}
            onClick={() => dispatch({ type: "reset" })}
          >
            Discard changes
          </button>
          <button
            type="button"
            className="ow-button ow-button-primary"
            disabled={unchanged}
            data-tip={unchanged ? "Change something first" : undefined}
            onClick={() => onExport?.(project, store)}
          >
            <ExportIcon size={16} />
            Export
          </button>
        </div>
      </Header>
      <div className="ow-editor-body">
        <div className="ow-editor-stage">
          <EditorPreview media={media} />
          <Transport />
        </div>
        <Inspector media={media} />
      </div>
      <Timeline />
    </>
  );
}
