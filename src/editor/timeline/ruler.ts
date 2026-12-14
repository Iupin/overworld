// The time ruler's ticks: a "nice" major step chosen for the zoom level (labels never closer
// than MIN_MAJOR_PX), minor ticks dividing it, and label text with as much precision as the
// step needs. Times are timeline seconds.

/** Labels are at least this far apart. */
export const MIN_MAJOR_PX = 72;
/** Minor ticks are at least this far apart (else there are none). */
export const MIN_MINOR_PX = 8;

/** Major steps, seconds, ascending; with the ways each may be divided into minor ticks (best first). */
const STEPS: [number, number[]][] = [
  [0.05, [5]],
  [0.1, [10, 5, 2]],
  [0.25, [5]],
  [0.5, [5]],
  [1, [10, 4, 2]],
  [2, [4, 2]],
  [5, [5]],
  [10, [10, 5, 2]],
  [15, [3]],
  [30, [6, 3]],
  [60, [6, 4, 2]],
  [120, [4, 2]],
  [300, [5]],
  [600, [10, 2]],
  [900, [3]],
  [1800, [6, 3]],
  [3600, [6, 4, 2]],
];

export interface TickSteps {
  major: number;
  minor: number;
}

export function tickSteps(pxPerSecond: number): TickSteps {
  const entry = STEPS.find(([step]) => step * pxPerSecond >= MIN_MAJOR_PX) ?? STEPS[STEPS.length - 1];
  const [major, divisions] = entry;
  const n = divisions.find((d) => (major / d) * pxPerSecond >= MIN_MINOR_PX) ?? 1;
  return { major, minor: major / n };
}

/** Rounds away float noise (0.30000000000000004 -> 0.3). */
const tidy = (t: number) => Math.round(t * 1e6) / 1e6;

export interface RulerTicks {
  /** Major tick times (labelled). */
  major: number[];
  /** Minor tick times (not at a major). */
  minor: number[];
  /** The major step. */
  step: number;
}

/** The ticks covering [fromS, toS] (one before it included, so an edge tick is drawn). */
export function rulerTicks(pxPerSecond: number, fromS: number, toS: number): RulerTicks {
  const { major, minor } = tickSteps(pxPerSecond);
  const majors: number[] = [];
  for (let i = Math.max(0, Math.floor(fromS / major)); i * major <= toS + major * 1e-9; i++) majors.push(tidy(i * major));
  const minors: number[] = [];
  const per = Math.round(major / minor);
  if (per > 1) {
    for (let j = Math.max(1, Math.floor(fromS / minor)); j * minor <= toS + minor * 1e-9; j++) {
      if (j % per !== 0) minors.push(tidy(j * minor));
    }
  }
  return { major: majors, minor: minors, step: major };
}

function decimalsOf(step: number): number {
  for (let d = 0; d < 3; d++) {
    const v = step * 10 ** d;
    if (Math.abs(v - Math.round(v)) < 1e-9) return d;
  }
  return 3;
}

/** "1:15", "1:01:02", "0:02.25": whole seconds for steps of a second and more, else the step's decimals. */
export function formatRulerLabel(t: number, step: number): string {
  const d = step >= 1 ? 0 : decimalsOf(step);
  const scale = 10 ** d;
  const units = Math.round(Math.max(0, t) * scale);
  const whole = Math.floor(units / scale);
  const frac = units % scale;
  const h = Math.floor(whole / 3600);
  const m = Math.floor((whole % 3600) / 60);
  const s = whole % 60;
  const ss = String(s).padStart(2, "0") + (d > 0 ? `.${String(frac).padStart(d, "0")}` : "");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

/** Labels sit this far right of their tick, and at least this far inside the lane's edges. */
export const LABEL_OFFSET_PX = 4;
const LABEL_EDGE_PX = 2;
const LABEL_GAP_PX = 8;

/**
 * Where to draw each major tick's label (lane pixels), or null to leave it out, so that none is
 * cut at an edge: the label of a tick just off the left edge sticks to the edge (unless it would
 * run into the next label), and one that would be cut at the right is left out.
 */
export function placeRulerLabels(xs: readonly number[], widths: readonly number[], laneWidth: number): (number | null)[] {
  return xs.map((x, i) => {
    const at = Math.max(x + LABEL_OFFSET_PX, LABEL_EDGE_PX);
    const w = widths[i] ?? 0;
    if (at + w > laneWidth - LABEL_EDGE_PX) return null;
    const next = xs[i + 1];
    if (next !== undefined && at + w + LABEL_GAP_PX > next + LABEL_OFFSET_PX) return null;
    return at;
  });
}
