import { useState } from "react";

import { messages, useT } from "@/i18n";
import { errorText } from "@/i18n/errors";
import { useNow } from "@/lib/time";
import { useFolders } from "@/lib/useFolders";
import { ago, ageSeconds } from "@/lib/words";
import { displayName, isApiAccount, type Account, type Folder } from "@/types";
import Icon from "../Icon";
import { LoadingPane } from "../Loading";

type Sort = "used" | "name";

interface FoldersScreenProps {
  accounts: Account[];
  /** Another change is under way: they all share one lock. */
  locked: boolean;
  /** Link a folder to an account, or (`null`) unlink it. Rejects with whatever went wrong. */
  onLink: (path: string, account: number | null) => Promise<void>;
  /** WSL keeps its own chats, which are not read here. */
  hasWsl: boolean;
}

/** Every folder Claude Code is used in on this computer, found without asking. */
export default function FoldersScreen({ accounts, locked, onLink, hasWsl }: FoldersScreenProps) {
  const { common, folders: t } = useT();
  const now = useNow();
  const { scan, at, scanning, failed, rescan } = useFolders();
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<Sort>("used");
  const [pending, setPending] = useState<string | null>(null);
  const [error, setError] = useState<{ path: string; message: string } | null>(null);

  if (!scan) {
    if (!failed) return <LoadingPane label={t.looking} />;
    return (
      <div className="top">
        <div>
          <h1>{t.cantLook}</h1>
          <p>{t.cantLookText}</p>
        </div>
        <div className="row">
          <button type="button" className="btn p" onClick={rescan} disabled={scanning}>
            {common.tryAgain}
          </button>
        </div>
      </div>
    );
  }

  const { folders, missing, canLink } = scan;
  const open = folders.filter((f) => f.openChats > 0).length;
  const wanted = query.trim().toLowerCase();
  const rows = folders.filter((f) => f.place.toLowerCase().includes(wanted) || f.path.toLowerCase().includes(wanted));
  // The scan already comes with open folders first, then the latest used.
  if (sort === "name") rows.sort((a, b) => a.name.localeCompare(b.name) || a.path.localeCompare(b.path));

  const active = accounts.find((a) => a.active);
  const inUse = active ? displayName(active) : null;
  const linked = rows.filter((f) => f.linkedAccount !== null);
  const others = rows.filter((f) => f.linkedAccount === null);
  const linkedCount = folders.filter((f) => f.linkedAccount !== null).length;
  const count = (shown: number, all: number) => (wanted ? t.shownOf(shown, all) : all);

  const link = (path: string, account: number | null) => {
    setPending(path);
    setError(null);
    onLink(path, account)
      .then(rescan)
      .catch((err: unknown) => setError({ path, message: errorText(err, t.cantLink) }))
      .finally(() => setPending(null));
  };

  const age = at === null ? null : Math.max(0, (now - at) / 1000);
  const read = failed ? t.cantCheck : age === null ? t.checkNow : ago(age);
  const notes = [missing > 0 && t.missing(missing), hasWsl && t.wsl].filter(Boolean);

  const header = (id: Sort, label: string) => (
    <th scope="col" className={id === "used" ? "fw-used" : undefined} aria-sort={sort === id ? (id === "name" ? "ascending" : "descending") : undefined}>
      <button type="button" onClick={() => setSort(id)}>
        {label}
        {sort === id && <Icon name="down" />}
      </button>
    </th>
  );

  const table = (list: Folder[]) => (
    <table className="ft">
      <thead>
        <tr>
          {header("name", t.columns.name)}
          {canLink && <th scope="col" className="fw-account">{t.columns.account}</th>}
          <th scope="col" className="fw-open">{t.columns.open}</th>
          <th scope="col" className="fw-chats">{t.columns.chats}</th>
          {header("used", t.columns.used)}
        </tr>
      </thead>
      <tbody>
        {list.map((folder) => (
          <Row
            key={folder.path}
            folder={folder}
            now={now}
            canLink={canLink}
            accounts={accounts}
            inUse={inUse}
            locked={locked || pending !== null}
            busy={pending === folder.path}
            error={error?.path === folder.path ? error.message : null}
            onLink={(account) => link(folder.path, account)}
          />
        ))}
      </tbody>
    </table>
  );

  return (
    <>
      <div className="top">
        <div>
          <h1>{folders.length === 0 ? t.none : open > 0 ? t.openIn(open) : t.usedIn(folders.length)}</h1>
          <p>{folders.length === 0 ? t.noneText : t.found(linkedCount > 0, inUse)}</p>
        </div>
      </div>

      <div className="fbar">
        {rows.length > 0 && <h2>{!canLink ? t.yours : linked.length > 0 ? t.linked : t.notLinked}</h2>}
        {rows.length > 0 && <span className="m">{linked.length > 0 ? count(linked.length, linkedCount) : count(others.length, folders.length - linkedCount)}</span>}
        <span className="sp" />
        <button type="button" className="btn q s" onClick={rescan} disabled={scanning} aria-label={scanning ? common.checking : t.again(read)}>
          <Icon name="refresh" className={scanning ? "spin" : undefined} />
          {read}
        </button>
        {folders.length > 0 && (
          <label className="find">
            <Icon name="search" />
            <input type="text" placeholder={t.find} aria-label={t.find} value={query} onChange={(e) => setQuery(e.target.value)} />
          </label>
        )}
      </div>

      {linked.length > 0 && table(linked)}
      {linked.length > 0 && <p className="s m fnote">{t.linkedNote}</p>}
      {linked.length > 0 && others.length > 0 && (
        <div className="fbar">
          <h2>{t.notLinked}</h2>
          <span className="m">{count(others.length, folders.length - linkedCount)}</span>
        </div>
      )}
      {others.length > 0 && table(others)}
      {folders.length > 0 && rows.length === 0 && <p className="fnone">{t.noMatch(query.trim())}</p>}
      {notes.length > 0 && <p className="s m fnote">{notes.join(" ")}</p>}
    </>
  );
}

