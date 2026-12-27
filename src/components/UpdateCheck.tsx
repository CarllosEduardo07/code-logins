import { useT } from "@/i18n";
import { PRODUCT } from "@/lib/product";
import type { DownloadProgress } from "@/lib/updater";
import type { UseUpdateResult } from "@/lib/useUpdate";

/** The install button belongs on screen, not below a wall of notes. */
const NOTE_LIMIT = 5;

const percent = ({ downloaded, total }: DownloadProgress) => (total ? Math.min(100, Math.round((downloaded / total) * 100)) : null);

/** The version, and whatever there is to know about a newer one. The check itself is owned by `App`. */
export default function UpdateCheck({ update, version }: { update: UseUpdateResult; version: string | null | undefined }) {
  const t = useT().app.update;
  const { status, checking, install, blocked } = update;
  const available = status?.kind === "available" ? status : null;
  const installing = install.kind === "installing" ? percent(install.progress) : undefined;

  return (
    <div className="st">
      <div>
        <b>{PRODUCT} {version ?? (version === null ? "" : "…")}</b>
        <p>{t.trust}</p>
        <div role="status">
          {status?.kind === "current" && <p>{t.current}</p>}
          {status?.kind === "unsupported" && <p>{t.unsupported}</p>}
          {status?.kind === "failed" && <p className="err">{t.cantCheck(status.message)}</p>}
          {available && installing === undefined && <p>{t.ready(available.version)}</p>}
          {installing !== undefined && <p>{t.installing(installing)}</p>}
          {install.kind === "failed" && <p className="err">{t.cantInstall(install.message)}</p>}
        </div>
        {typeof installing === "number" && (
          <div className="bar" aria-hidden="true">
            <i style={{ width: `${installing}%` }} />
          </div>
        )}
        {available && installing === undefined && (
          <>
            {available.highlights.length > 0 && (
              <ul className="news">
                {available.highlights.slice(0, NOTE_LIMIT).map((line) => (
                  <li key={line}>{line}</li>
                ))}
                {available.highlights.length > NOTE_LIMIT && <li>{t.more(available.highlights.length - NOTE_LIMIT)}</li>}
              </ul>
            )}
            {/* Restarting in the middle of a switch would cut it off. */}
            {blocked && <p>{blocked}</p>}
          </>
        )}
      </div>
      {available && !blocked && installing === undefined ? (
        <button type="button" className="btn p" onClick={() => void update.startInstall()}>
          {t.install(available.version)}
        </button>
      ) : (
        <button type="button" className="btn" disabled={checking || installing !== undefined} onClick={() => void update.check()}>
          {checking ? t.checking : t.check}
        </button>
      )}
    </div>
  );
}
