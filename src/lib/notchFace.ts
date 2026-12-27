/**
 * What the notch and the tray panel say about one account: its limits, its
 * money, and the one number that stops it first. Pure, no React.
 *
 * Unknown is `null` all the way through and is drawn as a dash, never as 0.
 */

import { messages } from "@/i18n";
import { isStale } from "@/lib/limits";
import { money as amountText } from "@/lib/money";
import { formatClock, shortDate, type ClockFormat } from "@/lib/time";
import { ageOf, refillTime } from "@/lib/words";
import { displayName, isApiAccount, type Account, type UsageWindow } from "@/types";

export { isStale };

export type Tone = "ok" | "warn" | "bad";
export type DisplayMode = "used" | "left";

const DAY_MS = 86_400_000;
/** A sign-in that ends within this many days asks to be renewed. */
export const RENEW_DAYS = 7;

/** What an unknown reading looks like. */
export const DASH = "–";

export interface Limit {
  key: "fiveHour" | "sevenDay" | "scoped";
  /** "5-hour", "Week" in the app's language, or the model's name, e.g. "Fable". */
  label: string;
  /** Percent left, 0..100, or null when the server sent no number. */
  left: number | null;
  window: UsageWindow | null;
}

export interface Money {
  /** What the big number says: dollars left when there is a limit, else dollars spent. */
  amount: number;
  /** The limit `amount` is left of, or null when nothing stops it. */
  of: number | null;
  /** Percent of the limit left, or null when there is no limit. */
  left: number | null;
  currency: string;
  resetsAt?: string;
  source: "apiKey" | "enterprise" | "credits";
  /** The limit is a prepaid balance, which does not refill each month. */
  prepaid: boolean;
  /** Counted from this computer's logs, not from a bill. */
  estimated: boolean;
}

const clampPct = (value: number) => Math.max(0, Math.min(100, value));

export function toneFor(left: number | null): Tone {
  if (left === null) return "ok";
  return left <= 10 ? "bad" : left <= 25 ? "warn" : "ok";
}

/** The number to show for `left` percent, in the user's "left or used" choice. */
export function shown(left: number, mode: DisplayMode): number {
  const used = Math.round(clampPct(100 - left));
  return mode === "left" ? 100 - used : used;
}

const isFable = (label: string) => /fable/i.test(label);

/** Every limit the account has, outer ring first: 5-hour, week, then Fable. */
export function accountLimits(account: Account): Limit[] {
  const { usage } = account;
  if (!usage || isApiAccount(account)) return [];
  const names = messages().common.limits;
  const unread = new Set(usage.unread ?? []);
  const limits: Limit[] = [];
  const add = (key: Limit["key"], label: string, window: UsageWindow | undefined, missing = false) => {
    if (!missing && window && Number.isFinite(window.pct)) limits.push({ key, label, left: clampPct(100 - window.pct), window });
    else if (window || missing) limits.push({ key, label, left: null, window: window ?? null });
  };
  add("fiveHour", names.fiveHour, usage.fiveHour, unread.has("fiveHour"));
  add("sevenDay", names.week, usage.sevenDay, unread.has("sevenDay"));
  const scoped = [...(usage.scoped ?? [])].sort((a, b) => Number(isFable(b.name)) - Number(isFable(a.name)));
  for (const window of scoped) add("scoped", window.name, window);
  return limits;
}

/** The limit that stops the account first. Fable counts only when asked. */
export function mainLimit(limits: readonly Limit[], countFable: boolean): Limit | null {
  const counted = limits.filter((l) => l.key !== "scoped" || countFable || !isFable(l.label));
  const known = (counted.length ? counted : limits).filter((l) => l.left !== null);
  return known.reduce<Limit | null>((low, l) => (low === null || (l.left ?? 0) < (low.left ?? 0) ? l : low), null);
}

