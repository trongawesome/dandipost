// A picture or video as a page shows it. In a synced workspace its file may
// still be on another computer: it is fetched when it is first looked at.

import { useEffect, useState } from "react";
import { mediaUrl } from "./api";
import { syncFetchMedia } from "./syncApi";

/** One request per file, however many thumbnails ask for it. */
const asked = new Map<string, Promise<void>>();

function fetchFile(id: string): Promise<void> {
  const running = asked.get(id);
  if (running) return running;
  const p = syncFetchMedia(id).finally(() => asked.delete(id));
  asked.set(id, p);
  return p;
}

export type FileState = "here" | "fetching" | "missing";

/** The file's address and whether it can be shown. `attempt` changes when it
 * has to be loaded again: use it as the element's key. */
export function useMediaFile(media: { id?: string; path: string } | null | undefined): { src: string | null; state: FileState; attempt: number; onError: () => void } {
  const [state, setState] = useState<FileState>("here");
  const [attempt, setAttempt] = useState(0);
  const path = media?.path;
  useEffect(() => {
    setState("here");
    setAttempt(0);
  }, [path]);
  const onError = () => {
    if (!media?.id || attempt > 0) {
      setState("missing");
      return;
    }
    setState("fetching");
    fetchFile(media.id).then(
      () => {
        setAttempt(1);
        setState("here");
      },
      () => setState("missing"),
    );
  };
  return { src: media ? mediaUrl(media as Parameters<typeof mediaUrl>[0]) : null, state, attempt, onError };
}
