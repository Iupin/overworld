// PLACEHOLDER for the inspector (part 2 replaces this file: speed slider, zoom scale/position
// controls, richer clip facts). For now it shows what is selected, with the speed presets.

import { formatSpeed, formatTime } from "./format";
import { SPEED_PRESETS } from "./model/constants";
import { selectProject, selectSelection, selectTotal, type EditorClipInfo } from "./model/store";
import { segmentLength } from "./model/timeMap";
import { useEditorDispatch, useEditorState } from "./model/useEditor";

export default function Inspector({ media }: { media: EditorClipInfo }) {
  const dispatch = useEditorDispatch();
  const project = useEditorState(selectProject);
  const selection = useEditorState(selectSelection);
  const total = useEditorState(selectTotal);

  let body;
  if (selection.kind === "segment") {
    const index = project.segments.findIndex((s) => s.id === selection.id);
    const seg = project.segments[index];
    body = (
      <section className="ow-panel" aria-label="Segment">
        <span className="ow-panel-title" aria-hidden="true">
          Segment {index + 1}
        </span>
        <dl className="ow-facts-compact">
          <dt>From</dt>
          <dd>
            {formatTime(seg.start)} to {formatTime(seg.end)} of the clip
          </dd>
          <dt>Length</dt>
          <dd>{formatTime(segmentLength(seg))}</dd>
        </dl>
        <div className="ow-editor-speeds" role="group" aria-label="Speed">
          {SPEED_PRESETS.map((speed) => (
            <button
              key={speed}
              type="button"
              className="ow-button ow-button-small"
              aria-pressed={seg.speed === speed}
              onClick={() => dispatch({ type: "setSpeed", id: seg.id, speed })}
            >
              {formatSpeed(speed)}
            </button>
          ))}
        </div>
      </section>
    );
  } else if (selection.kind === "keyframe") {
    const k = project.zoom.find((z) => z.id === selection.id);
    body = k && (
      <section className="ow-panel" aria-label="Zoom keyframe">
        <span className="ow-panel-title" aria-hidden="true">
          Zoom keyframe
        </span>
        <dl className="ow-facts-compact">
          <dt>At</dt>
          <dd>{formatTime(k.t)} of the clip</dd>
          <dt>Scale</dt>
          <dd>{formatSpeed(k.scale)}</dd>
          <dt>Centre</dt>
          <dd>
            {Math.round(k.cx * 100)}%, {Math.round(k.cy * 100)}%
          </dd>
        </dl>
      </section>
    );
  } else {
    body = (
      <section className="ow-panel" aria-label="Clip">
        <span className="ow-panel-title" aria-hidden="true">
          Clip
        </span>
        <dl className="ow-facts-compact">
          <dt>Length</dt>
          <dd>
            {formatTime(total)}
            {Math.abs(total - media.durationS) > 0.005 && (
              <span className="ow-editor-was"> (was {formatTime(media.durationS)})</span>
            )}
          </dd>
          <dt>Segments</dt>
          <dd>{project.segments.length}</dd>
          <dt>Video</dt>
          <dd>
            {media.width}×{media.height}, {Math.round(media.fps)} fps
          </dd>
          <dt>Audio</dt>
          <dd>
            {media.tracks.length === 0
              ? "None"
              : media.tracks
                  .filter((t) => project.audio.find((a) => a.index === t.index)?.included)
                  .map((t) => t.label)
                  .join(", ") || "All tracks left out"}
          </dd>
        </dl>
        <p className="ow-panel-note">Select a segment in the timeline to change its speed.</p>
      </section>
    );
  }

  return (
    <aside className="ow-editor-inspector" aria-label="Inspector">
      {body}
    </aside>
  );
}
