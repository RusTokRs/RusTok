use std::{collections::HashMap, time::Duration};

use rustok_api::{PortActor, PortContext};
use rustok_core::{
    MigrationSource,
    field_schema::{FieldDefinition, FieldType},
};
use sea_orm::{ConnectOptions, Database, DatabaseConnection, TransactionTrait};
use sea_orm_migration::SchemaManager;
use serde_json::json;

use crate::{
    AccountType, AccountingJournalService, AccountingModule, CreateAccountInput,
    JournalPostingItem, PostJournalTransactionInput, PostingDirection,
    ports::AccountingJournalPort,
};

use super::*;

fn context(tenant: Uuid, key: &str) -> PortContext {
    PortContext::new(
        tenant.to_string(),
        PortActor::system(),
        "en",
        "annotation-test",
    )
    .with_idempotency_key(key)
    .with_deadline(Duration::from_secs(5))
}

fn schema() -> CustomFieldsSchema {
    CustomFieldsSchema::new(
        [
            ("document_note", FieldType::Text, true),
            ("project_number", FieldType::Integer, false),
        ]
        .into_iter()
        .map(|(key, field_type, is_localized)| FieldDefinition {
            field_key: key.into(),
            field_type,
            label: HashMap::from([("en".to_string(), key.to_string())]),
            description: None,
            is_localized,
            is_required: false,
            default_value: None,
            validation: None,
            position: 0,
            is_active: true,
        })
        .collect(),
    )
}

