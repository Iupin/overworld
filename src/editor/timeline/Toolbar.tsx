// Above the lanes: Split, Delete segment, Add zoom keyframe, Undo/Redo, snapping, the edited
// length, and the timeline's zoom (out, slider, in, fit).

import type { CSSProperties } from "react";
import { TrashIcon } from "../../components/Icons";
import { formatTime } from "../format";
import { FitIcon, KeyframeIcon, MagnetIcon, RedoIcon, ScissorsIcon, UndoIcon, ZoomInIcon, ZoomOutIcon } from "../icons";
import {
  selectSplitBlock,
  selectCanRedo,
  selectCanUndo,
  selectSelection,
  selectTotal,
  VIEW_MAX_PX_PER_S,
} from "../model/store";
import { useEditorState, useEditorStore } from "../model/useEditor";
import { minPxPerSecond, sliderFromPps } from "./view";

export const ZOOM_SLIDER_STEPS = 1000;

interface Props {
  snapping: boolean;
  onSnapping: (on: boolean) => void;
  onZoomBy: (factor: number) => void;
  onFit: () => void;
  onSlider: (fraction: number) => void;
  width: number;
}

export default function Toolbar({ snapping, onSnapping, onZoomBy, onFit, onSlider, width }: Props) {
  const store = useEditorStore();
  const dispatch = store.dispatch;
  const canUndo = useEditorState(selectCanUndo);
  const canRedo = useEditorState(selectCanRedo);
  const total = useEditorState(selectTotal);
  const selection = useEditorState(selectSelection);
  const segmentCount = useEditorState((s) => s.history.present.segments.length);
  const pps = useEditorState((s) => s.view.pxPerSecond);
  const playing = useEditorState((s) => s.playing);
  const splitBlock = useEditorState(selectSplitBlock);

  const min = Math.min(minPxPerSecond(total, width > 0 ? width : 800), pps);
  const slider = Math.round(sliderFromPps(pps, min, VIEW_MAX_PX_PER_S) * ZOOM_SLIDER_STEPS);
  const canDelete = selection.kind === "segment" && segmentCount > 1;

  return (
    <div className="ow-tl-toolbar" role="toolbar" aria-label="Timeline tools">
      {/* A disabled button gets no hover: the tip sits on a wrapper, the reason is its description. */}
      <span className="ow-tl-tool-wrap" data-tip={splitBlock ?? "Split at the playhead (S)"}>
        <button
          type="button"
          className="ow-icon-button"
          aria-label="Split"
          disabled={splitBlock !== null}
          aria-describedby={splitBlock ? "ow-tl-split-why" : undefined}
          onClick={() => dispatch({ type: "split" })}
        >
          <ScissorsIcon size={17} />
        </button>
      </span>
      {splitBlock && (
        <span id="ow-tl-split-why" className="ow-sr-only">
          {splitBlock}
        </span>
      )}
      <button
        type="button"
        className="ow-icon-button is-danger"
        aria-label="Delete segment"
        data-tip={segmentCount > 1 ? "Delete the selected segment (Delete)" : "The last segment can't be deleted"}
        disabled={!canDelete}
        onClick={() => selection.kind === "segment" && dispatch({ type: "deleteSegment", id: selection.id })}
      >
        <TrashIcon size={17} />
      </button>
      <button
        type="button"
        className="ow-icon-button"
        aria-label="Add zoom keyframe"
        data-tip="Add a zoom keyframe at the playhead (K)"
        disabled={playing}
        onClick={() => dispatch({ type: "addKeyframe" })}
      >
        <KeyframeIcon size={17} />
      </button>
      <span className="ow-tl-sep" aria-hidden="true" />
      <button
        type="button"
        className="ow-icon-button"
        aria-label="Undo"
        data-tip="Undo (Ctrl+Z)"
        disabled={!canUndo}
        onClick={() => dispatch({ type: "undo" })}
      >
        <UndoIcon size={17} />
      </button>
      <button
        type="button"
        className="ow-icon-button"
        aria-label="Redo"
        data-tip="Redo (Ctrl+Y)"
        disabled={!canRedo}
        onClick={() => dispatch({ type: "redo" })}
      >
        <RedoIcon size={17} />
      </button>
      <span className="ow-tl-sep" aria-hidden="true" />
      <button
        type="button"
        className="ow-icon-button ow-tl-toggle"
        aria-label="Snapping"
        aria-pressed={snapping}
        data-tip={snapping ? "Snapping on (hold Alt to skip)" : "Snapping off (hold Alt to snap)"}
        onClick={() => onSnapping(!snapping)}
      >
        <MagnetIcon size={17} />
      </button>

      <span className="ow-tl-length" aria-live="polite">
        Length <strong>{formatTime(total)}</strong>
      </span>

      <div className="ow-tl-zoom" role="group" aria-label="Timeline zoom">
        <button
          type="button"
          className="ow-icon-button"
          aria-label="Zoom out"
          data-tip="Zoom out (Ctrl+wheel)"
          onClick={() => onZoomBy(1 / 1.6)}
        >
          <ZoomOutIcon size={17} />
        </button>
        <input
          type="range"
          className="ow-range ow-tl-zoom-slider"
          min={0}
          max={ZOOM_SLIDER_STEPS}
          step={1}
          value={slider}
          aria-label="Zoom level"
          aria-valuetext={`${Math.round(pps)} pixels per second`}
          style={{ "--fill": `${(slider / ZOOM_SLIDER_STEPS) * 100}%` } as CSSProperties}
          onChange={(e) => onSlider(Number(e.target.value) / ZOOM_SLIDER_STEPS)}
        />
        <button
          type="button"
          className="ow-icon-button"
          aria-label="Zoom in"
          data-tip="Zoom in (Ctrl+wheel)"
          onClick={() => onZoomBy(1.6)}
        >
          <ZoomInIcon size={17} />
        </button>
        <button
          type="button"
          className="ow-icon-button"
          aria-label="Fit"
          data-tip="Fit the whole edit"
          onClick={onFit}
        >
          <FitIcon size={17} />
        </button>
      </div>
    </div>
  );
}
