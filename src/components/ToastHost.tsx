// The one place the library's toasts show (what the Editor did, a normalisation that failed, a
// batch delete's result, a game order that could not be stored): `showToast` from anywhere,
// one toast at a time (a new one replaces the one shown), so two never overlap. Both the
// Library and the sidebar's game rail mount a host (each can be on screen without the other in
// tests); only the first mounted shows the toast, the others keep just their live region.

import { useLayoutEffect, useState, useSyncExternalStore } from "react";
import EditorToast, { type EditorToastMessage } from "../editor/EditorToast";
import LiveRegion from "./LiveRegion";

export type ToastMessage = Omit<EditorToastMessage, "id">;

interface State {
  toast: EditorToastMessage | null;
  /** The host that shows it. */
  owner: number | null;
}

let state: State = { toast: null, owner: null };
let hosts: number[] = [];
let lastToast = 0;
let lastHost = 0;
const listeners = new Set<() => void>();
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => listeners.delete(l);
};
function set(next: Partial<State>) {
  state = { ...state, ...next };
  listeners.forEach((l) => l());
}

/** Shows `toast` (in place of the one shown). */
export function showToast(toast: ToastMessage) {
  set({ toast: { ...toast, id: ++lastToast } });
}

function expire(id: number) {
  if (state.toast?.id === id) set({ toast: null });
}

export default function ToastHost() {
  const [id] = useState(() => ++lastHost);
  useLayoutEffect(() => {
    hosts = [...hosts, id];
    set({ owner: hosts[0] });
    return () => {
      hosts = hosts.filter((h) => h !== id);
      // With no host left nothing is shown, and nothing waits for the next one.
      set(hosts.length === 0 ? { owner: null, toast: null } : { owner: hosts[0] });
    };
  }, [id]);
  const current = useSyncExternalStore(subscribe, () => state);
  return current.owner === id ? <EditorToast toast={current.toast} onDone={expire} /> : <LiveRegion />;
}
