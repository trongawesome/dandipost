// The What's New screen, once after a big update: a list whose open row says
// what the feature does over a line that fills as its clip plays, and the clip
// beside it.

import { useEffect, useReducer, useRef, useState, type ComponentType } from "react";
import { AtIcon, Bookmark02Icon, BubbleChatIcon, Calendar03Icon, ChartLineData01Icon, Clock01Icon, ComputerTerminal01Icon, Copy01Icon, FavouriteIcon, Globe02Icon, Image01Icon, Video01Icon } from "./icons";
import { Button, Modal, isModalOpen } from "./ui";
import { useUpdate } from "../lib/updateApi";
import { newestPage, onOpenWhatsNew, whatsNewDue, whatsNewSeen, type LoadedPage, type WhatsNewIcon } from "../lib/whatsNewPages";
import { newPlaylist, play } from "../lib/whatsNewPlaylist";
import { currentLanguage, t } from "../i18n";

const icons: Record<WhatsNewIcon, ComponentType<{ size?: number; className?: string }>> = {
  calendar: Calendar03Icon,
  clock: Clock01Icon,
  image: Image01Icon,
  video: Video01Icon,
  chat: BubbleChatIcon,
  chart: ChartLineData01Icon,
  at: AtIcon,
  globe: Globe02Icon,
  copy: Copy01Icon,
  terminal: ComputerTerminal01Icon,
  bookmark: Bookmark02Icon,
  heart: FavouriteIcon,
};

/** Opens the page from the menu, and by itself when it is due and someone is looking at the window, never over another dialog then. */
export function WhatsNewHost({ ready }: { ready: boolean }) {
  const [shown, setShown] = useState<LoadedPage | null>(null);
  useEffect(() => {
    const page = newestPage();
    if (!page) return;
    return onOpenWhatsNew(() => {
      setShown(page);
      whatsNewSeen(page.version).catch(() => {});
    });
  }, []);
  useEffect(() => {
    const page = newestPage();
    if (!ready || !page) return;
    let done = false;
    const look = async () => {
      if (done || !document.hasFocus() || isModalOpen()) return;
      done = true;
      if (!(await whatsNewDue(page.version).catch(() => false))) return;
      setShown(page);
      whatsNewSeen(page.version).catch(() => {});
    };
    void look();
    window.addEventListener("focus", look);
    return () => {
      done = true;
      window.removeEventListener("focus", look);
    };
  }, [ready]);
  return shown && <WhatsNew loaded={shown} onClose={() => setShown(null)} />;
}

/** Clips as blobs: a web view can't play a video straight from the app's own files on every system. */
function useClips(urls: string[]): (string | undefined)[] {
  const [blobs, setBlobs] = useState<(string | undefined)[]>([]);
  useEffect(() => {
    let gone = false;
    const made: string[] = [];
    urls.forEach(async (url, i) => {
      try {
        const file = await (await fetch(url)).blob();
        if (gone) return;
        const blob = URL.createObjectURL(file);
        made.push(blob);
        setBlobs((all) => Object.assign([...all], { [i]: blob }));
      } catch {
        // The words are still there to read.
      }
    });
    return () => {
      gone = true;
      made.forEach((b) => URL.revokeObjectURL(b));
    };
  }, [urls]);
  return blobs;
}

function useWindowVisible(): boolean {
  const [visible, setVisible] = useState(!document.hidden);
  useEffect(() => {
    const change = () => setVisible(!document.hidden);
    document.addEventListener("visibilitychange", change);
    return () => document.removeEventListener("visibilitychange", change);
  }, []);
  return visible;
}

