// Recording a hotkey: a key combination, or a mouse thumb or middle button (with or without
// modifiers).

import {
  useEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
} from "react";
import { resumeHotkey, suspendHotkey } from "../api";
import { errorMessage } from "../lib/errors";
import { hotkeyLabel, mouseButtonName } from "../lib/hotkeys";

const MODIFIER_KEYS = new Set(["Alt", "AltGraph", "Control", "Shift", "Meta", "OS", "Super", "Hyper"]);
const IGNORED_KEYS = new Set(["Dead", "Unidentified", "Process"]);

const NUMPAD_CODE = /^Numpad([0-9]|Add|Subtract|Multiply|Divide|Decimal)$/;

/**
 * The physical key for letters, digits and numpad keys (unaffected by Shift, NumLock or
 * layout), else the key name.
 */
function keyName(e: KeyboardEvent): string {
  const code = e.code ?? "";
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  if (NUMPAD_CODE.test(code)) return code;
  if (e.key === " ") return "Space";
  return e.key.length === 1 ? e.key.toUpperCase() : e.key;
}

const FUNCTION_KEY = /^F([1-9]|1[0-9]|2[0-4])$/;

function modifierNames(e: Pick<KeyboardEvent, "ctrlKey" | "altKey" | "shiftKey" | "metaKey">): string[] {
  const parts: string[] = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  if (e.metaKey) parts.push("Super");
  return parts;
}

/**
 * e.g. "Alt+F10" or "Ctrl+Shift+S"; null while only modifiers are held, and for a key
 * without a modifier unless it is F1–F24 (a bare letter would hijack typing everywhere).
 */
export function formatHotkey(e: KeyboardEvent): string | null {
  if (!e.key || MODIFIER_KEYS.has(e.key) || IGNORED_KEYS.has(e.key)) return null;
  const parts = modifierNames(e);
  const name = keyName(e);
  if (parts.length === 0 && !FUNCTION_KEY.test(name)) return null;
  parts.push(name);
  return parts.join("+");
}

/**
 * e.g. "Mouse4" or "Ctrl+MouseMiddle" for the thumb and middle buttons with the modifiers
 * held; null for the left and right buttons, which can never be the save hotkey.
 */
export function formatMouseHotkey(
  e: Pick<MouseEvent, "button" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey">,
): string | null {
  const name = mouseButtonName(e.button);
  return name ? [...modifierNames(e), name].join("+") : null;
}

export const RECORDING_PROMPT = "Press a key combination or mouse button…";
const RECORDING_ANNOUNCEMENT =
  "Recording: press a key combination, or a mouse thumb or middle button. Escape cancels.";
const NEEDS_MODIFIER_HINT = "Add Ctrl, Alt, Shift or Win: only F1–F24 work on their own.";
const leftRightHint = (name: string) =>
  `The left and right mouse buttons can't be the ${name}. Use a thumb or middle button, or a key.`;
/** Shown in the field when no hotkey is set (only the screenshot hotkey can be empty). */
export const NOT_SET = "Not set";
/** Mouse software can turn a button into a key press; Windows then sees only the key. */
const MOUSE_SOFTWARE_NOTE =
  "If your mouse software maps a thumb button to a key, the field records that key instead.";
const HELD_ELSEWHERE_HINT = "Another program uses that combination, so Overworld cannot see it. Try another.";

// Suspending and resuming the app's hotkey run one after another, so a resume never
// overtakes the suspension before it (each is a separate command on its own thread).
let hotkeyOps: Promise<unknown> = Promise.resolve();
function queueHotkeyOp(op: () => Promise<void>): Promise<void> {
  const result = hotkeyOps.then(op);
  hotkeyOps = result.catch(() => undefined);
  return result;
}

type Phase = "idle" | "recording" | "saving";

interface Props {
  id: string;
  value: string;
  /**
   * Called with the recorded combination. Resolve false if it was not saved (the field then
   * announces that the old hotkey stays); anything else counts as saved.
   */
  onChange: (hotkey: string) => void | Promise<boolean | void>;
  /**
   * Unregister the app's save hotkey while recording, so its keys can be recorded and do
   * not save a clip; registered again when recording ends however it ends. Leave off when
   * no hotkey is registered yet (first-run setup).
   */
  suspendAppHotkey?: boolean;
  /** What the hotkey is called in messages: "save hotkey" (default) or "screenshot hotkey". */
  name?: string;
}

const capitalise = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

/**
 * A read-only field. Click it (or press Enter or Space on it) to record: the next valid
 * combination is reported through `onChange`; Escape, leaving the field or hiding the page
 * cancels and keeps the old value.
 */
