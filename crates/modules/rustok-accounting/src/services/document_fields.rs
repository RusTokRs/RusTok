//! Owner-local custom-field annotations on posted Accounting documents.

use async_trait::async_trait;
use flex_ports::{
    ACCOUNTING_DOCUMENT_ENTITY_TYPE, FlexAttachedSchema, SharedFlexGenericSchemaTransactionPort,
};
use rustok_accounting_ports::{
    AccountingAnnotationEditorProof, AccountingAnnotationReadProof, AccountingAnnotationScope,
    AccountingAnnotationWriteProof, AccountingDocumentAnnotationsPort,
    SharedAccountingDocumentAnnotationsPort, validate_annotation_locale,
};
use rustok_api::PortError;
use std::{collections::BTreeMap, sync::Arc};

use chrono::Utc;
use rustok_core::field_schema::{
    CustomFieldsSchema, FieldErrorCode, FieldValidationError, FlexError,
    attached_values::{
        canonical_locale, prepare_attached_values_update_from_values,
        resolve_attached_payload_from_values,
    },
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, QueryResult, Statement, Value as SqlValue};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

const MAX_LOCALES: usize = 32;
const MAX_DOCUMENT_ANNOTATION_BYTES: usize = 256 * 1024;

/// The posted journal transaction is the canonical identity of the document.
#[derive(Clone, Copy)]
pub(crate) struct AccountingDocument {
    pub tenant_id: Uuid,
    pub journal_id: Uuid,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DocumentValues {
    shared: Map<String, Value>,
    localized: BTreeMap<String, Map<String, Value>>,
}

impl AccountingDocument {
    /// The latest authenticated editor of this document's annotations.
    pub(crate) async fn last_editor(
        self,
        db: &impl ConnectionTrait,
    ) -> Result<Option<Uuid>, FlexError> {
        let row = db
            .query_one_raw(statement(
                db,
                "SELECT f.updated_by FROM accounting_journal_transactions j
             LEFT JOIN accounting_document_fields f ON f.tenant_id=j.tenant_id AND f.journal_id=j.id
             WHERE j.tenant_id=$1 AND j.id=$2",
                [self.tenant_id.into(), self.journal_id.into()],
            ))
            .await
            .map_err(|_| storage())?
            .ok_or(FlexError::NotFound(self.journal_id))?;
        row.try_get_by("updated_by").map_err(|_| storage())
    }

    /// Resolve active annotations without exposing journal storage to Flex.
    async fn read_fields(
        self,
        db: &impl ConnectionTrait,
        schema: &CustomFieldsSchema,
        locale: &str,
        tenant_default_locale: &str,
    ) -> Result<Option<Value>, FlexError> {
        let values = read_values(db, self).await?;
        resolve(schema, values, locale, tenant_default_locale)
    }

    /// Apply a validated exact-locale patch inside the host-admitted transaction.
    async fn update_fields(
        self,
        tx: &DatabaseTransaction,
        actor: Uuid,
        schema: CustomFieldsSchema,
        locale: &str,
        payload: Option<Value>,
    ) -> Result<Option<Value>, FlexError> {
        let locale = canonical_locale(locale)?;
        if payload.as_ref().is_some_and(|value| !value.is_object()) {
            return Err(invalid("custom fields must be an object"));
        }
        if schema.active_definitions().is_empty() {
            return Err(invalid(
                "define an active custom field for accounting.document first",
            ));
        }
        let mut values = lock_values(tx, self, actor).await?;
        let localized = values.localized.get(&locale).cloned().unwrap_or_default();
        let prepared = prepare_attached_values_update_from_values(
            schema.clone(),
            &locale,
            &Value::Object(values.shared),
            Value::Object(localized),
            payload,
        )?;
        values.shared = to_object(prepared.metadata)?;
        let localized = to_object(prepared.localized_values)?;
        if localized.is_empty() {
            values.localized.remove(&locale);
        } else {
            values.localized.insert(locale.clone(), localized);
        }
        if values.localized.len() > MAX_LOCALES {
            return Err(invalid("too many locales for this accounting document"));
        }
        save_values(tx, self, actor, &values).await?;
        values
            .localized
            .retain(|stored_locale, _| stored_locale == &locale);
        resolve(&schema, values, &locale, &locale)
    }