/** The account's dollars, or null when it has none to show. */
export function accountMoney(account: Account): Money | null {
  if (isApiAccount(account)) {
    const b = account.billing;
    if (!b) return null;
    const base = { currency: "USD", source: "apiKey" as const, estimated: b.source === "estimate" };
    const limited: Money[] = [];
    if (b.monthlyLimitUsd != null && b.monthlyLimitUsd > 0) {
      const amount = Math.max(0, b.monthlyLimitUsd - b.monthToDateUsd);
      const left = clampPct((amount / b.monthlyLimitUsd) * 100);
      limited.push({ ...base, amount, of: b.monthlyLimitUsd, left, resetsAt: b.resetsAt, prepaid: false });
    }
    if (b.prepaidBalanceUsd != null && b.prepaidBalanceUsd > 0 && b.balanceLeftUsd != null) {
      const amount = Math.max(0, b.balanceLeftUsd);
      limited.push({ ...base, amount, of: b.prepaidBalanceUsd, left: clampPct((amount / b.prepaidBalanceUsd) * 100), prepaid: true });
    }
    // Whichever runs out first, like `creditUtilisation`.
    const first = limited.sort((x, y) => (x.left ?? 0) - (y.left ?? 0))[0];
    return first ?? { ...base, amount: b.monthToDateUsd, of: null, left: null, resetsAt: b.resetsAt, prepaid: false };
  }
  const usage = account.usage;
  if (!usage) return null;
  const source = accountLimits(account).length ? ("credits" as const) : ("enterprise" as const);
  if (usage.spend) {
    const { limit, used, currency, resetsAt, pct } = usage.spend;
    const left = clampPct(limit > 0 ? ((limit - used) / limit) * 100 : 100 - pct);
    return { amount: Math.max(0, limit - used), of: limit, left, currency, resetsAt, source, prepaid: false, estimated: false };
  }
  if (usage.openSpend) {
    const { used, currency, resetsAt } = usage.openSpend;
    return { amount: used, of: null, left: null, currency, resetsAt, source, prepaid: false, estimated: false };
  }
  return null;
}

export interface Face {
  limits: Limit[];
  money: Money | null;
  /** What the number is about, or null when there is no reading. */
  by: { kind: "limit"; limit: Limit } | { kind: "money"; money: Money } | null;
  /** Percent left of whatever stops it first; null for no limit or no reading. */
  left: number | null;
}

/** The one reading that speaks for the account. Credits take over once the plan is empty. */
export function accountFace(account: Account, countFable: boolean): Face {
  const limits = accountLimits(account);
  const money = accountMoney(account);
  const main = mainLimit(limits, countFable);
  const planEmpty = main !== null && (main.left ?? 0) <= 0;
  const onMoney = money !== null && (money.source !== "credits" || (planEmpty && (money.of === null || money.amount > 0)));
  if (onMoney) return { limits, money, by: { kind: "money", money }, left: money.left };
  if (main) return { limits, money, by: { kind: "limit", limit: main }, left: main.left };
  return { limits, money, by: null, left: null };
}

// ── words ───────────────────────────────────────────────────────────────────

/** "$142", "$13.60", or short enough for the tab: "$14", "$1.2k". */
export function moneyText(value: number, currency = "USD", short = false): string {
  const digits = short || value >= 100 || Number.isInteger(value) ? 0 : 2;
  const format = (n: number, places: number) => amountText(n, currency, places);
  if (short && value >= 1000) return `${format(value / 1000, value >= 9950 ? 0 : 1)}k`;
  if (short && value > 0 && value < 0.5) return `<${format(1, 0)}`;
  return format(value, digits);
}

/** The tab's number and the word under it. */
export function tabText(face: Face, mode: DisplayMode): { number: string; label: string } {
  const t = messages().widget.tab;
  if (!face.by) return { number: DASH, label: t.waiting };
  if (face.by.kind === "money") {
    const { amount, currency, of, source } = face.by.money;
    const label = source === "credits" ? t.credits : of === null ? t.spent : t.left;
    return { number: moneyText(amount, currency, true), label };
  }
  return { number: String(shown(face.by.limit.left ?? 0, mode)), label: face.by.limit.label };
}

/** The big number of the quick look and the panel: "39%", "$142" or a dash. */
export function bigText(face: Face, mode: DisplayMode): string {
  if (!face.by) return DASH;
  if (face.by.kind === "money") return moneyText(face.by.money.amount, face.by.money.currency);
  return `${shown(face.by.limit.left ?? 0, mode)}%`;
}

