// Settings: a panel over the page the person is on. Every setting is one row
// under a group label. Typing finds one, a chip jumps to a group, and a link
// elsewhere in the app (`#/settings/<setting>`) opens the panel at one row.

import { Fragment, useEffect, useLayoutEffect, useRef, useState, type ComponentType, type KeyboardEvent, type ReactNode } from "react";
import { flushSync } from "react-dom";
import {
  ArrowDown02Icon, Bookmark02Icon, BubbleChatIcon, CalendarClockIcon, Clock01Icon, CloudIcon, ComputerTerminal01Icon, Copy01Icon, Globe02Icon, Heading02Icon, Image01Icon,
  InformationCircleIcon, Key01Icon, LaptopIcon, Layers01Icon, Link01Icon, MagicWand01Icon, Mail01Icon, MoonIcon, Notification02Icon, PencilEdit01Icon, RefreshIcon, RepeatIcon,
  RssIcon, Search01Icon, SlidersHorizontalIcon, SparklesIcon, SquareLock02Icon, Tag01Icon, WebhookIcon, type Icon,
} from "../components/icons";
import { useDialogLayer } from "../components/ui";
import * as api from "../lib/api";
import { linkShortener } from "../lib/composerApi";
import { findSettings } from "../lib/settingSearch";
import { useStore, type Route, type SettingId } from "../lib/store";
import { syncStatus } from "../lib/syncApi";
import { useUpdate } from "../lib/updateApi";
import { formatNumber } from "../i18n/format";
import { t } from "../i18n";
import { AiPictureSettings, AiWritingSettings, aiProviderName } from "./AiSettings";
import { AssistantSettings } from "./AssistantSettings";
import { Feeds, LocalApi, Webhooks } from "./AutomationSettings";
import { RecurringPosts, Sets, Signatures, Tags, Templates } from "./LibrarySettings";
import { LinkSettings } from "./LinkSettings";
import { EmailNoticeSettings, NotificationSettings } from "./NotificationSettings";
import { RelaySettings } from "./RelaySettings";
import { About, MediaHosting, SignInPage } from "./Settings";
import { SettingRow, type RowBase } from "./SettingRow";
import { LanguageRow, LatePostsRow, OpenAtLoginRow, TextSizeRow, ThemeRow, TimeZoneRow, UpdatesRow, WindowColourRow } from "./SettingRows";
import { SyncSettings } from "./SyncSettings";
import { TerminalCommandSettings } from "./TerminalCommandSettings";
import { WorkspaceSettings, useWorkspaceScope } from "./WorkspaceSettings";

type Group = "app" | "posts" | "sending" | "connections" | "workspace";
const GROUPS: Group[] = ["app", "posts", "sending", "connections", "workspace"];

/** What a row says on its right: a count, a name, or how it stands. `on`: a green dot. */
type Value = { text: string; on?: boolean } | null;

interface Setting {
  id: SettingId;
  group: Group;
  icon: Icon;
  name: string;
  line?: string;
  /** Found by these too, though the row doesn't show them. */
  also: string[];
  help: string[];
  /** Changed on the row itself… */
  Row?: ComponentType<RowBase>;
  /** …or in a form under it. */
  Form?: ComponentType;
  value?: () => Promise<Value>;
}

const count = (n: number): Value => (n ? { text: formatNumber(n) } : null);
const setUp = (name: string | null | undefined | false): Value => (name ? { text: name, on: true } : { text: t("settings.notSetUp") });
const onOff = (on: boolean): Value => (on ? { text: t("common.on"), on } : { text: t("common.off") });
const some = (k: object) => Object.values(k).some(Boolean);

