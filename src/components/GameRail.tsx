// Per-game filter tiles with clip counts, shown in the sidebar while the Library is open:
// "All clips" first, then a tile per game with its artwork (or its monogram). Each tile's accessible name is its
// label and count ("Ember Run 12"); the tooltip spells it out.

import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { listGames, onClipSaved, onLibraryChanged } from "../api";
import { keepListening } from "../lib/listeners";
import { isDesktopGame } from "../lib/desktop";
import { requestGameArt } from "../lib/gameArt";
import type { GameCount } from "../types";
import GameIcon from "./GameIcon";
import { GridIcon } from "./Icons";

interface Props {
  /** The selected game id; null = All clips. */
  selected: string | null;
  onSelect: (gameId: string | null) => void;
  /** Changing it reloads the games (the Library bumps it after a rescan). */
  reloadKey: number;
}

const clipsText = (n: number) => `${n} ${n === 1 ? "clip" : "clips"}`;

export default function GameRail({ selected, onSelect, reloadKey }: Props) {
  const [games, setGames] = useState<GameCount[] | null>(null);
  const loadSeq = useRef(0);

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
    const stopListening = keepListening([onClipSaved(reload), onLibraryChanged(reload)]);
    return () => {
      loadSeq.current++;
      stopListening();
    };
  }, [reload]);

  // A game whose last clip went away leaves the list; fall back to All clips.
  useEffect(() => {
    if (games && selected !== null && !games.some((g) => g.gameId === selected)) onSelect(null);
  }, [games, selected, onSelect]);

  const total = games?.reduce((sum, g) => sum + g.clips, 0) ?? 0;

  return (
    <div className="ow-games" role="group" aria-label="Games">
      <RailButton
        label="All clips"
        count={total}
        tip={`All clips — ${clipsText(total)}`}
        pressed={selected === null}
        onClick={() => onSelect(null)}
      >
        <GridIcon size={20} />
      </RailButton>
      {games && games.length > 0 && <span className="ow-games-divider" aria-hidden="true" />}
      {games?.map((g) => (
        <RailButton
          key={g.gameId}
          label={g.gameName}
          count={g.clips}
          tip={`${g.gameName} — ${clipsText(g.clips)}`}
          pressed={selected === g.gameId}
          onClick={() => onSelect(g.gameId)}
          className="ow-game"
        >
          <GameIcon id={g.gameId} name={g.gameName} />
        </RailButton>
      ))}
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
  children,
}: {
  label: string;
  count: number;
  tip: string;
  pressed: boolean;
  onClick: () => void;
  className?: string;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      className={`ow-tile ${className}`}
      aria-pressed={pressed}
      data-tip={tip}
      data-tip-side="right"
      onClick={onClick}
    >
      {children}
      <span className="ow-sr-only">{label}</span> <span className="ow-count">{count}</span>
    </button>
  );
}