interface RowProps {
  folder: Folder;
  now: number;
  canLink: boolean;
  accounts: Account[];
  inUse: string | null;
  locked: boolean;
  busy: boolean;
  error: string | null;
  onLink: (account: number | null) => void;
}

/** Why an account can't be picked for a folder, or nothing. */
function whyNot(account: Account): string {
  const t = messages().folders;
  if (isApiAccount(account)) return t.apiKey;
  return account.active ? t.inUseNow : "";
}

function Row({ folder, now, canLink, accounts, inUse, locked, busy, error, onLink }: RowProps) {
  const t = useT().folders;
  const age = ageSeconds(folder.lastUsed ?? undefined, now);
  const linked = folder.linkedAccount;
  const linkedTo = accounts.find((a) => a.number === linked);
  return (
    <tr>
      <td>
        <span className="fo">
          <span className="fic">
            <Icon name="folder" />
          </span>
          <span className="ft-name" title={folder.path}>
            <b>{folder.name}</b>
            <span className="s m">
              {folder.place}
              {folder.gone && t.gone}
              {folder.copies > 0 && t.copies(folder.copies)}
            </span>
          </span>
        </span>
      </td>
      {canLink && (
        <td>
          <span className="flink">
            <span className="pick">
              <select
                aria-label={t.accountFor(folder.name)}
                title={linkedTo ? displayName(linkedTo) : undefined}
                value={linked ?? ""}
                disabled={locked}
                onChange={(e) => onLink(e.target.value ? Number(e.target.value) : null)}
              >
                <option value="">{t.inUse(inUse)}</option>
                {accounts.map((a) => (
                  <option key={a.number} value={a.number} disabled={whyNot(a) !== ""}>
                    {displayName(a) + whyNot(a)}
                  </option>
                ))}
              </select>
              <Icon name="down" />
            </span>
            {linked !== null && (
              <button type="button" className="btn q s" disabled={locked} onClick={() => onLink(null)} aria-label={t.unlinkFolder(folder.name)}>
                {busy ? t.wait : t.unlink}
              </button>
            )}
          </span>
          {error && <p className="err" role="alert">{error}</p>}
        </td>
      )}
      <td>{folder.openChats > 0 ? <span className="pill">{t.chats(folder.openChats)}</span> : <span className="m">–</span>}</td>
      <td className={folder.recentChats ? undefined : "m"}>{folder.recentChats}</td>
      <td className={age === null ? "m" : undefined}>{age === null ? t.notKnown : ago(age)}</td>
    </tr>
  );
}
