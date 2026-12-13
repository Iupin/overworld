// A game's stand-in icon: up to two initials on a colour picked from its name. The library
// only knows game names and ids, and fetching artwork per game just for icons would cost
// network lookups, so every game gets a stable monogram instead.

export function initials(name: string): string {
  const words = name
    .replace(/[^\p{L}\p{N}\s]/gu, " ")
    .split(/\s+/)
    .filter(Boolean);
  if (words.length === 0) return "?";
  if (words.length === 1) return words[0].slice(0, 2).toLocaleUpperCase();
  return (words[0][0] + words[1][0]).toLocaleUpperCase();
}

/** A hue (0–359) that stays the same for the same id; similar ids get distant hues. */
export function hueFor(id: string): number {
  let h = 0x811c9dc5; // FNV-1a
  for (let i = 0; i < id.length; i++) h = Math.imul(h ^ id.charCodeAt(i), 0x01000193) >>> 0;
  return Math.round((h % 997) * 137.508) % 360;
}
