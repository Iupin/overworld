// "What's new in X": a version's release notes in a small modal dialog. Shown once after an
// update (App) and on demand from About. Focus moves in and stays in (Tab cycles), Escape and
// the button close it (not a press on the backdrop: the first click on a window that just
// opened would dismiss the notes for good), and focus returns where it was.

import { useEffect, useId, useRef, type KeyboardEvent } from "react";
import { Markdown } from "../lib/markdown";
import type { ReleaseNotes } from "../lib/updates";
import LiveRegion from "./LiveRegion";

const FOCUSABLE = 'a[href], button:not(:disabled), [tabindex]:not([tabindex="-1"])';

export default function WhatsNew({ notes, onClose }: { notes: ReleaseNotes; onClose: () => void }) {
  const box = useRef<HTMLDivElement>(null);
  const titleId = useId();

  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    box.current?.querySelector<HTMLElement>("[data-autofocus]")?.focus();
    return () => {
      if (before && before.isConnected) before.focus();
    };
  }, []);

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
      return;
    }
    if (e.key !== "Tab") return;
    const items = Array.from(box.current?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? []);
    if (items.length === 0) return;
    const at = items.indexOf(document.activeElement as HTMLElement);
    const next = e.shiftKey ? (at <= 0 ? items.length - 1 : at - 1) : at === items.length - 1 ? 0 : at + 1;
    e.preventDefault();
    items[next].focus();
  }

  return (
    <div className="ow-whats-new-scrim">
      <div
        ref={box}
        className="ow-whats-new"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
        <LiveRegion />
        <h2 className="ow-whats-new-title" id={titleId}>
          What's new in {notes.version}
        </h2>
        <div className="ow-whats-new-body" tabIndex={0} role="region" aria-label="Release notes">
          <Markdown text={notes.notes} baseLevel={3} />
        </div>
        <div className="ow-whats-new-actions">
          <button type="button" className="ow-button ow-button-primary" data-autofocus onClick={onClose}>
            Got it
          </button>
        </div>
      </div>
    </div>
  );
}
