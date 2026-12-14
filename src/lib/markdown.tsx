// A small, safe Markdown subset for release notes: headings, bullet and numbered lists,
// paragraphs, fenced code, **bold**, *italic*, `code` and [links](https://…). The text becomes
// React elements and strings, never HTML: anything else (raw HTML included) shows as plain
// text. Links go to https only (the only scheme the app may open) and open in the default
// browser. Hostile input stays cheap: the notes are cut at MAX_NOTES_LENGTH, and a paragraph
// longer than MAX_INLINE_LENGTH is shown as plain text.

import type { MouseEvent, ReactNode } from "react";
import { open as openExternal } from "@tauri-apps/plugin-shell";

export type Inline =
  | { t: "text"; v: string }
  | { t: "code"; v: string }
  | { t: "strong"; c: Inline[] }
  | { t: "em"; c: Inline[] }
  | { t: "link"; href: string; c: Inline[] };

export type Block =
  | { t: "h"; level: number; c: Inline[] }
  | { t: "p"; c: Inline[] }
  | { t: "ul"; items: Inline[][] }
  | { t: "ol"; items: Inline[][] }
  | { t: "pre"; v: string };

/** The notes are cut here (characters). */
export const MAX_NOTES_LENGTH = 64 * 1024;
/** A paragraph, heading or list item longer than this is not parsed for marks. */
export const MAX_INLINE_LENGTH = 2000;

/** The address if it is an absolute https URL, else null. */
export function safeHref(raw: string): string | null {
  const text = raw.trim();
  if (!/^https:\/\//i.test(text)) return null;
  try {
    const url = new URL(text);
    if (url.protocol !== "https:" || !url.hostname) return null;
    return text;
  } catch {
    return null;
  }
}

const ESCAPABLE = /[\\`*_[\]()#+\-.!<>]/;
const isWordChar = (ch: string | undefined) => !!ch && /[\p{L}\p{N}]/u.test(ch);

export function parseInline(s: string): Inline[] {
  // Each mark looks ahead for its closer, so a long run of marks would cost the square of
  // its length.
  if (s.length > MAX_INLINE_LENGTH) return s ? [{ t: "text", v: s }] : [];
  const out: Inline[] = [];
  let buf = "";
  const flush = () => {
    if (buf) out.push({ t: "text", v: buf });
    buf = "";
  };
  let i = 0;
  while (i < s.length) {
    const ch = s[i];
    if (ch === "\\" && i + 1 < s.length && ESCAPABLE.test(s[i + 1])) {
      buf += s[i + 1];
      i += 2;
      continue;
    }
    if (ch === "`") {
      const end = s.indexOf("`", i + 1);
      if (end > i + 1) {
        flush();
        out.push({ t: "code", v: s.slice(i + 1, end) });
        i = end + 1;
        continue;
      }
    }
    if ((ch === "*" || ch === "_") && s[i + 1] === ch) {
      const mark = ch + ch;
      const end = s.indexOf(mark, i + 2);
      if (end > i + 2 && s[i + 2] !== " " && (ch === "*" || !isWordChar(s[i - 1]))) {
        flush();
        out.push({ t: "strong", c: parseInline(s.slice(i + 2, end)) });
        i = end + 2;
        continue;
      }
    }
    if ((ch === "*" || ch === "_") && s[i + 1] !== ch && s[i + 1] !== " " && s[i + 1] !== undefined) {
      const end = s.indexOf(ch, i + 1);
      const closes = end > i + 1 && s[end - 1] !== " " && (ch === "*" || !isWordChar(s[end + 1]));
      if (closes && (ch === "*" || !isWordChar(s[i - 1]))) {
        flush();
        out.push({ t: "em", c: parseInline(s.slice(i + 1, end)) });
        i = end + 1;
        continue;
      }
    }
    if (ch === "[") {
      const close = s.indexOf("]", i + 1);
      if (close > i + 1 && s[close + 1] === "(") {
        const paren = s.indexOf(")", close + 2);
        if (paren > close + 1) {
          flush();
          const label = parseInline(s.slice(i + 1, close));
          const href = safeHref(s.slice(close + 2, paren));
          if (href) out.push({ t: "link", href, c: label });
          else out.push(...label);
          i = paren + 1;
          continue;
        }
      }
    }
    buf += ch;
    i++;
  }
  flush();
  // Neighbouring text pieces read as one.
  return out.reduce<Inline[]>((acc, node) => {
    const last = acc[acc.length - 1];
    if (node.t === "text" && last?.t === "text") last.v += node.v;
    else acc.push(node);
    return acc;
  }, []);
}

