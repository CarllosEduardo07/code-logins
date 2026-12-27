/** Home: the headline, the strip, the account in use, the other accounts, and the panel about one account. */

import { PRODUCT } from "@/lib/product";
import type { Standing } from "@/lib/headline";
import type { PlanLimit } from "@/lib/limits";
import type { When } from "@/lib/words";
import { common } from "./common";

type Mode = "used" | "left";

const standing = (name: string, s: Standing): string => {
  switch (s.kind) {
    case "credits":
      return `${name} is on paid credits`;
    case "low":
      return `${name} is almost empty`;
    case "empty":
      return `${name} is empty`;
    case "percent":
      return s.mode === "used" ? `${name} is ${s.n}% used` : `${name} has ${s.n}% left`;
  }
};

const ends = (days: number) => (days <= 0 ? "ends today" : days === 1 ? "ends tomorrow" : `ends in ${days} days`);

export const headline = {
  moving: (name: string, seconds: number) =>
    `Moving you to ${name} ${seconds > 90 ? `in ${Math.ceil(seconds / 60)} minutes` : seconds > 0 ? `in ${seconds} second${seconds === 1 ? "" : "s"}` : "now"}`,
  whyMoving: (name: string, s: Standing) => `${standing(name, s)}. Your open chats carry on.`,
  movingNow: (name: string) => `Moving you to ${name}`,
  movingNowText: "This takes a few seconds. Your open chats carry on.",
  limited: "Claude is limiting usage checks right now",
  limitedText: `${PRODUCT} tries again by itself, and auto-switch waits until it gets new ones.`,
  offline: "Can't reach Claude right now",
  offlineText: `${PRODUCT} keeps trying, and auto-switch waits until it gets new ones.`,
  numbersFrom: (at: When) => `These numbers are from ${common.time.when(at)}.`,
  noneInUse: "None of your accounts is in use",
  noneInUseText: "Claude Code is signed out, or signed in to an account that isn't here. Pick one below to use it.",
  signedOutText: "It is the account in use. Sign in again and it carries on. It takes a minute.",
  mismatchText: (name: string) =>
    `It should be on ${name}, but its sign-in belongs to a different account. Switch to the account you want and it is put right.`,
  restart: "Restart now",
  accountsEmpty: (until: string | null) => (until ? `Your accounts are empty until ${until}` : "Your accounts are empty"),
  pausedHas: (name: string, amount: string) => `${name} is paused but has ${amount}.`,
  orWait: (name: string, wait: string) => `Or wait: ${name} resets in ${wait}.`,
  use: (name: string) => `Use ${name}`,
  isEmpty: (name: string) => `${name} is empty`,
  bestToMoveTo: (name: string) => `${name} is the best one to move to.`,
  allEmpty: (until: string | null) => (until ? `Everything is empty until ${until}` : "Everything is empty for now"),
  resetsFirst: (name: string, wait: string) => `${name} resets first, in ${wait}.`,
  willMoveYou: "Auto-switch will move you there.",
  noResetSoon: "Nothing resets in the next 12 hours. Add an account to carry on.",
  signInEnds: (name: string, days: number) => `${name}'s sign-in ${ends(days)}`,
  freshSignIn: "Claude asks for a fresh sign-in every few weeks. It takes a minute.",
  renewSignIn: "Renew sign-in",
  takesOver: (name: string) => `${name} takes over now`,
  costsPerUse: (name: string, next: string) => `${name} costs money per use, and ${next} still has room in its plan.`,
  onCredits: (name: string) => `${name} is on paid credits now`,
  payingPerUse: (name: string) => `You're paying per use on ${name}`,
  partOfPlan: (name: string, amount: string) => `${name} still has ${amount}, and that is already part of its plan.`,
  autoPaused: (until: string) => `Auto-switch is paused until ${until}.`,
  unsure: {
    noReading: "Claude has not sent its usage yet, so there is no estimate.",
    idle: "You haven't used much in the last few hours, so there is no estimate. It comes back as you work.",
    credits: "Its plan is empty, so extra use is paid for from its credits.",
    thin: "There is too little use to say how long that lasts. The estimate appears after about 15 minutes of work.",
  },
  youreOn: (name: string, amount: string | null) => (amount ? `You're on ${name}, ${amount}` : `You're on ${name}`),
  turnOnAuto: "Turn on auto-switch",
  byAverage: "This estimate uses your average since the last reset.",
  coveredUntil: (clock: string) => `You're covered until about ${clock}`,
  addToGoOn: (hasPaused: boolean) => `Add an account${hasPaused ? " or resume a paused one" : ""} to keep going after that.`,
  soTakesOver: (name: string, s: Standing, next: string) => `${standing(name, s)}, so ${next} takes over now.`,
  carriesYou: (name: string, until: string, next: string) => `${name} carries you until about ${until}, then ${next} takes over.`,
  onlyCosts: (name: string) => `${name} has no limit. It only costs money.`,
  lastsThatLong: (name: string) => `${name} lasts that long by itself.`,
  covered: "You're covered for the next 12 hours",
  coveredAtLeast: (clock: string) => `You're covered until at least ${clock}`,
  runsOut: (name: string, clock: string) => `${name} runs out about ${clock}`,
  lasts: (name: string) => `${name} lasts the next 12 hours`,
  autoOff: "Auto-switch is off.",
};

