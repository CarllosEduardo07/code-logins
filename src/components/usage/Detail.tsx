import { useState } from "react";

import { useT } from "@/i18n";
import type { RangeKey } from "@/lib/dashboard";
import { planLimits, type PlanLimit } from "@/lib/limits";
import { slotsFromSamples, type Slot } from "@/lib/usageView";
import { displayName, type Account, type Sample } from "@/types";
import { colourClass } from "../Avatar";
import Icon from "../Icon";
import AreaLine from "./AreaLine";

const reading = (limit: PlanLimit) => (s: Sample) =>
  limit.kind === "fiveHour" ? s.fiveHourPct : limit.kind === "week" ? s.sevenDayPct : s.scoped.find((m) => m.name === limit.name)?.pct;

/** One account in detail: each of its limits over time, and beside another account if you like. */
export default function Detail({
  account,
  samples,
  inRange,
  slots,
  average,
  peak,
  range,
  now,
  threshold,
  others,
  onOpen,
  onClose,
}: {
  account: Account;
  samples: Sample[];
  inRange: Sample[];
  slots: Slot[];
  average: number | null;
  peak: number | null;
  range: RangeKey;
  now: number;
  /** Percent used at which auto-switch moves on. */
  threshold: number;
  others: Array<{ account: Account; slots: Slot[] }>;
  onOpen: () => void;
  onClose: () => void;
}) {
  const { common, usage } = useT();
  const t = usage.detail;
  const [against, setAgainst] = useState("");
  const other = others.find((o) => String(o.account.number) === against);
  const name = displayName(account);
  const short = range === "24h" || range === "7d";
  const seen = slots.filter((s) => s.peak !== null).length;
  const limits = short ? planLimits(account) : [];

  const chart = (key: string, label: string, data: Slot[], compare?: Slot[]) => {
    const top = data.reduce<number | null>((m, s) => (s.peak === null ? m : Math.max(m ?? 0, s.peak)), null);
    return (
      <div className="ur" key={key}>
        <span className="lab">
          <span>
            <b>{label}</b>
            <span className="s m">{top === null ? usage.noUsage : usage.highestOf(Math.round(top))}</span>
          </span>
        </span>
        <span className="pl">{top === null ? <span className="none">{t.nothing}</span> : <AreaLine slots={data} against={compare} line={threshold} />}</span>
      </div>
    );
  };

  return (
    <div className={`detail ${colourClass(account)}`} role="region" aria-label={t.title(name)}>
      <div className="row wrap">
        <h2>{t.title(name)}</h2>
        <span className="sp" />
        {others.length > 0 && (
          <label className="s">
            {t.compare}{" "}
            <span className="pick">
              <select value={against} onChange={(e) => setAgainst(e.target.value)}>
                <option value="">{t.nobody}</option>
                {others.map((o) => (
                  <option key={o.account.number} value={o.account.number}>
                    {displayName(o.account)}
                  </option>
                ))}
              </select>
              <Icon name="down" />
            </span>
          </label>
        )}
        <button type="button" className="btn q s" onClick={onOpen}>
          {t.open}
        </button>
        <button type="button" className="btn q s" onClick={onClose}>
          {common.close}
        </button>
      </div>
      <p className="s m" style={{ margin: "4px 0 14px" }}>
        {peak === null ? t.noneInTime : `${t.summary(average ?? 0, peak)} ${short ? t.checks(inRange.length) : t.days(seen)}`} {t.line(threshold)}
      </p>
      {other && chart("both", t.beside(displayName(other.account)), slots, other.slots)}
      {other && <p className="s m" style={{ marginBottom: 12 }}>{t.dashed(displayName(other.account))}</p>}
      {limits.map((l) => chart(l.id, l.name, slotsFromSamples(samples, range as "24h" | "7d", now, reading(l))))}
      {!short && <p className="s m">{t.shortOnly}</p>}
    </div>
  );
}