/** What follows the big number: "left until it refills", "left of $200 this month". */
export function bigLabel(face: Face, mode: DisplayMode): string {
  const { common, widget } = messages();
  const t = widget.big;
  if (!face.by) return common.noUsage;
  if (face.by.kind === "money") {
    const { of, currency, source, prepaid, estimated } = face.by.money;
    if (source === "credits") return of === null ? t.creditsSpent : t.creditsLeft(moneyText(of, currency));
    if (of === null) return t.spent(estimated);
    return t.left(moneyText(of, currency), prepaid, estimated);
  }
  const { key, label } = face.by.limit;
  if (key === "scoped") return t.model(label, mode);
  return key === "sevenDay" ? t.week(mode) : t.fiveHour(mode);
}

/** When it resets: "4:40 PM", "Dec 26, 1:30 PM", or null when unknown. */
export function refillText(window: UsageWindow | null, clock: ClockFormat, now: number): string | null {
  if (!window) return null;
  const when = refillTime(window.resetsAt, clock, now);
  if (when) return when;
  const { common, widget } = messages();
  if (window.resetsAt) return widget.refill.anyMinute;
  if (window.clock) return window.clock;
  if (window.countdown) return widget.refill.inTime(window.countdown);
  return window.pct === 0 ? common.startsWhenUsed : null;
}

/** A day, never a time: when a month's dollars start again. */
export function dayText(iso: string | undefined): string | null {
  const at = iso ? Date.parse(iso) : Number.NaN;
  if (!Number.isFinite(at)) return null;
  return shortDate(at);
}

export function clockText(at: number | string | null | undefined, clock: ClockFormat, now: number): string | null {
  if (at == null) return null;
  return formatClock(typeof at === "number" ? new Date(at).toISOString() : at, clock, now);
}

// ── states ──────────────────────────────────────────────────────────────────

export const isSignedOut = (account: Account) =>
  account.usageStatus === "reloginrequired" || account.usageStatus === "expired";
/** The saved sign-in belongs to a different account. */
export const isMismatched = (account: Account) => account.usageStatus === "foreigncredential";
export const isPaused = (account: Account) => account.usageStatus === "disabled";

/** "22 min", or null when the reading is fresh or its age is unknown. */
export function ageText(account: Account): string | null {
  const seconds = account.usageAgeSeconds;
  if (seconds == null || seconds < 60) return null;
  const t = messages().common.time;
  const { unit, n } = ageOf(seconds);
  return unit === "day" ? t.days(n) : unit === "hour" ? t.hours(n) : t.minutes(n);
}

/** "Sign-in ends in 3 days" from 7 days before, else null. An absent date says nothing. */
export function signInEndText(account: Account, now: number): string | null {
  const at = account.loginExpiresAt ? Date.parse(account.loginExpiresAt) : Number.NaN;
  if (!Number.isFinite(at) || isSignedOut(account)) return null;
  const days = Math.floor((at - now) / DAY_MS);
  if (days >= RENEW_DAYS) return null;
  const t = messages().widget.signInEnds;
  if (at <= now) return t.now;
  return days < 1 ? t.withinDay : t.inDays(days);
}

/** One spoken sentence per account: "Studio, in use, 39% left, 5-hour". */
export function describe(account: Account, face: Face, mode: DisplayMode): string {
  const t = messages().widget.spoken;
  const parts = [displayName(account)];
  if (account.active) parts.push(t.inUse);
  if (isSignedOut(account)) return [...parts, t.signedOut].join(", ");
  if (isMismatched(account)) return [...parts, t.wrongSignIn].join(", ");
  if (isPaused(account)) parts.push(t.paused);
  if (!face.by) return [...parts, t.noUsage].join(", ");
  parts.push(`${bigText(face, mode)} ${bigLabel(face, mode)}`);
  const tone = toneFor(face.left);
  if (tone !== "ok") parts.push(face.left !== null && face.left <= 0 ? t.empty : t.low);
  if (isStale(account)) parts.push(t.updated(ageText(account)));
  return parts.join(", ");
}
