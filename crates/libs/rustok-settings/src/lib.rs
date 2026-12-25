//! Module settings schema validation, normalization, and localization metadata.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use thiserror::Error;

const MAX_LOCALIZED_FIELD_ID_BYTES: usize = 128;

/// Declarative schema for one module setting.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ModuleSettingSpec {
    #[serde(rename = "type", default)]
    pub value_type: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default, deserialize_with = "deserialize_default")]
    pub default: Option<serde_json::Value>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_options")]
    pub options: Vec<serde_json::Value>,
    #[serde(default)]
    pub object_keys: Vec<String>,
    #[serde(default)]
    pub item_type: Option<String>,
    #[serde(default)]
    pub properties: HashMap<String, ModuleSettingSpec>,
    #[serde(default)]
    pub items: Option<Box<ModuleSettingSpec>>,
}

// TOML permits non-finite floats. The standard JSON value visitor turns them
// into null, which can silently change defaults inside open JSON documents.
struct SchemaValue(serde_json::Value);

impl<'de> Deserialize<'de> for SchemaValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::value::{I128Deserializer, U128Deserializer};
        use serde::de::{Error, MapAccess, SeqAccess, Visitor};
        use serde_json::{Number, Value};

        struct SchemaValueVisitor;

        impl<'de> Visitor<'de> for SchemaValueVisitor {
            type Value = SchemaValue;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON value with finite numbers")
            }

            fn visit_bool<E: Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(SchemaValue(Value::Bool(value)))
            }

            fn visit_i64<E: Error>(self, value: i64) -> Result<Self::Value, E> {
                Ok(SchemaValue(Value::Number(value.into())))
            }

            fn visit_i128<E: Error>(self, value: i128) -> Result<Self::Value, E> {
                Value::deserialize(I128Deserializer::new(value)).map(SchemaValue)
            }

            fn visit_u64<E: Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(SchemaValue(Value::Number(value.into())))
            }

            fn visit_u128<E: Error>(self, value: u128) -> Result<Self::Value, E> {
                Value::deserialize(U128Deserializer::new(value)).map(SchemaValue)
            }

            fn visit_f64<E: Error>(self, value: f64) -> Result<Self::Value, E> {
                Number::from_f64(value)
                    .map(|number| SchemaValue(Value::Number(number)))
                    .ok_or_else(|| {
                        E::custom("settings defaults and options require finite numbers")
                    })
            }

            fn visit_str<E: Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(SchemaValue(Value::String(value.to_owned())))
            }

            fn visit_string<E: Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(SchemaValue(Value::String(value)))
            }

            fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
                Ok(SchemaValue(Value::Null))
            }

            fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
                self.visit_unit()
            }

            fn visit_some<D: serde::Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> Result<Self::Value, D::Error> {
                SchemaValue::deserialize(deserializer)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(SchemaValue(value)) = seq.next_element()? {
                    values.push(value);
                }
                Ok(SchemaValue(Value::Array(values)))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut values = serde_json::Map::new();
                while let Some((key, SchemaValue(value))) = map.next_entry()? {
                    values.insert(key, value);
                }
                Ok(SchemaValue(Value::Object(values)))
            }
        }

        deserializer.deserialize_any(SchemaValueVisitor)
    }
}

fn deserialize_default<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<serde_json::Value>, D::Error> {
    Option::<SchemaValue>::deserialize(deserializer).map(|value| value.map(|value| value.0))
}

fn deserialize_options<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<serde_json::Value>, D::Error> {
    Vec::<SchemaValue>::deserialize(deserializer)
        .map(|values| values.into_iter().map(|SchemaValue(value)| value).collect())
}

impl ModuleSettingSpec {
    /// Validates owner-declared Translation metadata without changing the
    /// settings schema's public Rust shape.
    ///
    /// `localized_fields` maps a stable owner field ID to a schema path.
    /// `sensitive_paths` fences a schema node and all of its descendants from
    /// localization. Localization is therefore explicit opt-in and can be
    /// onboarded independently of legacy `ModuleSettingSpec` struct literals.
    pub fn validate_localization_registry(
        module_slug: &str,
        schema: &HashMap<String, ModuleSettingSpec>,
        localized_fields: &BTreeMap<String, String>,
        sensitive_paths: &BTreeSet<String>,
    ) -> Result<(), ModuleSettingsValidationError> {
        validate_module_settings_schema(module_slug, schema)?;

        for sensitive_path in sensitive_paths {
            resolve_setting_spec(module_slug, schema, sensitive_path)?;
        }

        let mut claimed_paths = HashMap::<String, String>::new();
        for (field_id, path) in localized_fields {
            if field_id != field_id.trim() || !is_valid_setting_field_id(field_id) {
                return Err(invalid_schema(
                    module_slug,
                    path,
                    "localized field IDs must be canonical 1..128 byte stable tokens using ASCII letters, digits, '.', '_' or '-'",
                ));
            }

            if let Some(existing_field_id) = claimed_paths.insert(path.clone(), field_id.clone()) {
                return Err(invalid_schema(
                    module_slug,
                    path,
                    format!("localized path is already claimed by field ID '{existing_field_id}'"),
                ));
            }

            let spec = resolve_setting_spec(module_slug, schema, path)?;
            if spec.value_type.trim() != "string" {
                return Err(invalid_schema(
                    module_slug,
                    path,
                    "localized settings must be string leaves",
                ));
            }
            if !spec.options.is_empty() {
                return Err(invalid_schema(
                    module_slug,
                    path,
                    "localized settings cannot use options because enum/config values are not translatable copy",
                ));
            }
            if let Some(sensitive_path) = sensitive_paths
                .iter()
                .find(|sensitive_path| path_is_at_or_below(path, sensitive_path))
            {
                return Err(invalid_schema(
                    module_slug,
                    path,
                    format!("localized setting is fenced by sensitive path '{sensitive_path}'"),
                ));
            }
        }

        Ok(())
    }

    /// Returns a deterministic `(field_id, schema_path)` inventory for the
    /// owner-declared localized settings registry.
    pub fn localized_field_paths(
        module_slug: &str,
        schema: &HashMap<String, ModuleSettingSpec>,
        localized_fields: &BTreeMap<String, String>,
        sensitive_paths: &BTreeSet<String>,
    ) -> Result<Vec<(String, String)>, ModuleSettingsValidationError> {
        Self::validate_localization_registry(
            module_slug,
            schema,
            localized_fields,
            sensitive_paths,
        )?;
        Ok(localized_fields
            .iter()
            .map(|(field_id, path)| (field_id.clone(), path.clone()))
            .collect())
    }

