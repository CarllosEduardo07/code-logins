import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";

import { useT } from "@/i18n";
import { errorText } from "@/i18n/errors";
import { accountColour } from "@/lib/accountColour";
import { useClockFormat } from "@/lib/clockFormat";
import { weeklyPaceMark } from "@/lib/coverage";
import { useDisplayMode } from "@/lib/displayMode";
import { canSwitchTo, isCompanyPlan, isPaused, moneyOf, planLimits, signInOf, type PlanLimit } from "@/lib/limits";
import { ageOf, ageSeconds, dayOrTime, dollars, duration, refillTime, shownPct } from "@/lib/words";
import { displayName, isApiAccount, maskEmail, type Account } from "@/types";
import Avatar, { colourClass } from "../Avatar";
import Icon from "../Icon";
import Toggle from "../Toggle";
import Dialog from "../ui/Dialog";
import Spending from "./Spending";

const COLOURS = ["blue", "green", "purple", "pink", "grey"] as const;

interface AccountSheetProps {
  account: Account | null;
  accounts: Account[];
  now: number;
  countFable: boolean;
  locked: boolean;
  error: string | null;
  onClose: () => void;
  onSwitch: () => void;
  onSignIn: () => void;
  onSetEnabled: (enabled: boolean) => void;
  /** These three reject with whatever went wrong. */
  onRename: (name: string | null) => Promise<void>;
  onColour: (colour: number) => Promise<void>;
  onRemove: () => Promise<void>;
  onMove: (direction: -1 | 1) => void;
  onHistory: () => void;
}

/** Everything about one account, on the right edge. */
export default function AccountSheet(props: AccountSheetProps) {
  const t = useT();
  const { account, onClose } = props;
  return (
    <Dialog open={account !== null} onClose={onClose} label={account ? displayName(account) : t.common.account} variant="drawer">
      {account && <Sheet {...props} account={account} key={account.number} />}
    </Dialog>
  );
}

function Limit({ title, limit, foot, tick }: { title: string; limit: PlanLimit; foot: ReactNode; tick?: number | null }) {
  const t = useT();
  const mode = useDisplayMode();
  const { used } = limit;
  const tone = used === null ? "" : used >= 90 ? "r" : used >= 75 ? "w" : "";
  return (
    <div className="lim">
      <p>
        <b>{title}</b>
        <span>{used === null ? "–" : t.common.percent(shownPct(used, mode), mode)}</span>
      </p>
      <div className={`track${used === null ? " none" : ""}`}>
        {used !== null && <i className={tone} style={{ width: `${shownPct(used, mode)}%` }} />}
        {tick != null && <u style={{ left: `${mode === "left" ? 100 - tick : tick}%` }} data-tip={t.home.sheet.evenly} />}
      </div>
      <p className="s m">
        <span>{foot}</span>
      </p>
    </div>
  );
}

function Limits({ account, now }: { account: Account; now: number }) {
  const t = useT().home.sheet;
  const clock = useClockFormat();
  const limits = planLimits(account);
  if (limits.length === 0) return <p className="m">{t.noUsage}</p>;

  const week = account.usage?.sevenDay;
  const mark = weeklyPaceMark(account.usage, now);
  const foot = (l: PlanLimit): string => {
    if (l.used === null) return t.noNumber;
    const when = refillTime(l.resetsAt, clock, now);
    const wait = l.resetsAt ? Date.parse(l.resetsAt) - now : 0;
    if (l.kind === "fiveHour") {
      if (l.used === 0 && !when) return t.fiveHourUnused;
      return when ? t.resetsAt(when, wait > 0 ? duration(wait) : null) : "";
    }
    const refill = when ? `${when}. ` : "";
    if (l.kind === "model") return `${refill}${t.othersStillWork}`;
    if (week?.willLastToReset === false && week.projectedExhaustionAt) {
      return `${refill}${t.paceEmpty(dayOrTime(week.projectedExhaustionAt, clock, now))}`;
    }
    if (mark === null) return refill;
    const fast = week?.aheadOfPace ?? l.used > mark;
    return `${refill}${fast ? t.tooFast : t.goodPace}`;
  };
  const title = (l: PlanLimit) => (l.kind === "model" ? t.modelLimit(l.name) : t.limits[l.kind]);

  return (
    <>
      {limits.map((l) => (
        <Limit key={l.id} title={title(l)} limit={l} foot={foot(l)} tick={l.kind === "week" && l.used !== null ? mark : null} />
      ))}
      {!limits.some((l) => l.kind === "fiveHour") && <p className="s m">{t.noFiveHour}</p>}
    </>
  );
}

