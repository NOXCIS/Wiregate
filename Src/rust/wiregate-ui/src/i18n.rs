// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 NOXCIS

//! Runtime language switching with dictionaries bundled at compile time.

use dioxus::prelude::*;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Language {
    pub id: &'static str,
    pub name: &'static str,
    pub local_name: &'static str,
}

pub const LANGUAGES: &[Language] = &[
    Language {
        id: "en",
        name: "English",
        local_name: "English",
    },
    Language {
        id: "cs",
        name: "Czech",
        local_name: "Česky",
    },
    Language {
        id: "de-de",
        name: "German",
        local_name: "Deutsch",
    },
    Language {
        id: "es-es",
        name: "Spanish",
        local_name: "Español",
    },
    Language {
        id: "he-il",
        name: "Hebrew",
        local_name: "עברית",
    },
    Language {
        id: "it-IT",
        name: "Italian",
        local_name: "Italiano",
    },
    Language {
        id: "nl-nl",
        name: "Dutch",
        local_name: "Nederlands",
    },
    Language {
        id: "pl",
        name: "Polish",
        local_name: "Polski",
    },
    Language {
        id: "ru",
        name: "Russian",
        local_name: "Русский",
    },
    Language {
        id: "sv-se",
        name: "Swedish",
        local_name: "Svenska",
    },
    Language {
        id: "tr-tr",
        name: "Turkish",
        local_name: "Türkçe",
    },
    Language {
        id: "uk",
        name: "Ukrainian",
        local_name: "Українська",
    },
    Language {
        id: "zh-CN",
        name: "Chinese (Simplified)",
        local_name: "简体中文",
    },
    Language {
        id: "zh-HK",
        name: "Chinese (Traditional)",
        local_name: "繁體中文",
    },
];

fn bundled(code: &str) -> Option<&'static str> {
    Some(match code {
        "cs" => include_str!("../../../static/locale/cs.json"),
        "de-de" => include_str!("../../../static/locale/de-de.json"),
        "es-es" => include_str!("../../../static/locale/es-es.json"),
        "he-il" => include_str!("../../../static/locale/he-il.json"),
        "it-IT" => include_str!("../../../static/locale/it-IT.json"),
        "nl-nl" => include_str!("../../../static/locale/nl-nl.json"),
        "pl" => include_str!("../../../static/locale/pl.json"),
        "ru" => include_str!("../../../static/locale/ru.json"),
        "sv-se" => include_str!("../../../static/locale/sv-se.json"),
        "tr-tr" => include_str!("../../../static/locale/tr-tr.json"),
        "uk" => include_str!("../../../static/locale/uk.json"),
        "zh-CN" => include_str!("../../../static/locale/zh-CN.json"),
        "zh-HK" => include_str!("../../../static/locale/zh-HK.json"),
        _ => return None,
    })
}

fn dictionary(code: &str) -> Value {
    bundled(code)
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or(Value::Null)
}

#[derive(Clone, Copy)]
pub struct I18n {
    pub language: Signal<String>,
    pub dictionary: Signal<Value>,
}

impl Default for I18n {
    fn default() -> Self {
        Self::new()
    }
}

impl I18n {
    pub fn new() -> Self {
        Self {
            language: Signal::new("en".to_string()),
            dictionary: Signal::new(Value::Null),
        }
    }

    pub fn set_language(&mut self, code: &str, persist: bool) {
        let known = LANGUAGES.iter().any(|language| language.id == code);
        let effective = if known { code } else { "en" };
        self.language.set(effective.to_string());
        self.dictionary.set(dictionary(effective));
        let _ = persist;
    }

    pub fn tr(&self, key: &str) -> String {
        let language = (self.language)();
        if language == "en" {
            return key.to_string();
        }
        let value = self.dictionary.read();
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| key.to_string())
    }
}

pub fn use_i18n() -> I18n {
    use_context::<I18n>()
}

/// Translate a key in a component.
#[macro_export]
macro_rules! t {
    ($key:expr) => {
        $crate::i18n::use_i18n().tr($key)
    };
}
