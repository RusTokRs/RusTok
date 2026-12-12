//! Owner-local custom-field annotations on posted Accounting documents.

use std::collections::BTreeMap;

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
pub struct AccountingDocument {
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
    pub async fn read_fields(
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
    pub async fn update_fields(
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
    pub async fn clear_fields(
        self,
        tx: &DatabaseTransaction,
        actor: Uuid,
    ) -> Result<(), FlexError> {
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
