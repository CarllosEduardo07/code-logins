import { afterEach, describe, expect, it } from "vitest";

import { setLanguage } from "@/i18n";
import { clockAt } from "@/lib/words";
import { shortDate, shortWeekday, weekday } from "@/lib/time";
import { amountInput, money, parseAmount } from "./money";

afterEach(() => setLanguage("system"));

/** `Intl` puts a no-break space after the sign. */
const plain = (text: string) => text.replace(/\u00a0/g, " ");

describe("an amount typed by hand", () => {
  it.each([
    // typed, in English, in Portuguese
    ["200", 200, 200],
    ["200,00", 200, 200],
    ["200.50", 200.5, 200.5],
    ["200,5", 200.5, 200.5],
    [".50", 0.5, 0.5],
    ["0", 0, 0],
    ["1.234,56", 1234.56, 1234.56],
    ["1,234.56", 1234.56, 1234.56],
    ["1.234.567,89", 1234567.89, 1234567.89],
    ["$1,234.56", 1234.56, 1234.56],
    ["US$ 1.234,56", 1234.56, 1234.56],
    // Three digits after the only sign: thousands in one language, a slip in the other.
    ["1.234", undefined, 1234],
    ["1,234", 1234, undefined],
    ["1.234.567", undefined, 1234567],
    ["1,234,567", 1234567, undefined],
    // No thousands start with a zero.
    ["0.500", undefined, undefined],
    ["0,500", undefined, undefined],
    // Not an amount in any language.
    ["1.234,567", undefined, undefined],
    ["12,34.56", undefined, undefined],
    ["1,234,56", undefined, undefined],
    ["1234,567", undefined, undefined],
    ["200.", undefined, undefined],
    ["-5", undefined, undefined],
    ["1e3", undefined, undefined],
    ["R$ 200", undefined, undefined],
    ["abc", undefined, undefined],
    ["", null, null],
    ["  ", null, null],
  ])("reads %j", (typed, english, portuguese) => {
    setLanguage("en");
    expect(parseAmount(typed)).toBe(english);
    setLanguage("pt-BR");
    expect(parseAmount(typed)).toBe(portuguese);
  });

  it.each(["en", "pt-BR"] as const)("reads back in %s what it shows for a saved amount", (language) => {
    setLanguage(language);
    for (const amount of [0, 5, 200, 200.5, 1234, 1234.56, 99999.99]) expect(parseAmount(amountInput(amount))).toBe(amount);
    expect(amountInput(null)).toBe("");
  });
});

describe("what the language changes", () => {
  it("writes dollars, always as US dollars", () => {
    setLanguage("en");
    expect(money(1234.56, "USD", 2)).toBe("$1,234.56");
    setLanguage("pt-BR");
    expect(plain(money(1234.56, "USD", 2))).toBe("US$ 1.234,56");
  });

  it("writes days in the language, without the full stop of a short form", () => {
    const thursday = new Date(2026, 0, 1, 16, 5);
    setLanguage("en");
    expect([shortDate(thursday), shortWeekday(thursday), weekday(thursday)]).toEqual(["Jan 1", "Thu", "Thursday"]);
    setLanguage("pt-BR");
    expect([shortDate(thursday), shortWeekday(thursday), weekday(thursday)]).toEqual(["1 de jan", "qui", "quinta"]);
  });

  it("keeps the user's 12 or 24 hours in either language", () => {
    const at = new Date(2026, 0, 1, 16, 5).getTime();
    setLanguage("pt-BR");
    expect(clockAt(at, "24h")).toBe("16:05");
    expect(clockAt(at, "12h")).toMatch(/^4:05\sPM$/);
    setLanguage("en");
    expect(clockAt(at, "24h")).toBe("16:05");
    expect(clockAt(at, "12h")).toMatch(/^4:05\sPM$/);
  });
});
