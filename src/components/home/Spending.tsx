import { useEffect, useState, type FormEvent } from "react";

import { useT } from "@/i18n";
import { errorText } from "@/i18n/errors";
import { refreshBilling, setBillingKey, setBillingLimits } from "@/lib/api";
import { useClockFormat } from "@/lib/clockFormat";
import { moneyOf } from "@/lib/limits";
import { amountInput, parseAmount } from "@/lib/money";
import { dayOrTime, dollars, monthDay, refillTime, type When } from "@/lib/words";
import { formatUsd, isApiAccount, type Account, type DailySpend } from "@/types";

/** One bar per day of this month, as tall as that day cost. */
function DayBars({ daily }: { daily: DailySpend[] }) {
  const t = useT().home.spending;
  const max = Math.max(...daily.map((d) => d.usd), 0);
  const label = (day: string) => monthDay(`${day}T00:00:00Z`) ?? day;
  const total = daily.reduce((sum, d) => sum + d.usd, 0);
  return (
    <div>
      <div className="days" role="img" aria-label={t.perDay(formatUsd(total))}>
        {daily.map((d) => (
          <i key={d.day} style={{ height: max > 0 ? `${(d.usd / max) * 96}%` : 0 }} data-tip={`${formatUsd(d.usd)}\n${label(d.day)}`} />
        ))}
      </div>
      <div className="ax" aria-hidden="true">
        <span>{label(daily[0]?.day ?? "")}</span>
        <span>{t.today}</span>
      </div>
    </div>
  );
}

/** The dollars side of an account: a company plan reads it, an API key can also set its limits. */
export default function Spending({ account, now, locked }: { account: Account; now: number; locked: boolean }) {
  const { common, home } = useT();
  const t = home.spending;
  const clock = useClockFormat();
  const money = moneyOf(account);
  const api = isApiAccount(account);
  if (!money) return api ? <ApiDetails account={account} now={now} locked={locked} /> : null;
  const again = refillTime(money.resetsAt, clock, now);
  const line =
    money.left === null
      ? t.noLimit
      : money.prepaid
        ? t.creditLeft(dollars(money.left))
        : (api ? t.leftOfYours : t.leftOfCompany)(dollars(money.left, money.currency), dollars(money.of ?? 0, money.currency));
  return (
    <>
      <div>
        <h2>{t.title(dollars(money.spent, money.currency), money.estimate)}</h2>
        <p className="m">
          {line}
          {again ? ` ${home.sheet.startsAgain(again)}` : ""}
        </p>
      </div>
      {money.leftPct !== null && (
        <div className="lim">
          <div className="track" role="img" aria-label={common.percent(Math.round(money.leftPct), "left")}>
            <i className={money.leftPct <= 10 ? "r" : money.leftPct <= 25 ? "w" : ""} style={{ width: `${money.leftPct}%` }} />
          </div>
          {!api && <p className="s m">{t.companyLimit}</p>}
        </div>
      )}
      {!api && money.leftPct === null && <p className="s m">{t.companyPays}</p>}
      {api && <ApiDetails account={account} now={now} locked={locked} />}
    </>
  );
}

