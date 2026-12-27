/** The Folders screen. */

const count = (n: number) => `${n} ${n === 1 ? "folder" : "folders"}`;

export const folders = {
  looking: "Looking for your folders",
  cantLook: "Can't look for your folders",
  cantLookText: "Something went wrong while reading Claude Code's chats.",
  cantLink: "Couldn't change that folder.",

  none: "No folders yet",
  noneText: "Use Claude Code in any folder and it shows up here by itself.",
  openIn: (n: number) => `Claude is open in ${count(n)}`,
  usedIn: (n: number) => `You use Claude in ${count(n)}`,
  /** Which account the folders use; `inUse` is null when nobody is signed in to one listed here. */
  found: (someLinked: boolean, inUse: string | null) =>
    `Found automatically on this computer. ${someLinked ? "The ones that aren't linked" : "They all"} use ${inUse ?? "the account that is signed in"}.`,

  yours: "Your folders",
  linked: "Linked",
  notLinked: "Not linked",
  shownOf: (shown: number, all: number) => `${shown} of ${all}`,
  cantCheck: "Couldn't check",
  checkNow: "Check now",
  again: (last: string) => `Look for folders again. Last checked: ${last}`,
  find: "Find a folder",
  noMatch: (query: string) => `No folder matches “${query}”.`,
  linkedNote: "Open a new terminal and start Claude in the folder. Chats that are already open keep the account they started with.",
  missing: (n: number) =>
    n === 1 ? "1 folder that isn't on this computer any more is left out." : `${n} folders that aren't on this computer any more are left out.`,
  wsl: "Folders inside WSL aren't listed.",

  columns: { name: "Folder", account: "Account", open: "Open now", chats: "Chats, 7 days", used: "Last used" },
  gone: ", not found: moved, renamed or deleted",
  copies: (n: number) => `, and ${n} ${n === 1 ? "git copy" : "git copies"}`,
  accountFor: (folder: string) => `Account for ${folder}`,
  inUse: (name: string | null) => (name ? `In use: ${name}` : "The account in use"),
  /** After an account's name, why it can't be picked. */
  apiKey: " (API key)",
  inUseNow: " (in use now)",
  unlink: "Unlink",
  unlinkFolder: (folder: string) => `Unlink ${folder}`,
  wait: "Wait",
  chats: (n: number) => `${n} ${n === 1 ? "chat" : "chats"}`,
  notKnown: "Not known",
};