function WhatsNew({ loaded, onClose }: { loaded: LoadedPage; onClose: () => void }) {
  const { page, clips } = loaded;
  const words = page.words[currentLanguage()] ?? page.words.en;
  const current = useUpdate()?.current;
  const [list, send] = useReducer(play, null, () => newPlaylist(page.features.length, !matchMedia("(prefers-reduced-motion: reduce)").matches));
  const visible = useWindowVisible();
  const sources = useClips(clips);
  const videos = useRef<(HTMLVideoElement | null)[]>([]);
  const line = useRef<HTMLDivElement>(null);
  const { selection, rewinds, isStarted } = list;
  const source = sources[selection];

  useEffect(() => {
    const v = videos.current[selection];
    if (v) v.currentTime = 0;
  }, [selection, rewinds, source]);

  useEffect(() => {
    const v = videos.current[selection];
    if (!v || !isStarted || !visible) return;
    v.play().catch(() => {});
    let frame = 0;
    const draw = () => {
      if (line.current && v.duration) line.current.style.width = `${(v.currentTime / v.duration) * 100}%`;
      frame = requestAnimationFrame(draw);
    };
    draw();
    return () => {
      cancelAnimationFrame(frame);
      v.pause();
    };
  }, [selection, rewinds, source, isStarted, visible]);

  return (
    <Modal label={words.title} onClose={onClose} staysOnOutsideClick className="h-[540px] w-[860px] max-w-full">
      <div
        className="flex min-h-0 flex-1"
        onKeyDown={(e) => {
          if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
          e.preventDefault();
          send({ type: "move", by: e.key === "ArrowDown" ? 1 : -1 });
        }}
      >
        <div className="flex w-[320px] shrink-0 flex-col overflow-y-auto pt-10">
          <div className="px-7 pb-[18px]">
            <h2 className="text-[27px] leading-[1.08] font-semibold tracking-[-0.02em] text-balance">{words.title}</h2>
            <p className="mt-2 text-muted">{words.summary}</p>
          </div>
          <ul className="px-3.5">
            {page.features.map((f, i) => {
              const Icon = icons[f.icon];
              const open = i === selection;
              const { name, text } = words.features[i];
              return (
                <li key={f.clip}>
                  <button
                    type="button"
                    aria-label={`${name}. ${text}`}
                    aria-current={open || undefined}
                    onClick={() => send({ type: "select", index: i })}
                    className={`flex w-full gap-3 rounded-item px-3.5 py-[11px] text-start transition-colors ${open ? "bg-selected" : "hover:bg-hover"}`}
                  >
                    <Icon size={20} className={`shrink-0 ${open ? "text-ink" : "text-muted"}`} />
                    <span className="min-w-0 flex-1">
                      <span className="block truncate text-[14px] leading-5 font-semibold">{name}</span>
                      <span className={`whats-new-row grid ${open ? "grid-rows-[1fr] opacity-100" : "grid-rows-[0fr] opacity-0"}`}>
                        <span className="overflow-hidden">
                          <span className="block pt-[3px] leading-[1.45] text-ink-soft">{text}</span>
                          <span className="mt-2.5 mb-0.5 block h-[3px] overflow-hidden rounded-full bg-track">
                            {open && <span ref={line} className="block h-full w-0 rounded-full bg-accent" />}
                          </span>
                        </span>
                      </span>
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
          <div className="mt-auto flex items-center justify-between py-[18px] ps-7 pe-[18px]">
            <p className="text-[11px] text-muted">{current && t("whatsNew.version", { version: current })}</p>
            <Button variant="primary" data-autofocus onClick={onClose}>
              {t("common.done")}
            </Button>
          </div>
        </div>
        <div className="relative min-w-0 flex-1 bg-side" aria-hidden>
          {sources.map(
            (src, i) =>
              src && (
                <video
                  key={src}
                  ref={(v) => {
                    videos.current[i] = v;
                  }}
                  src={src}
                  muted
                  playsInline
                  preload="auto"
                  onEnded={() => i === selection && send({ type: "ended" })}
                  className={`absolute inset-0 h-full w-full object-cover transition-opacity duration-300 ${i === selection ? "opacity-100" : "opacity-0"}`}
                />
              ),
          )}
        </div>
      </div>
    </Modal>
  );
}
