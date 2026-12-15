// The library grid's month sections (the date sorts): runs of clips made in the same calendar
// month, local time, in the order they are shown.

import type { Clip } from "../types";

export interface MonthSection {
  /** "2026-12": unique per month. */
  key: string;
  /** "December 2026". */
  label: string;
  clips: Clip[];
}

// Made once; it keeps the time zone of that moment, so it is given the middle of the month the
// key names (local now), which no zone change moves into another month.
const monthLabel = new Intl.DateTimeFormat(undefined, { month: "long", year: "numeric" });
const labelOf = (key: string) => {
  const [year, month] = key.split("-").map(Number);
  return monthLabel.format(new Date(year, month - 1, 15));
};

/** The local calendar month of a clip's creation time (Unix seconds). */
export function monthKey(createdAt: number): string {
  const d = new Date(createdAt * 1000);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}`;
}

/** `clips` (already filtered and sorted by date, either direction) cut into one section per
 *  month, in the same order; a month without clips has no section. */
export function monthSections(clips: readonly Clip[]): MonthSection[] {
  const sections: MonthSection[] = [];
  for (const clip of clips) {
    const key = monthKey(clip.createdAt);
    const last = sections.at(-1);
    if (last && last.key === key) {
      last.clips.push(clip);
    } else {
      sections.push({ key, label: labelOf(key), clips: [clip] });
    }
  }
  return sections;
}