export const home = {
  yourAccounts: "Your accounts",
  otherAccounts: "Your other accounts",
  order: { label: "Order", tip: "Choose which account is used 1st, 2nd and 3rd" },
  readingUse: "Reading your recent use…",
  lonely: "With one account, you wait each time it runs out. A second one fills that gap.",

  relay: {
    label: "Your next 12 hours",
    addToFill: "Add an account to fill this in",
    signedOut: "signed out",
    onCredits: "on paid credits",
    noUsage: "no usage data yet",
    tooLittle: (amount: string) => `${amount}, too little use to say how long`,
    lastsPast: (clock: string) => `lasts past ${clock}`,
    forNow: "for now",
    until: (clock: string) => `until about ${clock}`,
    span: (from: string, to: string) => `${from} to ${to}`,
    block: (name: string, from: string, until: string) => `${name}, from ${from}, ${until}`,
  },

  hero: {
    inUse: (name: string) => `${name}, in use now`,
    /** `age` is how old the numbers are, when that is worth saying. */
    status: (signedOut: boolean, age: string | null) => `${signedOut ? "Signed out" : "In use now"}${age ? `, updated ${age} ago` : ""}`,
    details: (name: string) => `${name}, details`,
    noUsage: "no usage data yet",
    plan: (limit: Pick<PlanLimit, "kind" | "name">, mode: Mode) =>
      limit.kind === "week"
        ? `${mode} this week`
        : limit.kind === "model"
          ? `${mode} of ${limit.name} this week`
          : mode === "left"
            ? "left of the 5-hour limit"
            : "of the 5-hour limit used",
    creditsSpent: "spent on credits, no limit",
    spent: "spent this month, no limit",
    creditsLeft: "of credits left, your plan is empty",
    creditLeft: "of credit left",
    leftOf: (limit: string) => `left of ${limit} this month`,
    limited: `Claude is limiting how often it can be asked. ${PRODUCT} tries again by itself.`,
    noChart: "The graph starts after the first check.",
  },

  chart: {
    full: "Full",
    limit: "Limit",
    now: (amount: string) => `Now ${amount}`,
    tag: (amount: string, old: boolean) => `${old ? "Last known" : "Now"}, ${amount}`,
    resets: (when: string) => `Resets ${when}`,
    started: (when: string) => `Started ${when}`,
    inWait: (wait: string) => `, in ${wait}`,
  },

  check: {
    now: "Check now",
    again: "Check the numbers again",
    last: (age: string) => `Check the numbers again. Last checked: ${age}`,
    waitFor: (seconds: number) => `You can check again in ${seconds} seconds`,
    stillLatest: "These were checked a moment ago, so they are still the latest.",
    failed: "Couldn't check right now.",
  },

  row: {
    signInEnds: (days: number) => `Sign-in ${ends(days)}`,
    forFolders: "Kept for its linked folders",
    skipped: "Auto-switch skips this one",
    limited: "Claude is limiting checks, trying again",
    payingAsYouGo: "Plan empty, paying as you go",
    creditsLeft: (amount: string) => `Plan empty, ${amount} of credits left`,
    spentThisMonth: "Spent this month, no limit",
    spentSoFar: "Spent so far, no limit set",
    whenOthersEmpty: "Used when the others are empty",
    leftOfCompany: (limit: string) => `Left of ${limit}, company plan`,
    limits: { fiveHour: "5-hour limit", week: "This week" },
    startsAgain: (when: string) => `Starts again ${when}`,
    spent: "spent",
    left: "left",
    linked: "Linked",
    details: ", details",
    signInTo: (name: string) => `Sign in to ${name}`,
    renewFor: (name: string) => `Renew sign-in for ${name}`,
    switching: "Switching…",
  },

  sheet: {
    apiKey: "API key",
    noUsage: "No usage data yet. The limits appear after the first check.",
    limits: { fiveHour: "5-hour limit", week: "Weekly limit" },
    modelLimit: (name: string) => `${name}, weekly`,
    evenly: "Where you would be if you used it evenly",
    noNumber: "Claude sent no number for this one yet.",
    fiveHourUnused: "Not used yet. The 5 hours start when you use it.",
    resetsAt: (when: string, wait: string | null) => (wait ? `${when}, in ${wait}.` : `${when}.`),
    othersStillWork: "When it is empty, other models still work.",
    paceEmpty: (at: When | null) => `At this pace it is empty ${at ? common.time.when(at) : "before then"}.`,
    tooFast: "Using it faster than the week allows.",
    goodPace: "On a good pace for the week.",
    noFiveHour: "This plan has no 5-hour limit.",
    signInGood: (days: number) => `Good for ${common.time.days(days)} more`,
    signInEnding: (days: number) => `It ${ends(days)}. Signing in again takes a minute.`,
    ended: "This sign-in has ended",
    mismatchText: "The sign-in Claude Code uses now belongs to a different account. Switch to the account you want and it is put right.",
    credits: "Paid credits",
    creditsText: (spent: string, of: string | null) =>
      `${spent} spent${of ? ` of ${of}` : " this month, no limit"}. They are only used when the plan is empty.`,
    startsAgain: (when: string) => `Starts again ${when}.`,
    notChecked: "Not checked yet",
    seeUsage: "See its usage",
    signIn: "Sign-in",
    signInAgain: "Sign in again",
    letAuto: "Let auto-switch use this account",
    auto: {
      inUse: "The account in use is always available.",
      paused: "Paused. Auto-switch skips it.",
      ended: "Auto-switch skips it until you sign in again.",
      apiKey: "Used only when the others are empty.",
      on: "Auto-switch can use it.",
    },
    nameAndColour: "Name and colour",
    colour: "Colour",
    colours: { blue: "Blue", green: "Green", purple: "Purple", pink: "Pink", grey: "Grey" },
    place: "Place in your list",
    placeOf: (n: number, total: number) => `Number ${n} of ${total}`,
    moveUp: "Move up",
    moveDown: "Move down",
    removeAsk: (name: string) => `Remove ${name}?`,
    removeText: `${PRODUCT} forgets this sign-in. The Claude account itself is not touched, and you can add it again later.`,
    keep: "Keep it",
    removeForGood: "Remove for good",
    remove: "Remove",
    switchFirst: "Switch to another account before removing it.",
  },

  /** When a change to an account fails for no known reason. */
  failed: {
    rename: "Couldn't rename this account.",
    colour: "Couldn't change the colour.",
    remove: "Couldn't remove this account.",
  },

  spending: {
    title: (amount: string, estimate: boolean) => `${estimate ? "About " : ""}${amount} spent this month`,
    noLimit: "No limit is set, so it never runs out.",
    creditLeft: (amount: string) => `${amount} of credit left.`,
    leftOfYours: (left: string, limit: string) => `${left} left of your ${limit} limit.`,
    leftOfCompany: (left: string, limit: string) => `${left} left of the ${limit} limit.`,
    companyLimit: "Your company sets this limit. There is no 5-hour or weekly limit here.",
    companyPays: "Your company pays for this one by use. There is no 5-hour or weekly limit here.",
    perDay: (total: string) => `Spending per day, ${total} in all`,
    today: "Today",
    recent: (today: string, week: string) => `Today ${today}. Last 7 days ${week}.`,
    mostOn: "Most of it went on",
    stopAfter: "Stop using it after, per month",
    noLimitHint: "No limit",
    bought: "Credit you have bought",
    notSet: "Not set",
    boughtText: "Claude doesn't share this number with apps. Copy it from the billing page of the Claude Console, and what you spend from then on is taken off.",
    typedOn: (day: string) => `You typed it on ${day}.`,
    save: "Save",
    saving: "Saving…",
    exact: "These numbers are exact",
    exactText: (hint: string | null) => `Read from your organisation's bill with the admin key${hint ? ` ending ${hint}` : ""}.`,
    estimates: "These numbers are estimates",
    noNumbers: "No numbers yet",
    estimatesText: (since: string | null) =>
      `Counted from Claude Code on this computer${since ? ` since ${since}` : ""}. Use before that, or on other computers, is not included. Add an admin key to see the exact bill.`,
    adminKey: "Admin key",
    adminKeyText: "You make it in the Claude Console, under Settings, Admin keys. It is only used to read your bill.",
    cancel: "Cancel",
    checking: "Checking…",
    saveKey: "Save key",
    removeKey: "Remove admin key",
    addKey: "Add admin key",
    checkAgain: "Check spending again",
    checked: (at: When) => `Spending checked ${common.time.when(at)}`,
    badAmount: "Type an amount like 50 or 200.00, or leave it empty for no limit.",
    cantSaveLimits: "Couldn't save the limits.",
    cantSaveKey: "Couldn't save the key.",
    cantRemoveKey: "Couldn't remove the key.",
    cantCheck: "Couldn't check the spending.",
  },
};
