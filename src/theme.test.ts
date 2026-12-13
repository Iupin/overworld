import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `http://asset.localhost/${encodeURIComponent(path)}`,
}));

import { applyTheme } from "./theme";
import type { Theme } from "./types";

const theme: Theme = {
  gameId: "steam:1145360",
  dominant: "#2a1a10",
  accent: "#e05a2b",
  surface: "#120a06",
  text: "#fbeee0",
  heroPath: "C:\\Cache\\hero (1).jpg",
  coverPath: null,
  logoPath: null,
};

const cssVar = (name: string) => document.documentElement.style.getPropertyValue(name);

describe("applyTheme", () => {
  afterEach(() => {
    document.documentElement.removeAttribute("style");
    document.documentElement.removeAttribute("data-hero-layer");
  });

  it("sets --ow-accent to the theme's accent", () => {
    applyTheme(theme);
    expect(cssVar("--ow-accent")).toBe("#e05a2b");
  });

  it("sets the other three colour variables", () => {
    applyTheme(theme);
    expect(cssVar("--ow-dominant")).toBe("#2a1a10");
    expect(cssVar("--ow-surface")).toBe("#120a06");
    expect(cssVar("--ow-text")).toBe("#fbeee0");
  });

  it("points --ow-hero at the converted hero path", () => {
    applyTheme(theme);
    expect(cssVar("--ow-hero")).toBe(
      `url("http://asset.localhost/${encodeURIComponent("C:\\Cache\\hero (1).jpg")}")`,
    );
  });

  it("sets --ow-hero to none when there is no hero", () => {
    applyTheme(theme);
    applyTheme({ ...theme, heroPath: null });
    expect(cssVar("--ow-hero")).toBe("none");
  });

  it("cross-fades a new hero: it goes on the hidden layer, which is then shown", () => {
    const root = document.documentElement;
    applyTheme(theme);
    const first = root.dataset.heroLayer;
    expect(cssVar(`--ow-hero-${first}`)).toBe(cssVar("--ow-hero"));

    applyTheme({ ...theme, heroPath: "C:\\Cache\\other.jpg" });
    const second = root.dataset.heroLayer;
    expect(second).not.toBe(first);
    expect(cssVar(`--ow-hero-${second}`)).toContain("other.jpg");
    // The old image stays on the layer fading out.
    expect(cssVar(`--ow-hero-${first}`)).toContain("hero%20(1).jpg");
  });

  it("does not fade when the hero stays the same", () => {
    applyTheme(theme);
    const layer = document.documentElement.dataset.heroLayer;
    applyTheme({ ...theme, accent: "#123456" });
    expect(document.documentElement.dataset.heroLayer).toBe(layer);
  });
});
