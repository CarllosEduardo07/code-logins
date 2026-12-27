/** The one thing to know right now, in plain words, with the one thing to do about it. */

import type { NotchData } from "@/components/notch/useNotchData";
import { messages } from "@/i18n";
import { isOutdated } from "@/lib/limits";
import { ageText, clockText, isMismatched, isSignedOut, signInEndText } from "@/lib/notchFace";
import { refillTime } from "@/lib/words";
import { displayName } from "@/types";

export interface Notice {
  /** Replaces "What's left" at the top. Null keeps it. */
  title: string | null;
  text?: string;
  /** The exact reason, for whoever helps fix it. */
  detail?: string;
  action?: { label: string; does: "open" | "check" | "resume" };
  tone?: "warn" | "bad";
}

export function noticeFor(data: NotchData, now: number): Notice | null {
  const { common, widget } = messages();
  const t = widget.notice;
  const { phase, active, accounts, clock, outdated } = data;
  const nameOf = (number: number) => {
    const account = accounts.find((a) => a.number === number);
    return account ? displayName(account) : common.accountNumber(number);
  };

  if (phase?.kind === "recoveryRequired") {
    return {
      title: widget.needsRestart,
      text: t.halfway,
      detail: phase.detail,
      action: { label: common.open, does: "open" },
      tone: "bad",
    };
  }
  if (phase?.kind === "switching") return { title: t.switchingTo(nameOf(phase.to)) };
  if (active && isMismatched(active)) {
    return {
      title: common.claudeSomeoneElse,
      text: t.mismatchText,
      tone: "bad",
    };
  }
  if (active && isSignedOut(active)) {
    return {
      title: common.signedOutName(displayName(active)),
      text: common.carriesOn,
      action: { label: common.signIn, does: "open" },
      tone: "bad",
    };
  }
  if (phase?.kind === "exhausted") {
    const at = refillTime(phase.earliestReset ?? undefined, clock, now);
    return at
      ? { title: t.emptyUntil(at), text: t.firstResets(at) }
      : { title: common.everythingEmpty, text: t.noResetKnown };
  }
  // Numbers a few minutes old are still good, so a missed check is not worth a warning yet.
  if (outdated || (active ? isOutdated(active) : phase?.kind === "degraded")) {
    const age = active ? ageText(active) : null;
    return {
      title: age ? common.time.updatedAgo(age) : outdated ? t.mayBeOld : common.noUsage,
      text: active?.checksRefused
        ? t.limited
        : phase?.kind === "degraded" && phase.reason === "usageUnknown"
          ? t.noNumbers
          : t.offline,
      // Asking again sooner only makes the limit last longer.
      action: active?.checksRefused ? undefined : { label: common.tryAgain, does: "check" },
      tone: "warn",
    };
  }
  const ending = active ? signInEndText(active, now) : null;
  if (ending) return { title: null, text: `${ending}.`, action: { label: common.renew, does: "open" }, tone: "warn" };
  if (phase?.kind === "paused") {
    return {
      title: t.staying(clockText(phase.until, clock, now)),
      text: t.startsAgain,
      action: { label: t.startNow, does: "resume" },
    };
  }
  if (phase?.kind === "cooldown") return { title: null, text: t.justSwitched(clockText(phase.until, clock, now)) };
  return null;
}