    /// Extracts only owner-declared localized string values from normalized
    /// settings, keyed by stable field ID.
    ///
    /// Missing optional leaves are omitted. Non-string values, enum/config
    /// options, array-item paths, and sensitivity-fenced paths are rejected by
    /// registry validation before any value can be exposed to Translation.
    pub fn localized_value_snapshot(
        module_slug: &str,
        schema: &HashMap<String, ModuleSettingSpec>,
        localized_fields: &BTreeMap<String, String>,
        sensitive_paths: &BTreeSet<String>,
        settings: serde_json::Value,
    ) -> Result<BTreeMap<String, String>, ModuleSettingsValidationError> {
        Self::validate_localization_registry(
            module_slug,
            schema,
            localized_fields,
            sensitive_paths,
        )?;
        let normalized = normalize_with_validated_schema(module_slug, schema, settings)?;
        let mut snapshot = BTreeMap::new();

        for (field_id, path) in localized_fields {
            if let Some(value) =
                setting_value_at_path(&normalized, path).and_then(serde_json::Value::as_str)
            {
                snapshot.insert(field_id.clone(), value.to_string());
            }
        }

        Ok(snapshot)
    }
}

/// Module-owned settings validation failures.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ModuleSettingsValidationError {
    #[error("Module '{module_slug}' has invalid setting key '{key}'")]
    InvalidKey { module_slug: String, key: String },
    #[error("Module '{module_slug}' setting '{key}' has invalid schema: {reason}")]
    InvalidSchema {
        module_slug: String,
        key: String,
        reason: String,
    },
    #[error("Module '{module_slug}' setting '{key}' is invalid: {reason}")]
    InvalidValue {
        module_slug: String,
        key: String,
        reason: String,
    },
}

pub fn validate_module_settings_schema(
    module_slug: &str,
    schema: &HashMap<String, ModuleSettingSpec>,
) -> Result<(), ModuleSettingsValidationError> {
    let mut entries = schema.iter().collect::<Vec<_>>();
    entries.sort_unstable_by_key(|(key, _)| *key);
    for (key, spec) in entries {
        if !is_valid_setting_key(key) {
            return Err(ModuleSettingsValidationError::InvalidKey {
                module_slug: module_slug.to_string(),
                key: key.clone(),
            });
        }
        validate_setting_spec(module_slug, key, spec)?;
    }
    Ok(())
}

/// Decode a settings document or a single editor field before schema validation.
/// Keep the existing JSON representation (including integral floats) for CAS
/// and receipt identity, but check number tokens before serde_json can round them.
pub fn parse_settings_json(raw: &str) -> Result<serde_json::Value, serde_json::Error> {
    // Only locate numeric tokens here. serde_json owns syntax, Unicode escapes,
    // nesting limits and construction of the document.
    let bytes = raw.as_bytes();
    let mut index = 0;
    let mut corrected = String::new();
    let mut copied = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                index += 1;
                while index < bytes.len() {
                    match bytes[index] {
                        b'"' => {
                            index += 1;
                            break;
                        }
                        b'\\' => index += 2,
                        _ => index += 1,
                    }
                }
            }
            b'-' | b'0'..=b'9' => {
                let start = index;
                index += 1;
                while index < bytes.len()
                    && matches!(bytes[index], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
                {
                    index += 1;
                }
                let token = &raw[start..index];
                if let Some(replacement) = checked_number_token(token)? {
                    corrected.push_str(&raw[copied..start]);
                    corrected.push_str(&replacement);
                    copied = index;
                }
            }
            _ => index += 1,
        }
    }
    if copied == 0 {
        return serde_json::from_str(raw);
    }
    corrected.push_str(&raw[copied..]);
    serde_json::from_str(&corrected)
}

// Keep a float only if its serialized form survives the owner's JSON readback.
// In particular, a receipt must survive decoding by the storage driver's parser.
fn checked_number_token(token: &str) -> Result<Option<String>, serde_json::Error> {
    use serde::de::Error as _;
    let invalid =
        || serde_json::Error::custom("settings integer is out of range or would lose precision");
    if !token.contains(['.', 'e', 'E']) {
        // At most 18 digits always fit in both integer domains.
        if token.len() <= 18 || token.parse::<i64>().is_ok() || token.parse::<u64>().is_ok() {
            return Ok(None);
        }
        return Err(invalid());
    }
    let decoded = token
        .parse::<serde_json::Number>()?
        .as_f64()
        .ok_or_else(invalid)?;
    let value = token.parse::<f64>().map_err(|_| invalid())?;
    if !value.is_finite() {
        return Err(invalid());
    }
    // 2^64 is exactly representable as f64. Express it as an integer power
    // so decimal literal rounding does not obscure the intended boundary.
    const U64_BOUND: f64 = (1_u128 << 64) as f64;
    if value.fract() != 0.0 || value.abs() > U64_BOUND {
        if decoded.fract() == 0.0 && decoded.abs() <= U64_BOUND {
            return Err(invalid());
        }
        return Ok(None);
    }
    if !exact_integral_decimal(token, value) {
        return Err(invalid());
    }
    // Below this limit the canonical decimal spelling with a trailing .0
    // has a significand strictly inside the exact binary integer range.
    // Equality here is deliberately exact: this is readback identity, not
    // approximate numeric comparison. Signed zeros compare equally.
    let exact_readback = decoded.partial_cmp(&value) == Some(std::cmp::Ordering::Equal);
    if exact_readback && value.abs() < 900_719_925_474_099.0 {
        return Ok(None);
    }
    let canonical = serde_json::json!(value).to_string();
    if canonical.parse::<serde_json::Number>()?.as_f64() == Some(value) {
        return Ok((!exact_readback).then_some(canonical));
    }
    // Neither a trailing .0 nor a shortened exponent is safe in this build.
    // Use an integer token so storage and replay read back the exact same value.
    let integer = value as i128;
    if !(i128::from(i64::MIN)..=i128::from(u64::MAX)).contains(&integer) {
        return Err(invalid());
    }
    Ok(Some(integer.to_string()))
}

fn exact_integral_decimal(token: &str, value: f64) -> bool {
    // An integral float can also be the rounded result of a fraction or an
    // overflowing decimal. Compare the decimal significand before accepting it.
    let unsigned = token.trim_start_matches('-');
    let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, "0"));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = whole.bytes().chain(fraction.bytes());
    if value == 0.0 {
        return digits.into_iter().all(|digit| digit == b'0');
    }
    // Large integral floats previously stored as JSON can have a shortest
    // scientific spelling that round-trips to the original binary value.
    if value.abs() >= 9_007_199_254_740_992.0 && token.contains(['e', 'E']) {
        let canonical = serde_json::json!(value).to_string();
        if token == canonical.as_str() {
            return true;
        }
    }
    let Ok(exponent) = exponent.parse::<i64>() else {
        return false;
    };
    let mut expected = (value as i128).unsigned_abs();
    let mut scale = exponent.saturating_sub(fraction.len() as i64);
    let mut digits = digits.rev();
    while scale < 0 {
        if digits.next() != Some(b'0') {
            return false;
        }
        scale += 1;
    }
    while scale > 0 {
        if expected == 0 || !expected.is_multiple_of(10) {
            return false;
        }
        expected /= 10;
        scale -= 1;
    }
    for digit in digits {
        if expected % 10 != u128::from(digit - b'0') {
            return false;
        }
        expected /= 10;
    }
    expected == 0
}

