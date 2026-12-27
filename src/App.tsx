import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import AddAccountDialog, { type AddStep } from "./components/AddAccountDialog";
import FirstRunScreen from "./components/FirstRunScreen";
import Icon, { type IconName } from "./components/Icon";
import { LoadingPane } from "./components/Loading";
import type { PaletteCommand } from "./components/CommandPalette";
import SettingsScreen from "./components/SettingsScreen";
import Toggle from "./components/Toggle";
import Tooltip from "./components/Tooltip";
import FoldersScreen from "./components/folders/FoldersScreen";
import AccountSheet from "./components/home/AccountSheet";
import HomeScreen, { type RowError } from "./components/home/HomeScreen";
import { ToastProvider, useToast } from "./components/ui/ToastRegion";
import UsageScreen from "./components/usage/UsageScreen";
import LanguageMenu from "./components/LanguageMenu";
import { messages, useT } from "./i18n";
import { errorText } from "./i18n/errors";
import {
  addCurrentAccount,
  addToken,
  DEFAULT_SETTINGS,
  hasBackend,
  interactiveLogin,
  IpcError,
  onNavigate,
  quitApp,
  refreshSnapshot,
  reloginAccount,
  removeAccount,
  reorderAccounts,
  setAccountAlias,
  setAccountColour,
  linkFolder,
  setAccountEnabled,
  switchAccount,
  wakeEnvironment,
} from "./lib/api";
import { ClockFormatProvider } from "./lib/clockFormat";
import { moveInOrder } from "./lib/coverage";
import { DisplayModeProvider } from "./lib/displayMode";
import { amountText } from "./lib/headline";
import { canSwitchTo, isOutdated } from "./lib/limits";
import { useQuotaNotifications, useSignInNotices } from "./lib/notifications";
import { useOpenLimits } from "./lib/openLimits";
import { useNow } from "./lib/time";
import { useCurrentLogin } from "./lib/useCurrentLogin";
import { useDaemonStatus } from "./lib/useDaemonStatus";
import { useForecast } from "./lib/useForecast";
import { useSettings } from "./lib/useSettings";
import { useSnapshot } from "./lib/useSnapshot";
import { useTheme } from "./lib/useTheme";
import { useUpdate } from "./lib/useUpdate";
import { withTransition } from "./lib/viewTransition";
import { clockAt, MOD_KEY } from "./lib/words";
import { displayName, type DaemonPhase, type LanguageSetting, type Settings, type Snapshot } from "./types";

// Loaded the first time the palette opens, so `cmdk` stays out of the startup bundle.
const CommandPalette = lazy(() => import("./components/CommandPalette"));

type Screen = "home" | "folders" | "history" | "settings";

const NAV_ITEMS: Array<{ id: Screen; icon: IconName }> = [
  { id: "home", icon: "home" },
  { id: "folders", icon: "folder" },
  { id: "history", icon: "chart" },
  { id: "settings", icon: "sliders" },
];

/** Screens with nothing to say before the first account. */
const NEEDS_ACCOUNT: Screen[] = ["folders", "history"];

/** What auto-switch is doing now, in a few words. */
export function daemonPhaseLabel(phase: DaemonPhase | undefined, strategy: Settings["strategy"] | undefined): string {
  const t = messages().app.phase;
  if (!phase) return t.starting;
  return phase.kind === "monitoring" ? t.monitoring(strategy ?? "most-headroom") : t[phase.kind];
}

/** Relaunches the app, which finishes a switch that stopped halfway. */
async function restartApp(): Promise<void> {
  const { relaunch } = await import("@tauri-apps/plugin-process");
  await relaunch();
}

