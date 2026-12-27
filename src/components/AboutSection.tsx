import { useEffect, useState, type ReactNode } from "react";

import { useT } from "@/i18n";
import { appVersion, dataLocations, openExternal, quitApp } from "@/lib/api";
import { ISSUES_URL, NOTICE_URL, RELEASES_URL, REPO_URL } from "@/lib/product";
import type { UseUpdateResult } from "@/lib/useUpdate";
import type { DataLocations } from "@/types";
import UpdateCheck from "./UpdateCheck";

const releaseNotesUrl = (version: string | null) => (version ? `${RELEASES_URL}/tag/v${version}` : RELEASES_URL);

/** What this build is, where it keeps your files, and the way out. */
export default function AboutSection({ update }: { update: UseUpdateResult }) {
  const { common, settings } = useT();
  const t = settings.about;
  /** `undefined` while reading; `null` once known to be unavailable. */
  const [version, setVersion] = useState<string | null | undefined>(undefined);
  const [locations, setLocations] = useState<DataLocations | null | undefined>(undefined);
  const [linkError, setLinkError] = useState<string | null>(null);
  const [quitError, setQuitError] = useState<string | null>(null);

  useEffect(() => {
    let mounted = true;
    void appVersion().then((v) => mounted && setVersion(v));
    dataLocations()
      .then((result) => mounted && setLocations(result.data))
      .catch(() => mounted && setLocations(null));
    return () => {
      mounted = false;
    };
  }, []);

  // In the real browser: a plain link would replace the app's own window.
  const open = (url: string) => {
    setLinkError(null);
    openExternal(url).catch(() => setLinkError(t.cantOpen(url)));
  };
  const link = (url: string, label: ReactNode, className = "link") => (
    <a
      className={className}
      href={url}
      onClick={(e) => {
        e.preventDefault();
        open(url);
      }}
    >
      {label}
    </a>
  );
  const quit = () => {
    setQuitError(null);
    quitApp().catch(() => setQuitError(t.cantQuit));
  };

  return (
    <section className="sec" id="set-about">
      <h2>{settings.section.about}</h2>
      <UpdateCheck update={update} version={version} />
      <div className="row wrap">
        {link(releaseNotesUrl(version ?? null), t.news, "btn q")}
        {link(ISSUES_URL, t.report, "btn q")}
        {link(REPO_URL, t.code, "btn q")}
        {link(NOTICE_URL, t.licenses, "btn q")}
        <span className="sp" />
        <button type="button" className="btn bad" onClick={quit}>
          {common.quit}
        </button>
      </div>
      {(linkError ?? quitError) && (
        <p className="err" role="alert" style={{ marginTop: 8 }}>
          {linkError ?? quitError}
        </p>
      )}
      <p className="s m" style={{ margin: "10px 0 14px" }}>
        {t.quitText}
      </p>
      <details>
        <summary>{t.files}</summary>
        <dl className="paths">
          {locations ? (
            <>
              <div>
                <dt>{t.signIns}</dt>
                <dd className="mono">{locations.accountVault}</dd>
              </div>
              <div>
                <dt>{t.data}</dt>
                <dd className="mono">{locations.dataDir}</dd>
              </div>
              <div>
                <dt>{t.log}</dt>
                <dd className="mono">{locations.logFile}</dd>
              </div>
            </>
          ) : (
            <div>
              <dt>{t.filesShort}</dt>
              <dd>{locations === undefined ? t.reading : t.desktopOnly}</dd>
            </div>
          )}
          <div>
            <dt>{t.safety}</dt>
            <dd>{t.safetyText}</dd>
          </div>
        </dl>
      </details>
    </section>
  );
}
