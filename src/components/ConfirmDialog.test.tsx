import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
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
