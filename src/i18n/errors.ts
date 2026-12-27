import { IpcError } from "@/lib/api";
import { messages } from "./index";

/** The kinds whose `detail` says something the kind cannot. */
const DETAILED: ReadonlySet<string> = new Set(["credential", "prerequisiteMissing", "invalidInput", "internal"]);

/** What went wrong, in the user's language. `fallback` is for a failure that names no reason. */
export function errorText(error: unknown, fallback: string): string {
  const t = messages().common.errors;
  if (error instanceof IpcError) {
    const text = t.byKind[error.kind] ?? fallback;
    return error.detail && DETAILED.has(error.kind) ? t.withDetail(text, error.detail) : text;
  }
  return error instanceof Error && error.message ? t.unexpected(fallback, error.message) : fallback;
}