function ApiDetails({ account, now, locked }: { account: Account; now: number; locked: boolean }) {
  const t = useT().home.spending;
  const billing = account.billing;
  const clock = useClockFormat();
  const [limit, setLimit] = useState(amountInput(billing?.monthlyLimitUsd));
  const [balance, setBalance] = useState(amountInput(billing?.prepaidBalanceUsd));
  const [key, setKey] = useState("");
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState<"limits" | "key" | "refresh" | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Saved somewhere else, or written another way in another language: show what is stored.
  useEffect(() => {
    setLimit(amountInput(billing?.monthlyLimitUsd));
    setBalance(amountInput(billing?.prepaidBalanceUsd));
  }, [billing?.monthlyLimitUsd, billing?.prepaidBalanceUsd, t]);

  const run = async (what: "limits" | "key" | "refresh", action: () => Promise<unknown>, fallback: string) => {
    setBusy(what);
    setError(null);
    try {
      await action();
      return true;
    } catch (e) {
      setError(errorText(e, fallback));
      return false;
    } finally {
      setBusy(null);
    }
  };
  const saveLimits = (e: FormEvent) => {
    e.preventDefault();
    const monthly = parseAmount(limit);
    const prepaid = parseAmount(balance);
    if (monthly === undefined || prepaid === undefined) {
      setError(t.badAmount);
      return;
    }
    void run("limits", () => setBillingLimits(account.number, monthly, prepaid), t.cantSaveLimits);
  };
  const saveKey = async (e: FormEvent) => {
    e.preventDefault();
    const value = key.trim();
    if (!value) return;
    // Cleared at once, win or lose: the key must not sit in memory.
    setKey("");
    if (await run("key", () => setBillingKey(account.number, value), t.cantSaveKey)) setAsking(false);
  };

  const off = locked || busy !== null;
  const changed = limit !== amountInput(billing?.monthlyLimitUsd) || balance !== amountInput(billing?.prepaidBalanceUsd);
  const since = monthDay(billing?.estimatedSince);
  const set = monthDay(billing?.balanceSetAt);
  const day = monthDay(billing?.fetchedAt);
  const checkedToday = billing?.fetchedAt && new Date(billing.fetchedAt).toDateString() === new Date(now).toDateString();
  const checked: When | null = checkedToday ? dayOrTime(billing.fetchedAt, clock, now) : day === null ? null : { kind: "date", day };
  const thisMonth = billing?.daily.filter((d) => d.day.slice(0, 7) === new Date(now).toISOString().slice(0, 7)) ?? [];

  return (
    <>
      {billing && (
        <p className="s m">
          {t.recent(formatUsd(billing.todayUsd), formatUsd(billing.last7dUsd))}
        </p>
      )}
      {thisMonth.length > 0 && <DayBars daily={thisMonth} />}
      {billing && billing.byModel.length > 0 && (
        <div>
          <h3>{t.mostOn}</h3>
          <table>
            <tbody>
              {billing.byModel.slice(0, 3).map((m) => (
                <tr key={m.model}>
                  <td>{m.model}</td>
                  <td className="r">{formatUsd(m.usd)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      <form onSubmit={saveLimits} className="ops">
        <div className="field">
          <label htmlFor="spend-limit">{t.stopAfter}</label>
          <input id="spend-limit" type="text" inputMode="decimal" autoComplete="off" placeholder={t.noLimitHint} value={limit} disabled={off} onChange={(e) => setLimit(e.target.value)} />
        </div>
        <div className="field">
          <label htmlFor="spend-balance">{t.bought}</label>
          <input
            id="spend-balance"
            type="text"
            inputMode="decimal"
            autoComplete="off"
            placeholder={t.notSet}
            value={balance}
            disabled={off}
            aria-describedby="spend-balance-note"
            onChange={(e) => setBalance(e.target.value)}
          />
          <p id="spend-balance-note" className="s m">
            {t.boughtText}
            {set ? ` ${t.typedOn(set)}` : ""}
          </p>
        </div>
        {(changed || busy === "limits") && (
          <div>
            <button type="submit" className="btn p" disabled={off}>
              {busy === "limits" ? t.saving : t.save}
            </button>
          </div>
        )}
      </form>

      <div>
        {billing?.hasAdminKey ? (
          <>
            <b>{t.exact}</b>
            <p className="m s" style={{ margin: "3px 0 10px" }}>
              {t.exactText(billing.adminKeyHint ?? null)}
            </p>
          </>
        ) : (
          <>
            <b>{billing ? t.estimates : t.noNumbers}</b>
            <p className="m s" style={{ margin: "3px 0 10px" }}>
              {t.estimatesText(since)}
            </p>
          </>
        )}
        {asking && (
          <form onSubmit={(e) => void saveKey(e)} className="field" style={{ marginBottom: 10 }}>
            <label htmlFor="admin-key">{t.adminKey}</label>
            <input id="admin-key" type="password" autoComplete="off" spellCheck={false} autoFocus placeholder="sk-ant-admin01-…" value={key} disabled={off} onChange={(e) => setKey(e.target.value)} />
            <p className="s m">{t.adminKeyText}</p>
            <div className="row">
              <button type="button" className="btn" onClick={() => (setKey(""), setAsking(false))}>
                {t.cancel}
              </button>
              <button type="submit" className="btn p" disabled={off || key.trim() === ""}>
                {busy === "key" ? t.checking : t.saveKey}
              </button>
            </div>
          </form>
        )}
        <div className="row wrap">
          {billing?.hasAdminKey ? (
            <button type="button" className="btn" disabled={off} onClick={() => void run("key", () => setBillingKey(account.number, null), t.cantRemoveKey)}>
              {t.removeKey}
            </button>
          ) : (
            !asking && (
              <button type="button" className="btn" disabled={off} onClick={() => setAsking(true)}>
                {t.addKey}
              </button>
            )
          )}
          <button type="button" className="btn q" disabled={off} onClick={() => void run("refresh", refreshBilling, t.cantCheck)}>
            {busy === "refresh" ? t.checking : t.checkAgain}
          </button>
        </div>
        {checked && (
          <p className="s m" style={{ marginTop: 8 }}>
            {t.checked(checked)}
          </p>
        )}
        {(error ?? billing?.error) && (
          <p className="err" role="alert" style={{ marginTop: 8 }}>
            {error ?? billing?.error}
          </p>
        )}
      </div>
    </>
  );
}
