//! Shared admission policy for all runtime-defined field schemas and values.
use super::{
    CustomFieldsSchema, FieldDefinition, FieldErrorCode, FieldType, FieldValidationError,
    FlexError, is_valid_field_key, is_valid_locale_key,
};
use serde_json::Value;

const MAX_VALUE_PAYLOAD_BYTES: usize = 1024 * 1024;
pub(super) const MAX_FIELD_VALUE_BYTES: usize = 256 * 1024;
const MAX_VALUE_NODES: usize = 4096;
const MAX_CONTAINER_DEPTH: usize = 16;
const MAX_PATTERN_BYTES: usize = 1024;
const MAX_SELECT_OPTIONS: usize = 256;
const MAX_LOCALIZED_TEXT_ENTRIES: usize = 128;
const MAX_LOCALIZED_TEXT_BYTES: usize = 4096;

pub(super) fn compile_field_pattern(pattern: &str) -> Result<regex::Regex, String> {
    if pattern.trim().is_empty() {
        return Err("pattern must not be empty".into());
    }
    if pattern.len() > MAX_PATTERN_BYTES {
        return Err(format!("pattern exceeds {MAX_PATTERN_BYTES} bytes"));
    }
    regex::RegexBuilder::new(pattern)
        .size_limit(256 * 1024)
        .dfa_size_limit(256 * 1024)
        .build()
        .map_err(|error| error.to_string())
}

/// Bound the whole decoded payload before merging, stripping, applying defaults or matching patterns.
/// Bytes count UTF-8 string/key content plus a fixed cost per value; depth counts arrays AND objects.
pub fn validate_value_payload(value: &Value) -> Result<(), FieldValidationError> {
    validate_budget("$", value, MAX_VALUE_PAYLOAD_BYTES)
}

pub(super) fn validate_field_budget(key: &str, value: &Value) -> Result<(), FieldValidationError> {
    validate_budget(key, value, MAX_FIELD_VALUE_BYTES)
}

