use async_trait::async_trait;
use flex_ports::{
    FlexAttachedBatchScope, FlexAttachedBatchSnapshot, FlexAttachedLocaleSnapshot,
    FlexAttachedValueScope, FlexAttachedValuesReadPort, FlexAttachedValuesTransactionPort,
    FlexAttachedWriteProof, FlexDonorId, SharedFlexAttachedValuesTransactionPort,
    read_verified_exact_locale, replace_verified_exact_locale,
};
use rustok_api::PortError;
use rustok_auth::user_flex;
use rustok_core::field_schema::{CustomFieldsSchema, FieldDefinition, FieldType};
use sea_orm::{
    ConnectionTrait, Database, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait,
};
use serde_json::{Map, Value, json};
use uuid::Uuid;

fn schema() -> CustomFieldsSchema {
    CustomFieldsSchema::new(
        [("tagline", true), ("badge", false)]
            .into_iter()
            .map(|(key, localized)| FieldDefinition {
                field_key: key.into(),
                field_type: FieldType::Text,
                label: Default::default(),
                description: None,
                is_localized: localized,
                is_required: false,
                default_value: None,
                validation: None,
                position: 0,
                is_active: true,
            })
            .collect(),
    )
}

#[derive(Clone, Copy)]
enum Corruption {
    WriteScope,
    Readback,
    ReadbackValue,
    BatchScope,
    DeleteScope,
    DeleteNoop,
}

struct Corrupt {
    inner: SharedFlexAttachedValuesTransactionPort<DatabaseTransaction>,
    mode: Corruption,
}

#[async_trait]
impl FlexAttachedValuesReadPort<DatabaseTransaction> for Corrupt {
    async fn read_exact_locale_on(
        &self,
        tx: &DatabaseTransaction,
        scope: &FlexAttachedValueScope,
        locale: &str,
    ) -> Result<FlexAttachedLocaleSnapshot, PortError> {
        let mut result = self.inner.read_exact_locale_on(tx, scope, locale).await?;
        if matches!(self.mode, Corruption::Readback) {
            result.values.remove("tagline");
            result
                .values
                .insert("different_field".into(), json!("wrong readback"));
        }
        if matches!(self.mode, Corruption::ReadbackValue) {
            result
                .values
                .insert("tagline".into(), json!("wrong content"));
        }
        Ok(result)
    }
    async fn read_localized_batch_on(
        &self,
        tx: &DatabaseTransaction,
        scope: &FlexAttachedBatchScope,
    ) -> Result<FlexAttachedBatchSnapshot, PortError> {
        let mut result = self.inner.read_localized_batch_on(tx, scope).await?;
        if matches!(self.mode, Corruption::BatchScope) {
            result.scope.tenant_id = Uuid::new_v4();
        }
        Ok(result)
    }
}

#[async_trait]
impl FlexAttachedValuesTransactionPort<DatabaseTransaction> for Corrupt {
    async fn replace_exact_locale_in_tx(
        &self,
        tx: &DatabaseTransaction,
        scope: &FlexAttachedValueScope,
        locale: &str,
        values: &Map<String, Value>,
    ) -> Result<FlexAttachedWriteProof, PortError> {
        let mut result = self
            .inner
            .replace_exact_locale_in_tx(tx, scope, locale, values)
            .await?;
        if matches!(self.mode, Corruption::WriteScope) {
            result.scope.donor = FlexDonorId("topic".into());
        }
        Ok(result)
    }
    async fn delete_all_locales_in_tx(
        &self,
        tx: &DatabaseTransaction,
        scope: &FlexAttachedValueScope,
    ) -> Result<FlexAttachedWriteProof, PortError> {
        if matches!(self.mode, Corruption::DeleteNoop) {
            return Ok(FlexAttachedWriteProof {
                scope: scope.clone(),
                locale: None,
            });
        }
        let mut result = self.inner.delete_all_locales_in_tx(tx, scope).await?;
        if matches!(self.mode, Corruption::DeleteScope) {
            result.scope.entity_id = Uuid::new_v4();
        }
        Ok(result)
    }
}