export function HotkeyInput({ id, value, onChange, suspendAppHotkey = false, name = "save hotkey" }: Props) {
  const [phase, setPhaseState] = useState<Phase>("idle");
  const [heldModifiers, setHeldModifiers] = useState<string[]>([]);
  const [recorded, setRecorded] = useState<string | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** What the polite live region says: recording started, hints, the result. */
  const [announcement, setAnnouncement] = useState("");
  const valueRef = useRef(value);
  valueRef.current = value;
  const nameRef = useRef(name);
  nameRef.current = name;
  /** "stays Alt+F10", or "stays off" when none is set. */
  const stays = () => `The ${nameRef.current} stays ${valueRef.current ? hotkeyLabel(valueRef.current) : "off"}`;

  const phaseRef = useRef<Phase>("idle");
  const mounted = useRef(true);
  /** The pending or finished suspension of this recording; null when none was asked for. */
  const suspension = useRef<Promise<void> | null>(null);
  const suspendRef = useRef(suspendAppHotkey);
  suspendRef.current = suspendAppHotkey;
  /** Keys whose press this field saw and whose release has not come yet. */
  const pressed = useRef(new Set<string>());

  function setPhase(next: Phase) {
    phaseRef.current = next;
    if (mounted.current) setPhaseState(next);
  }

  function showError(e: unknown) {
    if (mounted.current) setError(errorMessage(e));
  }

  function showHint(text: string) {
    setHint(text);
    setAnnouncement(text);
  }

  function announce(text: string) {
    if (mounted.current) setAnnouncement(text);
  }

  /** Registers the app's hotkey again if this recording suspended it. */
  function restoreAppHotkey(): Promise<void> {
    if (!suspension.current) return Promise.resolve();
    suspension.current = null;
    return queueHotkeyOp(resumeHotkey).catch((e) => {
      if (!mounted.current) return;
      // A mouse hotkey Windows will not let Overworld watch: its message says it all.
      const kind = typeof e === "object" && e !== null && "kind" in e ? (e as { kind: unknown }).kind : null;
      setError(
        kind === "hotkeyUnavailable"
          ? errorMessage(e)
          : `The ${nameRef.current} is off: ${errorMessage(e)}. Pick another combination to turn it on again.`,
      );
    });
  }

  function start() {
    if (phaseRef.current !== "idle") return;
    setHint(null);
    setError(null);
    setHeldModifiers([]);
    setAnnouncement(RECORDING_ANNOUNCEMENT);
    setPhase("recording");
    if (suspendRef.current) suspension.current = queueHotkeyOp(suspendHotkey).catch(showError);
  }

  function cancel() {
    if (phaseRef.current !== "recording") return;
    setHint(null);
    setHeldModifiers([]);
    announce(`Cancelled. ${stays()}`);
    setPhase("idle");
    void restoreAppHotkey();
  }

  async function commit(hotkey: string) {
    setPhase("saving");
    setRecorded(hotkey);
    setHint(null);
    // The new hotkey is registered only once the old one is out of the way.
    await suspension.current;
    let saved = false;
    try {
      saved = (await onChange(hotkey)) !== false;
    } catch (e) {
      showError(e);
    }
    // A saved new hotkey has already ended the suspension; otherwise the old one returns.
    await restoreAppHotkey();
    if (mounted.current) {
      setRecorded(null);
      setHeldModifiers([]);
    }
    announce(
      saved ? `${capitalise(nameRef.current)} set to ${hotkeyLabel(hotkey)}` : `Not saved. ${stays()}`,
    );
    setPhase("idle");
  }

  /** The latest `commit`, for the window listener set up when recording started. */
  const commitRef = useRef(commit);
  commitRef.current = commit;

  function onKeyDown(e: ReactKeyboardEvent<HTMLInputElement>) {
    pressed.current.add(e.code || e.key);
    const plainTab = e.key === "Tab" && !e.ctrlKey && !e.altKey && !e.metaKey;
    if (phaseRef.current === "idle") {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        start();
      }
      return; // Tab and everything else behave as in any read-only field
    }
    if (plainTab) return; // focus moves on; the blur cancels
    e.preventDefault();
    e.stopPropagation();
    if (phaseRef.current !== "recording" || e.nativeEvent.repeat) return;
    const mods = modifierNames(e);
    if (e.key === "Escape" && mods.length === 0) {
      cancel();
      return;
    }
    const hotkey = formatHotkey(e.nativeEvent);
    if (hotkey) {
      void commit(hotkey);
    } else if (MODIFIER_KEYS.has(e.key)) {
      setHeldModifiers(mods);
    } else if (!IGNORED_KEYS.has(e.key)) {
      showHint(NEEDS_MODIFIER_HINT);
    }
  }

  function onKeyUp(e: ReactKeyboardEvent<HTMLInputElement>) {
    const seenPress = pressed.current.delete(e.code || e.key);
    if (phaseRef.current !== "recording") return;
    setHeldModifiers(modifierNames(e));
    // A release without its press: the system gave the press to another program's global
    // hotkey, so this combination can never be recorded (nor registered).
    if (!seenPress && !MODIFIER_KEYS.has(e.key) && !IGNORED_KEYS.has(e.key)) showHint(HELD_ELSEWHERE_HINT);
  }

  /**
   * Mouse buttons on the field. The middle button never starts autoscroll (thumb buttons
   * never navigate anywhere, see lib/mouseNavigation). While recording, the left or right
   * button on the field shows why it cannot be used; a left click elsewhere still cancels
   * (the field loses focus). Thumb and middle buttons are recorded by the window-wide
   * listener below, wherever the pointer is.
   */
  function onMouseDown(e: ReactMouseEvent<HTMLInputElement>) {
    if (formatMouseHotkey(e)) e.preventDefault();
    if (phaseRef.current !== "recording") return;
    e.preventDefault(); // keeps the focus (and the recording) on the field
    e.stopPropagation();
    if (e.button === 0 || e.button === 2) showHint(leftRightHint(nameRef.current));
  }

  // While recording, a thumb or middle button anywhere in the window is recorded with the
  // modifiers held (the pointer need not be over the field).
  useEffect(() => {
    if (phase !== "recording") return;
    const onWindowMouseDown = (e: MouseEvent) => {
      const hotkey = formatMouseHotkey(e);
      if (!hotkey || phaseRef.current !== "recording") return;
      e.preventDefault();
      e.stopPropagation();
      void commitRef.current(hotkey);
    };
    window.addEventListener("mousedown", onWindowMouseDown, { capture: true });
    return () => window.removeEventListener("mousedown", onWindowMouseDown, { capture: true });
  }, [phase]); // the latest commit (and onChange) through commitRef

  function onContextMenu(e: ReactMouseEvent<HTMLInputElement>) {
    if (phaseRef.current === "recording") e.preventDefault();
  }

  // Hiding the page (minimised, or behind a game) ends a recording.
  useEffect(() => {
    if (phase !== "recording") return;
    const onVisibility = () => {
      if (document.visibilityState === "hidden") cancel();
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => document.removeEventListener("visibilitychange", onVisibility);
  }, [phase]); // cancel reads refs only

  // Leaving the section unmounts the field: a recording ends with it.
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (phaseRef.current === "recording") {
        phaseRef.current = "idle";
        void restoreAppHotkey();
      }
    };
  }, []); // restoreAppHotkey reads refs only

  const recording = phase === "recording";
  const shown =
    phase === "saving"
      ? (recorded ?? value)
      : recording
        ? heldModifiers.length > 0
          ? `${heldModifiers.join("+")}+…`
          : ""
        : value;
  const shownLabel = recording ? shown : hotkeyLabel(shown);
  const noteId = `${id}-note`;
  const helpId = `${id}-help`;
  const note = error ?? hint;
  const describedBy = [note ? noteId : null, recording ? helpId : null].filter(Boolean).join(" ");

  return (
    <div className="ow-hotkey-field">
      <input
        id={id}
        className={`ow-input ow-hotkey${recording ? " is-recording" : ""}`}
        type="text"
        readOnly
        value={shownLabel}
        placeholder={recording ? RECORDING_PROMPT : shownLabel ? undefined : NOT_SET}
        aria-describedby={describedBy || undefined}
        onClick={start}
        onKeyDown={onKeyDown}
        onKeyUp={onKeyUp}
        onMouseDown={onMouseDown}
        onContextMenu={onContextMenu}
        onBlur={cancel}
        title={recording ? "Press the new combination or mouse button, or Esc to cancel" : "Click to change"}
        spellCheck={false}
      />
      {error ? (
        <p id={noteId} className="ow-hotkey-note is-error" role="alert">
          {error}
        </p>
      ) : hint ? (
        <p id={noteId} className="ow-hotkey-note">
          {hint}
        </p>
      ) : null}
      {recording && (
        <p id={helpId} className="ow-hotkey-help">
          {MOUSE_SOFTWARE_NOTE}
        </p>
      )}
      <span className="ow-sr-only" aria-live="polite">
        {announcement}
      </span>
    </div>
  );
}
