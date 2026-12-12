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
