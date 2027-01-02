import { useEffect, useState } from "react";
import type { Snapshot } from "../shared";
import { api } from "../vshare";
import { useT } from "../i18n";
import { localizeError } from "../errors";
import { formatNumber } from "../vshare";

interface Props {
  snapshot: Snapshot;
  notify(text: string): void;
}

export function ReceivePage({ snapshot, notify }: Props) {
  const t = useT();
  const { listen, localAddresses, settings, bluetooth } = snapshot;
  const [now, setNow] = useState(Date.now());
  const [showCode, setShowCode] = useState(false);

  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);

  const secondsLeft = listen.pairExpiresAt ? Math.max(0, Math.ceil((listen.pairExpiresAt - now) / 1000)) : 0;
  const address = listen.host ? `${listen.host}:${listen.port}` : null;
  const otherAddresses = localAddresses.slice(1);

  function copy(text: string, label: string) {
    void navigator.clipboard.writeText(text).then(() => notify(t("receive.copied", { label })));
  }

  const status = listen.error
    ? localizeError(listen.error, t)
    : listen.listening
      ? t("receive.ready")
      : t("receive.off");
  const clock = `${formatNumber(Math.floor(secondsLeft / 60))}:${formatNumber(secondsLeft % 60).padStart(2, "0")}`;

  return (
    <div className="rx">
      <div className="rx-hero">
        <div className={`rx-avatar${listen.listening ? " live" : ""}`} aria-hidden="true">
          <svg viewBox="0 0 200 200">
            <circle cx="100" cy="100" r="82" fill="none" stroke="currentColor" strokeWidth="16" strokeDasharray="34 14" strokeLinecap="round" />
            <circle cx="100" cy="100" r="42" fill="currentColor" />
          </svg>
        </div>
        <h1 className="rx-name">{settings.deviceName}</h1>
        <p className={`rx-status${listen.error ? " bad" : ""}`}>{status}</p>

        <button
          className={`rx-main${listen.listening ? " stop" : ""}`}
          onClick={() => void (listen.listening ? api.stopListening() : api.startListening())}
        >
          {listen.listening ? t("receive.stop") : t("receive.start")}
        </button>
        <button className="rx-pill" disabled={!listen.listening} onClick={() => setShowCode(true)}>
          {t("receive.showCode")}
        </button>
      </div>

      {showCode && (
        <div className="rx-modal" role="dialog" aria-label={t("receive.pairingCode")} onClick={() => setShowCode(false)}>
          <div className="rx-sheet" onClick={(event) => event.stopPropagation()}>
            <div className="qr-wrap">
              {listen.qrDataUrl ? <img src={listen.qrDataUrl} alt={t("receive.qrAlt")} /> : <div className="qr-placeholder">{t("receive.noAddress")}</div>}
            </div>
            <p className="rx-small">
              {listen.pairUri
                ? t("receive.expires", { time: clock })
                : t("receive.expired")}
            </p>
            <div className="rx-row">
              <button className="rx-btn" onClick={() => void api.refreshPairCode()}>{t("receive.newCode")}</button>
              <button className="rx-btn" disabled={!listen.pairUri} onClick={() => copy(listen.pairUri ?? "", t("receive.pairingLink"))}>
                {t("receive.copyLink")}
              </button>
            </div>
            <button className="rx-btn" onClick={() => setShowCode(false)}>{t("receive.close")}</button>
          </div>
        </div>
      )}

      <div className="rx-list">
        <div className="rx-item">
          <div>
            <strong>{t("receive.address")}</strong>
            <span className="mono">{address ?? t("receive.noNetwork")}</span>
            {otherAddresses.length > 0 && <span>{t("receive.other", { list: otherAddresses.join(", ") })}</span>}
          </div>
          <button className="rx-btn" disabled={!address} onClick={() => copy(address ?? "", t("receive.address"))}>{t("receive.copy")}</button>
        </div>

        <div className="rx-item">
          <div>
            <strong>{t("receive.btTitle")}</strong>
            <span>{t("receive.btHint")}</span>
          </div>
          <button
            className={`rx-switch${bluetooth.accepting ? " on" : ""}`}
            aria-label={t("receive.btTitle")}
            disabled={!bluetooth.available}
            onClick={() => {
              const wasOn = bluetooth.accepting;
              void (wasOn ? api.stopBluetooth() : api.startBluetooth()).then(() =>
                notify(wasOn ? t("receive.btOff") : t("receive.btOn")),
              );
            }}
          />
        </div>
        {bluetooth.error && <div className="rx-error">{localizeError(bluetooth.error, t)}</div>}

        <div className="rx-item">
          <div>
            <strong>{t("settings.manual")}</strong>
            <span>{t("receive.manualHint")}</span>
          </div>
          <button
            className={`rx-switch${settings.allowManualConnections ? " on" : ""}`}
            aria-label={t("settings.manual")}
            onClick={() => void api.updateSettings({ allowManualConnections: !settings.allowManualConnections })}
          />
        </div>
      </div>
    </div>
  );
}
