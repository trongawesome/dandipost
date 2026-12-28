// What the Mac app's window is told to put behind the page (src/lib/glass.ts
// measures, src-tauri/src/glass.rs places). Nothing here touches the page, so
// tests/glass.test.mjs can run it.

export type Rgba = [number, number, number, number];
/** One pane of glass, in the window's points from its upper left corner. */
export type Pane = { x: number; y: number; width: number; height: number; radius: number; tint: Rgba | null };
/** `ground` is the wash over the window's material, under the panes. */
export type Layout = { ground: Rgba | null; panes: Pane[] };

/** A computed colour as red, green, blue and alpha, each from 0 to 1. Null for what is not one. */
export function parseColor(computed: string): Rgba | null {
  const text = computed.trim();
  const rgb = /^rgba?\((.*)\)$/.exec(text);
  const srgb = /^color\(\s*srgb\s+(.*)\)$/.exec(text);
  const body = rgb?.[1] ?? srgb?.[1];
  if (body === undefined) return null;
  const n = body.split(/[\s,/]+/).filter(Boolean).map(Number);
  if (n.length < 3 || n.length > 4 || n.some(Number.isNaN)) return null;
  // `rgb(228, 228, 237)` counts to 255, and `color(srgb 0.9 0.9 0.9 / 0.5)` to 1.
  const scale = rgb ? 255 : 1;
  return [n[0] / scale, n[1] / scale, n[2] / scale, n[3] ?? 1];
}

export type Button = {
  box: { x: number; y: number; width: number; height: number };
  /** Its computed corner radius, in the page's pixels. */
  radius: number;
  /** The prominent one, on glass in the accent. */
  accent: boolean;
  /** Its page is shown, or its popover is open: it has a fill of its own. */
  filled: boolean;
};
export type Page = { width: number; height: number; inFront: boolean };

/** Whether a button gets a pane now. macOS takes the colour out of tinted glass in a window that is not in front, so there the accent button keeps its own fill. */
export function hasPane({ box, accent, filled }: Button, page: Page): boolean {
  const onScreen = box.width > 0 && box.height > 0 && box.x + box.width > 0 && box.x < page.width && box.y + box.height > 0 && box.y < page.height;
  return onScreen && !filled && (page.inFront || !accent);
}

/**
 * The sheet's outline with an opening at each button that stands on glass,
 * as a CSS `path()` in the sheet's own pixels. The panes are below the page,
 * so the solid sheet would cover one.
 */
export function openingsPath(sheet: Button["box"], buttons: Pick<Button, "box" | "radius">[]): string {
  const n = (v: number) => Math.round(v * 100) / 100;
  const holes = buttons.map(({ box, radius }) => {
    const r = Math.min(radius, box.width / 2, box.height / 2);
    const arc = (dx: number, dy: number) => `a${n(r)} ${n(r)} 0 0 1 ${n(dx)} ${n(dy)}`;
    const w = n(box.width - 2 * r);
    const h = n(box.height - 2 * r);
    return `M${n(box.x - sheet.x + r)} ${n(box.y - sheet.y)}h${w}${arc(r, r)}v${h}${arc(-r, r)}h${-w}${arc(-r, -r)}v${-h}${arc(r, -r)}Z`;
  });
  return `path(evenodd, "M0 0H${n(sheet.width)}V${n(sheet.height)}H0Z${holes.join("")}")`;
}

/** The pane behind a button. `zoom` is the text size: the page's pixels are that many of the window's points. */
export function paneOf({ box, radius, accent }: Button, zoom: number, tint: Rgba | null): Pane {
  return {
    x: box.x * zoom,
    y: box.y * zoom,
    width: box.width * zoom,
    height: box.height * zoom,
    // A pill's 999px is a capsule.
    radius: Math.min(radius, box.width / 2, box.height / 2) * zoom,
    tint: accent ? tint : null,
  };
}
