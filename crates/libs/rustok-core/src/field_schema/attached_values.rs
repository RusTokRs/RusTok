//! Validation and locale resolution for attached custom fields using caller-supplied values.

use std::collections::{BTreeMap, HashSet};

use rustok_api::normalize_locale_tag;
use serde_json::{Map, Value};

use super::{CustomFieldsSchema, FieldDefinition, FlexError, validate_value_payload};

#[derive(Debug, Clone, PartialEq)]
pub struct PreparedAttachedValuesWrite {
    pub metadata: Option<Value>,
    pub localized_values: Option<Value>,
    pub locale: Option<String>,
}

pub fn prepare_attached_values_create(
    schema: CustomFieldsSchema,
    payload: Option<Value>,
    locale: &str,
) -> Result<PreparedAttachedValuesWrite, FlexError> {
    prepare_write(
        schema,
        payload,
        Value::Object(Map::new()),
        Value::Object(Map::new()),
        locale,
    )
}

/// Prepare an attached update from the exact-locale values loaded by the donor owner.
pub fn prepare_attached_values_update_from_values(
    schema: CustomFieldsSchema,
    locale: &str,
    existing_metadata: &Value,
    existing_localized: Value,
    payload: Option<Value>,
) -> Result<PreparedAttachedValuesWrite, FlexError> {
    prepare_write(
        schema,
        payload,
        existing_metadata.clone(),
        existing_localized,
        &canonical_locale(locale)?,
    )
}

/// Split donor metadata into unmanaged/reserved operational keys and Flex-managed custom fields.
pub fn split_donor_metadata(
    schema: &CustomFieldsSchema,
    metadata: &Value,
) -> (Map<String, Value>, Map<String, Value>) {
    let mut reserved = Map::new();
    let mut custom_fields = Map::new();
    let known_keys: HashSet<&str> = schema
        .active_definitions()
        .iter()
        .map(|definition| definition.field_key.as_str())
        .collect();

    if let Some(map) = metadata.as_object() {
        for (key, value) in map {
            if known_keys.contains(key.as_str()) {
                custom_fields.insert(key.clone(), value.clone());
            } else {
                reserved.insert(key.clone(), value.clone());
            }
        }
    }

    (reserved, custom_fields)
}

/// Merge unmanaged/reserved donor operational metadata with validated Flex custom fields.
pub fn merge_reserved_donor_metadata(
    mut reserved: Map<String, Value>,
    custom_fields: Option<Value>,
) -> Value {
    if let Some(custom_fields) = custom_fields.and_then(|value| value.as_object().cloned()) {
        for (key, value) in custom_fields {
            reserved.insert(key, value);
        }
    }
    Value::Object(reserved)
}

/// Merge an existing reserved metadata map with a patch map.
pub fn merge_reserved_donor_patch(
    mut existing: Map<String, Value>,
    patch: Map<String, Value>,
) -> Map<String, Value> {
    for (key, value) in patch {
        existing.insert(key, value);
    }
    existing
}

/// Merge unmanaged/reserved donor metadata with a Flex custom fields payload.
pub fn merge_donor_flex_metadata(
    schema: &CustomFieldsSchema,
    existing_metadata: &Value,
    flex_patch: &Value,
) -> Value {
    let (reserved, _) = split_donor_metadata(schema, existing_metadata);
    merge_reserved_donor_metadata(reserved, Some(flex_patch.clone()))
}

/// Prepare attached values write for a donor entity being created.
///
/// Separates unmanaged/reserved donor metadata from active Flex custom fields,
/// validates and normalizes the Flex fields, and merges the reserved donor metadata
/// back into `PreparedAttachedValuesWrite.metadata`.
pub fn prepare_donor_attached_values_create(
    schema: CustomFieldsSchema,
    donor_payload: &Value,
    locale: &str,
) -> Result<PreparedAttachedValuesWrite, FlexError> {
    require_object(donor_payload)?;
    let (reserved, flex_payload) = split_donor_metadata(&schema, donor_payload);
    let mut prepared =
        prepare_attached_values_create(schema, Some(Value::Object(flex_payload)), locale)?;
    prepared.metadata = Some(merge_reserved_donor_metadata(reserved, prepared.metadata));
    Ok(prepared)
}

