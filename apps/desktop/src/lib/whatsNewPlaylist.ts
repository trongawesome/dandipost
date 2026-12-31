// Which feature the What's New screen shows and whether its clip plays. Each
// plays through and the next one starts, after the last the first again. With
// Reduce Motion a clip plays only when its row is clicked.

export interface Playlist {
  selection: number;
  /** Goes up whenever the selected clip goes back to its start, also when the same row is picked again. */
  rewinds: number;
  /** It plays while the window can be seen. */
  isStarted: boolean;
  count: number;
  /** False with Reduce Motion. */
  advances: boolean;
}

export type PlaylistEvent = { type: "ended" } | { type: "select"; index: number } | { type: "move"; by: 1 | -1 };

export const newPlaylist = (count: number, advances: boolean): Playlist => ({ selection: 0, rewinds: 0, isStarted: advances, count, advances });

export function play(p: Playlist, e: PlaylistEvent): Playlist {
  const show = (selection: number, isStarted: boolean): Playlist => ({ ...p, selection, isStarted, rewinds: p.rewinds + 1 });
  switch (e.type) {
    case "ended":
      return p.isStarted ? show(p.advances ? (p.selection + 1) % p.count : p.selection, p.advances) : p;
    case "select":
      return e.index >= 0 && e.index < p.count ? show(e.index, true) : p;
    case "move": {
      const target = Math.min(Math.max(p.selection + e.by, 0), p.count - 1);
      return target === p.selection ? p : show(target, p.advances);
    }
  }
}
