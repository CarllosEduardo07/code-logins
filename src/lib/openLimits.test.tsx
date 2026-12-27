import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { mainLimit, planLimits } from "@/lib/limits";
import { useOpenLimits } from "@/lib/openLimits";
import type { Account, Snapshot } from "@/types";

const NOW = Date.parse("2026-12-27T02:49:10Z");

const spent = {
  number: 1,
  email: "a@example.com",
  active: true,
  usageStatus: "stale",
  usage: {
    fiveHour: { pct: 100, resetsAt: "2026-12-27T02:50:00Z" },
    sevenDay: { pct: 89, resetsAt: "2026-12-30T23:00:00Z" },
    scoped: [{ name: "Fable", pct: 100, resetsAt: "2026-12-27T02:50:00Z" }],
  },
} as Account;

const snapshot: Snapshot = {
  schemaVersion: 1,
  environments: [{ id: "native", label: "Native", path: "", kind: "native", status: "live", accounts: [spent] }],
} as Snapshot;

const only = (held: Snapshot | null) => held!.environments[0].accounts[0];

describe("useOpenLimits", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(NOW);
  });
  afterEach(() => vi.useRealTimers());

  it("drops the figure of a limit once it refills, with no new reading", () => {
    const { result } = renderHook(() => useOpenLimits(snapshot));
    expect(mainLimit(only(result.current), false)).toMatchObject({ kind: "fiveHour", used: 100 });

    act(() => void vi.advanceTimersByTime(60_000));

    const limits = planLimits(only(result.current));
    expect(limits.map((l) => [l.kind, l.used])).toEqual([
      ["fiveHour", null],
      ["week", 89],
    ]);
    expect(mainLimit(only(result.current), false)).toMatchObject({ kind: "week", used: 89 });
  });

  it("keeps the same object while nothing refills, before and after", () => {
    const { result } = renderHook(() => useOpenLimits(snapshot));
    expect(result.current).toBe(snapshot);
    act(() => void vi.advanceTimersByTime(60_000));
    const after = result.current;
    act(() => void vi.advanceTimersByTime(120_000));
    expect(result.current).toBe(after);
  });

  it("leaves a limit with no known reset alone", () => {
    const undated = structuredClone(snapshot);
    undated.environments[0].accounts[0].usage = { fiveHour: { pct: 40 } };
    const { result } = renderHook(() => useOpenLimits(undated));
    act(() => void vi.advanceTimersByTime(3_600_000));
    expect(result.current).toBe(undated);
  });
});
