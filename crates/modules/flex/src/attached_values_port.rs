//! The selected Flex owner implements its own shared localized value store.
use async_trait::async_trait;
use flex_ports::{
    FlexAttachedBatchScope, FlexAttachedBatchSnapshot, FlexAttachedLocaleSnapshot,
    FlexAttachedValueScope, FlexAttachedValuesReadPort, FlexAttachedValuesTransactionPort,
    FlexAttachedWriteProof, SharedFlexAttachedValuesReadPort,
    SharedFlexAttachedValuesTransactionPort, validate_exact_attached_locale,
};
use rustok_api::PortError;
use rustok_core::field_schema::FlexError;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction};
use serde_json::{Map, Value};
use std::{collections::BTreeMap, sync::Arc};

struct NativeAttachedValues(flex_ports::FlexDonorRegistry);
impl NativeAttachedValues {
    fn admit(&self, entity_type: &str) -> Result<(), PortError> {
        if !self
            .0
            .get(entity_type)
            .is_some_and(|d| d.storage == flex_ports::FlexDonorStorage::OwnerValues)
        {
            return Err(PortError::forbidden(
                "flex.donor_unregistered",
                "Owner-value donor is not registered",
            ));
        }
        Ok(())
    }
}

pub fn in_process_attached_values_read_port(
    donors: flex_ports::FlexDonorRegistry,
) -> SharedFlexAttachedValuesReadPort<DatabaseConnection> {
    Arc::new(NativeAttachedValues(donors))
}
pub fn in_process_attached_values_transaction_port(
    donors: flex_ports::FlexDonorRegistry,
) -> SharedFlexAttachedValuesTransactionPort<DatabaseTransaction> {
    Arc::new(NativeAttachedValues(donors))
}

fn map_storage_error(error: FlexError) -> PortError {
    match error {
        FlexError::Database(_) => {
            tracing::error!("Flex native attached value storage operation failed");
            PortError::unavailable(
                "flex.attached_storage_failed",
                "Attached value storage is unavailable",
            )
        }
        _ => PortError::invariant_violation(
            "flex.attached_storage_invalid",
            "Attached value storage is inconsistent",
        ),
    }
}

#[async_trait]
impl<C: ConnectionTrait + Sync> FlexAttachedValuesReadPort<C> for NativeAttachedValues {
    async fn read_exact_locale_on(
        &self,
        connection: &C,
        scope: &FlexAttachedValueScope,
        locale: &str,
    ) -> Result<FlexAttachedLocaleSnapshot, PortError> {
        scope.validate()?;
        self.admit(scope.donor.entity_type())?;
        validate_exact_attached_locale(locale)?;
        let value = crate::attached::load_exact_locale_values(
            connection,
            scope.tenant_id,
            scope.donor.entity_type(),
            scope.entity_id,
            locale,
        )
        .await
        .map_err(map_storage_error)?;
        let values = match value {
            None => Map::new(),
            Some(Value::Object(fields)) => fields,
            Some(_) => {
                return Err(PortError::invariant_violation(
                    "flex.attached_storage_invalid",
                    "Attached values are inconsistent",
                ));
            }
        };
        Ok(FlexAttachedLocaleSnapshot {
            scope: scope.clone(),
            locale: locale.into(),
            values,
        })
    }
    async fn read_localized_batch_on(
        &self,
        connection: &C,
        scope: &FlexAttachedBatchScope,
    ) -> Result<FlexAttachedBatchSnapshot, PortError> {
        scope.validate()?;
        self.admit(scope.donor.entity_type())?;
        let values = if scope.entity_ids.is_empty() {
            BTreeMap::new()
        } else {
            crate::attached_translation_storage::load_attached_translation_localized_values(
                connection,
                scope.tenant_id,
                scope.donor.entity_type(),
                &scope.entity_ids,
            )
            .await
            .map_err(map_storage_error)?
        };
        let snapshot = FlexAttachedBatchSnapshot {
            scope: scope.clone(),
            values,
        };
        snapshot.verify_scope(scope)?;
        Ok(snapshot)
    }
}

