import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";

import { LANGUAGE_NAMES, messages, useT } from "@/i18n";
import { errorText } from "@/i18n/errors";
import {
  accountDialogStatus,
  claudeBinaryStatus,
  getNotchStatus,
  IpcError,
  onAccountDialogStatus,
  onNotchStatus,
  retryAccountDialog,
} from "@/lib/api";
import { leftPct, readingOf } from "@/lib/limits";
import { ensureNotificationPermission, useAutostart } from "@/lib/notifications";
import { type ClockFormat } from "@/lib/time";
import type { Outlook } from "@/lib/useForecast";
import type { UseSettingsResult } from "@/lib/useSettings";
import type { Theme } from "@/lib/useTheme";
import type { UseUpdateResult } from "@/lib/useUpdate";
import { aboutClock, clockAt, OS, shownPct } from "@/lib/words";
import { displayName, type AccountDialogStatus, type ClaudeBinaryStatus, type LanguageSetting, type NotchStatus, type Settings, type Snapshot } from "@/types";
import AboutSection from "./AboutSection";
import { colourClass } from "./Avatar";
import { LoadingPane } from "./Loading";
import Toggle from "./Toggle";
import AccountOrder from "./settings/AccountOrder";
import NotchPlace from "./settings/NotchPlace";
import OtherPlaces from "./settings/OtherPlaces";
import Segmented, { type SegOption } from "./ui/Segmented";

/** `undefined` while still fetching; `null` once known unavailable (no backend). */
type Loadable<T> = T | null | undefined;

/** First Claude Code release that understands the "keep open chats going" setting. */
const ACCOUNT_DIALOG_MIN_VERSION = "2.1.337";

interface Note {
  text: string;
  warn: boolean;
}

/** How "keep open chats going" landed in Claude Code's own settings file. Silent when there is nothing to say. */
function accountDialogNotes(status: AccountDialogStatus | null | undefined, on: boolean): Note[] {
  if (!status) return [];
  const t = messages().settings.chats;
  const notes: Note[] = [];
  if (status.state === "invalid") notes.push({ text: t.invalid(status.path), warn: true });
  else if (status.state === "unsupported") notes.push({ text: t.unsupported(status.path), warn: true });
  else if (status.state === "error") notes.push({ text: t.failed(status.path, status.detail || null), warn: true });
  else if (on && status.state === "applied") notes.push({ text: t.applied(status.path), warn: false });
  else if (on && status.state === "userValue") notes.push({ text: status.userValue === "off" ? t.userValueOff : t.userValue, warn: false });
  else if (on && status.state === "busy") notes.push({ text: t.busy, warn: false });
  if (!on && status.removalPending) notes.push({ text: t.notRemoved, warn: true });
  if (on) {
    const { state, tooOld, value } = status.claudeVersion;
    if (state === "known" && tooOld) {
      notes.push({ text: t.tooOld(ACCOUNT_DIALOG_MIN_VERSION, value || null), warn: true });
    } else if (state === "unknown") {
      notes.push({ text: t.unknownVersion, warn: false });
    }
  }
  return notes;
}

/** The closest option for a value that was set somewhere else, so it still shows sensibly. */
function nearest<T extends string>(ids: readonly T[], value: number): T {
  return ids.reduce((best, id) => (Math.abs(Number(id) - value) < Math.abs(Number(best) - value) ? id : best));
}

/** Choices in this order, each with its words in the language of the moment. */
const options = <T extends string>(ids: readonly T[], labels: Record<T, string>): Array<SegOption<T>> => ids.map((id) => ({ id, label: labels[id] }));

const GRACE = ["0", "60", "300"] as const;
const COOLDOWN = ["300", "900", "3600"] as const;
const RETENTION = ["7", "14", "30", "90"] as const;
const COLOURS: Theme[] = ["day", "night", "system"];
const SHOW = ["left", "used"] as const;
const LANGUAGES: LanguageSetting[] = ["system", "en", "pt-BR"];
const TIME: ClockFormat[] = ["12h", "24h", "system"];
/** Ten past two in the afternoon, to show what each time format looks like. */
const SAMPLE_TIME = new Date(2026, 0, 1, 14, 10).getTime();

