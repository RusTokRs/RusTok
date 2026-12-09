#![cfg(feature = "mod-product")]

mod support;
use support::test_auth_config;

use std::{error::Error, sync::Arc, time::Duration};

use rustok_api::{PortActor, PortContext, PortErrorKind, TenantLocale};
use rustok_core::ModuleRegistry;
use rustok_migrations::Migrator;
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use rustok_product::{
    ProductModule,
    services::{
        AttributeGroupTranslationInput, AttributeTranslationInput, AttributeValueType,
        BindCategoryAttributeInput, CatalogCategoryKind, CategoryAttributeBindingKind,
        CategoryTranslationInput, CreateCatalogCategoryInput, CreateCategoryAttributeGroupInput,
        CreateProductAttributeInput, ProductCatalogSchemaService,
    },
};
use rustok_server::{
    auth::AuthConfig,
    common::settings::RustokSettings,
    services::{
        module_event_dispatcher::build_shared_runtime_extensions_with_host_providers,
        server_runtime_context::ServerRuntimeContext,
    },
};
use rustok_test_utils::translation::assert_change_cursor_replay;
use rustok_test_utils::{
    assert_postgres_url, connect_postgres, create_postgres_database,
    drop_postgres_database_if_exists, postgres_database_url, unique_postgres_database_name,
};
use rustok_translation_targets::{
    ListTranslationResourcesRequest, OwnerSlug, ReadTranslationResourceRequest, ResourceKind,
    TranslationDataClassification, TranslationFieldPatch, TranslationPatchRequest,
    TranslationResourceSnapshot, TranslationTargetChangesRequest, TranslationTargetProgressRequest,
    TranslationTargetProvider, translation_target_registry,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::MigratorTrait;
use serde_json::json;
use uuid::Uuid;

const ADMIN_URL_ENV: &str = "RUSTOK_MIGRATION_SMOKE_ADMIN_URL";
const OWNER_SLUG: &str = "product";
const RESOURCE_KIND: &str = "category_form";

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires PostgreSQL admin access"]
async fn product_category_form_registered_translation_provider_multi_replica_evidence_postgres()
-> TestResult<()> {
    let admin_url = std::env::var(ADMIN_URL_ENV)
        .unwrap_or_else(|_| "postgres://postgres:postgres@localhost:5432/postgres".to_string());
    assert_postgres_url(&admin_url);
    let database_name = unique_postgres_database_name("rustok_category_form_translation_evidence");
    let database_url = postgres_database_url(&admin_url, &database_name);
    let admin = connect_postgres(&admin_url).await?;
    drop_postgres_database_if_exists(&admin, &database_name).await?;
    create_postgres_database(&admin, &database_name).await?;

    let result = run_contract(&database_url).await;
    drop_postgres_database_if_exists(&admin, &database_name).await?;
    admin.close().await?;
    result
}

async fn run_contract(database_url: &str) -> TestResult<()> {
    let auth_config = test_auth_config();
    let seed_connection = connect_postgres(database_url).await?;
    Migrator::up(&seed_connection, None).await?;
    let tenant_id = Uuid::new_v4();
    let other_tenant_id = Uuid::new_v4();
    seed_tenant(&seed_connection, tenant_id, "category-form-main").await?;
    seed_tenant(&seed_connection, other_tenant_id, "category-form-isolated").await?;

    let owner = owner_service(seed_connection.clone());
    let actor_id = Uuid::new_v4();
    let category = owner
        .create_category(tenant_id, actor_id, source_category("catalog-details"))
        .await?;
    let first_group = owner
        .create_category_group(
            tenant_id,
            actor_id,
            source_group(category.id, "core", 0, "Core details"),
        )
        .await?;
    let other_category = owner
        .create_category(
            other_tenant_id,
            actor_id,
            source_category("isolated-details"),
        )
        .await?;
    owner
        .create_category_group(
            other_tenant_id,
            actor_id,
            source_group(other_category.id, "isolated", 0, "Isolated details"),
        )
        .await?;

    let provider = registered_provider(seed_connection.clone(), auth_config.clone());
    let list_request = ListTranslationResourcesRequest {
        source_locale: TenantLocale::new("en")?,
        target_locale: TenantLocale::new("fr")?,
        cursor: None,
        limit: 10,
    };
    let listed = provider
        .list_resources(read_context(tenant_id, "list"), list_request.clone())
        .await?;
    assert_eq!(listed.resources.len(), 1);
    assert!(listed.next_cursor.is_none());
    let identity = listed.resources[0].identity.clone();
    assert_eq!(identity.owner_slug.as_str(), OWNER_SLUG);
    assert_eq!(identity.resource_kind.as_str(), RESOURCE_KIND);
    assert_eq!(identity.resource_id.as_str(), category.id.to_string());
    assert!(identity.subresource_id.is_none());

    let other_listed = provider
        .list_resources(
            read_context(other_tenant_id, "other-list"),
            list_request.clone(),
        )
        .await?;
    assert_eq!(other_listed.resources.len(), 1);
    assert_eq!(
        other_listed.resources[0].identity.resource_id.as_str(),
        other_category.id.to_string()
    );

    let read_request = ReadTranslationResourceRequest {
        identity: identity.clone(),
        source_locale: TenantLocale::new("en")?,
        target_locale: TenantLocale::new("fr")?,
    };
    let initial = provider
        .read_resource(read_context(tenant_id, "initial"), read_request.clone())
        .await?;
    assert_eq!(initial.summary.display_label, "catalog-details");
    assert_eq!(initial.fields.len(), 1);
    let first_group_key = format!("group:{}", first_group.id);
    let group = field(&initial, &first_group_key);
    assert_eq!(group.source_value, "Core details");
    assert!(group.descriptor.required);
    assert_eq!(
        group.descriptor.classification,
        TranslationDataClassification::Public
    );
    assert!(group.descriptor.ai_export_allowed);
    assert!(group.exact_target_value.is_none());
    assert!(initial.fields.iter().all(|field| {
        field.descriptor.key.as_str().starts_with("group:")
            && field.descriptor.classification == TranslationDataClassification::Public
            && field.descriptor.ai_export_allowed
    }));

    let owner_changes = provider
        .read_changes(
            read_context(tenant_id, "owner-create"),
            TranslationTargetChangesRequest {
                after: None,
                limit: 10,
            },
        )
        .await?;
    assert_eq!(owner_changes.changes.len(), 1);
    assert_eq!(owner_changes.changes[0].identity, identity);
    assert_eq!(
        owner_changes.changes[0].resource_revision,
        initial.summary.resource_revision
    );
    let owner_cursor = owner_changes.next_cursor.expect("owner cursor");

    let initial_progress = provider
        .read_progress(
            read_context(tenant_id, "initial-progress"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    assert_eq!(initial_progress.resources, 1);
    assert_eq!(initial_progress.complete_resources, 0);
    assert_eq!(initial_progress.required_units, 1);
    assert_eq!(initial_progress.exact_required_units, 0);
    assert_eq!(initial_progress.optional_units, 0);
    assert_eq!(initial_progress.exact_optional_units, 0);

    let first_connection = connect_postgres(database_url).await?;
    let second_connection = connect_postgres(database_url).await?;
    let first_provider = registered_provider(first_connection.clone(), auth_config.clone());
    let second_provider = registered_provider(second_connection.clone(), auth_config.clone());

    let first_patch = full_patch(&initial, "premier");
    let first_receipt = first_provider
        .apply_patch(
            apply_context(tenant_id, "first-apply", "category-form-first-apply"),
            first_patch.clone(),
        )
        .await?;
    let replay = second_provider
        .apply_patch(
            apply_context(tenant_id, "first-replay", "category-form-first-apply"),
            first_patch,
        )
        .await?;
    assert_eq!(
        replay.provider_receipt_id,
        first_receipt.provider_receipt_id
    );
    assert_eq!(replay.resource_revision, first_receipt.resource_revision);
    assert_eq!(replay.target_revision, first_receipt.target_revision);

    let completed = provider
        .read_progress(
            read_context(tenant_id, "completed-progress"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    assert_eq!(completed.required_units, 1);
    assert_eq!(completed.exact_required_units, 1);
    assert_eq!(completed.complete_resources, 1);

    let replica_one = first_provider
        .read_resource(read_context(tenant_id, "replica-one"), read_request.clone())
        .await?;
    let replica_two = second_provider
        .read_resource(read_context(tenant_id, "replica-two"), read_request.clone())
        .await?;
    assert_eq!(
        replica_one.summary.resource_revision,
        replica_two.summary.resource_revision
    );
    let first_race = first_provider.apply_patch(
        apply_context(tenant_id, "race-one", "category-form-race-one"),
        full_patch(&replica_one, "race-a"),
    );
    let second_race = second_provider.apply_patch(
        apply_context(tenant_id, "race-two", "category-form-race-two"),
        full_patch(&replica_two, "race-b"),
    );
    let (first_result, second_result) = tokio::join!(first_race, second_race);
    let race_winner = match (first_result, second_result) {
        (Ok(receipt), Err(error)) | (Err(error), Ok(receipt)) => {
            assert_eq!(error.kind, PortErrorKind::Conflict);
            receipt
        }
        other => {
            panic!("expected exactly one concurrent Product Category Form CAS winner: {other:?}")
        }
    };

    let after_race = provider
        .read_resource(read_context(tenant_id, "after-race"), read_request.clone())
        .await?;
    assert_eq!(
        after_race.summary.resource_revision,
        race_winner.resource_revision
    );

    let frozen_first = provider
        .read_changes(
            read_context(tenant_id, "frozen-first"),
            TranslationTargetChangesRequest {
                after: Some(owner_cursor),
                limit: 1,
            },
        )
        .await?;
    assert_eq!(frozen_first.changes.len(), 1);
    assert_eq!(
        frozen_first.changes[0].resource_revision,
        first_receipt.resource_revision
    );
    let frozen_cursor = frozen_first.next_cursor.expect("frozen cursor");

    let stale_patch = full_patch(&after_race, "stale");
    let second_group = owner
        .create_category_group(
            tenant_id,
            actor_id,
            source_group(category.id, "advanced", 1, "Advanced details"),
        )
        .await?;

    let frozen_second = provider
        .read_changes(
            read_context(tenant_id, "frozen-second"),
            TranslationTargetChangesRequest {
                after: Some(frozen_cursor),
                limit: 10,
            },
        )
        .await?;
    assert_eq!(frozen_second.changes.len(), 1);
    assert_eq!(
        frozen_second.changes[0].resource_revision,
        race_winner.resource_revision
    );
    let frozen_terminal = frozen_second.next_cursor.expect("frozen terminal");

    let next_window = provider
        .read_changes(
            read_context(tenant_id, "next-window"),
            TranslationTargetChangesRequest {
                after: Some(frozen_terminal),
                limit: 10,
            },
        )
        .await?;
    assert_eq!(next_window.changes.len(), 1);
    let late_group_revision = next_window.changes[0].resource_revision.clone();

    let stale_error = provider
        .apply_patch(
            apply_context(tenant_id, "stale", "category-form-stale-after-group"),
            stale_patch,
        )
        .await
        .expect_err("late canonical group creation must invalidate an old Translation patch");
    assert_eq!(stale_error.kind, PortErrorKind::Conflict);

    let after_late_group = provider
        .read_resource(
            read_context(tenant_id, "after-late-group"),
            read_request.clone(),
        )
        .await?;
    assert_eq!(
        after_late_group.summary.resource_revision,
        late_group_revision
    );
    assert_eq!(after_late_group.fields.len(), 2);
    let second_group_key = format!("group:{}", second_group.id);
    assert_eq!(
        field(&after_late_group, &second_group_key).source_value,
        "Advanced details"
    );
    assert!(
        field(&after_late_group, &second_group_key)
            .exact_target_value
            .is_none()
    );

    let incomplete = provider
        .read_progress(
            read_context(tenant_id, "late-progress"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    assert_eq!(incomplete.required_units, 2);
    assert_eq!(incomplete.exact_required_units, 1);
    assert_eq!(incomplete.complete_resources, 0);

    let final_receipt = provider
        .apply_patch(
            apply_context(tenant_id, "final", "category-form-final-apply"),
            full_patch(&after_late_group, "final"),
        )
        .await?;
    let final_snapshot = provider
        .read_resource(read_context(tenant_id, "final-read"), read_request.clone())
        .await?;
    assert_eq!(
        final_snapshot.summary.resource_revision,
        final_receipt.resource_revision
    );
    let final_progress = provider
        .read_progress(
            read_context(tenant_id, "final-progress"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    assert_eq!(final_progress.required_units, 2);
    assert_eq!(final_progress.exact_required_units, 2);
    assert_eq!(final_progress.complete_resources, 1);
    let before_binding_cursor = final_progress.owner_change_cursor.clone();

    let bind_attribute = owner
        .create_attribute(tenant_id, actor_id, bind_only_attribute())
        .await?;
    let before_binding = provider
        .read_resource(
            read_context(tenant_id, "before-binding"),
            read_request.clone(),
        )
        .await?;
    owner
        .bind_category_attribute(
            tenant_id,
            actor_id,
            BindCategoryAttributeInput {
                category_id: category.id,
                attribute_id: bind_attribute.id,
                group_code: Some("core".into()),
                binding_kind: CategoryAttributeBindingKind::Addition,
                is_required: Some(false),
                is_disabled: false,
                position: Some(10),
                visibility_overrides: json!({}),
                validation_overrides: json!({}),
                variant_axis_policy: None,
                default_variant_axis: None,
                metadata: json!({"evidence": "binding-only"}),
            },
        )
        .await?;
    let after_binding = provider
        .read_resource(read_context(tenant_id, "after-binding"), read_request)
        .await?;
    assert_eq!(
        before_binding.summary.resource_revision,
        after_binding.summary.resource_revision
    );
    let after_binding_progress = provider
        .read_progress(
            read_context(tenant_id, "after-binding-progress"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    assert_eq!(
        before_binding_cursor, after_binding_progress.owner_change_cursor,
        "binding-only category-form mutation must not manufacture Translation change evidence"
    );

    let other_after = provider
        .list_resources(read_context(other_tenant_id, "other-after"), list_request)
        .await?;
    assert_eq!(other_after.resources.len(), 1);
    assert_eq!(
        other_after.resources[0].identity.resource_id.as_str(),
        other_category.id.to_string()
    );

    let replay_context = read_context(tenant_id, "cursor-replay");
    assert_change_cursor_replay(provider.as_ref(), replay_context).await?;

    drop(provider);
    drop(first_provider);
    drop(second_provider);
    first_connection.close().await?;
    second_connection.close().await?;
    seed_connection.close().await?;
    Ok(())
}

fn owner_service(db: DatabaseConnection) -> ProductCatalogSchemaService {
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    ProductCatalogSchemaService::new(db, event_bus)
}

fn registered_provider(
    db: DatabaseConnection,
    auth_config: AuthConfig,
) -> Arc<dyn TranslationTargetProvider> {
    let registry = ModuleRegistry::new().register(ProductModule);
    let settings = RustokSettings::default();
    let runtime = ServerRuntimeContext::new(db, settings.clone());
    let extensions = build_shared_runtime_extensions_with_host_providers(
        &registry,
        &settings,
        runtime,
        auth_config,
    )
    .expect("host composition must succeed");
    let targets = translation_target_registry(&extensions).expect("Translation registry");
    targets
        .get(
            &OwnerSlug::new(OWNER_SLUG).expect("owner slug"),
            &ResourceKind::new(RESOURCE_KIND).expect("resource kind"),
        )
        .expect("product/category_form provider")
}

fn source_category(slug: &str) -> CreateCatalogCategoryInput {
    CreateCatalogCategoryInput {
        parent_id: None,
        code: slug.into(),
        slug: slug.into(),
        kind: CatalogCategoryKind::Structural,
        position: 0,
        rule_config: json!({}),
        metadata: json!({"evidence": "category-form-translation"}),
        translations: vec![CategoryTranslationInput {
            locale: "en".into(),
            name: "Catalog details".into(),
            description: Some("Canonical Taxonomy-owned category copy".into()),
            meta_title: None,
            meta_description: None,
        }],
    }
}

fn source_group(
    category_id: Uuid,
    code: &str,
    position: i32,
    label: &str,
) -> CreateCategoryAttributeGroupInput {
    CreateCategoryAttributeGroupInput {
        category_id,
        code: code.into(),
        position,
        metadata: json!({}),
        translations: vec![AttributeGroupTranslationInput {
            locale: "en".into(),
            label: label.into(),
        }],
    }
}

fn bind_only_attribute() -> CreateProductAttributeInput {
    CreateProductAttributeInput {
        code: "material".into(),
        value_type: AttributeValueType::Text,
        scope: "product".into(),
        is_localized: false,
        is_filterable: false,
        is_searchable: false,
        is_sortable: false,
        is_comparable: false,
        show_on_storefront: true,
        show_in_admin_grid: true,
        search_weight: 0,
        filter_display: None,
        facet_mode: None,
        position: 0,
        validation: json!({}),
        default_value: None,
        metadata: json!({"evidence": "category-form-binding"}),
        translations: vec![AttributeTranslationInput {
            locale: "en".into(),
            label: "Material".into(),
            help_text: None,
            facet_label: None,
            seo_label: None,
        }],
    }
}

fn full_patch(snapshot: &TranslationResourceSnapshot, suffix: &str) -> TranslationPatchRequest {
    TranslationPatchRequest {
        identity: snapshot.summary.identity.clone(),
        source_locale: snapshot.source_locale.clone(),
        target_locale: snapshot.target_locale.clone(),
        expected_resource_revision: snapshot.summary.resource_revision.clone(),
        expected_source_revision: snapshot.source_revision.clone(),
        expected_target_revision: snapshot.target_revision.clone(),
        fields: snapshot
            .fields
            .iter()
            .map(|field| TranslationFieldPatch {
                key: field.descriptor.key.clone(),
                value: match field.descriptor.key.as_str() {
                    key if key.starts_with("group:") => {
                        format!("Groupe {suffix} {}", field.source_value)
                    }
                    key => panic!("unexpected Product Category Form field: {key}"),
                },
                expected_source_hash: field.source_hash.clone(),
            })
            .collect(),
        proposal_id: format!("category-form-proposal-{suffix}"),
        approval_receipt_id: format!("category-form-approval-{suffix}"),
    }
}

fn field<'a>(
    snapshot: &'a TranslationResourceSnapshot,
    key: &str,
) -> &'a rustok_translation_targets::TranslationFieldSnapshot {
    snapshot
        .fields
        .iter()
        .find(|field| field.descriptor.key.as_str() == key)
        .expect("translation field")
}

fn read_context(tenant_id: Uuid, suffix: &str) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::system(),
        "en",
        format!("category-form-postgres-{suffix}"),
    )
    .with_deadline(Duration::from_secs(30))
}

fn apply_context(tenant_id: Uuid, suffix: &str, key: &str) -> PortContext {
    read_context(tenant_id, suffix).with_idempotency_key(key)
}

async fn seed_tenant(
    database: &DatabaseConnection,
    tenant_id: Uuid,
    slug_prefix: &str,
) -> TestResult<()> {
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO tenants (id, name, slug) VALUES ($1, $2, $3)",
            vec![
                tenant_id.into(),
                "Product Category Form translation evidence".into(),
                format!("{slug_prefix}-{}", tenant_id.simple()).into(),
            ],
        ))
        .await?;
    Ok(())
}
