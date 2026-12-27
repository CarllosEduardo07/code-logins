import { useState, type FormEvent } from "react";

import { useT } from "@/i18n";
import { maskEmail, type CurrentLogin } from "@/types";
import Icon, { type IconName } from "./Icon";
import Dialog from "./ui/Dialog";
import WaterLoader from "./WaterLoader";

/** What the dialog shows. `wait` is a sign-in going on in its own window. */
export type AddStep = "pick" | "key" | "wait";

interface AddAccountDialogProps {
  step: AddStep | null;
  /** The account being signed in to again, or null when adding one. */
  renewing: string | null;
  /** `undefined` means nobody could tell, which reads as "maybe". */
  loginPresent: boolean | undefined;
  currentLogin?: CurrentLogin | null;
  pending: "current" | "token" | null;
  error: string | null;
  onStep: (step: AddStep) => void;
  onClose: () => void;
  onSignIn: () => void;
  onAddCurrent: () => void;
  /** Rejects when it failed, so the form stays open. */
  onAddToken: (token: string, email?: string, name?: string) => Promise<void>;
}

/** Add an account, or sign in to one again. */
export default function AddAccountDialog(props: AddAccountDialogProps) {
  const { app, common, home } = useT();
  const t = app.add;
  const { step, renewing, loginPresent, currentLogin, pending, error, onClose } = props;
  const title = renewing ? home.row.signInTo(renewing) : common.addAnAccount;

  const option = (icon: IconName, name: string, text: string, run: () => void) => (
    <button key={name} type="button" className="op" disabled={pending !== null} onClick={run}>
      <Icon name={icon} />
      <span>
        <b>{name}</b>
        <span className="s m">{text}</span>
      </span>
    </button>
  );
  const signIn = option("signin", t.withClaude, t.withClaudeText, props.onSignIn);
  const current = option(
    "pc",
    pending === "current" ? common.adding : t.current,
    currentLogin
      ? t.signedInAs(maskEmail(currentLogin.email), currentLogin.accountNumber !== null)
      : loginPresent === true ? t.found : loginPresent === false ? t.notSignedIn : t.addsCurrent,
    props.onAddCurrent,
  );

  return (
    <Dialog open={step !== null} onClose={onClose} label={title}>
      <div className="ask">
        <div className="row">
          <h2>{title}</h2>
          <span className="sp" />
          <button type="button" className="ib" aria-label={common.close} onClick={onClose}>
            <Icon name="x" />
          </button>
        </div>
        {error && step !== "wait" && (
          <p className="note" role="alert">
            {error}
          </p>
        )}
        {step === "wait" ? (
          <>
            <p>{t.finish}</p>
            <div role="status" aria-label={t.waiting}>
              <WaterLoader />
            </div>
            <p className="s m">{t.changedMind}</p>
            <div className="row">
              <button type="button" className="btn" onClick={onClose}>
                {t.hide}
              </button>
            </div>
          </>
        ) : step === "key" ? (
          <KeyForm pending={pending === "token"} onBack={() => props.onStep("pick")} onSubmit={props.onAddToken} />
        ) : renewing ? (
          <div className="row">
            <button type="button" className="btn" onClick={onClose}>
              {common.close}
            </button>
            <span className="sp" />
            <button type="button" className="btn p" onClick={props.onSignIn}>
              {common.tryAgain}
            </button>
          </div>
        ) : (
          <div className="ops">
            {loginPresent === true ? [current, signIn] : [signIn, current]}
            {option("key", t.key, t.keyText, () => props.onStep("key"))}
          </div>
        )}
      </div>
    </Dialog>
  );
}

function KeyForm({ pending, onBack, onSubmit }: { pending: boolean; onBack: () => void; onSubmit: AddAccountDialogProps["onAddToken"] }) {
  const { app, common } = useT();
  const t = app.add;
  const [token, setToken] = useState("");
  const [name, setName] = useState("");
  const [email, setEmail] = useState("");

  const submit = (e: FormEvent) => {
    e.preventDefault();
    const value = token.trim();
    if (!value) return;
    // Cleared at once: the token must not sit in memory longer than it takes to hand over.
    setToken("");
    onSubmit(value, email.trim() || undefined, name.trim() || undefined).catch(() => {});
  };

  return (
    <form className="ask" style={{ padding: 0 }} onSubmit={submit}>
      <div className="field">
        <label htmlFor="add-token">{t.tokenLabel}</label>
        <input
          id="add-token"
          type="password"
          autoComplete="off"
          spellCheck={false}
          autoFocus
          placeholder="sk-ant-…"
          value={token}
          disabled={pending}
          aria-describedby="add-token-note"
          onChange={(e) => setToken(e.target.value)}
        />
        <p id="add-token-note" className="s m">
          {token.trim().startsWith("sk-ant-api")
            ? t.isApiKey
            : t.tokenText.split("`").map((part, i) => (i % 2 ? <code key={i}>{part}</code> : part))}
        </p>
      </div>
      <div className="field">
        <label htmlFor="add-name">{t.name}</label>
        <input id="add-name" type="text" autoComplete="off" maxLength={40} placeholder={t.nameHint} value={name} disabled={pending} onChange={(e) => setName(e.target.value)} />
      </div>
      <div className="field">
        <label htmlFor="add-email">{t.email}</label>
        <input id="add-email" type="email" autoComplete="off" value={email} disabled={pending} onChange={(e) => setEmail(e.target.value)} />
      </div>
      <div className="row">
        <button type="button" className="btn" disabled={pending} onClick={onBack}>
          {t.back}
        </button>
        <span className="sp" />
        <button type="submit" className="btn p" disabled={pending || token.trim() === ""}>
          {pending ? common.adding : t.submit}
        </button>
      </div>
    </form>
  );
}
