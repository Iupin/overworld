// A small context menu of our own: opened at a point, kept inside the window, keyboard
// accessible (arrow keys, Home/End, Enter, Escape) and closed by a click outside it.
// Rendered into <body> so no transformed ancestor (a lifted card) can move or clip it.

import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";

export interface MenuItem {
  label: string;
  onSelect: () => void;
  /** Shown in the danger colour (Delete). */
  danger?: boolean;
  icon?: ReactNode;
}

interface Props {
  /** Accessible name of the menu. */
  label: string;
  items: MenuItem[];
  /** Where the menu's top-left corner should be, in window coordinates. */
  x: number;
  y: number;
  /** Called on Escape, Tab, a click outside, or after an item was chosen. */
  onClose: () => void;
}

/** Gap kept between the menu and the window's edges, in pixels. */
const EDGE = 8;

/** `start`, moved back so that `size` fits before `limit` (but never before `EDGE`). */
export const clampToWindow = (start: number, size: number, limit: number) =>
  Math.max(EDGE, Math.min(start, limit - size - EDGE));

export default function ContextMenu({ label, items, x, y, onClose }: Props) {
  const menu = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState({ left: x, top: y });

  useLayoutEffect(() => {
    const box = menu.current?.getBoundingClientRect();
    const width = box?.width ?? 0;
    const height = box?.height ?? 0;
    setPosition({
      left: clampToWindow(x, width, window.innerWidth),
      top: clampToWindow(y, height, window.innerHeight),
    });
  }, [x, y]);

  useEffect(() => {
    menu.current?.querySelector<HTMLButtonElement>('[role="menuitem"]')?.focus();
    const onPointer = (e: MouseEvent) => {
      if (!menu.current?.contains(e.target as Node)) onClose();
    };
    const onBlur = () => onClose();
    document.addEventListener("mousedown", onPointer, true);
    document.addEventListener("contextmenu", onPointer, true);
    window.addEventListener("blur", onBlur);
    window.addEventListener("resize", onBlur);
    return () => {
      document.removeEventListener("mousedown", onPointer, true);
      document.removeEventListener("contextmenu", onPointer, true);
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("resize", onBlur);
    };
  }, [onClose]);

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    const entries = Array.from(menu.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') ?? []);
    const at = entries.indexOf(document.activeElement as HTMLButtonElement);
    const focus = (i: number) => entries[(i + entries.length) % entries.length]?.focus();
    switch (e.key) {
      case "ArrowDown":
        focus(at + 1);
        break;
      case "ArrowUp":
        focus(at < 0 ? -1 : at - 1);
        break;
      case "Home":
        focus(0);
        break;
      case "End":
        focus(-1);
        break;
      case "Escape":
      case "Tab":
        onClose();
        break;
      default:
        return;
    }
    e.preventDefault();
    e.stopPropagation();
  }

  return createPortal(
    <div
      ref={menu}
      className="ow-menu"
      role="menu"
      aria-label={label}
      style={{ left: position.left, top: position.top }}
      onKeyDown={onKeyDown}
      // A right-click inside the open menu neither shows the system menu nor reaches the
      // card's handler (React events cross the portal), which would move the menu.
      onContextMenu={(e) => {
        e.preventDefault();
        e.stopPropagation();
      }}
    >
      {items.map((item) => (
        <button
          key={item.label}
          type="button"
          role="menuitem"
          tabIndex={-1}
          className={item.danger ? "ow-menu-item ow-menu-danger" : "ow-menu-item"}
          onClick={() => {
            onClose();
            item.onSelect();
          }}
        >
          {item.icon}
          {item.label}
        </button>
      ))}
    </div>,
    document.body,
  );
}
