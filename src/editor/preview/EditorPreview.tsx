// The preview: the source clip in a muted <video> inside a clipping box with the clip's aspect
// ratio, driven by PreviewEngine; one hidden <audio> per source track through Web Audio gains.
// Follows the store (project, user seeks, play/pause) and reports playback back as "tick".
// Pauses when the window is hidden (no playback, frames or timers then). Lets go of every
// source file while the store says so (release.ts) and when it unmounts.

import { convertFileSrc } from "@tauri-apps/api/core";
import { useEffect, useRef, useState, type CSSProperties } from "react";
import { clipVideoUrl } from "../../lib/clipUrls";
import { isDocumentHidden, onVisibilityChange } from "../../lib/visibility";
import type { Clip } from "../../types";
import { selectProject, selectSourceReleased, type EditorClipInfo } from "../model/store";
import { useEditorState, useEditorStore } from "../model/useEditor";
import { createAudioGraph } from "./audioGraph";
import { animationFrameScheduler, PreviewEngine } from "./engine";

export interface EditorPreviewProps {
  media: EditorClipInfo;
  /** The clip file's facts from the library: they version the video's URL (clipUrls.ts), so a
   *  file replaced at the same path is never served from the webview's cache. */
  clip: Pick<Clip, "sizeBytes" | "durationMs">;
}

export default function EditorPreview({ media, clip }: EditorPreviewProps) {
  const store = useEditorStore();
  const videoRef = useRef<HTMLVideoElement>(null);
  const [failed, setFailed] = useState(false);
  const released = useEditorState(selectSourceReleased);
  const videoSrc = clipVideoUrl({ path: media.videoPath, sizeBytes: clip.sizeBytes, durationMs: clip.durationMs });
  const ratio = media.width > 0 && media.height > 0 ? media.width / media.height : 16 / 9;

  useEffect(() => {
    const video = videoRef.current;
    if (!video) return;
    video.muted = true;
    // The cleanup below drops the src, and React won't set an unchanged prop again: after
    // StrictMode's development unmount/remount (or any re-run of this effect) put it back here.
    if (!store.getState().sourceReleased && video.getAttribute("src") !== videoSrc) video.src = videoSrc;

    // Created here, not rendered: an element can feed only one Web Audio source ever, and a
    // remount (or React's development double run) needs fresh ones.
    const audios = new Map<number, HTMLAudioElement>();
    for (const track of media.tracks) {
      const el = document.createElement("audio");
      el.crossOrigin = "anonymous";
      el.preload = "auto";
      audios.set(track.index, el);
    }
    const audioSources = (on: boolean) => {
      for (const track of media.tracks) {
        const el = audios.get(track.index);
        if (!el) continue;
        if (on) {
          el.src = convertFileSrc(track.audioPath);
        } else {
          el.pause();
          el.removeAttribute("src");
          el.load();
        }
      }
    };
    if (!store.getState().sourceReleased) audioSources(true);
    const graph = createAudioGraph(audios);
    const engine = new PreviewEngine({
      video,
      audio: audios,
      output: graph,
      scheduler: animationFrameScheduler,
      callbacks: {
        onTime: (t) => store.dispatch({ type: "tick", t }),
        onPlayingChange: (playing) => store.dispatch({ type: "setPlaying", playing }),
        onZoom: (transform) => {
          video.style.transform = transform;
        },
        onTrackUnavailable: (index) => store.dispatch({ type: "setTrackUnavailable", index }),
      },
    });

    let last = store.getState();
    engine.setProject(selectProject(last), media.fps);
    engine.seek(last.playhead);
    const off = store.subscribe(() => {
      const s = store.getState();
      const prev = last;
      last = s; // before calling the engine: its reports dispatch (and land here) again
      if (s.history.present !== prev.history.present) engine.setProject(s.history.present, media.fps);
      if (s.seekSeq !== prev.seekSeq) engine.seek(s.playhead);
      if (s.sourceReleased !== prev.sourceReleased) {
        // The video's src follows the same state in the markup.
        engine.pause();
        audioSources(!s.sourceReleased);
        if (!s.sourceReleased) engine.seek(s.playhead);
      }
      if (s.playing !== prev.playing) {
        if (s.playing && isDocumentHidden()) store.dispatch({ type: "setPlaying", playing: false });
        else if (s.playing) engine.play();
        else engine.pause();
      }
    });
    const offVisible = onVisibilityChange((visible) => {
      if (!visible) store.dispatch({ type: "setPlaying", playing: false });
    });
    // The first frame at the playhead once the file is open.
    const onLoaded = () => {
      if (store.getState().sourceReleased) return;
      setFailed(false);
      engine.seek(store.getState().playhead);
    };
    const onError = () => {
      if (!store.getState().sourceReleased) setFailed(true);
    };
    video.addEventListener("loadedmetadata", onLoaded);
    video.addEventListener("error", onError);

    return () => {
      off();
      offVisible();
      video.removeEventListener("loadedmetadata", onLoaded);
      video.removeEventListener("error", onError);
      engine.dispose();
      graph.dispose();
      audioSources(false);
      // Let go of the clip file now, not when the element is collected.
      video.pause();
      video.removeAttribute("src");
      video.load();
      store.dispatch({ type: "setPlaying", playing: false });
    };
  }, [store, media, videoSrc]);

  return (
    <div className="ow-editor-frame" style={{ "--ratio": ratio } as CSSProperties} data-testid="editor-frame">
      <video
        ref={videoRef}
        className="ow-editor-video"
        src={released ? undefined : videoSrc}
        preload="auto"
        playsInline
        muted
        disablePictureInPicture
        hidden={failed}
      />
      {failed && (
        <p className="ow-error ow-video-error" role="alert">
          This clip could not be played: <span className="ow-path">{media.videoPath}</span>
        </p>
      )}
    </div>
  );
}
