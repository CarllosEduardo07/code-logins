import { useT } from "@/i18n";
import { useClockFormat } from "@/lib/clockFormat";
import { useNow } from "@/lib/time";
import type { Outlook } from "@/lib/useForecast";
import { aboutClock, clockAt } from "@/lib/words";
import { maskEmail, type Account, type CurrentLogin } from "@/types";
import Icon, { type IconName } from "./Icon";
import Relay, { EmptyRelay } from "./home/Relay";

export type FirstRunAction = "signIn" | "addCurrent" | "autoOn";

interface FirstRunScreenProps {
  accounts: Account[];
  outlook: Outlook;
  auto: boolean;
  /** All user-initiated, never automatic. */
  onAction: (action: FirstRunAction) => void;
  onUseKey: () => void;
  /** Leaves the steps for Home, done or not. */
  onDone: () => void;
  pending: FirstRunAction | null;
  error: string | null;
  /** `undefined` means nobody could tell, which reads as "maybe", never as "no". */
  loginPresent?: boolean;
  currentLogin?: CurrentLogin | null;
}

/** From no account to switching by itself, in three steps. The strip fills up along the way. */
export default function FirstRunScreen(props: FirstRunScreenProps) {
  const { accounts, outlook, auto, onAction, pending, error, loginPresent, currentLogin } = props;
  const { app, common } = useT();
  const t = app.firstRun;
  const now = useNow();
  const clock = useClockFormat();
  const step = accounts.length === 0 ? 1 : accounts.length === 1 ? 2 : auto ? 4 : 3;
  const shown = step >= 3 ? outlook.forecastWith({ autoSwitchEnabled: true }) : outlook.forecast;

  const gap = shown.segments.find((s) => s.account === null);
  const [title, text] = [
    [
      t.welcome,
      t.welcomeText,
    ],
    [
      gap ? t.oneLasts(aboutClock(gap.from, clock)) : t.firstIn,
      gap && gap.to < now + 12 * 3_600_000 - 1000
        ? t.waitUntil(clockAt(gap.to, clock))
        : t.waitText,
    ],
    [t.two, t.twoText],
    [t.done, t.doneText],
  ][step - 1] as [string, string];

  const card = (n: number, icon: IconName, name: string, detail: string, button: string, action: FirstRunAction) => (
    <div className={`stp${step === n ? " next" : step < n ? " wait" : ""}`} key={n}>
      <Icon name={step > n ? "check" : icon} />
      <div>
        <b>
          {name}
          {step > n && <span className="sr">{t.stepDone}</span>}
        </b>
        <span className="s">{detail}</span>
      </div>
      {step === n && (
        <button type="button" className="btn p" disabled={pending !== null} onClick={() => onAction(action)}>
          {pending === action ? (action === "signIn" ? common.waiting : common.adding) : button}
        </button>
      )}
    </div>
  );

  return (
    <div className="welcome">
      <div>
        <h1>{title}</h1>
        <p className="m" style={{ marginTop: 6, maxWidth: "60ch" }}>
          {text}
        </p>
      </div>
      {accounts.some((a) => a.active) ? <Relay accounts={accounts} forecast={shown} now={now} /> : <EmptyRelay now={now} />}
      {error && (
        <p className="note" role="alert">
          {error}
        </p>
      )}
      <div className="steps">
        {loginPresent === false && step === 1
          ? card(1, "signin", app.add.withClaude, t.signInText, common.signIn, "signIn")
          : card(
              1,
              "pc",
              t.useCurrent,
              currentLogin
                ? app.add.signedInAs(maskEmail(currentLogin.email), false)
                : loginPresent === true ? app.add.found : app.add.addsCurrent,
              t.useThis,
              "addCurrent",
            )}
        {card(2, "plus", common.addAnother, t.secondText, common.signIn, "signIn")}
        {card(3, "refresh", t.auto, t.autoText, t.turnOn, "autoOn")}
      </div>
      {step === 1 && (
        <details className="why">
          <summary style={{ fontSize: 15 }}>{t.why}</summary>
          <p>{t.whyKeeps}</p>
          <p>{t.whyAsks}</p>
          <p>{t.whySwitches}</p>
        </details>
      )}
      <div className="row wrap">
        <span className="s m">{t.local}</span>
        <span className="sp" />
        {step === 1 && loginPresent !== false && (
          <button type="button" className="btn q" disabled={pending !== null} onClick={() => onAction("signIn")}>
            {t.another}
          </button>
        )}
        {step === 1 ? (
          <button type="button" className="btn q" disabled={pending !== null} onClick={props.onUseKey}>
            {t.useKey}
          </button>
        ) : step === 4 ? (
          <button type="button" className="btn p" onClick={props.onDone}>
            {t.goHome}
          </button>
        ) : (
          <button type="button" className="btn q" onClick={props.onDone}>
            {t.skip}
          </button>
        )}
      </div>
    </div>
  );
}
