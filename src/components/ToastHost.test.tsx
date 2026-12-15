import { afterEach, describe, expect, it } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";
import ToastHost, { showToast } from "./ToastHost";

afterEach(cleanup);

const toasts = () => Array.from(document.querySelectorAll(".ow-toast"));

describe("ToastHost", () => {
  it("shows one toast however many hosts are mounted; a new toast replaces the one shown", () => {
    // The sidebar's rail and the Library both mount a host.
    const { rerender } = render(
      <>
        <ToastHost key="rail" />
        <ToastHost key="library" />
      </>,
    );
    act(() => showToast({ title: "Deleted 3 clips" }));
    expect(toasts()).toHaveLength(1);
    act(() => showToast({ title: "Edit saved as a draft", tone: "info" }));
    expect(toasts()).toHaveLength(1);
    expect(screen.getByText("Edit saved as a draft")).toBeInTheDocument();
    expect(screen.queryByText("Deleted 3 clips")).toBeNull();
    // The host showing it goes (the rail is hidden): the other one shows it.
    rerender(<ToastHost key="library" />);
    expect(toasts()).toHaveLength(1);
    expect(screen.getByText("Edit saved as a draft")).toBeInTheDocument();
  });

  it("drops the toast when no host is left", () => {
    render(<ToastHost />);
    act(() => showToast({ title: "Deleted 1 clip" }));
    cleanup();
    render(<ToastHost />);
    expect(toasts()).toHaveLength(0);
  });
});
