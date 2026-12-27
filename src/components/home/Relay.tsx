import { useT } from "@/i18n";
import { useClockFormat } from "@/lib/clockFormat";
import { useDisplayMode } from "@/lib/displayMode";
import type { Forecast, ForecastSegment } from "@/lib/forecast";
import { amountText } from "@/lib/headline";
import { signInOf } from "@/lib/limits";
import { aboutClock, clockAt } from "@/lib/words";
import { FORECAST_HOURS } from "@/lib/useForecast";
import { displayName, type Account } from "@/types";
import { colourClass } from "../Avatar";

const HOUR = 3_600_000;
/** Shorter than this there is no room for words, only colour. */
const SLIVER = 25 * 60_000;

/** The strip: who carries the next 12 hours, in each account's colour. */
export default function Relay({
  accounts,
  forecast,
  now,
  countFable = false,
  onOpen,
}: {
  accounts: Account[];
  forecast: Forecast;
  now: number;
  countFable?: boolean;
  onOpen?: (accountNumber: number) => void;
}) {
  const { common, home } = useT();
  const t = home.relay;
  const clock = useClockFormat();
  const mode = useDisplayMode();
  const end = now + FORECAST_HOURS * HOUR;

  const block = (s: ForecastSegment) => {
    const account = s.account === null ? undefined : accounts.find((a) => a.number === s.account);
    const name = account ? displayName(account) : common.outcome.nothingLeft;
    const beyond = s.to >= end - 1000;
    const amount = account ? amountText(account, countFable, mode) : null;
    const until = account && signInOf(account, now).kind === "ended"
      ? t.signedOut
      : s.credits
      ? t.onCredits
      : !s.sure
        ? forecast.unsure === "noReading" || !amount
          ? t.noUsage
          : t.tooLittle(amount)
        : beyond
          ? account
            ? t.lastsPast(clockAt(end, clock))
            : t.forNow
          : t.until(aboutClock(s.to, clock));
    const sliver = s.to - s.from < SLIVER;
    const tip = `${name}\n${s.sure || s.credits ? t.span(clockAt(s.from, clock), clockAt(s.to, clock)) : until}`;
    const className = `bl ${account ? colourClass(account) : "gap"}${s.sure ? "" : " maybe"}${sliver ? " sl" : ""}`;
    const body = sliver ? null : (
      <>
        <b>{name}</b>
        <span>{until}</span>
      </>
    );
    const style = { flex: `${Math.max(5, (s.to - s.from) / 60_000)} 1 0` };
    const label = t.block(name, clockAt(s.from, clock), until);
    return account && onOpen ? (
      <button key={s.from} type="button" className={className} style={style} data-tip={tip} aria-label={label} onClick={() => onOpen(account.number)}>
        {body}
      </button>
    ) : (
      <div key={s.from} className={className} style={style} data-tip={tip} role="img" aria-label={label}>
        {body}
      </div>
    );
  };

  return (
    <div className="relay" role="group" aria-label={t.label}>
      <div className="band">{forecast.segments.map(block)}</div>
      <div className="ax" aria-hidden="true">
        <span>{common.now}</span>
        {[3, 6, 9, 12].map((h) => (
          <span key={h}>{clockAt(now + h * HOUR, clock)}</span>
        ))}
      </div>
    </div>
  );
}

/** The strip before there is anything to put in it. */
export function EmptyRelay({ now }: { now: number }) {
  const { common, home } = useT();
  const t = home.relay;
  const clock = useClockFormat();
  return (
    <div className="relay" role="group" aria-label={t.label}>
      <div className="band">
        <div className="bl gap" style={{ flex: 1 }}>
          <b>{t.label}</b>
          <span>{t.addToFill}</span>
        </div>
      </div>
      <div className="ax" aria-hidden="true">
        <span>{common.now}</span>
        <span>{clockAt(now + FORECAST_HOURS * HOUR, clock)}</span>
      </div>
    </div>
  );
}
