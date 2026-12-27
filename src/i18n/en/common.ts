/** Words that more than one screen uses, times, and what went wrong. */

import { PRODUCT } from "@/lib/product";
import type { Age, When } from "@/lib/words";

type Mode = "used" | "left";

const when = (w: When): string => {
  switch (w.kind) {
    case "time":
      return w.about ? `about ${w.clock}` : w.clock;
    case "tomorrow":
      return w.clock === null ? "tomorrow" : `tomorrow ${w.clock}`;
    case "weekday":
    case "date":
      return w.day;
  }
};

const days = (n: number) => (n === 1 ? "1 day" : `${n} days`);

const ago = (age: Age): string => {
  switch (age.unit) {
    case "now":
      return "just now";
    case "minute":
      return `${age.n} min ago`;
    case "hour":
      return `${age.n} h ago`;
    case "day":
      return `${days(age.n)} ago`;
  }
};

export const common = {
  mode: { used: "used", left: "left" },
  percent: (n: number, mode: Mode) => `${n}% ${mode}`,
  moneyLeft: (amount: string) => `${amount} left`,
  moneySpent: (amount: string) => `${amount} spent`,
  /** Short names, for rows and the widget's narrow tab. */
  limits: { fiveHour: "5-hour", week: "Week" },
  noUsage: "No usage data yet",
  notUsedYet: "Not used yet",
  startsWhenUsed: "Starts when you use it",

  account: "Account",
  anotherAccount: "another account",
  accountNumber: (n: number) => `account ${n}`,
  autoSwitch: "Auto-switch",
  switch: "Switch",
  switchTo: (name: string) => `Switch to ${name}`,
  switchNow: "Switch now",
  stay: "Stay for 1 hour",
  addAccount: "Add account",
  addAnAccount: "Add an account",
  addAnother: "Add another account",
  signIn: "Sign in",
  renew: "Renew",
  tryAgain: "Try again",
  close: "Close",
  open: `Open ${PRODUCT}`,
  quit: `Quit ${PRODUCT}`,
  resumeAuto: "Resume auto-switch",

  signedOut: "Signed out",
  signedOutName: (name: string) => `${name} is signed out`,
  signInEnded: "Its sign-in ended",
  someoneElse: "Signed in as someone else",
  claudeSomeoneElse: "Claude Code is signed in as someone else",
  wrongSignIn: "Wrong sign-in",
  carriesOn: "Nothing is lost. Sign in again and it carries on.",
  paused: "Paused",
  empty: "Empty",
  everythingEmpty: "Everything is empty",
  low: "Low",
  next: "Next",
  now: "Now",
  lastKnown: "Last known",
  inUseNow: "In use now",
  noAccounts: "No accounts yet",
  cantLoad: "Can't load your accounts",
  readingAccounts: "Reading your accounts",
  loading: "Loading",
  checking: "Checking",
  waiting: "Waiting…",
  adding: "Adding…",
  noCredit: "No credit left",
  noEstimate: "No estimate yet",
  fasterThanWeek: "Using it faster than the week allows",
  goodPace: "On a good pace for the week",
  halfway: "A switch stopped halfway",
  halfwayText: `Your accounts are safe. Restart ${PRODUCT} and it will finish the job.`,

  outcome: {
    emptyNow: (mode: Mode) => (mode === "left" ? "Empty now" : "At the limit now"),
    emptyAnyMinute: (mode: Mode) => (mode === "left" ? "Empty any minute" : "At the limit any minute"),
    emptyAt: (mode: Mode, at: When) => `${mode === "left" ? "Empty" : "At the limit"} ${when(at)}`,
    autoSwitchAt: (at: When) => `Auto-switch ${when(at)}`,
    lastsUntilReset: "Lasts until it resets",
    nothingLeft: "Nothing left",
    lastsTheMonth: "Lasts the month",
    byMonthEnd: (amount: string) => `About ${amount} by month end`,
    runsOutAbout: (day: string) => `Runs out about ${day}`,
  },

  time: {
    when,
    days,
    ago: (age: Age) => (age.unit === "now" ? "Just now" : ago(age)),
    updated: (age: Age) => `Updated ${ago(age)}`,
    /** `span` is a length of time, like "22 min". */
    updatedAgo: (span: string) => `Updated ${span} ago`,
    now: "now",
    minutes: (n: number) => `${n} min`,
    hours: (n: number) => `${n} h`,
    hoursMinutes: (h: number, min: number) => `${h} h ${min} min`,
  },

  errors: {
    /** What each kind of backend error means to the person reading it. */
    byKind: {
      notConfigured: "There are no accounts here yet.",
      unreachable: "Couldn't reach Claude. Check your connection and try again.",
      credential: "Something is wrong with a saved sign-in.",
      busy: "Another app is using your accounts right now. Try again in a moment.",
      cancelled: "Cancelled. Nothing was changed.",
      timedOut: "The sign-in took too long, so nothing was added. Try again when you're ready.",
      prerequisiteMissing: `Claude Code isn't installed, or ${PRODUCT} can't find it. Install it, then try again.`,
      noTerminalAvailable: "Couldn't open a sign-in window on this computer. Paste a key or token instead.",
      alreadyRegistered: "That account is already here, so there was nothing to add.",
      cannotDisableActive: "This is the account in use. Switch to another one before pausing it.",
      cannotRemoveActive: "This is the account in use. Switch to another one before removing it.",
      invalidInput: "That can't be used as it is.",
      reloginRequired: "This account needs a fresh sign-in first. Sign in to it, then switch.",
      recoveryRequired: `A switch stopped halfway. Restart ${PRODUCT} first.`,
      settingsConflict: "Your settings changed somewhere else at the same time. Try again.",
      internal: "Something went wrong.",
    },
    /** The backend's own reason is English already, so it says it best. */
    withDetail: (_text: string, detail: string) => detail,
    /** An error that did not come from the backend. */
    unexpected: (_fallback: string, message: string) => message,
  },
};
