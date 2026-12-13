import { afterEach, describe, expect, it } from "vitest";
import { allowsNativeMenu, suppressDefaultContextMenu } from "./contextmenu";

function rightClick(el: Element): boolean {
  const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
  el.dispatchEvent(event);
  return event.defaultPrevented;
}

describe("default context menu", () => {
  let undo: (() => void) | null = null;
  afterEach(() => {
    undo?.();
    undo = null;
    document.body.innerHTML = "";
  });

  it("is suppressed on ordinary elements and kept in text fields", () => {
    document.body.innerHTML = `
      <div id="plain"><span id="inner">x</span></div>
      <input id="text" type="text" /><input id="search" type="search" />
      <input id="box" type="checkbox" /><textarea id="area"></textarea>
      <button id="button">b</button>`;
    undo = suppressDefaultContextMenu();
    const el = (id: string) => document.getElementById(id) as Element;
    expect(rightClick(el("plain"))).toBe(true);
    expect(rightClick(el("inner"))).toBe(true);
    expect(rightClick(el("button"))).toBe(true);
    expect(rightClick(el("box"))).toBe(true);
    expect(rightClick(el("text"))).toBe(false);
    expect(rightClick(el("search"))).toBe(false);
    expect(rightClick(el("area"))).toBe(false);
  });

  it("is shown again after the undo", () => {
    document.body.innerHTML = `<div id="plain"></div>`;
    suppressDefaultContextMenu()();
    expect(rightClick(document.getElementById("plain") as Element)).toBe(false);
  });

  it("allows the native menu only for text fields", () => {
    expect(allowsNativeMenu(null)).toBe(false);
    expect(allowsNativeMenu(document.createElement("textarea"))).toBe(true);
  });
});
