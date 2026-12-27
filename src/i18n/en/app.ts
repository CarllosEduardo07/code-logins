/** Around the screens: the nav bar, search, adding an account, the first run, notifications and updates. */

import { PRODUCT } from "@/lib/product";
import type { Settings } from "@/types";

const ends = (days: number) => (days <= 0 ? "ends today" : days === 1 ? "ends tomorrow" : `ends in ${days} days`);

const picks: Record<Settings["strategy"], string> = {
  "most-headroom": "Picks your least used account",
  "next-available": "Picks the first available in your list",
  "consume-first": "Picks the one that resets soonest",
};

export const app = {
  sample: "Sample data. These are not your real accounts or usage.",
  theAccount: "The account",
  wentWrong: "Something went wrong.",

  nav: {
    label: "Main",
    home: "Home",
    folders: "Folders",
    history: "Usage",
    settings: "Settings",
    update: "Update",
    updateReady: (version: string) => `Version ${version} is ready, under About`,
    search: "Search",
    language: "Language",
    autoTip: "Moves you to another account before this one runs out",
    phaseUntil: (phase: string, until: string) => `${phase} (until ${until})`,
  },

  /** What auto-switch is doing now, in a few words. */
  phase: {
    disabled: "Off. You choose when to switch.",
    paused: "Paused for now",
    cooldown: "Just switched, so it stays put for a while",
    warning: "About to switch",
    switching: "Switching now",
    exhausted: "Every account is empty",
    degraded: "Waiting for new numbers",
    recoveryRequired: "Needs a restart",
    monitoring: (strategy: Settings["strategy"]) => `On. ${picks[strategy]}.`,
    starting: "Starting up",
  },

  toast: {
    switched: (name: string) => `You're on ${name} now. Open chats follow on the next message.`,
    backTo: (name: string) => `Back to ${name}`,
    added: (name: string) => `Added ${name}.`,
    alreadyHere: (name: string) => `${name} was already here. Its saved sign-in is up to date now.`,
    accountAdded: "Account added.",
    signedIn: (name: string) => `${name} is signed in again.`,
    removed: (name: string) => `${name} is removed.`,
    staying: (name: string | null) => `Staying on ${name ?? "this account"} for 1 hour.`,
    dismiss: "Dismiss",
  },

  /** When something fails for no known reason. */
  failed: {
    switch: "Couldn't switch accounts.",
    add: "Couldn't add this account.",
    signIn: "Couldn't sign in to a new account.",
    addToken: "Couldn't add this token.",
    pause: "Couldn't pause this account.",
    resume: "Couldn't resume this account.",
    reorder: "Couldn't reorder accounts.",
    wake: "Couldn't wake it.",
    change: "Couldn't change that. Try again.",
    stay: "Couldn't stay on this account. Try again.",
    autoOn: "Couldn't turn it back on. Try again.",
    check: `Still can't reach Claude. ${PRODUCT} keeps trying.`,
    restart: `Couldn't restart. Quit ${PRODUCT} and open it again.`,
    theme: "Couldn't save theme.",
  },

  palette: {
    prompt: "Search or do something",
    nothing: "Nothing matches. Try an account name.",
    groups: { switch: "Switch to", go: "Go to", action: "Actions" },
    goTo: (screen: string) => `Go to ${screen}`,
    details: (name: string) => `${name}, details`,
    check: "Check the numbers again",
    autoOn: "Turn on auto-switch",
    autoOff: "Turn off auto-switch",
    stay: "Stay on this account for 1 hour",
    addCurrent: "Add the sign-in already on this computer",
    addKey: "Paste a key or token",
    light: "Light colours",
    dark: "Dark colours",
    system: "Same colours as my computer",
  },

  add: {
    withClaude: "Sign in with Claude",
    withClaudeText: "Opens a Claude window. The account you use now stays as it is.",
    current: "Use the sign-in already on this computer",
    signedInAs: (email: string, known: boolean) =>
      `Signed in as ${email}. ${known ? "Already in your list, this updates it." : "No new sign-in needed."}`,
    found: "Found in Claude Code. No new sign-in needed.",
    notSignedIn: "Claude Code isn't signed in here right now.",
    addsCurrent: "Adds the account Claude Code uses now.",
    key: "Paste a key or token",
    keyText: "For API keys and computers without a screen",
    finish: "Finish signing in in the window that just opened. This closes by itself when you're done.",
    waiting: "Waiting for the sign-in",
    changedMind: "Changed your mind? Close that window. Nothing is added and nothing is lost.",
    hide: "Hide this",
    tokenLabel: "Key or token",
    isApiKey: "This is an API key. You pay for what you use, so it shows dollars and has no 5-hour or weekly limit.",
    /** The part between backticks is a command, shown as code. */
    tokenText: "API keys show dollars. Tokens show what's left, like any other account. Make a token with `claude setup-token`.",
    name: "Name, if you like",
    nameHint: "Work",
    email: "Email, if you like",
    back: "Back",
    submit: "Add it",
  },

  firstRun: {
    welcome: "Never get stopped halfway",
    welcomeText: `Claude gives each account a 5-hour limit and a weekly limit. ${PRODUCT} shows what is left and moves you to another account before one runs out.`,
    oneLasts: (clock: string) => `One account lasts until about ${clock}`,
    firstIn: "Your first account is in",
    waitUntil: (clock: string) => `Then you would wait for the reset at ${clock}. A second account fills that gap.`,
    waitText: "When it runs out, you wait for it to reset. A second account fills that gap.",
    two: "Two accounts carry you further",
    twoText: "Auto-switch can change accounts for you, with a warning first.",
    done: "You're set",
    doneText: "It keeps watch from the edge of your screen. You can close this window.",
    stepDone: ", done",
    signInText: `Opens a Claude window. ${PRODUCT} never asks for your password.`,
    useCurrent: "Use the Claude sign-in on this computer",
    useThis: "Use this one",
    secondText: "Opens a Claude window to sign in",
    auto: "Auto-switch when one runs low",
    autoText: "You get a warning each time",
    turnOn: "Turn it on",
    why: `What does ${PRODUCT} do with my sign-in?`,
    whyKeeps:
      "It keeps a copy of each sign-in in its own folder on this computer. Switching puts the one you pick where Claude Code looks for it. It also adds one setting to Claude Code's settings file, so open chats keep going after a switch. You can turn that off in Settings.",
    whyAsks: "It asks Claude how much is left, and keeps each sign-in fresh so those numbers stay right. It never sees or sends your chats.",
    whySwitches: "It only switches by itself after you turn that on.",
    local: "Everything stays on this computer. No server.",
    another: "Sign in to another account",
    useKey: "Use a key instead",
    goHome: "Go to Home",
    skip: "Skip for now",
  },

  notify: {
    switched: (name: string) => `You're on ${name} now`,
    switchedText: (from: string) => `Switched from ${from}. Open chats follow on the next message.`,
    firstResets: (at: string | null) => (at ? `The first one resets at ${at}.` : "There is nothing to switch to until one resets."),
    signedOutText: `Nothing is lost. Open ${PRODUCT} and sign in again. It takes a minute.`,
    signInEnds: (name: string, days: number) => `${name}'s sign-in ${ends(days)}`,
    renewText: `Open ${PRODUCT} and renew it. It takes a minute.`,
    update: (version: string) => `${PRODUCT} ${version} is available`,
    updateText: "Open Settings, then About, to install it.",
  },

  update: {
    trust: "Your sign-ins stay on this computer. They are only handed to the official Claude Code app.",
    current: "You have the latest version.",
    unsupported: "Only the desktop app can check for updates.",
    cantCheck: (why: string) => `Couldn't check: ${why}`,
    ready: (version: string) => `Version ${version} is ready. ${PRODUCT} restarts once it is installed.`,
    installing: (percent: number | null) => `Installing${percent === null ? "" : `, ${percent}%`}. ${PRODUCT} restarts by itself.`,
    cantInstall: (why: string) => `Couldn't install: ${why}. You can download it from the "What's new" page instead.`,
    more: (n: number) => `And ${n} more, under "What's new".`,
    install: (version: string) => `Install ${version}`,
    checking: "Checking…",
    check: "Check for updates",
    blocked: {
      switching: "A switch is going on. Update when it is done.",
      warning: "A switch is about to happen. Let it finish, or turn off auto-switch first.",
      recoveryRequired: `A switch stopped halfway. Restart ${PRODUCT} first, then update.`,
    },
    why: {
      noManifest: "No release with update information was found. The newest published release may not carry an update manifest yet.",
      offline: "Couldn't reach the update server. Check your connection and try again.",
      signature: "The update was downloaded but its signature did not verify, so nothing was installed.",
      unknown: "The update check failed for an unknown reason.",
    },
  },
};
