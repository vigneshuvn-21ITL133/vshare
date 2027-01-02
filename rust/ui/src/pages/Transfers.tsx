import { useState } from "react";
import type { Snapshot, TransferView } from "../shared";
import { api, formatBytes, percent } from "../vshare";
import { useT, type Key } from "../i18n";
import { localizeError } from "../errors";
import { Icon } from "../components/Icon";
import { SpeedGraph } from "../components/SpeedGraph";
import { formatSpeed, useThroughput } from "../throughput";

type Tab = "active" | "completed" | "failed";

export function TransfersPage({ snapshot, notify }: { snapshot: Snapshot; notify: (text: string) => void }) {
  const t = useT();
  const [tab, setTab] = useState<Tab>("active");
  const { samples, current, peak } = useThroughput(snapshot);
  const finished = snapshot.history.filter((entry) => entry.status === "done");
  const failed = snapshot.history.filter((entry) => entry.status !== "done");
  const liveList = snapshot.transfers;
  const busy = liveList.length > 0;

  return (
    <>
      <h1 className="page-title">{t("transfers.title")}</h1>
      <p className="page-sub">{t("transfers.sub")}</p>

      <div className="card speed-card">
        <div className="row">
          <div>
            <div className="small muted">{t("transfers.speed")}</div>
            <div className="speed-value">{busy ? formatSpeed(current) : t("transfers.idle")}</div>
          </div>
          <span className="spacer" />
          <div className="speed-meta">
            <span className="badge accent">{t("transfers.activeCount", { count: liveList.length })}</span>
            {busy && peak > 0 && <span className="small muted">{t("transfers.average")}: {formatSpeed(average(samples))}</span>}
          </div>
        </div>
        <SpeedGraph samples={samples} label={t("transfers.graphLabel")} />
      </div>

      {(snapshot.resumable ?? []).length > 0 && (
        <div className="card" style={{ marginTop: 18, borderColor: "var(--warn)" }}>
          <h3 style={{ marginTop: 0 }}>{t("transfers.interrupted")}</h3>
          <p className="small muted" style={{ marginTop: 0 }}>{t("transfers.interruptedHint")}</p>
          {(snapshot.resumable ?? []).map((item) => (
            <div className="list-row" key={item.id}>
              <div className="file-icon"><Icon name="send" size={16} /></div>
              <div className="file-meta">
                <strong>{item.fileCount === 1 ? item.fileNames[0] : `${item.fileCount} ${t("common.files")}`}</strong>
                <span>{t("transfers.to")} {item.peer} · {formatBytes(item.totalBytes)}</span>
              </div>
              <button
                className="btn primary small"
                onClick={async () => {
                  const result = await api.resumeSend?.(item.id);
                  if (result && !result.ok) notify(`${t("transfers.resumeFailed")} (${localizeError(result.error, t)})`);
                }}
              >
                {t("common.resume")}
              </button>
            </div>
          ))}
        </div>
      )}

      <div className="segmented" style={{ margin: "18px 0" }} role="tablist">
        {(["active", "completed", "failed"] as Tab[]).map((value) => (
          <button key={value} role="tab" aria-selected={tab === value} className={tab === value ? "on" : ""} onClick={() => setTab(value)}>
            {value === "active" ? `${t("transfers.active")} (${liveList.length})` : value === "completed" ? t("transfers.completed") : t("transfers.failed")}
          </button>
        ))}
      </div>

      {tab === "active" && (
        <div className="stack">
          {liveList.length === 0 && <div className="card empty">{t("transfers.nothingActive")}</div>}
          {liveList.map((transfer) => (
            <LiveRow key={transfer.id} transfer={transfer} />
          ))}
        </div>
      )}

      {tab === "completed" && (
        <div className="card">
          {finished.length === 0 && <div className="empty">{t("transfers.noneCompleted")}</div>}
          {finished.map((entry) => (
            <div className="list-row" key={entry.id}>
              <div className="file-icon"><Icon name={entry.direction === "send" ? "send" : "receive"} size={16} /></div>
              <div className="file-meta"><strong>{entry.name}</strong><span>{formatBytes(entry.size)} · {entry.peer}</span></div>
              <span className="badge ok">{t("transfers.completed")}</span>
            </div>
          ))}
        </div>
      )}

      {tab === "failed" && (
        <div className="card">
          {failed.length === 0 && <div className="empty">{t("transfers.noneFailed")}</div>}
          {failed.map((entry) => (
            <div className="list-row" key={entry.id}>
              <div className="file-icon bad">!</div>
              <div className="file-meta"><strong>{entry.name}</strong><span>{entry.peer}</span></div>
              <span className="badge bad">{t(`state.${entry.status}` as Key)}</span>
            </div>
          ))}
        </div>
      )}
    </>
  );
}

