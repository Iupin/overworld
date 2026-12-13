// Per-game filter rail with clip counts, shown in the shell's rail while the Library is open.

import { useCallback, useEffect, useRef, useState } from "react";
import { listGames, onClipSaved, onLibraryChanged } from "../api";
import type { GameCount } from "../types";

interface Props {
  /** The selected game id; null = All clips. */
  selected: string | null;
  onSelect: (gameId: string | null) => void;
  /** Changing it reloads the games (the Library bumps it after a rescan). */
  reloadKey: number;
}

export default function GameRail({ selected, onSelect, reloadKey }: Props) {
  const [games, setGames] = useState<GameCount[] | null>(null);
  const loadSeq = useRef(0);

  const reload = useCallback(() => {
    const seq = ++loadSeq.current;
    listGames()
      .then((g) => seq === loadSeq.current && setGames(g))
      // The counts are a convenience; on failure the last list stays.
      .catch(() => {});
  }, []);

  useEffect(() => {
    reload();
  }, [reload, reloadKey]);

  useEffect(() => {
    const subscriptions = [onClipSaved(reload), onLibraryChanged(reload)];
    return () => {
      loadSeq.current++;
      for (const subscription of subscriptions) {
        subscription.then((unlisten) => unlisten()).catch(() => {});
      }
    };
  }, [reload]);

  // A game whose last clip went away leaves the list; fall back to All clips.
  useEffect(() => {
    if (games && selected !== null && !games.some((g) => g.gameId === selected)) onSelect(null);
  }, [games, selected, onSelect]);

  const total = games?.reduce((sum, g) => sum + g.clips, 0) ?? 0;

  return (
    <div className="ow-games" role="group" aria-label="Games">
      <RailButton label="All clips" count={total} pressed={selected === null} onClick={() => onSelect(null)} />
      {games?.map((g) => (
        <RailButton
          key={g.gameId}
          label={g.gameName}
          count={g.clips}
          pressed={selected === g.gameId}
          onClick={() => onSelect(g.gameId)}
        />
      ))}
    </div>
  );
}

function RailButton({
  label,
  count,
  pressed,
  onClick,
}: {
  label: string;
  count: number;
  pressed: boolean;
  onClick: () => void;
}) {
  return (
    <button type="button" className="ow-game" aria-pressed={pressed} onClick={onClick}>
      <span className="ow-game-name">{label}</span> <span className="ow-game-count">{count}</span>
    </button>
  );
}
