//! Immutable settings normalization evidence shared by all receipts using a schema.

use std::collections::HashMap;

use rustok_api::manifest_hash::hash_manifest_snapshot;
use rustok_settings::ModuleSettingSpec;
use sea_orm::{ConnectionTrait, DbErr, Statement};

use crate::backend::SupportedBackend;

const SETTINGS_OPERATION_PREFIX: &str = "settings.v2:";

pub(crate) struct ArchivedSchema {
    pub schema: HashMap<String, ModuleSettingSpec>,
    digest: String,
    document: String,
}

impl ArchivedSchema {
    pub(crate) fn new(schema: HashMap<String, ModuleSettingSpec>) -> Result<Self, DbErr> {
        let json = serde_json::to_value(&schema).map_err(serialization_error)?;
        Ok(Self {
            schema,
            digest: hash_manifest_snapshot(&json),
            document: serde_json::to_string(&json).map_err(serialization_error)?,
        })
    }

    pub(crate) fn operation(&self) -> String {
        format!("{SETTINGS_OPERATION_PREFIX}{}", self.digest)
    }

    pub(crate) fn digest(&self) -> &str {
        &self.digest
    }

    pub(crate) fn digest_from_operation(operation: &str) -> Option<&str> {
        operation.strip_prefix(SETTINGS_OPERATION_PREFIX)
    }

    pub(crate) async fn find<C: ConnectionTrait>(
        db: &C,
        slug: &str,
        digest: &str,
    ) -> Result<Option<Self>, DbErr> {
        let backend = SupportedBackend::new(db.get_database_backend())?;
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT schema_document FROM module_static_settings_schema_archive \
                     WHERE module_slug = {} AND schema_digest = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                [slug.into(), digest.into()],
            ))
            .await?;
        let Some(row) = row else { return Ok(None) };
        let document: String = row.try_get("", "schema_document")?;
        let schema = serde_json::from_str(&document).map_err(serialization_error)?;
        let archived = Self::new(schema)?;
        if archived.digest != digest {
            return Err(DbErr::Custom(
                "static settings schema archive digest mismatch".into(),
            ));
        }
        Ok(Some(archived))
    }

    pub(crate) async fn retain<C: ConnectionTrait>(&self, db: &C, slug: &str) -> Result<(), DbErr> {
        let backend = SupportedBackend::new(db.get_database_backend())?;
        let inserted = db
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_static_settings_schema_archive \
                     (module_slug, schema_digest, schema_document) VALUES ({}, {}, {}) \
                     ON CONFLICT (module_slug, schema_digest) DO NOTHING",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                ),
                [
                    slug.into(),
                    self.digest.as_str().into(),
                    self.document.as_str().into(),
                ],
            ))
            .await?;
        if inserted.rows_affected() == 0 && Self::find(db, slug, &self.digest).await?.is_none() {
            return Err(DbErr::Custom(
                "static settings schema archive entry disappeared".into(),
            ));
        }
        Ok(())
    }
}

fn serialization_error(error: serde_json::Error) -> DbErr {
    DbErr::Custom(format!("invalid static settings schema evidence: {error}"))
}
