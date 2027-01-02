//! Text the operating system shows: file dialog titles, notifications and the tray menu.
//!
//! The strings live in the same locale files as the UI (`rust/ui/src/locales/*.json`, the
//! `native.*` keys), so one completeness check covers both. English is the fallback.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use vshare_core::Language;

type Table = HashMap<String, String>;

fn parse(json: &str) -> Table {
    serde_json::from_str(json).unwrap_or_default()
}

fn tables() -> &'static HashMap<&'static str, Table> {
    static TABLES: OnceLock<HashMap<&'static str, Table>> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut map = HashMap::new();
        macro_rules! pack {
            ($code:literal) => {
                map.insert(
                    $code,
                    parse(include_str!(concat!(
                        "../../../ui/src/locales/",
                        $code,
                        ".json"
                    ))),
                );
            };
        }
        pack!("en");
        pack!("zh-Hans");
        pack!("hi");
        pack!("es");
        pack!("ar");
        pack!("fr");
        pack!("bn");
        pack!("pt");
        pack!("ta");
        map
    })
}

static CURRENT: Mutex<Language> = Mutex::new(Language::En);

/// Called whenever settings change so later dialogs and notifications use the new language.
pub fn set_language(language: Language) {
    if let Ok(mut current) = CURRENT.lock() {
        *current = language;
    }
}

pub fn language() -> Language {
    CURRENT.lock().map(|l| *l).unwrap_or_default()
}

/// Looks `key` up in the current language, then in English, and fills `{name}` placeholders.
pub fn t(key: &str, vars: &[(&str, &str)]) -> String {
    translate(language(), key, vars)
}

pub fn translate(language: Language, key: &str, vars: &[(&str, &str)]) -> String {
    let tables = tables();
    let mut text = tables
        .get(language.code())
        .and_then(|table| table.get(key))
        .or_else(|| tables.get("en").and_then(|table| table.get(key)))
        .cloned()
        .unwrap_or_else(|| key.to_owned());
    for (name, value) in vars {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

/// "1 file" / "5 files" in the current language.
pub fn files(count: usize) -> String {
    if count == 1 {
        t("native.filesOne", &[])
    } else {
        t("native.filesMany", &[("count", &count.to_string())])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Language; 9] = [
        Language::En,
        Language::ZhHans,
        Language::Hi,
        Language::Es,
        Language::Ar,
        Language::Fr,
        Language::Bn,
        Language::Pt,
        Language::Ta,
    ];

    #[test]
    fn every_language_has_every_native_string_with_its_placeholders() {
        let english = &tables()["en"];
        let native: Vec<_> = english
            .keys()
            .filter(|k| k.starts_with("native."))
            .collect();
        assert!(native.len() >= 14);
        for language in ALL {
            let table = &tables()[language.code()];
            for key in &native {
                let text = table
                    .get(*key)
                    .unwrap_or_else(|| panic!("{} lacks {key}", language.code()));
                for placeholder in ["{peer}", "{files}", "{count}"] {
                    assert_eq!(
                        english[*key].contains(placeholder),
                        text.contains(placeholder),
                        "{} {key} placeholder {placeholder}",
                        language.code()
                    );
                }
            }
        }
    }

    #[test]
    fn placeholders_are_filled_and_english_is_the_fallback() {
        let text = translate(
            Language::Fr,
            "native.incomingBody",
            &[("peer", "Phone"), ("files", "2")],
        );
        assert!(text.contains("Phone") && !text.contains('{'));
        assert_eq!(translate(Language::Ar, "no.such.key", &[]), "no.such.key");
    }
}
