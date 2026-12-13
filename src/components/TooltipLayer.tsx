// Tooltips for every element with a `data-tip`: shown after a short hover, or at once on
// keyboard focus, in one fixed layer so no scroll container clips them. The tip repeats the
// control's accessible name (aria-label), so it is hidden from assistive technology.
// `data-tip-side="right"` places it beside the element (the sidebar) instead of below.

import { useEffect, useRef, useState } from "react";

const HOVER_DELAY_MS = 450;
const GAP = 8;

interface Tip {
  text: string;
  x: number;
  y: number;
  side: "below" | "right";
}

function tipTarget(node: EventTarget | null): HTMLElement | null {
  return node instanceof Element ? (node.closest("[data-tip]") as HTMLElement | null) : null;
}

function focusVisible(el: Element): boolean {
  try {
    return el.matches(":focus-visible");
  } catch {
    return false;
  }
}

export default function TooltipLayer() {
  const [tip, setTip] = useState<Tip | null>(null);
  const tipRef = useRef<HTMLDivElement>(null);
  const [placed, setPlaced] = useState<{ left: number; top: number } | null>(null);

  useEffect(() => {
    let timer = 0;
    let shownFor: HTMLElement | null = null;

    const show = (el: HTMLElement) => {
      const text = el.dataset.tip;
      if (!text) return;
      const box = el.getBoundingClientRect();
      const side = el.dataset.tipSide === "right" ? "right" : "below";
      shownFor = el;
      setPlaced(null);
      setTip(
        side === "right"
          ? { text, side, x: box.right + GAP, y: box.top + box.height / 2 }
          : { text, side, x: box.left + box.width / 2, y: box.bottom + GAP },
      );
    };
    const hide = () => {
      window.clearTimeout(timer);
      shownFor = null;
      setTip(null);
    };

    const onOver = (e: PointerEvent) => {
      const el = tipTarget(e.target);
      if (el === shownFor) return;
      hide();
      if (el) timer = window.setTimeout(() => show(el), HOVER_DELAY_MS);
    };
    const onOut = (e: PointerEvent) => {
      const from = tipTarget(e.target);
      if (from && !from.contains(e.relatedTarget as Node | null)) hide();
    };
    const onFocusIn = (e: FocusEvent) => {
      const el = tipTarget(e.target);
      if (el && focusVisible(el)) {
        window.clearTimeout(timer);
        show(el);
      } else hide();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") hide();
    };

    document.addEventListener("pointerover", onOver);
    document.addEventListener("pointerout", onOut);
    document.addEventListener("pointerdown", hide, true);
    document.addEventListener("focusin", onFocusIn);
    document.addEventListener("focusout", hide);
    document.addEventListener("keydown", onKey);
    window.addEventListener("scroll", hide, true);
    window.addEventListener("blur", hide);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("pointerover", onOver);
      document.removeEventListener("pointerout", onOut);
      document.removeEventListener("pointerdown", hide, true);
      document.removeEventListener("focusin", onFocusIn);
      document.removeEventListener("focusout", hide);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("scroll", hide, true);
      window.removeEventListener("blur", hide);
    };
  }, []);

  // Measure, then keep the tip inside the window.
  useEffect(() => {
    const el = tipRef.current;
    if (!tip || !el) return;
    const { width, height } = el.getBoundingClientRect();
    const clamp = (v: number, size: number, limit: number) => Math.max(GAP, Math.min(v, limit - size - GAP));
    const left = tip.side === "right" ? tip.x : tip.x - width / 2;
    const top = tip.side === "right" ? tip.y - height / 2 : tip.y;
    setPlaced({
      left: clamp(left, width, window.innerWidth),
      top: tip.side === "below" && top + height > window.innerHeight - GAP ? tip.y - height - 2 * GAP - 24 : clamp(top, height, window.innerHeight),
    });
  }, [tip]);

  if (!tip) return null;
  return (
    <div
      ref={tipRef}
      className="ow-tooltip"
      aria-hidden="true"
      style={placed ? { left: placed.left, top: placed.top } : { left: -9999, top: -9999 }}
    >
      {tip.text}
    </div>
  );
}
