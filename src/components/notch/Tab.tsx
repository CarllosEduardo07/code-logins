/** The notch at rest, 58 px wide: the account in use as rings, the others as small meters. */

import Rings from "@/components/notch/Rings";
import WaterLoader from "@/components/WaterLoader";
import { useT } from "@/i18n";
import { accountColour } from "@/lib/accountColour";
import {
  accountFace,
  ageText,
  DASH,
  describe,
  isMismatched,
  isPaused,
  isSignedOut,
  isStale,
  shown,
  tabText,
  toneFor,
  type DisplayMode,
  type Face,
} from "@/lib/notchFace";
import { METER_ROOM, slotAccounts } from "@/lib/notchSlots";
import { PRODUCT } from "@/lib/product";
import type { Account } from "@/types";

const NO_READING: Face = { limits: [], money: null, by: null, left: null };

export interface TabProps {
  accounts: Account[];
  active: Account | null;
  mode: DisplayMode;
  countFable: boolean;
  secondsLeft: number | null;
  needsRepair: boolean;
  state: "loading" | "empty" | "failed" | "ready";
  onExpand: () => void;
  onOpenAdd: () => void;
}

function Meter({ account, mode, countFable }: { account: Account; mode: DisplayMode; countFable: boolean }) {
  const face = accountFace(account, countFable);
  const broken = isSignedOut(account) || isMismatched(account);
  const fill = face.left === null ? null : face.by?.kind === "money" ? face.left : shown(face.left, mode);
  const kind = broken ? " x" : fill === null ? " none" : "";
  return (
    <span className={`nmeter k${accountColour(account)}${kind}${isPaused(account) ? " off" : ""}`}>
      {!broken && fill !== null && <i style={{ height: `${Math.max(fill, 6)}%` }} />}
    </span>
  );
}

export default function Tab({ accounts, active, mode, countFable, secondsLeft, needsRepair, state, onExpand, onOpenAdd }: TabProps) {
  const { common, widget } = useT();
  const t = widget.tab;
  if (state === "empty") {
    return (
      <button type="button" className="ntab k1" aria-label={t.addFirst} onClick={onOpenAdd}>
        <Rings face={NO_READING} mode={mode} />
        <b>+</b>
        <small>{t.add}</small>
      </button>
    );
  }
  if (state !== "ready" || !active) {
    const words = state === "loading" ? common.loading : state === "failed" ? common.cantLoad : widget.noneInUse;
    return (
      <button type="button" className="ntab k1" aria-label={t.state(words)} title={words} onClick={onExpand}>
        {state === "loading" && <span role="status" className="sr-only">{common.loading}</span>}
        {state === "loading" ? <WaterLoader size={48} /> : <Rings face={NO_READING} mode={mode} />}
        {state !== "loading" && <b>{state === "failed" ? "!" : DASH}</b>}
        <small>{state === "loading" ? t.loading : state === "failed" ? t.retry : t.none}</small>
      </button>
    );
  }

  const face = accountFace(active, countFable);
  const text = tabText(face, mode);
  const signedOut = isSignedOut(active) || isMismatched(active);
  const trouble = needsRepair || signedOut;
  const others = accounts.filter((account) => account.number !== active.number);
  // The last two meters' room goes to "+N" when not all of them fit.
  const { visible, overflow } = slotAccounts(others, null, others.length <= METER_ROOM ? METER_ROOM : METER_ROOM - 2);
  const urgent = others.filter((account) => toneFor(accountFace(account, countFable).left) !== "ok" && !isPaused(account));
  const age = isStale(active) ? ageText(active) : null;

  const label = [
    PRODUCT,
    needsRepair ? widget.needsRestart : "",
    describe(active, face, mode),
    secondsLeft !== null ? t.switchingIn(secondsLeft) : "",
    urgent.length ? t.runningLow(urgent.map((account) => describe(account, accountFace(account, countFable), mode)).join("; ")) : "",
    t.open,
  ]
    .filter(Boolean)
    .join(". ");

  return (
    <button
      type="button"
      className={`ntab k${accountColour(active)}${isStale(active) ? " is-stale" : ""}`}
      aria-label={label}
      onClick={onExpand}
    >
      <Rings face={signedOut ? NO_READING : face} mode={mode} />
      {trouble ? <b className="bad">!</b> : <b className={text.number.length > 4 ? "long" : undefined}>{text.number}</b>}
      {secondsLeft !== null ? (
        <small className="warn">{t.inSeconds(secondsLeft)}</small>
      ) : trouble ? (
        <small className="bad">{needsRepair ? t.restart : t.signIn}</small>
      ) : (
        <small>{text.label}</small>
      )}
      {age && <small className="old">{t.old(age)}</small>}
      {visible.length > 0 && (
        <span className="nmeters" aria-hidden="true">
          {visible.map((account) => (
            <Meter key={account.number} account={account} mode={mode} countFable={countFable} />
          ))}
          {overflow > 0 && <small>+{overflow}</small>}
        </span>
      )}
    </button>
  );
}
