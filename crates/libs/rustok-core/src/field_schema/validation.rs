//! Shared admission policy for all runtime-defined field schemas and values.
use super::{
    CustomFieldsSchema, FieldDefinition, FieldErrorCode, FieldType, FieldValidationError,
    FlexError, is_valid_field_key, is_valid_locale_key,
};
use serde_json::Value;

const MAX_VALUE_PAYLOAD_BYTES: usize = 1024 * 1024;
pub(super) const MAX_FIELD_VALUE_BYTES: usize = 256 * 1024;
const MAX_VALUE_NODES: usize = 4096;
const VALUE_NODE_OVERHEAD_BYTES: usize = 16;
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
        *bytes = bytes.saturating_add(VALUE_NODE_OVERHEAD_BYTES);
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
            ) && (value < 0.0
                || value.fract() != 0.0
                || value > (MAX_FIELD_VALUE_BYTES - VALUE_NODE_OVERHEAD_BYTES) as f64)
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
    if let Some(reason) = definition_evolution_requirement(before, after)? {
        return Err(migration_needed(before, reason));
    }
    Ok(())
}

/// The only evolutions eligible for a bounded, owner-proven scan are changes
/// to value constraints. Identity, storage scope and required/default safety
/// cannot be bypassed by claiming all currently stored rows are valid.
pub fn definition_evolution_requires_value_verification(
    before: &FieldDefinition,
    after: &FieldDefinition,
) -> Result<bool, FlexError> {
    Ok(definition_evolution_requirement(before, after)?.is_some())
}

fn migration_needed(before: &FieldDefinition, reason: &str) -> FlexError {
    FlexError::InvalidFieldKey(format!(
        "field '{}' requires an explicit data migration: {reason}",
        before.field_key
    ))
}

fn definition_evolution_requirement(
    before: &FieldDefinition,
    after: &FieldDefinition,
) -> Result<Option<&'static str>, FlexError> {
    validate_definition_shape(after)?;
    if before.field_key != after.field_key
        || before.field_type != after.field_type
        || before.is_localized != after.is_localized
    {
        return Err(migration_needed(
            before,
            "field key, type and localization scope are immutable",
        ));
    }
    // An existing required default is part of the admission guarantee for
    // missing values. Removing it is just as narrowing as enabling required.
    // Stored-value verification cannot prove presence on every donor/locale.
    if after.is_required
        && (!before.is_required
            || (!before.is_active && after.is_active)
            || before
                .default_value
                .as_ref()
                .is_some_and(|value| !value.is_null()))
        && after.default_value.as_ref().is_none_or(Value::is_null)
    {
        return Err(migration_needed(
            before,
            "making a field required or removing its existing required default needs a valid default",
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
        return Ok(Some("narrowing min/max constraints"));
    }
    let old_pattern = old.and_then(|rule| rule.pattern.as_deref());
    let new_pattern = new.and_then(|rule| rule.pattern.as_deref());
    if new_pattern.is_some() && new_pattern != old_pattern {
        return Ok(Some("adding or changing a validation pattern"));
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
            return Ok(Some("removing or renaming a select option"));
        }
    } else if after.field_type.requires_options() {
        return Ok(Some("legacy select has no proven option set"));
    }
    Ok(None)
}

/// Bounded online verification. The caller MUST enumerate every row in the
/// selected owner's exact storage, under the same schema/value mutation fence,
/// and commit the schema only if the complete scan succeeds.
pub struct StoredFieldValueVerification {
    fields: Vec<FieldDefinition>,
    rows: usize,
    bytes: usize,
}

impl StoredFieldValueVerification {
    pub const MAX_ROWS: usize = 2048;
    pub const PAGE_SIZE: u64 = 32;
    const MAX_BYTES: usize = 32 * 1024 * 1024;

    pub fn new(fields: Vec<FieldDefinition>) -> Result<Self, FlexError> {
        if fields.is_empty() || fields.len() > 50 {
            return Err(FlexError::InvalidFieldKey(
                "invalid verification field set".into(),
            ));
        }
        for field in &fields {
            validate_definition_shape(field)?;
        }
        Ok(Self {
            fields,
            rows: 0,
            bytes: 0,
        })
    }

