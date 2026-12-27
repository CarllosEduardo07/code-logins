/** Settings, with About and the other places Claude Code is installed. */

import { PRODUCT } from "@/lib/product";
import type { Age, Os } from "@/lib/words";
import type { Settings } from "@/types";
import { common } from "./common";

type Strategy = Settings["strategy"];

/** 1st, 2nd, 3rd, 4th, 11th, 21st. */
const nth = (n: number) => `${n}${(n % 100 > 10 && n % 100 < 14 ? "" : ["", "st", "nd", "rd"][n % 10]) || "th"}`;

const rules: Record<Strategy, string> = {
  "most-headroom": "your least used account",
  "next-available": "the first available account in your list",
  "consume-first": "the account that resets soonest",
};

export const settings = {
  reading: "Reading your settings",
  sections: "Settings sections",
  section: { switching: "Auto-switch", alerts: "Alerts", screen: "On your screen", computer: "This computer", advanced: "Advanced", about: "About" },
  sample: "Sample settings. Outside the app, nothing here is saved.",
  cantSave: "Couldn't save that. Try again.",
  cantRead: "Couldn't read your saved settings.",
  sameAsComputer: "Same as my computer",

  /** `name` is null when no account's numbers are known. `minutes` is null for no warning. */
  rule: (name: string | null, threshold: number, strategy: Strategy, minutes: number | null) =>
    `When ${name ?? "an account"} reaches ${threshold}%, switch to ${rules[strategy]}${minutes === null ? "" : `, with a ${minutes}-minute warning`}.`,
  ruleOff: `${PRODUCT} only shows your numbers, and you choose when to switch.`,
  accountInUse: "The account in use",
  pace: {
    noUsage: (name: string) => `There is no usage data for ${name} yet.`,
    noLimit: (name: string) => `${name} has no limit to run into, so this starts with the next account.`,
    past: (name: string) => `${name} is already past that, so you would switch right away.`,
    unknown: "There isn't enough recent use to say when that would be.",
    at: (clock: string) => `At today's pace, that is about ${clock}.`,
    notSoon: "At today's pace, you will not reach that in the next 12 hours.",
  },
  nowUsed: (n: number) => `Now, ${n}% used`,
  thresholdLabel: "Switch when this much is used",
  switchAt: (n: number) => `Switch at ${n}%`,

  whichAccount: "Switch to which account?",
  strategies: {
    "most-headroom": { title: "Least used", text: "Best for long work" },
    "next-available": { title: "My order", text: "The first available in your list" },
    "consume-first": { title: "Resets soonest", text: "Uses up what would expire" },
  } satisfies Record<Strategy, { title: string; text: string }>,
  order: {
    title: "Order of your accounts",
    how: "Drag an account to its place, or use the ↑ and ↓ keys on its handle.",
    nth,
    move: (name: string, n: number, total: number) => `${name}, ${nth(n)} of ${total}. Press up or down to move it.`,
    moved: (name: string, n: number, total: number) => `${name} is now ${nth(n)} of ${total}`,
    followed: "When the account in use reaches the line, auto-switch goes to the first account here that still has something left.",
    whenOn: "This order counts once auto-switch is on.",
    ignored: (rule: string) => `The rule chosen now, “${rule}”, ignores this order.`,
    follow: "Use my order",
  },
  warnFirst: "Warn me first",
  grace: { "0": "No warning", "60": "1 minute", "300": "5 minutes" },
  stayFor: "Then stay on it for at least",
  stayForText: "Stops it hopping back and forth.",
  cooldown: { "300": "5 min", "900": "15 min", "3600": "1 hour" },
  fable: "I mostly use Fable",
  fableText: "Fable has its own weekly limit on some plans. Turn this on and an account also counts as low when its Fable part is low.",

  tellMe: "Tell me when",
  tellMeWhen: (title: string) => `Tell me when: ${title}`,
  alerts: {
    expiry: "A sign-in is about to end",
    expiryText: "A week before, on the last day, and if one ends early.",
    switch: "Auto-switch changed the account",
    switchText: "Not when you switch yourself.",
    exhausted: "Everything is empty",
    exhaustedText: "With the time the first one resets.",
    blocked: `Your computer is blocking messages from ${PRODUCT}. Allow them in its notification settings and these start working.`,
  },

  widget: "Widget on the screen edge",
  widgetText: `Drag the tab on the little screen to place it. When it is off, ${PRODUCT} is an icon near the clock.`,
  widgetUnsupported: `This desktop can't show the widget, so ${PRODUCT} is an icon near the clock.`,
  widgetFailed: `The widget couldn't be shown, so ${PRODUCT} is an icon near the clock for now.`,
  widgetPlace: "Widget position on the screen edge",
  widgetAt: (percent: number) => (percent < 2 ? "Top" : percent > 98 ? "Bottom" : `${percent}% down`),
  show: "Show me",
  shows: { left: "What's left", used: "What's used" },
  colours: "Colours",
  colour: { day: "Light", night: "Dark" },
  time: "Time",
  language: "Language",
  systemLanguage: "System",

  openAtSignIn: {
    mac: "Open when I sign in to this Mac",
    windows: "Open when I sign in to Windows",
    other: "Open when I sign in to this computer",
  } satisfies Record<Os, string>,
  keepChats: "Keep open chats going after a switch",
  keepChatsText: "Without this, Claude Code stops them to ask. That chat's history is then shared with the account you move to.",
  /** How "keep open chats going" landed in Claude Code's own settings file. */
  chats: {
    invalid: (path: string) => `Not changed: ${path} has a mistake in it, so it was left alone.`,
    unsupported: (path: string) => `Not changed: ${path} is written in a way ${PRODUCT} doesn't edit.`,
    failed: (path: string, why: string | null) => `Couldn't change ${path}${why ? `: ${why}` : "."}`,
    applied: (path: string) => `Set in ${path}`,
    userValue: "Left as you set it.",
    userValueOff: "Left as you set it (off).",
    busy: "Another change is going on. Look again in a moment.",
    notRemoved: "Couldn't take the setting out yet.",
    tooOld: (needed: string, have: string | null) => `This needs Claude Code ${needed} or newer.${have ? ` You have ${have}.` : ""}`,
    unknownVersion: "Couldn't tell which Claude Code version you have.",
  },
  updates: "Look for updates",
  updatesText: "Asks GitHub once a day and sends only your version number. Nothing is installed until you say so.",

  retention: "Keep detailed history for",
  retentionText: "Older days are kept as one line per day, so the long view stays.",
  retentionDays: { "7": "7 days", "14": "14 days", "30": "30 days", "90": "90 days" },
  claudePath: "Where Claude Code is",
  claudePathText: "Found by itself. Change it only if that is wrong.",
  using: (path: string) => `Using ${path}`,
  notFound: "Not found.",
  foundItself: "Found automatically",
  checks: "How often it checks",
  checksText:
    "About every 5 minutes, sooner when an account is nearly empty. Claude only allows about 30 checks an hour for each account.",
  store: "Where your sign-ins are kept",
  storeText: `In ${PRODUCT}' own folder, apart from every other tool. Switching puts the one you pick where Claude Code looks for it. The exact folders are under About.`,

  places: {
    title: "Other places Claude Code is installed",
    text: "Each has its own separate sign-in.",
    asleep: (lastSeen: Age | null) => `Asleep, so nothing is read there${lastSeen ? `. Last seen ${common.time.ago(lastSeen).toLowerCase()}` : ""}.`,
    ignored: "Claude Code isn't installed there.",
    signedOut: "Running, but Claude Code isn't signed in there.",
    managed: (accounts: number) => `${accounts === 1 ? "1 account" : `${accounts} accounts`}, managed here.`,
    signedIn: "Signed in there, with its own separate sign-in.",
    running: "Running.",
    waking: "Waking…",
    wake: "Wake and check",
  },

  about: {
    news: "What's new",
    report: "Report a problem",
    code: "See the code",
    licenses: "Licenses",
    quitText: "Quitting also stops the widget and auto-switch.",
    files: "Files and safety",
    signIns: "Your sign-ins",
    data: "Settings and history",
    log: "Log file",
    filesShort: "Files",
    reading: "Reading…",
    desktopOnly: "Only the desktop app can show where its files are.",
    safety: "Safety",
    safetyText:
      "The app isn't signed yet, so Windows and macOS warn about it when you first install it. Updates are signed, and each one is checked before it runs.",
    cantOpen: (url: string) => `Couldn't open ${url}. Copy it into your browser instead.`,
    cantQuit: `Couldn't quit ${PRODUCT}. Try again, or close it from your computer's task manager.`,
  },
};
