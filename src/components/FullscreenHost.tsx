// Full screen that lasts across previous / next. The Library keys the Player and the screenshot
// viewer on their item, so going to another item mounts a new one; an element inside it that
// went full screen would leave the document and end full screen. This host wraps whichever of
// them is open and stays mounted while previous / next change the item (clip or screenshot):
// it is the element that goes full screen, and the CSS shows only the item's screen in it
// (player.css). Closing the Player or the viewer unmounts the host, which leaves full screen.
//
// `useFullscreen` is the Player's and the viewer's handle on it: whether full screen is on, and
// a toggle. Outside a host (a Player shown on its own) it falls back to the element given.

import { createContext, useContext, useEffect, useRef, useState, type ReactNode, type RefObject } from "react";

const HostContext = createContext<RefObject<HTMLDivElement> | null>(null);

export function FullscreenHost({ children }: { children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const host = ref.current;
    return () => {
      // The element is going: say so to the webview at once (it would end full screen anyway).
      if (host && document.fullscreenElement === host) void document.exitFullscreen?.().catch(() => {});
    };
  }, []);
  return (
    <div ref={ref} className="ow-fullscreen-host" data-testid="fullscreen-host">
      <HostContext.Provider value={ref}>{children}</HostContext.Provider>
    </div>
  );
}

/** Full screen for the Player or the viewer: on the Library's host when there is one, else on
 *  `own`. A new item reached while full screen starts with it on. */
export function useFullscreen(own: RefObject<HTMLElement>) {
  const host = useContext(HostContext);
  const target = () => host?.current ?? own.current;
  const isOn = () => {
    const element = target();
    return element !== null && document.fullscreenElement === element;
  };
  const [fullscreen, setFullscreen] = useState(isOn);
  useEffect(() => {
    const sync = () => setFullscreen(isOn());
    sync();
    document.addEventListener("fullscreenchange", sync);
    return () => document.removeEventListener("fullscreenchange", sync);
    // The host and the element stay for the component's life.
  }, []);

  function toggle() {
    if (document.fullscreenElement) void document.exitFullscreen?.().catch(() => {});
    else void target()?.requestFullscreen?.().catch(() => {});
  }

  return { fullscreen, toggle };
}
