import { describe, expect, it } from "vitest";
import { fireEvent, render } from "@testing-library/react";
import { createProject } from "./model/project";
import { createEditorStore, type EditorStore } from "./model/store";
import { EditorProvider } from "./model/useEditor";
import type { EditorMedia } from "./types";
import { useEditorShortcuts, useSuspendEditorShortcuts } from "./useEditorShortcuts";

const media: EditorMedia = {
  clipId: 1,
  durationS: 30,
  width: 1280,
  height: 720,
  fps: 30,
  videoPath: "v.mp4",
  tracks: [],
  filmstrip: null,
  project: null,
};

function Host({ store, dialog = false }: { store: EditorStore; dialog?: boolean }) {
  useEditorShortcuts(store);
  return (
    <EditorProvider store={store}>
      <div className="ow-editor">
        <button type="button">In the editor</button>
        {dialog && <Dialog />}
      </div>
    </EditorProvider>
  );
}

function Dialog() {
  useSuspendEditorShortcuts(true);
  return <div role="dialog">Export</div>;
}

const setup = (dialog = false) => {
  const store = createEditorStore(media, createProject(media));
  const view = render(
    <>
      <button type="button">Sidebar</button>
      <Host store={store} dialog={dialog} />
    </>,
  );
  return { store, view };
};

describe("editor shortcuts", () => {
  it("ignores key repeat for toggles and one-shot edits, but not for stepping", () => {
    const { store } = setup();
    fireEvent.keyDown(document, { key: " " });
    fireEvent.keyDown(document, { key: " ", repeat: true });
    fireEvent.keyDown(document, { key: " ", repeat: true });
    expect(store.getState().playing).toBe(true);
    fireEvent.keyDown(document, { key: "ArrowRight", shiftKey: true });
    fireEvent.keyDown(document, { key: "ArrowRight", shiftKey: true, repeat: true });
    expect(store.getState().playhead).toBe(2);
    fireEvent.keyDown(document, { key: "s" });
    fireEvent.keyDown(document, { key: "s", repeat: true });
    expect(store.getState().history.present.segments).toHaveLength(2);
  });

  it("is suspended while a dialog asks for it, and back when it closes", () => {
    const { store, view } = setup(true);
    expect(store.getState().shortcutsSuspended).toBe(1);
    fireEvent.keyDown(document, { key: "End" });
    expect(store.getState().playhead).toBe(0);
    view.rerender(
      <>
        <button type="button">Sidebar</button>
        <Host store={store} dialog={false} />
      </>,
    );
    expect(store.getState().shortcutsSuspended).toBe(0);
    fireEvent.keyDown(document, { key: "End" });
    expect(store.getState().playhead).toBe(30);
  });

  it("does not take keys from controls outside the editor", () => {
    const { store, view } = setup();
    fireEvent.keyDown(view.getByRole("button", { name: "Sidebar" }), { key: " " });
    expect(store.getState().playing).toBe(false);
    fireEvent.keyDown(view.getByRole("button", { name: "In the editor" }), { key: " " });
    expect(store.getState().playing).toBe(true);
  });
});
