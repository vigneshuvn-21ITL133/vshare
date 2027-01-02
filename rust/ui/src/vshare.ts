import type { VShareApi } from "./shared";
import { createTauriApi } from "./tauri-api";
import { currentLocale, type Translate } from "./i18n";

export const api: VShareApi = createTauriApi();

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const index = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  const value = bytes / Math.pow(1024, index);
  return `${formatNumber(value, value >= 100 || index === 0 ? 0 : 1)} ${units[index]}`;
}

/** Locale-aware digits and decimal separator. Units stay as the standard symbols. */
export function formatNumber(value: number, fractionDigits = 0): string {
  return new Intl.NumberFormat(currentLocale(), {
    minimumFractionDigits: fractionDigits,
    maximumFractionDigits: fractionDigits,
  }).format(value);
}

export function formatWhen(timestamp: number, t: Translate): string {
  const locale = currentLocale();
  const date = new Date(timestamp);
  const now = new Date();
  const time = date.toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" });
  if (date.toDateString() === now.toDateString()) return t("date.today", { time });
  return `${date.toLocaleDateString(locale, { day: "2-digit", month: "short", year: "numeric" })}, ${time}`;
}

export function percent(done: number, total: number): number {
  if (total <= 0) return 0;
  return Math.min(100, Math.round((done / total) * 100));
}
