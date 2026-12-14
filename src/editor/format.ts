// Time and value text for the editor.

/** "m:ss.cc" (hundredths), "h:mm:ss.cc" from an hour. */
export function formatTime(seconds: number): string {
  const cs = Number.isFinite(seconds) && seconds > 0 ? Math.round(seconds * 100) : 0;
  const h = Math.floor(cs / 360000);
  const m = Math.floor((cs % 360000) / 6000);
  const s = Math.floor((cs % 6000) / 100);
  const c = cs % 100;
  const tail = `${String(s).padStart(2, "0")}.${String(c).padStart(2, "0")}`;
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${tail}` : `${m}:${tail}`;
}

/** "2×", "0.25×". */
export const formatSpeed = (speed: number) => `${Number(speed.toFixed(2))}×`;

/** "+3.0 dB", "−6.0 dB", "0 dB". */
export function formatDb(db: number): string {
  if (Math.abs(db) < 0.05) return "0 dB";
  return `${db > 0 ? "+" : "−"}${Math.abs(db).toFixed(1)} dB`;
}
