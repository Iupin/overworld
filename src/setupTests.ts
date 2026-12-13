import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach } from "vitest";
import { resetWindowShown } from "./lib/visibility";

// Testing Library only unmounts between tests by itself when vitest globals are on; they are not.
// The window-shown state is module state: a test that fails while "hidden" must not leave the
// following tests paused.
afterEach(() => {
  cleanup();
  resetWindowShown();
  document.documentElement.removeAttribute("data-hidden");
});