function average(samples: Array<{ speed: number }>): number {
  const active = samples.filter((sample) => sample.speed > 0);
  return active.length ? active.reduce((sum, sample) => sum + sample.speed, 0) / active.length : 0;
}

function LiveRow({ transfer }: { transfer: TransferView }) {
  const t = useT();
  const pct = percent(transfer.bytesDone, transfer.totalBytes);
  const elapsed = (Date.now() - transfer.startedAt) / 1000;
  const speed = elapsed >= 2 ? transfer.bytesDone / elapsed : 0;
  const remaining = speed > 0 ? (transfer.totalBytes - transfer.bytesDone) / speed : 0;
  const canControl = transfer.state === "sending" || transfer.state === "receiving" || transfer.state === "paused";
  const title = transfer.fileNames.length === 1 ? transfer.fileNames[0] : `${transfer.fileCount} ${t("common.files")}`;
  const left = formatDuration(remaining);

  return (
    <div className="card">
      <div className="row" style={{ marginBottom: 10 }}>
        <div className="file-icon"><Icon name={transfer.direction === "send" ? "send" : "receive"} size={16} /></div>
        <div className="file-meta">
          <strong>{title}</strong>
          <span>{transfer.direction === "send" ? t("transfers.to") : t("transfers.from")} {transfer.peer} · {formatBytes(transfer.totalBytes)}</span>
        </div>
        <span className={`badge ${transfer.state === "paused" ? "warn" : transfer.state === "verifying" || transfer.state === "waiting" ? "accent" : ""}`}>
          {t(`state.${transfer.state}` as Key)}
        </span>
        {canControl && (
          <button
            className="icon-btn"
            aria-label={transfer.paused ? t("common.resume") : t("common.pause")}
            onClick={() => void api.transferAction(transfer.id, transfer.paused ? "resume" : "pause")}
          >
            {transfer.paused ? "▶" : "❚❚"}
          </button>
        )}
        {(canControl || transfer.state === "waiting" || transfer.state === "connecting") && (
          <button className="icon-btn" aria-label={t("common.cancel")} onClick={() => void api.transferAction(transfer.id, "cancel")}>✕</button>
        )}
      </div>
      <div
        className="progress"
        role="progressbar"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={pct}
      >
        <div style={{ width: `${pct}%` }} />
      </div>
      <div className="row small muted" style={{ marginTop: 8 }}>
        <span>{pct}% · {t("transfers.of", { done: formatBytes(transfer.bytesDone), total: formatBytes(transfer.totalBytes) })}</span>
        {transfer.currentFile && <span className="ellipsis">· {transfer.currentFile}</span>}
        <span className="spacer" />
        {transfer.state === "verifying" || transfer.state === "waiting" ? (
          <span className="mono">{t("transfers.code")} {transfer.verificationCode ?? "------"}</span>
        ) : (transfer.state === "sending" || transfer.state === "receiving") && left ? (
          <span>{t("transfers.left", { time: left })}</span>
        ) : null}
      </div>
      {transfer.error && <div className="error-text">{localizeError(transfer.error, t)}</div>}
    </div>
  );
}

/** "42s", "3m 05s", "1h 12m"; anything beyond a day is treated as unknown. */
export function formatDuration(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds <= 0 || seconds > 86_400) return "";
  const total = Math.round(seconds);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const secs = total % 60;
  if (hours > 0) return `${hours}h ${String(minutes).padStart(2, "0")}m`;
  if (minutes > 0) return `${minutes}m ${String(secs).padStart(2, "0")}s`;
  return `${secs}s`;
}
