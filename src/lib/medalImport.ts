// The words of the "Import from Medal" dialog: the preview before an import and the summary
// after it (see `components/MedalImport.tsx`). The summary is explicit by the owner's wish:
// "Imported N of M clips", then separate lines for already imported, skipped, failed and the
// clips only in Medal's cloud (also shown in the preview, with what to do about them). Edits
// from Medal's Edits folder are part of the clips and counted on a line of their own.

import type { ImportPreview, ImportSummary } from "../types";
import { formatSize } from "./updateView";

const clips = (n: number) => `${n} ${n === 1 ? "clip" : "clips"}`;
const games = (n: number) => `${n} ${n === 1 ? "game" : "games"}`;
const edits = (n: number) => `${n} ${n === 1 ? "edit" : "edits"}`;

/** "N clips, of which K edits from Medal's Edits folder (<detail>)."; null without edits. */
export function editsLine(total: number, edited: number, detail: string): string | null {
  if (edited <= 0) return null;
  return `${clips(total)}, of which ${edits(edited)} from Medal's Edits folder (${detail}).`;
}

/** Sizes in GB from 1 GB up ("3.0 GB", "120 GB"), else as the update download shows them. */
export function formatBytes(bytes: number): string {
  const gb = bytes / 1024 ** 3;
  if (gb >= 100) return `${Math.round(gb)} GB`;
  if (gb >= 1) return `${gb.toFixed(1)} GB`;
  return formatSize(bytes);
}

/** The summary's line about clips only in Medal's cloud; null when there are none. */
export function cloudOnlyLine(n: number): string | null {
  if (n <= 0) return null;
  return n === 1
    ? "1 clip is only in Medal's cloud and was not imported — download it in Medal, then run the import again."
    : `${n} clips are only in Medal's cloud and were not imported — download them in Medal, then run the import again.`;
}

/** Clips Medal lists as on this PC (never uploaded) whose file is gone; null when none. */
export function missingLine(n: number): string | null {
  if (n <= 0) return null;
  return n === 1
    ? "1 clip Medal lists as saved on this PC has no file any more and is not in Medal's cloud, so it cannot be imported."
    : `${n} clips Medal lists as saved on this PC have no file any more and are not in Medal's cloud, so they cannot be imported.`;
}

export interface PreviewView {
  headline: string;
  lines: string[];
  /** Space needed and free; null when nothing is new. */
  space: string | null;
  /** The cloud-only advice; null when there are none. */
  cloud: string | null;
  /** Why the import cannot start (shown as an error); null when it can or nothing is new. */
  problem: string | null;
  canImport: boolean;
}

export function previewView(p: ImportPreview): PreviewView {
  const lines: string[] = [];
  const editLine = editsLine(p.clips, p.edits, `${p.newEdits} new`);
  if (editLine) lines.push(editLine);
  if (!p.indexFound)
    lines.push("Medal's clip list could not be read, so titles, games and dates come from the folders and files.");
  if (p.alreadyImported > 0)
    lines.push(`${clips(p.alreadyImported)} ${p.alreadyImported === 1 ? "was" : "were"} imported before and ${p.alreadyImported === 1 ? "is" : "are"} left out.`);
  const missing = missingLine(p.missing);
  if (missing) lines.push(missing);
  if (p.skipped.length > 0) lines.push(`${clips(p.skipped.length)} will be skipped:`);
  const cloud =
    p.cloudOnly <= 0
      ? null
      : p.cloudOnly === 1
        ? "1 clip is only in Medal's cloud and will not be imported — download it in Medal first, then run the import again."
        : `${p.cloudOnly} clips are only in Medal's cloud and will not be imported — download them in Medal first, then run the import again.`;
  if (p.newClips === 0) {
    return { headline: "No new clips to import", lines, space: null, cloud, problem: null, canImport: false };
  }
  const headline = `${p.newClips} new ${p.newClips === 1 ? "clip" : "clips"} from ${games(p.games)} (${formatBytes(p.totalBytes)})`;
  const free = p.freeBytes === null ? "free space unknown" : `${formatBytes(p.freeBytes)} free`;
  const space = `Needs ${formatBytes(p.neededBytes)} free; ${free}.`;
  const short = p.freeBytes !== null && p.freeBytes < p.neededBytes;
  const problem = short
    ? `Not enough free space on the clips folder's drive: the import needs ${formatBytes(p.neededBytes)}. Free some space or choose another clips folder.`
    : null;
  return { headline, lines, space, cloud, problem, canImport: !short };
}

export interface SummaryView {
  headline: string;
  /** In order; "N skipped:" and "N failed:" are followed by their lists (`summary.skipped`/`failed`). */
  lines: string[];
}

export function summaryView(s: ImportSummary): SummaryView {
  const lines: string[] = [];
  if (s.cancelled && s.notStarted > 0)
    lines.push(`Cancelled: ${clips(s.notStarted)} ${s.notStarted === 1 ? "was" : "were"} not imported. Run the import again to bring them in.`);
  else if (s.cancelled) lines.push("Cancelled.");
  const editLine = editsLine(s.total, s.edits, `${s.importedEdits} imported`);
  if (editLine) lines.push(editLine);
  if (!s.indexFound)
    lines.push("Medal's clip list could not be read, so titles, games and dates came from the folders and files.");
  if (s.alreadyImported > 0) lines.push(`${s.alreadyImported} already imported.`);
  if (s.skipped.length > 0) lines.push(`${s.skipped.length} skipped:`);
  if (s.failed.length > 0) lines.push(`${s.failed.length} failed:`);
  // After an internal stop (not a cancel) the clips never tried still need a line of their own,
  // so the lines add up to the total.
  if (!s.cancelled && s.notStarted > 0)
    lines.push(
      `${clips(s.notStarted)} ${s.notStarted === 1 ? "was" : "were"} not tried. Run the import again to bring ${s.notStarted === 1 ? "it" : "them"} in.`,
    );
  const missing = missingLine(s.missing);
  if (missing) lines.push(missing);
  const cloud = cloudOnlyLine(s.cloudOnly);
  if (cloud) lines.push(cloud);
  return { headline: `Imported ${s.imported} of ${clips(s.total)}`, lines };
}