/** The stuck switch, on the screens that have no headline of their own. */
export function MainRecoveryBanner({ phase }: { phase: Extract<DaemonPhase, { kind: "recoveryRequired" }> }) {
  const { common, headline } = useT();
  return (
    <div className="note row" role="alert" style={{ marginBottom: 16 }}>
      <div style={{ flex: 1 }}>
        <b>{common.halfway}.</b> {common.halfwayText}
        <div className="s">{phase.detail}</div>
      </div>
      {hasBackend() && (
        <button type="button" className="btn p" onClick={() => void restartApp()}>
          {headline.restart}
        </button>
      )}
    </div>
  );
}

/**
 * Message for a failed `interactiveLogin`, per the outcomes the interactive
 * sign-in contract distinguishes. Returns `null` for a cancellation — the
 * user just closed the terminal, which is not an error, so the caller must
 * render nothing rather than an alarming banner.
 */
export function describeInteractiveLoginError(err: unknown): string | null {
  if (err instanceof IpcError && err.isCancelled) return null;
  return errorText(err, messages().app.failed.signIn);
}

/** Stays up, with no close button, for as long as the numbers are made up. */
function SampleDataBanner() {
  const t = useT();
  return (
    <div className="sample" role="status">
      {t.app.sample}
    </div>
  );
}

export default function App() {
  return (
    <ToastProvider>
      <AppContent />
      <Tooltip />
    </ToastProvider>
  );
}