/** Every setting, in the order it is shown. */
const settings = (): Setting[] => [
  { id: "open-at-login", group: "app", icon: LaptopIcon, name: t("settings.general.openAtLogin"), line: t("settings.line.openAtLogin"), also: [t("settings.tab.general")], help: [t("settings.general.openAtLoginDescription")], Row: OpenAtLoginRow },
  { id: "late-posts", group: "app", icon: Clock01Icon, name: t("settings.general.lateTitle"), line: t("settings.line.latePosts"), also: [t("settings.tab.general")], help: [t("settings.general.lateDescription")], Row: LatePostsRow },
  { id: "language", group: "app", icon: Globe02Icon, name: t("appearance.language"), also: [t("settings.tab.appearance")], help: [t("appearance.languageHelp")], Row: LanguageRow },
  { id: "time-zone", group: "app", icon: CalendarClockIcon, name: t("appearance.timeZone"), also: [t("settings.tab.appearance")], help: [t("appearance.timeZoneHelp")], Row: TimeZoneRow },
  { id: "updates", group: "app", icon: ArrowDown02Icon, name: t("updates.settings.automatic"), line: t("updates.settings.automaticDescription"), also: [t("settings.tab.general")], help: [], Row: UpdatesRow },
  { id: "sign-in-page", group: "app", icon: SquareLock02Icon, name: t("settings.signInPage.title"), also: [t("settings.tab.general")], help: [t("settings.signInPage.description")], Form: SignInPage },
  { id: "theme", group: "app", icon: MoonIcon, name: t("appearance.theme"), also: [t("settings.tab.appearance"), t("appearance.themeLight"), t("appearance.themeDark"), t("appearance.matchSystem")], help: [t("appearance.themeHelp")], Row: ThemeRow },
  { id: "window-colour", group: "app", icon: SlidersHorizontalIcon, name: t("appearance.windowColour"), also: [t("settings.tab.appearance"), t("appearance.intensity")], help: [t("appearance.windowColourHelp")], Row: WindowColourRow },
  { id: "text-size", group: "app", icon: Heading02Icon, name: t("appearance.textSize"), also: [t("settings.tab.appearance")], help: [t("appearance.textSizeHelp", { bigger: "", smaller: "", reset: "" })], Row: TextSizeRow },
  { id: "notifications", group: "app", icon: Notification02Icon, name: t("notifications.desktopTitle"), also: [t("settings.tab.notifications")], help: [t("notifications.desktopDescription")], Form: NotificationSettings, value: async () => onOff(some((await api.notificationSettings()).desktop)) },
  { id: "email", group: "app", icon: Mail01Icon, name: t("notifications.email.title"), also: [t("settings.tab.notifications")], help: [t("notifications.email.description")], Form: EmailNoticeSettings, value: async () => setUp((await api.emailSettings())?.to) },

  { id: "recurring", group: "posts", icon: RepeatIcon, name: t("librarySettings.recurringTitle"), also: [], help: [t("librarySettings.recurringDescription")], Form: RecurringPosts, value: async () => count((await api.listSeries()).filter((s) => !s.stoppedAt).length) },
  { id: "tags", group: "posts", icon: Tag01Icon, name: t("librarySettings.tagsTitle"), also: [t("settings.tab.library")], help: [t("librarySettings.tagsDescription")], Form: Tags, value: async () => count((await api.listTags()).length) },
  { id: "templates", group: "posts", icon: Copy01Icon, name: t("librarySettings.templatesTitle"), also: [t("settings.tab.library")], help: [t("librarySettings.templatesDescription")], Form: Templates, value: async () => count((await api.listTemplates()).length) },
  { id: "signatures", group: "posts", icon: PencilEdit01Icon, name: t("librarySettings.signaturesTitle"), also: [t("settings.tab.library")], help: [t("librarySettings.signaturesDescription")], Form: Signatures, value: async () => count((await api.listSignatures()).length) },
  { id: "sets", group: "posts", icon: Bookmark02Icon, name: t("librarySettings.setsTitle"), also: [t("settings.tab.library")], help: [t("librarySettings.setsDescription")], Form: Sets, value: async () => count((await api.listSets()).length) },
  { id: "links", group: "posts", icon: Link01Icon, name: t("links.title"), line: t("settings.line.links"), also: [t("settings.tab.links")], help: [t("links.description")], Form: LinkSettings, value: async () => setUp((await linkShortener())?.name) },
  { id: "ai", group: "posts", icon: MagicWand01Icon, name: t("ai.writingTitle"), also: [t("settings.tab.ai")], help: [t("ai.writingDescriptionChoices")], Form: AiWritingSettings, value: async () => { const s = await api.aiSettings(); return setUp(s.ready && aiProviderName(s)); } },
  { id: "ai-pictures", group: "posts", icon: SparklesIcon, name: t("settings.aiPictures"), also: [t("settings.tab.ai")], help: [t("ai.picturesDescription")], Form: AiPictureSettings, value: async () => { const { image } = await api.aiSettings(); return setUp(image.ready && image.model); } },

  { id: "relay", group: "sending", icon: CloudIcon, name: t("relay.title"), line: t("settings.line.relay"), also: [t("settings.tab.relay"), "Relay"], help: [t("relay.privacy1"), t("relay.privacy2")], Form: RelaySettings, value: async () => { const s = await api.relayStatus(); return s.setUp ? onOff(s.auto) : setUp(null); } }, // i18n-ignore: the product's own word
  { id: "media-hosting", group: "sending", icon: Image01Icon, name: t("settings.mediaHosting.title"), line: t("settings.line.mediaHosting"), also: [t("settings.mediaHosting.bucket")], help: [t("settings.mediaHosting.description"), t("settings.mediaHosting.anyBucket")], Form: MediaHosting, value: async () => setUp((await api.storageSettings())?.bucket) },

  { id: "assistants", group: "connections", icon: BubbleChatIcon, name: t("settings.tab.assistants"), line: t("settings.assistants.title"), also: ["MCP"], help: [t("settings.assistants.description")], Form: AssistantSettings }, // i18n-ignore: the protocol's name
  { id: "command", group: "connections", icon: ComputerTerminal01Icon, name: t("settings.command.title"), also: [t("settings.tab.assistants")], help: [t("settings.command.description")], Form: TerminalCommandSettings },
  { id: "feeds", group: "connections", icon: RssIcon, name: t("automation.feed.title"), also: [t("settings.tab.automation")], help: [t("automation.feed.description")], Form: Feeds, value: async () => count((await api.feeds()).length) },
  { id: "webhooks", group: "connections", icon: WebhookIcon, name: t("automation.webhook.title"), also: [t("settings.tab.automation")], help: [t("automation.webhook.description")], Form: Webhooks, value: async () => count((await api.webhooks()).length) },
  { id: "local-api", group: "connections", icon: Key01Icon, name: t("automation.api.title"), also: [t("settings.tab.automation")], help: [t("automation.api.description")], Form: LocalApi, value: async () => onOff((await api.localApiStatus()).enabled) },

  { id: "workspaces", group: "workspace", icon: Layers01Icon, name: t("workspaces.title"), also: [], help: [t("workspaces.description")], Form: WorkspaceSettings },
  { id: "sync", group: "workspace", icon: RefreshIcon, name: t("settings.tab.sync"), line: t("sync.title"), also: [], help: [t("sync.intro")], Form: SyncSettings, value: async () => onOff((await syncStatus()).enabled) },
  { id: "about", group: "workspace", icon: InformationCircleIcon, name: t("settings.tab.about"), also: [t("updates.settings.title"), t("updates.settings.checkNow")], help: [t("settings.about.licence"), t("settings.about.creditsTitle")], Form: About },
];

