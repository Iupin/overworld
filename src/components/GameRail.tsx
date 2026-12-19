// Per-game filter tiles with counts (clips and screenshots), shown in the sidebar while the
// Library is open: "All clips" first, then a tile per game with its artwork (or its monogram);
// a game with only screenshots is listed too. Each tile's accessible name is its label and
// count ("Ember Run 12"); the tooltip spells it out ("Ember Run — 9 clips · 3 screenshots").
//
// The games are in the user's order (stored by the backend; by name until the user orders
// them). A game tile can be dragged up or down (a press that does not move is still a click;
// Escape cancels; near the sidebar's edges it scrolls), and its context menu (right-click,
// the Menu key or Shift+F10) has Move up, Move down and Delete all…. On a focused game
// tile Alt+Up / Alt+Down move it too. "All clips" stays on top and has no menu.

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import { listGames, onClipSaved, onGameOrderChanged, onLibraryChanged, setGameOrder } from "../api";
import { trackDrag } from "../editor/drag";
import { deleteSummary } from "../lib/deleteResult";
import { keepListening } from "../lib/listeners";
import { isDesktopGame } from "../lib/desktop";
import { errorMessage } from "../lib/errors";
import { requestGameArt } from "../lib/gameArt";
import { autoScrollDelta, inOrder, moveBy, movedText, moveTo, slotAt, startsDrag } from "../lib/gameOrder";
import { countText } from "../lib/items";
import type { GameCount } from "../types";
import ContextMenu, { type MenuItem } from "./ContextMenu";
import DeleteGameClips from "./DeleteGameClips";
import GameIcon from "./GameIcon";
import { ArrowDownIcon, ArrowUpIcon, GridIcon, TrashIcon } from "./Icons";
import { announce } from "./LiveRegion";
import ToastHost, { showToast } from "./ToastHost";

interface Props {
  /** The selected game id; null = All clips. */
  selected: string | null;
  onSelect: (gameId: string | null) => void;
  /** Changing it reloads the games (the Library bumps it after a rescan). */
  reloadKey: number;
}

/** A game's items: its clips and its screenshots. */
const totalOf = (g: GameCount) => g.clips + (g.screenshots ?? 0);
/** "9 clips · 3 screenshots"; a kind with none left out. */
const itemsText = (clips: number, screenshots: number) => countText(clips, screenshots);

/** A drag in progress: the game and the gap it would drop into (see `moveTo`). */
interface Drag {
  gameId: string;
  slot: number;
}

