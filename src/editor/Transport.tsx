// Under the preview: frame back, play/pause, frame forward, and time / total (timeline time).

import { formatTime } from "./format";
import { FrameBackIcon, FrameForwardIcon, PauseIcon, PlayFilledIcon } from "./icons";
import { selectPlayhead, selectPlaying, selectTotal } from "./model/store";
import { useEditorDispatch, useEditorState } from "./model/useEditor";

export default function Transport() {
  const dispatch = useEditorDispatch();
  const playing = useEditorState(selectPlaying);
  const playhead = useEditorState(selectPlayhead);
  const total = useEditorState(selectTotal);

  return (
    <div className="ow-editor-transport" role="group" aria-label="Playback">
      <button
        type="button"
        className="ow-icon-button"
        aria-label="Previous frame"
        data-tip="Previous frame (←)"
        onClick={() => dispatch({ type: "step", frames: -1 })}
      >
        <FrameBackIcon size={18} />
      </button>
      <button
        type="button"
        className="ow-icon-button ow-editor-play"
        aria-label={playing ? "Pause" : "Play"}
        data-tip={playing ? "Pause (Space)" : "Play (Space)"}
        onClick={() => dispatch({ type: "togglePlay" })}
      >
        {playing ? <PauseIcon size={18} /> : <PlayFilledIcon size={18} />}
      </button>
      <button
        type="button"
        className="ow-icon-button"
        aria-label="Next frame"
        data-tip="Next frame (→)"
        onClick={() => dispatch({ type: "step", frames: 1 })}
      >
        <FrameForwardIcon size={18} />
      </button>
      <span className="ow-editor-time" aria-label="Time">
        <span data-testid="editor-time">{formatTime(playhead)}</span>
        <span className="ow-editor-time-total"> / {formatTime(total)}</span>
      </span>
    </div>
  );
}
