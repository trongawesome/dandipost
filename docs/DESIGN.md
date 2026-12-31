# Dandipost's design system

The desktop app's frame follows Pond (study: `docs/POND-STUDY.md`); colour,
rounding and depth follow Dia (values read from its asset catalogues). The tokens
live in one place, `apps/desktop/src/index.css`; components use the token
names (`bg-surface`, `text-ink`, `shadow-control` ...) and never fixed colours,
so light and dark both follow from that file.

## Window

- **Title bar**, 48px (macOS only: the native one is hidden by
  `tauri.macos.conf.json`, the traffic lights sit at 18,22). It shows a New post
  button and the page name, and drags the window (`data-tauri-drag-region`).
- **Rail**, 60px: workspace or Dandipost mark at the top, then Calendar, Media,
  Analytics and Channels, with Settings at the bottom. The current page is a
  white raised tile. A dot in the accent means something needs you.
- **Window colour**: the window (title bar and rail) can take one of Dia's
  eight theme presets, at an intensity from 0 to 10 set with a dial
  (`src/lib/tint.ts`, `components/WindowColour.tsx`). It sets `window`,
  `window-bg`, the accent family, and the sheet: the window shows through it as through Dia's content layer (white at 80%, dark at 60%), mixed to a solid colour so fields and cards on it match. Pick it in
  Settings → Window colour.
- **Settings**: a glass panel over the current page (`screens/SettingsPanel.tsx`),
  not a page. One list: each setting is a row under a group label, with an
  icon, its name, at most one short line, and its control on the right; one
  that needs a form opens under its own row. Longer explanations go in the
  form. The search reads names, short lines, values and those explanations, so
  words worth finding belong there. ⌘, opens it; `#/settings/<setting>` opens
  it at one setting (`SETTING_IDS` in `lib/store.tsx`).
- **Glass** (macOS only): the window is see-through over the system's `menu`
  material (`sidebar` is flat grey in light mode; `popover` lets more through), under a wash of the window colour at 35% (`--glass-wash`), so the
  title bar, the rail and the gap round the sheet are frosted. From macOS 26,
  both New post buttons (tinted with the accent) and Settings
  stand on real Liquid Glass: mark a button with `data-glass-button` and
  `src/lib/glass.ts` tells the window (`src-tauri/src/glass.rs`) where to put a
  pane. On the sheet, which is solid, it also opens the white behind the
  button. Panes follow a frame late, so only for buttons that stand still, never
  in anything that scrolls. Before macOS 26 the frost is the same and those three
  buttons are drawn by the page (run a debug build with
  `DANDIPOST_NO_LIQUID_GLASS=1` to see it). The wash is flat: the window colour's gradient
  shows only on Windows and Linux, whose windows stay solid.
- **Buttons** are pills that look like glass, drawn in CSS on every system: `glass-accent`
  for the one main action, `glass-clear` for the rest, `glass-danger`, and
  `glass-ink`. Use `Button`, or the utility on a link that acts as one. Quiet
  icon buttons and menu rows stay flat.
- **Sheet**: the page on white, radius 12, hairline edge, inset 5px (`frame`) from the
  window. Panes inside it are split by 1px `line` borders; every pane header
  is 48px (title 14px medium, actions on the right as 28px icon buttons).
- The calendar's sheet starts with the **channel pane** (232px).

## Page grid

One grid for every page, so titles, lists and forms share one left edge.

- **Inset** (`page`, 24px): left and right of every pane header (`px-page`),
  and on every side of a page's content. Side panes (Settings' sections) put
  their item text on the same 24px line.
- **12 columns** (`grid-12`), 24px gutter (`gap-gutter`), at most 1104px wide
  (`page` utility: the inset plus `max-w`), from the start edge, never
  centred. Children take `col-span-*` and drop to all 12 when the pane is
  narrow (`@container` on the scroller, spans at `@3xl`/`@4xl`).
- **Spans**: a list or a single column takes 12; forms and reading text take
  8 (Settings); a setup screen puts its steps on 7 and its form on 5.
- **Vertical rhythm**: 32px between a page's sections (`gap-section`).
- Exceptions: the calendar and media grid use the full width (media keeps the
  24px inset), and the assistant's conversation stays a centred 720px column.

## Tokens

| | Light | Dark |
|---|---|---|
| window (`window`, tinted by the window colour) | #f2f2f2 | #0c0c0c |
| grey fills on the sheet (`side`) | #f2f2f2 | #0c0c0c |
| sheet (`surface`) | #ffffff | #141414 |
| menus, dialogs (`elevated`) | #fafbff | #1c1c1e |
| text: `ink` / `ink-soft` / `muted` / `faint` | #171717 / #393939 / #6f6f6f / #757575 | #eee / #c2c2c2 / #979797 / #808080 |
| `hover` / `selected` | ink 5% / 8% | white 5% / 8% |
| `accent` (no window colour; otherwise the preset, darkened to AA) | #3138f9 | #3138f9 |
| `danger` | #e62431 | #e62431 |

- Type: Allo, then Inter, then the system font. Body 13/20, small 12/18,
  pane titles 14, page titles 14 medium.
- Radius, as named tokens (`rounded-*`): `inner` 8 small parts, `btn` 10 rows
  and controls, `item` 12 rail items and tiles, `card` 14 panels, `sheet` 12,
  `popover` 18 menus and popovers, `dialog` 22; full for buttons and segmented
  controls. Platform previews keep each platform's own shapes.
- Shadows: `shadow-sheet` and `shadow-raised` (hairline plus contact shadow) for
  things on the page; `shadow-control` for white buttons; `shadow-menu` and
  `shadow-dialog` only for layers above the page. Drops are tinted with Dia's
  popover ink (#151c32), not black.
- Motion: 150-200ms with `--ease-snap`; nothing moves when reduced motion is on.

## Components

- **Button**: `primary` is the accent pill (one per view), `secondary` is a white
  pill with `shadow-control`, `ghost` is text with a hover fill, and `danger`
  is a red pill used only to confirm a delete.
- **Rows**: 36px, radius 10 (`btn`). The selected row is `bg-selected`, never a coloured bar.
- **Segmented**: a grey pill track with a white raised pill for the choice.
- **Fields**: 36px, radius 10; on focus, an accent border with a soft accent ring.
- **Icons**: Solar Linear (480 Design, CC BY 4.0) through `components/icons.tsx`,
  outline only, 2px stroke. 20px in the sidebar and toolbars, smaller in badges
  and rows. Platform previews use a 1.5px stroke, like the real feeds.
- **Update alert**: a 272px card by the rail, above everything, that covers nothing: icon, title,
  one line, then a bar or up to two buttons that share the row. It opens only when asked for. The
  rail's button has a ring that fills with the download.
- **What's New screen** (after a big update): 860 × 540, a 320px list and a square clip. The open row
  says what the feature does over a 3px line that fills as the clip plays.
