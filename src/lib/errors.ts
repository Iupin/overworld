// Turns a rejected command promise into text for the user. Commands reject with an
// `AppError` ({ kind, message }); failures inside Tauri's invoke layer reject with a string.

const FALLBACK = "Something went wrong";

export function errorMessage(e: unknown): string {
  if (typeof e === "string") return e || FALLBACK;
  if (e instanceof Error) return e.message || FALLBACK;
  if (typeof e === "object" && e !== null && "message" in e) {
    const message = (e as { message: unknown }).message;
    if (typeof message === "string" && message) return message;
  }
  return FALLBACK;
}