async fn exercise(db: DatabaseConnection) {
    let (uuid_ty, json_ty, time_ty) = match db.get_database_backend() {
        DbBackend::Postgres => ("UUID", "JSONB", "TIMESTAMPTZ"),
        DbBackend::Sqlite => ("TEXT", "TEXT", "TEXT"),
        other => panic!("unsupported test backend {other:?}"),
    };
    db.execute_unprepared(&format!(
        "CREATE TABLE flex_attached_localized_values (
            id {uuid_ty} PRIMARY KEY, tenant_id {uuid_ty} NOT NULL, entity_type TEXT NOT NULL,
            entity_id {uuid_ty} NOT NULL, field_key TEXT NOT NULL, locale TEXT NOT NULL,
            value {json_ty} NOT NULL, created_at {time_ty} NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at {time_ty} NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE (tenant_id, entity_type, entity_id, field_key, locale));
         CREATE TABLE users (id {uuid_ty} PRIMARY KEY, tenant_id {uuid_ty} NOT NULL, metadata {json_ty} NOT NULL);"
    )).await.unwrap();
    let tenant = Uuid::new_v4();
    let user = Uuid::new_v4();
    let port = flex::in_process_attached_values_transaction_port(
        flex_ports::FlexDonorRegistry::owner_values([("auth", "user"), ("forum", "topic")])
            .expect("static fixture donor declarations"),
    );
    let scope = FlexAttachedValueScope {
        tenant_id: tenant,
        donor: FlexDonorId("user".into()),
        entity_id: user,
    };
    let other = FlexAttachedValueScope {
        donor: FlexDonorId("topic".into()),
        ..scope.clone()
    };
    let foreign = FlexAttachedValueScope {
        tenant_id: Uuid::new_v4(),
        ..scope.clone()
    };
    let prepared = user_flex::prepare_create(
        schema(),
        Some(json!({"badge": "gold", "tagline": "Hello"})),
        "en",
    )
    .unwrap();
    let mut metadata = prepared.metadata.unwrap();
    metadata["operational"] = json!("preserve");
    let tx = db.begin().await.unwrap();
    tx.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO users(id,tenant_id,metadata) VALUES ($1,$2,$3)",
        [user.into(), tenant.into(), metadata.clone().into()],
    ))
    .await
    .unwrap();
    user_flex::persist_in_tx(
        &tx,
        Some(port.as_ref()),
        tenant,
        user,
        prepared.locale.as_deref().unwrap(),
        &prepared.localized_values.unwrap(),
    )
    .await
    .unwrap();
    for protected in [&other, &foreign] {
        replace_verified_exact_locale(
            port.as_ref(),
            &tx,
            protected,
            "en",
            &json!({"tagline":"protected"}),
        )
        .await
        .unwrap();
    }
    // Conflicting historical copies fail closed; identical copies normalize.
    let mut legacy_metadata = metadata.clone();
    legacy_metadata["tagline"] = json!("obsolete inline");
    assert!(
        user_flex::prepare_update_in_tx(
            &tx,
            Some(port.as_ref()),
            tenant,
            user,
            schema(),
            "en",
            &legacy_metadata,
            Some(json!({"badge":"gold"})),
        )
        .await
        .is_err()
    );
    legacy_metadata["tagline"] = json!("Hello");
    let exact = user_flex::prepare_update_in_tx(
        &tx,
        Some(port.as_ref()),
        tenant,
        user,
        schema(),
        "en",
        &legacy_metadata,
        Some(json!({"badge":"gold"})),
    )
    .await
    .unwrap();
    assert_eq!(exact.localized_values.unwrap()["tagline"], "Hello");
    assert_eq!(exact.metadata.unwrap(), metadata);
    // A ru patch cannot seed en as its exact value; shared owner keys are retained.
    let patch = user_flex::prepare_update_in_tx(
        &tx,
        Some(port.as_ref()),
        tenant,
        user,
        schema(),
        "ru",
        &metadata,
        Some(json!({"tagline":"Привет", "badge":"silver"})),
    )
    .await
    .unwrap();
    assert_eq!(
        patch.metadata.as_ref().unwrap(),
        &json!({"badge":"silver","operational":"preserve"})
    );
    metadata = patch.metadata.unwrap();
    tx.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "UPDATE users SET metadata=$1 WHERE id=$2 AND tenant_id=$3",
        [metadata.clone().into(), user.into(), tenant.into()],
    ))
    .await
    .unwrap();
    user_flex::persist_in_tx(
        &tx,
        Some(port.as_ref()),
        tenant,
        user,
        "ru",
        &patch.localized_values.unwrap(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let tx = db.begin().await.unwrap();
    for (locale, expected) in [("ru", "Привет"), ("en", "Hello"), ("de", "Hello")] {
        let result = user_flex::read_on(
            &tx,
            Some(port.as_ref()),
            tenant,
            user,
            &schema(),
            &metadata,
            locale,
            "en",
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(result["tagline"], expected);
        assert_eq!(result["badge"], "silver");
        assert!(result.get("operational").is_none());
    }
    assert!(
        user_flex::read_on(&tx, None, tenant, user, &schema(), &metadata, "ru", "en")
            .await
            .is_err()
    );
    assert!(
        user_flex::prepare_update_in_tx(
            &tx,
            None,
            tenant,
            user,
            schema(),
            "ru",
            &metadata,
            Some(json!({"tagline":"x"}))
        )
        .await
        .is_err()
    );
    let malformed = Corrupt {
        inner: port.clone(),
        mode: Corruption::BatchScope,
    };
    assert!(
        user_flex::read_on(
            &tx,
            Some(&malformed),
            tenant,
            user,
            &schema(),
            &metadata,
            "ru",
            "en"
        )
        .await
        .is_err()
    );
    tx.rollback().await.unwrap();

    for mode in [
        Corruption::WriteScope,
        Corruption::Readback,
        Corruption::ReadbackValue,
    ] {
        let tx = db.begin().await.unwrap();
        tx.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "UPDATE users SET metadata=$1 WHERE id=$2 AND tenant_id=$3",
            [
                json!({"badge":"rollback"}).into(),
                user.into(),
                tenant.into(),
            ],
        ))
        .await
        .unwrap();
        let corrupt = Corrupt {
            inner: port.clone(),
            mode,
        };
        assert!(
            user_flex::persist_in_tx(
                &tx,
                Some(&corrupt),
                tenant,
                user,
                "ru",
                &json!({"tagline":"rollback"})
            )
            .await
            .is_err()
        );
        tx.rollback().await.unwrap();
        let read_tx = db.begin().await.unwrap();
        let row = read_tx
            .query_one_raw(Statement::from_sql_and_values(
                db.get_database_backend(),
                "SELECT metadata FROM users WHERE id=$1 AND tenant_id=$2",
                [user.into(), tenant.into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<Value>("", "metadata").unwrap(), metadata);
        assert_eq!(
            read_verified_exact_locale(port.as_ref(), &read_tx, &scope, "ru")
                .await
                .unwrap()["tagline"],
            "Привет"
        );
        read_tx.rollback().await.unwrap();
    }

    for mode in [Corruption::DeleteScope, Corruption::DeleteNoop] {
        let tx = db.begin().await.unwrap();
        let corrupt = Corrupt {
            inner: port.clone(),
            mode,
        };
        assert!(
            user_flex::clear_in_tx(&tx, Some(&corrupt), tenant, user)
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
    }
    let tx = db.begin().await.unwrap();
    assert_eq!(
        read_verified_exact_locale(port.as_ref(), &tx, &scope, "en")
            .await
            .unwrap()["tagline"],
        "Hello"
    );
    user_flex::clear_in_tx(&tx, Some(port.as_ref()), tenant, user)
        .await
        .unwrap();
    assert!(
        read_verified_exact_locale(port.as_ref(), &tx, &scope, "en")
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        read_verified_exact_locale(port.as_ref(), &tx, &scope, "ru")
            .await
            .unwrap()
            .is_empty()
    );
    for protected in [&other, &foreign] {
        assert_eq!(
            read_verified_exact_locale(port.as_ref(), &tx, protected, "en")
                .await
                .unwrap()["tagline"],
            "protected"
        );
    }
    assert_eq!(
        user_flex::reserved_metadata(&schema(), &metadata),
        json!({"operational":"preserve"})
    );
    tx.commit().await.unwrap();
}

#[test]
fn explicit_user_fields_require_an_active_definition() {
    let error = user_flex::prepare_create(
        CustomFieldsSchema::new(vec![]),
        Some(json!({"undeclared":"value"})),
        "en",
    )
    .unwrap_err();
    assert!(
        matches!(error, rustok_core::field_schema::FlexError::ValidationFailed(errors)
        if errors.len() == 1 && errors[0].field_key == "custom_fields")
    );
    assert!(
        user_flex::prepare_create(CustomFieldsSchema::new(vec![]), Some(json!({})), "en").is_ok()
    );
}
#[tokio::test]
async fn selected_user_flex_contract_sqlite() {
    exercise(Database::connect("sqlite::memory:").await.unwrap()).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL database"]
async fn selected_user_flex_contract_postgres() {
    exercise(
        Database::connect(std::env::var("RUSTOK_USER_FLEX_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap(),
    )
    .await;
}