#[async_trait]
impl FlexAttachedValuesTransactionPort<DatabaseTransaction> for NativeAttachedValues {
    async fn replace_exact_locale_in_tx(
        &self,
        txn: &DatabaseTransaction,
        scope: &FlexAttachedValueScope,
        locale: &str,
        values: &Map<String, Value>,
    ) -> Result<FlexAttachedWriteProof, PortError> {
        scope.validate()?;
        self.admit(scope.donor.entity_type())?;
        validate_exact_attached_locale(locale)?;
        crate::attached::persist_localized_values(
            txn,
            scope.tenant_id,
            scope.donor.entity_type(),
            scope.entity_id,
            locale,
            &Value::Object(values.clone()),
        )
        .await
        .map_err(map_storage_error)?;
        Ok(FlexAttachedWriteProof {
            scope: scope.clone(),
            locale: Some(locale.into()),
        })
    }
    async fn delete_all_locales_in_tx(
        &self,
        txn: &DatabaseTransaction,
        scope: &FlexAttachedValueScope,
    ) -> Result<FlexAttachedWriteProof, PortError> {
        scope.validate()?;
        self.admit(scope.donor.entity_type())?;
        crate::attached::delete_attached_localized_values(
            txn,
            scope.tenant_id,
            scope.donor.entity_type(),
            scope.entity_id,
        )
        .await
        .map_err(map_storage_error)?;
        Ok(FlexAttachedWriteProof {
            scope: scope.clone(),
            locale: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flex_ports::{
        FlexDonorId, delete_verified_all_locales, read_verified_exact_locale,
        read_verified_localized_batch, replace_verified_exact_locale,
    };
    use sea_orm::{ConnectionTrait, Database, DbBackend, TransactionTrait};
    use serde_json::json;
    use uuid::Uuid;

    async fn exercise(db: DatabaseConnection) {
        let sql = match db.get_database_backend() {
            DbBackend::Postgres => {
                "CREATE TABLE flex_attached_localized_values (
                id UUID PRIMARY KEY, tenant_id UUID NOT NULL, entity_type TEXT NOT NULL,
                entity_id UUID NOT NULL, field_key TEXT NOT NULL, locale TEXT NOT NULL,
                value JSONB NOT NULL, created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
                UNIQUE (tenant_id, entity_type, entity_id, field_key, locale))"
            }
            DbBackend::Sqlite => {
                "CREATE TABLE flex_attached_localized_values (
                id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, entity_type TEXT NOT NULL,
                entity_id TEXT NOT NULL, field_key TEXT NOT NULL, locale TEXT NOT NULL,
                value TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                UNIQUE (tenant_id, entity_type, entity_id, field_key, locale))"
            }
            _ => panic!("unsupported test backend"),
        };
        db.execute_unprepared(sql).await.unwrap();
        let tenant_id = Uuid::new_v4();
        let entity_id = Uuid::new_v4();
        let order = FlexAttachedValueScope {
            tenant_id,
            donor: FlexDonorId("order".into()),
            entity_id,
        };
        let topic = FlexAttachedValueScope {
            donor: FlexDonorId("topic".into()),
            ..order.clone()
        };
        let foreign = FlexAttachedValueScope {
            tenant_id: Uuid::new_v4(),
            ..order.clone()
        };
        let tx_port = in_process_attached_values_transaction_port(
            flex_ports::FlexDonorRegistry::owner_values([("order", "order"), ("forum", "topic")])
                .unwrap(),
        );
        let read_port = in_process_attached_values_read_port(
            flex_ports::FlexDonorRegistry::owner_values([("order", "order"), ("forum", "topic")])
                .unwrap(),
        );
        let txn = db.begin().await.unwrap();
        replace_verified_exact_locale(
            tx_port.as_ref(),
            &txn,
            &order,
            "en",
            &json!({"gift":"rollback"}),
        )
        .await
        .unwrap();
        assert_eq!(
            read_verified_exact_locale(tx_port.as_ref(), &txn, &order, "en")
                .await
                .unwrap()["gift"],
            "rollback"
        );
        txn.rollback().await.unwrap();
        assert!(
            read_verified_exact_locale(read_port.as_ref(), &db, &order, "en")
                .await
                .unwrap()
                .is_empty()
        );

        let txn = db.begin().await.unwrap();
        for (scope, locale, val) in [
            (&order, "en", "hello"),
            (&order, "fr", "bonjour"),
            (&topic, "en", "topic"),
            (&foreign, "en", "foreign"),
        ] {
            replace_verified_exact_locale(
                tx_port.as_ref(),
                &txn,
                scope,
                locale,
                &json!({"gift":val}),
            )
            .await
            .unwrap();
        }
        txn.commit().await.unwrap();
        assert!(
            read_verified_exact_locale(read_port.as_ref(), &db, &order, "de")
                .await
                .unwrap()
                .is_empty()
        );
        let batch = FlexAttachedBatchScope {
            tenant_id,
            donor: order.donor.clone(),
            entity_ids: vec![entity_id, Uuid::new_v4()],
        };
        let values = read_verified_localized_batch(read_port.as_ref(), &db, &batch)
            .await
            .unwrap();
        assert_eq!(values.len(), 1);
        assert_eq!(values[&entity_id]["en"]["gift"], "hello");
        assert_eq!(values[&entity_id]["fr"]["gift"], "bonjour");

        let txn = db.begin().await.unwrap();
        assert!(
            replace_verified_exact_locale(
                tx_port.as_ref(),
                &txn,
                &order,
                "en",
                &json!("not an object")
            )
            .await
            .is_err()
        );
        assert_eq!(
            read_verified_exact_locale(tx_port.as_ref(), &txn, &order, "en")
                .await
                .unwrap()["gift"],
            "hello"
        );
        txn.rollback().await.unwrap();

        let txn = db.begin().await.unwrap();
        delete_verified_all_locales(tx_port.as_ref(), &txn, &order)
            .await
            .unwrap();
        assert!(
            read_verified_localized_batch(tx_port.as_ref(), &txn, &batch)
                .await
                .unwrap()
                .is_empty()
        );
        txn.rollback().await.unwrap();
        assert_eq!(
            read_verified_exact_locale(read_port.as_ref(), &db, &order, "fr")
                .await
                .unwrap()["gift"],
            "bonjour"
        );
        let txn = db.begin().await.unwrap();
        delete_verified_all_locales(tx_port.as_ref(), &txn, &order)
            .await
            .unwrap();
        txn.commit().await.unwrap();
        assert!(
            read_verified_localized_batch(read_port.as_ref(), &db, &batch)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            read_verified_exact_locale(read_port.as_ref(), &db, &topic, "en")
                .await
                .unwrap()["gift"],
            "topic"
        );
        assert_eq!(
            read_verified_exact_locale(read_port.as_ref(), &db, &foreign, "en")
                .await
                .unwrap()["gift"],
            "foreign"
        );
    }

    #[tokio::test]
    async fn selected_native_storage_is_scoped_exact_and_transactional_on_sqlite() {
        exercise(Database::connect("sqlite::memory:").await.unwrap()).await;
    }

    #[tokio::test]
    async fn exact_read_refuses_duplicate_stored_fields() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE flex_attached_localized_values (
            id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, entity_type TEXT NOT NULL,
            entity_id TEXT NOT NULL, field_key TEXT NOT NULL, locale TEXT NOT NULL,
            value TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP)",
        )
        .await
        .unwrap();
        let scope = FlexAttachedValueScope {
            tenant_id: Uuid::new_v4(),
            donor: FlexDonorId("order".into()),
            entity_id: Uuid::new_v4(),
        };
        for value in ["first", "second"] {
            db.execute_raw(sea_orm::Statement::from_sql_and_values(
                DbBackend::Sqlite, "INSERT INTO flex_attached_localized_values (id,tenant_id,entity_type,entity_id,field_key,locale,value) VALUES (?,?,?,?,?,?,?)",
                vec![Uuid::new_v4().into(),scope.tenant_id.into(),"order".into(),scope.entity_id.into(),"gift".into(),"en".into(),json!(value).into()],
            )).await.unwrap();
        }
        let reader = in_process_attached_values_read_port(
            flex_ports::FlexDonorRegistry::owner_values([("order", "order"), ("forum", "topic")])
                .unwrap(),
        );
        assert!(
            read_verified_exact_locale(reader.as_ref(), &db, &scope, "en")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL database with no attached values table (RUSTOK_FLEX_DONOR_TEST_POSTGRES_URL)"]
    async fn selected_native_storage_is_scoped_exact_and_transactional_on_postgres() {
        let url = std::env::var("RUSTOK_FLEX_DONOR_TEST_POSTGRES_URL").unwrap();
        exercise(Database::connect(url).await.unwrap()).await;
    }
}
