// The library's three-position switch: videos only (left), everything (middle, the default),
// screenshots only (right). A video camera left of the track and a photo camera right of it;
// three dots on the track mark the stops, and the knob sits on the chosen one.
//
// A press on the track goes to the stop nearest the pointer (never to the next one in turn);
// the knob follows a drag and snaps to the nearest stop on release (Escape puts it back). A
// click on an icon goes to that end. For the keyboard and screen readers it is a radio group
// ("Videos", "All", "Screenshots"): the chosen radio is the one tab stop, Left / Right move
// one stop (no wrapping), Home / End jump to the ends. Always drawn left to right.

import { useRef, useState, type CSSProperties, type KeyboardEvent, type MouseEvent, type PointerEvent } from "react";
import { trackDrag } from "../editor/drag";
import type { MediaFilter } from "../lib/items";
import { MEDIA_STOPS, stepStop, stopAt, trackFraction, type StopIndex, type TrackBox } from "../lib/mediaSwitch";
import { CameraIcon, VideoIcon } from "./Icons";

/** How far inside the track's edges the end stops' centres are (px; matches library.css). */
export const TRACK_INSET = 10;
/** A press that moves less than this is a click, not a drag (px). */
const DRAG_THRESHOLD = 3;

const LABELS: Record<MediaFilter, { name: string; tip: string }> = {
  videos: { name: "Videos", tip: "Videos only" },
  all: { name: "All", tip: "Videos and screenshots" },
  screenshots: { name: "Screenshots", tip: "Screenshots only" },
};

interface Props {
  value: MediaFilter;
  onChange: (value: MediaFilter) => void;
}

export default function MediaSwitch({ value, onChange }: Props) {
  const track = useRef<HTMLDivElement>(null);
  const radios = useRef<(HTMLSpanElement | null)[]>([]);
  // While the knob is dragged: where it is, 0 (left stop) .. 1 (right stop).
  const [dragAt, setDragAt] = useState<number | null>(null);
  const index = MEDIA_STOPS.indexOf(value) as StopIndex;

  /** Goes to `next`. The focus follows to its radio from the keyboard, and from the pointer
   *  only while the focus is already in the switch (a click elsewhere does not take it). */
  function choose(next: StopIndex, focus: "always" | "ifInside") {
    const root = track.current?.closest(".ow-media-switch");
    if (focus === "always" || root?.contains(document.activeElement)) radios.current[next]?.focus();
    if (next !== index) onChange(MEDIA_STOPS[next]);
  }

  const box = (): TrackBox => {
    const r = track.current?.getBoundingClientRect();
    return { left: r?.left ?? 0, width: r?.width ?? 0, inset: TRACK_INSET };
  };

  function onPointerDown(e: PointerEvent<HTMLDivElement>) {
    if (e.button !== 0 || !e.isPrimary) return;
    // No text selection and no focus jump to the radio under the pointer: the chosen one gets it.
    e.preventDefault();
    const startX = e.clientX;
    let x = startX;
    let dragging = false;
    trackDrag(e.currentTarget, e.pointerId, {
      move: (ev) => {
        x = ev.clientX;
        if (!dragging && Math.abs(x - startX) < DRAG_THRESHOLD) return;
        dragging = true;
        setDragAt(trackFraction(x, box()));
      },
      end: (how, ev) => {
        setDragAt(null);
        if (how === "cancel") return;
        choose(stopAt(ev?.clientX ?? x, box()), "ifInside");
      },
    });
  }

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    const next = stepStop(index, e.key);
    if (next === null) return;
    e.preventDefault();
    choose(next, "always");
  }

  // A click without a pointer (a screen reader's activation; Space on a radio): that radio.
  const onRadioClick = (i: StopIndex) => (e: MouseEvent) => {
    if (e.detail === 0) choose(i, "always");
  };

  const at = dragAt ?? index / 2;
  const shows = (kind: "videos" | "screenshots") => value === kind || value === "all";
  const className = ["ow-media-switch", `is-${value}`, dragAt !== null && "is-dragging"].filter(Boolean).join(" ");

  return (
    <div className={className} role="radiogroup" aria-label="Show" dir="ltr" onKeyDown={onKeyDown}>
      <span
        className={shows("videos") ? "ow-media-switch-icon is-videos is-on" : "ow-media-switch-icon is-videos"}
        aria-hidden="true"
        data-tip="Videos only"
        onPointerDown={(e) => e.preventDefault()}
        onClick={() => choose(0, "ifInside")}
      >
        <VideoIcon size={17} />
      </span>
      <div ref={track} className="ow-media-switch-track" onPointerDown={onPointerDown}>
        {MEDIA_STOPS.map((stop, i) => (
          <span key={stop} className="ow-media-switch-stop" style={{ "--stop": i / 2 } as CSSProperties} aria-hidden="true" />
        ))}
        <span className="ow-media-switch-knob" style={{ "--at": String(at) } as CSSProperties} aria-hidden="true" />
        {MEDIA_STOPS.map((stop, i) => (
          <span
            key={stop}
            ref={(el) => {
              radios.current[i] = el;
            }}
            role="radio"
            className="ow-media-switch-radio"
            style={{ "--stop": i / 2 } as CSSProperties}
            aria-label={LABELS[stop].name}
            aria-checked={i === index}
            tabIndex={i === index ? 0 : -1}
            data-tip={LABELS[stop].tip}
            onClick={onRadioClick(i as StopIndex)}
          />
        ))}
      </div>
      <span
        className={shows("screenshots") ? "ow-media-switch-icon is-screenshots is-on" : "ow-media-switch-icon is-screenshots"}
        aria-hidden="true"
        data-tip="Screenshots only"
        onPointerDown={(e) => e.preventDefault()}
        onClick={() => choose(2, "ifInside")}
      >
        <CameraIcon size={17} />
      </span>
    </div>
  );
}
