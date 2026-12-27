/** The one thing to know on Home, with the one thing to do beside it. Pure. */

import { messages } from "@/i18n";
import { handover, type Forecast } from "@/lib/forecast";
import { isEmpty, isPaused, leftPct, readingOf, signInOf } from "@/lib/limits";
import type { DisplayMode } from "@/lib/displayMode";
import type { ClockFormat } from "@/lib/time";
import { aboutClock, clockAt, dayOrTime, dollars, duration, shownPct } from "@/lib/words";
import { displayName, isApiAccount, type Account, type DaemonPhase } from "@/types";

export type HeadAction =
  | { do: "add" | "restart" | "retry" | "stay" | "autoOn" | "resume"; label: string; main?: boolean }
  | { do: "switch" | "use" | "signIn"; account: number; label: string; main?: boolean };

export interface Headline {
  title: string;
  text: string;
  actions: HeadAction[];
}

export interface HeadlineInput {
  accounts: Account[];
  forecast: Forecast;
  phase: DaemonPhase | undefined;
  auto: boolean;
  countFable: boolean;
  /** Numbers could not be read just now. */
  offline: boolean;
  /** Who "Switch" should offer first. */
  next: Account | null;
  now: number;
  clock: ClockFormat;
  mode: DisplayMode;
}

/** Why auto-switch moves on from an account. */
export type Standing = { kind: "credits" | "low" | "empty" } | { kind: "percent"; n: number; mode: DisplayMode };

/** "39% left" or "61% used", "$142 left", or null with no reading. */
export function amountText(account: Account, countFable: boolean, mode: DisplayMode): string | null {
  const r = readingOf(account, countFable);
  if (r.kind === "none") return null;
  const t = messages().common;
  if (r.kind === "plan") return t.percent(shownPct(r.limit.used, mode), mode);
  const { money } = r;
  return money.left === null ? t.moneySpent(dollars(money.spent, money.currency)) : t.moneyLeft(dollars(money.left, money.currency));
}

function standing(account: Account | undefined, countFable: boolean, mode: DisplayMode): Standing {
  const r = account ? readingOf(account, countFable) : null;
  if (r?.kind === "credits") return { kind: "credits" };
  if (r?.kind !== "plan") return { kind: "low" };
  if (isEmpty(r)) return { kind: "empty" };
  return { kind: "percent", n: shownPct(r.limit.used, mode), mode };
}

