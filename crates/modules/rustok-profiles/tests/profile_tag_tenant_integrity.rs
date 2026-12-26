mod support;
use chrono::Utc;
use rustok_core::MigrationSource;
use rustok_profiles::{ProfileStatus, ProfileVisibility, ProfilesModule, entities};
use rustok_taxonomy::{ModuleTermCreateInput, TaxonomyModule, TaxonomyService, TaxonomyTermKind};
use rustok_test_utils::db::setup_test_db;
use sea_orm::{DatabaseConnection, TransactionTrait};
use sea_orm_migration::prelude::SchemaManager;
use uuid::Uuid;

async fn setup() -> (DatabaseConnection, TaxonomyService) {
    let db = setup_test_db().await;
    let schema_manager = SchemaManager::new(&db);
    for migration in TaxonomyModule.migrations() {
        migration
            .up(&schema_manager)
            .await
            .expect("taxonomy migration should succeed");
    }
    for migration in ProfilesModule.migrations() {
        migration
            .up(&schema_manager)
            .await
            .expect("profiles migration should succeed");
    }
    let taxonomy = TaxonomyService::new(db.clone());
    (db, taxonomy)
}

async fn create_profile(db: &DatabaseConnection, tenant_id: Uuid, user_id: Uuid) {
    let now = Utc::now();
    support::insert::<entities::profile::Entity>(
        db,
        tenant_id,
        entities::profile::Model {
            user_id,
            handle: format!("user-{}", &user_id.to_string()[..8]),
            avatar_media_id: None,
            banner_media_id: None,
            preferred_locale: Some("en".to_string()),
            visibility: ProfileVisibility::Public,
            status: ProfileStatus::Active,
            created_at: now.into(),
            updated_at: now.into(),
        },
    )
    .await
    .expect("profile should be inserted");
}

async fn create_tag(
    db: &DatabaseConnection,
    taxonomy: &TaxonomyService,
    tenant_id: Uuid,
    name: &str,
) -> Uuid {
    let route_key = name.to_ascii_lowercase();
    let txn = db.begin().await.expect("transaction should start");
    let term_id = taxonomy
        .create_module_term_in_tx(
            &txn,
            tenant_id,
            TaxonomyTermKind::Tag,
            "profiles",
            ModuleTermCreateInput {
                locale: "en".to_string(),
                name: name.to_string(),
                slug: Some(route_key),
                canonical_key: None,
            },
        )
        .await
        .expect("profile tag should be created");
    txn.commit().await.expect("transaction should commit");
    term_id
}

#[tokio::test]
async fn storage_rejects_cross_tenant_profile_tag_attachment() {
    let (db, taxonomy) = setup().await;
    let profile_tenant = Uuid::new_v4();
    let foreign_tenant = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    create_profile(&db, profile_tenant, user_id).await;

    let local_term = create_tag(&db, &taxonomy, profile_tenant, "Local").await;
    let foreign_term = create_tag(&db, &taxonomy, foreign_tenant, "Foreign").await;
    let now = Utc::now();

    support::insert::<entities::profile_tag::Entity>(
        &db,
        profile_tenant,
        entities::profile_tag::Model {
            profile_user_id: user_id,
            term_id: local_term,
            created_at: now.into(),
        },
    )
    .await
    .expect("same-tenant tag attachment should succeed");

    let error = support::insert::<entities::profile_tag::Entity>(
        &db,
        profile_tenant,
        entities::profile_tag::Model {
            profile_user_id: user_id,
            term_id: foreign_term,
            created_at: (now + chrono::Duration::microseconds(1)).into(),
        },
    )
    .await
    .expect_err("storage must reject a cross-tenant taxonomy tag attachment");

    assert!(error.to_string().contains("profile tag tenant mismatch"));
}