async fn annotation_lifecycle(db: DatabaseConnection) {
    db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY)")
        .await
        .unwrap();
    for migration in AccountingModule.migrations() {
        migration.up(&SchemaManager::new(&db)).await.unwrap();
    }

    let tenant_id = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    for tenant in [tenant_id, other_tenant] {
        db.execute_raw(statement(
            &db,
            "INSERT INTO tenants (id) VALUES ($1)",
            [tenant.into()],
        ))
        .await
        .unwrap();
    }
    // Production migrations for the generic Flex definition table and fence.
    for migration in flex::migrations::migrations().into_iter().take(2) {
        migration.up(&SchemaManager::new(&db)).await.unwrap();
    }
    for (key, kind, localized) in [
        ("document_note", "text", true),
        ("project_number", "integer", false),
    ] {
        db.execute_raw(statement(&db,
            "INSERT INTO flex_attached_field_definitions (id,tenant_id,entity_type,field_key,field_type,label,is_localized)
             VALUES ($1,$2,$3,$4,$5,$6,$7)",
            [Uuid::new_v4().into(),tenant_id.into(), ACCOUNTING_DOCUMENT_ENTITY_TYPE.into(),
                key.into(),kind.into(),json!({"en":key}).into(),localized.into()]
        )).await.unwrap();
    }
    let service = AccountingJournalService::new(db.clone());
    for (code, account_type) in [
        ("inventory", AccountType::Asset),
        ("clearing", AccountType::Liability),
    ] {
        service
            .create_account(
                context(tenant_id, code),
                CreateAccountInput {
                    code: code.into(),
                    name: code.into(),
                    account_type,
                    currency_code: None,
                    track_party: None,
                    track_contract: None,
                    track_item: None,
                    track_warehouse: None,
                },
            )
            .await
            .unwrap();
    }
    let original = service
        .post_transaction(
            context(tenant_id, "post"),
            PostJournalTransactionInput {
                transaction_number: None,
                document_type: "receipt".into(),
                document_id: Some(Uuid::new_v4()),
                description: None,
                posted_at: None,
                lines: [
                    ("inventory", PostingDirection::Debit),
                    ("clearing", PostingDirection::Credit),
                ]
                .into_iter()
                .map(|(code, direction)| JournalPostingItem {
                    account_code: code.into(),
                    direction,
                    amount_minor: 125,
                    currency_code: "USD".into(),
                    party_id: None,
                    contract_id: None,
                    item_id: None,
                    warehouse_id: None,
                    description: None,
                })
                .collect(),
            },
        )
        .await
        .unwrap();
    let actor = Uuid::new_v4();
    let document = AccountingDocument {
        tenant_id,
        journal_id: original.id,
    };
    assert_eq!(document.last_editor(&db).await.unwrap(), None);

    let tx = db.begin().await.unwrap();
    let values = document
        .update_fields(
            &tx,
            actor,
            schema(),
            "en",
            Some(json!({"document_note": "Verified", "project_number": 12})),
        )
        .await
        .unwrap();
    assert_eq!(
        values,
        Some(json!({"document_note": "Verified", "project_number": 12}))
    );
    tx.commit().await.unwrap();
    assert_eq!(document.last_editor(&db).await.unwrap(), Some(actor));

    let second_editor = Uuid::new_v4();
    let tx = db.begin().await.unwrap();
    document
        .update_fields(
            &tx,
            second_editor,
            schema(),
            "de",
            Some(json!({"document_note": "Geprüft"})),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        document.last_editor(&db).await.unwrap(),
        Some(second_editor)
    );
    assert!(matches!(
        AccountingDocument {
            tenant_id: other_tenant,
            journal_id: original.id
        }
        .last_editor(&db)
        .await,
        Err(FlexError::NotFound(_))
    ));
    assert_eq!(
        document
            .read_fields(&db, &schema(), "de", "en")
            .await
            .unwrap(),
        Some(json!({"document_note": "Geprüft", "project_number": 12}))
    );
    assert_eq!(
        document
            .read_fields(&db, &schema(), "fr", "en")
            .await
            .unwrap(),
        Some(json!({"document_note": "Verified", "project_number": 12}))
    );
    assert_eq!(
        document
            .read_fields(&db, &schema(), "gd", "fr-CA")
            .await
            .unwrap(),
        Some(json!({"project_number":12}))
    );
    let tx = db.begin().await.unwrap();
    let edited = document
        .update_fields(
            &tx,
            actor,
            schema(),
            "fr",
            Some(json!({"project_number": 42})),
        )
        .await
        .unwrap();
    assert_eq!(edited, Some(json!({"project_number": 42})));
    tx.commit().await.unwrap();
    assert_eq!(
        document
            .read_fields(&db, &schema(), "fr", "en")
            .await
            .unwrap(),
        Some(json!({"document_note": "Verified", "project_number": 42}))
    );

    let tx = db.begin().await.unwrap();
    assert!(matches!(
        document
            .update_fields(
                &tx,
                actor,
                schema(),
                "de",
                Some(json!({"project_number": "twelve"})),
            )
            .await,
        Err(FlexError::ValidationFailed(_))
    ));
    tx.rollback().await.unwrap();

    let foreign = AccountingDocument {
        tenant_id: other_tenant,
        ..document
    };
    assert!(matches!(
        foreign.read_fields(&db, &schema(), "en", "en").await,
        Err(FlexError::NotFound(_))
    ));
    let tx = db.begin().await.unwrap();
    assert!(matches!(
        foreign.clear_fields(&tx, actor).await,
        Err(FlexError::NotFound(_))
    ));
    tx.rollback().await.unwrap();

    let tx = db.begin().await.unwrap();
    document.clear_fields(&tx, actor).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        document
            .read_fields(&db, &schema(), "en", "en")
            .await
            .unwrap(),
        None
    );
    let saved = service
        .read_transaction(context(tenant_id, "read"), document.journal_id)
        .await
        .unwrap();
    assert_eq!(saved, original);

    let schema_port = flex::in_process_generic_schema_transaction_port({
        let mut donors = flex_ports::FlexDonorRegistry::default();
        donors
            .declare(flex_ports::FlexDonorDescriptor {
                owner: "accounting",
                entity_type: "accounting.document",
                resource: Some(rustok_api::Resource::Accounting),
                storage: flex_ports::FlexDonorStorage::OwnerAnnotations,
                versioned: None,
            })
            .unwrap();
        donors
    });
    let port = in_process_document_annotations_port(schema_port.clone());
    let scope = AccountingAnnotationScope {
        tenant_id,
        journal_id: original.id,
    };
    let tx = db.begin().await.unwrap();
    let proof = port
        .update_in_tx(
            &tx,
            scope,
            actor,
            "en",
            Some(json!({"document_note":"Selected", "project_number":77})),
        )
        .await
        .unwrap();
    assert_eq!(
        proof.clone().verify(scope, actor, Some("en")).unwrap(),
        Some(json!({"document_note":"Selected", "project_number":77}))
    );
    assert!(proof.verify(scope, second_editor, Some("en")).is_err());
    tx.commit().await.unwrap();
    let tx = db.begin().await.unwrap();
    let proof = port.read_on(&tx, scope, "de", "en").await.unwrap();
    assert_eq!(
        proof.clone().verify(scope, "de", "en").unwrap(),
        Some(json!({"document_note":"Selected", "project_number":77}))
    );
    assert!(proof.verify(scope, "en", "de").is_err());
    assert_eq!(
        port.last_editor_on(&tx, scope)
            .await
            .unwrap()
            .verify(scope)
            .unwrap(),
        Some(actor)
    );
    tx.commit().await.unwrap();

    // A previously unused, full script/region locale needs no schema or
    // storage change. This native test does not register tenant languages.
    let tx = db.begin().await.unwrap();
    let new_locale = "sr-Latn-RS";
    assert_eq!(
        port.update_in_tx(
            &tx,
            scope,
            actor,
            new_locale,
            Some(json!({"document_note":"Novi jezik"}))
        )
        .await
        .unwrap()
        .verify(scope, actor, Some(new_locale))
        .unwrap(),
        Some(json!({"document_note":"Novi jezik","project_number":77}))
    );
    assert_eq!(
        port.read_on(&tx, scope, new_locale, "en")
            .await
            .unwrap()
            .verify(scope, new_locale, "en")
            .unwrap(),
        Some(json!({"document_note":"Novi jezik","project_number":77}))
    );
    assert_eq!(
        port.read_on(&tx, scope, "en", "en")
            .await
            .unwrap()
            .verify(scope, "en", "en")
            .unwrap(),
        Some(json!({"document_note":"Selected","project_number":77}))
    );
    for invalid in ["und", "sr_latn_rs", "en-*"] {
        assert!(
            port.update_in_tx(
                &tx,
                scope,
                actor,
                invalid,
                Some(json!({"document_note":"must not persist"}))
            )
            .await
            .is_err()
        );
        assert!(port.read_on(&tx, scope, invalid, "en").await.is_err());
    }
    tx.commit().await.unwrap();

    // Wrong actor/scope, forged schema response, and rejected response cannot
    // mutate the journal or commit an annotation.
    let tx = db.begin().await.unwrap();
    assert!(
        port.update_in_tx(
            &tx,
            scope,
            Uuid::nil(),
            "en",
            Some(json!({"project_number":99}))
        )
        .await
        .is_err()
    );
    let missing = AccountingAnnotationScope {
        tenant_id: other_tenant,
        ..scope
    };
    assert!(port.clear_in_tx(&tx, missing, actor).await.is_err());
    tx.rollback().await.unwrap();
    let fake = in_process_document_annotations_port(Arc::new(WrongSchema {
        inner: schema_port.clone(),
    }));
    let tx = db.begin().await.unwrap();
    assert!(fake.read_on(&tx, scope, "en", "en").await.is_err());
    assert!(
        fake.update_in_tx(&tx, scope, actor, "en", Some(json!({"project_number":999})))
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    let tx = db.begin().await.unwrap();
    let mut receipt = port
        .update_in_tx(
            &tx,
            scope,
            second_editor,
            "en",
            Some(json!({"project_number":999})),
        )
        .await
        .unwrap();
    receipt.scope.journal_id = Uuid::new_v4();
    assert!(receipt.verify(scope, second_editor, Some("en")).is_err());
    tx.rollback().await.unwrap();
    let tx = db.begin().await.unwrap();
    assert_eq!(
        port.read_on(&tx, scope, "en", "en")
            .await
            .unwrap()
            .verify(scope, "en", "en")
            .unwrap(),
        Some(json!({"document_note":"Selected", "project_number":77}))
    );
    assert_eq!(
        port.last_editor_on(&tx, scope)
            .await
            .unwrap()
            .verify(scope)
            .unwrap(),
        Some(actor)
    );
    tx.commit().await.unwrap();

    // On PostgreSQL a selected schema fence must serialize a concurrent
    // definition mutation with this annotation transaction.
    if db.get_database_backend() == sea_orm::DatabaseBackend::Postgres {
        let tx = db.begin().await.unwrap();
        port.update_in_tx(&tx, scope, actor, "en", Some(json!({"project_number":78})))
            .await
            .unwrap()
            .verify(scope, actor, Some("en"))
            .unwrap();
        let writer_db = db.clone();
        let writer_schema = schema_port.clone();
        let (ready, started) = tokio::sync::oneshot::channel();
        let mut writer =
            tokio::spawn(async move {
                let writer_tx = writer_db.begin().await.unwrap();
                ready.send(()).unwrap();
                writer_schema
                    .lock_in_tx(&writer_tx, tenant_id, ACCOUNTING_DOCUMENT_ENTITY_TYPE)
                    .await
                    .unwrap()
                    .verify(tenant_id, ACCOUNTING_DOCUMENT_ENTITY_TYPE)
                    .unwrap();
                writer_tx.execute_raw(statement(&writer_tx,
                "UPDATE flex_attached_field_definitions SET is_active=false WHERE tenant_id=$1",
                [tenant_id.into()])).await.unwrap();
                writer_tx.commit().await.unwrap();
            });
        started.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut writer)
                .await
                .is_err(),
            "definition mutation crossed the annotation schema fence"
        );
        tx.commit().await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), writer)
            .await
            .unwrap()
            .unwrap();
    }
    // Clear still works after all definitions are disabled, and keeps attribution.
    db.execute_raw(statement(
        &db,
        "UPDATE flex_attached_field_definitions SET is_active=false WHERE tenant_id=$1",
        [tenant_id.into()],
    ))
    .await
    .unwrap();
    let tx = db.begin().await.unwrap();
    assert!(
        port.update_in_tx(
            &tx,
            scope,
            second_editor,
            "en",
            Some(json!({"project_number":1}))
        )
        .await
        .is_err()
    );
    tx.rollback().await.unwrap();
    let tx = db.begin().await.unwrap();
    port.clear_in_tx(&tx, scope, second_editor)
        .await
        .unwrap()
        .verify(scope, second_editor, None)
        .unwrap();
    assert_eq!(
        port.last_editor_on(&tx, scope)
            .await
            .unwrap()
            .verify(scope)
            .unwrap(),
        Some(second_editor)
    );
    tx.commit().await.unwrap();
    db.execute_raw(statement(
        &db,
        "UPDATE flex_attached_field_definitions SET is_active=true WHERE tenant_id=$1",
        [tenant_id.into()],
    ))
    .await
    .unwrap();
    let tx = db.begin().await.unwrap();
    assert_eq!(
        port.read_on(&tx, scope, "en", "en")
            .await
            .unwrap()
            .verify(scope, "en", "en")
            .unwrap(),
        None
    );
    tx.commit().await.unwrap();
    assert_eq!(
        service
            .read_transaction(context(tenant_id, "selected-read"), original.id)
            .await
            .unwrap(),
        original
    );
}

