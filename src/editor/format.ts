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

const MAX_NAME_CHARS = 120;
const RESERVED_NAMES = new Set([
  "CON", "PRN", "AUX", "NUL",
  ...Array.from({ length: 9 }, (_, i) => `COM${i + 1}`),
  ...Array.from({ length: 9 }, (_, i) => `LPT${i + 1}`),
]);
const trimSpacesAndDots = (s: string) => s.replace(/^[ .]+|[ .]+$/g, "");

/**
 * The file name the backend makes of a clip name (its `sanitize_file_name`, which export and
 * rename use): forbidden characters (< > : " / \ | ? *) and control characters become spaces,
 * spaces collapse, spaces and dots are trimmed, a reserved device name gets "_", the result is
 * cut to 120 characters and an empty one becomes "Clip".
 */
export function cleanFileName(raw: string): string {
  // eslint-disable-next-line no-control-regex
  const replaced = raw.replace(/[<>:"/\\|?*\u0000-\u001f\u007f-\u009f]/g, " ");
  let name = trimSpacesAndDots(replaced.split(/\s+/).filter(Boolean).join(" "));
  const dot = name.indexOf(".");
  const base = (dot < 0 ? name : name.slice(0, dot)).trimEnd();
  if (RESERVED_NAMES.has(base.toUpperCase())) name = `${base}_${name.slice(base.length)}`;
  const chars = [...name];
  if (chars.length > MAX_NAME_CHARS) name = trimSpacesAndDots(chars.slice(0, MAX_NAME_CHARS).join(""));
  return name || "Clip";
}