pub fn normalize_module_settings(
    module_slug: &str,
    schema: &HashMap<String, ModuleSettingSpec>,
    settings: serde_json::Value,
) -> Result<serde_json::Value, ModuleSettingsValidationError> {
    validate_module_settings_schema(module_slug, schema)?;
    normalize_with_validated_schema(module_slug, schema, settings)
}

fn normalize_with_validated_schema(
    module_slug: &str,
    schema: &HashMap<String, ModuleSettingSpec>,
    settings: serde_json::Value,
) -> Result<serde_json::Value, ModuleSettingsValidationError> {
    let serde_json::Value::Object(mut settings_object) = settings else {
        return Err(invalid_value(
            module_slug,
            "$root",
            "module settings must be a JSON object",
        ));
    };

    if schema.is_empty() {
        // A module that declares no settings schema accepts no settings.
        // Passing arbitrary keys through would silently persist ungoverned
        // configuration that no schema ever validated.
        if settings_object.is_empty() {
            return Ok(serde_json::Value::Object(settings_object));
        }
        return Err(invalid_value(
            module_slug,
            "$root",
            "module declares no settings schema; settings must be empty",
        ));
    }

    let mut allowed = schema.iter().collect::<Vec<_>>();
    allowed.sort_unstable_by_key(|(key, _)| *key);
    let unknown_key = settings_object
        .keys()
        .filter(|key| !schema.contains_key(*key))
        .min();
    if let Some(key) = unknown_key {
        let allowed_keys = allowed
            .iter()
            .map(|(key, _)| key.as_str())
            .collect::<Vec<_>>();
        return Err(invalid_value(
            module_slug,
            key,
            format!("unknown setting; allowed keys: {}", allowed_keys.join(", ")),
        ));
    }

    let mut normalized = serde_json::Map::new();
    for (key, spec) in allowed {
        match settings_object.remove(key) {
            Some(value) => {
                let value = normalize_setting_value(module_slug, key, spec, value)?;
                normalized.insert(key.clone(), value);
            }
            None if spec.required && spec.default.is_none() => {
                return Err(invalid_value(
                    module_slug,
                    key,
                    "required setting is missing",
                ));
            }
            None => {
                if let Some(default) = spec.default.clone() {
                    // Defaults pass through the same validation and nested
                    // default materialization as user-supplied values.
                    let default = normalize_setting_value(module_slug, key, spec, default)?;
                    normalized.insert(key.clone(), default);
                }
            }
        }
    }

    Ok(serde_json::Value::Object(normalized))
}

fn validate_setting_spec(
    module_slug: &str,
    key: &str,
    spec: &ModuleSettingSpec,
) -> Result<(), ModuleSettingsValidationError> {
    let value_type = spec.value_type.trim();
    if !is_supported_setting_type(value_type) {
        return Err(invalid_schema(
            module_slug,
            key,
            format!("unsupported type '{value_type}'"),
        ));
    }
    if let Some(default) = &spec.default
        && !setting_value_matches_type(value_type, default)
    {
        return Err(invalid_schema(
            module_slug,
            key,
            "default does not match declared type",
        ));
    }
    if spec.min.is_some_and(|value| !value.is_finite())
        || spec.max.is_some_and(|value| !value.is_finite())
    {
        return Err(invalid_schema(module_slug, key, "min/max must be finite"));
    }
    // An integer bound arriving as f64 may already have rounded before this
    // owner receives it. At 2^53, even an apparently exact value could have
    // originated from a different integer (2^53 + 1). Refuse that ambiguous
    // schema instead of validating against an unintended boundary.
    if value_type == "integer"
        && [spec.min, spec.max]
            .into_iter()
            .flatten()
            .any(|bound| bound.abs() >= 9_007_199_254_740_992.0)
    {
        return Err(invalid_schema(
            module_slug,
            key,
            "integer min/max must be strictly within the exact f64 integer range; larger schema boundaries require an exact representation",
        ));
    }
    if let (Some(min), Some(max)) = (spec.min, spec.max)
        && min > max
    {
        return Err(invalid_schema(
            module_slug,
            key,
            format!("min ({min}) must not exceed max ({max})"),
        ));
    }
    if (spec.min.is_some() || spec.max.is_some())
        && !matches!(value_type, "integer" | "number" | "string" | "array")
    {
        return Err(invalid_schema(
            module_slug,
            key,
            "min/max are only supported for string, array, integer, and number",
        ));
    }
    if !spec.options.is_empty() {
        if !matches!(value_type, "string" | "integer" | "number" | "boolean") {
            return Err(invalid_schema(
                module_slug,
                key,
                "options are only supported for scalar string/integer/number/boolean settings",
            ));
        }
        if spec
            .options
            .iter()
            .any(|option| !setting_value_matches_type(value_type, option))
        {
            return Err(invalid_schema(
                module_slug,
                key,
                "all options must match the declared type",
            ));
        }
        for option in &spec.options {
            validate_value_bounds(module_slug, key, spec, option).map_err(|error| match error {
                ModuleSettingsValidationError::InvalidValue { key, reason, .. } => {
                    invalid_schema(module_slug, &key, format!("invalid option: {reason}"))
                }
                error => error,
            })?;
        }
        if let Some(default) = &spec.default
            && !spec.options.iter().any(|option| option == default)
        {
            return Err(invalid_schema(
                module_slug,
                key,
                "default must be one of the declared options",
            ));
        }
    }
    if !spec.object_keys.is_empty() {
        if value_type != "object" {
            return Err(invalid_schema(
                module_slug,
                key,
                "object_keys are only supported for object settings",
            ));
        }
        let mut seen_keys = HashSet::new();
        for object_key in &spec.object_keys {
            if !is_valid_setting_key(object_key) {
                return Err(invalid_schema(
                    module_slug,
                    key,
                    format!("invalid object key '{object_key}'"),
                ));
            }
            if !seen_keys.insert(object_key) {
                return Err(invalid_schema(
                    module_slug,
                    key,
                    format!("duplicate object key '{object_key}'"),
                ));
            }
        }
        if let Some(unknown_key) = spec
            .default
            .as_ref()
            .and_then(serde_json::Value::as_object)
            .and_then(|object| {
                object
                    .keys()
                    .find(|candidate| !spec.object_keys.iter().any(|allowed| allowed == *candidate))
            })
        {
            return Err(invalid_schema(
                module_slug,
                key,
                format!("default contains undeclared object key '{unknown_key}'"),
            ));
        }
    }
    if !spec.properties.is_empty() {
        if value_type != "object" {
            return Err(invalid_schema(
                module_slug,
                key,
                "properties are only supported for object settings",
            ));
        }
        let mut property_keys = spec.properties.keys().cloned().collect::<Vec<_>>();
        property_keys.sort();
        let mut explicit_object_keys = spec.object_keys.clone();
        explicit_object_keys.sort();
        if !spec.object_keys.is_empty() && property_keys != explicit_object_keys {
            return Err(invalid_schema(
                module_slug,
                key,
                "object_keys must match declared properties when both are provided",
            ));
        }
        for property_key in property_keys {
            if !is_valid_setting_key(&property_key) {
                return Err(ModuleSettingsValidationError::InvalidKey {
                    module_slug: module_slug.to_string(),
                    key: format!("{key}.{property_key}"),
                });
            }
            // INVARIANT: property_key originates directly from spec.properties.keys()
            let property_spec = spec
                .properties
                .get(&property_key)
                .expect("sorted property key must exist in schema");
            validate_setting_spec(module_slug, &format!("{key}.{property_key}"), property_spec)?;
        }
    }
    if let Some(item_type) = spec.item_type.as_deref() {
        let item_type = item_type.trim();
        if value_type != "array" {
            return Err(invalid_schema(
                module_slug,
                key,
                "item_type is only supported for array settings",
            ));
        }
        if !is_supported_setting_type(item_type) {
            return Err(invalid_schema(
                module_slug,
                key,
                format!("unsupported array item type '{item_type}'"),
            ));
        }
        if spec
            .default
            .as_ref()
            .and_then(serde_json::Value::as_array)
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|item| !setting_value_matches_type(item_type, item))
            })
        {
            return Err(invalid_schema(
                module_slug,
                key,
                "default array items must match declared item_type",
            ));
        }
    }
    if let Some(items) = &spec.items {
        if value_type != "array" {
            return Err(invalid_schema(
                module_slug,
                key,
                "items are only supported for array settings",
            ));
        }
        validate_setting_spec(module_slug, &format!("{key}[]"), items)?;
        if let Some(item_type) = spec.item_type.as_deref()
            && items.value_type.trim() != item_type.trim()
        {
            return Err(invalid_schema(
                module_slug,
                key,
                "item_type must match items.type when both are provided",
            ));
        }
    }
    // The declared default must itself be a valid value under the full
    // spec (range/length bounds, nested required properties, nested item
    // constraints) — not merely type-shaped. Defaults are materialized
    // into tenant settings, so an out-of-range default is a broken schema.
    if let Some(default) = &spec.default {
        validate_setting_value(module_slug, key, spec, default).map_err(|error| match error {
            ModuleSettingsValidationError::InvalidValue { key, reason, .. } => {
                invalid_schema(module_slug, &key, format!("invalid default: {reason}"))
            }
            error => error,
        })?;
    }
    Ok(())
}

