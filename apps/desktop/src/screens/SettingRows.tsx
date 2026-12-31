// The settings that are changed on their own row in the panel (SettingsPanel):
// a switch, a list or a few choices, with nothing to open.

import { useEffect, useMemo, useState } from "react";
import * as api from "../lib/api";
import { setThemePref, themePref } from "../lib/theme";
import type { Theme, TimeZoneSetting } from "../lib/types";
import { setZone, zoneAbbreviation } from "../lib/zone";
import { Segmented, Select, Switch, useToast } from "../components/ui";
import { IntensityDial, Swatches, useTint } from "../components/WindowColour";
import { onTextSizeChange, setTextSize, textSizePref, TEXT_SIZES, type TextSize } from "../lib/textSize";
import { setUpdateAutomatic, useUpdate } from "../lib/updateApi";
import { LANGUAGES, currentLanguage, errorText, languagePref, setLanguagePref, systemLanguage, t, tr, type LanguageCode } from "../i18n";
import { SettingRow, type RowBase } from "./SettingRow";

/** Where the catalogues live, for "Help improve them". */
const TRANSLATIONS_URL = "https://github.com/trongawesome/dandipost/tree/HEAD/apps/desktop/src/i18n/locales";

const IS_MAC = /Mac/.test(navigator.userAgent);

const SELECT = "h-8 max-w-[340px]";

/** A value kept in the core or the system: shown once read, and put back when saving it fails. */
function useSaved<T>(load: () => Promise<T>, save: (v: T) => Promise<unknown>, readError?: (e: unknown) => string, saveError?: (e: unknown) => string) {
  const [value, setValue] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    load()
      .then(setValue)
      .catch((e) => setError((readError ?? errorText)(e)));
    // Read once, when the row appears.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const change = async (next: T) => {
    const before = value;
    setValue(next);
    setError(null);
    try {
      await save(next);
    } catch (e) {
      setValue(before);
      setError((saveError ?? errorText)(e));
    }
  };
  return { value, error, change };
}

export function OpenAtLoginRow(row: RowBase) {
  const { value, error, change } = useSaved(
    api.getLaunchAtLogin,
    api.setLaunchAtLogin,
    (e) => t("settings.general.launchReadError", { error: errorText(e) }),
    (e) => t("settings.general.launchChangeError", { error: errorText(e) }),
  );
  return <SettingRow {...row} error={error} control={<Switch label={row.name} checked={!!value} disabled={value === null} onChange={(on) => void change(on)} />} />;
}

export function LatePostsRow(row: RowBase) {
  // The late window lives in core, where the scheduler reads it.
  const { value, error, change } = useSaved(api.lateWindowMinutes, api.setLateWindowMinutes);
  const choices = [5, 10, 15, 30, 60, 120];
  if (value !== null && !choices.includes(value)) choices.push(value);
  choices.sort((a, b) => a - b);
  return (
    <SettingRow
      {...row}
      error={error}
      control={
        <Select aria-label={row.name} value={value ?? ""} disabled={value === null} onChange={(e) => void change(Number(e.target.value))} className={SELECT}>
          {value === null && <option value="">{t("common.loading")}</option>}
          {choices.map((m) => (
            <option key={m} value={m}>
              {m % 60 === 0 ? t("settings.general.hours", { count: m / 60 }) : t("settings.general.minutes", { count: m })}
            </option>
          ))}
        </Select>
      }
    />
  );
}

/** Left out by the panel where this copy can't update itself (About says why). */
export function UpdatesRow(row: RowBase) {
  const view = useUpdate();
  const [error, setError] = useState<string | null>(null);
  const change = (on: boolean) => {
    setError(null);
    setUpdateAutomatic(on).catch((e) => setError(errorText(e)));
  };
  return (
    <SettingRow
      {...row}
      line={view?.access === "free" ? row.line : undefined}
      error={error}
      control={<Switch label={row.name} checked={!!view?.automatic} disabled={!view} onChange={change} />}
    />
  );
}

/** The interface language: the computer's, or one picked from the list. Changing it reloads the window. */
export function LanguageRow(row: RowBase) {
  const [pref, setPref] = useState<LanguageCode | "system">(languagePref);
  const system = LANGUAGES.find((l) => l.code === systemLanguage())?.name ?? LANGUAGES[0].name;
  const change = (v: string) => {
    const next = v === "system" ? "system" : (v as LanguageCode);
    setPref(next);
    setLanguagePref(next);
  };
  return (
    <SettingRow
      {...row}
      line={tr("appearance.languageNote", {
        link: (
          <a href={TRANSLATIONS_URL} target="_blank" rel="noreferrer" className="underline underline-offset-2 hover:text-ink">
            {t("appearance.languageNoteLink")}
          </a>
        ),
      })}
      control={
        <Select aria-label={row.name} value={pref} onChange={(e) => change(e.target.value)} className={SELECT}>
          <option value="system">{t("appearance.languageSystem", { language: system })}</option>
          {LANGUAGES.map((l) => (
            <option key={l.code} value={l.code} lang={l.code} dir={l.rtl ? "rtl" : "ltr"}>
              {l.name}
            </option>
          ))}
        </Select>
      }
    />
  );
}

