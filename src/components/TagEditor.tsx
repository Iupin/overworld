// Editing a list of tags: Enter or comma adds (with autocomplete from known tags), × removes.
// Used for a clip's tags and for the Library's tag filter.

import { useId, useState, type KeyboardEvent } from "react";

interface Props {
  tags: string[];
  /** Known tags offered for autocomplete. */
  suggestions: string[];
  /** Called with the new list; resolves false when the change failed (the input is kept). */
  onChange: (tags: string[]) => boolean | Promise<boolean>;
  /** Accessible name of the input. */
  label: string;
  placeholder?: string;
}

export default function TagEditor({ tags, suggestions, onChange, label, placeholder }: Props) {
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const listId = useId();
  const has = (tag: string) => tags.some((t) => t.toLocaleLowerCase() === tag.toLocaleLowerCase());

  async function commit(next: string[]): Promise<boolean> {
    setBusy(true);
    try {
      return await onChange(next);
    } finally {
      setBusy(false);
    }
  }

  async function add() {
    if (busy) return;
    const tag = draft.trim();
    if (!tag || has(tag)) {
      setDraft("");
      return;
    }
    if (await commit([...tags, tag])) setDraft("");
  }

  function onKeyDown(e: KeyboardEvent<HTMLInputElement>) {
    if (e.key === "Enter" || e.key === ",") {
      e.preventDefault();
      void add();
    }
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
            disabled={busy}
            onClick={() => void commit(tags.filter((t) => t !== tag))}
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
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={onKeyDown}
      />
      <datalist id={listId}>
        {suggestions
          .filter((s) => !has(s))
          .map((s) => (
            <option key={s} value={s} />
          ))}
      </datalist>
    </div>
  );
}