    /// Clear the annotations and retain the writer attribution on the owner row.
    async fn clear_fields(self, tx: &DatabaseTransaction, actor: Uuid) -> Result<(), FlexError> {
        lock_values(tx, self, actor).await?;
        save_values(tx, self, actor, &DocumentValues::default()).await
    }
}

async fn read_values(
    db: &impl ConnectionTrait,
    document: AccountingDocument,
) -> Result<DocumentValues, FlexError> {
    let row = db
        .query_one_raw(statement(
            db,
            "SELECT f.values_json FROM accounting_journal_transactions j
         LEFT JOIN accounting_document_fields f ON f.tenant_id=j.tenant_id AND f.journal_id=j.id
         WHERE j.tenant_id=$1 AND j.id=$2",
            [document.tenant_id.into(), document.journal_id.into()],
        ))
        .await
        .map_err(|_| storage())?
        .ok_or(FlexError::NotFound(document.journal_id))?;
    decode(&row)
}

async fn lock_values(
    tx: &DatabaseTransaction,
    document: AccountingDocument,
    actor: Uuid,
) -> Result<DocumentValues, FlexError> {
    if actor.is_nil() {
        return Err(invalid("authenticated accounting actor is required"));
    }
    let row = tx.query_one_raw(statement(tx,
        "INSERT INTO accounting_document_fields (tenant_id,journal_id,values_json,updated_by,updated_at)
         SELECT tenant_id,id,$3,$4,$5 FROM accounting_journal_transactions WHERE tenant_id=$1 AND id=$2
         ON CONFLICT (tenant_id,journal_id) DO UPDATE SET values_json=accounting_document_fields.values_json
         RETURNING values_json",
        [document.tenant_id.into(), document.journal_id.into(),
            serde_json::to_value(DocumentValues::default()).map_err(|_| storage())?.into(),
            actor.into(), Utc::now().timestamp_millis().into()],
    )).await.map_err(|_| storage())?.ok_or(FlexError::NotFound(document.journal_id))?;
    decode(&row)
}

async fn save_values(
    tx: &DatabaseTransaction,
    document: AccountingDocument,
    actor: Uuid,
    values: &DocumentValues,
) -> Result<(), FlexError> {
    if serde_json::to_vec(values).map_err(|_| storage())?.len() > MAX_DOCUMENT_ANNOTATION_BYTES {
        return Err(invalid(
            "accounting document custom-field values are too large",
        ));
    }
    let values = serde_json::to_value(values).map_err(|_| storage())?;
    let update = tx
        .execute_raw(statement(
            tx,
            "UPDATE accounting_document_fields SET values_json=$1,updated_by=$2,updated_at=$3
         WHERE tenant_id=$4 AND journal_id=$5",
            [
                values.into(),
                actor.into(),
                Utc::now().timestamp_millis().into(),
                document.tenant_id.into(),
                document.journal_id.into(),
            ],
        ))
        .await
        .map_err(|_| storage())?;
    if update.rows_affected() != 1 {
        return Err(storage());
    }
    Ok(())
}

fn decode(row: &QueryResult) -> Result<DocumentValues, FlexError> {
    row.try_get_by::<Option<Value>, _>("values_json")
        .map_err(|_| storage())?
        .map(|value| serde_json::from_value(value).map_err(|_| storage()))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn resolve(
    schema: &CustomFieldsSchema,
    values: DocumentValues,
    locale: &str,
    tenant_default_locale: &str,
) -> Result<Option<Value>, FlexError> {
    let active = schema.active_definitions();
    let mut shared = values.shared;
    shared.retain(|key, _| active.iter().any(|field| field.field_key == *key));
    let shared = Value::Object(shared);
    resolve_attached_payload_from_values(
        schema,
        &shared,
        &values.localized,
        locale,
        tenant_default_locale,
    )
}

fn to_object(value: Option<Value>) -> Result<Map<String, Value>, FlexError> {
    match value {
        Some(Value::Object(value)) => Ok(value),
        Some(_) => Err(storage()),
        None => Ok(Map::new()),
    }
}

fn statement(
    db: &impl ConnectionTrait,
    sql: &str,
    parameters: impl IntoIterator<Item = SqlValue>,
) -> Statement {
    Statement::from_sql_and_values(db.get_database_backend(), sql, parameters)
}

fn storage() -> FlexError {
    FlexError::Database("accounting document annotations are unavailable".into())
}

fn invalid(message: &str) -> FlexError {
    FlexError::ValidationFailed(vec![FieldValidationError {
        field_key: "values".into(),
        message: message.into(),
        error_code: FieldErrorCode::InvalidFormat,
    }])
}

#[cfg(test)]
#[path = "../tests/document_fields.rs"]
mod tests;

// Selected owner adapter. The Flex schema is a dependency of the owner, not
// an owner-runtime service built by the transport.

struct NativeAnnotations {
    schema: SharedFlexGenericSchemaTransactionPort<DatabaseTransaction>,
}

pub fn in_process_document_annotations_port(
    schema: SharedFlexGenericSchemaTransactionPort<DatabaseTransaction>,
) -> SharedAccountingDocumentAnnotationsPort<DatabaseTransaction> {
    Arc::new(NativeAnnotations { schema })
}

fn domain_document(scope: AccountingAnnotationScope) -> AccountingDocument {
    AccountingDocument {
        tenant_id: scope.tenant_id,
        journal_id: scope.journal_id,
    }
}
fn decode_schema(
    scope: AccountingAnnotationScope,
    schema: &FlexAttachedSchema,
) -> Result<CustomFieldsSchema, PortError> {
    schema.verify_scope(scope.tenant_id, ACCOUNTING_DOCUMENT_ENTITY_TYPE)?;
    if schema
        .definitions
        .iter()
        .any(|field| !rustok_core::field_schema::is_valid_field_key(&field.field_key))
    {
        return Err(PortError::invariant_violation(
            "accounting.annotation_schema_invalid",
            "Invalid annotation definition",
        ));
    }
    let definitions = schema
        .definitions
        .iter()
        .map(rustok_core::field_schema::field_definition_from_source)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| {
            PortError::invariant_violation(
                "accounting.annotation_schema_invalid",
                "Invalid annotation definition",
            )
        })?;
    Ok(CustomFieldsSchema::new(definitions))
}
fn annotation_error(error: FlexError) -> PortError {
    match error {
        FlexError::NotFound(_) => PortError::not_found(
            "accounting.document_not_found",
            "Accounting document was not found",
        ),
        FlexError::InvalidLocale(_) => PortError::validation(
            "accounting.annotation_locale_invalid",
            "Invalid annotation locale",
        ),
        FlexError::ValidationFailed(errors) => PortError::validation(
            "accounting.annotation_invalid",
            errors
                .into_iter()
                .map(|e| format!("{}: {}", e.field_key, e.message))
                .collect::<Vec<_>>()
                .join("; "),
        ),
        _ => PortError::unavailable(
            "accounting.annotation_unavailable",
            "Accounting document annotations are unavailable",
        ),
    }
}
fn validate_actor(actor: Uuid) -> Result<(), PortError> {
    if actor.is_nil() {
        return Err(PortError::forbidden(
            "accounting.annotation_actor_required",
            "Accounting annotations require an authenticated user",
        ));
    }
    Ok(())
}

#[async_trait]
impl AccountingDocumentAnnotationsPort<DatabaseTransaction> for NativeAnnotations {
    async fn read_on(
        &self,
        tx: &DatabaseTransaction,
        scope: AccountingAnnotationScope,
        locale: &str,
        fallback: &str,
    ) -> Result<AccountingAnnotationReadProof, PortError> {
        scope.validate()?;
        validate_annotation_locale(locale)?;
        validate_annotation_locale(fallback)?;
        let schema = self
            .schema
            .read_on(tx, scope.tenant_id, ACCOUNTING_DOCUMENT_ENTITY_TYPE)
            .await?;
        let schema = decode_schema(scope, &schema)?;
        let values = domain_document(scope)
            .read_fields(tx, &schema, locale, fallback)
            .await
            .map_err(annotation_error)?;
        Ok(AccountingAnnotationReadProof {
            scope,
            locale: locale.into(),
            fallback_locale: fallback.into(),
            values,
        })
    }
    async fn update_in_tx(
        &self,
        tx: &DatabaseTransaction,
        scope: AccountingAnnotationScope,
        actor: Uuid,
        locale: &str,
        payload: Option<Value>,
    ) -> Result<AccountingAnnotationWriteProof, PortError> {
        scope.validate()?;
        validate_actor(actor)?;
        validate_annotation_locale(locale)?;
        let lease = self
            .schema
            .lock_in_tx(tx, scope.tenant_id, ACCOUNTING_DOCUMENT_ENTITY_TYPE)
            .await?;
        lease.verify(scope.tenant_id, ACCOUNTING_DOCUMENT_ENTITY_TYPE)?;
        let schema = decode_schema(scope, &lease.schema)?;
        let values = domain_document(scope)
            .update_fields(tx, actor, schema, locale, payload)
            .await
            .map_err(annotation_error)?;
        Ok(AccountingAnnotationWriteProof {
            scope,
            actor,
            locale: Some(locale.into()),
            values,
        })
    }
    async fn clear_in_tx(
        &self,
        tx: &DatabaseTransaction,
        scope: AccountingAnnotationScope,
        actor: Uuid,
    ) -> Result<AccountingAnnotationWriteProof, PortError> {
        scope.validate()?;
        validate_actor(actor)?;
        domain_document(scope)
            .clear_fields(tx, actor)
            .await
            .map_err(annotation_error)?;
        Ok(AccountingAnnotationWriteProof {
            scope,
            actor,
            locale: None,
            values: None,
        })
    }
    async fn last_editor_on(
        &self,
        tx: &DatabaseTransaction,
        scope: AccountingAnnotationScope,
    ) -> Result<AccountingAnnotationEditorProof, PortError> {
        scope.validate()?;
        let actor = domain_document(scope)
            .last_editor(tx)
            .await
            .map_err(annotation_error)?;
        Ok(AccountingAnnotationEditorProof { scope, actor })
    }
}
