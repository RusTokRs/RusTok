use sea_orm::{ActiveModelTrait, ConnectionTrait, DatabaseConnection, Set};
use serde_json::json;
use uuid::Uuid;

mod definitions {
    rustok_core::define_field_definitions_entity!("topic_field_definitions");
}

pub async fn install_defaults(db: &DatabaseConnection, tenant: Uuid) {
    db.execute_unprepared(
        "CREATE TABLE IF NOT EXISTS flex_attached_localized_values (
            id TEXT PRIMARY KEY NOT NULL, tenant_id TEXT NOT NULL, entity_type TEXT NOT NULL,
            entity_id TEXT NOT NULL, field_key TEXT NOT NULL, locale TEXT NOT NULL,
            value TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE (tenant_id, entity_type, entity_id, field_key, locale)
        )",
    )
    .await
    .unwrap();
    let now = chrono::Utc::now();
    for (key, localized, default_value) in [
        ("classification", false, "support"),
        ("summary", true, "Default summary"),
    ] {
        definitions::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant),
            field_key: Set(key.into()),
            field_type: Set("text".into()),
            label: Set(json!({"en":key})),
            is_localized: Set(localized),
            is_required: Set(true),
            default_value: Set(Some(json!(default_value))),
            position: Set(0),
            is_active: Set(true),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
            ..Default::default()
        }
        .insert(db)
        .await
        .unwrap();
    }
}

pub fn runtime() -> rustok_forum::ForumTopicFlexRuntime {
    rustok_forum::ForumTopicFlexRuntime::new(flex::in_process_attached_values_transaction_port(
        flex_ports::FlexDonorRegistry::owner_values([("forum", "topic")]).unwrap(),
    ))
}

pub async fn assert_defaults(db: &DatabaseConnection, tenant: Uuid, source: Uuid, target: Uuid) {
    use sea_orm::EntityTrait;
    let target = rustok_forum::forum_topic::Entity::find_by_id(target)
        .one(db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(target.metadata, json!({"classification":"support"}));
    assert_eq!(
        flex::load_exact_locale_values(db, tenant, "topic", target.id, "en")
            .await
            .unwrap(),
        Some(json!({"summary":"Default summary"}))
    );
    assert!(
        flex::load_exact_locale_values(db, tenant, "topic", source, "en")
            .await
            .unwrap()
            .is_none()
    );
}
