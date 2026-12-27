// The Mac app's glass. The window is see-through, with the system's sidebar
// material behind the page (src-tauri/tauri.macos.conf.json). This tells the
// window what to put between the two: a wash of the window colour, and a pane
// of Liquid Glass behind each `data-glass-button` (src-tauri/src/glass.rs).
// macOS before 26 has no Liquid Glass and answers no: there the page paints
// the wash and the buttons look as they do elsewhere (index.css).

import { invoke, isTauri } from "@tauri-apps/api/core";
import { hasPane, openingsPath, paneOf, parseColor, type Button, type Layout, type Pane } from "./glassLayout";
import { onTextSizeChange, textSizePref } from "./textSize";

/** Starts it in the Mac app, for as long as the page is there. Elsewhere it does nothing. */
export function startGlass() {
  if (!isTauri() || !/Mac/.test(navigator.userAgent)) return;
  const root = document.documentElement;
  // public/theme-init.js has set it before the first paint.
  root.setAttribute("data-glass", "");

  // A colour is read through an element, so that any way of writing it will do.
  const probe = document.createElement("span");
  probe.hidden = true;
  document.body.append(probe);
  const colorOf = (css: string) => {
    probe.style.color = css;
    return parseColor(getComputedStyle(probe).color);
  };

  function layout(): Layout {
    const page = { width: innerWidth, height: innerHeight, inFront: document.hasFocus() };
    const zoom = textSizePref();
    const panes: Pane[] = [];
    const sheet = document.querySelector<HTMLElement>("[data-glass-sheet]");
    const onSheet: Button[] = [];
    for (const el of document.querySelectorAll<HTMLElement>("[data-glass-button]")) {
      const button: Button = {
        box: el.getBoundingClientRect(),
        radius: parseFloat(getComputedStyle(el).borderTopLeftRadius) || 0,
        accent: el.dataset.glassButton === "accent",
        filled: el.hasAttribute("aria-current") || el.getAttribute("aria-expanded") === "true",
      };
      const has = hasPane(button, page);
      // What takes the button's own fill away, in index.css.
      if (has !== el.hasAttribute("data-glass-pane")) el.toggleAttribute("data-glass-pane", has);
      if (!has) continue;
      panes.push(paneOf(button, zoom, button.accent ? colorOf("var(--color-accent)") : null));
      if (sheet?.contains(el)) onSheet.push(button);
    }
    // The solid sheet opens where a button on it stands on glass (index.css).
    const openings = sheet && onSheet.length ? openingsPath(sheet.getBoundingClientRect(), onSheet) : "";
    if (sheet && sheet.style.getPropertyValue("--glass-openings") !== openings) {
      if (openings) sheet.style.setProperty("--glass-openings", openings);
      else sheet.style.removeProperty("--glass-openings");
    }
    return { ground: colorOf("var(--glass-wash)"), panes };
  }

  let sent = "";
  let waiting = false;
  function send() {
    waiting = false;
    const next = layout();
    const key = JSON.stringify(next);
    if (key === sent) return;
    sent = key;
    invoke<boolean>("glass_lay_out", { layout: next }).then(
      (has) => {
        if (has !== root.hasAttribute("data-glass-panes")) root.toggleAttribute("data-glass-panes", has);
      },
      () => {},
    );
  }
  function soon() {
    if (waiting) return;
    waiting = true;
    requestAnimationFrame(send);
  }

  // Not for what this does itself: reading a colour writes on the probe, and
  // then every frame would ask for the next.
  new MutationObserver((records) => {
    if (records.some((r) => r.target !== probe)) soon();
  }).observe(root, { subtree: true, childList: true, attributes: true });
  addEventListener("resize", soon);
  addEventListener("focus", soon);
  addEventListener("blur", soon);
  onTextSizeChange(soon);
  soon();
}
