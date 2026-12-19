// Editing a list of tags: Enter or comma adds (with autocomplete from known tags), × removes.
// Used for a clip's tags and for the Library's tag filter.
//
// In "edit" mode (a clip's tags) clicking away (or Tab, or the window going to the background)
// adds the typed text as Enter does, and Escape drops it. Changes run one after another, each
// on the list the one before left, so a × pressed while a tag is being added keeps that tag.
//
// In "filter" mode (the Library's tag filter) the field acts at once: picking a suggestion
// (click or keyboard) adds it straight away, the typed text is reported as it changes
// (`onDraftChange`, a live filter), and Enter adds the known tag the text names (exactly, or
// the only one containing it) and otherwise leaves the text as it is.

import { useId, useRef, useState, type ChangeEvent, type KeyboardEvent } from "react";

interface Props {
  tags: string[];
  /** Known tags offered for autocomplete. */
  suggestions: string[];
  /** Called with the new list; resolves false when the change failed (the input is kept). */
  onChange: (tags: string[]) => boolean | Promise<boolean>;
  /** Accessible name of the input. */
  label: string;
  placeholder?: string;
  /** "filter": picks apply at once and the draft is reported live (see above). */
  mode?: "edit" | "filter";
  /** Filter mode: the text in the field, as it changes ("" when cleared or added). */
  onDraftChange?: (draft: string) => void;
}

/** Input types of ordinary typing, pasting and undo; anything else that replaces the whole
 *  value (a datalist pick is "insertReplacementText", or none) counts as a pick. */
const TYPED = /^(insertText|insertCompositionText|insertFromPaste|insertFromDrop|insertLineBreak|delete|history)/;

/** Tags compare as the library stores them: trimmed, whatever the case (it may keep "Boss" as
 *  "boss"), so a × on the shown tag finds it in a list built from what was typed. */
const same = (a: string, b: string) => a.trim().toLocaleLowerCase() === b.trim().toLocaleLowerCase();
const holds = (list: string[], tag: string) => list.some((t) => same(t, tag));

export default function TagEditor({
  tags,
  suggestions,
  onChange,
  label,
  placeholder,
  mode = "edit",
  onDraftChange,
}: Props) {
  const [draft, setDraftState] = useState("");
  const setDraft = (value: string) => {
    setDraftState(value);
    if (mode === "filter") onDraftChange?.(value);
  };
  const [busy, setBusy] = useState(false);
  const listId = useId();
  const has = (tag: string) => holds(tags, tag);
  // The list as the last change left it (the prop catches up after it), and the changes queued.
  const latest = useRef(tags);
  const pending = useRef(0);
  const queue = useRef<Promise<unknown>>(Promise.resolve());
  if (pending.current === 0) latest.current = tags;
  // An add on its way: Enter, then the blur it may cause, add the text once.
  const adding = useRef(false);

  /** Applies `change` to the list as it is once the changes before it are done. */
  function commit(change: (list: string[]) => string[]): Promise<boolean> {
    const step = async () => {
      try {
        const next = change(latest.current);
        const ok = await onChange(next);
        if (ok) latest.current = next;
        return ok;
      } catch {
        return false;
      } finally {
        pending.current -= 1;
        if (pending.current === 0) setBusy(false);
      }
    };
    // With nothing before it the change starts at once (the filter applies in the same event).
    const first = pending.current === 0;
    pending.current += 1;
    setBusy(true);
    const run = first ? step() : queue.current.then(step);
    queue.current = run;
    return run;
  }

  const offered = suggestions.filter((s) => !has(s));
  const known = (text: string) => {
    const lower = text.toLocaleLowerCase();
    return suggestions.find((s) => s.toLocaleLowerCase() === lower);
  };

  async function add(text = draft) {
    if (adding.current) return;
    const tag = text.trim();
    if (!tag || has(tag)) {
      setDraft("");
      return;
    }
    adding.current = true;
    try {
      if (await commit((list) => (holds(list, tag) ? list : [...list, tag]))) setDraft("");
    } finally {
      adding.current = false;
    }
  }

  /** Filter mode's Enter: the known tag the text names, else nothing (the text stays). */
  function addKnown() {
    const text = draft.trim().toLocaleLowerCase();
    if (!text) return;
    const exact = known(text);
    const containing = offered.filter((s) => s.toLocaleLowerCase().includes(text));
    const tag = exact ?? (containing.length === 1 ? containing[0] : undefined);
    if (tag) void add(tag);
  }

  function onKeyDown(e: KeyboardEvent<HTMLInputElement>) {
    if (e.key === "Enter" || (e.key === "," && mode === "edit")) {
      e.preventDefault();
      if (mode === "filter") addKnown();
      else void add();
    } else if (e.key === "Escape" && mode === "edit" && draft !== "" && !adding.current) {
      // Drops the typed text; the key does nothing else.
      e.preventDefault();
      e.stopPropagation();
      setDraft("");
    }
  }

  function onInput(e: ChangeEvent<HTMLInputElement>) {
    const value = e.target.value;
    const inputType = (e.nativeEvent as InputEvent).inputType ?? "";
    const picked = mode === "filter" && !TYPED.test(inputType) ? known(value) : undefined;
    if (picked && !adding.current) {
      void add(picked);
      return;
    }
    setDraft(value);
  }

  return (
    <div className="ow-tags">
      {tags.map((tag) => (
        <span key={tag} className="ow-tag">
          {tag}
          <button
            type="button"
            className="ow-tag-remove"
            aria-label={`Remove tag ${tag}`}
            onClick={() => void commit((list) => list.filter((t) => !same(t, tag)))}
          >
            ×
          </button>
        </span>
      ))}
      <input
        className="ow-tag-input"
        aria-label={label}
        placeholder={placeholder}
        list={listId}
        value={draft}
        // Read-only rather than disabled while saving, so focus stays for the next tag.
        readOnly={busy}
        aria-busy={busy}
        onChange={onInput}
        onKeyDown={onKeyDown}
        // A clip's tags: clicking away adds what was typed (the filter keeps its text).
        onBlur={mode === "edit" ? () => void add() : undefined}
      />
      <datalist id={listId}>
        {offered.map((s) => (
            <option key={s} value={s} />
          ))}
      </datalist>
    </div>
  );
}