const STRATEGIES: Array<{ id: Settings["strategy"]; bars: number[]; pick: number }> = [
  { id: "most-headroom", bars: [65, 12, 45], pick: 1 },
  { id: "next-available", bars: [30, 45, 20], pick: 0 },
  { id: "consume-first", bars: [40, 25, 70], pick: 2 },
];

/** The backend keeps the line between these, in percent used. */
const LINE_MIN = 50;
const LINE_MAX = 99;
/** Wait this long, in ms, after a drag before saving. */
const SLIDER_COMMIT_MS = 400;

const SECTIONS = ["switching", "alerts", "screen", "computer", "advanced", "about"] as const;

type AlertKey = "notifyOnSwitch" | "notifyOnExhausted" | "notifyOnExpiry";

interface SettingsScreenProps {
  runtime: UseSettingsResult;
  /** Owned by `App`, so the background check and this screen show the same answer. */
  update: UseUpdateResult;
  theme: Theme;
  onThemeChange: (theme: Theme) => void;
  themeError: string | null;
  snapshot: Snapshot | null;
  outlook: Outlook;
  onAutoSwitch: (on: boolean) => void;
  locked: boolean;
  recoveryBlocked: boolean;
  onWake: (envId: string) => void;
  pendingWake: string | null;
  wakeError: { envId: string; message: string } | null;
  onReorder: (order: number[]) => Promise<boolean>;
  /** Opened to show the order of the accounts. */
  atOrder: boolean;
  onAtOrder: () => void;
}

