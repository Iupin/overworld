// Turns a rejected command promise into text for the user. Commands reject with an
// `AppError` ({ kind, message }); failures inside Tauri's invoke layer reject with a string.
// A message may start with fixed markers for the frontend to match on, e.g.
// "[export-kept-as-new] [clip 42] …": they are read with `errorMarkers` and never shown.

const FALLBACK = "Something went wrong";

const LEADING_MARKERS = /^(?:\s*\[[^\]\n]*\])+\s*/;

/** The raw message, markers included ("" when there is none). */
function rawMessage(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  if (typeof e === "object" && e !== null && "message" in e) {
    const message = (e as { message: unknown }).message;
    if (typeof message === "string") return message;
  }
  return "";
}

/** The text to show: the message without its leading markers. */
export function errorMessage(e: unknown): string {
  return rawMessage(e).replace(LEADING_MARKERS, "").trim() || FALLBACK;
}

/** The message's leading markers, without brackets: ["export-kept-as-new", "clip 42"]. */
export function errorMarkers(e: unknown): string[] {
  const lead = LEADING_MARKERS.exec(rawMessage(e));
  if (!lead) return [];
  return Array.from(lead[0].matchAll(/\[([^\]\n]*)\]/g), (m) => m[1].trim());
}

export const hasErrorMarker = (e: unknown, marker: string) => errorMarkers(e).includes(marker);

/** A replace kept as a new clip ("[export-kept-as-new] [clip <id>] …"): that clip's id. */
export function keptAsNewClipId(e: unknown): number | null {
  const markers = errorMarkers(e);
  if (!markers.includes("export-kept-as-new")) return null;
  for (const m of markers) {
    const id = /^clip (\d+)$/.exec(m);
    if (id) return Number(id[1]);
  }
  return null;
}