function Sheet(props: AccountSheetProps & { account: Account }) {
  const { account, accounts, now, countFable, locked } = props;
  const { common, home } = useT();
  const t = home.sheet;
  const name = displayName(account);
  const clock = useClockFormat();
  const [draft, setDraft] = useState(account.alias ?? "");
  const [removing, setRemoving] = useState(false);
  const [editError, setEditError] = useState<string | null>(null);
  const cancelled = useRef(false);
  const keep = useRef<HTMLButtonElement>(null);
  useEffect(() => setDraft(account.alias ?? ""), [account.alias]);
  useEffect(() => {
    if (removing) keep.current?.focus();
  }, [removing]);

  const api = isApiAccount(account);
  const company = isCompanyPlan(account);
  const money = moneyOf(account);
  const signIn = signInOf(account, now);
  const paused = isPaused(account);
  const place = accounts.findIndex((a) => a.number === account.number);
  const again = refillTime(money?.resetsAt, clock, now);
  const age = ageSeconds(account.usageFetchedAt, now) ?? account.usageAgeSeconds ?? null;

  const edit = (action: Promise<void>, fallback: string) => {
    setEditError(null);
    action.catch((e: unknown) => setEditError(errorText(e, fallback)));
  };
  const commitName = () => {
    if (cancelled.current) {
      cancelled.current = false;
      return;
    }
    const next = draft.trim();
    if (next !== (account.alias ?? "")) edit(props.onRename(next || null), home.failed.rename);
  };
  const onNameKey = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") e.currentTarget.blur();
    if (e.key === "Escape") {
      // Puts the old name back; the panel itself stays open.
      e.preventDefault();
      e.stopPropagation();
      cancelled.current = true;
      setDraft(account.alias ?? "");
      e.currentTarget.blur();
    }
  };
  const colour = accountColour(account);
  const pickColour = (e: KeyboardEvent<HTMLButtonElement>, index: number) => {
    const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (!step) return;
    e.preventDefault();
    const to = (index + step + COLOURS.length) % COLOURS.length;
    (e.currentTarget.parentElement?.children[to] as HTMLElement | undefined)?.focus();
    edit(props.onColour(to + 1), home.failed.colour);
  };

  const signInText =
    signIn.kind === "good"
      ? t.signInGood(signIn.days)
      : signIn.kind === "ending"
        ? t.signInEnding(signIn.days)
        : null;

  return (
    <div className={colourClass(account)}>
      <div className="sheet-head">
        <Avatar account={account} />
        <div>
          <h2>{name}</h2>
          <span className="s">
            {[maskEmail(account.email), account.isOrganization ? account.organizationName : null, api ? t.apiKey : null].filter(Boolean).join(", ")}
          </span>
        </div>
        <button type="button" className="ib" aria-label={common.close} onClick={props.onClose}>
          <Icon name="x" />
        </button>
      </div>

      <div className="sheet-body">
        {signIn.kind === "ended" && (
          <div>
            <h2>{t.ended}</h2>
            <p className="m" style={{ margin: "4px 0 12px" }}>
              {common.carriesOn}
            </p>
            <button type="button" className="btn p" disabled={locked} onClick={props.onSignIn}>
              {common.signIn}
            </button>
          </div>
        )}
        {signIn.kind === "mismatch" && (
          <div>
            <h2>{common.claudeSomeoneElse}</h2>
            <p className="m" style={{ marginTop: 4 }}>
              {t.mismatchText}
            </p>
          </div>
        )}
        {props.error && (
          <p className="note" role="alert">
            {props.error}
          </p>
        )}

        {api || company ? <Spending account={account} now={now} locked={locked} /> : signIn.kind !== "ended" && <Limits account={account} now={now} />}
        {!api && !company && money && (
          <div>
            <b>{t.credits}</b>
            <p className="s m">
              {t.creditsText(dollars(money.spent, money.currency), money.of !== null ? dollars(money.of, money.currency) : null)}
              {again ? ` ${t.startsAgain(again)}` : ""}
            </p>
          </div>
        )}
        <div className="row s m">
          <span>{age === null ? t.notChecked : common.time.updated(ageOf(age))}</span>
          <span className="sp" />
          <button type="button" className="link" onClick={props.onHistory}>
            {t.seeUsage}
          </button>
        </div>

        <div>
          {!api && signInText && (
            <div className="st">
              <div>
                <b>{t.signIn}</b>
                <p>{signInText}</p>
              </div>
              <button type="button" className={`btn${signIn.kind === "ending" ? " p" : ""}`} disabled={locked} onClick={props.onSignIn}>
                {t.signInAgain}
              </button>
            </div>
          )}
          <div className="st">
            <div>
              <b>{t.letAuto}</b>
              <p>
                {account.active
                  ? t.auto.inUse
                  : paused
                    ? t.auto.paused
                    : signIn.kind === "ended"
                      ? t.auto.ended
                    : api
                      ? t.auto.apiKey
                      : t.auto.on}
              </p>
            </div>
            <Toggle
              checked={!paused}
              ariaLabel={t.letAuto}
              disabled={locked || (account.active && !paused)}
              onChange={props.onSetEnabled}
            />
          </div>
        </div>

        <div>
          <div className="field">
            <label htmlFor="account-name">{t.nameAndColour}</label>
            <input
              id="account-name"
              type="text"
              maxLength={40}
              autoComplete="off"
              value={draft}
              placeholder={maskEmail(account.email)}
              disabled={locked}
              onChange={(e) => setDraft(e.target.value)}
              onBlur={commitName}
              onKeyDown={onNameKey}
            />
          </div>
          <div className="sw5" role="radiogroup" aria-label={t.colour} style={{ marginTop: 12 }}>
            {COLOURS.map((id, i) => (
              <button
                key={id}
                type="button"
                role="radio"
                className={`k${i + 1}`}
                aria-checked={colour === i + 1}
                aria-label={t.colours[id]}
                title={t.colours[id]}
                tabIndex={colour === i + 1 ? 0 : -1}
                aria-disabled={locked || undefined}
                onKeyDown={(e) => !locked && pickColour(e, i)}
                onClick={() => !locked && edit(props.onColour(i + 1), home.failed.colour)}
              />
            ))}
          </div>
          {editError && (
            <p className="err" role="alert" style={{ marginTop: 10 }}>
              {editError}
            </p>
          )}
        </div>

        {accounts.length > 1 && (
          <div className="row">
            <div>
              <b>{t.place}</b>
              <p className="s m" aria-live="polite">
                {t.placeOf(place + 1, accounts.length)}
              </p>
            </div>
            <span className="sp" />
            <button type="button" className="btn" disabled={locked || place <= 0} onClick={() => props.onMove(-1)}>
              {t.moveUp}
            </button>
            <button type="button" className="btn" disabled={locked || place === accounts.length - 1} onClick={() => props.onMove(1)}>
              {t.moveDown}
            </button>
          </div>
        )}

        {removing ? (
          <div>
            <b>{t.removeAsk(name)}</b>
            <p className="s m" style={{ margin: "3px 0 12px" }}>
              {t.removeText}
            </p>
            <div className="row">
              <button type="button" className="btn" ref={keep} onClick={() => setRemoving(false)}>
                {t.keep}
              </button>
              <button type="button" className="btn bad" disabled={locked} onClick={() => edit(props.onRemove(), home.failed.remove)}>
                {t.removeForGood}
              </button>
            </div>
          </div>
        ) : (
          <div className="row wrap">
            {!account.active && signIn.kind !== "ended" && (
              <button type="button" className="btn p" disabled={locked || !canSwitchTo(account, countFable)} onClick={props.onSwitch}>
                <span className="cut">{common.switchTo(name)}</span>
              </button>
            )}
            <span className="sp" />
            {account.active ? (
              <span className="s m">{t.switchFirst}</span>
            ) : (
              <button type="button" className="btn q bad" disabled={locked} onClick={() => setRemoving(true)}>
                {t.remove}
              </button>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
