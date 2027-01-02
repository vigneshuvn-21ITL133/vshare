import { Icon } from "./Icon";
import { useT, type Key } from "../i18n";

export type PageId = "home" | "send" | "receive" | "transfers" | "history" | "settings";

const ITEMS: Array<{ id: PageId; label: Key; icon: string }> = [
  { id: "home", label: "nav.home", icon: "home" },
  { id: "send", label: "nav.send", icon: "send" },
  { id: "receive", label: "nav.receive", icon: "receive" },
  { id: "transfers", label: "nav.transfers", icon: "transfers" },
  { id: "history", label: "nav.history", icon: "history" },
  { id: "settings", label: "nav.settings", icon: "settings" },
];

interface Props {
  active: PageId;
  onNavigate(page: PageId): void;
  deviceName: string;
  listening: boolean;
  activeCount: number;
}

export function Sidebar({ active, onNavigate, deviceName, listening, activeCount }: Props) {
  const t = useT();
  return (
    <aside className="sidebar">
      <div className="brand">
        <span className="brand-mark">V</span>
        <span>V_share</span>
      </div>
      <nav className="nav" aria-label={t("nav.label")}>
        {ITEMS.map((item) => (
          <button
            key={item.id}
            className={`nav-item${active === item.id ? " active" : ""}`}
            aria-current={active === item.id ? "page" : undefined}
            onClick={() => onNavigate(item.id)}
          >
            <span className="nav-icon"><Icon name={item.icon} /></span>
            <span className="nav-label">{t(item.label)}</span>
            {item.id === "transfers" && activeCount > 0 && <span className="badge accent nav-badge">{activeCount}</span>}
          </button>
        ))}
      </nav>
      <div className="sidebar-foot">
        <strong>{deviceName}</strong>
        <span className={`dot${listening ? " on" : ""}`} />
        {listening ? t("status.online") : t("status.off")}
      </div>
    </aside>
  );
}