fn validate_setting_value(
    module_slug: &str,
    key: &str,
    spec: &ModuleSettingSpec,
    value: &serde_json::Value,
) -> Result<(), ModuleSettingsValidationError> {
    normalize_setting_value(module_slug, key, spec, value.clone()).map(|_| ())
}

/// Validates one value against its spec and returns the normalized form:
/// nested object properties are checked for unknown keys, required
/// properties are enforced at every depth, nested defaults are
/// materialized, and array items are normalized recursively. Validation
/// and normalization are the same walk so a default can never bypass a
/// constraint that user input must satisfy.
fn normalize_setting_value(
    module_slug: &str,
    key: &str,
    spec: &ModuleSettingSpec,
    value: serde_json::Value,
) -> Result<serde_json::Value, ModuleSettingsValidationError> {
    let value_type = spec.value_type.trim();
    if !setting_value_matches_type(value_type, &value) {
        return Err(invalid_value(
            module_slug,
            key,
            format!("expected {value_type}"),
        ));
    }
    if !spec.options.is_empty() && !spec.options.iter().any(|option| option == &value) {
        let allowed = spec
            .options
            .iter()
            .map(serde_json::Value::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        return Err(invalid_value(
            module_slug,
            key,
            format!("must be one of: {allowed}"),
        ));
    }
    validate_value_bounds(module_slug, key, spec, &value)?;

    match (value_type, value) {
        ("object", serde_json::Value::Object(object)) => {
            normalize_setting_object(module_slug, key, spec, object)
        }
        ("array", serde_json::Value::Array(array)) => {
            normalize_setting_array(module_slug, key, spec, array)
        }
        (_, value) => Ok(value),
    }
}

fn validate_value_bounds(
    module_slug: &str,
    key: &str,
    spec: &ModuleSettingSpec,
    value: &serde_json::Value,
) -> Result<(), ModuleSettingsValidationError> {
    if spec.min.is_none() && spec.max.is_none() {
        return Ok(());
    }
    let value_type = spec.value_type.trim();
    match value_type {
        "integer" | "number" => {
            // Compare JSON integers exactly against the represented f64 bound;
            // converting the value to f64 first rounds integers above 2^53.
            let integer = value
                .as_i64()
                .map(i128::from)
                .or_else(|| value.as_u64().map(i128::from));
            let numeric_value = value
                .as_f64()
                .ok_or_else(|| invalid_value(module_slug, key, format!("expected {value_type}")))?;
            if let Some(min) = spec.min
                && integer.map_or(numeric_value < min, |value| integer_below_bound(value, min))
            {
                return Err(invalid_value(module_slug, key, format!("must be >= {min}")));
            }
            if let Some(max) = spec.max
                && integer.map_or(numeric_value > max, |value| integer_above_bound(value, max))
            {
                return Err(invalid_value(module_slug, key, format!("must be <= {max}")));
            }
        }
        "string" => validate_length(
            module_slug,
            key,
            value
                .as_str()
                .map(|item| item.chars().count())
                .unwrap_or_default() as f64,
            spec,
        )?,
        "array" => validate_length(
            module_slug,
            key,
            value.as_array().map(Vec::len).unwrap_or_default() as f64,
            spec,
        )?,
        _ => {}
    }

    Ok(())
}

fn normalize_setting_object(
    module_slug: &str,
    key: &str,
    spec: &ModuleSettingSpec,
    mut object: serde_json::Map<String, serde_json::Value>,
) -> Result<serde_json::Value, ModuleSettingsValidationError> {
    let allowed_keys = declared_object_keys(spec);
    if !allowed_keys.is_empty() {
        let unknown_key = object
            .keys()
            .filter(|candidate| !allowed_keys.iter().any(|allowed| allowed == *candidate))
            .min();
        if let Some(unknown_key) = unknown_key {
            return Err(invalid_value(
                module_slug,
                key,
                format!(
                    "unknown object key '{unknown_key}'; allowed keys: {}",
                    allowed_keys.join(", ")
                ),
            ));
        }
    }
    if !spec.properties.is_empty() {
        let mut property_keys = spec.properties.keys().cloned().collect::<Vec<_>>();
        property_keys.sort();
        let mut normalized = serde_json::Map::new();
        for property_key in property_keys {
            // INVARIANT: property_key originates directly from spec.properties.keys()
            let property_spec = spec
                .properties
                .get(&property_key)
                .expect("sorted property key must exist in schema");
            let property_path = format!("{key}.{property_key}");
            match object.remove(&property_key) {
                Some(property_value) => {
                    let property_value = normalize_setting_value(
                        module_slug,
                        &property_path,
                        property_spec,
                        property_value,
                    )?;
                    normalized.insert(property_key, property_value);
                }
                None if property_spec.required && property_spec.default.is_none() => {
                    return Err(invalid_value(
                        module_slug,
                        property_path,
                        "required setting is missing",
                    ));
                }
                None => {
                    if let Some(default) = property_spec.default.clone() {
                        let default = normalize_setting_value(
                            module_slug,
                            &property_path,
                            property_spec,
                            default,
                        )?;
                        normalized.insert(property_key, default);
                    }
                }
            }
        }
        return Ok(serde_json::Value::Object(normalized));
    }
    Ok(serde_json::Value::Object(object))
}

fn normalize_setting_array(
    module_slug: &str,
    key: &str,
    spec: &ModuleSettingSpec,
    mut array: Vec<serde_json::Value>,
) -> Result<serde_json::Value, ModuleSettingsValidationError> {
    if let Some(item_type) = declared_item_type(spec)
        && let Some((index, _)) = array
            .iter()
            .enumerate()
            .find(|(_, item)| !setting_value_matches_type(item_type, item))
    {
        return Err(invalid_value(
            module_slug,
            key,
            format!("array item at index {index} must be {item_type}"),
        ));
    }
    if let Some(items) = &spec.items {
        for (index, item) in array.iter_mut().enumerate() {
            *item = normalize_setting_value(
                module_slug,
                &format!("{key}[{index}]"),
                items,
                std::mem::take(item),
            )?;
        }
    }
    Ok(serde_json::Value::Array(array))
}

fn resolve_setting_spec<'a>(
    module_slug: &str,
    schema: &'a HashMap<String, ModuleSettingSpec>,
    path: &str,
) -> Result<&'a ModuleSettingSpec, ModuleSettingsValidationError> {
    if path != path.trim() || path.is_empty() {
        return Err(invalid_schema(
            module_slug,
            path,
            "settings metadata paths must be canonical non-empty dot-separated setting keys",
        ));
    }

    let mut segments = path.split('.');
    // INVARIANT: split on a non-empty string always yields at least one segment
    let root_key = segments
        .next()
        .expect("non-empty settings metadata path must have a root segment");
    if !is_valid_setting_key(root_key) {
        return Err(invalid_schema(
            module_slug,
            path,
            "settings metadata paths must use valid setting-key segments",
        ));
    }

    let mut spec = schema.get(root_key).ok_or_else(|| {
        invalid_schema(
            module_slug,
            path,
            format!("settings metadata path references unknown setting '{root_key}'"),
        )
    })?;

    for segment in segments {
        if !is_valid_setting_key(segment) {
            return Err(invalid_schema(
                module_slug,
                path,
                "settings metadata paths must use valid setting-key segments",
            ));
        }
        if spec.value_type.trim() == "array" {
            return Err(invalid_schema(
                module_slug,
                path,
                "localized settings cannot be declared inside arrays without stable item identity",
            ));
        }
        if spec.value_type.trim() != "object" {
            return Err(invalid_schema(
                module_slug,
                path,
                "settings metadata path cannot descend through a non-object setting",
            ));
        }
        spec = spec.properties.get(segment).ok_or_else(|| {
            invalid_schema(
                module_slug,
                path,
                format!("settings metadata path references undeclared property '{segment}'"),
            )
        })?;
    }

    Ok(spec)
}

