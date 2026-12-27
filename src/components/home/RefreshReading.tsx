import { useEffect, useState } from "react";

import { useT } from "@/i18n";
import { errorText } from "@/i18n/errors";
import { hasBackend, refreshSnapshot } from "@/lib/api";
import { ago, ageSeconds } from "@/lib/words";
import type { Account } from "@/types";
import Icon from "../Icon";
import { useToast } from "../ui/ToastRegion";

/** How old the numbers are, and a way to read them again. */
export default function RefreshReading({ account, now }: { account: Account | null; now: number }) {
  const t = useT();
  const toast = useToast();
  const [pending, setPending] = useState(false);
  const [until, setUntil] = useState(0);
  const [tick, setTick] = useState(() => Date.now());

  useEffect(() => {
    if (until <= Date.now()) return;
    const id = window.setInterval(() => setTick(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [until, tick >= until]);

  const wait = Math.max(0, Math.ceil((until - tick) / 1000));
  const age = ageSeconds(account?.usageFetchedAt, now) ?? account?.usageAgeSeconds ?? null;

  const refresh = async () => {
    setPending(true);
    try {
      const result = await refreshSnapshot();
      setTick(Date.now());
      setUntil(Date.now() + result.retryAfterSeconds * 1000);
      if (!result.refreshed) toast.show({ message: t.home.check.stillLatest });
    } catch (err) {
      toast.show({ message: errorText(err, t.home.check.failed) });
    } finally {
      setPending(false);
    }
  };

  const label = pending ? t.common.checking : age === null ? t.home.check.now : ago(age);
  return (
    <button
      type="button"
      className="btn q s"
      disabled={!hasBackend() || pending || wait > 0}
      onClick={() => void refresh()}
      aria-label={pending ? t.common.checking : t.home.check.last(label)}
      title={wait > 0 ? t.home.check.waitFor(wait) : t.home.check.again}
    >
      <Icon name="refresh" className={pending ? "spin" : undefined} />
      {label}
    </button>
  );
}
