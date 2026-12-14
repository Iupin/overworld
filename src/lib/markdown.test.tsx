import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { open } from "@tauri-apps/plugin-shell";
import { MAX_NOTES_LENGTH, Markdown, parseBlocks, parseInline, safeHref } from "./markdown";

vi.mock("@tauri-apps/plugin-shell", () => ({ open: vi.fn() }));

describe("parseInline", () => {
  it("reads bold, italic, code and links", () => {
    expect(parseInline("a **b** _c_ `d` [e](https://x.test/e)")).toEqual([
      { t: "text", v: "a " },
      { t: "strong", c: [{ t: "text", v: "b" }] },
      { t: "text", v: " " },
      { t: "em", c: [{ t: "text", v: "c" }] },
      { t: "text", v: " " },
      { t: "code", v: "d" },
      { t: "text", v: " " },
      { t: "link", href: "https://x.test/e", c: [{ t: "text", v: "e" }] },
    ]);
  });

  it("leaves snake_case, lone stars and unclosed marks as text", () => {
    expect(parseInline("snake_case_name 2 * 3 **open")).toEqual([{ t: "text", v: "snake_case_name 2 * 3 **open" }]);
  });

  it("keeps escaped marks as text", () => {
    expect(parseInline("\\*not em\\*")).toEqual([{ t: "text", v: "*not em*" }]);
  });

  it("keeps the code span's content literal", () => {
    expect(parseInline("`**x** <b>`")).toEqual([{ t: "code", v: "**x** <b>" }]);
  });
});

describe("safeHref", () => {
  it("allows only https (the only scheme the app may open)", () => {
    expect(safeHref("https://github.com/Iupin/overworld")).toBe("https://github.com/Iupin/overworld");
    expect(safeHref("http://example.test/")).toBeNull();
    expect(safeHref("javascript:alert(1)")).toBeNull();
    expect(safeHref(" JaVaScRiPt:alert(1)")).toBeNull();
    expect(safeHref("data:text/html,<script>")).toBeNull();
    expect(safeHref("file:///C:/Windows")).toBeNull();
    expect(safeHref("/relative")).toBeNull();
    expect(safeHref("https://")).toBeNull();
  });
});

describe("parseBlocks", () => {
  it("reads headings, lists, paragraphs and fenced code", () => {
    const md = "# Title\n\nSome text\ncontinued.\n\n- one\n* two\n\n1. first\n2) second\n\n```\n<raw>\n```\n";
    expect(parseBlocks(md).map((b) => b.t)).toEqual(["h", "p", "ul", "ol", "pre"]);
    const [h, p, ul, ol, pre] = parseBlocks(md);
    expect(h).toMatchObject({ t: "h", level: 1 });
    expect(p).toMatchObject({ t: "p", c: [{ t: "text", v: "Some text continued." }] });
    expect(ul).toMatchObject({ t: "ul", items: [[{ t: "text", v: "one" }], [{ t: "text", v: "two" }]] });
    expect(ol).toMatchObject({ t: "ol", items: [[{ t: "text", v: "first" }], [{ t: "text", v: "second" }]] });
    expect(pre).toEqual({ t: "pre", v: "<raw>" });
  });

  it("handles Windows line ends", () => {
    expect(parseBlocks("## A\r\n- b\r\n").map((b) => b.t)).toEqual(["h", "ul"]);
  });
});

describe("Markdown", () => {
  beforeEach(() => vi.mocked(open).mockReset().mockResolvedValue(undefined));

  it("renders headings one level below the dialog's own", () => {
    render(<Markdown text={"# Big\n## Smaller\n#### Deep"} baseLevel={3} />);
    expect(screen.getByRole("heading", { level: 3, name: "Big" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 4, name: "Smaller" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 6, name: "Deep" })).toBeInTheDocument();
  });

  it("never injects raw HTML", () => {
    const hostile = [
      "<script>window.pwned = 1</script>",
      '<img src=x onerror="window.pwned=1">',
      "**<iframe src=javascript:alert(1)>**",
      "- <a href=\"javascript:alert(1)\">x</a>",
      "[click](javascript:alert(1))",
      "[data](data:text/html;base64,PHNjcmlwdD4=)",
      "`</code><script>x</script>`",
      "# <svg onload=alert(1)>",
      "<style>body{display:none}</style>",
    ].join("\n\n");
    const { container } = render(<Markdown text={hostile} />);
    for (const tag of ["script", "img", "iframe", "svg", "style"]) {
      expect(container.querySelector(tag)).toBeNull();
    }
    // Every anchor that exists points at http(s).
    for (const a of Array.from(container.querySelectorAll("a"))) {
      expect(a.getAttribute("href")).toMatch(/^https?:\/\//);
    }
    expect(container.querySelectorAll("a")).toHaveLength(0);
    expect(container.querySelector("[onerror], [onload], [onclick]")).toBeNull();
    // The text is shown as text.
    expect(container).toHaveTextContent("<script>window.pwned = 1</script>");
    expect(container).toHaveTextContent("click");
    expect((window as unknown as { pwned?: number }).pwned).toBeUndefined();
  });

  it("opens links in the default browser", () => {
    render(<Markdown text="See [the release](https://github.com/Iupin/overworld/releases)." />);
    const link = screen.getByRole("link", { name: "the release" });
    expect(link).toHaveAttribute("href", "https://github.com/Iupin/overworld/releases");
    const notCancelled = fireEvent.click(link);
    expect(notCancelled).toBe(false);
    expect(open).toHaveBeenCalledWith("https://github.com/Iupin/overworld/releases");
  });

  it("renders bold, italic and code", () => {
    const { container } = render(<Markdown text="**bold** *it* `code`" />);
    expect(container.querySelector("strong")).toHaveTextContent("bold");
    expect(container.querySelector("em")).toHaveTextContent("it");
    expect(container.querySelector("code")).toHaveTextContent("code");
  });
});

describe("hostile notes", () => {
  it("stay quick and plain: a huge paragraph of marks, and notes past the length cap", () => {
    const started = performance.now();
    const blocks = parseBlocks("[".repeat(100_000) + "*".repeat(50_000) + "`".repeat(50_000));
    expect(performance.now() - started).toBeLessThan(1000);
    expect(blocks).toHaveLength(1);
    const para = blocks[0];
    expect(para.t === "p" && para.c.every((n) => n.t === "text")).toBe(true);
    const long = parseBlocks("- item\n".repeat(MAX_NOTES_LENGTH));
    const items = long[0].t === "ul" ? long[0].items.length : 0;
    expect(items).toBeLessThan(MAX_NOTES_LENGTH);
  });

  it("links open only through the browser, also on a middle click", () => {
    render(<Markdown text="[site](https://example.test/)" />);
    const link = screen.getByRole("link", { name: "site" });
    expect(link).not.toHaveAttribute("target");
    const aux = new MouseEvent("auxclick", { bubbles: true, cancelable: true, button: 1 });
    link.dispatchEvent(aux);
    expect(aux.defaultPrevented).toBe(true);
  });
});