fn setting_value_at_path<'a>(
    root: &'a serde_json::Value,
    path: &str,
) -> Option<&'a serde_json::Value> {
    path.split('.').try_fold(root, |value, segment| {
        value.as_object().and_then(|object| object.get(segment))
    })
}

fn path_is_at_or_below(path: &str, ancestor: &str) -> bool {
    path == ancestor
        || path
            .strip_prefix(ancestor)
            .is_some_and(|suffix| suffix.starts_with('.'))
}

// JSON integer values fit in i64/u64, hence i128 leaves room for the
// saturating casts of bounds outside that range. ceil/floor preserve fractional
// bound semantics without rounding the integer value itself.
fn integer_below_bound(value: i128, bound: f64) -> bool {
    value < bound.ceil() as i128
}

fn integer_above_bound(value: i128, bound: f64) -> bool {
    value > bound.floor() as i128
}

fn validate_length(
    module_slug: &str,
    key: &str,
    length: f64,
    spec: &ModuleSettingSpec,
) -> Result<(), ModuleSettingsValidationError> {
    if let Some(min) = spec.min
        && length < min
    {
        return Err(invalid_value(
            module_slug,
            key,
            format!("length must be >= {min}"),
        ));
    }
    if let Some(max) = spec.max
        && length > max
    {
        return Err(invalid_value(
            module_slug,
            key,
            format!("length must be <= {max}"),
        ));
    }
    Ok(())
}

fn declared_object_keys(spec: &ModuleSettingSpec) -> Vec<String> {
    if !spec.properties.is_empty() {
        let mut keys = spec.properties.keys().cloned().collect::<Vec<_>>();
        keys.sort();
        keys
    } else {
        spec.object_keys.clone()
    }
}

fn declared_item_type(spec: &ModuleSettingSpec) -> Option<&str> {
    spec.items
        .as_deref()
        .map(|item| item.value_type.trim())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            spec.item_type
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
}

fn is_valid_setting_key(value: &str) -> bool {
    !value.is_empty()
        && value.starts_with(|character: char| character.is_ascii_lowercase())
        && value.chars().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_'
        })
}

fn is_valid_setting_field_id(value: &str) -> bool {
    if value.is_empty() || value.len() > MAX_LOCALIZED_FIELD_ID_BYTES {
        return false;
    }

    value
        .as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && value
            .as_bytes()
            .last()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && !value.contains("..")
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric()
                || character == '.'
                || character == '_'
                || character == '-'
        })
}

fn is_supported_setting_type(value_type: &str) -> bool {
    matches!(
        value_type,
        "string" | "integer" | "number" | "boolean" | "object" | "array" | "json" | "any"
    )
}

pub fn setting_value_matches_type(value_type: &str, value: &serde_json::Value) -> bool {
    match value_type {
        "string" => value.is_string(),
        "integer" => {
            value.as_i64().is_some()
                || value.as_u64().is_some()
                || value.as_f64().is_some_and(|number| {
                    // A float is an integer setting value only when it is
                    // exactly integral and representable as i64/u64; an
                    // approximate epsilon test would also accept values
                    // that later range checks compare imprecisely.
                    // u64::MAX rounds up to 2^64 as f64, so its upper
                    // boundary must be exclusive.
                    number.fract() == 0.0
                        && number >= i64::MIN as f64
                        && number < 18_446_744_073_709_552_000.0
                })
        }
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        "json" | "any" => true,
        _ => false,
    }
}

fn invalid_schema(
    module_slug: &str,
    key: &str,
    reason: impl Into<String>,
) -> ModuleSettingsValidationError {
    ModuleSettingsValidationError::InvalidSchema {
        module_slug: module_slug.to_string(),
        key: key.to_string(),
        reason: reason.into(),
    }
}

