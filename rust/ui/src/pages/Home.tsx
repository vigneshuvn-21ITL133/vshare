import type { Snapshot } from "../shared";
import type { PageId } from "../components/Sidebar";
import { Icon } from "../components/Icon";
import { useT, type Key } from "../i18n";
import { localizeError } from "../errors";
import { formatBytes, formatWhen } from "../vshare";

interface Props {
  snapshot: Snapshot;
  go(page: PageId): void;
}

export function Home({ snapshot, go }: Props) {
  const t = useT();
  const recent = snapshot.history.slice(0, 5);
  const address = snapshot.listen.host ? `${snapshot.listen.host}:${snapshot.listen.port}` : null;
  const bluetooth = !snapshot.bluetooth.available
    ? t("home.btUnavailable")
    : snapshot.bluetooth.accepting
      ? t("home.btListening")
      : t("home.btReady");

  return (
    <div className="stack">
      <div className="hero">
        <div className="hero-art" aria-hidden="true" />
        <h1>{t("home.title")}</h1>
        <p>{t("home.sub")}</p>
        <div className="row" style={{ marginTop: 18 }}>
          <span className="pill">
            <span className={`dot${snapshot.listen.listening ? " on" : ""}`} />
            {snapshot.listen.listening && address ? t("home.listening", { address }) : t("home.off")}
          </span>
        </div>
        {snapshot.listen.error && <div className="error-text">{localizeError(snapshot.listen.error, t)}</div>}
      </div>

      <div className="grid-2">
        <div className="stack">
          <div className="grid-3" style={{ gridTemplateColumns: "1fr 1fr" }}>
            <button className="action-card primary-card" onClick={() => go("send")}>
              <span className="icon"><Icon name="send" size={22} /></span>
              <strong>{t("home.send")}</strong>
              <span>{t("home.sendHint")}</span>
              <span className="arrow"><Icon name="arrow" size={16} /></span>
            </button>
            <button className="action-card" onClick={() => go("receive")}>
              <span className="icon"><Icon name="receive" size={22} /></span>
              <strong>{t("home.receive")}</strong>
              <span>{t("home.receiveHint")}</span>
              <span className="arrow"><Icon name="arrow" size={16} /></span>
            </button>
          </div>

          <div className="card">
            <h3>{t("home.connection")}</h3>
            <div className="row chips">
              <div className="chip"><strong>{t("home.network")}</strong><span>{snapshot.localAddresses[0] ?? t("home.notConnected")}</span></div>
              <div className="chip"><strong>{t("home.bluetooth")}</strong><span>{bluetooth}</span></div>
              <div className="chip"><strong>{t("home.encryption")}</strong><span>{t("home.encryptionValue")}</span></div>
            </div>
          </div>
        </div>

        <div className="card">
          <div className="row" style={{ marginBottom: 6 }}>
            <h3 style={{ margin: 0 }}>{t("home.recent")}</h3>
            <span className="spacer" />
            <button className="btn ghost small" onClick={() => go("history")}>{t("common.viewAll")}</button>
          </div>
          {recent.length === 0 && <div className="empty">{t("home.noTransfers")}</div>}
          {recent.map((entry) => (
            <div className="list-row" key={entry.id}>
              <div className="file-icon"><Icon name={entry.direction === "send" ? "send" : "receive"} size={16} /></div>
              <div className="file-meta">
                <strong>{entry.name}</strong>
                <span>{formatBytes(entry.size)} · {entry.direction === "send" ? t("history.sent") : t("history.received")} · {formatWhen(entry.when, t)}</span>
              </div>
              <span className={`badge ${entry.status === "done" ? "ok" : entry.status === "error" ? "bad" : ""}`}>
                {t(`state.${entry.status}` as Key)}
              </span>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
