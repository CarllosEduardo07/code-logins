/** What the notch and the tray panel can do. Every result comes back from the backend. */

import { useCallback, useEffect, useState } from "react";

import { messages, type Messages } from "@/i18n";
import { errorText } from "@/i18n/errors";
import { hasBackend, IpcError, refreshSnapshot, setAccountEnabled, switchAccount } from "@/lib/api";
import type { UseSettingsResult } from "@/lib/useSettings";
import type { UseSnapshotResult } from "@/lib/useSnapshot";

const STAY_SECONDS = 3600;

type Failure = Exclude<keyof Messages["widget"]["failed"], "busy" | "needsSignIn">;

function words(reason: unknown, failure: Failure): string {
  const t = messages().widget.failed;
  if (reason instanceof IpcError) {
    if (reason.isBusy) return t.busy;
    if (reason.isReloginRequired) return t.needsSignIn;
  }
  return errorText(reason, t[failure]);
}

export interface NotchActions {
  /** The account being switched to, paused or resumed right now. */
  pending: number | null;
  error: string | null;
  /** "Checked just now" and the like, shown as the title until checking is allowed again. */
  note: string | null;
  checking: boolean;
  /** Seconds until checking again is allowed, 0 when it is. */
  wait: number;
  switchTo: (account: number) => void;
  setPaused: (account: number, paused: boolean) => void;
  /** Hold automatic switching for an hour. */
  stay: () => void;
  resume: () => void;
  setAuto: (on: boolean) => void;
  hideNotch: () => void;
  check: () => void;
}

export function useNotchActions(settings: UseSettingsResult, snap: UseSnapshotResult): NotchActions {
  const [pending, setPending] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const [readyAt, setReadyAt] = useState<number | null>(null);
  const [now, setNow] = useState(Date.now);
  const { refresh } = snap;
  const { update, snooze, resume: resumeSwitching } = settings;

  useEffect(() => {
    if (readyAt === null) return;
    const timer = setInterval(() => {
      if (Date.now() >= readyAt) {
        setReadyAt(null);
        setNote(null);
      } else setNow(Date.now());
    }, 1000);
    return () => clearInterval(timer);
  }, [readyAt]);

  const run = useCallback((task: Promise<unknown>, failure: Failure) => {
    setError(null);
    return task.catch((reason: unknown) => setError(words(reason, failure)));
  }, []);

  const switchTo = useCallback(
    (account: number) => {
      setPending(account);
      void run(switchAccount(account).then(() => refresh()), "switch").finally(() => setPending(null));
    },
    [run, refresh],
  );
  const setPaused = useCallback(
    (account: number, paused: boolean) => {
      setPending(account);
      void run(setAccountEnabled(account, !paused).then(() => refresh()), "change").finally(() =>
        setPending(null),
      );
    },
    [run, refresh],
  );
  const stay = useCallback(() => void run(snooze(STAY_SECONDS), "stay"), [run, snooze]);
  const resume = useCallback(() => void run(resumeSwitching(), "resume"), [run, resumeSwitching]);
  const setAuto = useCallback(
    (on: boolean) => void run(update({ autoSwitchEnabled: on }), "auto"),
    [run, update],
  );
  const hideNotch = useCallback(() => void run(update({ notchEnabled: false }), "hide"), [run, update]);

  const check = useCallback(() => {
    if (!hasBackend()) {
      setNote(messages().widget.done.sample);
      return;
    }
    setChecking(true);
    setNote(null);
    void run(
      refreshSnapshot().then((result) => {
        setNow(Date.now());
        setReadyAt(Date.now() + result.retryAfterSeconds * 1000);
        // A refused check must not look like a check that found nothing new.
        setNote(messages().widget.done[result.refreshed ? "checked" : "newest"]);
      }),
      "check",
    ).finally(() => setChecking(false));
  }, [run]);

  const wait = readyAt === null ? 0 : Math.max(0, Math.ceil((readyAt - now) / 1000));
  return { pending, error, note, checking, wait, switchTo, setPaused, stay, resume, setAuto, hideNotch, check };
}