fn invalid_value(
    module_slug: &str,
    key: impl Into<String>,
    reason: impl Into<String>,
) -> ModuleSettingsValidationError {
    ModuleSettingsValidationError::InvalidValue {
        module_slug: module_slug.to_string(),
        key: key.into(),
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_json_checks_original_numbers_at_every_depth() {
        for raw in [
            "-9223372036854775809",
            "18446744073709551616",
            "-9223372036854775809.0",
            "9007199254740993.0",
            "1.00000000000000001",
            "1e-9999",
            "1e9999",
            "-92233720368547758090e-1",
            "1e-9223372036854775808",
        ] {
            assert!(parse_settings_json(raw).is_err(), "{raw}");
            assert!(
                parse_settings_json(&format!(r#"{{"items":[{{"limit":{raw}}}]}}"#)).is_err(),
                "{raw}"
            );
        }
        for raw in [
            "-9223372036854775808",
            "18446744073709551615",
            "9007199254740993",
            "-0",
            "1.0",
            "1e0",
            "0.001e3",
            "1200e-2",
            "-1.500",
            "0.00e-100",
            "-9223372036854775808.0",
            "1.23e+30",
        ] {
            let parsed = parse_settings_json(raw).unwrap();
            assert_eq!(
                parsed,
                serde_json::from_str::<serde_json::Value>(raw).unwrap(),
                "{raw}"
            );
            assert_eq!(parse_settings_json(&parsed.to_string()).unwrap(), parsed);
        }
        let text = r#"{"-9223372036854775809":"Пример \"18446744073709551616\" \\", "nested":[true,null,1.0]}"#;
        assert_eq!(
            parse_settings_json(text).unwrap(),
            serde_json::from_str::<serde_json::Value>(text).unwrap()
        );
        for invalid in ["1-2", "1e+", "01", "\"\\", "[1,]", "0xFF"] {
            assert!(parse_settings_json(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn settings_json_preserves_existing_integral_float_identity() {
        let schema = HashMap::from([(
            "limit".into(),
            ModuleSettingSpec {
                value_type: "integer".into(),
                ..Default::default()
            },
        )]);
        for raw in [r#"{"limit":1.0}"#, r#"{"limit":-9.223372036854776e+18}"#] {
            let old = serde_json::from_str::<serde_json::Value>(raw).unwrap();
            let decoded = parse_settings_json(raw).unwrap();
            let normalized = normalize_module_settings("fixture", &schema, decoded).unwrap();
            assert_eq!(normalized, old);
            assert!(normalized["limit"].is_f64());
            assert_eq!(normalized.to_string(), old.to_string());
        }
        assert!(parse_settings_json(r#"{"limit":-9223372036854775809}"#).is_err());
        let retained = serde_json::json!({
            "limit": -((i64::MAX - 1023) as f64),
            "values": [((i64::MAX - 1023) as f64), 1.0, 18446744073709551615_u64,
                       9007199254740991.0_f64, -9007199254740991.0_f64],
            "text": "-9.223372036854775e+18"
        });
        let parsed = parse_settings_json(&retained.to_string()).unwrap();
        assert_eq!(parsed["limit"].as_f64(), retained["limit"].as_f64());
        assert_eq!(parsed["text"], retained["text"]);
        for (actual, expected) in parsed["values"]
            .as_array()
            .unwrap()
            .iter()
            .zip(retained["values"].as_array().unwrap())
        {
            assert_eq!(actual.as_f64(), expected.as_f64());
        }
        assert_eq!(parsed["values"][2].as_u64(), Some(u64::MAX));
        assert!(parsed["values"][1].is_f64());
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&parsed.to_string()).unwrap(),
            parsed
        );
    }

    #[test]
    fn schema_json_values_reject_nonfinite_floats_and_preserve_valid_documents() {
        use serde::de::value::{Error, F64Deserializer};

        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(SchemaValue::deserialize(F64Deserializer::<Error>::new(value)).is_err());
        }
        let default = serde_json::json!({"items": [null, false, "text", -3, u64::MAX, 1.5]});
        let spec: ModuleSettingSpec = serde_json::from_value(serde_json::json!({
            "type": "json", "default": default
        }))
        .unwrap();
        assert_eq!(spec.default, Some(default));
    }

    #[test]
    fn settings_normalization_and_field_ids_are_independent_of_insertion_order() {
        let schema = [
            (
                "title".to_owned(),
                ModuleSettingSpec {
                    default: Some(serde_json::json!("Original title")),
                    ..string_spec()
                },
            ),
            ("description".to_owned(), string_spec()),
        ];
        let forward = schema.clone().into_iter().collect::<HashMap<_, _>>();
        let reverse = schema.into_iter().rev().collect::<HashMap<_, _>>();
        let localized = BTreeMap::from([
            ("header.title".into(), "title".into()),
            ("header.description".into(), "description".into()),
        ]);
        let input = serde_json::json!({"description": "Original description"});
        let normalized = normalize_module_settings("fixture", &forward, input.clone()).unwrap();
        assert_eq!(
            normalized,
            normalize_module_settings("fixture", &reverse, input).unwrap()
        );
        assert_eq!(
            ModuleSettingSpec::localized_field_paths(
                "fixture",
                &forward,
                &localized,
                &BTreeSet::new()
            )
            .unwrap(),
            ModuleSettingSpec::localized_field_paths(
                "fixture",
                &reverse,
                &localized,
                &BTreeSet::new()
            )
            .unwrap(),
        );
        let mut updated = reverse;
        updated.get_mut("title").unwrap().default = Some(serde_json::json!("New title"));
        assert_eq!(
            normalize_module_settings("fixture", &updated, normalized.clone()).unwrap(),
            normalized
        );
    }

    #[test]
    fn settings_baseline_preserves_normalization_and_error_paths() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../tests/fixtures/settings.json")).unwrap();
        for case in cases {
            let schema = serde_json::from_value(case["schema"].clone());
            if case["error"] == "parse" {
                assert!(schema.is_err());
                continue;
            }
            let result =
                normalize_module_settings("fixture", &schema.unwrap(), case["input"].clone());
            let (kind, key) = match result {
                Ok(value) => {
                    assert_eq!(value, case["normalized"]);
                    continue;
                }
                Err(ModuleSettingsValidationError::InvalidKey { key, .. }) => ("key", key),
                Err(ModuleSettingsValidationError::InvalidSchema { key, .. }) => ("schema", key),
                Err(ModuleSettingsValidationError::InvalidValue { key, .. }) => ("value", key),
            };
            assert_eq!(case["error"], kind);
            assert_eq!(case["key"], key);
        }
    }

    #[test]
    fn settings_baseline_distinguishes_json_and_owner_limits() {
        let mut spec = ModuleSettingSpec {
            value_type: "integer".into(),
            ..Default::default()
        };
        for bound in [
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
            -9_007_199_254_740_992.0,
        ] {
            spec.min = Some(bound);
            let schema = HashMap::from([("limit".into(), spec.clone())]);
            assert!(matches!(
                validate_module_settings_schema("fixture", &schema),
                Err(ModuleSettingsValidationError::InvalidSchema { .. })
            ));
        }
        for raw in ["NaN", "Infinity", "1e999"] {
            assert!(serde_json::from_str::<serde_json::Value>(raw).is_err());
        }
        let schema = HashMap::from([(
            "data".into(),
            ModuleSettingSpec {
                value_type: "json".into(),
                ..Default::default()
            },
        )]);
        let large = serde_json::json!({"data": "x".repeat(1024 * 1024)});
        assert_eq!(
            normalize_module_settings("fixture", &schema, large.clone()).unwrap(),
            large
        );
        let nested = |depth| format!(r#"{{"data":{}0{}}}"#, "[".repeat(depth), "]".repeat(depth));
        assert!(serde_json::from_str::<serde_json::Value>(&nested(126)).is_ok());
        assert!(serde_json::from_str::<serde_json::Value>(&nested(127)).is_err());
    }

    fn string_spec() -> ModuleSettingSpec {
        ModuleSettingSpec {
            value_type: "string".to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn legacy_struct_literal_shape_is_unchanged() {
        let _spec = ModuleSettingSpec {
            value_type: "string".to_string(),
            required: false,
            default: None,
            description: None,
            min: None,
            max: None,
            options: Vec::new(),
            object_keys: Vec::new(),
            item_type: None,
            properties: HashMap::new(),
            items: None,
        };
    }

    #[test]
    fn nested_schema_validates_real_property_keys_not_diagnostic_paths() {
        let schema = HashMap::from([(
            "hero".to_string(),
            ModuleSettingSpec {
                value_type: "object".to_string(),
                properties: HashMap::from([("title".to_string(), string_spec())]),
                ..Default::default()
            },
        )]);

        assert!(validate_module_settings_schema("storefront", &schema).is_ok());
    }

    #[test]
    fn localized_registry_inventory_and_snapshot_are_stable() {
        let schema = HashMap::from([(
            "hero".to_string(),
            ModuleSettingSpec {
                value_type: "object".to_string(),
                properties: HashMap::from([
                    ("title".to_string(), string_spec()),
                    ("url".to_string(), string_spec()),
                ]),
                ..Default::default()
            },
        )]);
        let localized_fields = BTreeMap::from([(
            "storefront.hero.title".to_string(),
            "hero.title".to_string(),
        )]);
        let sensitive_paths = BTreeSet::new();

        let fields = ModuleSettingSpec::localized_field_paths(
            "storefront",
            &schema,
            &localized_fields,
            &sensitive_paths,
        )
        .unwrap();
        assert_eq!(
            fields,
            vec![(
                "storefront.hero.title".to_string(),
                "hero.title".to_string()
            )]
        );

        let snapshot = ModuleSettingSpec::localized_value_snapshot(
            "storefront",
            &schema,
            &localized_fields,
            &sensitive_paths,
            serde_json::json!({"hero": {"title": "Hello", "url": "/sale"}}),
        )
        .unwrap();
        assert_eq!(
            snapshot.get("storefront.hero.title").map(String::as_str),
            Some("Hello")
        );
        assert_eq!(snapshot.len(), 1);
    }

    #[test]
    fn sensitive_parent_blocks_localized_descendant() {
        let schema = HashMap::from([(
            "credentials".to_string(),
            ModuleSettingSpec {
                value_type: "object".to_string(),
                properties: HashMap::from([("label".to_string(), string_spec())]),
                ..Default::default()
            },
        )]);
        let localized_fields = BTreeMap::from([(
            "payments.credentials.label".to_string(),
            "credentials.label".to_string(),
        )]);
        let sensitive_paths = BTreeSet::from(["credentials".to_string()]);

        let error = ModuleSettingSpec::validate_localization_registry(
            "payments",
            &schema,
            &localized_fields,
            &sensitive_paths,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ModuleSettingsValidationError::InvalidSchema { ref reason, .. }
                if reason.contains("sensitive path")
        ));
    }

    #[test]
    fn localized_enum_is_rejected() {
        let schema = HashMap::from([(
            "mode".to_string(),
            ModuleSettingSpec {
                value_type: "string".to_string(),
                options: vec![serde_json::json!("compact"), serde_json::json!("full")],
                ..Default::default()
            },
        )]);
        let localized_fields = BTreeMap::from([("checkout.mode".to_string(), "mode".to_string())]);

        let error = ModuleSettingSpec::validate_localization_registry(
            "checkout",
            &schema,
            &localized_fields,
            &BTreeSet::new(),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ModuleSettingsValidationError::InvalidSchema { ref reason, .. }
                if reason.contains("enum/config")
        ));
    }

    #[test]
    fn localized_non_string_is_rejected() {
        let schema = HashMap::from([(
            "count".to_string(),
            ModuleSettingSpec {
                value_type: "integer".to_string(),
                ..Default::default()
            },
        )]);
        let localized_fields =
            BTreeMap::from([("storefront.count".to_string(), "count".to_string())]);

        let error = ModuleSettingSpec::validate_localization_registry(
            "storefront",
            &schema,
            &localized_fields,
            &BTreeSet::new(),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ModuleSettingsValidationError::InvalidSchema { ref reason, .. }
                if reason.contains("string leaves")
        ));
    }

    #[test]
    fn localized_array_items_are_rejected_without_stable_item_identity() {
        let schema = HashMap::from([(
            "slides".to_string(),
            ModuleSettingSpec {
                value_type: "array".to_string(),
                items: Some(Box::new(ModuleSettingSpec {
                    value_type: "object".to_string(),
                    properties: HashMap::from([("title".to_string(), string_spec())]),
                    ..Default::default()
                })),
                ..Default::default()
            },
        )]);
        let localized_fields = BTreeMap::from([(
            "storefront.slide.title".to_string(),
            "slides.title".to_string(),
        )]);

        let error = ModuleSettingSpec::validate_localization_registry(
            "storefront",
            &schema,
            &localized_fields,
            &BTreeSet::new(),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ModuleSettingsValidationError::InvalidSchema { ref reason, .. }
                if reason.contains("inside arrays")
        ));
    }

    #[test]
    fn duplicate_localized_paths_are_rejected() {
        let schema = HashMap::from([("title".to_string(), string_spec())]);
        let localized_fields = BTreeMap::from([
            ("storefront.title.primary".to_string(), "title".to_string()),
            (
                "storefront.title.secondary".to_string(),
                "title".to_string(),
            ),
        ]);

        let error = ModuleSettingSpec::validate_localization_registry(
            "storefront",
            &schema,
            &localized_fields,
            &BTreeSet::new(),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ModuleSettingsValidationError::InvalidSchema { ref reason, .. }
                if reason.contains("already claimed")
        ));
    }

    #[test]
    fn localized_field_id_must_be_canonical_and_bounded() {
        let schema = HashMap::from([("title".to_string(), string_spec())]);

        for field_id in [" bad", "bad..path", ".bad", "bad.", "bad/path"] {
            let localized_fields = BTreeMap::from([(field_id.to_string(), "title".to_string())]);
            assert!(
                ModuleSettingSpec::validate_localization_registry(
                    "storefront",
                    &schema,
                    &localized_fields,
                    &BTreeSet::new(),
                )
                .is_err()
            );
        }
    }

    #[test]
    fn unknown_localized_path_is_rejected() {
        let schema = HashMap::from([("title".to_string(), string_spec())]);
        let localized_fields =
            BTreeMap::from([("storefront.subtitle".to_string(), "subtitle".to_string())]);

        let error = ModuleSettingSpec::validate_localization_registry(
            "storefront",
            &schema,
            &localized_fields,
            &BTreeSet::new(),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ModuleSettingsValidationError::InvalidSchema { ref reason, .. }
                if reason.contains("unknown setting")
        ));
    }

    #[test]
    fn unknown_schema_keyword_is_rejected_by_serde_deny_unknown_fields() {
        let json_with_shape = serde_json::json!({
            "type": "object",
            "shape": { "title": { "type": "string" } }
        });
        let result: Result<ModuleSettingSpec, _> = serde_json::from_value(json_with_shape);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("unknown field `shape`"),
            "expected unknown field error, got: {err}"
        );

        let json_with_additional = serde_json::json!({
            "type": "object",
            "additional_properties": { "type": "string" }
        });
        let result: Result<ModuleSettingSpec, _> = serde_json::from_value(json_with_additional);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("unknown field `additional_properties`"),
            "expected unknown field error, got: {err}"
        );
    }

    #[test]
    fn non_snake_case_setting_keys_are_rejected() {
        for invalid_key in [
            "postsPerPage",
            "ShowAuthor",
            "kebab-case",
            "_leading_underscore",
            "123number",
        ] {
            let schema = HashMap::from([(
                invalid_key.to_string(),
                ModuleSettingSpec {
                    value_type: "string".to_string(),
                    ..Default::default()
                },
            )]);
            let result = validate_module_settings_schema("test_mod", &schema);
            assert!(
                matches!(result, Err(ModuleSettingsValidationError::InvalidKey { ref key, .. }) if key == invalid_key),
                "expected InvalidKey for '{invalid_key}', got: {result:?}"
            );
        }
    }

    #[test]
    fn empty_schema_rejects_nonempty_settings() {
        let schema = HashMap::new();
        assert!(matches!(
            normalize_module_settings("test_mod", &schema, serde_json::json!({"free": 1})),
            Err(ModuleSettingsValidationError::InvalidValue { .. })
        ));
        assert_eq!(
            normalize_module_settings("test_mod", &schema, serde_json::json!({})).unwrap(),
            serde_json::json!({})
        );
    }

    #[test]
    fn nested_required_properties_and_defaults_are_enforced() {
        let schema = HashMap::from([(
            "hero".to_string(),
            ModuleSettingSpec {
                value_type: "object".to_string(),
                properties: HashMap::from([
                    (
                        "title".to_string(),
                        ModuleSettingSpec {
                            value_type: "string".to_string(),
                            required: true,
                            ..Default::default()
                        },
                    ),
                    (
                        "cta".to_string(),
                        ModuleSettingSpec {
                            value_type: "string".to_string(),
                            default: Some(serde_json::json!("Shop now")),
                            ..Default::default()
                        },
                    ),
                ]),
                ..Default::default()
            },
        )]);

        // Missing required nested property is rejected.
        assert!(matches!(
            normalize_module_settings(
                "storefront",
                &schema,
                serde_json::json!({"hero": {"cta": "Go"}})
            ),
            Err(ModuleSettingsValidationError::InvalidValue { .. })
        ));

        // Nested default is materialized.
        let normalized = normalize_module_settings(
            "storefront",
            &schema,
            serde_json::json!({"hero": {"title": "Hello"}}),
        )
        .unwrap();
        assert_eq!(
            normalized,
            serde_json::json!({"hero": {"title": "Hello", "cta": "Shop now"}})
        );
    }

    #[test]
    fn numeric_bounds_compare_large_json_integers_without_rounding() {
        for value_type in ["integer", "number"] {
            let schema = HashMap::from([(
                "limit".to_string(),
                ModuleSettingSpec {
                    value_type: value_type.to_string(),
                    min: Some(-9_007_199_254_740_991.0),
                    max: Some(9_007_199_254_740_991.0),
                    ..Default::default()
                },
            )]);
            for value in [
                serde_json::json!(9_007_199_254_740_993_u64),
                serde_json::json!(-9_007_199_254_740_993_i64),
            ] {
                assert!(
                    normalize_module_settings("test", &schema, serde_json::json!({"limit": value}))
                        .is_err()
                );
            }
            assert!(
                normalize_module_settings(
                    "test",
                    &schema,
                    serde_json::json!({"limit": 9_007_199_254_740_991_u64}),
                )
                .is_ok()
            );
        }
    }

    #[test]
    fn integer_schema_rejects_ambiguous_large_bounds() {
        for bound in [9_007_199_254_740_992.0, -9_007_199_254_740_992.0] {
            for is_min in [true, false] {
                let schema = HashMap::from([(
                    "limit".to_string(),
                    ModuleSettingSpec {
                        value_type: "integer".into(),
                        min: is_min.then_some(bound),
                        max: (!is_min).then_some(bound),
                        ..Default::default()
                    },
                )]);
                assert!(validate_module_settings_schema("test", &schema).is_err());
            }
        }
        let number_schema = HashMap::from([(
            "limit".to_string(),
            ModuleSettingSpec {
                value_type: "number".into(),
                max: Some(9_007_199_254_740_992.0),
                ..Default::default()
            },
        )]);
        assert!(
            normalize_module_settings(
                "test",
                &number_schema,
                serde_json::json!({"limit": 9_007_199_254_740_993_u64}),
            )
            .is_err()
        );
    }

    #[test]
    fn integer_float_range_and_fractional_bounds_are_exact() {
        assert!(!setting_value_matches_type(
            "integer",
            &serde_json::json!(2.0_f64.powi(64)),
        ));
        assert!(setting_value_matches_type(
            "integer",
            &serde_json::json!(u64::MAX)
        ));
        assert!(integer_below_bound(-2, -1.5));
        assert!(!integer_below_bound(-1, -1.5));
        assert!(integer_above_bound(2, 1.5));
        assert!(!integer_above_bound(1, 1.5));
        assert!(!integer_above_bound(i128::from(u64::MAX), f64::MAX));
        assert!(!integer_below_bound(i128::from(i64::MIN), -f64::MAX));
        let schema = HashMap::from([(
            "limit".to_string(),
            ModuleSettingSpec {
                value_type: "number".into(),
                min: Some(f64::NAN),
                ..Default::default()
            },
        )]);
        assert!(validate_module_settings_schema("test", &schema).is_err());
    }

    #[test]
    fn out_of_range_default_is_an_invalid_schema() {
        let schema = HashMap::from([(
            "limit".to_string(),
            ModuleSettingSpec {
                value_type: "integer".to_string(),
                min: Some(1.0),
                max: Some(10.0),
                default: Some(serde_json::json!(42)),
                ..Default::default()
            },
        )]);
        assert!(matches!(
            validate_module_settings_schema("test_mod", &schema),
            Err(ModuleSettingsValidationError::InvalidSchema { .. })
        ));
    }
}
