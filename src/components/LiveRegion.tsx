// An always-present, polite live region for short announcements (the editor's toast). A screen
// reader hears a live region only while it is in the accessibility tree, and content outside an
// open aria-modal dialog (the Player) is left out of it; a region inserted already holding its
// text is often not read either. So every modal keeps an empty region of its own, and a message
// goes to the innermost region mounted (the last one), which changes its text.

import { useLayoutEffect, useState, useSyncExternalStore } from "react";

interface Message {
  text: string;
  /** Goes up with every announcement: the same words again are new content. */
  seq: number;
  /** The region that says it (the innermost when it was announced). */
  region: number | null;
}

let regions: number[] = [];
let message: Message = { text: "", seq: 0, region: null };
let lastId = 0;
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((l) => l());
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => listeners.delete(l);
};

/** Says `text` politely, through the innermost live region. */
export function announce(text: string) {
  message = { text, seq: message.seq + 1, region: regions.at(-1) ?? null };
  notify();
}

export default function LiveRegion() {
  const [id] = useState(() => ++lastId);
  useLayoutEffect(() => {
    regions = [...regions, id];
    return () => {
      regions = regions.filter((r) => r !== id);
    };
  }, [id]);
  const current = useSyncExternalStore(subscribe, () => message);
  return (
    <div className="ow-sr-only" aria-live="polite" aria-atomic="true">
      {current.region === id && current.text ? <span key={current.seq}>{current.text}</span> : null}
    </div>
  );
}
