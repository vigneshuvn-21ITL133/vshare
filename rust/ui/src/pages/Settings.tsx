import { useState } from "react";
import type { Language, Snapshot, ThemeMode } from "../shared";
import { api } from "../vshare";
import { useT } from "../i18n";
import { LANGUAGES, languageInfo } from "../languages";

interface Props {
  snapshot: Snapshot;
  notify(text: string): void;
}

export function SettingsPage({ snapshot, notify }: Props) {
  const t = useT();
  const { settings } = snapshot;
  const [name, setName] = useState(settings.deviceName);
  const [port, setPort] = useState(String(settings.port));
  const portNumber = Number(port);
  const portValid = Number.isInteger(portNumber) && portNumber >= 1024 && portNumber <= 65535;

  async function saveName() {
    const trimmed = name.trim();
    if (!trimmed || trimmed === settings.deviceName) return;
    await api.updateSettings({ deviceName: trimmed.slice(0, 64) });
    notify(t("settings.nameSaved"));
  }

  async function savePort() {
    if (!portValid || portNumber === settings.port) return;
    await api.stopListening();
    await api.updateSettings({ port: portNumber });
    await api.startListening();
    notify(t("settings.listeningOn", { port: portNumber }));
  }

  return (
    <>
      <h1 className="page-title">{t("settings.title")}</h1>
      <p className="page-sub">{t("settings.sub")}</p>

      <div className="stack" style={{ maxWidth: 720 }}>
        <div className="card">
          <h3>{t("settings.device")}</h3>
          <div className="field">
            <label htmlFor="device-name">{t("settings.deviceName")}</label>
            <div className="row">
              <input id="device-name" className="input" value={name} maxLength={64} onChange={(event) => setName(event.target.value)} />
              <button className="btn" onClick={() => void saveName()}>{t("common.save")}</button>
            </div>
          </div>
          <div className="field" style={{ marginBottom: 0 }}>
            <label>{t("settings.downloadFolder")}</label>
            <div className="row">
              <div className="input mono small" style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{settings.downloadDir}</div>
              <button className="btn" onClick={() => void api.chooseDownloadDir().then((dir) => dir && notify(t("settings.folderChanged")))}>{t("common.change")}</button>
            </div>
          </div>
        </div>

        <div className="card">
          <h3>{t("settings.network")}</h3>
          <div className="field">
            <label htmlFor="port">{t("settings.port")}</label>
            <div className="row">
              <input id="port" className="input mono" style={{ maxWidth: 160 }} value={port} inputMode="numeric" onChange={(event) => setPort(event.target.value)} />
              <button className="btn" disabled={!portValid} onClick={() => void savePort()}>{t("common.apply")}</button>
            </div>
          </div>
          <div className="row" style={{ marginBottom: 14 }}>
            <div>
              <strong>{t("settings.manual")}</strong>
              <div className="small muted">{t("settings.manualHint")}</div>
            </div>
            <span className="spacer" />
            <button
              className={`switch${settings.allowManualConnections ? " on" : ""}`}
              aria-label={t("settings.manual")}
              aria-pressed={settings.allowManualConnections}
              onClick={() => void api.updateSettings({ allowManualConnections: !settings.allowManualConnections })}
            />
          </div>
          <div className="row">
            <div>
              <strong>{t("settings.encryption")}</strong>
              <div className="small muted">{t("settings.encryptionHint")}</div>
            </div>
            <span className="spacer" />
            <span className="badge ok">{t("settings.on")}</span>
          </div>
        </div>

        <div className="card">
          <div className="row">
            <div>
              <strong>{t("settings.approval")}</strong>
              <div className="small muted">{t("settings.approvalHint")}</div>
            </div>
            <span className="spacer" />
            <span className="badge ok">{t("settings.on")}</span>
          </div>
        </div>

        <div className="card">
          <h3>{t("settings.appearance")}</h3>
          <div className="row" style={{ marginBottom: 14 }}>
            <span>{t("settings.theme")}</span>
            <span className="spacer" />
            <div className="segmented">
              {(["light", "dark", "system"] as ThemeMode[]).map((mode) => (
                <button key={mode} aria-pressed={settings.theme === mode} className={settings.theme === mode ? "on" : ""} onClick={() => void api.updateSettings({ theme: mode })}>
                  {t(`settings.${mode}` as const)}
                </button>
              ))}
            </div>
          </div>
          <div className="field" style={{ marginBottom: 0 }}>
            <span id="language-label">{t("settings.language")}</span>
            <div className="segmented wrap" role="group" aria-labelledby="language-label" style={{ marginTop: 8 }}>
              {LANGUAGES.map((language) => (
                <button
                  key={language.code}
                  lang={language.locale}
                  dir={language.dir}
                  aria-pressed={settings.language === language.code}
                  className={settings.language === language.code ? "on" : ""}
                  onClick={() => void api.updateSettings({ language: language.code as Language })}
                >
                  {language.native}
                </button>
              ))}
            </div>
          </div>
          {languageInfo(settings.language).review === "machine" && <p className="small muted" style={{ marginBottom: 0 }}>{t("settings.languageNote")}</p>}
        </div>

        <p className="small muted">{t("settings.planned")}</p>
      </div>
    </>
  );
}
