import { vi } from "vitest";

/** Pretends the computer is set to these languages, in order of preference. Undone by `vi.restoreAllMocks()`. */
export function computerSpeaks(...languages: string[]) {
  vi.spyOn(navigator, "languages", "get").mockReturnValue(languages);
}

/** Words that give away English. None of them is also a Portuguese word. */
const ENGLISH =
  /\b(the|and|is|are|was|has|have|not|with|your|you|it|its|this|that|these|when|until|then|about|from|for|now|left|used|spent|empty|switch\w*|account\w*|settings?|week\w*|days?|hours?|minutes?|month|today|tomorrow|yesterday|resets?|signs?|signed|sign-in|open|close|add|check\w*|updated?|ago|next|low|paused?|resume|limits?|usage|credits?|history|folders?|search|show|hide|move|last\w*|more|colou?rs?|night|morning|afternoon|evening|mon|tue|wed|thu|fri|sat|sun|feb|apr|may|aug|sep|oct|dec)\b/gi;

const SPOKEN = ["aria-label", "aria-valuetext", "aria-description", "title", "placeholder", "alt"];

/** Everything the page says, on screen and to a screen reader. */
export function wordsOf(root: ParentNode): string[] {
  const said: string[] = [];
  const texts = document.createTreeWalker(root as Node, NodeFilter.SHOW_TEXT);
  while (texts.nextNode()) {
    const node = texts.currentNode;
    if (node.textContent?.trim() && !node.parentElement?.closest("style, script")) said.push(node.textContent.trim());
  }
  for (const name of SPOKEN) {
    for (const element of root.querySelectorAll(`[${name}]`)) said.push(element.getAttribute(name) ?? "");
  }
  return said;
}

/** The texts that still hold English, once `names` (accounts, folders, product names) are taken out. */
export function englishIn(root: ParentNode, names: readonly string[] = []): string[] {
  const longestFirst = [...names].filter(Boolean).sort((a, b) => b.length - a.length);
  return wordsOf(root).filter((text) => {
    const rest = longestFirst.reduce((left, name) => left.split(name).join(" "), text);
    return rest.search(ENGLISH) !== -1;
  });
}
