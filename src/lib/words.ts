/** The plain words and number shapes the main window shares. */

import { messages } from "@/i18n";
import type { DisplayMode } from "@/lib/displayMode";
import { money } from "@/lib/money";
import { dateBeforeTime, formatClock, shortDate, weekday, type ClockFormat } from "@/lib/time";

/** A moment worked out but not yet worded, because each language joins it to a sentence its own way. */
export type When =
  | { kind: "time"; clock: string; about: boolean }
  /** `clock` is null when it is more than a day away, so only the day matters. */
  | { kind: "tomorrow"; clock: string | null }
  | { kind: "weekday"; day: string }
  | { kind: "date"; day: string };

/** How long ago something was. */
export interface Age {
  unit: "now" | "minute" | "hour" | "day";
  n: number;
}

export type Os = "mac" | "windows" | "other";

/** "$142", "$13.60": cents only when they say something. */
export function dollars(value: number, currency = "USD"): string {
  return money(value, currency, Math.abs(value) >= 100 || Number.isInteger(value) ? 0 : 2);
}

/** The whole number shown for a used percent, in the chosen wording. Never rounds a little left to 0. */
export function shownPct(used: number, mode: DisplayMode): number {
  const left = used >= 100 ? 0 : Math.max(1, Math.round(100 - used));
  return mode === "left" ? left : 100 - left;
}

/** Time of day alone, whatever day it falls on. */
export function clockAt(ms: number, fmt: ClockFormat): string {
  return (formatClock(new Date(ms).toISOString(), fmt, ms) ?? "").replace(/ /g, "\u00a0");
}

/** For a forecast: to the nearest 5 minutes, because it is never more exact than that. */
export const aboutClock = (ms: number, fmt: ClockFormat) => clockAt(Math.round(ms / 300_000) * 300_000, fmt);

/** The same as part of a sentence: "about 4:05 PM", "tomorrow 9:00 AM", "Monday". */
export function aboutWhen(ms: number, fmt: ClockFormat, now: number): When {
  return whenOf(Math.round(ms / 300_000) * 300_000, fmt, now, true);
}

/** "4:40 PM" today, "tomorrow 9:00 AM", "Monday" this week, "Jan 1" after that. */
export function dayOrTime(iso: string | undefined, fmt: ClockFormat, now: number): When | null {
  const ms = iso ? Date.parse(iso) : Number.NaN;
  return Number.isFinite(ms) ? whenOf(ms, fmt, now, false) : null;
}

function whenOf(ms: number, fmt: ClockFormat, now: number, about: boolean): When {
  const midnight = new Date(now).setHours(24, 0, 0, 0);
  if (ms < midnight) return { kind: "time", clock: clockAt(ms, fmt), about };
  if (ms < midnight + 86_400_000) return { kind: "tomorrow", clock: ms - now < 86_400_000 ? clockAt(ms, fmt) : null };
  if (ms - now < 6.5 * 86_400_000) return { kind: "weekday", day: weekday(ms) };
  return { kind: "date", day: shortDate(ms) };
}

/** Exactly when a limit refills: "4:40 PM" today, "Dec 26, 1:30 PM" after that. Null once past. Never splits across lines. */
export function refillTime(iso: string | undefined, fmt: ClockFormat, now: number): string | null {
  const ms = iso ? Date.parse(iso) : Number.NaN;
  if (!Number.isFinite(ms) || ms <= now) return null;
  const midnight = new Date(now);
  midnight.setHours(24, 0, 0, 0);
  const time = clockAt(ms, fmt);
  if (ms < midnight.getTime()) return time;
  return `${dateBeforeTime(ms)}, ${time}`.replace(/ /g, "\u00a0");
}

/** "Dec 19", in this computer's time zone. */
export const dayName = (ms: number) => shortDate(ms);

/** A month's restart, which is a UTC date: "Jan 1". */
export function monthDay(iso: string | undefined): string | null {
  const ms = iso ? Date.parse(iso) : Number.NaN;
  if (!Number.isFinite(ms)) return null;
  return shortDate(ms, undefined, "UTC");
}

/** "2 h 20 min", "12 min", "3 days". */
export function duration(ms: number): string {
  const t = messages().common.time;
  const min = Math.max(1, Math.round(ms / 60_000));
  if (min < 60) return t.minutes(min);
  const h = Math.floor(min / 60);
  if (h < 24) return min % 60 ? t.hoursMinutes(h, min % 60) : t.hours(h);
  return t.days(Math.round(h / 24));
}

export function ageOf(seconds: number): Age {
  if (seconds < 60) return { unit: "now", n: 0 };
  if (seconds < 3_600) return { unit: "minute", n: Math.round(seconds / 60) };
  if (seconds < 86_400) return { unit: "hour", n: Math.round(seconds / 3_600) };
  return { unit: "day", n: Math.round(seconds / 86_400) };
}

/** "Just now", "22 min ago", "3 h ago". */
export const ago = (seconds: number): string => messages().common.time.ago(ageOf(seconds));

/** For the computer's own name for itself, in "Open when I sign in to …". */
export const OS: Os = /Mac/i.test(navigator.userAgent) ? "mac" : /Windows/i.test(navigator.userAgent) ? "windows" : "other";
export const MOD_KEY = /Mac/i.test(navigator.userAgent) ? "⌘" : "Ctrl";

/** `useNow` ticks every 30 s, so a reading can be a few seconds "in the future". */
export const ageSeconds = (iso: string | undefined, now: number): number | null => {
  const ms = iso ? Date.parse(iso) : Number.NaN;
  return Number.isFinite(ms) ? Math.max(0, (now - ms) / 1000) : null;
};
