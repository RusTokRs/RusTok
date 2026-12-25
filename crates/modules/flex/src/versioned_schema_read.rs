//! Versioned definition projection selected by the embedding deployment.
//! The library has no built-in entity or table names.
use crate::attached_field_read::{attached_read_tenant, verified_schema};
use async_trait::async_trait;
use flex_ports::{
    FieldDefinitionView, FlexVersionedAttachedSchema, FlexVersionedAttachedSchemaReadPort,
};
use rustok_api::{PortContext, PortError};
use sea_orm::{
    AccessMode, ConnectionTrait, DatabaseBackend, DatabaseConnection, FromQueryResult,
    IsolationLevel, Statement, TransactionTrait,
};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct FlexVersionedSchemaTables {
    entity_type: String,
    definitions: String,
    revisions: String,
}
impl FlexVersionedSchemaTables {
    pub fn new(entity_type: &str, definitions: &str, revisions: &str) -> Result<Self, PortError> {
        if !flex_ports::valid_registered_donor(entity_type)
            || !flex_ports::valid_schema_table_identifier(definitions)
            || !flex_ports::valid_schema_table_identifier(revisions)
            || definitions == revisions
        {
            return Err(PortError::validation(
                "flex.versioned_storage_invalid",
                "Invalid schema projection binding",
            ));
        }
        Ok(Self {
            entity_type: entity_type.into(),
            definitions: definitions.into(),
            revisions: revisions.into(),
        })
    }
    pub fn entity_type(&self) -> &str {
        &self.entity_type
    }
}
#[derive(FromQueryResult)]
struct DefinitionRow {
    id: Uuid,
    field_key: String,
    field_type: String,
    label: serde_json::Value,
    description: Option<serde_json::Value>,
    is_localized: bool,
    is_required: bool,
    default_value: Option<serde_json::Value>,
    validation: Option<serde_json::Value>,
    position: i32,
    is_active: bool,
    created_at: chrono::DateTime<chrono::FixedOffset>,
    updated_at: chrono::DateTime<chrono::FixedOffset>,
}
const COLUMNS: &str = "id, field_key, field_type, label, description, is_localized, is_required, default_value, validation, position, is_active, created_at, updated_at";