/** "14:05" now in `zone`. */
const clockIn = (zone: string) => {
  try {
    const lang = currentLanguage();
    return new Intl.DateTimeFormat(lang === "en" ? "en-GB" : lang, { timeZone: zone, hour: "2-digit", minute: "2-digit", weekday: "short" }).format(new Date());
  } catch {
    return "";
  }
};

export function TimeZoneRow(row: RowBase) {
  const toast = useToast();
  const [zone, setZoneSetting] = useState<TimeZoneSetting | null>(null);
  const [zones, setZones] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    Promise.all([api.timeZone(), api.timeZones()])
      .then(([z, list]) => {
        setZoneSetting(z);
        setZones(list);
      })
      .catch((e: Error) => setError(errorText(e)));
  }, []);
  const change = async (name: string) => {
    setSaving(true);
    setError(null);
    try {
      const s = await api.setTimeZone(name || null);
      setZoneSetting(s);
      setZone(s.zone ? s.effective : null);
      toast(s.zone ? t("appearance.nowPlansIn", { zone: s.effective }) : t("appearance.nowFollowsComputer"));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };
  // Group the long list by region ("Europe/Paris" under Europe).
  const groups = useMemo(() => {
    const m = new Map<string, string[]>();
    for (const z of zones) {
      const region = z.includes("/") ? z.slice(0, z.indexOf("/")) : t("appearance.otherRegion");
      m.set(region, [...(m.get(region) ?? []), z]);
    }
    return [...m.entries()];
  }, [zones]);
  return (
    <SettingRow
      {...row}
      line={zone ? t("appearance.clockThere", { time: clockIn(zone.effective), zone: zoneAbbreviation(zone.effective) }) : undefined}
      error={error}
      control={
        <Select aria-label={row.name} value={zone?.zone ?? ""} disabled={!zone || saving} onChange={(e) => void change(e.target.value)} className={SELECT}>
          {!zone && <option value="">{t("common.loading")}</option>}
          {zone && <option value="">{t("appearance.computerZone", { zone: zone.computer })}</option>}
          {groups.map(([region, list]) => (
            <optgroup key={region} label={region}>
              {list.map((z) => (
                <option key={z} value={z}>
                  {z.replace(/_/g, " ")}
                </option>
              ))}
            </optgroup>
          ))}
        </Select>
      }
    />
  );
}

export function ThemeRow(row: RowBase) {
  const [theme, setTheme] = useState<Theme>(themePref);
  const change = (next: Theme) => {
    setTheme(next);
    setThemePref(next);
    // The window's own colours at the next start; the page has already changed.
    api.saveTheme(next).catch(() => {});
  };
  return (
    <SettingRow
      {...row}
      control={
        <Segmented
          label={row.name}
          value={theme}
          onChange={change}
          options={[
            { value: "light", label: t("appearance.themeLight") },
            { value: "dark", label: t("appearance.themeDark") },
            { value: "system", label: t("appearance.matchSystem") },
          ]}
        />
      }
    />
  );
}

/** The swatches on the row; the dial for how strong the colour is opens under it. */
export function WindowColourRow(row: RowBase) {
  const [tint, setTint] = useTint();
  return (
    <SettingRow
      {...row}
      control={
        <div className="w-[248px]">
          <Swatches value={tint.id} onChange={(id) => setTint({ ...tint, id })} />
        </div>
      }
      form={
        <div className="w-[296px]">
          <IntensityDial tint={tint} onChange={(intensity) => setTint({ ...tint, intensity })} />
        </div>
      }
    />
  );
}

/** The whole interface, bigger or smaller. The keys change it too, so it follows them. */
export function TextSizeRow(row: RowBase) {
  const [size, setSize] = useState<TextSize>(textSizePref);
  useEffect(() => onTextSizeChange(() => setSize(textSizePref())), []);
  const percent = new Intl.NumberFormat(currentLanguage(), { style: "percent" });
  return (
    <SettingRow
      {...row}
      line={t("settings.line.textSize", { bigger: IS_MAC ? "⌘+" : "Ctrl +", smaller: IS_MAC ? "⌘−" : "Ctrl −" })}
      control={
        <Segmented
          label={row.name}
          value={String(size)}
          onChange={(v) => setTextSize(Number(v) as TextSize)}
          options={TEXT_SIZES.map((s) => ({ value: String(s), label: percent.format(s) }))}
        />
      }
    />
  );
}
