/**
 * The language of the whole app: what the user chose, what that comes to on
 * this computer, and the messages in it.
 *
 * Each window keeps its own copy, set by `useSettings` whenever the settings
 * change. Components read messages with `useT()`, which redraws them when the
 * language changes. Everything else calls `messages()` at the moment it needs
 * the words, so a language is never frozen into a constant.
 */

import { useSyncExternalStore } from "react";

import type { LanguageSetting } from "@/types";
import { en, type Messages } from "./en";
import { ptBR } from "./pt-BR";

export type { Messages };
export type Language = Exclude<LanguageSetting, "system">;

/** Each in its own words, so it can be found from any language. */
export const LANGUAGE_NAMES: Record<Language, string> = { en: "English", "pt-BR": "Português" };

const CATALOGUES: Record<Language, Messages> = { en, "pt-BR": ptBR };

/** The language of the last visit, so the first paint does not start in the wrong one. */
const CACHE_KEY = "code-logins:language";

const preferred = (): readonly string[] => navigator.languages ?? [];

/** What a setting comes to: "system", or anything this version does not know, follows the computer. */
export function resolveLanguage(setting: unknown, languages: readonly string[] = preferred()): Language {
  if (setting === "en" || setting === "pt-BR") return setting;
  return languages.some((tag) => /^pt\b/i.test(tag)) ? "pt-BR" : "en";
}

function cached(): string | null {
  try {
    return localStorage.getItem(CACHE_KEY);
  } catch {
    return null;
  }
}

let setting: unknown = "system";
let current: Language = resolveLanguage(cached());
const listeners = new Set<() => void>();

function apply(next: Language): void {
  document.documentElement.lang = next;
  if (next === current) return;
  current = next;
  for (const notify of listeners) notify();
}

apply(current);
window.addEventListener("languagechange", () => apply(resolveLanguage(setting)));

/** Takes the setting as saved. A missing value reads as "system". */
export function setLanguage(next: LanguageSetting | undefined): void {
  setting = next;
  const language = resolveLanguage(next);
  apply(language);
  try {
    localStorage.setItem(CACHE_KEY, language);
  } catch {
    // Only the first paint next time depends on it.
  }
}

export const getLanguage = (): Language => current;

/** For `Intl`: English keeps the computer's own kind of English, so dates keep their order. */
export function locale(): string {
  if (current === "pt-BR") return "pt-BR";
  return preferred().find((tag) => /^en\b/i.test(tag)) ?? "en-US";
}

/** The messages in the language of this moment, for code outside React. */
export const messages = (): Messages => CATALOGUES[current];

const subscribe = (notify: () => void) => {
  listeners.add(notify);
  return () => {
    listeners.delete(notify);
  };
};

/** The messages for a component, which redraws when the language changes. */
export const useT = (): Messages => useSyncExternalStore(subscribe, messages);