/** Every choice, in plain sentences. Each saves at once and then shows what was really saved. */
export default function SettingsScreen({
  runtime,
  theme,
  onThemeChange,
  themeError,
  update: updater,
  snapshot,
  outlook,
  ...rest
}: SettingsScreenProps) {
  const { common, settings: t } = useT();
  const { settings, live, loading, update } = runtime;
  const [saveError, setSaveError] = useState<string | null>(null);
  const [alertsBlocked, setAlertsBlocked] = useState(false);
  // While dragging, before the save comes back.
  const [draftThreshold, setDraftThreshold] = useState<number | null>(null);
  // `null` means "not editing".
  const [binaryDraft, setBinaryDraft] = useState<string | null>(null);
  const [binaryStatus, setBinaryStatus] = useState<Loadable<ClaudeBinaryStatus>>(undefined);
  const [dialogStatus, setDialogStatus] = useState<Loadable<AccountDialogStatus>>(undefined);

  const accounts = useMemo(() => snapshot?.environments.flatMap((e) => e.accounts) ?? [], [snapshot]);
  const persistStartAtLogin = useCallback((enabled: boolean) => update({ startAtLogin: enabled }), [update]);
  const autostart = useAutostart(persistStartAtLogin);

  // Only a real backend reports it, so sample data never claims the notch failed.
  const [notch, setNotch] = useState<NotchStatus | null>(null);
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    getNotchStatus()
      .then((result) => {
        if (active && result.live) setNotch(result.data);
      })
      .catch(() => {});
    onNotchStatus((next) => {
      if (active) setNotch(next);
    })
      .then((off) => {
        if (active) unlisten = off;
        else off();
      })
      .catch(() => {});
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);
  // No reason yet means the notch is still on its way up, which is not a failure.
  const notchNote =
    notch?.reason === "wayland"
      ? t.widgetUnsupported
      : notch?.enabled && !notch.active && notch.reason !== null
        ? t.widgetFailed
        : null;

  const commitTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mounted = useRef(true);

  const refreshBinaryStatus = useCallback(() => {
    claudeBinaryStatus()
      .then((result) => {
        if (mounted.current) setBinaryStatus(result.data);
      })
      .catch(() => {
        if (mounted.current) setBinaryStatus(null);
      });
  }, []);

  // Counts the statuses that arrived as events, so a read that was already on
  // its way never replaces a newer one that an event brought.
  const dialogEvents = useRef(0);

  const refreshDialogStatus = useCallback(() => {
    const seen = dialogEvents.current;
    accountDialogStatus()
      .then((result) => {
        if (mounted.current && dialogEvents.current === seen) setDialogStatus(result.data);
      })
      .catch(() => {
        if (mounted.current && dialogEvents.current === seen) setDialogStatus(null);
      });
  }, []);

  useEffect(() => {
    mounted.current = true;
    // Subscribe first, then read: a result that lands between the two is
    // neither missed nor overwritten by an older read.
    let active = true;
    let unlisten: (() => void) | undefined;
    onAccountDialogStatus((next) => {
      if (!active) return;
      dialogEvents.current += 1;
      setDialogStatus(next);
    })
      .then((off) => {
        if (active) unlisten = off;
        else off();
      })
      .catch(() => {})
      .then(() => {
        if (active) refreshDialogStatus();
      });
    return () => {
      active = false;
      unlisten?.();
      mounted.current = false;
      if (commitTimer.current != null) clearTimeout(commitTimer.current);
    };
  }, [refreshDialogStatus]);

  // The backend words this one when asked, so another language means asking again.
  useEffect(refreshBinaryStatus, [refreshBinaryStatus, t]);

  /** Sends only named fields. Resolves to whether the write went through; a failure lands in the banner. */
  const commit = useCallback(
    async (patch: Partial<Settings>): Promise<boolean> => {
      try {
        await update(patch);
        if (!mounted.current) return true;
        setDraftThreshold(null);
        setSaveError(null);
        return true;
      } catch (err) {
        if (!mounted.current) return false;
        setDraftThreshold(null);
        setSaveError(err instanceof IpcError ? errorText(err, messages().settings.cantSave) : messages().settings.cantSave);
        return false;
      }
    },
    [update],
  );

  /** Immediate controls (toggle/segmented): no clamping applies to these fields, so the sent value is safe to show right away. */
  const commitField = useCallback(
    <K extends keyof Settings>(key: K, value: Settings[K]) => {
      void commit({ [key]: value } as Pick<Settings, K>);
    },
    [commit],
  );

  /** Turning an alert on is the moment to ask the computer for permission, never at launch. */
  const commitAlert = useCallback(
    (key: AlertKey, value: boolean) => {
      commitField(key, value);
      if (!value) return;
      void ensureNotificationPermission().then((granted) => {
        if (!mounted.current) return;
        setAlertsBlocked(!granted && live);
      });
    },
    [commitField, live],
  );

  const commitThreshold = useCallback(
    (value: number) => {
      setDraftThreshold(value);
      if (commitTimer.current != null) clearTimeout(commitTimer.current);
      commitTimer.current = setTimeout(() => {
        void commit({ threshold: value });
      }, SLIDER_COMMIT_MS);
    },
    [commit],
  );

  /** Free text, so it is only sent once finished: on leaving the field or Enter. */
  const commitBinaryPath = useCallback(() => {
    setBinaryDraft((draft) => {
      if (draft === null) return null;
      const trimmed = draft.trim();
      const current = settings?.claudeBinaryPath ?? "";
      if (trimmed !== current) {
        void commit({ claudeBinaryPath: trimmed === "" ? null : trimmed }).then((ok) => {
          if (ok) refreshBinaryStatus();
        });
      }
      return null;
    });
  }, [commit, settings, refreshBinaryStatus]);

  /** Ask the backend to try the removal again; its answer is the new status. */
  /** Tries the removal again; the answer is the new status. */
  const retryDialog = useCallback(() => {
    retryAccountDialog()
      .then((next) => {
        dialogEvents.current += 1;
        if (mounted.current) setDialogStatus(next);
      })
      .catch(() => {});
  }, []);

  if (loading || !settings) return <LoadingPane label={t.reading} />;

  const threshold = draftThreshold ?? settings.threshold;
  const active = accounts.find((a) => a.active) ?? null;
  const reading = active ? readingOf(active, settings.countFable ?? false) : null;
  // On paid credits the plan itself is empty, and that is what auto-switch goes by.
  const left = reading?.kind === "credits" ? 0 : reading ? leftPct(reading) : null;
  const used = left === null ? null : shownPct(100 - left, "used");
  const name = active ? displayName(active) : t.accountInUse;
  const strategy = STRATEGIES.find((s) => s.id === settings.strategy) ?? STRATEGIES[0]!;
  // A backend that predates the setting does not send it; that means on.
  const skipAccountDialog = settings.skipAccountDialog ?? true;
  const dialogNotes = accountDialogNotes(dialogStatus, skipAccountDialog);

  const minutes = settings.graceSeconds <= 0 ? null : Math.max(1, Math.round(settings.graceSeconds / 60));
  const rule = settings.autoSwitchEnabled ? t.rule(active && used !== null ? name : null, threshold, strategy.id, minutes) : t.ruleOff;

  const pace = (() => {
    if (!active || !outlook.ready) return null;
    if (reading?.kind === "none") return t.pace.noUsage(name);
    if (left === null) return t.pace.noLimit(name);
    if (100 - left >= threshold) return t.pace.past(name);
    const { segments } = outlook.forecastWith({ threshold, autoSwitchEnabled: true });
    const first = segments[0];
    if (!first?.sure) return t.pace.unknown;
    // Alone in the forecast, it lasts to the end of it.
    return segments.length > 1
      ? t.pace.at(aboutClock(first.to, settings.clockFormat))
      : t.pace.notSoon;
  })();

  const row = (key: string, title: string, text: string | null, control: ReactNode, first = false) => (
    <div className={`st${first ? " first" : ""}`} key={key}>
      <div>
        <b>{title}</b>
        {text && <p>{text}</p>}
      </div>
      {control}
    </div>
  );
  const alert = (key: AlertKey, title: string, text: string | null, first = false) =>
    row(key, title, text, <Toggle checked={settings[key]} ariaLabel={t.tellMeWhen(title)} onChange={(v) => commitAlert(key, v)} />, first);

  const pickStrategy = (e: KeyboardEvent<HTMLButtonElement>, index: number) => {
    const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (!step) return;
    e.preventDefault();
    const to = (index + step + STRATEGIES.length) % STRATEGIES.length;
    (e.currentTarget.parentElement?.children[to] as HTMLElement | undefined)?.focus();
    commitField("strategy", STRATEGIES[to]!.id);
  };


  const order = (
    <AccountOrder
      accounts={accounts}
      strategy={strategy.id}
      auto={settings.autoSwitchEnabled}
      locked={rest.locked}
      onReorder={rest.onReorder}
      onFollow={() => commitField("strategy", "next-available")}
      arrive={rest.atOrder}
      onArrived={rest.onAtOrder}
    />
  );

  return (
    <div className="sets">
      <nav aria-label={t.sections}>
        {SECTIONS.map((id) => (
          <button key={id} type="button" onClick={() => document.getElementById(`set-${id}`)?.scrollIntoView({ block: "start" })}>
            {t.section[id]}
          </button>
        ))}
      </nav>
      <div>
        {!live && <p className="s m" style={{ marginBottom: 14 }}>{t.sample}</p>}
        {(saveError || themeError || runtime.error != null) && (
          <p className="note" role="alert" style={{ marginBottom: 16 }}>
            {saveError ?? themeError ?? t.cantRead}
          </p>
        )}

        <section className="sec" id="set-switching">
          <div className="row" style={{ marginBottom: 12 }}>
            <h2>{common.autoSwitch}</h2>
            <span className="sp" />
            <Toggle checked={settings.autoSwitchEnabled} ariaLabel={common.autoSwitch} disabled={rest.recoveryBlocked} onChange={rest.onAutoSwitch} />
          </div>
          <p className="rule">{rule}</p>
          {settings.autoSwitchEnabled && (
            <>
              {pace && <p className="m">{pace}</p>}
              <div className={`tank ${active ? colourClass(active) : "k5"}`}>
                {used !== null && <div className="f" style={{ width: `${used}%` }} />}
                <div className="z" style={{ width: `${100 - threshold}%` }} />
                {used !== null && (
                  // Beside the filled part when that is too short to hold the words, and clear of the handle.
                  <span className="now" style={used > 30 ? { right: `calc(${100 - Math.min(used, threshold)}% + 16px)`, color: "#fff" } : { left: `calc(${used}% + 14px)` }}>
                    {t.nowUsed(used)}
                  </span>
                )}
                <input
                  type="range"
                  min={0}
                  max={100}
                  step={1}
                  value={threshold}
                  aria-valuemin={LINE_MIN}
                  aria-valuemax={LINE_MAX}
                  aria-label={t.thresholdLabel}
                  aria-valuetext={common.percent(threshold, "used")}
                  onChange={(e) => commitThreshold(Math.min(LINE_MAX, Math.max(LINE_MIN, Number(e.target.value))))}
                />
                <div className="hd" style={{ left: `${threshold}%` }}>
                  <b>{t.switchAt(threshold)}</b>
                </div>
                <div className="tk" aria-hidden="true">
                  {[0, 50, 60, 70, 80, 90, 100].map((p) => (
                    <span key={p} style={{ left: `${p}%` }}>{p}%</span>
                  ))}
                </div>
              </div>

              <h3 id="where-to">{t.whichAccount}</h3>
              <div className="picks" role="radiogroup" aria-labelledby="where-to">
                {STRATEGIES.map((s, i) => (
                  <button
                    key={s.id}
                    type="button"
                    className="pk"
                    role="radio"
                    aria-checked={s === strategy}
                    tabIndex={s === strategy ? 0 : -1}
                    onClick={() => commitField("strategy", s.id)}
                    onKeyDown={(e) => pickStrategy(e, i)}
                  >
                    <span className="dg" aria-hidden="true">
                      {s.bars.map((h, n) => (
                        <u key={h} className={n === s.pick ? "y" : undefined}>
                          <i style={{ height: `${h}%` }} />
                        </u>
                      ))}
                    </span>
                    <span>
                      <b>{t.strategies[s.id].title}</b>
                      <span className="s m">{t.strategies[s.id].text}</span>
                    </span>
                  </button>
                ))}
              </div>
              {order}

              <div style={{ marginTop: 18 }}>
                {row(
                  "grace",
                  t.warnFirst,
                  null,
                  <Segmented ariaLabel={t.warnFirst} value={nearest(GRACE, settings.graceSeconds)} options={options(GRACE, t.grace)} onChange={(v) => commitField("graceSeconds", Number(v))} />,
                  true,
                )}
                {row(
                  "cooldown",
                  t.stayFor,
                  t.stayForText,
                  <Segmented ariaLabel={t.stayFor} value={nearest(COOLDOWN, settings.cooldownSeconds)} options={options(COOLDOWN, t.cooldown)} onChange={(v) => commitField("cooldownSeconds", Number(v))} />,
                )}
              </div>
            </>
          )}
          {!settings.autoSwitchEnabled && order}
          {row(
            "fable",
            t.fable,
            t.fableText,
            <Toggle checked={settings.countFable ?? false} ariaLabel={t.fable} onChange={(v) => commitField("countFable", v)} />,
          )}
        </section>

        <section className="sec" id="set-alerts">
          <h2>{t.tellMe}</h2>
          {alertsBlocked && (
            <p className="note" role="status" style={{ marginBottom: 8 }}>
              {t.alerts.blocked}
            </p>
          )}
          {alert("notifyOnExpiry", t.alerts.expiry, t.alerts.expiryText)}
          {alert("notifyOnSwitch", t.alerts.switch, t.alerts.switchText)}
          {alert("notifyOnExhausted", t.alerts.exhausted, t.alerts.exhaustedText)}
        </section>

        <section className="sec" id="set-screen">
          <h2>{t.section.screen}</h2>
          <div className="st">
            <div>
              <b>{t.widget}</b>
              <p>{t.widgetText}</p>
              {notchNote && <p role="status">{notchNote}</p>}
            </div>
            <NotchPlace offset={settings.notchOffset} on={settings.notchEnabled} onChange={(v) => commitField("notchOffset", v)} />
            <Toggle checked={settings.notchEnabled} ariaLabel={t.widget} onChange={(v) => commitField("notchEnabled", v)} />
          </div>
          {row("show", t.show, null, <Segmented ariaLabel={t.show} value={settings.displayMode ?? "used"} options={options(SHOW, t.shows)} onChange={(v) => commitField("displayMode", v)} />)}
          {row("colours", t.colours, null, <Segmented ariaLabel={t.colours} value={theme} options={options(COLOURS, { ...t.colour, system: t.sameAsComputer })} onChange={onThemeChange} />)}
          {row(
            "time",
            t.time,
            null,
            <Segmented
              ariaLabel={t.time}
              value={settings.clockFormat}
              options={options(TIME, { "12h": clockAt(SAMPLE_TIME, "12h"), "24h": clockAt(SAMPLE_TIME, "24h"), system: t.sameAsComputer })}
              onChange={(v) => commitField("clockFormat", v)}
            />,
          )}
          {row(
            "language",
            t.language,
            null,
            <Segmented
              ariaLabel={t.language}
              value={settings.language ?? "system"}
              options={options(LANGUAGES, { ...LANGUAGE_NAMES, system: t.systemLanguage })}
              onChange={(v) => commitField("language", v)}
            />,
          )}
        </section>

        <section className="sec" id="set-computer">
          <h2>{t.section.computer}</h2>
          <div className="st">
            <div>
              <b>{t.openAtSignIn[OS]}</b>
              {autostart.error && (
                <p className="err" role="alert">
                  {autostart.error}
                </p>
              )}
            </div>
            <Toggle
              checked={autostart.enabled ?? settings.startAtLogin}
              ariaLabel={t.openAtSignIn[OS]}
              pending={autostart.pending}
              disabled={!live}
              onChange={(v) => void autostart.set(v)}
            />
          </div>
          <div className="st">
            <div>
              <b>{t.keepChats}</b>
              <p>{t.keepChatsText}</p>
              {dialogNotes.map((note) => (
                <p key={note.text} role="status" className={note.warn ? "err" : "s"}>
                  {note.text}
                </p>
              ))}
              {!skipAccountDialog && dialogStatus?.removalPending && (
                <button type="button" className="btn" style={{ marginTop: 8 }} onClick={retryDialog}>
                  {common.tryAgain}
                </button>
              )}
            </div>
            <Toggle checked={skipAccountDialog} ariaLabel={t.keepChats} onChange={(v) => commitField("skipAccountDialog", v)} />
          </div>
          {row(
            "updates",
            t.updates,
            t.updatesText,
            <Toggle checked={settings.autoCheckUpdates} ariaLabel={t.updates} onChange={(v) => commitField("autoCheckUpdates", v)} />,
          )}
        </section>

        <section className="sec" id="set-advanced">
          <details>
            <summary>{t.section.advanced}</summary>
            {row(
              "retention",
              t.retention,
              t.retentionText,
              <Segmented ariaLabel={t.retention} value={nearest(RETENTION, settings.historyRetentionDays)} options={options(RETENTION, t.retentionDays)} onChange={(v) => commitField("historyRetentionDays", Number(v))} />,
            )}
            <OtherPlaces environments={snapshot?.environments ?? []} onWake={rest.onWake} pending={rest.pendingWake} error={rest.wakeError} locked={rest.locked} />
            <div className="st">
              <div>
                <label htmlFor="claude-path">
                  <b>{t.claudePath}</b>
                </label>
                <p>{t.claudePathText}</p>
                {binaryStatus?.found && binaryStatus.path && <p style={{ overflowWrap: "anywhere" }}>{t.using(binaryStatus.path)}</p>}
                {binaryStatus && !binaryStatus.found && <p className="err">{binaryStatus.message ?? t.notFound}</p>}
              </div>
              <input
                id="claude-path"
                type="text"
                style={{ width: 260 }}
                spellCheck={false}
                autoComplete="off"
                placeholder={t.foundItself}
                value={binaryDraft ?? settings.claudeBinaryPath ?? ""}
                onChange={(e) => setBinaryDraft(e.target.value)}
                onBlur={commitBinaryPath}
                onKeyDown={(e) => {
                  if (e.key === "Enter") e.currentTarget.blur();
                  if (e.key === "Escape") setBinaryDraft(null);
                }}
              />
            </div>
            {row("checks", t.checks, t.checksText, null)}
            {row(
              "store",
              t.store,
              t.storeText,
              null,
            )}
          </details>
        </section>

        <AboutSection update={updater} />
      </div>
    </div>
  );
}
