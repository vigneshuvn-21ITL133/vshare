import type { Translate } from "./i18n";

/**
 * The Rust core reports errors as English sentences. Turn the ones it is known to produce into the
 * selected language. Anything else (an operating system message, say) is shown as it arrived.
 */
export function localizeError(message: string, t: Translate): string {
  const rules: Array<[RegExp, (m: RegExpMatchArray) => string]> = [
    [/^Port (\d+) is already in use\./, (m) => t("errors.portInUse", { port: m[1] })],
    [/^Could not reach (\S+) within (\d+) seconds\.$/, (m) => t("errors.timeout", { address: m[1], seconds: m[2] })],
    [/^Could not reach the device over Bluetooth\.\s*(.*)$/s, (m) => t("errors.btUnreachable", { detail: m[1] })],
    [/^Could not reach (\S+?)\.\s*(.*)$/s, (m) => t("errors.unreachable", { address: m[1], detail: m[2] })],
    [/^That transfer can no longer be resumed\.$/, () => t("errors.noResume")],
    [/^Choose at least one file to send\.$/, () => t("errors.noFiles")],
    [/^A file has a name that cannot be sent\./, () => t("errors.badName")],
    [/^Send at most (\d+) files at a time\.$/, (m) => t("errors.tooMany", { count: m[1] })],
    [/^Bluetooth is not available on this device\.$/, () => t("errors.btUnavailable")],
    [/^Connecting\.\.\.$/, () => t("send.connecting")],
  ];
  for (const [pattern, build] of rules) {
    const match = message.match(pattern);
    if (match) return build(match).trim();
  }
  return message;
}
