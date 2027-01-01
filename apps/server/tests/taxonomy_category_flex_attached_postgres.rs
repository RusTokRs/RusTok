#![cfg(all(feature = "mod-taxonomy", feature = "mod-flex"))]

use std::{collections::HashMap, sync::Arc};

use flex::graphql::{AttachedValuesCommandError, AttachedValuesGraphqlPort};
use flex::{
    AttachedEntityRef, CreateFieldDefinitionCommand, FieldDefinitionService,
    GenericAttachedFieldDefinitionService, load_exact_locale_values,
    load_generic_attached_shared_values,
};
use rustok_api::{PortActor, PortContext};
use rustok_core::{
    SecurityContext, UserRole,
    field_schema::{FieldType, FlexError},
};
use rustok_migrations::Migrator;
use rustok_outbox::OutboxTransport;
use rustok_server::services::flex_attached_values::{
    FlexAttachedValuesGraphqlAdapter, FlexTaxonomyCategoryDeleteCleanup,
};
use rustok_taxonomy::{
    CreateTaxonomyTermInput, TaxonomyScopeType, TaxonomyService, TaxonomyTermKind,
    taxonomy_term_identity_exists,
};
use rustok_taxonomy_ports::TAXONOMY_CATEGORY_ENTITY_TYPE;
use rustok_test_utils::{postgres_fixture::with_postgres_database, unique_postgres_database_name};
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use sea_orm_migration::MigratorTrait;
use serde_json::json;
use uuid::Uuid;

fn admin() -> SecurityContext {
    SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()))
}

fn definition(field_key: &str, is_localized: bool) -> CreateFieldDefinitionCommand {
    CreateFieldDefinitionCommand {
        field_key: field_key.to_string(),
        field_type: FieldType::Text,
        label: HashMap::from([("en".to_string(), field_key.to_string())]),
        description: None,
        is_localized,
        is_required: false,
        default_value: None,
        validation: None,
        position: None,
    }
}

async fn create_term(
    service: &TaxonomyService,
    tenant_id: Uuid,
    kind: TaxonomyTermKind,
    name: &str,
) -> Uuid {
    service
        .create_term(
            tenant_id,
            admin(),
            CreateTaxonomyTermInput {
                kind,
                scope_type: TaxonomyScopeType::Global,
                scope_value: None,
                locale: "en".to_string(),
                name: name.to_string(),
                slug: None,
                canonical_key: Some(format!("{}-{}", name.to_ascii_lowercase(), Uuid::new_v4())),
                description: None,
                aliases: Vec::new(),
            },
        )
        .await
        .expect("taxonomy fixture should create")
}