export function headline(input: HeadlineInput): Headline {
  const { accounts, forecast, phase, auto, countFable, offline, next, now, clock, mode } = input;
  const { common, headline: t } = messages();
  const ADD: HeadAction = { do: "add", label: common.addAccount };
  /** Sentences that apply, one after the other. */
  const join = (...sentences: Array<string | null | false>) => sentences.filter(Boolean).join(" ");
  const byNumber = new Map(accounts.map((a) => [a.number, a]));
  const nameOf = (n: number | null | undefined) => {
    const a = n == null ? undefined : byNumber.get(n);
    return a ? displayName(a) : common.anotherAccount;
  };
  const active = accounts.find((a) => a.active) ?? null;
  const { segments } = forecast;
  const horizon = segments[segments.length - 1]?.to ?? now;

  if (phase?.kind === "recoveryRequired") {
    return {
      title: common.halfway,
      text: common.halfwayText,
      actions: [{ do: "restart", label: t.restart, main: true }],
    };
  }

  if (phase?.kind === "warning") {
    const seconds = Math.max(0, Math.ceil((Date.parse(phase.deadline) - now) / 1000));
    return {
      title: t.moving(nameOf(phase.to), seconds),
      text: t.whyMoving(nameOf(phase.from), standing(byNumber.get(phase.from), countFable, mode)),
      actions: [
        { do: "stay", label: common.stay },
        { do: "switch", account: phase.to, label: common.switchNow, main: true },
      ],
    };
  }
  if (phase?.kind === "switching") {
    return { title: t.movingNow(nameOf(phase.to)), text: t.movingNowText, actions: [] };
  }

  if (offline) {
    const refused = active?.checksRefused ?? false;
    const read = dayOrTime(active?.usageFetchedAt, clock, now);
    return {
      title: refused ? t.limited : t.offline,
      text: join(read && t.numbersFrom(read), refused ? t.limitedText : t.offlineText),
      // Asking again sooner only makes the limit last longer.
      actions: refused ? [] : [{ do: "retry", label: common.tryAgain, main: true }],
    };
  }

  if (!active) {
    return {
      title: t.noneInUse,
      text: t.noneInUseText,
      actions: [ADD],
    };
  }

  const name = displayName(active);
  const reading = readingOf(active, countFable);
  const signIn = signInOf(active, now);

  if (signIn.kind === "ended") {
    return {
      title: common.signedOutName(name),
      text: t.signedOutText,
      actions: [{ do: "signIn", account: active.number, label: common.signIn, main: true }],
    };
  }

  if (signIn.kind === "mismatch") {
    return {
      title: common.claudeSomeoneElse,
      text: t.mismatchText(name),
      actions: next ? [ADD, { do: "switch", account: next.number, label: common.switchTo(displayName(next)), main: true }] : [ADD],
    };
  }

  const first = segments[0];
  if (first && first.account === null) {
    const until = first.to < horizon ? clockAt(first.to, clock) : null;
    const spare = accounts.find((a) => {
      const left = isPaused(a) && !a.active ? leftPct(readingOf(a, countFable)) : null;
      return left !== null && left > 0;
    });
    const refill = segments.find((s) => s.account !== null)?.account;
    if (spare) {
      return {
        title: t.accountsEmpty(until),
        text: join(
          t.pausedHas(displayName(spare), amountText(spare, countFable, "left") ?? ""),
          until && t.orWait(nameOf(refill), duration(first.to - now)),
        ),
        actions: [ADD, { do: "use", account: spare.number, label: t.use(displayName(spare)), main: true }],
      };
    }
    if (!auto && next && !isEmpty(readingOf(next, countFable))) {
      return {
        title: t.isEmpty(name),
        text: t.bestToMoveTo(displayName(next)),
        actions: [ADD, { do: "switch", account: next.number, label: common.switchTo(displayName(next)), main: true }],
      };
    }
    return {
      title: t.allEmpty(until),
      text: until
        ? join(t.resetsFirst(nameOf(refill), duration(first.to - now)), auto && refill !== active.number && t.willMoveYou)
        : t.noResetSoon,
      actions: [{ ...ADD, main: !until }],
    };
  }

  // Sign-ins that ended or are about to, the most urgent first. Paused accounts can wait.
  const due = accounts
    .filter((a) => !isPaused(a))
    .map((a) => ({ a, s: signInOf(a, now) }))
    .filter(({ s }) => s.kind === "ended" || s.kind === "ending")
    .sort((x, y) => (x.s.kind === "ending" ? x.s.days : -1) - (y.s.kind === "ending" ? y.s.days : -1))[0];
  if (due) {
    const who = displayName(due.a);
    const ended = due.s.kind === "ended";
    return {
      title: due.s.kind === "ending" ? t.signInEnds(who, due.s.days) : common.signedOutName(who),
      text: t.freshSignIn,
      actions: [{ do: "signIn", account: due.a.number, label: ended ? common.signIn : t.renewSignIn, main: true }],
    };
  }

  // The move is due: the strip below already starts with the next account.
  if (auto && first && first.account !== null && first.account !== active.number) {
    return {
      title: t.takesOver(nameOf(first.account)),
      text: isApiAccount(active) ? t.costsPerUse(name, nameOf(first.account)) : t.whyMoving(name, standing(active, countFable, mode)),
      actions: [ADD, { do: "stay", label: common.stay }],
    };
  }

  const paying = isApiAccount(active) || reading.kind === "credits";
  if (paying && next && readingOf(next, countFable).kind === "plan") {
    return {
      title: reading.kind === "credits" ? t.onCredits(name) : t.payingPerUse(name),
      text: t.partOfPlan(displayName(next), amountText(next, countFable, "left") ?? ""),
      actions: [{ do: "switch", account: next.number, label: common.switchTo(displayName(next)), main: true }],
    };
  }

  const onHold = phase?.kind === "paused" && t.autoPaused(clockAt(Date.parse(phase.until), clock));
  const hold: HeadAction[] = onHold ? [{ do: "resume", label: common.resumeAuto, main: true }] : [];
  const amount = amountText(active, countFable, mode);

  if (first && !first.sure) {
    return {
      title: t.youreOn(name, amount),
      text: join(t.unsure[forecast.unsure ?? "thin"], onHold),
      actions: auto || onHold ? [ADD, ...hold] : [ADD, { do: "autoOn", label: t.turnOnAuto, main: true }],
    };
  }

  const { gapAt } = forecast;
  const how = forecast.average && t.byAverage;
  if (auto) {
    if (gapAt !== null) {
      return {
        title: t.coveredUntil(aboutClock(gapAt, clock)),
        text: join(t.addToGoOn(accounts.some((a) => isPaused(a))), how, onHold),
        actions: [ADD, ...hold],
      };
    }
    const move = handover(forecast, active.number);
    const unsureFrom = segments.find((s) => !s.sure)?.from ?? null;
    const text =
      move !== null
        ? move.from - now < 5 * 60_000
          ? t.soTakesOver(name, standing(active, countFable, mode), nameOf(move.account))
          : t.carriesYou(name, aboutClock(move.from, clock), nameOf(move.account))
        : reading.kind === "money" && reading.money.left === null
          ? t.onlyCosts(name)
          : t.lastsThatLong(name);
    return {
      title: unsureFrom === null ? t.covered : t.coveredAtLeast(aboutClock(unsureFrom, clock)),
      text: join(text, how, onHold),
      actions: [ADD, ...hold],
    };
  }

  return {
    title: gapAt !== null ? t.runsOut(name, aboutClock(gapAt, clock)) : t.lasts(name),
    text: join(t.autoOff, next && t.bestToMoveTo(displayName(next)), how),
    actions: [ADD, { do: "autoOn", label: t.turnOnAuto, main: true }],
  };
}