export default function GameRail({ selected, onSelect, reloadKey }: Props) {
  const [games, setGames] = useState<GameCount[] | null>(null);
  const gamesRef = useRef(games);
  gamesRef.current = games;
  const loadSeq = useRef(0);
  const root = useRef<HTMLDivElement>(null);
  const tiles = useRef(new Map<string, HTMLButtonElement>());
  const [menu, setMenu] = useState<{ gameId: string; x: number; y: number } | null>(null);
  const [drag, setDrag] = useState<Drag | null>(null);
  // The click that ends a drag does not select the game.
  const swallowClick = useRef(false);
  // A game moved from the keyboard keeps the focus (its tile is moved in the page).
  const refocus = useRef<string | null>(null);
  const [deleting, setDeleting] = useState<GameCount | null>(null);
  // The game whose clips were just deleted: if its tile goes (no clip left) while it had the
  // focus, the focus goes to All clips, not to the page.
  const deletedFrom = useRef<string | null>(null);
  const allClips = useRef<HTMLButtonElement | null>(null);
  // Orders are stored one after another (two quick moves never land out of order); the
  // number of the latest asked for.
  const writes = useRef<Promise<unknown>>(Promise.resolve());
  const lastWrite = useRef(0);
  // The number of the last order stored (or failed).
  const settled = useRef(0);

  const reload = useCallback(() => {
    const seq = ++loadSeq.current;
    listGames()
      .then((g) => {
        if (seq !== loadSeq.current) return;
        setGames(g);
        // Artwork that was missing may have been fetched meanwhile (a game seen since).
        for (const game of g) if (!isDesktopGame(game.gameId)) requestGameArt(game.gameId, true);
      })
      // The counts are a convenience; on failure the last list stays.
      .catch(() => {});
  }, []);

  useEffect(() => {
    reload();
  }, [reload, reloadKey]);

  useEffect(() => {
    // While own orders are on their way, a list read now could have an older order (an earlier
    // one's game-order-changed); the list is read back once the last one is stored.
    const reloadUnlessStoring = () => {
      if (settled.current === lastWrite.current) reload();
    };
    const stopListening = keepListening([
      onClipSaved(reloadUnlessStoring),
      onLibraryChanged(reloadUnlessStoring),
      onGameOrderChanged(reloadUnlessStoring),
    ]);
    return () => {
      loadSeq.current++;
      stopListening();
    };
  }, [reload]);

  // A game whose last clip went away leaves the list; fall back to All clips.
  useEffect(() => {
    if (games && selected !== null && !games.some((g) => g.gameId === selected)) onSelect(null);
  }, [games, selected, onSelect]);

  useLayoutEffect(() => {
    const id = refocus.current;
    refocus.current = null;
    if (id !== null) tiles.current.get(id)?.focus();
    const emptied = deletedFrom.current;
    if (emptied !== null && games) {
      deletedFrom.current = null;
      const focusLost = document.activeElement === null || document.activeElement === document.body;
      if (!games.some((g) => g.gameId === emptied) && focusLost) allClips.current?.focus();
    }
  }, [games]);

  /** Shows `next` (game ids, top to bottom) at once and stores it, after any order still on
   *  its way; the stored order is read back once the last one is stored (or failed). A failure
   *  says so; the stored order comes back then, not while a later one is still on its way. */
  const reorder = useCallback(
    (next: string[], movedId: string) => {
      const current = gamesRef.current;
      if (!current) return;
      // A list on its way has the old order.
      loadSeq.current++;
      setGames(inOrder(current, next));
      const name = current.find((g) => g.gameId === movedId)?.gameName ?? "Game";
      announce(movedText(name, next, movedId));
      const write = ++lastWrite.current;
      const store = () =>
        setGameOrder(next).then(
          () => write === lastWrite.current && reload(),
          (e) => {
            if (write === lastWrite.current) reload();
            showToast({ title: "Could not change the order", body: errorMessage(e), tone: "error" });
          },
        );
      // Nothing on its way: stored at once; else after the one before.
      writes.current = (write === settled.current + 1 ? store() : writes.current.then(store)).finally(() => {
        settled.current = write;
      });
    },
    [reload],
  );

  const order = games?.map((g) => g.gameId) ?? [];

  function move(gameId: string, delta: -1 | 1, keepFocus: boolean) {
    const next = moveBy(order, gameId, delta);
    if (!next) return;
    if (keepFocus) refocus.current = gameId;
    reorder(next, gameId);
  }

  function openMenu(gameId: string, at?: { x: number; y: number }) {
    if (at) {
      setMenu({ gameId, ...at });
      return;
    }
    const box = tiles.current.get(gameId)?.getBoundingClientRect();
    setMenu({ gameId, x: (box?.right ?? 0) + 4, y: box?.top ?? 0 });
  }

  // Focus goes back to the game's tile; a chosen item may then move it on.
  const closeMenu = useCallback(() => {
    setMenu((m) => {
      if (m) tiles.current.get(m.gameId)?.focus();
      return null;
    });
  }, []);

  function onTileKey(e: KeyboardEvent<HTMLButtonElement>, gameId: string) {
    if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) {
      e.preventDefault();
      openMenu(gameId);
    } else if (e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
      e.preventDefault();
      move(gameId, e.key === "ArrowUp" ? -1 : 1, true);
    }
  }

  // ---- dragging ----

  /** The game tiles' boxes, top to bottom (in the order shown). */
  const tileBoxes = useCallback(
    () =>
      (gamesRef.current ?? []).map((g) => {
        const box = tiles.current.get(g.gameId)?.getBoundingClientRect();
        return { top: box?.top ?? 0, height: box?.height ?? 0, bottom: box?.bottom ?? 0 };
      }),
    [],
  );

  function onTilePointerDown(e: ReactPointerEvent<HTMLButtonElement>, gameId: string) {
    swallowClick.current = false;
    if (e.button !== 0 || !e.isPrimary) return;
    const el = e.currentTarget;
    const start = { x: e.clientX, y: e.clientY };
    let pointerY = e.clientY;
    let dragging = false;
    let slot = -1;
    let frame = 0;
    const scroller = (root.current?.closest(".ow-sidebar-games") as HTMLElement | null) ?? root.current?.parentElement ?? null;

    const place = () => {
      const next = slotAt(pointerY, tileBoxes());
      if (next !== slot) {
        slot = next;
        setDrag({ gameId, slot });
      }
    };
    // Near the sidebar's top or bottom edge it scrolls, frame by frame, while the pointer stays.
    const scroll = () => {
      frame = 0;
      if (!scroller) return;
      const box = scroller.getBoundingClientRect();
      const delta = autoScrollDelta(pointerY, box.top, box.bottom);
      if (delta === 0) return;
      const before = scroller.scrollTop;
      scroller.scrollTop = before + delta;
      if (scroller.scrollTop !== before) place();
      frame = window.requestAnimationFrame(scroll);
    };

    // The click that may follow the release has come by the next task: from then on a click
    // (a key press on a tile) is a click again.
    const unswallowSoon = () => window.setTimeout(() => (swallowClick.current = false), 0);
    trackDrag(el, e.pointerId, {
      move: (ev) => {
        pointerY = ev.clientY;
        if (!dragging) {
          if (!startsDrag(ev.clientX - start.x, ev.clientY - start.y)) return;
          dragging = true;
          // The release ends the drag; it is not a click on the game.
          swallowClick.current = true;
        }
        place();
        if (frame === 0) frame = window.requestAnimationFrame(scroll);
      },
      end: (how) => {
        if (frame !== 0) window.cancelAnimationFrame(frame);
        if (!dragging) return;
        setDrag(null);
        if (how === "cancel") {
          // Escape came before the release; the release's click is still to be swallowed.
          const released = () => {
            window.removeEventListener("pointerup", released, true);
            window.removeEventListener("pointercancel", released, true);
            unswallowSoon();
          };
          window.addEventListener("pointerup", released, true);
          window.addEventListener("pointercancel", released, true);
        } else {
          unswallowSoon();
        }
        if (how !== "up") {
          if (how === "cancel") announce("Move cancelled.");
          return;
        }
        const next = moveTo(gamesRef.current?.map((g) => g.gameId) ?? [], gameId, slot);
        if (next) reorder(next, gameId);
      },
    });
  }

  /** Where the drop line goes, relative to the rail: in the gap of the drag's slot. */
  function dropLineTop(slot: number): number | null {
    const rail = root.current?.getBoundingClientRect();
    const boxes = tileBoxes();
    if (!rail || boxes.length === 0) return null;
    const above = boxes[slot - 1];
    const below = boxes[slot];
    const y = above && below ? (above.bottom + below.top) / 2 : below ? below.top - 3 : above.bottom + 3;
    return y - rail.top;
  }

  const totalClips = games?.reduce((sum, g) => sum + g.clips, 0) ?? 0;
  const totalShots = games?.reduce((sum, g) => sum + (g.screenshots ?? 0), 0) ?? 0;
  const total = totalClips + totalShots;
  const menuGame = menu ? games?.find((g) => g.gameId === menu.gameId) : undefined;
  const menuItems: MenuItem[] = menuGame
    ? [
        ...(order.indexOf(menuGame.gameId) > 0
          ? [{ label: "Move up", onSelect: () => move(menuGame.gameId, -1, true), icon: <ArrowUpIcon size={16} /> }]
          : []),
        ...(order.indexOf(menuGame.gameId) < order.length - 1
          ? [{ label: "Move down", onSelect: () => move(menuGame.gameId, 1, true), icon: <ArrowDownIcon size={16} /> }]
          : []),
        { label: "Delete all…", onSelect: () => setDeleting(menuGame), danger: true, icon: <TrashIcon size={16} /> },
      ]
    : [];
  const lineTop = drag ? dropLineTop(drag.slot) : null;

  return (
    <div className={drag ? "ow-games ow-games-dragging" : "ow-games"} role="group" aria-label="Games" ref={root}>
      <RailButton
        label="All clips"
        count={total}
        tip={`All clips — ${itemsText(totalClips, totalShots)}`}
        pressed={selected === null}
        onClick={() => onSelect(null)}
        buttonRef={(el) => {
          allClips.current = el;
        }}
      >
        <GridIcon size={20} />
      </RailButton>
      {games && games.length > 0 && <span className="ow-games-divider" aria-hidden="true" />}
      {games?.map((g) => (
        <RailButton
          key={g.gameId}
          label={g.gameName}
          count={totalOf(g)}
          // No tooltips while a tile is dragged over the others.
          tip={drag ? undefined : `${g.gameName} — ${itemsText(g.clips, g.screenshots ?? 0)}`}
          pressed={selected === g.gameId}
          onClick={() => {
            if (swallowClick.current) {
              swallowClick.current = false;
              return;
            }
            onSelect(g.gameId);
          }}
          className={drag?.gameId === g.gameId ? "ow-game ow-game-dragged" : "ow-game"}
          gameId={g.gameId}
          buttonRef={(el) => {
            if (el) tiles.current.set(g.gameId, el);
            else tiles.current.delete(g.gameId);
          }}
          onPointerDown={(e) => onTilePointerDown(e, g.gameId)}
          onKeyDown={(e) => onTileKey(e, g.gameId)}
          onContextMenu={(e) => {
            e.preventDefault();
            openMenu(g.gameId, { x: e.clientX, y: e.clientY });
          }}
        >
          <GameIcon id={g.gameId} name={g.gameName} />
        </RailButton>
      ))}
      {lineTop !== null && <span className="ow-games-drop" style={{ top: lineTop }} aria-hidden="true" />}
      {menu && menuGame && (
        <ContextMenu label={menuGame.gameName} items={menuItems} x={menu.x} y={menu.y} onClose={closeMenu} />
      )}
      {deleting && (
        <DeleteGameClips
          game={deleting}
          onClose={() => setDeleting(null)}
          onDone={(outcomes) => {
            deletedFrom.current = deleting.gameId;
            setDeleting(null);
            reload();
            showToast(deleteSummary(outcomes));
          }}
        />
      )}
      <ToastHost />
    </div>
  );
}