    pub fn observe(&mut self, data: &Value, localized: bool) -> Result<(), FlexError> {
        let overflow = || {
            FlexError::InvalidFieldKey(
            "stored-value verification exceeds online scan budget; use an offline owner migration".into()
        )
        };
        self.rows += 1;
        if self.rows > Self::MAX_ROWS {
            return Err(overflow());
        }
        validate_value_payload(data).map_err(|_| overflow())?;
        // Per-row decoded input already bounded above; account for encoded bytes
        // as well so a large batch never holds the write fence indefinitely.
        let bytes = serde_json::to_vec(data)
            .map_err(|_| FlexError::InvalidFieldKey("invalid stored custom-field data".into()))?
            .len();
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > Self::MAX_BYTES {
            return Err(overflow());
        }
        let object = data.as_object().ok_or_else(|| {
            FlexError::InvalidFieldKey(
                "stored custom-field payload is not an object; repair before changing the schema"
                    .into(),
            )
        })?;
        for field in &self.fields {
            if let Some(value) = object.get(&field.field_key) {
                if field.is_localized != localized {
                    return Err(FlexError::InvalidFieldKey(format!(
                        "field '{}' has values in the wrong storage scope; repair before changing the schema",
                        field.field_key
                    )));
                }
                // Inactive definitions are checked too. Absent values are not
                // invented; an exact stored null is valid only for optional fields.
                if (value.is_null() && field.is_required)
                    || (!value.is_null() && !super::validate_field_value(field, value).is_empty())
                {
                    return Err(FlexError::InvalidFieldKey(format!(
                        "stored value of field '{}' violates the proposed definition; repair existing values first",
                        field.field_key
                    )));
                }
            }
        }
        Ok(())
    }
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
    fn required_default_cannot_be_removed_even_with_existing_value_verification() {
        let mut before = definition(FieldType::Text);
        before.is_required = true;
        before.default_value = Some(json!("default"));
        let mut after = before.clone();
        after.default_value = None;
        assert!(validate_definition_evolution(&before, &after).is_err());
        assert!(definition_evolution_requires_value_verification(&before, &after).is_err());
        // Optional fields may remove a default without invalidating missing values.
        after.is_required = false;
        assert!(validate_definition_evolution(&before, &after).is_ok());
    }

    #[test]
    fn impossible_text_minimum_and_unknown_definition_member_are_rejected() {
        let mut value = definition(FieldType::Text);
        value.validation = Some(ValidationRule {
            min: Some(MAX_FIELD_VALUE_BYTES as f64),
            ..Default::default()
        });
        assert!(validate_definition_shape(&value).is_err());
        let mut raw = serde_json::to_value(definition(FieldType::Text)).unwrap();
        raw.as_object_mut()
            .unwrap()
            .insert("is_requried".into(), json!(true));
        assert!(serde_json::from_value::<FieldDefinition>(raw).is_err());
    }

    #[test]
    fn checked_evolution_proves_constraints_but_not_storage_or_required_transition() {
        let old = definition(FieldType::Text);
        let mut next = old.clone();
        next.validation = Some(ValidationRule {
            min: Some(3.0),
            ..Default::default()
        });
        assert!(validate_definition_evolution(&old, &next).is_err());
        assert!(definition_evolution_requires_value_verification(&old, &next).unwrap());
        next.is_localized = true;
        assert!(definition_evolution_requires_value_verification(&old, &next).is_err());
        next.is_localized = false;
        next.is_required = true;
        assert!(definition_evolution_requires_value_verification(&old, &next).is_err());
        next.is_required = false;
        next.is_active = false;
        let mut proof = StoredFieldValueVerification::new(vec![next]).unwrap();
        assert!(proof.observe(&json!({"field":"valid"}), false).is_ok());
        assert!(proof.observe(&json!({"field":"no"}), false).is_err());
        assert!(proof.observe(&json!({"field":"valid"}), true).is_err());
    }

    #[test]
    fn verification_rejects_overflow_and_raw_validation_typos() {
        let mut proof =
            StoredFieldValueVerification::new(vec![definition(FieldType::Text)]).unwrap();
        for _ in 0..StoredFieldValueVerification::MAX_ROWS {
            proof.observe(&json!({}), false).unwrap();
        }
        assert!(proof.observe(&json!({}), false).is_err());
        assert!(serde_json::from_value::<ValidationRule>(json!({"mim": 2})).is_err());
        assert!(
            serde_json::from_value::<SelectOption>(
                json!({"value":"x","label":{"en":"X"},"typo":true})
            )
            .is_err()
        );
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
