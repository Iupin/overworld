import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import ConfirmDialog from "./ConfirmDialog";

afterEach(cleanup);

function renderDialog(over: { busy?: boolean; onEscape?: () => void } = {}) {
  const onEscape = over.onEscape ?? vi.fn();
  const view = render(
    <>
      <button type="button">Outside</button>
      <ConfirmDialog
        title="Delete 2 clips?"
        busy={over.busy}
        onEscape={onEscape}
        actions={
          <>
            <button type="button" data-autofocus>
              Cancel
            </button>
            <button type="button">Delete 2 clips</button>
          </>
        }
      >
        <p>The clips go to the Recycle Bin.</p>
        <a href="#help">Help</a>
      </ConfirmDialog>
    </>,
  );
  return { onEscape, view };
}

describe("ConfirmDialog", () => {
  it("shows the focus ring on the safe choice it focused, until the focus moves on", () => {
    renderDialog();
    const cancel = screen.getByRole("button", { name: "Cancel" });
    // Focus given by a script is not :focus-visible after a click, so the dialog marks it.
    expect(cancel).toHaveFocus();
    expect(cancel).toHaveAttribute("data-focus-ring");
    fireEvent.keyDown(cancel, { key: "Tab" });
    expect(screen.getByRole("button", { name: "Delete 2 clips" })).toHaveFocus();
    expect(cancel).not.toHaveAttribute("data-focus-ring");
    const css = readFileSync(join(process.cwd(), "src/styles/updates.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    expect(/\[data-focus-ring\]:focus\s*\{[^}]*box-shadow:\s*var\(--ow-focus-ring\)/.test(css)).toBe(true);
  });

  it("is a modal alertdialog named and described by its title and body, with the safe choice focused", () => {
    renderDialog();
    const dialog = screen.getByRole("alertdialog", { name: "Delete 2 clips?" });
    expect(dialog).toHaveAttribute("aria-modal", "true");
    expect(dialog).toHaveAccessibleDescription(/Recycle Bin/);
    expect(screen.getByRole("button", { name: "Cancel" })).toHaveFocus();
  });

  it("keeps Tab inside, links included, both ways", () => {
    renderDialog();
    const dialog = screen.getByRole("alertdialog");
    fireEvent.keyDown(dialog, { key: "Tab" });
    expect(screen.getByRole("button", { name: "Delete 2 clips" })).toHaveFocus();
    fireEvent.keyDown(dialog, { key: "Tab" });
    expect(screen.getByRole("link", { name: "Help" })).toHaveFocus();
    fireEvent.keyDown(dialog, { key: "Tab" });
    expect(screen.getByRole("button", { name: "Cancel" })).toHaveFocus();
    fireEvent.keyDown(dialog, { key: "Tab", shiftKey: true });
    expect(screen.getByRole("link", { name: "Help" })).toHaveFocus();
  });

  it("closes on Escape, but not while busy, and the key goes no further", () => {
    const outer = vi.fn();
    document.addEventListener("keydown", outer);
    try {
      const { onEscape } = renderDialog();
      fireEvent.keyDown(screen.getByRole("alertdialog"), { key: "Escape" });
      expect(onEscape).toHaveBeenCalledTimes(1);
      cleanup();
      const busy = renderDialog({ busy: true });
      fireEvent.keyDown(screen.getByRole("alertdialog"), { key: "Escape" });
      expect(busy.onEscape).not.toHaveBeenCalled();
      expect(outer).not.toHaveBeenCalled();
    } finally {
      document.removeEventListener("keydown", outer);
    }
  });

  it("keeps the focus inside while busy (its buttons disabled) and gives it to the safe choice after", () => {
    const view = (busy: boolean) => (
      <>
        <button type="button">Outside</button>
        <ConfirmDialog
          title="Delete 2 clips?"
          busy={busy}
          onEscape={onEscape}
          actions={
            <>
              <button type="button" data-autofocus disabled={busy}>
                Cancel
              </button>
              <button type="button" disabled={busy}>
                Delete 2 clips
              </button>
            </>
          }
        >
          <p>The clips go to the Recycle Bin.</p>
        </ConfirmDialog>
      </>
    );
    const onEscape = vi.fn();
    const { rerender } = render(view(false));
    screen.getByRole("button", { name: "Delete 2 clips" }).focus();
    rerender(view(true));
    const dialog = screen.getByRole("alertdialog");
    expect(dialog).toHaveFocus();
    // Tab stays inside even with nothing to tab to.
    fireEvent.keyDown(document.activeElement!, { key: "Tab" });
    expect(dialog).toHaveFocus();
    rerender(view(false));
    expect(screen.getByRole("button", { name: "Cancel" })).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(onEscape).toHaveBeenCalledTimes(1);
  });

  it("gives the focus back when it closes", () => {
    const { rerender } = render(<button type="button">Opener</button>);
    screen.getByRole("button", { name: "Opener" }).focus();
    rerender(
      <>
        <button type="button">Opener</button>
        <ConfirmDialog title="Sure?" onEscape={() => {}} actions={<button type="button" data-autofocus>OK</button>}>
          <p>Body</p>
        </ConfirmDialog>
      </>,
    );
    expect(screen.getByRole("button", { name: "OK" })).toHaveFocus();
    rerender(<button type="button">Opener</button>);
    expect(screen.getByRole("button", { name: "Opener" })).toHaveFocus();
  });
});
