// The inline rename of a card's name (clip or screenshot). Enter and losing the focus (a click
// elsewhere, Tab, the window going to the background) both keep what was typed; Escape keeps
// the old name. Empty, blank or unchanged text changes nothing. The first of Enter / blur
// commits, once: whatever comes after it (the blur that follows Enter, a second blur) is
// ignored. A rename that cannot be saved closes the field too (the old name stays) and hands
// the reason to `onError`, told whether the card is still shown (to say it on the card, or
// elsewhere once the card has gone). The rename goes on if the card goes away meanwhile.

import { useEffect, useRef, useState, type FocusEvent, type KeyboardEvent } from "react";

interface Options {
  /** The name as the library has it now. */
  current: string;
  /** Saves the new name (already trimmed, non-empty and changed); throws if it could not. */
  save: (name: string) => Promise<void>;
  /** The save failed; `shown` is false once the card is no longer mounted. */
  onError: (error: unknown, shown: boolean) => void;
  /** Escape: the old name stays (e.g. a previous error can go). */
  onCancel?: () => void;
}

export function useInlineRename({ current, save, onError, onCancel }: Options) {
  // The text in the field; null while the name is shown as usual.
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  // The field has been answered (committed or cancelled): later Enter / blur do nothing.
  const settled = useRef(true);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  // A save on its way (read by `start`, which may come from a menu while it runs).
  const savingRef = useRef(false);

  function start() {
    // Not while the last rename is still being saved: its field closes when it lands.
    if (savingRef.current) return;
    settled.current = false;
    setDraft(current);
  }

  async function commit(value: string) {
    if (settled.current) return;
    settled.current = true;
    const name = value.trim();
    if (!name || name === current) {
      setDraft(null);
      return;
    }
    setSaving(true);
    savingRef.current = true;
    try {
      await save(name);
    } catch (e) {
      onError(e, mounted.current);
    } finally {
      savingRef.current = false;
      if (mounted.current) {
        setSaving(false);
        setDraft(null);
      }
    }
  }

  function cancel() {
    if (settled.current) return;
    settled.current = true;
    setDraft(null);
    onCancel?.();
  }

  const inputProps = {
    value: draft ?? "",
    autoFocus: true,
    readOnly: saving,
    onChange: (e: { target: { value: string } }) => {
      if (!settled.current) setDraft(e.target.value);
    },
    onKeyDown: (e: KeyboardEvent<HTMLInputElement>) => {
      if (e.key === "Enter") {
        e.preventDefault();
        void commit(e.currentTarget.value);
      } else if (e.key === "Escape") {
        e.preventDefault();
        cancel();
      }
    },
    onBlur: (e: FocusEvent<HTMLInputElement>) => void commit(e.currentTarget.value),
  };

  return { editing: draft !== null, saving, start, inputProps };
}
