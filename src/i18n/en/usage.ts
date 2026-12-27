/** The Usage screen. */

export type Part = "night" | "morning" | "afternoon" | "evening";

const parts: Record<Part, string> = { night: "Night", morning: "Morning", afternoon: "Afternoon", evening: "Evening" };

export const usage = {
  reading: "Reading your history",
  range: "How far back",
  ranges: {
    "24h": { label: "24 hours", over: "Over the last 24 hours", ago: "24 hours ago" },
    "7d": { label: "7 days", over: "Over the last 7 days", ago: "7 days ago" },
    "30d": { label: "30 days", over: "Over the last 30 days", ago: "30 days ago" },
    /** Its axis starts at a date instead of an `ago`. */
    all: { label: "All", over: "Over everything recorded", ago: null as string | null },
  },

  didShare: (name: string, share: number) => `${name} did ${share}% of the work`,
  reached: (name: string, peak: number) => `${name} reached ${peak}% at most`,
  nothing: "Nothing recorded yet",
  nothingText: "Your use is written down from now on, so this fills in by itself.",
  notMuch: "Not much has happened yet",
  taller: (over: string) => `${over}. Taller means more of that account was used.`,

  tip: (name: string, peak: number | null) => `${name}: ${peak === null ? "not measured" : `${peak}% used`}`,
  average: "Average used",
  highest: "Highest",
  timesHit: "Times it hit the limit",
  highestOf: (peak: number) => `Highest ${peak}%`,
  noUsage: "No usage",
  noneInTime: "Nothing recorded in this time",
  hitTimes: (n: number) => `, hit the limit ${n} times`,
  hit: "Hit the limit",
  asChart: "Show the chart",
  asTable: "Show as a table",

  spentThisMonth: (name: string, amount: string) => `${name}: ${amount} this month`,
  noLimit: "No limit set.",
  left: (amount: string, of: string | null) => `${amount} left${of ? ` of ${of}` : ""}.`,
  estimated: "Estimated from this computer.",
  reported: "Reported by Claude.",
  seeSpending: "See spending",

  /** `name` is null for all accounts together. */
  whenMost: (name: string | null) => `When you use ${name ?? "Claude"} most`,
  busiest: (day: string, part: Part) => `Busiest on ${day} ${parts[part].toLowerCase()}s, over the last 2 weeks`,
  fillsIn: "This fills in after a few days of use.",
  parts,
  slot: (day: string, part: Part) => `${day} ${parts[part].toLowerCase()}`,
  notMeasured: "Not measured",
  share: (n: number) => `${n}% of your use`,

  hardlyUsed: (name: string) => `${name} is hardly used.`,
  idlePaused: "It is paused, so nothing moves to it.",
  neverAbove: (n: number) => `It never went above ${n}%.`,
  resumeIt: "Resume it",
  hitDays: (n: number) => `An account hit its limit on ${n === 1 ? "1 day" : `${n} days`} in the last 30.`,
  switchBefore: (threshold: number) => `Switching before ${threshold}% gives you fewer of those.`,
  sameHour: (n: number) => `${n} accounts reset within the same hour.`,
  sameHourText: "They all come back at once, and then you wait a long time. Pausing one for a while spreads them out.",
  spread: "Your accounts reset at different times.",
  spreadText: "That is good: one is usually ready.",

  detail: {
    title: (name: string) => `${name} in detail`,
    compare: "Compare with",
    nobody: "nobody",
    open: "Open its details",
    nothing: "Nothing recorded",
    noneInTime: "No usage recorded in this time.",
    summary: (average: number, peak: number) => `${average}% used on average, ${peak}% at most.`,
    checks: (n: number) => `${n} checks.`,
    days: (n: number) => `Measured on ${n} ${n === 1 ? "day" : "days"}.`,
    line: (threshold: number) => `The dotted line is ${threshold}%, where auto-switch moves on.`,
    beside: (name: string) => `Beside ${name}`,
    dashed: (name: string) => `The dashed line is ${name}.`,
    shortOnly: "Each limit on its own is kept for the shorter times. Pick 24 hours or 7 days to see them.",
  },
};