function RailButton({
  label,
  count,
  tip,
  pressed,
  onClick,
  className = "",
  gameId,
  buttonRef,
  onPointerDown,
  onKeyDown,
  onContextMenu,
  children,
}: {
  label: string;
  count: number;
  tip: string | undefined;
  pressed: boolean;
  onClick: () => void;
  className?: string;
  gameId?: string;
  buttonRef?: (el: HTMLButtonElement | null) => void;
  onPointerDown?: (e: ReactPointerEvent<HTMLButtonElement>) => void;
  onKeyDown?: (e: KeyboardEvent<HTMLButtonElement>) => void;
  onContextMenu?: (e: ReactMouseEvent<HTMLButtonElement>) => void;
  children: ReactNode;
}) {
  return (
    <button
      ref={buttonRef}
      type="button"
      className={`ow-tile ${className}`}
      aria-pressed={pressed}
      aria-keyshortcuts={gameId ? "Alt+ArrowUp Alt+ArrowDown" : undefined}
      data-game-id={gameId}
      data-tip={tip}
      data-tip-side="right"
      onClick={onClick}
      onPointerDown={onPointerDown}
      onKeyDown={onKeyDown}
      onContextMenu={onContextMenu}
    >
      {children}
      <span className="ow-sr-only">{label}</span> <span className="ow-count">{count}</span>
    </button>
  );
}
