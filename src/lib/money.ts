import { locale } from "@/i18n";

/** An amount in the app's language, with exactly `digits` decimals: "$1,234.56", "US$ 1.234,56". */
export function money(value: number, currency: string, digits: number): string {
  const language = locale();
  return new Intl.NumberFormat(language, {
    style: "currency",
    currency: currency || "USD",
    // A bare "$" reads as dollars in English; in Portuguese it has to say which.
    currencyDisplay: language === "pt-BR" ? "symbol" : "narrowSymbol",
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  }).format(value);
}

/** The sign between thousands, in the app's language. */
const thousands = () => (locale() === "pt-BR" ? "." : ",");

/** A saved amount as the user would type it: "200.5", "200,5". */
export function amountInput(value: number | null | undefined): string {
  if (value == null) return "";
  const text = String(Math.round(value * 100) / 100);
  return thousands() === "." ? text.replace(".", ",") : text;
}

/**
 * An amount typed by hand. `null` is an empty field, `undefined` is not an amount.
 *
 * "200,00" is two hundred in either language: one or two digits after the last
 * sign are always cents. Three digits after the only sign could be either
 * thousands or a slip, so that counts as thousands only when the sign is the
 * language's own, and is refused otherwise. A limit wrong by a factor of 1000
 * costs real money.
 */
export function parseAmount(text: string): number | null | undefined {
  const typed = text.replace(/US\$|\$|\s/gi, "");
  if (typed === "") return null;
  const [, whole = "", point, cents = ""] = /^(.*?)(?:([.,])(\d{1,2}))?$/.exec(typed) ?? [];
  const sign = /^[1-9]\d{0,2}(?:([.,])\d{3})(?:\1\d{3})*$/.exec(whole)?.[1];
  const plain = /^\d+$/.test(whole) || (whole === "" && point !== undefined);
  const grouped = sign !== undefined && (point === undefined ? sign === thousands() : sign !== point);
  if (!plain && !grouped) return undefined;
  return Number(`${whole.replace(/[.,]/g, "") || "0"}.${cents || "0"}`);
}