/** The rows' values, read again after every change and when a form opens or closes. */
function useValues(all: Setting[], open: SettingId | null) {
  const { postsVersion } = useStore();
  const [values, setValues] = useState<Partial<Record<SettingId, Value>>>({});
  useEffect(() => {
    let live = true;
    for (const s of all)
      s.value?.().then(
        (v) => live && setValues((now) => ({ ...now, [s.id]: v })),
        // The form says what went wrong; the row only has no value.
        () => {},
      );
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [postsVersion, open]);
  return values;
}

export function SettingsPanel({ route, onClose }: { route: Extract<Route, { name: "settings" }>; onClose: () => void }) {
  const panel = useDialogLayer(onClose);
  const list = useRef<HTMLDivElement>(null);
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState<SettingId | null>(route.setting ?? null);
  const [picked, setPicked] = useState<SettingId | null>(null);
  const scope = useWorkspaceScope();
  const update = useUpdate();
  const [everything] = useState(settings);
  const all = everything.filter((s) => s.id !== "updates" || !update || update.supported);
  const values = useValues(all, open);

  const finding = !!query.trim();
  const found = finding ? findSettings(all.map((s) => ({ id: s.id, name: s.name, near: [s.line, values[s.id]?.text, ...s.also].filter(Boolean).join(" "), help: s.help.join(" ") })), query) : [];
  const shown = finding ? found.map((id) => all.find((s) => s.id === id)!) : all;
  // While finding, Enter acts on the best match until the arrows pick another.
  const active = shown.some((s) => s.id === picked) ? picked : finding ? (shown[0]?.id ?? null) : null;

  const rowOf = (id: SettingId) => list.current?.querySelector<HTMLElement>(`[data-setting="${id}"]`);

  // A link to one setting, also from inside the panel: show it, opened, and put the focus on it.
  useLayoutEffect(() => {
    const id = route.setting;
    if (!id) return;
    setQuery("");
    setPicked(null);
    setOpen(id);
    const frame = requestAnimationFrame(() => {
      const row = rowOf(id);
      row?.scrollIntoView({ block: "start" });
      row?.querySelector<HTMLElement>("button, select")?.focus({ preventScroll: true });
    });
    return () => cancelAnimationFrame(frame);
  }, [route]);

  const toggle = (id: SettingId) => {
    setOpen((o) => (o === id ? null : id));
    // The address no longer says what is open, so that the same link works again.
    if (route.setting) history.replaceState(null, "", "#/settings");
  };

  /** Enter: opens the form, flips the switch, or goes to the choices. */
  const act = (id: SettingId) => {
    const el = rowOf(id)?.querySelector<HTMLElement>("[data-act]");
    const button = el?.matches("button") ? el : el?.querySelector<HTMLElement>('[role="switch"]');
    if (button) button.click();
    else el?.querySelector<HTMLElement>('select, [aria-checked="true"]')?.focus();
  };

  const onKey = (e: KeyboardEvent) => {
    // Enter and the arrows belong to the word being composed (Japanese, Chinese…).
    if (e.nativeEvent.isComposing) return;
    if (e.key === "Enter" && active) {
      e.preventDefault();
      act(active);
    }
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (!shown.length) return;
      const at = shown.findIndex((s) => s.id === active);
      const next = e.key === "ArrowDown" ? Math.min(at + 1, shown.length - 1) : Math.max(at - 1, 0);
      setPicked(shown[next].id);
      rowOf(shown[next].id)?.scrollIntoView({ block: "nearest" });
    }
  };

  const jump = (group: Group) => {
    flushSync(() => {
      setQuery("");
      setPicked(null);
    });
    list.current?.querySelector(`[data-group="${group}"]`)?.scrollIntoView({ block: "start", behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
  };

  const row = (s: Setting) => {
    const base: RowBase = { id: s.id, icon: s.icon, name: s.name, line: s.line, active: active === s.id, open: open === s.id, onToggle: () => toggle(s.id) };
    if (s.Row) return <s.Row key={s.id} {...base} />;
    return <SettingRow key={s.id} {...base} value={<ValueText value={values[s.id]} />} form={s.Form && <s.Form />} />;
  };

  let rows: ReactNode;
  if (finding) rows = shown.length ? shown.map(row) : <p className="px-3 py-3 text-muted">{t("settings.noMatch", { query: query.trim() })}</p>;
  else
    rows = GROUPS.map((g) => (
      <Fragment key={g}>
        <h2 data-group={g} className="scroll-mt-0 px-3 pt-6 pb-1.5 text-[12px] leading-4 text-muted first:pt-2">
          {t(`settings.group.${g}`)}
        </h2>
        {all.filter((s) => s.group === g).map(row)}
      </Fragment>
    ));

  return (
    <div className="fixed inset-0 z-40">
      <div className="anim-fade absolute inset-0 bg-scrim" onMouseDown={onClose} />
      <div className="pointer-events-none absolute inset-x-6 inset-y-[8%] flex flex-col items-center">
        <div ref={panel} role="dialog" aria-modal="true" aria-label={t("settings.title")} tabIndex={-1} className="pointer-events-auto relative flex h-full w-[680px] max-w-full flex-col outline-none">
          {/* The glass is a layer of its own: a dialog opened from a form has to cover the window, and it can't inside a blurred box. */}
          <div className="settings-glass anim-fade absolute inset-0" aria-hidden />
          <div className="anim-pop relative flex min-h-0 flex-1 flex-col">
            <div className="flex h-[68px] shrink-0 items-center gap-3.5 px-[22px]">
              <Search01Icon size={22} className="shrink-0 text-muted" aria-hidden />
              <input
                type="text"
                data-autofocus={route.setting ? undefined : ""}
                value={query}
                onChange={(e) => {
                  setQuery(e.target.value);
                  setPicked(null);
                  list.current?.scrollTo({ top: 0 });
                }}
                onKeyDown={onKey}
                placeholder={t("settings.search")}
                aria-label={t("settings.searchLabel")}
                autoComplete="off"
                spellCheck={false}
                className="min-w-0 flex-1 bg-transparent text-[24px] leading-8 tracking-[-0.01em] outline-none placeholder:text-muted"
              />
            </div>
            <div ref={list} className="scroll-quiet min-h-0 flex-1 overflow-y-auto px-2.5 pb-3.5">
              {scope && !finding && <p className="px-3 pb-1 text-[12px] leading-4 text-muted">{scope}</p>}
              {rows}
            </div>
            <div className="flex shrink-0 flex-wrap items-center gap-1.5 border-t border-line p-3.5">
              {GROUPS.map((g) => (
                <button key={g} type="button" onClick={() => jump(g)} className="h-8 rounded-full bg-hover px-3.5 font-medium transition-colors hover:bg-selected">
                  {t(`settings.group.${g}`)}
                </button>
              ))}
              <kbd className="ms-auto pe-1.5 font-sans text-[12px] text-muted" aria-hidden>
                {/Mac/.test(navigator.userAgent) ? "⌘ ," : "Ctrl ," /* i18n-ignore: the keys */}
              </kbd>
            </div>
          </div>
        </div>
      </div>
      <p className="sr-only" aria-live="polite">
        {active && all.find((s) => s.id === active)?.name}
      </p>
    </div>
  );
}

function ValueText({ value }: { value: Value | undefined }) {
  if (!value) return null;
  return (
    <span className="flex min-w-0 items-center gap-2">
      {value.on && <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-st-published" aria-hidden />}
      <span className="truncate">{value.text}</span>
    </span>
  );
}
