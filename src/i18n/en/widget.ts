/** The widget on the screen edge and the tray panel. Words in `tab` have 58 px. */

import { PRODUCT } from "@/lib/product";
import type { When } from "@/lib/words";
import { common } from "./common";

type Mode = "used" | "left";

export const widget = {
  sample: "Sample data. These are not your real accounts.",
  noneInUse: "No account is in use",
  needsRestart: "Needs a restart",
  takesSeconds: "This takes a few seconds.",
  accountsSafe: "They are safe. Try again in a moment.",
  switching: "Switching",
  apiKey: "API key",
  company: "Company",

  tab: {
    waiting: "waiting",
    credits: "credits",
    spent: "spent",
    left: "left",
    add: "add",
    loading: "loading",
    retry: "retry",
    none: "none",
    restart: "restart",
    signIn: "sign in",
    inSeconds: (seconds: number) => `in ${seconds}s`,
    old: (age: string) => `${age} old`,
    /** Read aloud for the whole tab. */
    addFirst: `${PRODUCT}. No accounts yet. Open the app to add one.`,
    state: (words: string) => `${PRODUCT}. ${words}. Open`,
    switchingIn: (seconds: number) => `Switching in ${seconds} seconds`,
    runningLow: (accounts: string) => `Running low: ${accounts}`,
    open: "Open",
  },

  /** What follows the big number. */
  big: {
    creditsSpent: "of credits spent",
    creditsLeft: (of: string) => `of ${of} credits left`,
    spent: (estimated: boolean) => `spent this month, ${estimated ? "estimated" : "no limit"}`,
    left: (of: string, prepaid: boolean, estimated: boolean) => `left of ${of}${prepaid ? " prepaid" : " this month"}${estimated ? ", estimated" : ""}`,
    model: (name: string, mode: Mode) => `of ${name} ${mode} this week`,
    week: (mode: Mode) => `${mode} this week`,
    fiveHour: (mode: Mode) => `${mode} of the 5-hour limit`,
    /** For numbers from before the sign-in ended. `mode` is null for dollars. */
    lastSeen: (mode: Mode | null, age: string | null) => `${mode ? `${mode}, ` : ""}last\u00a0seen${age ? `\u00a0${age}\u00a0ago` : ""}`,
  },

  refill: {
    anyMinute: "Resets any minute",
    inTime: (countdown: string) => `in ${countdown}`,
  },

  signInEnds: {
    now: "Its sign-in needs renewing",
    withinDay: "Sign-in ends within a day",
    inDays: (n: number) => `Sign-in ends in ${common.time.days(n)}`,
  },

  /** The parts of the sentence a screen reader says for one account. */
  spoken: {
    inUse: "in use",
    signedOut: "signed out",
    wrongSignIn: "wrong sign-in",
    paused: "paused",
    noUsage: "no usage data yet",
    empty: "empty",
    low: "low",
    next: "next",
    updated: (age: string | null) => `updated ${age ?? "a while"} ago`,
  },

  lasts: {
    noUsage: "No usage data yet.",
    autoOff: "Auto-switch is off.",
    onCredits: (refill: string | null) => `Your plan is empty${refill ? ` until ${refill}` : ""}. You are paying with credits now.`,
    neverEnds: "No limit set, so it never runs out.",
    unknown: "Can't tell yet how long it lasts.",
    empty: (refill: string | null) => `Empty${refill ? ` until ${refill}` : ""}.`,
    full: "Full.",
    enough: (mode: Mode) => `${mode === "left" ? "Enough" : "Fine"} until it resets.`,
    takesOver: (next: string) => `${next} takes over now.`,
    almostEmpty: "Almost empty.",
    until: (at: When, next: string | null) => `Until ${common.time.when(at)}${next ? `, then ${next}` : ""}.`,
  },

  notice: {
    halfway: `A switch stopped halfway. ${common.halfwayText}`,
    switchingTo: (name: string) => `Switching to ${name}`,
    mismatchText: "Switch to the account you want and it is put right.",
    emptyUntil: (at: string) => `Empty until ${at}`,
    firstResets: (at: string) => `Every account is empty. The first one resets ${at}.`,
    noResetKnown: "No reset time is known yet.",
    mayBeOld: "These numbers may be old",
    limited: `Claude is limiting how often usage can be checked. ${PRODUCT} tries again by itself.`,
    noNumbers: `Claude sent no numbers this time. ${PRODUCT} keeps trying.`,
    offline: `Can't reach Claude right now. ${PRODUCT} keeps trying.`,
    staying: (until: string | null) => (until ? `Staying here until ${until}` : "Staying here for now"),
    startsAgain: "Auto-switch starts again after that.",
    startNow: "Start now",
    justSwitched: (until: string | null) => `Just switched. It stays here at least until ${until ?? "a little later"}.`,
  },

  look: {
    addText: "Add one and it shows up here.",
    pickOne: "Pick one to switch to.",
    seeAll: "See all accounts",
    takesOver: (name: string, seconds: number) => `${name} takes over ${seconds === 0 ? "now" : `in\u00a0${seconds}s`}`,
    accountNumber: (n: number) => `Account ${n}`,
    credits: "Credits",
    prepaid: "Prepaid",
    thisMonth: "This month",
    spentNoLimit: (estimated: boolean) => `Spent${estimated ? ", estimated" : ""}, no limit set`,
    leftOf: (of: string, until: string | null) => `Left of ${of}${until ? `, until ${until}` : ""}`,
  },

  row: {
    limited: "Claude is limiting checks",
    skipped: "Auto-switch skips it",
    creditsSpent: "Credits spent, plan is empty",
    creditsLeft: "Credits left, plan is empty",
    spentNote: (estimated: boolean) => `Spent, ${estimated ? "estimated" : "no limit"}`,
    leftOf: (of: string, prepaid: boolean) => `Left of ${of}${prepaid ? " prepaid" : ""}`,
    spent: "Spent",
    left: "Left",
    of: (of: string, until: string | null) => `of ${of}${until ? `, until ${until}` : ""}`,
    noLimitUntil: (until: string | null) => `No limit set${until ? `, until ${until}` : ""}`,
    wait: "Wait",
    pause: "Pause",
    resume: "Resume",
    pauseTip: "Make auto-switch skip this one",
    resumeTip: "Let auto-switch use this one again",
    openIn: `Open in ${PRODUCT}`,
  },

  panel: {
    addText: "Add your first account in the app.",
    movingTo: (name: string, seconds: number | null) => `Moving to ${name} ${seconds ? `in ${seconds}s` : "now"}`,
    whatIs: (mode: Mode) => (mode === "left" ? "What's left" : "What's used"),
    settings: "Settings",
    stayHere: "Stay here for 1 hour",
    hide: "Hide the widget, use the icon near the clock",
    check: "Check the numbers now",
    checkAgainIn: (seconds: number) => `Check again in ${seconds}s`,
    close: "Close (Esc)",
    otherAccounts: "Your other accounts",
    more: "More",
    evenly: "The mark is where you would be if you used it evenly",
  },

  grip: {
    label: "Widget position",
    at: (percent: number) => `${percent}% down the screen`,
    drag: "Drag to move up or down",
  },

  done: {
    checked: "Checked just now",
    newest: "These are the newest numbers",
    sample: "Sample data can't be checked",
  },

  failed: {
    busy: "Another program is using your accounts right now. Try again in a moment.",
    needsSignIn: "That account needs a fresh sign-in first.",
    switch: "Couldn't switch accounts.",
    change: "Couldn't change that account.",
    stay: "Couldn't stay on this account.",
    resume: "Couldn't resume auto-switch.",
    auto: "Couldn't change auto-switch.",
    hide: "Couldn't hide the widget.",
    check: "Couldn't check right now.",
  },
};
