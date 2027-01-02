import { createContext, useContext, useEffect, useMemo, type ReactNode } from "react";
import { languageInfo, type Language } from "./languages";
import en from "./locales/en.json";
import zhHans from "./locales/zh-Hans.json";
import hi from "./locales/hi.json";
import es from "./locales/es.json";
import ar from "./locales/ar.json";
import fr from "./locales/fr.json";
import bn from "./locales/bn.json";
import pt from "./locales/pt.json";
import ta from "./locales/ta.json";

export type Key = keyof typeof en;
type Table = Partial<Record<Key, string>>;

/** English is the source of truth and the fallback for any key a pack lacks. */
const TABLES: Record<Language, Table> = { en, "zh-Hans": zhHans, hi, es, ar, fr, bn, pt, ta };

export type Translate = (key: Key, vars?: Record<string, string | number>) => string;

export function makeTranslate(language: Language): Translate {
  const table = TABLES[language] ?? en;
  return (key, vars) => {
    const text = table[key] || en[key];
    if (!vars) return text;
    return text.replace(/\{(\w+)\}/g, (_, name: string) => String(vars[name] ?? `{${name}}`));
  };
}

/** The locale used by number, size and date formatting. Set by the provider. */
let activeLocale = "en";
export function currentLocale(): string {
  return activeLocale;
}

const I18nContext = createContext<Translate>(makeTranslate("en"));

export function I18nProvider({ language, children }: { language: Language; children: ReactNode }) {
  const info = languageInfo(language);
  // Set during render so formatters used by child components already see the new locale.
  activeLocale = info.locale;
  const t = useMemo(() => makeTranslate(language), [language]);
  useEffect(() => {
    const root = document.documentElement;
    root.lang = info.locale;
    root.dir = info.dir;
  }, [info.locale, info.dir]);
  return <I18nContext.Provider value={t}>{children}</I18nContext.Provider>;
}

export function useT(): Translate {
  return useContext(I18nContext);
}
