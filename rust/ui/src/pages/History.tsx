import { useMemo, useState } from "react";
import type { HistoryEntry, Snapshot } from "../shared";
import { api, formatBytes, formatWhen } from "../vshare";
import { Icon } from "../components/Icon";
import { useT, type Key } from "../i18n";

type Filter = "all" | "send" | "receive" | "failed";

interface Props {
  snapshot: Snapshot;
  notify(text: string): void;
}

export function HistoryPage({ snapshot, notify }: Props) {
  const t = useT();
  const [filter, setFilter] = useState<Filter>("all");
  const [query, setQuery] = useState("");

  const rows = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return snapshot.history.filter((entry) => {
      if (filter === "failed" ? entry.status === "done" : filter !== "all" && entry.direction !== filter) return false;
      if (!needle) return true;
      return entry.name.toLowerCase().includes(needle) || entry.peer.toLowerCase().includes(needle);
    });
  }, [snapshot.history, filter, query]);

  return (
    <>
      <div className="row" style={{ marginBottom: 6 }}>
        <div>
          <h1 className="page-title">{t("history.title")}</h1>
          <p className="page-sub" style={{ marginBottom: 18 }}>{t("history.sub")}</p>
        </div>
        <span className="spacer" />
        <button className="btn ghost" disabled={snapshot.history.length === 0} onClick={() => void api.clearHistory().then(() => notify(t("history.cleared")))}>{t("history.clear")}</button>
      </div>

      <div className="row" style={{ marginBottom: 16 }}>
        <input className="input" style={{ maxWidth: 340 }} placeholder={t("history.search")} aria-label={t("history.search")} value={query} onChange={(event) => setQuery(event.target.value)} />
        <div className="segmented">
          {(["all", "send", "receive", "failed"] as Filter[]).map((value) => (
            <button key={value} className={filter === value ? "on" : ""} onClick={() => setFilter(value)}>
              {value === "all" ? t("history.all") : value === "send" ? t("history.sent") : value === "receive" ? t("history.received") : t("history.failed")}
            </button>
          ))}
        </div>
      </div>

      <div className="card">
        {rows.length === 0 && <div className="empty">{snapshot.history.length === 0 ? t("history.none") : t("history.noMatch")}</div>}
        {rows.map((entry) => (
          <HistoryRow key={entry.id} entry={entry} notify={notify} />
        ))}
      </div>
    </>
  );
}

function HistoryRow({ entry, notify }: { entry: HistoryEntry; notify: (text: string) => void }) {
  const t = useT();
  const badge = entry.status === "done" ? "ok" : entry.status === "declined" || entry.status === "cancelled" ? "warn" : "bad";
  const label = entry.status === "done" ? (entry.direction === "send" ? t("history.sent") : t("history.received")) : t(`state.${entry.status}` as Key);
  return (
    <div className="list-row">
      <div className="file-icon"><Icon name={entry.direction === "send" ? "send" : "receive"} size={16} /></div>
      <div className="file-meta">
        <strong>{entry.name}</strong>
        <span>{formatBytes(entry.size)} · {entry.direction === "send" ? t("history.to") : t("history.fromPeer")} {entry.peer} · {formatWhen(entry.when, t)}</span>
      </div>
      <span className={`badge ${badge}`}>{label}</span>
      {entry.location && (
        <>
          <button className="btn small" onClick={() => void api.openPath(entry.location!).then(() => undefined, () => notify(t("history.goneFile")))}>{t("common.open")}</button>
          <button className="btn small" onClick={() => void api.showInFolder(entry.location!)}>{t("common.folder")}</button>
        </>
      )}
    </div>
  );
}
