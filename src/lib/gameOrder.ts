// The order of the games in the sidebar: moves by game id (never by a place in some filtered
// list), where a drag would drop, and how fast the sidebar scrolls while dragging near its
// edges. The backend stores the whole order at once (`setGameOrder`).

/** `order` with `id` moved `delta` places (-1 up, 1 down); null if it cannot move. */
export function moveBy(order: readonly string[], id: string, delta: -1 | 1): string[] | null {
  const from = order.indexOf(id);
  const to = from + delta;
  if (from < 0 || to < 0 || to >= order.length) return null;
  const next = [...order];
  next.splice(from, 1);
  next.splice(to, 0, id);
  return next;
}

/**
 * `order` with `id` dropped into gap `slot` (0 = above the first tile, `order.length` = below
 * the last), the gaps counted with the dragged tile still in place. Null when that is no move
 * (the gaps on either side of the tile) or the game is unknown.
 */
export function moveTo(order: readonly string[], id: string, slot: number): string[] | null {
  const from = order.indexOf(id);
  if (from < 0) return null;
  const gap = Math.max(0, Math.min(slot, order.length));
  if (gap === from || gap === from + 1) return null;
  const next = order.filter((g) => g !== id);
  next.splice(gap > from ? gap - 1 : gap, 0, id);
  return next;
}

/** The gap the pointer at `y` is over: the number of tiles whose middle is above it. */
export function slotAt(y: number, tiles: readonly { top: number; height: number }[]): number {
  return tiles.filter((t) => t.top + t.height / 2 < y).length;
}

/** Pixels the pointer must travel before a press on a tile becomes a drag. */
export const DRAG_START_PX = 5;

export const startsDrag = (dx: number, dy: number) => Math.hypot(dx, dy) >= DRAG_START_PX;

/** Within this distance of the sidebar's top or bottom edge a drag scrolls it. */
export const AUTO_SCROLL_EDGE_PX = 32;
/** Pixels scrolled per frame at the edge itself. */
const AUTO_SCROLL_MAX_PX = 12;

/** How far to scroll the sidebar (`top`..`bottom` on screen) this frame for a pointer at `y`. */
export function autoScrollDelta(y: number, top: number, bottom: number): number {
  const speed = (into: number) => Math.round(AUTO_SCROLL_MAX_PX * (1 - Math.max(0, into) / AUTO_SCROLL_EDGE_PX));
  if (y < top + AUTO_SCROLL_EDGE_PX) return -speed(y - top);
  if (y > bottom - AUTO_SCROLL_EDGE_PX) return speed(bottom - y);
  return 0;
}

/** `games` in the order of `ids`; games not named keep their order after them. */
export function inOrder<T extends { gameId: string }>(games: readonly T[], ids: readonly string[]): T[] {
  const named = ids.flatMap((id) => games.filter((g) => g.gameId === id));
  return [...named, ...games.filter((g) => !ids.includes(g.gameId))];
}

/** What a screen reader hears after a move. */
export function movedText(name: string, order: readonly string[], id: string): string {
  return `${name} moved to position ${order.indexOf(id) + 1} of ${order.length}.`;
}
