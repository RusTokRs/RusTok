//! Auth's native attached-value participant. The host supplies the admitted
//! historical schema and locked user row; only Flex's selected public contract
//! can read or mutate the localized store. No transport or second transaction.
use flex_ports::{
    FlexAttachedBatchScope, FlexAttachedValueScope, FlexAttachedValuesTransactionPort, FlexDonorId,
    delete_verified_all_locales, read_verified_exact_locale, read_verified_localized_batch,
    replace_verified_exact_locale,
};
use rustok_core::field_schema::{
    CustomFieldsSchema, FieldErrorCode, FieldValidationError, FlexError,
    attached_values::{
        AttachedPayloadResolver, PreparedAttachedValuesWrite, canonical_locale,
        merge_donor_flex_metadata, merge_reserved_donor_metadata, prepare_attached_values_create,
        prepare_attached_values_update_from_values, split_donor_metadata,
        validate_explicit_field_patch,
    },
};
use sea_orm::DatabaseTransaction;
use serde_json::Value;
use uuid::Uuid;

pub type UserFlexParticipant<'a> = dyn FlexAttachedValuesTransactionPort<DatabaseTransaction> + 'a;

fn participant<'a>(
    port: Option<&'a UserFlexParticipant<'a>>,
) -> Result<&'a UserFlexParticipant<'a>, FlexError> {
    port.ok_or_else(|| {
        FlexError::Database("Selected native User Flex participant unavailable".into())
    })
}

fn scope(tenant_id: Uuid, user_id: Uuid) -> FlexAttachedValueScope {
    FlexAttachedValueScope {
        tenant_id,
        donor: FlexDonorId("user".into()),
        entity_id: user_id,
    }
}

fn storage_error(error: rustok_api::PortError) -> FlexError {
    // Keep provider internals out of public Auth errors.
    tracing::warn!(code = %error.code, "User Flex storage proof failed");
    FlexError::Database("User Flex storage proof failed".into())
}

// Auth's admin mutation contract uses structured field errors for rejected
// user input. Keep storage/proof errors distinct from validation.
fn input_error(error: FlexError) -> FlexError {
    let (field_key, message) = match error {
        FlexError::InvalidFieldKey(message) => ("custom_fields", message),
        FlexError::InvalidLocale(_) => ("locale", "Invalid custom-field locale".into()),
        other => return other,
    };
    FlexError::ValidationFailed(vec![FieldValidationError {
        field_key: field_key.into(),
        message,
        error_code: FieldErrorCode::InvalidFormat,
    }])
}

pub fn unchanged() -> PreparedAttachedValuesWrite {
    PreparedAttachedValuesWrite {
        metadata: None,
        localized_values: None,
        locale: None,
    }
}

pub fn prepare_create(
    schema: CustomFieldsSchema,
    payload: Option<Value>,
    locale: &str,
) -> Result<PreparedAttachedValuesWrite, FlexError> {
    if let Some(payload) = &payload {
        validate_explicit_field_patch(&schema, payload).map_err(input_error)?;
    }
    prepare_attached_values_create(schema, payload, locale).map_err(input_error)
}

/// The caller has locked the exact user and admitted the schema on this
/// transaction. Shared metadata preserves unrelated owner-managed keys.
pub async fn prepare_update_in_tx(
    txn: &DatabaseTransaction,
    port: Option<&UserFlexParticipant<'_>>,
    tenant_id: Uuid,
    user_id: Uuid,
    schema: CustomFieldsSchema,
    locale: &str,
    metadata: &Value,
    payload: Option<Value>,
) -> Result<PreparedAttachedValuesWrite, FlexError> {
    if let Some(payload) = &payload {
        validate_explicit_field_patch(&schema, payload).map_err(input_error)?;
    }
    let scope = scope(tenant_id, user_id);
    scope.validate().map_err(storage_error)?;
    let locale = canonical_locale(locale).map_err(input_error)?;
    let has_fields = !schema.active_definitions().is_empty();
    // Read the exact locale even for shared-only active schemas: a field can
    // have changed storage scope, and its old exact value must be retained.
    let exact = if has_fields {
        read_verified_exact_locale(participant(port)?, txn, &scope, &locale)
            .await
            .map_err(storage_error)?
    } else {
        Default::default()
    };
    let mut prepared = prepare_attached_values_update_from_values(
        schema.clone(),
        &locale,
        metadata,
        Value::Object(exact),
        payload,
    )
    .map_err(input_error)?;
    if has_fields {
        // Remove legacy inline localized keys even when every active field
        // is localized; preserve all unrelated owner metadata.
        let (reserved, _) = split_donor_metadata(&schema, metadata);
        prepared.metadata = Some(merge_reserved_donor_metadata(reserved, prepared.metadata));
    } else if let Some(fields) = prepared.metadata.as_ref().filter(|value| value.is_object()) {
        // An empty active schema still retains unrelated owner-owned keys.
        prepared.metadata = Some(merge_donor_flex_metadata(&schema, metadata, fields));
    }
    Ok(prepared)
}

/// Write only the prepared exact locale inside the caller's user transaction.
/// Verify both operation scope and readback before any caller can commit.
pub async fn persist_in_tx(
    txn: &DatabaseTransaction,
    port: Option<&UserFlexParticipant<'_>>,
    tenant_id: Uuid,
    user_id: Uuid,
    locale: &str,
    values: &Value,
) -> Result<(), FlexError> {
    let port = participant(port)?;
    let scope = scope(tenant_id, user_id);
    replace_verified_exact_locale(port, txn, &scope, locale, values)
        .await
        .map_err(storage_error)
}

/// Caller reads user metadata, schema and Flex values from one snapshot.
pub async fn read_on(
    txn: &DatabaseTransaction,
    port: Option<&UserFlexParticipant<'_>>,
    tenant_id: Uuid,
    user_id: Uuid,
    schema: &CustomFieldsSchema,
    metadata: &Value,
    preferred_locale: &str,
    fallback_locale: &str,
) -> Result<Option<Value>, FlexError> {
    let scope = FlexAttachedBatchScope {
        tenant_id,
        donor: FlexDonorId("user".into()),
        entity_ids: vec![user_id],
    };
    scope.validate().map_err(storage_error)?;
    let resolver = AttachedPayloadResolver::new(schema, preferred_locale, fallback_locale);
    if !schema
        .active_definitions()
        .iter()
        .any(|definition| definition.is_localized)
    {
        return resolver.resolve_active(metadata, None);
    }
    let localized = read_verified_localized_batch(participant(port)?, txn, &scope)
        .await
        .map_err(storage_error)?;
    resolver.resolve_active(metadata, localized.get(&user_id))
}

pub fn reserved_metadata(schema: &CustomFieldsSchema, metadata: &Value) -> Value {
    Value::Object(split_donor_metadata(schema, metadata).0)
}

/// Explicit field cleanup only. User account deactivation is not hard deletion
/// and deliberately retains user-owned values.
pub async fn clear_in_tx(
    txn: &DatabaseTransaction,
    port: Option<&UserFlexParticipant<'_>>,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<(), FlexError> {
    let port = participant(port)?;
    let scope = scope(tenant_id, user_id);
    delete_verified_all_locales(port, txn, &scope)
        .await
        .map_err(storage_error)
}