/// Prepare a donor metadata patch and its exact-locale values without querying storage.
pub fn prepare_donor_attached_values_update_from_values(
    schema: CustomFieldsSchema,
    locale: &str,
    existing_donor_metadata: &Value,
    existing_localized: Value,
    donor_patch: Option<&Value>,
) -> Result<PreparedAttachedValuesWrite, FlexError> {
    require_object(existing_donor_metadata)?;
    if let Some(patch) = donor_patch {
        require_object(patch)?;
    }
    let (existing_reserved, existing_flex) = split_donor_metadata(&schema, existing_donor_metadata);
    let (reserved_patch, flex_patch) = match donor_patch {
        Some(patch) => {
            let (r, f) = split_donor_metadata(&schema, patch);
            (r, Some(Value::Object(f)))
        }
        None => (Map::new(), None),
    };
    let merged_reserved = merge_reserved_donor_patch(existing_reserved, reserved_patch);
    let mut prepared = prepare_attached_values_update_from_values(
        schema,
        locale,
        &Value::Object(existing_flex),
        existing_localized,
        flex_patch,
    )?;
    prepared.metadata = Some(merge_reserved_donor_metadata(
        merged_reserved,
        prepared.metadata,
    ));
    Ok(prepared)
}

/// Resolves donor metadata using one schema and locale preference for a batch.
pub struct AttachedPayloadResolver {
    active_keys: HashSet<String>,
    localized: Option<(HashSet<String>, Vec<String>)>,
}

impl AttachedPayloadResolver {
    pub fn new(
        schema: &CustomFieldsSchema,
        preferred_locale: &str,
        tenant_default_locale: &str,
    ) -> Self {
        let definitions = schema.active_definitions();
        let active_keys = definitions
            .iter()
            .map(|field| field.field_key.clone())
            .collect();
        let localized = (!definitions.is_empty()).then(|| {
            let keys = definitions
                .into_iter()
                .filter(|definition| definition.is_localized)
                .map(|definition| definition.field_key.clone())
                .collect();
            // Only the explicitly admitted locale and fallback may participate.
            let mut candidates = Vec::new();
            for locale in [preferred_locale, tenant_default_locale] {
                if let Some(locale) = normalize_locale_tag(locale) {
                    if !candidates.contains(&locale) {
                        candidates.push(locale);
                    }
                }
            }
            (keys, candidates)
        });
        Self {
            active_keys,
            localized,
        }
    }

    pub fn resolve(
        &self,
        shared_metadata: &Value,
        localized_by_locale: Option<&BTreeMap<String, Map<String, Value>>>,
    ) -> Option<Value> {
        match &self.localized {
            Some((keys, candidates)) => resolve_with_locale_candidates(
                shared_metadata,
                keys,
                localized_by_locale,
                candidates,
            ),
            None => {
                let payload = shared_metadata
                    .as_object()
                    .filter(|payload| !payload.is_empty())?;
                Some(Value::Object(payload.clone()))
            }
        }
    }
    /// Explicit Flex reads expose active custom fields, never owner metadata
    /// or historical archived values.
    pub fn resolve_active(
        &self,
        shared_metadata: &Value,
        localized_by_locale: Option<&BTreeMap<String, Map<String, Value>>>,
    ) -> Result<Option<Value>, FlexError> {
        require_object(shared_metadata)?;
        let Some(Value::Object(mut values)) = self.resolve(shared_metadata, localized_by_locale)
        else {
            return Ok(None);
        };
        values.retain(|key, _| self.active_keys.contains(key));
        Ok((!values.is_empty()).then_some(Value::Object(values)))
    }
}

/// Resolve an attached payload using normalized locale rows supplied by the donor owner.
pub fn resolve_attached_payload_from_values(
    schema: &CustomFieldsSchema,
    shared_metadata: &Value,
    localized_by_locale: &BTreeMap<String, Map<String, Value>>,
    preferred_locale: &str,
    tenant_default_locale: &str,
) -> Result<Option<Value>, FlexError> {
    Ok(
        AttachedPayloadResolver::new(schema, preferred_locale, tenant_default_locale)
            .resolve(shared_metadata, Some(localized_by_locale)),
    )
}

