//! Locale context for local document rendering, not tenant locale authority.
use fly::{RUNTIME_FALLBACK_LOCALES_FIELD, RUNTIME_LOCALE_FIELD};
use rustok_ui_i18n::normalize_locale_tag;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct PageBuilderLocaleContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(default)]
    pub fallback_locales: Vec<String>,
}

impl PageBuilderLocaleContext {
    pub fn new<I, S>(locale: Option<&str>, fallback_locales: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let locale = locale.and_then(normalize_locale_tag);
        let mut normalized_fallbacks = Vec::new();
        for fallback in fallback_locales {
            let Some(fallback) = normalize_locale_tag(fallback.as_ref()) else {
                continue;
            };
            if locale.as_deref() == Some(fallback.as_str())
                || normalized_fallbacks.contains(&fallback)
            {
                continue;
            }
            normalized_fallbacks.push(fallback);
        }
        Self {
            locale,
            fallback_locales: normalized_fallbacks,
        }
    }

    pub fn apply_to_context(&self, context: &Value) -> Value {
        let mut context = context.as_object().cloned().unwrap_or_default();
        match self.locale.as_deref() {
            Some(locale) => {
                context.insert(
                    RUNTIME_LOCALE_FIELD.to_string(),
                    Value::String(locale.to_string()),
                );
            }
            None => {
                context.remove(RUNTIME_LOCALE_FIELD);
            }
        }
        if self.fallback_locales.is_empty() {
            context.remove(RUNTIME_FALLBACK_LOCALES_FIELD);
        } else {
            context.insert(
                RUNTIME_FALLBACK_LOCALES_FIELD.to_string(),
                Value::Array(
                    self.fallback_locales
                        .iter()
                        .cloned()
                        .map(Value::String)
                        .collect(),
                ),
            );
        }
        Value::Object(context)
    }

    pub fn as_context(&self) -> Value {
        self.apply_to_context(&Value::Object(Map::new()))
    }
}
