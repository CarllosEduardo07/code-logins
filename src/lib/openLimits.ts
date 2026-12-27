/**
 * A limit's figure stops being true the moment the limit refills, and the next
 * reading can be minutes away. Until it arrives the limit shows no number:
 * "100% used" beside a limit that is full again sends people to another account
 * for nothing.
 */

import { useMemo } from "react";

import { useNow } from "@/lib/time";
import type { Account, Snapshot, Usage, UsageWindow } from "@/types";

const resetMs = (window: UsageWindow | undefined) => (window?.resetsAt ? Date.parse(window.resetsAt) : Number.NaN);

const windowsOf = (usage: Usage | undefined): (UsageWindow | undefined)[] =>
  usage ? [usage.fiveHour, usage.sevenDay, ...(usage.scoped ?? [])] : [];

const accountsOf = (snapshot: Snapshot | null) => snapshot?.environments.flatMap((e) => e.accounts) ?? [];

/** The latest refill that `now` is already past, or null. */
export function lastRefill(snapshot: Snapshot | null, now: number): number | null {
  const past = accountsOf(snapshot)
    .flatMap((a) => windowsOf(a.usage))
    .map(resetMs)
    .filter((at) => at <= now);
  return past.length ? Math.max(...past) : null;
}

function withoutRefilled(account: Account, now: number): Account {
  const { usage } = account;
  const refilled = (window: UsageWindow | undefined) => resetMs(window) <= now;
  if (!usage || !windowsOf(usage).some(refilled)) return account;
  const unread = new Set(usage.unread ?? []);
  if (refilled(usage.fiveHour)) unread.add("fiveHour");
  if (refilled(usage.sevenDay)) unread.add("sevenDay");
  return {
    ...account,
    usage: {
      ...usage,
      fiveHour: refilled(usage.fiveHour) ? undefined : usage.fiveHour,
      sevenDay: refilled(usage.sevenDay) ? undefined : usage.sevenDay,
      scoped: usage.scoped?.filter((window) => !refilled(window)),
      unread: [...unread],
    },
  };
}

/** `snapshot` with every limit that has refilled by `now` marked as not read. */
export function openLimits(snapshot: Snapshot, now: number): Snapshot {
  return {
    ...snapshot,
    environments: snapshot.environments.map((e) => ({ ...e, accounts: e.accounts.map((a) => withoutRefilled(a, now)) })),
  };
}

/** `openLimits` as time passes. The object changes only when a limit refills. */
export function useOpenLimits(snapshot: Snapshot | null): Snapshot | null {
  const refill = lastRefill(snapshot, useNow());
  return useMemo(() => (snapshot && refill !== null ? openLimits(snapshot, refill) : snapshot), [snapshot, refill]);
}
