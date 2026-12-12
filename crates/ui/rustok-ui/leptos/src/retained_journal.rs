//! Browser-side persistence for exact, small retained commands.
//! The domain owner supplies the scoped key and validates its payload.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalError {
    Unavailable,
    Invalid,
    Changed,
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::JournalError;
    use wasm_bindgen::prelude::*;
    use wasm_bindgen_futures::JsFuture;

    #[wasm_bindgen(module = "/js/retained_journal.js")]
    extern "C" {
        #[wasm_bindgen(catch, js_name = journalRead)]
        fn read(key: &str) -> Result<js_sys::Promise, JsValue>;
        #[wasm_bindgen(catch, js_name = journalCompareExchange)]
        fn compare_exchange(
            key: &str,
            expected: JsValue,
            replacement: JsValue,
        ) -> Result<js_sys::Promise, JsValue>;
        #[wasm_bindgen(catch, js_name = journalLegacyRead)]
        fn legacy_read(key: &str) -> Result<JsValue, JsValue>;
        #[wasm_bindgen(catch, js_name = journalLegacyRemove)]
        fn legacy_remove(key: &str, expected: &str) -> Result<bool, JsValue>;
    }

    fn optional_string(value: JsValue) -> Result<Option<String>, JournalError> {
        if value.is_null() {
            Ok(None)
        } else {
            value.as_string().map(Some).ok_or(JournalError::Invalid)
        }
    }

    fn js_optional(value: Option<&str>) -> JsValue {
        value.map(JsValue::from_str).unwrap_or(JsValue::NULL)
    }

    pub(super) async fn current(key: &str) -> Result<Option<String>, JournalError> {
        let promise = read(key).map_err(|_| JournalError::Unavailable)?;
        optional_string(
            JsFuture::from(promise)
                .await
                .map_err(|_| JournalError::Unavailable)?,
        )
    }

    pub(super) async fn exchange(
        key: &str,
        expected: Option<&str>,
        replacement: Option<&str>,
    ) -> Result<(), JournalError> {
        let promise = compare_exchange(key, js_optional(expected), js_optional(replacement))
            .map_err(|_| JournalError::Unavailable)?;
        match JsFuture::from(promise)
            .await
            .map_err(|_| JournalError::Unavailable)?
            .as_bool()
        {
            Some(true) => Ok(()),
            Some(false) => Err(JournalError::Changed),
            None => Err(JournalError::Invalid),
        }
    }

    pub(super) async fn load_raw<T>(
        key: &str,
        decode: impl Fn(&str) -> Result<T, JournalError>,
    ) -> Result<Option<String>, JournalError> {
        let legacy = optional_string(legacy_read(key).map_err(|_| JournalError::Unavailable)?)?;
        let current_value = current(key).await?;
        if let Some(raw) = current_value.as_deref() {
            decode(raw)?;
        }
        let Some(legacy) = legacy else {
            return Ok(current_value);
        };
        decode(&legacy)?;
        match current_value.as_deref() {
            Some(raw) if raw != legacy.as_str() => return Err(JournalError::Changed),
            Some(_) => (),
            None => match exchange(key, None, Some(&legacy)).await {
                Ok(()) => (),
                Err(JournalError::Changed)
                    if current(key).await?.as_deref() == Some(legacy.as_str()) =>
                {
                    ()
                }
                Err(error) => return Err(error),
            },
        }
        // Remove only the exact source, and only after durable admission.
        if !legacy_remove(key, &legacy).map_err(|_| JournalError::Unavailable)? {
            return Err(JournalError::Changed);
        }
        // A concurrent acknowledgement may already have removed the imported
        // command. Read the committed current state, not the migration snapshot.
        let value = current(key).await?;
        if let Some(raw) = value.as_deref() {
            decode(raw)?;
        }
        Ok(value)
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod browser {
    use super::JournalError;
    pub(super) async fn current(_key: &str) -> Result<Option<String>, JournalError> {
        Err(JournalError::Unavailable)
    }
    pub(super) async fn exchange(
        _key: &str,
        _expected: Option<&str>,
        _replacement: Option<&str>,
    ) -> Result<(), JournalError> {
        Err(JournalError::Unavailable)
    }
    pub(super) async fn load_raw<T>(
        _key: &str,
        _decode: impl Fn(&str) -> Result<T, JournalError>,
    ) -> Result<Option<String>, JournalError> {
        Err(JournalError::Unavailable)
    }
}

/// Read a scoped record; move a validated predecessor from tab storage without
/// dropping or replacing any different durable command.
pub async fn load<T>(
    key: &str,
    decode: impl Fn(&str) -> Result<T, JournalError>,
) -> Result<Option<T>, JournalError> {
    browser::load_raw(key, &decode)
        .await?
        .as_deref()
        .map(decode)
        .transpose()
}

/// Atomically reserve an empty slot. A retry must match the retained decision.
pub async fn retain<T: PartialEq>(
    key: &str,
    request: &T,
    encoded: &str,
    retry: bool,
    decode: impl Fn(&str) -> Result<T, JournalError>,
) -> Result<(), JournalError> {
    if decode(encoded)? != *request {
        return Err(JournalError::Invalid);
    }
    let raw = browser::load_raw(key, &decode).await?;
    match (retry, raw.as_deref()) {
        (true, Some(raw)) if decode(raw)? == *request => Ok(()),
        (false, None) => browser::exchange(key, None, Some(encoded)).await,
        _ => Err(JournalError::Changed),
    }
}

/// Delete only the exact persisted predecessor after a confirmed owner outcome.
/// A stale acknowledgement cannot erase a different decision.
pub async fn clear<T: PartialEq>(
    key: &str,
    request: &T,
    decode: impl Fn(&str) -> Result<T, JournalError>,
) -> Result<(), JournalError> {
    let raw = browser::current(key).await?.ok_or(JournalError::Changed)?;
    if decode(&raw)? != *request {
        return Err(JournalError::Changed);
    }
    browser::exchange(key, Some(&raw), None).await
}