struct WrongSchema {
    inner: SharedFlexGenericSchemaTransactionPort<DatabaseTransaction>,
}
#[async_trait]
impl flex_ports::FlexGenericSchemaTransactionPort<DatabaseTransaction> for WrongSchema {
    async fn read_on(
        &self,
        tx: &DatabaseTransaction,
        tenant_id: Uuid,
        entity_type: &str,
    ) -> Result<FlexAttachedSchema, PortError> {
        let mut schema = self.inner.read_on(tx, tenant_id, entity_type).await?;
        schema.tenant_id = Uuid::new_v4();
        Ok(schema)
    }
    async fn lock_in_tx(
        &self,
        tx: &DatabaseTransaction,
        tenant_id: Uuid,
        entity_type: &str,
    ) -> Result<flex_ports::FlexAttachedSchemaLease, PortError> {
        let mut lease = self.inner.lock_in_tx(tx, tenant_id, entity_type).await?;
        lease.schema.tenant_id = Uuid::new_v4();
        Ok(lease)
    }
}

#[tokio::test]
async fn flex_annotations_preserve_posted_journal_on_sqlite() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    annotation_lifecycle(db).await;
}

#[tokio::test]
#[ignore = "requires PostgreSQL with create schema privilege"]
async fn flex_annotations_preserve_posted_journal_on_postgres() {
    let url = std::env::var("RUSTOK_ACCOUNTING_FLEX_POSTGRES_URL").unwrap();
    let admin = Database::connect(&url).await.unwrap();
    let schema = format!("accounting_flex_test_{}", Uuid::new_v4().simple());
    admin
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();
    let mut options = ConnectOptions::new(url);
    options.set_schema_search_path(&schema);
    annotation_lifecycle(Database::connect(options).await.unwrap()).await;
    admin
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}