fn validate_budget(key: &str, value: &Value, max_bytes: usize) -> Result<(), FieldValidationError> {
    fn visit(
        value: &Value,
        depth: usize,
        nodes: &mut usize,
        bytes: &mut usize,
        max_bytes: usize,
    ) -> Result<(), FieldErrorCode> {
        if depth > MAX_CONTAINER_DEPTH {
            return Err(FieldErrorCode::NestingTooDeep);
        }
        *nodes += 1;
        *bytes = bytes.saturating_add(16);
        if let Value::String(text) = value {
            *bytes = bytes.saturating_add(text.len());
        }
        if *nodes > MAX_VALUE_NODES || *bytes > max_bytes {
            return Err(FieldErrorCode::TooLong);
        }
        match value {
            Value::Array(values) => {
                for value in values {
                    visit(value, depth + 1, nodes, bytes, max_bytes)?;
                }
            }
            Value::Object(values) => {
                for (key, value) in values {
                    *bytes = bytes.saturating_add(key.len());
                    visit(value, depth + 1, nodes, bytes, max_bytes)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    visit(value, 0, &mut 0, &mut 0, max_bytes).map_err(|error_code| FieldValidationError {
        field_key: key.to_string(),
        message: format!("Field '{key}' exceeds JSON resource limits ({max_bytes} bytes budget, {MAX_VALUE_NODES} nodes, depth {MAX_CONTAINER_DEPTH})"),
        error_code,
    })
}

pub fn validate_definition_shape(definition: &FieldDefinition) -> Result<(), FlexError> {
    if !is_valid_field_key(&definition.field_key) || definition.position < 0 {
        return Err(FlexError::InvalidFieldKey(
            "invalid field key or negative position".into(),
        ));
    }
    validate_localized_text_map(&definition.field_key, "labels", &definition.label, true)?;
    let mut text_bytes = localized_text_bytes(&definition.label);

    if let Some(description) = &definition.description {
        validate_localized_text_map(&definition.field_key, "descriptions", description, false)?;
        text_bytes = text_bytes.saturating_add(localized_text_bytes(description));
    }

    if let Some(validation) = &definition.validation {
        if let Some(error_message) = &validation.error_message {
            validate_localized_text_map(
                &definition.field_key,
                "validation error messages",
                error_message,
                false,
            )?;
            text_bytes = text_bytes.saturating_add(localized_text_bytes(error_message));
        }

        validate_numeric_rule_shape(definition, validation)?;

        if let (Some(min), Some(max)) = (validation.min, validation.max)
            && min > max
        {
            return Err(FlexError::InvalidFieldKey(format!(
                "field '{}' validation min must not exceed max",
                definition.field_key
            )));
        }

        if let Some(pattern) = &validation.pattern {
            if pattern.trim().is_empty() {
                return Err(FlexError::InvalidFieldKey(format!(
                    "field '{}' pattern validation must not be empty",
                    definition.field_key
                )));
            }

            if !definition.field_type.supports_pattern() {
                return Err(FlexError::InvalidFieldKey(format!(
                    "field '{}' type does not support pattern validation",
                    definition.field_key
                )));
            }

            if let Err(error) = compile_field_pattern(pattern) {
                return Err(FlexError::InvalidFieldKey(format!(
                    "field '{}' pattern validation is not a valid regular expression: {}",
                    definition.field_key, error
                )));
            }
        }

        if definition.field_type.requires_options() {
            let options = validation
                .options
                .as_ref()
                .filter(|options| !options.is_empty());
            let Some(options) = options else {
                return Err(FlexError::InvalidFieldKey(format!(
                    "field '{}' type requires non-empty select options",
                    definition.field_key
                )));
            };

            if options.len() > MAX_SELECT_OPTIONS {
                return Err(FlexError::InvalidFieldKey(format!(
                    "field '{}' exceeds maximum select options ({MAX_SELECT_OPTIONS})",
                    definition.field_key
                )));
            }
            if definition.field_type == FieldType::MultiSelect
                && validation.min.is_some_and(|min| min > options.len() as f64)
            {
                return Err(FlexError::InvalidFieldKey(format!(
                    "field '{}' minimum selections exceeds available options",
                    definition.field_key
                )));
            }
            let mut option_values = std::collections::HashSet::new();
            for option in options {
                if !is_valid_field_key(&option.value) {
                    return Err(FlexError::InvalidFieldKey(format!(
                        "field '{}' has an invalid select option identifier",
                        definition.field_key
                    )));
                }

                if !option_values.insert(option.value.as_str()) {
                    return Err(FlexError::InvalidFieldKey(format!(
                        "field '{}' select option values must be unique",
                        definition.field_key
                    )));
                }

                validate_localized_text_map(
                    &definition.field_key,
                    "select option labels",
                    &option.label,
                    true,
                )?;
                text_bytes = text_bytes.saturating_add(localized_text_bytes(&option.label));
                if text_bytes > MAX_FIELD_VALUE_BYTES {
                    return Err(FlexError::InvalidFieldKey(format!(
                        "field '{}' localized definition text exceeds size limit",
                        definition.field_key
                    )));
                }
            }
        } else if validation.options.is_some() {
            return Err(FlexError::InvalidFieldKey(format!(
                "field '{}' type does not support select options",
                definition.field_key
            )));
        }
    } else if definition.field_type.requires_options() {
        return Err(FlexError::InvalidFieldKey(format!(
            "field '{}' type requires select options",
            definition.field_key
        )));
    }

    if text_bytes > MAX_FIELD_VALUE_BYTES {
        return Err(FlexError::InvalidFieldKey(format!(
            "field '{}' localized definition text exceeds size limit",
            definition.field_key
        )));
    }
    if let Some(default_value) = &definition.default_value {
        // Validate even inactive definitions: reactivation must not expose an invalid default.
        validate_field_budget(&definition.field_key, default_value)
            .map_err(|error| FlexError::ValidationFailed(vec![error]))?;
        let mut candidate = definition.clone();
        candidate.is_active = true;
        let schema = CustomFieldsSchema::new(vec![candidate]);
        let metadata = serde_json::json!({ definition.field_key.clone(): default_value.clone() });
        if let Some(error) = schema.validate(&metadata).into_iter().next() {
            return Err(FlexError::InvalidFieldKey(format!(
                "field '{}' default value is invalid: {}",
                definition.field_key, error.message
            )));
        }
    }

    Ok(())
}

/// Validate localized text maps (e.g. labels, descriptions, error messages).
///
/// Both mandatory maps (`require_non_empty_map = true`) and optional maps that were explicitly
/// provided as `Some(map)` (`require_non_empty_map = false`) must not be empty, but they produce
/// distinct error messages for clearer client feedback.
fn validate_localized_text_map(
    field_key: &str,
    label: &str,
    values: &std::collections::HashMap<String, String>,
    require_non_empty_map: bool,
) -> Result<(), FlexError> {
    if values.is_empty() {
        if require_non_empty_map {
            return Err(FlexError::InvalidFieldKey(format!(
                "field '{field_key}' must have at least one localized {label}"
            )));
        } else {
            return Err(FlexError::InvalidFieldKey(format!(
                "field '{field_key}' {label} must not be an empty localized map"
            )));
        }
    }

    if values.len() > MAX_LOCALIZED_TEXT_ENTRIES {
        return Err(FlexError::InvalidFieldKey(format!(
            "field '{field_key}' {label} exceeds {MAX_LOCALIZED_TEXT_ENTRIES} locales"
        )));
    }
    for (locale, value) in values {
        if !is_valid_locale_key(locale)
            || value.trim().is_empty()
            || value.len() > MAX_LOCALIZED_TEXT_BYTES
        {
            return Err(FlexError::InvalidFieldKey(format!(
                "field '{field_key}' {label} must have normalized locale keys and non-empty values within the text size limit"
            )));
        }
    }

    Ok(())
}

fn validate_numeric_rule_shape(
    definition: &FieldDefinition,
    validation: &super::ValidationRule,
) -> Result<(), FlexError> {
    let has_min_max = validation.min.is_some() || validation.max.is_some();
    if !has_min_max {
        return Ok(());
    }

    if !matches!(
        definition.field_type,
        FieldType::Text
            | FieldType::Textarea
            | FieldType::Phone
            | FieldType::Url
            | FieldType::Email
            | FieldType::Integer
            | FieldType::Decimal
            | FieldType::MultiSelect
    ) {
        return Err(FlexError::InvalidFieldKey(format!(
            "field '{}' type does not support min/max validation",
            definition.field_key
        )));
    }

    for (name, value) in [("min", validation.min), ("max", validation.max)] {
        if let Some(value) = value {
            if !value.is_finite() {
                return Err(FlexError::InvalidFieldKey(format!(
                    "field '{}' validation {name} must be finite",
                    definition.field_key
                )));
            }

            if matches!(
                definition.field_type,
                FieldType::Text
                    | FieldType::Textarea
                    | FieldType::Phone
                    | FieldType::Url
                    | FieldType::Email
                    | FieldType::MultiSelect
            ) && (value < 0.0 || value.fract() != 0.0 || value > MAX_FIELD_VALUE_BYTES as f64)
            {
                return Err(FlexError::InvalidFieldKey(format!(
                    "field '{}' validation {name} must be a non-negative whole number within the value size limit",
                    definition.field_key
                )));
            }
        }
    }

    if definition.field_type == FieldType::Integer {
        let min = validation.min.unwrap_or(i64::MIN as f64).ceil();
        let max = validation.max.unwrap_or((1_u64 << 63) as f64).floor();
        if min >= (1_u64 << 63) as f64 || max < i64::MIN as f64 || min > max {
            return Err(FlexError::InvalidFieldKey(format!(
                "field '{}' integer range contains no valid i64 values",
                definition.field_key
            )));
        }
    }
    Ok(())
}

fn localized_text_bytes(values: &std::collections::HashMap<String, String>) -> usize {
    values.iter().fold(0_usize, |size, (locale, value)| {
        size.saturating_add(locale.len())
            .saturating_add(value.len())
    })
}

/// Without a donor-owned migration proof, admit only evolutions that preserve the
/// meaning and admissibility of existing values. A required field can be enabled
/// with a valid non-null default (filled on the next exact-locale write).
pub fn validate_definition_evolution(
    before: &FieldDefinition,
    after: &FieldDefinition,
) -> Result<(), FlexError> {
    validate_definition_shape(after)?;
    let migration_needed = |reason: &str| {
        FlexError::InvalidFieldKey(format!(
            "field '{}' requires an explicit data migration: {reason}",
            before.field_key
        ))
    };
    if before.field_key != after.field_key
        || before.field_type != after.field_type
        || before.is_localized != after.is_localized
    {
        return Err(migration_needed(
            "field key, type and localization scope are immutable",
        ));
    }
    if after.is_required
        && (!before.is_required || (!before.is_active && after.is_active))
        && after.default_value.as_ref().is_none_or(Value::is_null)
    {
        return Err(migration_needed(
            "making a field required needs a valid default",
        ));
    }
    // Narrowing any existing constraint can invalidate persisted values, including
    // values hidden while a definition is inactive.
    let old = before.validation.as_ref();
    let new = after.validation.as_ref();
    let old_min = old.and_then(|rule| rule.min);
    let new_min = new.and_then(|rule| rule.min);
    let old_max = old.and_then(|rule| rule.max);
    let new_max = new.and_then(|rule| rule.max);
    if new_min.is_some_and(|min| old_min.is_none_or(|old| min > old))
        || new_max.is_some_and(|max| old_max.is_none_or(|old| max < old))
    {
        return Err(migration_needed("narrowing min/max constraints"));
    }
    let old_pattern = old.and_then(|rule| rule.pattern.as_deref());
    let new_pattern = new.and_then(|rule| rule.pattern.as_deref());
    if new_pattern.is_some() && new_pattern != old_pattern {
        return Err(migration_needed("adding or changing a validation pattern"));
    }
    if let Some(old_options) = old.and_then(|rule| rule.options.as_ref()) {
        let new_options = new.and_then(|rule| rule.options.as_ref());
        if old_options.iter().any(|old_option| {
            !new_options.is_some_and(|options| {
                options
                    .iter()
                    .any(|option| option.value == old_option.value)
            })
        }) {
            return Err(migration_needed("removing or renaming a select option"));
        }
    } else if after.field_type.requires_options() {
        return Err(migration_needed("legacy select has no proven option set"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field_schema::{SelectOption, ValidationRule};
    use serde_json::json;

    fn definition(kind: FieldType) -> FieldDefinition {
        FieldDefinition {
            field_key: "field".into(),
            field_type: kind,
            label: [("en".into(), "Field".into())].into_iter().collect(),
            description: None,
            is_localized: false,
            is_required: false,
            default_value: None,
            validation: None,
            position: 0,
            is_active: true,
        }
    }

    fn option(value: &str) -> SelectOption {
        SelectOption {
            value: value.into(),
            label: [("en".into(), value.into())].into_iter().collect(),
        }
    }

    #[test]
    fn malformed_definition_rejected_even_inactive_and_without_value() {
        let mut field = definition(FieldType::Integer);
        field.is_active = false;
        field.default_value = Some(json!("not an integer"));
        assert!(validate_definition_shape(&field).is_err());
        field.default_value = None;
        field.validation = Some(ValidationRule {
            min: Some(f64::NAN),
            ..Default::default()
        });
        assert!(validate_definition_shape(&field).is_err());
        field.validation = None;
        field.position = -1;
        assert!(validate_definition_shape(&field).is_err());
        field.position = 0;
        field.label.clear();
        assert!(validate_definition_shape(&field).is_err());
    }

    #[test]
    fn select_definition_and_values_cannot_bypass_options_or_unique_count() {
        let mut field = definition(FieldType::MultiSelect);
        assert!(validate_definition_shape(&field).is_err());
        field.validation = Some(ValidationRule {
            min: Some(2.0),
            options: Some(vec![option("yes"), option("yes")]),
            ..Default::default()
        });
        assert!(validate_definition_shape(&field).is_err());
        field.validation.as_mut().unwrap().options = Some(vec![option("yes"), option("no")]);
        assert!(validate_definition_shape(&field).is_ok());
        let schema = CustomFieldsSchema::new(vec![field]);
        assert!(!schema.validate(&json!({"field": ["yes","yes"]})).is_empty());
        assert!(schema.validate(&json!({"field": ["yes","no"]})).is_empty());
    }

    #[test]
    fn rejects_scalar_and_bounded_payloads_without_breaking_common_json_objects() {
        let schema = CustomFieldsSchema::new(vec![definition(FieldType::Json)]);
        assert!(!schema.validate(&json!(null)).is_empty());
        assert!(!schema.validate(&json!([])).is_empty());
        assert!(
            schema
                .validate(&json!({"field": {"items":[{"id":1}]}}))
                .is_empty()
        );
        let mut nested = json!(1);
        for _ in 0..MAX_CONTAINER_DEPTH + 1 {
            nested = json!([nested]);
        }
        assert!(!schema.validate(&json!({"field": nested})).is_empty());
        assert!(
            !schema
                .validate(&json!({"field": vec![0; MAX_VALUE_NODES]}))
                .is_empty()
        );
        assert!(
            !schema
                .validate(&json!({"field": "x".repeat(MAX_FIELD_VALUE_BYTES)}))
                .is_empty()
        );
        assert!(
            validate_value_payload(&json!({"unknown": "x".repeat(MAX_VALUE_PAYLOAD_BYTES)}))
                .is_err()
        );
    }

    #[test]
    fn patterns_urls_and_dates_are_bounded_and_validated() {
        let mut field = definition(FieldType::Text);
        field.validation = Some(ValidationRule {
            pattern: Some("a".repeat(MAX_PATTERN_BYTES + 1)),
            ..Default::default()
        });
        assert!(validate_definition_shape(&field).is_err());
        assert!(
            !CustomFieldsSchema::new(vec![field])
                .validate(&json!({"field":"a"}))
                .is_empty()
        );
        let schema = CustomFieldsSchema::new(vec![definition(FieldType::Url)]);
        for url in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https://user:password@example.com",
        ] {
            assert!(!schema.validate(&json!({"field":url})).is_empty());
        }
        assert!(
            schema
                .validate(&json!({"field":"https://example.com"}))
                .is_empty()
        );
        let schema = CustomFieldsSchema::new(vec![definition(FieldType::Date)]);
        assert!(!schema.validate(&json!({"field":"2026-2-1"})).is_empty());
        assert!(!schema.validate(&json!({"field":"2026-02-29"})).is_empty());
        assert!(schema.validate(&json!({"field":"2024-02-29"})).is_empty());
    }

    #[test]
    fn evolution_preserves_scope_and_existing_value_admission() {
        let mut before = definition(FieldType::Text);
        before.validation = Some(ValidationRule {
            min: Some(2.0),
            max: Some(20.0),
            ..Default::default()
        });
        let mut next = before.clone();
        next.is_localized = true;
        assert!(validate_definition_evolution(&before, &next).is_err());
        next = before.clone();
        next.validation.as_mut().unwrap().min = Some(3.0);
        assert!(validate_definition_evolution(&before, &next).is_err());
        next.validation.as_mut().unwrap().min = Some(1.0);
        next.is_required = true;
        assert!(validate_definition_evolution(&before, &next).is_err());
        next.default_value = Some(json!("valid"));
        next.label.insert("fr".into(), "Champ".into());
        assert!(validate_definition_evolution(&before, &next).is_ok());
        let mut select = definition(FieldType::Select);
        select.validation = Some(ValidationRule {
            options: Some(vec![option("yes"), option("no")]),
            ..Default::default()
        });
        let mut updated = select.clone();
        updated
            .validation
            .as_mut()
            .unwrap()
            .options
            .as_mut()
            .unwrap()
            .pop();
        assert!(validate_definition_evolution(&select, &updated).is_err());
        updated
            .validation
            .as_mut()
            .unwrap()
            .options
            .as_mut()
            .unwrap()
            .extend([option("no"), option("maybe")]);
        assert!(validate_definition_evolution(&select, &updated).is_ok());
    }
}