#[tokio::test]
#[ignore = "requires RUSTOK_FLEX_TEST_POSTGRES_URL"]
async fn category_flex_transport_roundtrips_real_owner_and_hard_delete_cleans_values() {
    let url = std::env::var("RUSTOK_FLEX_TEST_POSTGRES_URL")
        .expect("RUSTOK_FLEX_TEST_POSTGRES_URL must be set");
    let name = unique_postgres_database_name("taxonomy_category_flex");
    with_postgres_database(&url, &name, |fixture| async move {
        let db = fixture.connection();
        // Use the actual selected server migration graph on the newly owned
        // database, rather than filling missing historical tables by hand.
        Migrator::up(&db, None).await?;
        let tenant_id = Uuid::new_v4();
        let other_tenant_id = Uuid::new_v4();
        for (id, name, slug) in [
            (tenant_id, "Category Flex fixture", "category-flex-fixture"),
            (other_tenant_id, "Unrelated tenant", "category-flex-other"),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO tenants (id, name, slug) VALUES ($1, $2, $3)",
                [id.into(), name.into(), slug.into()],
            )).await?;
            for (locale, is_default) in [("en", true), ("ar", false)] {
                db.execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "INSERT INTO tenant_locales (id, tenant_id, locale, name, native_name, is_default, is_enabled, policy_revision) VALUES ($1,$2,$3,$3,$3,$4,true,1)",
                    [Uuid::new_v4().into(), id.into(), locale.into(), is_default.into()],
                )).await?;
            }
        }
    let taxonomy = TaxonomyService::new(db.clone());
    let category_id = create_term(
        &taxonomy,
        tenant_id,
        TaxonomyTermKind::Category,
        "Flex Category",
    )
    .await;
    let tag_id = create_term(&taxonomy, tenant_id, TaxonomyTermKind::Tag, "Flex Tag").await;

    let definitions = GenericAttachedFieldDefinitionService::new(
        TAXONOMY_CATEGORY_ENTITY_TYPE,
        Arc::new(OutboxTransport::new(db.clone())),
    );
    definitions
        .create(
            &db,
            tenant_id,
            Some(Uuid::new_v4()),
            definition("badge", false),
        )
        .await
        .expect("shared Category definition should create");
    definitions
        .create(
            &db,
            tenant_id,
            Some(Uuid::new_v4()),
            definition("tagline", true),
        )
        .await
        .expect("localized Category definition should create");

    let adapter = FlexAttachedValuesGraphqlAdapter::new(db.clone(), Some(rustok_tenant::in_process_tenant_locale_policy_transaction_port()));
    let context = |locale| {
        PortContext::new(
            tenant_id.to_string(),
            PortActor::system(),
            locale,
            "test-category-flex",
        )
    };
    let english = adapter
        .update_values(
            context("en"),
            TAXONOMY_CATEGORY_ENTITY_TYPE,
            category_id,
            Some(json!({"badge": "gold", "tagline": "Hello"})),
        )
        .await
        .expect("real Category values should author")
        .expect("English Category values should resolve");
    assert_eq!(english, json!({"badge": "gold", "tagline": "Hello"}));

    let arabic = adapter
        .update_values(
            context("ar"),
            TAXONOMY_CATEGORY_ENTITY_TYPE,
            category_id,
            Some(json!({"tagline": "مرحبا"})),
        )
        .await
        .expect("Arabic Category values should author")
        .expect("Arabic Category values should resolve");
    assert_eq!(arabic, json!({"badge": "gold", "tagline": "مرحبا"}));

    // Withdrawal and language deactivation cannot change the retained
    // Arabic row or the shared badge. Exact display/storage access remains.
    let withheld = FlexAttachedValuesGraphqlAdapter::new(db.clone(), None);
    assert!(matches!(
        withheld.update_values(context("ar"), TAXONOMY_CATEGORY_ENTITY_TYPE, category_id,
            Some(json!({"tagline": "must not persist"}))).await,
        Err(AttachedValuesCommandError::Owner(error)) if error.code == "flex.donor_locale_unavailable"
    ));
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE tenant_locales SET is_enabled = CASE WHEN locale = 'ar' THEN false ELSE is_enabled END,
         policy_revision = 2 WHERE tenant_id = $1",
        [tenant_id.into()],
    )).await?;
    assert!(matches!(
        adapter.update_values(context("ar"), TAXONOMY_CATEGORY_ENTITY_TYPE, category_id,
            Some(json!({"tagline": "must not persist"}))).await,
        Err(AttachedValuesCommandError::Owner(error)) if error.code == "tenant.locale_disabled"
    ));
    assert_eq!(adapter.resolve_values(context("ar"), TAXONOMY_CATEGORY_ENTITY_TYPE, category_id, "en").await?,
        Some(json!({"badge": "gold", "tagline": "مرحبا"})));
    let fallback = adapter
        .resolve_values(
            PortContext::new(
                tenant_id.to_string(),
                PortActor::system(),
                "fr",
                "test-category-flex",
            ),
            TAXONOMY_CATEGORY_ENTITY_TYPE,
            category_id,
            "en",
        )
        .await
        .expect("Category fallback should resolve")
        .expect("fallback values should exist");
    assert_eq!(fallback, json!({"badge": "gold", "tagline": "Hello"}));

    assert!(matches!(
        adapter
            .update_values(
                context("en"),
                TAXONOMY_CATEGORY_ENTITY_TYPE,
                tag_id,
                Some(json!({"badge": "forbidden"})),
            )
            .await,
        Err(AttachedValuesCommandError::Flex(FlexError::NotFound(id))) if id == tag_id
    ));
    assert!(matches!(
        adapter
            .resolve_values(
                PortContext::new(other_tenant_id.to_string(), PortActor::system(), "en", "test-category-flex"),
                TAXONOMY_CATEGORY_ENTITY_TYPE,
                category_id,
                "en",
            )
            .await,
        Err(FlexError::NotFound(id)) if id == category_id
    ));

    taxonomy
        .delete_category_with_cleanup(
            tenant_id,
            category_id,
            admin(),
            &FlexTaxonomyCategoryDeleteCleanup::detached(),
        )
        .await
        .expect("Category hard delete with Flex cleanup should commit atomically");

    assert!(
        !taxonomy_term_identity_exists(&db, tenant_id, TaxonomyTermKind::Category, category_id)
            .await
            .expect("deleted Category identity lookup should succeed")
    );
    let entity = AttachedEntityRef {
        tenant_id,
        entity_type: TAXONOMY_CATEGORY_ENTITY_TYPE,
        entity_id: category_id,
    };
    assert_eq!(
        load_generic_attached_shared_values(&db, entity)
            .await
            .expect("shared storage lookup should succeed"),
        json!({})
    );
    assert!(
        load_exact_locale_values(
            &db,
            tenant_id,
            TAXONOMY_CATEGORY_ENTITY_TYPE,
            category_id,
            "en",
        )
        .await
        .expect("English localized lookup should succeed")
        .is_none()
    );
    assert!(
        load_exact_locale_values(
            &db,
            tenant_id,
            TAXONOMY_CATEGORY_ENTITY_TYPE,
            category_id,
            "ar",
        )
        .await
        .expect("Arabic localized lookup should succeed")
        .is_none()
    );
    Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    })
    .await
    .expect("exclusive Category Flex fixture should finish and clean up");
}