function AppContent() {
  const t = useT();
  const [screen, setScreen] = useState<Screen>("home");
  const { snapshot, live, loading, error, refresh } = useSnapshot();
  const settings = useSettings();
  const daemon = useDaemonStatus();
  const toast = useToast();
  const now = useNow();
  // Mounted here and nowhere else: a second scheduler in another window would
  // double every check and could announce the same release twice.
  const update = useUpdate(settings.settings?.autoCheckUpdates ?? false, daemon.status?.phase ?? null);
  const theme = useTheme(settings);
  const prefs = settings.settings ?? DEFAULT_SETTINGS;
  const clockFormat = prefs.clockFormat;

  const [pendingAccount, setPendingAccount] = useState<number | null>(null);
  const [switchError, setSwitchError] = useState<RowError | null>(null);
  const [pendingAddAccount, setPendingAddAccount] = useState(false);
  const [addAccountError, setAddAccountError] = useState<string | null>(null);
  const [pendingInteractiveLogin, setPendingInteractiveLogin] = useState(false);
  const [interactiveLoginError, setInteractiveLoginError] = useState<string | null>(null);
  const [pendingReloginAccount, setPendingReloginAccount] = useState<number | null>(null);
  const [reloginError, setReloginError] = useState<RowError | null>(null);
  const [pendingAddToken, setPendingAddToken] = useState(false);
  const [addTokenError, setAddTokenError] = useState<string | null>(null);
  const [pendingEnableAccount, setPendingEnableAccount] = useState<number | null>(null);
  const [enableError, setEnableError] = useState<RowError | null>(null);
  const [pendingEdit, setPendingEdit] = useState(false);
  const [pendingWake, setPendingWake] = useState<string | null>(null);
  const [wakeError, setWakeError] = useState<{ envId: string; message: string } | null>(null);
  const [autoSwitchError, setAutoSwitchError] = useState<string | null>(null);

  const [sheet, setSheet] = useState<number | null>(null);
  const [addStep, setAddStep] = useState<AddStep | null>(null);
  /** The account being signed in to again, while the dialog is about that. */
  const [renewing, setRenewing] = useState<number | null>(null);
  const [paletteOpen, setPaletteOpen] = useState(false);
  /** Settings was opened to show the order of the accounts. */
  const [atOrder, setAtOrder] = useState(false);
  const [historyFocus, setHistoryFocus] = useState<{ accountNumber: number; nonce: number } | null>(null);
  /** First run goes on past the first account, until its steps are done or skipped. */
  const [guided, setGuided] = useState(false);

  // Every mutation returns the new Snapshot, shown at once. It stands in only
  // until the poller's next one lands.
  const [snapshotOverride, setOverride] = useState<Snapshot | null>(null);
  const setSnapshotOverride = useCallback((next: Snapshot) => withTransition(() => setOverride(next)), []);
  useEffect(() => {
    setOverride(null);
  }, [snapshot]);

  // The notch and the tray ask this window to show a screen (`app://navigate`).
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    onNavigate(({ view }) => {
      if (active) setScreen(view);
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

  const daemonPhase = daemon.status?.phase;
  const displaySnapshot = useOpenLimits(snapshotOverride) ?? snapshot;
  useQuotaNotifications(displaySnapshot, daemonPhase, settings.settings, clockFormat);

  // They all touch one credential store behind one lock, so every mutating
  // button waits for the one in flight.
  const recoveryBlocked = daemonPhase?.kind === "recoveryRequired";
  const mutationInFlight =
    recoveryBlocked ||
    pendingAccount !== null ||
    pendingAddAccount ||
    pendingAddToken ||
    pendingInteractiveLogin ||
    pendingReloginAccount !== null ||
    pendingEnableAccount !== null ||
    pendingEdit ||
    pendingWake !== null;

  const accountsNow = useMemo(() => displaySnapshot?.environments.flatMap((e) => e.accounts) ?? [], [displaySnapshot]);
  useSignInNotices(accountsNow, settings.settings, now);

  // Nothing set up yet is a normal state, not an error.
  const notConfigured = error instanceof IpcError && error.isNotConfigured;
  const hasAccounts = !notConfigured && accountsNow.length > 0;
  const settled = notConfigured || (!loading && displaySnapshot !== null);
  useEffect(() => {
    if (settled && !hasAccounts) setGuided(true);
  }, [settled, hasAccounts]);

  const outlook = useForecast(accountsNow, prefs, daemonPhase, now, displaySnapshot);
  const active = accountsNow.find((a) => a.active) ?? null;
  const offline =
    error !== null ||
    (daemonPhase?.kind === "degraded" && daemonPhase.reason === "fetchFailed") ||
    (active !== null && isOutdated(active));

  // The ONLY call site for the mutating `switchAccount`. Reached from a click
  // (Home, the drawer, the palette, or Undo) — never from an effect, a timer,
  // or on mount.
  const handleSwitch = useCallback(
    (accountNumber: number, options?: { undoable?: boolean }) => {
      const previous = accountsNow.find((a) => a.active) ?? null;
      const target = accountsNow.find((a) => a.number === accountNumber) ?? null;
      setPendingAccount(accountNumber);
      setSwitchError(null);
      switchAccount(accountNumber)
        .then((result) => {
          setSnapshotOverride(result);
          void refresh();
          if (options?.undoable !== false && previous && target) {
            toast.show({
              message: t.app.toast.switched(displayName(target)),
              action: {
                label: t.app.toast.backTo(displayName(previous)),
                run: () => switchRef.current(previous.number, { undoable: false }),
              },
            });
          }
        })
        .catch((err: unknown) => setSwitchError({ accountNumber, message: errorText(err, t.app.failed.switch) }))
        .finally(() => setPendingAccount(null));
    },
    [accountsNow, refresh, toast, t],
  );
  // Undo re-enters the same handler. The ref keeps the toast's action pointing
  // at the latest version without the callback depending on itself.
  const switchRef = useRef(handleSwitch);
  useEffect(() => {
    switchRef.current = handleSwitch;
  }, [handleSwitch]);

  /** A paused account is resumed first: the one in use always takes its turn. */
  const handleUse = useCallback(
    (accountNumber: number) => {
      const target = accountsNow.find((a) => a.number === accountNumber);
      setSheet(null);
      if (target?.usageStatus !== "disabled") return handleSwitch(accountNumber);
      setPendingAccount(accountNumber);
      setSwitchError(null);
      setAccountEnabled(accountNumber, true)
        .then(() => handleSwitch(accountNumber))
        .catch((err: unknown) => {
          setSwitchError({ accountNumber, message: errorText(err, t.app.failed.resume) });
          setPendingAccount(null);
        });
    },
    [accountsNow, handleSwitch, t],
  );

  const added = useCallback(
    (result: Snapshot) => {
      setSnapshotOverride(result);
      setAddStep(null);
      const before = new Set(accountsNow.map((a) => a.number));
      const accounts = result.environments.flatMap((e) => e.accounts);
      const fresh = accounts.find((a) => !before.has(a.number));
      const here = accounts.find((a) => a.active);
      toast.show({ message: fresh ? t.app.toast.added(displayName(fresh)) : here ? t.app.toast.alreadyHere(displayName(here)) : t.app.toast.accountAdded });
    },
    [toast, accountsNow, t],
  );

  // The ONLY call site for `addCurrentAccount`.
  const handleAddAccount = useCallback(() => {
    setPendingAddAccount(true);
    setAddAccountError(null);
    addCurrentAccount()
      .then(added)
      .catch((err: unknown) => {
        setAddAccountError(errorText(err, t.app.failed.add));
        setAddStep((step) => step ?? "pick");
      })
      .finally(() => setPendingAddAccount(false));
  }, [added, t]);

  // The ONLY call site for `interactiveLogin`.
  const handleInteractiveLogin = useCallback(() => {
    setPendingInteractiveLogin(true);
    setInteractiveLoginError(null);
    setRenewing(null);
    setAddStep("wait");
    interactiveLogin()
      .then(added)
      .catch((err: unknown) => {
        // `null` means the user closed the window: not an error, so nothing is said.
        const message = describeInteractiveLoginError(err);
        if (message !== null) setInteractiveLoginError(message);
        setAddStep(message === null ? null : "pick");
      })
      .finally(() => setPendingInteractiveLogin(false));
  }, [added]);

  const handleRelogin = useCallback((accountNumber: number) => {
    setPendingReloginAccount(accountNumber);
    setReloginError(null);
    setRenewing(accountNumber);
    setAddStep("wait");
    reloginAccount(accountNumber)
      .then((result) => {
        setSnapshotOverride(result);
        setAddStep(null);
        const account = result.environments.flatMap((e) => e.accounts).find((a) => a.number === accountNumber);
        toast.show({ message: t.app.toast.signedIn(account ? displayName(account) : t.app.theAccount) });
      })
      .catch((err: unknown) => {
        const message = describeInteractiveLoginError(err);
        if (message !== null) setReloginError({ accountNumber, message });
        setAddStep(message === null ? null : "pick");
      })
      .finally(() => setPendingReloginAccount(null));
  }, [toast, t]);

  // The ONLY call site for `addToken`, reached from the token form's submit.
  const handleAddToken = useCallback(async (token: string, email?: string, alias?: string) => {
    setPendingAddToken(true);
    setAddTokenError(null);
    try {
      added(await addToken(token, email, alias));
    } catch (err) {
      setAddTokenError(errorText(err, t.app.failed.addToken));
      throw err; // lets the form know not to close itself
    } finally {
      setPendingAddToken(false);
    }
  }, [added, t]);

  // The ONLY call site for `setAccountEnabled`.
  const handleSetEnabled = useCallback((accountNumber: number, enabled: boolean) => {
    setPendingEnableAccount(accountNumber);
    setEnableError(null);
    setAccountEnabled(accountNumber, enabled)
      .then((result) => setSnapshotOverride(result))
      .catch((err: unknown) => setEnableError({ accountNumber, message: errorText(err, enabled ? t.app.failed.resume : t.app.failed.pause) }))
      .finally(() => setPendingEnableAccount(null));
  }, [t]);

  /** Resolves on success; whoever asked for the edit says what went wrong. */
  const runEdit = useCallback(async (edit: () => Promise<Snapshot>) => {
    setPendingEdit(true);
    try {
      setSnapshotOverride(await edit());
    } finally {
      setPendingEdit(false);
    }
  }, []);

  const handleLink = useCallback(
    (path: string, accountNumber: number | null) => runEdit(() => linkFolder(path, accountNumber)),
    [runEdit],
  );

  const handleRename = useCallback(
    (accountNumber: number, alias: string | null) => runEdit(() => setAccountAlias(accountNumber, alias)),
    [runEdit],
  );

  const handleColour = useCallback(
    (accountNumber: number, colour: number) => runEdit(() => setAccountColour(accountNumber, colour)),
    [runEdit],
  );

  const handleRemove = useCallback(
    async (accountNumber: number) => {
      const name = accountsNow.find((a) => a.number === accountNumber);
      await runEdit(() => removeAccount(accountNumber));
      setSheet(null);
      toast.show({ message: t.app.toast.removed(name ? displayName(name) : t.app.theAccount) });
    },
    [accountsNow, runEdit, toast, t],
  );

  /** Resolves to whether the new order was saved; a failure is said here. */
  const handleReorder = useCallback(
    (order: number[]) =>
      runEdit(() => reorderAccounts(order)).then(
        () => true,
        (err: unknown) => {
          toast.show({ message: errorText(err, t.app.failed.reorder) });
          return false;
        },
      ),
    [runEdit, toast, t],
  );
  const openOrder = useCallback(() => {
    setAtOrder(true);
    setScreen("settings");
  }, []);
  const arrivedAtOrder = useCallback(() => setAtOrder(false), []);

  // The ONLY call site for `wakeEnvironment` — it boots a Linux VM, so only an explicit click reaches it.
  const handleWake = useCallback((envId: string) => {
    setPendingWake(envId);
    setWakeError(null);
    wakeEnvironment(envId)
      .then((result) => setSnapshotOverride(result))
      .catch((err: unknown) => setWakeError({ envId, message: errorText(err, t.app.failed.wake) }))
      .finally(() => setPendingWake(null));
  }, [t]);

  const setAutoSwitch = useCallback(
    (enabled: boolean) => {
      setAutoSwitchError(null);
      settings.update({ autoSwitchEnabled: enabled }).catch((err: unknown) => {
        setAutoSwitchError(errorText(err, t.app.failed.change));
      });
    },
    [settings.update, t],
  );

  const setLanguage = useCallback(
    (language: LanguageSetting) => {
      settings.update({ language }).catch((err: unknown) => toast.show({ message: errorText(err, t.app.failed.change) }));
    },
    [settings.update, toast, t],
  );

  const openHistoryFor = useCallback((accountNumber: number) => {
    setSheet(null);
    setHistoryFocus((prev) => ({ accountNumber, nonce: (prev?.nonce ?? 0) + 1 }));
    setScreen("history");
  }, []);

  // ⌘K / Ctrl+K anywhere in the window.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen((open) => !open);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const openAdd = useCallback((step: AddStep = "pick") => {
    setRenewing(null);
    setAddAccountError(null);
    setInteractiveLoginError(null);
    setAddTokenError(null);
    setAddStep(step);
  }, []);

  const hold = useCallback(() => {
    settings
      .snooze(3600)
      .then(() => toast.show({ message: t.app.toast.staying(active ? displayName(active) : null) }))
      .catch(() => toast.show({ message: t.app.failed.stay }));
  }, [settings.snooze, toast, active, t]);
  const resume = useCallback(() => {
    settings.resume().catch(() => toast.show({ message: t.app.failed.autoOn }));
  }, [settings.resume, toast, t]);
  const retry = useCallback(() => {
    refreshSnapshot()
      .catch(() => toast.show({ message: t.app.failed.check }))
      .finally(() => void refresh());
  }, [refresh, toast, t]);

  const phaseKind = daemonPhase?.kind;
  const commands = useMemo<PaletteCommand[]>(() => {
    const { palette, nav } = t.app;
    const list: PaletteCommand[] = [];
    for (const account of accountsNow) {
      if (mutationInFlight || !canSwitchTo(account, prefs.countFable ?? false)) continue;
      list.push({
        id: `switch-${account.number}`,
        group: "switch",
        icon: "refresh",
        label: t.common.switchTo(displayName(account)),
        meta: amountText(account, prefs.countFable ?? false, prefs.displayMode ?? "used") ?? undefined,
        keywords: [account.email, account.organizationName ?? ""],
        run: () => handleUse(account.number),
      });
    }
    for (const item of NAV_ITEMS) {
      if (NEEDS_ACCOUNT.includes(item.id) && !hasAccounts) continue;
      list.push({ id: `go-${item.id}`, group: "go", icon: item.icon, label: palette.goTo(nav[item.id]), run: () => setScreen(item.id) });
    }
    if (accountsNow.length > 1) list.push({ id: "go-order", group: "go", icon: "order", label: palette.goTo(t.settings.order.title), run: openOrder });
    for (const account of accountsNow) {
      list.push({
        id: `details-${account.number}`,
        group: "go",
        icon: "more",
        label: palette.details(displayName(account)),
        run: () => {
          setScreen("home");
          setSheet(account.number);
        },
      });
    }
    const action = (id: string, icon: IconName, label: string, run: () => void) => list.push({ id, group: "action", icon, label, run });
    // With no account there is nothing to check and nobody to hold for.
    if (hasBackend() && hasAccounts) action("refresh", "refresh", palette.check, retry);
    if (phaseKind === "disabled") action("auto-on", "check", palette.autoOn, () => setAutoSwitch(true));
    else if (phaseKind === "paused") action("auto-resume", "check", t.common.resumeAuto, resume);
    else if (phaseKind && hasAccounts) {
      action("auto-hold", "check", palette.stay, hold);
      action("auto-off", "x", palette.autoOff, () => setAutoSwitch(false));
    }
    if (!mutationInFlight) {
      action("add-current", "pc", palette.addCurrent, handleAddAccount);
      action("add-signin", "plus", t.common.addAnAccount, handleInteractiveLogin);
      action("add-token", "key", palette.addKey, () => openAdd("key"));
    }
    action("theme-day", "sun", palette.light, () => theme.setTheme("day"));
    action("theme-night", "sun", palette.dark, () => theme.setTheme("night"));
    action("theme-system", "sun", palette.system, () => theme.setTheme("system"));
    action("quit", "x", t.common.quit, () => void quitApp().catch(() => {}));
    return list;
  }, [accountsNow, hasAccounts, mutationInFlight, prefs, handleUse, phaseKind, setAutoSwitch, hold, resume, retry, handleAddAccount, handleInteractiveLogin, openAdd, openOrder, theme, t]);

  // Any place reporting a Claude Code sign-in means there is one. `undefined`
  // is "couldn't tell" and must not read as "no".
  const environments = displaySnapshot?.environments ?? [];
  const loginPresent = environments.some((e) => e.hasCredentials === true)
    ? true
    : environments.length > 0 && environments.every((e) => e.hasCredentials === false)
      ? false
      : undefined;

  const currentLogin = useCurrentLogin(displaySnapshot, addStep);

  const errors = [switchError, enableError, reloginError].filter((e): e is RowError => e !== null);
  const sheetAccount = accountsNow.find((a) => a.number === sheet) ?? null;
  const renewingAccount = accountsNow.find((a) => a.number === renewing) ?? null;

  let content: ReactNode;
  if (screen === "settings") {
    content = (
      <SettingsScreen
        runtime={settings}
        theme={theme.theme}
        onThemeChange={theme.setTheme}
        themeError={theme.error}
        update={update}
        snapshot={displaySnapshot}
        outlook={outlook}
        onAutoSwitch={setAutoSwitch}
        locked={mutationInFlight}
        recoveryBlocked={recoveryBlocked}
        onWake={handleWake}
        pendingWake={pendingWake}
        wakeError={wakeError}
        onReorder={handleReorder}
        atOrder={atOrder}
        onAtOrder={arrivedAtOrder}
      />
    );
  } else if (!settled && !displaySnapshot && error === null) {
    content = <LoadingPane label={t.common.readingAccounts} />;
  } else if (!notConfigured && !displaySnapshot) {
    content = (
      <div className="top">
        <div>
          <h1>{t.common.cantLoad}</h1>
          <p>{errorText(error, t.app.wentWrong)}</p>
        </div>
        <div className="row">
          <button type="button" className="btn p" onClick={() => void refresh()}>
            {t.common.tryAgain}
          </button>
        </div>
      </div>
    );
  } else if (!hasAccounts || (guided && screen === "home")) {
    content = (
      <FirstRunScreen
        accounts={notConfigured ? [] : accountsNow}
        outlook={outlook}
        auto={prefs.autoSwitchEnabled}
        onAction={(action) => (action === "signIn" ? handleInteractiveLogin() : action === "addCurrent" ? handleAddAccount() : setAutoSwitch(true))}
        onUseKey={() => openAdd("key")}
        onDone={() => setGuided(false)}
        pending={pendingInteractiveLogin ? "signIn" : pendingAddAccount ? "addCurrent" : null}
        error={interactiveLoginError ?? addAccountError ?? autoSwitchError}
        loginPresent={loginPresent}
        currentLogin={currentLogin}
      />
    );
  } else if (screen === "folders") {
    content = <FoldersScreen accounts={accountsNow} locked={mutationInFlight} onLink={handleLink} hasWsl={environments.some((e) => e.kind === "wsl")} />;
  } else if (screen === "history" && displaySnapshot) {
    content = (
      <UsageScreen
        accounts={accountsNow}
        focus={historyFocus}
        refreshKey={displaySnapshot}
        threshold={prefs.threshold}
        onOpen={setSheet}
        onSetEnabled={handleSetEnabled}
        locked={mutationInFlight}
      />
    );
  } else {
    content = (
      <HomeScreen
        accounts={accountsNow}
        outlook={outlook}
        phase={daemonPhase}
        auto={prefs.autoSwitchEnabled}
        countFable={prefs.countFable ?? false}
        now={now}
        offline={offline}
        locked={mutationInFlight}
        switching={pendingAccount}
        signingIn={pendingReloginAccount}
        errors={errors}
        actions={{
          add: () => openAdd(),
          order: openOrder,
          open: setSheet,
          switchTo: handleUse,
          signIn: handleRelogin,
          restart: () => void restartApp().catch(() => toast.show({ message: t.app.failed.restart })),
          retry,
          stay: hold,
          autoOn: () => setAutoSwitch(true),
          resume,
        }}
      />
    );
  }

  const phaseLabel = daemonPhaseLabel(daemonPhase, prefs.strategy);
  const phaseUntil = daemonPhase?.kind === "paused" || daemonPhase?.kind === "cooldown" ? clockAt(Date.parse(daemonPhase.until), clockFormat) : null;

  return (
    <ClockFormatProvider value={clockFormat}>
      <DisplayModeProvider value={prefs.displayMode ?? "used"}>
        <div className={`win${offline ? " stale" : ""}`}>
          {displaySnapshot && !live && <SampleDataBanner />}
          {/* Settings, search and Quit stay in reach even with no account, or the app would be a trap. */}
          <nav className="nav" aria-label={t.app.nav.label}>
            {NAV_ITEMS.filter((item) => hasAccounts || !NEEDS_ACCOUNT.includes(item.id)).map((item) => (
              <button
                key={item.id}
                type="button"
                className="tab"
                aria-current={screen === item.id ? "page" : undefined}
                onClick={() => setScreen(item.id)}
              >
                <Icon name={item.icon} />
                {t.app.nav[item.id]}
                {item.id === "settings" && update.available && (
                  <span className="pill" title={update.status?.kind === "available" ? t.app.nav.updateReady(update.status.version) : undefined}>
                    {t.app.nav.update}
                  </span>
                )}
              </button>
            ))}
            <span className="sp" />
            <button type="button" className="btn q" onClick={() => setPaletteOpen(true)} aria-keyshortcuts="Control+K Meta+K">
              <Icon name="search" />
              <span className="m">{t.app.nav.search}</span>
              <span className="kbd" aria-hidden="true">
                {MOD_KEY} K
              </span>
            </button>
            <LanguageMenu value={prefs.language ?? "system"} disabled={settings.settings === null} onChange={setLanguage} />
            {hasAccounts && (
              <div className="nav-auto" data-tip={`${t.app.nav.autoTip}\n${phaseUntil ? t.app.nav.phaseUntil(phaseLabel, phaseUntil) : phaseLabel}`}>
                <span aria-hidden="true">{t.common.autoSwitch}</span>
                <span className="sr" role="status">
                  {phaseLabel}
                </span>
                <Toggle
                  checked={prefs.autoSwitchEnabled}
                  ariaLabel={t.common.autoSwitch}
                  disabled={recoveryBlocked || settings.settings === null}
                  onChange={setAutoSwitch}
                />
              </div>
            )}
          </nav>
          {autoSwitchError && (
            <p className="err nav-note" role="alert">
              {autoSwitchError}
            </p>
          )}
          <main className="main" key={screen}>
            {recoveryBlocked && screen !== "home" && <MainRecoveryBanner phase={daemonPhase} />}
            {content}
          </main>
        </div>

        <AccountSheet
          account={sheetAccount}
          accounts={accountsNow}
          now={now}
          countFable={prefs.countFable ?? false}
          locked={mutationInFlight}
          error={errors.find((e) => e.accountNumber === sheet)?.message ?? null}
          onClose={() => setSheet(null)}
          onSwitch={() => sheet !== null && handleUse(sheet)}
          onSignIn={() => {
            if (sheet === null) return;
            setSheet(null);
            handleRelogin(sheet);
          }}
          onSetEnabled={(enabled) => sheet !== null && handleSetEnabled(sheet, enabled)}
          onRename={(name) => (sheet === null ? Promise.resolve() : handleRename(sheet, name))}
          onColour={(colour) => (sheet === null ? Promise.resolve() : handleColour(sheet, colour))}
          onRemove={() => (sheet === null ? Promise.resolve() : handleRemove(sheet))}
          onMove={(direction) => sheet !== null && void handleReorder(moveInOrder(accountsNow, sheet, direction))}
          onHistory={() => sheet !== null && openHistoryFor(sheet)}
        />
        <AddAccountDialog
          step={addStep}
          renewing={renewingAccount ? displayName(renewingAccount) : null}
          loginPresent={loginPresent}
          currentLogin={currentLogin}
          pending={pendingAddAccount ? "current" : pendingAddToken ? "token" : null}
          error={renewing !== null ? (reloginError?.message ?? null) : addStep === "key" ? addTokenError : (interactiveLoginError ?? addAccountError)}
          onStep={setAddStep}
          onClose={() => setAddStep(null)}
          onSignIn={() => (renewing !== null ? handleRelogin(renewing) : handleInteractiveLogin())}
          onAddCurrent={handleAddAccount}
          onAddToken={handleAddToken}
        />
        {paletteOpen && (
          <Suspense fallback={null}>
            <CommandPalette open={paletteOpen} commands={commands} onClose={() => setPaletteOpen(false)} />
          </Suspense>
        )}
      </DisplayModeProvider>
    </ClockFormatProvider>
  );
}
