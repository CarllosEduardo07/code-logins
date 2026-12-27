import { useT, type Messages } from "@/i18n";
import { ageOf } from "@/lib/words";
import type { Environment } from "@/types";

function describe(env: Environment, t: Messages["settings"]["places"]): string {
  if (env.status === "asleep") return t.asleep(env.lastSeenSeconds != null ? ageOf(env.lastSeenSeconds) : null);
  if (env.status === "ignored") return t.ignored;
  if (env.hasCredentials === false) return t.signedOut;
  if (env.kind === "native") return t.managed(env.accounts.length);
  return env.hasCredentials ? t.signedIn : t.running;
}

/** Each place keeps its own Claude Code sign-in. Waking one starts it up, so only a click does that. */
export default function OtherPlaces({
  environments,
  onWake,
  pending,
  error,
  locked,
}: {
  environments: Environment[];
  onWake: (envId: string) => void;
  pending: string | null;
  error: { envId: string; message: string } | null;
  locked: boolean;
}) {
  const t = useT().settings.places;
  if (environments.length <= 1) return null;
  return (
    <>
      <div className="st">
        <div>
          <b>{t.title}</b>
          <p>{t.text}</p>
        </div>
      </div>
      {environments.map((env) => (
        <div className="st" key={env.id} style={{ paddingLeft: 16 }}>
          <div>
            <b>{env.label}</b>
            <p>{describe(env, t)}</p>
            <p className="mono" style={{ overflowWrap: "anywhere" }}>
              {env.path}
            </p>
            {error?.envId === env.id && (
              <p className="err" role="alert">
                {error.message}
              </p>
            )}
          </div>
          {env.kind === "wsl" && env.status === "asleep" && (
            <button type="button" className="btn" disabled={locked || pending !== null} onClick={() => onWake(env.id)}>
              {pending === env.id ? t.waking : t.wake}
            </button>
          )}
        </div>
      ))}
    </>
  );
}
