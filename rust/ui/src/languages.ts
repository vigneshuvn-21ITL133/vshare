/**
 * The language registry. To add a language: add its JSON file in `locales/`, add one line here,
 * add the variant to `Language` in `rust/crates/vshare-core/src/model.rs`, and run
 * `npm run check:locales`. No component needs to change. See docs/localization.md.
 */
export interface LanguageInfo {
  /** The value stored in settings. Also the locale file name. */
  code: string;
  /** Shown in the selector in the language's own script. */
  native: string;
  /** BCP 47 tag used for number and date formatting. */
  locale: string;
  dir: "ltr" | "rtl";
  /**
   * "source" is the English text the rest is checked against. "machine" means a complete pack that
   * no native speaker has reviewed yet, and the UI says so. "reviewed" is set only after a review.
   */
  review: "source" | "machine" | "reviewed";
}

export const LANGUAGES = [
  { code: "en", native: "English", locale: "en", dir: "ltr", review: "source" },
  { code: "zh-Hans", native: "中文", locale: "zh-Hans", dir: "ltr", review: "machine" },
  { code: "hi", native: "हिन्दी", locale: "hi", dir: "ltr", review: "machine" },
  { code: "es", native: "Español", locale: "es", dir: "ltr", review: "machine" },
  { code: "ar", native: "العربية", locale: "ar", dir: "rtl", review: "machine" },
  { code: "fr", native: "Français", locale: "fr", dir: "ltr", review: "machine" },
  { code: "bn", native: "বাংলা", locale: "bn", dir: "ltr", review: "machine" },
  { code: "pt", native: "Português", locale: "pt", dir: "ltr", review: "machine" },
  { code: "ta", native: "தமிழ்", locale: "ta", dir: "ltr", review: "machine" },
] as const satisfies readonly LanguageInfo[];

export type Language = (typeof LANGUAGES)[number]["code"];

export function languageInfo(code: string): LanguageInfo {
  return LANGUAGES.find((language) => language.code === code) ?? LANGUAGES[0];
}
