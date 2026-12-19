// What the "Screenshot saved" toast says when its Open could not open the screenshot.

/** "busy": another item is open (it is not replaced). "missing": the screenshot was not in
 *  the list loaded after asking: not listed yet, or deleted, renamed or moved since it was
 *  saved (the Library cannot tell these apart, so the words cover them all). */
export function openFailedNote(outcome: "missing" | "busy"): string {
  return outcome === "busy"
    ? "Close the clip or screenshot that is open, then try again."
    : "It was not found in the library. It may have been renamed, moved or deleted.";
}
