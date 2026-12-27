/**
 * What a hover shows, 248 px wide: the account in use only, read-only. Its
 * small rings carry the big rings' shades, so it reads as the key to the tab.
 * While a switch counts down it opens by itself with the two answers to it.
 */

import Avatar from "@/components/notch/Avatar";
import WaterLoader from "@/components/WaterLoader";
import { Arc, ringColour } from "@/components/notch/Rings";
import type { NotchActions } from "@/components/notch/useNotchActions";
import type { NotchData } from "@/components/notch/useNotchData";
import { noticeFor } from "@/components/notch/notice";
import { useT } from "@/i18n";
import { accountColour } from "@/lib/accountColour";
import { ageText, bigLabel, bigText, DASH, describe, isMismatched, isSignedOut, isStale, moneyText, refillText, shown, type Face } from "@/lib/notchFace";
import { lastsText } from "@/lib/notchForecast";
import { refillTime } from "@/lib/words";
import { displayName, isApiAccount } from "@/types";

export interface QuickLookProps {
  data: NotchData;
  actions: NotchActions;
  secondsLeft: number | null;
  now: number;
  onExpand: () => void;
  onOpenAdd: () => void;
  onRetry: () => void;
  onSignIn: () => void;
}

function Reading({ index, left, fill, name, detail, value }: {
  index: number;
  left: number | null;
  fill: number | null;
  name: string;
  detail: string | null;
  value: string;
}) {
  return (
    <div className="nread" role="listitem">
      <svg width={22} height={22} viewBox="0 0 22 22" aria-hidden="true" focusable="false">
        <Arc centre={11} radius={9} width={3.4} fill={fill} colour={ringColour(index, left)} />
      </svg>
      <span className="grow">
        <b>{name}</b>
        {detail && <span className="sub">{detail}</span>}
      </span>
      <b>{value}</b>
    </div>
  );
}

/** `old`: the sign-in ended, so these are the last numbers seen and no refill can be promised. */
function Readings({ face, data, now, old }: { face: Face; data: NotchData; now: number; old: boolean }) {
  const { common, widget } = useT();
  const t = widget.look;
  const { money } = face;
  return (
    <div className={`nreads${old ? " is-stale" : ""}`} role="list">
      {face.limits.map((limit, index) => (
        <Reading
          key={`${limit.key}:${limit.label}`}
          index={index}
          left={limit.left}
          fill={limit.left === null ? null : shown(limit.left, data.mode)}
          name={limit.label}
          detail={old ? null : limit.left === null ? common.noUsage : refillText(limit.window, data.clock, now)}
          value={limit.left === null ? DASH : `${shown(limit.left, data.mode)}%`}
        />
      ))}
      {money && (
        <Reading
          index={0}
          left={money.left}
          fill={money.left}
          name={money.source === "credits" ? t.credits : money.prepaid ? t.prepaid : t.thisMonth}
          detail={
            money.of === null
              ? t.spentNoLimit(money.estimated)
              : t.leftOf(moneyText(money.of, money.currency), money.source !== "credits" && !money.prepaid ? refillTime(money.resetsAt, data.clock, now) : null)
          }
          value={moneyText(money.amount, money.currency)}
        />
      )}
    </div>
  );
}

export function Drain({ secondsLeft, total }: { secondsLeft: number; total: number }) {
  return (
    <div className="ndrain" aria-hidden="true">
      <i style={{ width: `${Math.min(100, (secondsLeft / Math.max(1, total, secondsLeft)) * 100)}%` }} />
    </div>
  );
}

export default function QuickLook({ data, actions, secondsLeft, now, onExpand, onOpenAdd, onRetry, onSignIn }: QuickLookProps) {
  const { common, widget } = useT();
  const t = widget.look;
  const { active, face, next } = data;
  if (data.state !== "ready" || !active || !face) {
    const [title, text, label, act] =
      data.state === "loading"
        ? [common.readingAccounts, widget.takesSeconds, null, onExpand]
        : data.state === "empty"
          ? [common.noAccounts, t.addText, common.open, onOpenAdd]
          : data.state === "failed"
            ? [common.cantLoad, widget.accountsSafe, common.tryAgain, onRetry]
            : [widget.noneInUse, t.pickOne, t.seeAll, onExpand];
    return (
      <div className="nlook" role={data.state === "loading" ? "status" : undefined}>
        {data.state === "loading" && <WaterLoader />}
        <b className="nhead">{title}</b>
        <p className="sub">{text}</p>
        {label && (
          <button type="button" className="nbtn" onClick={act}>
            {label}
          </button>
        )}
      </div>
    );
  }

  const kind = isApiAccount(active) ? widget.apiKey : face.money?.source === "enterprise" ? widget.company : null;
  const notice = noticeFor(data, now);
  const signedOut = isSignedOut(active) || isMismatched(active);
  const age = signedOut ? ageText(active) : null;
  const label = signedOut && face.by ? widget.big.lastSeen(face.by.kind === "limit" ? data.mode : null, age) : bigLabel(face, data.mode);
  const target = data.phase?.kind === "warning" ? data.phase.to : null;

  return (
    <div className={`nlook k${accountColour(active)}`} onClick={onExpand}>
      <div className="nrow">
        <Avatar account={active} small />
        <b className="cut" title={displayName(active)}>{displayName(active)}</b>
        {kind && <span className="npill at-end">{kind}</span>}
      </div>
      {actions.error && <p className="nerr" role="alert">{actions.error}</p>}
      {target !== null && secondsLeft !== null ? (
        <>
          <b className="nhead" role="status" aria-live="off">
            {t.takesOver(next ? displayName(next) : t.accountNumber(target), secondsLeft)}
          </b>
          <Drain secondsLeft={secondsLeft} total={data.graceSeconds} />
          <button
            type="button"
            className="nbtn p"
            disabled={actions.pending !== null}
            onClick={(event) => {
              event.stopPropagation();
              actions.switchTo(target);
            }}
          >
            {actions.pending !== null ? widget.switching : common.switchNow}
          </button>
          <button
            type="button"
            className="nbtn"
            onClick={(event) => {
              event.stopPropagation();
              actions.stay();
            }}
          >
            {common.stay}
          </button>
        </>
      ) : (
        <>
          <div className={data.outdated || isStale(active) || signedOut ? "is-stale" : undefined} aria-label={`${describe(active, face, data.mode)}${signedOut ? `, ${bigText(face, data.mode)} ${label}` : ""}`} role="img">
            <span className="nbig">{bigText(face, data.mode)}</span> {label}
          </div>
          {notice && (notice.title || notice.text) ? (
            <p className={`sub${notice.tone ? ` ${notice.tone}` : ""}`}>{notice.title ?? notice.text}</p>
          ) : (
            <p className="sub">
              {lastsText({
                account: active,
                face,
                samples: data.samples,
                pace: data,
                auto: data.auto,
                floor: data.floor,
                next: next ? displayName(next) : null,
                mode: data.mode,
                clock: data.clock,
                now,
              })}
            </p>
          )}
          {(face.limits.length > 0 || face.money) && <Readings face={face} data={data} now={now} old={signedOut} />}
          {signedOut && (
            <button
              type="button"
              className="nbtn p"
              onClick={(event) => {
                event.stopPropagation();
                onSignIn();
              }}
            >
              {common.signIn}
            </button>
          )}
          <button type="button" className="nbtn" onClick={onExpand}>
            {t.seeAll}
          </button>
        </>
      )}
    </div>
  );
}
