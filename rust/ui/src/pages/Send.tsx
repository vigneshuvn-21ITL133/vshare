import { useEffect, useRef, useState } from "react";
import type { BluetoothDeviceInfo, PickedFile, SendOutcome, Snapshot } from "../shared";
import type { PageId } from "../components/Sidebar";
import { api, formatBytes } from "../vshare";
import { useT } from "../i18n";
import { localizeError } from "../errors";

interface Props {
  snapshot: Snapshot;
  notify(text: string): void;
  go(page: PageId): void;
}

/** Rows drawn in the selection list. A big folder would otherwise make the page slow. */
const LIST_LIMIT = 200;

export function SendPage({ snapshot, notify, go }: Props) {
  const t = useT();
  const [files, setFiles] = useState<PickedFile[]>([]);
  const [target, setTarget] = useState("");
  const [dragging, setDragging] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [devices, setDevices] = useState<BluetoothDeviceInfo[] | null>(null);
  const [btError, setBtError] = useState<string | null>(null);
  const [btBusy, setBtBusy] = useState(false);
  void snapshot;

  const total = files.reduce((sum, file) => sum + file.size, 0);

  function merge(picked: PickedFile[]) {
    if (picked.length === 0) return;
    setFiles((current) => {
      const seen = new Set(current.map((file) => file.path));
      return [...current, ...picked.filter((file) => !seen.has(file.path))];
    });
  }

  function fail(err: unknown, fallback: string) {
    setError(err instanceof Error ? localizeError(err.message, t) : fallback);
  }

  /** Dropped paths may be files or folders; the main process expands folders into their files. */
  function addPaths(paths: string[]) {
    if (paths.length === 0) return;
    api.statFiles(paths).then(merge, (err: unknown) => fail(err, t("send.errRead")));
  }

  async function browse() {
    try {
      merge(await api.pickFiles());
    } catch (err) {
      fail(err, t("send.errPick"));
    }
  }

  async function addFolder() {
    try {
      setError(null);
      merge(await api.pickFolder());
    } catch (err) {
      fail(err, t("send.errFolder"));
    }
  }

  // The native window reports drops with real paths. The browser drop event has none.
  const addPathsRef = useRef(addPaths);
  addPathsRef.current = addPaths;
  useEffect(() => api.onFilesDropped((paths) => addPathsRef.current(paths), setDragging), []);

  /** Common result handling for both Wi-Fi and Bluetooth sends. */
  function afterSend(outcome: SendOutcome, report: (message: string) => void) {
    if (outcome.ok) {
      setFiles([]);
      notify(t("send.sent"));
      go("transfers");
    } else {
      report(localizeError(outcome.error, t));
    }
  }

  async function send() {
    setError(null);
    setBusy(true);
    const outcome = await api.sendFiles(target, files);
    setBusy(false);
    afterSend(outcome, setError);
  }

  async function loadPaired() {
    setBtError(null);
    const result = await api.bluetoothPaired();
    if (result.ok) {
      setDevices(result.devices);
    } else {
      setDevices(null);
      setBtError(localizeError(result.error, t));
    }
  }

  async function sendOverBluetooth(device: BluetoothDeviceInfo) {
    setBtError(null);
    setBtBusy(true);
    const outcome = await api.sendBluetooth(device.address, files);
    setBtBusy(false);
    afterSend(outcome, setBtError);
  }

  return (
    <>
      <h1 className="page-title">{t("send.title")}</h1>
      <p className="page-sub">{t("send.sub")}</p>

      <div className="grid-2" style={{ alignItems: "start" }}>
        <div className="stack">
          <div
            className={`dropzone${dragging ? " over" : ""}`}
          >
            <div className="up">⇪</div>
            <div>{t("send.drop")}</div>
            <div className="small muted" style={{ marginBottom: 12 }}>{t("send.dropHint")}</div>
            <div className="row" style={{ justifyContent: "center", gap: 8 }}>
              <button className="btn" onClick={() => void browse()}>{t("send.browse")}</button>
              <button className="btn" onClick={() => void addFolder()}>{t("send.addFolder")}</button>
            </div>
          </div>

          <div className="card">
            <div className="row" style={{ marginBottom: 6 }}>
              <h3 style={{ margin: 0 }}>{t("send.selected", { count: files.length })}</h3>
              <span className="spacer" />
              {files.length > 0 && <button className="btn ghost small" onClick={() => setFiles([])}>{t("send.clearAll")}</button>}
            </div>
            {files.length === 0 && <div className="empty">{t("send.noneSelected")}</div>}
            {files.slice(0, LIST_LIMIT).map((file) => (
              <div className="list-row" key={file.path}>
                <div className="file-icon">▤</div>
                <div className="file-meta">
                  <strong>{file.name}</strong>
                  <span>{formatBytes(file.size)}</span>
                </div>
                <button className="icon-btn" aria-label={t("send.remove", { name: file.name })} onClick={() => setFiles((current) => current.filter((item) => item.path !== file.path))}>✕</button>
              </div>
            ))}
            {files.length > LIST_LIMIT && <div className="small muted" style={{ marginTop: 8 }}>{t("send.more", { count: files.length - LIST_LIMIT })}</div>}
          </div>
        </div>

        <div className="stack">
          <div className="card">
            <h3>{t("send.receiver")}</h3>
            <div className="field">
              <label htmlFor="target">{t("send.target")}</label>
              <input
                id="target"
                className="input mono"
                placeholder="vshare://pair?... or 192.168.1.23:47800"
                value={target}
                onChange={(event) => setTarget(event.target.value)}
              />
            </div>
            <p className="small muted" style={{ marginTop: 0 }}>
              {t("send.targetHelp")}
            </p>
            {error && <div className="error-text">{error}</div>}
            <div className="row" style={{ marginTop: 14 }}>
              <span className="muted small">{t("send.summary", { count: files.length, noun: files.length === 1 ? t("common.file") : t("common.files"), size: formatBytes(total) })}</span>
              <span className="spacer" />
              <button className="btn primary" disabled={busy || files.length === 0 || target.trim() === ""} onClick={() => void send()}>
                {busy ? t("send.connecting") : files.length ? t("send.buttonWith", { count: files.length, size: formatBytes(total) }) : t("send.button")}
              </button>
            </div>
          </div>

          <div className="card">
            <h3>{t("send.bluetooth")}</h3>
            <p className="small muted" style={{ marginTop: 0 }}>
              {t("send.btHelp")}
            </p>
            <button className="btn" disabled={btBusy} onClick={() => void loadPaired()}>{t("send.showPaired")}</button>
            {btError && <div className="error-text">{btError}</div>}
            {devices !== null && devices.length === 0 && <div className="empty">{t("send.noPaired")}</div>}
            {devices?.map((device) => (
              <div className="list-row" key={device.address}>
                <div className="file-meta">
                  <strong>{device.name || t("send.unnamed")}</strong>
                  <span className="mono">{device.address}</span>
                </div>
                <button
                  className="btn primary small"
                  disabled={btBusy || files.length === 0}
                  onClick={() => void sendOverBluetooth(device)}
                >
                  {btBusy ? t("send.sending") : t("send.button")}
                </button>
              </div>
            ))}
          </div>
        </div>
      </div>
    </>
  );
}