const HEADING = /^(#{1,6})\s+(.*?)\s*#*\s*$/;
const BULLET = /^\s*[-*+]\s+(.*)$/;
const NUMBERED = /^\s*\d{1,9}[.)]\s+(.*)$/;
const FENCE = /^\s*```/;

export function parseBlocks(text: string): Block[] {
  const lines = text.slice(0, MAX_NOTES_LENGTH).replace(/\r\n?/g, "\n").split("\n");
  const blocks: Block[] = [];
  let para: string[] = [];
  const endPara = () => {
    if (para.length) blocks.push({ t: "p", c: parseInline(para.join(" ")) });
    para = [];
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (FENCE.test(line)) {
      endPara();
      const code: string[] = [];
      i++;
      while (i < lines.length && !FENCE.test(lines[i])) code.push(lines[i++]);
      blocks.push({ t: "pre", v: code.join("\n") });
      continue;
    }
    if (!line.trim()) {
      endPara();
      continue;
    }
    const heading = HEADING.exec(line);
    if (heading) {
      endPara();
      blocks.push({ t: "h", level: heading[1].length, c: parseInline(heading[2]) });
      continue;
    }
    const bullet = BULLET.exec(line);
    const numbered = bullet ? null : NUMBERED.exec(line);
    if (bullet || numbered) {
      endPara();
      const kind = bullet ? "ul" : "ol";
      const item = parseInline((bullet ?? numbered)![1].trim());
      const last = blocks[blocks.length - 1];
      if (last?.t === kind) last.items.push(item);
      else blocks.push({ t: kind, items: [item] });
      continue;
    }
    // A wrapped line of a list item continues it.
    const last = blocks[blocks.length - 1];
    if (!para.length && (last?.t === "ul" || last?.t === "ol") && /^\s+/.test(line)) {
      last.items[last.items.length - 1].push({ t: "text", v: " " }, ...parseInline(line.trim()));
      continue;
    }
    para.push(line.trim());
  }
  endPara();
  return blocks;
}

function openLink(e: MouseEvent<HTMLAnchorElement>, href: string) {
  // The webview opens no new windows: the default browser does.
  e.preventDefault();
  void openExternal(href);
}

function renderInline(nodes: Inline[]): ReactNode[] {
  return nodes.map((n, i) => {
    switch (n.t) {
      case "text":
        return n.v;
      case "code":
        return <code key={i}>{n.v}</code>;
      case "strong":
        return <strong key={i}>{renderInline(n.c)}</strong>;
      case "em":
        return <em key={i}>{renderInline(n.c)}</em>;
      case "link":
        return (
          <a
            key={i}
            href={n.href}
            rel="noreferrer"
            onClick={(e) => openLink(e, n.href)}
            // A middle click would ask the webview for a new window.
            onAuxClick={(e) => e.preventDefault()}
          >
            {renderInline(n.c)}
          </a>
        );
    }
  });
}

type HeadingTag = "h2" | "h3" | "h4" | "h5" | "h6";

/** Release notes as safe formatted text. `baseLevel`: the HTML level of a `#` heading. */
export function Markdown({ text, baseLevel = 3 }: { text: string; baseLevel?: number }) {
  return (
    <div className="ow-markdown">
      {parseBlocks(text).map((b, i) => {
        switch (b.t) {
          case "h": {
            const Tag = `h${Math.min(6, Math.max(2, baseLevel + b.level - 1))}` as HeadingTag;
            return <Tag key={i}>{renderInline(b.c)}</Tag>;
          }
          case "p":
            return <p key={i}>{renderInline(b.c)}</p>;
          case "ul":
          case "ol": {
            const List = b.t;
            return (
              <List key={i}>
                {b.items.map((item, j) => (
                  <li key={j}>{renderInline(item)}</li>
                ))}
              </List>
            );
          }
          case "pre":
            return (
              <pre key={i}>
                <code>{b.v}</code>
              </pre>
            );
        }
      })}
    </div>
  );
}