pub struct FlexVersionedSchemaReadService {
    db: DatabaseConnection,
    tables: FlexVersionedSchemaTables,
}
impl FlexVersionedSchemaReadService {
    pub fn new(db: DatabaseConnection, tables: FlexVersionedSchemaTables) -> Self {
        Self { db, tables }
    }
    pub async fn verify_storage(&self) -> Result<(), PortError> {
        let backend = self.db.get_database_backend();
        verify_dedicated_tables(&self.db, &self.tables).await?;
        self.db
            .query_all_raw(Statement::from_string(
                backend,
                format!(
                    "SELECT {COLUMNS} FROM \"{}\" LIMIT 0",
                    self.tables.definitions
                ),
            ))
            .await
            .map_err(|_| unavailable())?;
        self.db
            .query_all_raw(Statement::from_string(
                backend,
                format!(
                    "SELECT tenant_id, revision FROM \"{}\" LIMIT 0",
                    self.tables.revisions
                ),
            ))
            .await
            .map_err(|_| unavailable())?;
        Ok(())
    }
}
#[async_trait]
impl FlexVersionedAttachedSchemaReadPort for FlexVersionedSchemaReadService {
    async fn read_versioned_attached_schema(
        &self,
        context: PortContext,
        entity_type: &str,
    ) -> Result<FlexVersionedAttachedSchema, PortError> {
        read_versioned_schema(&self.db, &context, entity_type, &self.tables).await
    }
}
pub(crate) async fn read_versioned_schema(
    db: &DatabaseConnection,
    context: &PortContext,
    entity_type: &str,
    tables: &FlexVersionedSchemaTables,
) -> Result<FlexVersionedAttachedSchema, PortError> {
    let tenant_id = attached_read_tenant(context)?;
    if entity_type != tables.entity_type() {
        return Err(PortError::forbidden(
            "flex.versioned_schema_scope",
            "Schema projection is not selected for this entity",
        ));
    }
    let txn = match db.get_database_backend() {
        DatabaseBackend::Postgres => {
            db.begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await
        }
        _ => db.begin().await,
    }
    .map_err(|_| unavailable())?;
    // All identifiers were validated at construction; tenant is a bound parameter.
    if txn.get_database_backend() == DatabaseBackend::Postgres {
        txn.execute_unprepared(&format!(
            "LOCK TABLE \"{}\" IN ACCESS SHARE MODE",
            tables.definitions
        ))
        .await
        .map_err(|_| unavailable())?;
    }
    verify_dedicated_tables(&txn, tables).await?;
    let rows = DefinitionRow::find_by_statement(Statement::from_sql_and_values(
        txn.get_database_backend(),
        format!(
            "SELECT {COLUMNS} FROM \"{}\" WHERE tenant_id = $1 AND is_active = TRUE LIMIT {}",
            tables.definitions,
            flex_ports::MAX_FLEX_ATTACHED_FIELDS + 1
        ),
        [tenant_id.into()],
    ))
    .all(&txn)
    .await
    .map_err(|_| unavailable())?;
    let revision = txn
        .query_one_raw(Statement::from_sql_and_values(
            txn.get_database_backend(),
            format!(
                "SELECT revision FROM \"{}\" WHERE tenant_id = $1",
                tables.revisions
            ),
            [tenant_id.into()],
        ))
        .await
        .map_err(|_| unavailable())?
        .map(|row| {
            row.try_get::<i64>("", "revision")
                .map_err(|_| unavailable())
        })
        .transpose()?
        .unwrap_or_default();
    txn.commit().await.map_err(|_| unavailable())?;
    let definitions = rows
        .into_iter()
        .map(|row| FieldDefinitionView {
            id: row.id,
            field_key: row.field_key,
            field_type: row.field_type,
            label: row.label,
            description: row.description,
            is_localized: row.is_localized,
            is_required: row.is_required,
            default_value: row.default_value,
            validation: row.validation,
            position: row.position,
            is_active: row.is_active,
            created_at: row.created_at.to_rfc3339(),
            updated_at: row.updated_at.to_rfc3339(),
        })
        .collect();
    let snapshot = FlexVersionedAttachedSchema {
        revision,
        schema: verified_schema(tenant_id, entity_type, definitions)?,
    };
    snapshot.verify_scope(tenant_id, entity_type)?;
    Ok(snapshot)
}
/// This projection contract has no shared-table discriminator. Refuse a
/// multi-entity table rather than accidentally expose another entity's fields.
async fn verify_dedicated_tables(
    db: &impl ConnectionTrait,
    tables: &FlexVersionedSchemaTables,
) -> Result<(), PortError> {
    let backend = db.get_database_backend();
    let query = match backend {
        DatabaseBackend::Postgres => {
            "SELECT COUNT(*) AS count FROM pg_attribute WHERE attrelid = to_regclass($1) AND lower(attname) = 'entity_type' AND attnum > 0 AND NOT attisdropped"
        }
        DatabaseBackend::Sqlite => {
            "SELECT COUNT(*) AS count FROM pragma_table_info($1) WHERE lower(name) = 'entity_type'"
        }
        _ => return Err(unavailable()),
    };
    for table in [&tables.definitions, &tables.revisions] {
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                query,
                [table.clone().into()],
            ))
            .await
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        if row.try_get::<i64>("", "count").map_err(|_| unavailable())? != 0 {
            return Err(PortError::invariant_violation(
                "flex.versioned_storage_not_dedicated",
                "Versioned schema projection requires dedicated entity tables",
            ));
        }
    }
    Ok(())
}

fn unavailable() -> PortError {
    PortError::unavailable(
        "flex.attached_schema_unavailable",
        "Flex attached schema is temporarily unavailable",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identifiers_are_validated_and_no_owner_is_special() {
        assert!(
            FlexVersionedSchemaTables::new(
                "example.record",
                "example_definitions",
                "example_revisions"
            )
            .is_ok()
        );
        for invalid in ["", "other.table", "abc;DROP", "a\"b"] {
            assert!(
                FlexVersionedSchemaTables::new("example.record", invalid, "revisions").is_err()
            );
        }
    }
}