fn resolve_with_locale_candidates(
    shared_metadata: &Value,
    localized_keys: &HashSet<String>,
    localized_by_locale: Option<&BTreeMap<String, Map<String, Value>>>,
    candidates: &[String],
) -> Option<Value> {
    let (mut shared_values, _) = split_by_locale(object_map(Some(shared_metadata)), localized_keys);
    if let Some(localized) = localized_by_locale
        .and_then(|rows| resolve_localized_values(rows, candidates, localized_keys))
    {
        shared_values.extend(localized);
    }
    (!shared_values.is_empty()).then_some(Value::Object(shared_values))
}

fn resolve_localized_values(
    localized_by_locale: &BTreeMap<String, Map<String, Value>>,
    candidates: &[String],
    localized_keys: &HashSet<String>,
) -> Option<Map<String, Value>> {
    // Historical rows can outlive schema changes. Only active localized
    // definitions may participate in locale selection or override metadata.
    let eligible =
        |values: &Map<String, Value>| values.keys().any(|key| localized_keys.contains(key));
    let selected = candidates.iter().find_map(|candidate| {
        localized_by_locale
            .get(candidate)
            .filter(|values| eligible(values))
    })?;

    Some(
        selected
            .iter()
            .filter(|(key, _)| localized_keys.contains(*key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    )
}

/// Explicit Flex patches accept only currently active keys. Mixed donor metadata
/// must be split first, so owner-owned operational keys are not rejected.
pub fn validate_explicit_field_patch(
    schema: &CustomFieldsSchema,
    payload: &Value,
) -> Result<(), FlexError> {
    validate_payload(payload)?;
    let active = schema.active_definitions();
    if payload.as_object().is_some_and(|values| {
        values
            .keys()
            .any(|key| !active.iter().any(|field| field.field_key == *key))
    }) {
        return Err(FlexError::InvalidFieldKey(
            "custom field is not in the active schema".into(),
        ));
    }
    Ok(())
}

fn prepare_write(
    schema: CustomFieldsSchema,
    payload: Option<Value>,
    existing_metadata: Value,
    existing_localized: Value,
    locale: &str,
) -> Result<PreparedAttachedValuesWrite, FlexError> {
    let locale = canonical_locale(locale)?;
    let has_active_fields = !schema.active_definitions().is_empty();
    if let Some(payload) = &payload {
        if has_active_fields {
            validate_explicit_field_patch(&schema, payload)?;
        } else {
            validate_payload(payload)?;
        }
    }
    // Persisted non-objects must never be silently converted to empty objects.
    require_object(&existing_metadata)?;
    require_object(&existing_localized)?;
    if !has_active_fields {
        let mut shared = object_map(Some(&existing_metadata));
        let has_patch = payload.is_some();
        merge_patch(&mut shared, object_map(payload.as_ref()));
        let metadata = (has_patch || !shared.is_empty()).then_some(Value::Object(shared));
        return Ok(PreparedAttachedValuesWrite {
            metadata,
            localized_values: None,
            locale: None,
        });
    }

    let (definitions, localized_keys) = split_definitions(&schema);
    let (shared_definitions, localized_definitions): (Vec<_>, Vec<_>) = definitions
        .into_iter()
        .partition(|definition| !definition.is_localized);

    let payload_map = object_map(payload.as_ref());
    let (shared_patch, localized_patch) = split_by_locale(payload_map, &localized_keys);
    let (mut shared_values, legacy_localized) =
        split_by_locale(object_map(Some(&existing_metadata)), &localized_keys);
    let mut localized_values = object_map(Some(&existing_localized));
    let active_keys: HashSet<_> = shared_definitions
        .iter()
        .chain(localized_definitions.iter())
        .map(|field| field.field_key.clone())
        .collect();
    // Unknown/inactive persisted keys retain their original storage scope. They
    // are not revalidated or accepted as Flex patches; only an explicit cleanup
    // can remove them. This also protects temporary schema deactivation.
    let retained_shared: Map<_, _> = shared_values
        .iter()
        .filter(|(key, _)| !active_keys.contains(key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let retained_localized: Map<_, _> = localized_values
        .iter()
        .filter(|(key, _)| !active_keys.contains(key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();

    // Earlier releases could leave a value in both scopes after a schema
    // change. Never erase a conflicting stored copy merely because its active
    // scope changed; an explicit owner repair must resolve the ambiguity.
    let mut migrated_from_localized = false;
    for (key, value) in &localized_values {
        if active_keys.contains(key.as_str()) && !localized_keys.contains(key) {
            retain_legacy_value(&mut shared_values, key, value.clone())?;
            migrated_from_localized = true;
        }
    }
    for (key, value) in legacy_localized {
        retain_legacy_value(&mut localized_values, &key, value)?;
    }

    merge_patch(&mut shared_values, shared_patch);
    merge_patch(&mut localized_values, localized_patch);

    let metadata = if shared_definitions.is_empty() {
        (!retained_shared.is_empty()).then_some(Value::Object(retained_shared))
    } else {
        let shared_schema = CustomFieldsSchema::new(shared_definitions);
        let mut shared_value = Value::Object(shared_values);
        shared_schema.apply_defaults(&mut shared_value);
        shared_schema.strip_unknown(&mut shared_value);
        validate_schema(&shared_schema, &shared_value)?;
        let mut values = retained_shared;
        values.extend(object_map(Some(&shared_value)));
        Some(Value::Object(values))
    };

    let localized_values = if localized_definitions.is_empty() {
        // Explicitly clear the exact legacy row once its value has safely
        // moved to shared storage. None would leave a stale copy to conflict
        // with the next legitimate shared-field edit.
        (migrated_from_localized || !retained_localized.is_empty())
            .then_some(Value::Object(retained_localized))
    } else {
        let localized_schema = CustomFieldsSchema::new(localized_definitions);
        let mut localized_value = Value::Object(localized_values);
        localized_schema.apply_defaults(&mut localized_value);
        localized_schema.strip_unknown(&mut localized_value);
        validate_schema(&localized_schema, &localized_value)?;
        let mut values = retained_localized;
        values.extend(object_map(Some(&localized_value)));
        Some(Value::Object(values))
    };

    // The envelope budget applies to the *combined* active fields, not only
    // each half independently. Retained legacy/owner values are not copied
    // into this validation envelope.
    let mut active_payload = Map::new();
    for values in [metadata.as_ref(), localized_values.as_ref()]
        .into_iter()
        .flatten()
    {
        if let Some(values) = values.as_object() {
            active_payload.extend(
                values
                    .iter()
                    .filter(|(key, _)| active_keys.contains(key.as_str()))
                    .map(|(key, value)| (key.clone(), value.clone())),
            );
        }
    }
    validate_value_payload(&Value::Object(active_payload))
        .map_err(|error| FlexError::ValidationFailed(vec![error]))?;
    Ok(PreparedAttachedValuesWrite {
        metadata,
        localized_values,
        locale: Some(locale),
    })
}

fn retain_legacy_value(
    target: &mut Map<String, Value>,
    key: &str,
    previous: Value,
) -> Result<(), FlexError> {
    if let Some(current) = target.get(key) {
        if current != &previous {
            return Err(FlexError::InvalidFieldKey(format!(
                "conflicting stored values for field '{key}' across storage scopes; explicit repair required"
            )));
        }
    } else {
        target.insert(key.to_owned(), previous);
    }
    Ok(())
}

fn split_definitions(schema: &CustomFieldsSchema) -> (Vec<FieldDefinition>, HashSet<String>) {
    let definitions: Vec<FieldDefinition> =
        schema.active_definitions().into_iter().cloned().collect();
    let localized_keys = definitions
        .iter()
        .filter(|definition| definition.is_localized)
        .map(|definition| definition.field_key.clone())
        .collect();
    (definitions, localized_keys)
}

fn split_by_locale(
    payload: Map<String, Value>,
    localized_keys: &HashSet<String>,
) -> (Map<String, Value>, Map<String, Value>) {
    let mut shared = Map::new();
    let mut localized = Map::new();

    for (key, value) in payload {
        if localized_keys.contains(&key) {
            localized.insert(key, value);
        } else {
            shared.insert(key, value);
        }
    }

    (shared, localized)
}

fn merge_patch(target: &mut Map<String, Value>, patch: Map<String, Value>) {
    for (key, value) in patch {
        target.insert(key, value);
    }
}

fn object_map(value: Option<&Value>) -> Map<String, Value> {
    value
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn require_object(value: &Value) -> Result<(), FlexError> {
    if value.is_object() {
        Ok(())
    } else {
        Err(FlexError::ValidationFailed(vec![
            super::FieldValidationError {
                field_key: "$".into(),
                message: "Custom field payload must be a JSON object".into(),
                error_code: super::FieldErrorCode::InvalidType,
            },
        ]))
    }
}

fn validate_payload(value: &Value) -> Result<(), FlexError> {
    require_object(value)?;
    validate_value_payload(value).map_err(|error| FlexError::ValidationFailed(vec![error]))
}

fn validate_schema(schema: &CustomFieldsSchema, payload: &Value) -> Result<(), FlexError> {
    let errors = schema.validate(payload);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(FlexError::ValidationFailed(errors))
    }
}

pub fn canonical_locale(locale: &str) -> Result<String, FlexError> {
    normalize_locale_tag(locale).ok_or_else(|| FlexError::InvalidLocale(locale.to_string()))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::json;

    use super::*;
    use crate::field_schema::FieldType;

    fn definition(field_key: &str, is_localized: bool) -> FieldDefinition {
        FieldDefinition {
            field_key: field_key.to_string(),
            field_type: FieldType::Text,
            label: HashMap::from([("en".to_string(), field_key.to_string())]),
            description: None,
            is_localized,
            is_required: false,
            default_value: None,
            validation: None,
            position: 0,
            is_active: true,
        }
    }

    #[test]
    fn localized_resolution_ignores_retired_rows_and_preserves_shared_metadata() {
        let mut retired = definition("retired", true);
        retired.is_active = false;
        let schema = CustomFieldsSchema::new(vec![
            definition("nickname", false),
            definition("bio", true),
            retired,
        ]);
        let shared = json!({"nickname": "current", "source": "order"});
        let rows = BTreeMap::from([
            (
                "fr".to_owned(),
                Map::from_iter([
                    ("nickname".to_owned(), json!("stale")),
                    ("retired".to_owned(), json!("hidden")),
                ]),
            ),
            (
                "en".to_owned(),
                Map::from_iter([
                    ("bio".to_owned(), json!("fallback")),
                    ("nickname".to_owned(), json!("stale")),
                    ("source".to_owned(), json!("wrong")),
                    ("retired".to_owned(), json!("hidden")),
                ]),
            ),
        ]);

        assert_eq!(
            resolve_attached_payload_from_values(&schema, &shared, &rows, "fr", "en")
                .expect("resolve"),
            Some(json!({"nickname": "current", "source": "order", "bio": "fallback"}))
        );
    }

    #[test]
    fn attached_reads_do_not_fall_back_to_unadmitted_locales_or_expose_owner_keys() {
        let mut retired = definition("retired", false);
        retired.is_active = false;
        let schema = CustomFieldsSchema::new(vec![definition("bio", true), retired]);
        let shared = json!({"source":"internal", "retired":"archived"});
        let rows = BTreeMap::from([
            (
                "en".into(),
                Map::from_iter([("bio".into(), json!("disabled"))]),
            ),
            (
                "fr".into(),
                Map::from_iter([("bio".into(), json!("unadmitted parent"))]),
            ),
        ]);
        let resolver = AttachedPayloadResolver::new(&schema, "fr-CA", "gd");
        assert_eq!(resolver.resolve(&shared, Some(&rows)), Some(shared.clone()));
        assert_eq!(resolver.resolve_active(&shared, Some(&rows)).unwrap(), None);
        let resolver = AttachedPayloadResolver::new(&schema, "gd", "fr");
        assert_eq!(
            resolver.resolve_active(&shared, Some(&rows)).unwrap(),
            Some(json!({"bio":"unadmitted parent"}))
        );
        assert!(resolver.resolve_active(&json!([]), Some(&rows)).is_err());
    }

    #[test]
    fn shared_only_schema_never_projects_old_localized_values() {
        let schema = CustomFieldsSchema::new(vec![definition("nickname", false)]);
        let shared = json!({"nickname": "current"});
        let rows = BTreeMap::from([(
            "en".to_owned(),
            Map::from_iter([("nickname".to_owned(), json!("old"))]),
        )]);

        assert_eq!(
            resolve_attached_payload_from_values(&schema, &shared, &rows, "en", "en")
                .expect("resolve"),
            Some(shared)
        );
    }

    #[test]
    fn reads_do_not_project_values_from_another_storage_scope() {
        let schema =
            CustomFieldsSchema::new(vec![definition("nickname", false), definition("bio", true)]);
        let metadata = json!({"bio": "old inline copy", "source": "order"});
        let stored = BTreeMap::from([(
            "de".to_owned(),
            Map::from_iter([("nickname".to_owned(), json!("old locale copy"))]),
        )]);
        assert_eq!(
            resolve_attached_payload_from_values(&schema, &metadata, &stored, "de", "en")
                .expect("resolve"),
            Some(json!({"source": "order"}))
        );
    }
}

#[cfg(test)]
mod hardening_tests {
    use super::super::FieldType;
    use super::*;
    use serde_json::json;
    fn definition(key: &str, localized: bool) -> FieldDefinition {
        FieldDefinition {
            field_key: key.into(),
            field_type: FieldType::Text,
            label: [("en".into(), key.into())].into_iter().collect(),
            description: None,
            is_localized: localized,
            is_required: false,
            default_value: None,
            validation: None,
            position: 0,
            is_active: true,
        }
    }

    #[test]
    fn malformed_patch_is_rejected_even_for_empty_schema_and_donor_metadata() {
        let schema = CustomFieldsSchema::new(vec![]);
        assert!(prepare_attached_values_create(schema.clone(), Some(json!([1])), "en").is_err());
        assert!(
            prepare_attached_values_create(schema.clone(), Some(json!({})), "not a locale")
                .is_err()
        );
        assert!(validate_explicit_field_patch(&schema, &json!({"unknown":"value"})).is_err());
        assert!(prepare_donor_attached_values_create(schema.clone(), &json!(false), "en").is_err());
        assert!(
            prepare_donor_attached_values_update_from_values(
                schema,
                "en",
                &json!({}),
                json!({}),
                Some(&json!(1))
            )
            .is_err()
        );
    }

    #[test]
    fn conflicting_legacy_scope_copies_cannot_be_silently_discarded() {
        for localized in [true, false] {
            let schema = CustomFieldsSchema::new(vec![definition("title", localized)]);
            let result = prepare_attached_values_update_from_values(
                schema.clone(),
                "fr",
                &json!({"title":"old shared"}),
                json!({"title":"old localized"}),
                Some(json!({"title":"replacement"})),
            );
            assert!(
                result.is_err(),
                "ordinary writes must not erase a conflicting copy"
            );
            // An identical duplicate can be normalized without losing data,
            // including on an edit. Its old bucket must not retain a stale copy.
            let prepared = prepare_attached_values_update_from_values(
                schema,
                "fr",
                &json!({"title":"same"}),
                json!({"title":"same"}),
                Some(json!({"title":"new"})),
            )
            .unwrap();
            if localized {
                assert_eq!(prepared.metadata, None);
                assert_eq!(prepared.localized_values, Some(json!({"title":"new"})));
            } else {
                assert_eq!(prepared.metadata, Some(json!({"title":"new"})));
                assert_eq!(prepared.localized_values, Some(json!({})));
            }
        }
    }

    #[test]
    fn archived_values_keep_original_storage_scope_during_unrelated_update() {
        let schema =
            CustomFieldsSchema::new(vec![definition("title", false), definition("bio", true)]);
        let prepared = prepare_attached_values_update_from_values(
            schema,
            "fr",
            &json!({"archived_shared":"keep", "title":"old"}),
            json!({"archived_local":"garder", "bio":"ancien"}),
            Some(json!({"title":"new", "bio":"nouveau"})),
        )
        .unwrap();
        assert_eq!(
            prepared.metadata,
            Some(json!({"archived_shared":"keep", "title":"new"}))
        );
        assert_eq!(
            prepared.localized_values,
            Some(json!({"archived_local":"garder", "bio":"nouveau"}))
        );
        let empty = prepare_attached_values_update_from_values(
            CustomFieldsSchema::new(vec![]),
            "fr",
            &json!({"archived_shared":"keep"}),
            json!({"archived_local":"garder"}),
            None,
        )
        .unwrap();
        assert_eq!(empty.metadata, Some(json!({"archived_shared":"keep"})));
        assert!(empty.localized_values.is_none());
    }
}
