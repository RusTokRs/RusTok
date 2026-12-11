#![cfg(feature = "mod-product")]

mod support;
use support::test_auth_config;

use std::{error::Error, sync::Arc, time::Duration};

use rustok_api::{Patch, PortActor, PortContext, PortErrorKind, TenantLocale};
use rustok_core::ModuleRegistry;
use rustok_migrations::Migrator;
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use rustok_product::{
    CatalogService, CommerceError, ProductModule,
    dto::{CreateProductInput, CreateVariantInput, ProductTranslationInput, UpdateProductInput},
};
use rustok_server::{
    auth::AuthConfig, common::settings::RustokSettings,
    services::module_event_dispatcher::build_shared_runtime_extensions_with_host_providers,
};
use rustok_test_utils::translation::assert_change_cursor_replay;
use rustok_test_utils::{
    assert_postgres_url, connect_postgres, create_postgres_database,
    drop_postgres_database_if_exists, postgres_database_url, unique_postgres_database_name,
};
use rustok_translation_targets::{
    ListTranslationResourcesRequest, OwnerSlug, ReadTranslationResourceRequest, ResourceKind,
    TranslationFieldPatch, TranslationPatchRequest, TranslationResourceLifecycle,
    TranslationResourceSnapshot, TranslationTargetChangesRequest, TranslationTargetProgressRequest,
    TranslationTargetProvider, TranslationValueProfile, translation_target_registry,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::MigratorTrait;
use serde_json::json;
use uuid::Uuid;

const ADMIN_URL_ENV: &str = "RUSTOK_MIGRATION_SMOKE_ADMIN_URL";
const OWNER_SLUG: &str = "product";
const RESOURCE_KIND: &str = "product";

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires PostgreSQL admin access"]
async fn product_registered_translation_provider_multi_replica_evidence_postgres() -> TestResult<()>
{
    let admin_url = std::env::var(ADMIN_URL_ENV)
        .unwrap_or_else(|_| "postgres://postgres:postgres@localhost:5432/postgres".to_string());
    assert_postgres_url(&admin_url);
    let database_name = unique_postgres_database_name("rustok_product_translation_evidence");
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
    seed_tenant(&seed_connection, tenant_id, "product-main").await?;
    seed_tenant(&seed_connection, other_tenant_id, "product-isolated").await?;

    let owner = owner_service(seed_connection.clone());
    let actor_id = Uuid::new_v4();
    let product = owner
        .create_product(tenant_id, actor_id, initial_product())
        .await?;
    let product_id = product.id;

    // A stale predecessor revision is refused before any row changes; the row lock the owner takes
    // keeps the check and the write atomic on Postgres.
    let stale = owner
        .update_product(
            tenant_id,
            actor_id,
            product_id,
            UpdateProductInput {
                vendor: Patch::Set("Stale Product Evidence Vendor".into()),
                expected_revision: Some(product.revision + 1),
                ..Default::default()
            },
        )
        .await
        .expect_err("a stale predecessor revision must be refused");
    assert!(matches!(stale, CommerceError::Validation(_)));
    assert!(stale.to_string().contains("product revision conflict"));
    let refused = owner.get_product(tenant_id, product_id).await?;
    assert_eq!(refused.revision, product.revision);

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
    assert_eq!(identity.resource_id.as_str(), product_id.to_string());
    assert!(identity.subresource_id.is_none());
    assert!(
        provider
            .list_resources(read_context(other_tenant_id, "isolation"), list_request)
            .await?
            .resources
            .is_empty()
    );

    let owner_change = provider
        .read_changes(
            read_context(tenant_id, "owner-create"),
            TranslationTargetChangesRequest {
                after: None,
                limit: 10,
            },
        )
        .await?;
    assert_eq!(owner_change.changes.len(), 1);
    assert_eq!(
        owner_change.changes[0].lifecycle,
        TranslationResourceLifecycle::Active
    );
    let owner_cursor = owner_change.next_cursor.expect("owner cursor");

    let read_request = ReadTranslationResourceRequest {
        identity: identity.clone(),
        source_locale: TenantLocale::new("en")?,
        target_locale: TenantLocale::new("fr")?,
    };
    let initial = provider
        .read_resource(read_context(tenant_id, "initial"), read_request.clone())
        .await?;
    assert_eq!(field(&initial, "title").source_value, "Autumn Product");
    assert!(field(&initial, "title").exact_target_value.is_none());
    assert_eq!(
        field(&initial, "description").descriptor.profile,
        TranslationValueProfile::PlainText
    );
    assert_eq!(
        owner_change.changes[0].resource_revision,
        initial.summary.resource_revision
    );

    let first_connection = connect_postgres(database_url).await?;
    let second_connection = connect_postgres(database_url).await?;
    let first_provider = registered_provider(first_connection.clone(), auth_config.clone());
    let second_provider = registered_provider(second_connection.clone(), auth_config.clone());

    let first_patch = patch(
        &initial,
        "Produit d'automne",
        "produit-automne",
        "Produit saisonnier <format>",
        "Produit d'automne meta",
        "Meta description saisonniere",
        "first",
    );
    for (field_key, value, code) in [
        ("handle", "   ".to_string(), "required_target_value_missing"),
        ("handle", "é".repeat(256), "target_field_invalid"),
        ("meta_description", "é".repeat(501), "target_field_invalid"),
    ] {
        let mut invalid = first_patch.clone();
        invalid
            .fields
            .iter_mut()
            .find(|field| field.key.as_str() == field_key)
            .expect("Product field under test")
            .value = value;
        let validation = first_provider
            .validate_patch(read_context(tenant_id, "invalid-product-copy"), invalid)
            .await?;
        assert!(!validation.accepted);
        assert!(validation.issues.iter().any(|issue| {
            issue.code == code
                && issue
                    .field
                    .as_ref()
                    .is_some_and(|key| key.as_str() == field_key)
        }));
    }

    let revision_before_apply = owner.get_product(tenant_id, product_id).await?.revision;
    let first_receipt = first_provider
        .apply_patch(
            apply_context(tenant_id, "first-apply", "product-first-apply"),
            first_patch.clone(),
        )
        .await?;
    let replay = second_provider
        .apply_patch(
            apply_context(tenant_id, "first-replay", "product-first-apply"),
            first_patch,
        )
        .await?;
    assert_eq!(
        replay.provider_receipt_id,
        first_receipt.provider_receipt_id
    );
    assert_eq!(replay.resource_revision, first_receipt.resource_revision);
    assert_eq!(replay.target_revision, first_receipt.target_revision);
    assert_eq!(
        owner.get_product(tenant_id, product_id).await?.revision,
        revision_before_apply + 1,
        "a replay must not advance the Product predecessor a second time"
    );

    let first_snapshot = first_provider
        .read_resource(read_context(tenant_id, "replica-one"), read_request.clone())
        .await?;
    let second_snapshot = second_provider
        .read_resource(read_context(tenant_id, "replica-two"), read_request.clone())
        .await?;
    assert_eq!(
        field(&first_snapshot, "description")
            .exact_target_value
            .as_deref(),
        Some("Produit saisonnier <format>")
    );
    assert_eq!(
        first_snapshot.summary.resource_revision,
        second_snapshot.summary.resource_revision
    );
    let first_apply = first_provider.apply_patch(
        apply_context(tenant_id, "race-one", "product-race-one"),
        patch(
            &first_snapshot,
            "Produit A",
            "produit-a",
            "Description A",
            "Meta A",
            "Meta description A",
            "race-one",
        ),
    );
    let second_apply = second_provider.apply_patch(
        apply_context(tenant_id, "race-two", "product-race-two"),
        patch(
            &second_snapshot,
            "Produit B",
            "produit-b",
            "Description B",
            "Meta B",
            "Meta description B",
            "race-two",
        ),
    );
    let (first_result, second_result) = tokio::join!(first_apply, second_apply);
    let winner = match (first_result, second_result) {
        (Ok(receipt), Err(error)) | (Err(error), Ok(receipt)) => {
            assert_eq!(error.kind, PortErrorKind::Conflict);
            receipt
        }
        other => panic!("expected exactly one concurrent CAS winner: {other:?}"),
    };

    let progress = provider
        .read_progress(
            read_context(tenant_id, "progress"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    assert_eq!(progress.resources, 1);
    assert_eq!(progress.complete_resources, 1);
    assert_eq!(progress.required_units, progress.exact_required_units);
    assert_eq!(progress.optional_units, progress.exact_optional_units);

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

    let before_noop = provider
        .read_resource(read_context(tenant_id, "before-noop"), read_request.clone())
        .await?;
    let progress_before_noop = provider
        .read_progress(
            read_context(tenant_id, "progress-before-noop"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    let predecessor = owner.get_product(tenant_id, product_id).await?.revision;
    let updated = owner
        .update_product(
            tenant_id,
            actor_id,
            product_id,
            UpdateProductInput {
                vendor: Patch::Set("Vendor changed outside translation revision".into()),
                expected_revision: Some(predecessor),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(updated.revision, predecessor + 1);
    let progress_after_noop = provider
        .read_progress(
            read_context(tenant_id, "progress-after-noop"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    assert_eq!(
        progress_before_noop.owner_change_cursor,
        progress_after_noop.owner_change_cursor
    );
    let after_noop = provider
        .read_resource(read_context(tenant_id, "after-noop"), read_request.clone())
        .await?;
    assert_eq!(
        before_noop.summary.resource_revision,
        after_noop.summary.resource_revision
    );

    let mut owner_update = owner_translations(&before_noop);
    let source = owner_update
        .iter_mut()
        .find(|translation| translation.locale == "en")
        .expect("source owner translation");
    source.title = "Autumn Product Revised".into();
    source.description = Some("Revised seasonal product".into());
    let predecessor = owner.get_product(tenant_id, product_id).await?.revision;
    let updated = owner
        .update_product(
            tenant_id,
            actor_id,
            product_id,
            UpdateProductInput {
                translations: Some(owner_update),
                expected_revision: Some(predecessor),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(updated.revision, predecessor + 1);
    let after_owner_update = provider
        .read_resource(
            read_context(tenant_id, "after-owner-update"),
            read_request.clone(),
        )
        .await?;
    assert_eq!(
        field(&after_owner_update, "title").source_value,
        "Autumn Product Revised"
    );
    assert_ne!(
        before_noop.summary.resource_revision,
        after_owner_update.summary.resource_revision
    );
    let owner_update_revision = after_owner_update.summary.resource_revision.clone();

    let late_receipt = provider
        .apply_patch(
            apply_context(tenant_id, "late-apply", "product-late-apply"),
            patch(
                &after_owner_update,
                "Produit final",
                "produit-final",
                "Description finale",
                "Meta finale",
                "Meta description finale",
                "late",
            ),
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
        winner.resource_revision
    );
    let frozen_terminal = frozen_second.next_cursor.expect("frozen terminal cursor");

    let next_window = provider
        .read_changes(
            read_context(tenant_id, "next-window"),
            TranslationTargetChangesRequest {
                after: Some(frozen_terminal),
                limit: 10,
            },
        )
        .await?;
    assert_eq!(next_window.changes.len(), 2);
    assert_eq!(
        next_window.changes[0].resource_revision,
        owner_update_revision
    );
    assert_eq!(
        next_window.changes[1].resource_revision,
        late_receipt.resource_revision
    );
    assert!(
        next_window
            .changes
            .iter()
            .all(|change| change.lifecycle == TranslationResourceLifecycle::Active)
    );
    let pre_delete_cursor = next_window.next_cursor.expect("pre-delete cursor");

    let revision_before_delete = provider
        .read_resource(read_context(tenant_id, "pre-delete"), read_request.clone())
        .await?
        .summary
        .resource_revision;
    assert_eq!(revision_before_delete, late_receipt.resource_revision);

    owner
        .delete_product(tenant_id, actor_id, product_id)
        .await?;
    let deleted = provider
        .read_changes(
            read_context(tenant_id, "deleted-change"),
            TranslationTargetChangesRequest {
                after: Some(pre_delete_cursor),
                limit: 10,
            },
        )
        .await?;
    assert_eq!(deleted.changes.len(), 1);
    assert_eq!(
        deleted.changes[0].lifecycle,
        TranslationResourceLifecycle::Deleted
    );
    assert!(
        deleted.changes[0]
            .resource_revision
            .as_str()
            .starts_with("product-deleted-v1:")
    );
    assert_ne!(deleted.changes[0].resource_revision, revision_before_delete);
    let deleted_cursor = deleted.next_cursor.expect("deleted cursor");

    let read_error = provider
        .read_resource(read_context(tenant_id, "deleted-read"), read_request)
        .await
        .expect_err("deleted Product must not remain readable");
    assert_eq!(read_error.kind, PortErrorKind::NotFound);
    let deleted_progress = provider
        .read_progress(
            read_context(tenant_id, "deleted-progress"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    assert_eq!(deleted_progress.resources, 0);
    assert_eq!(deleted_progress.complete_resources, 0);
    assert_eq!(
        deleted_progress.owner_change_cursor.as_ref(),
        Some(&deleted_cursor)
    );

    let replay_context = read_context(tenant_id, "cursor-replay");
    assert_change_cursor_replay(provider.as_ref(), replay_context).await?;

    assert_handle_preflight(
        &owner,
        provider.as_ref(),
        other_tenant_id,
        tenant_id,
        actor_id,
    )
    .await?;

    drop(provider);
    drop(first_provider);
    drop(second_provider);
    first_connection.close().await?;
    second_connection.close().await?;
    seed_connection.close().await?;
    Ok(())
}

async fn assert_handle_preflight(
    owner: &CatalogService,
    provider: &dyn TranslationTargetProvider,
    tenant_id: Uuid,
    unrelated_tenant_id: Uuid,
    actor_id: Uuid,
) -> TestResult<()> {
    let mut source = initial_product();
    source.translations[0].handle = Some("déjà-pris".into());
    source.variants[0].sku = Some("PRODUCT-HANDLE-SOURCE".into());
    let product = owner.create_product(tenant_id, actor_id, source).await?;
    let request = ReadTranslationResourceRequest {
        identity: rustok_translation_targets::TranslationResourceIdentity {
            owner_slug: OwnerSlug::new(OWNER_SLUG)?,
            resource_kind: ResourceKind::new(RESOURCE_KIND)?,
            resource_id: rustok_translation_targets::ResourceId::new(product.id.to_string())?,
            subresource_id: None,
        },
        source_locale: TenantLocale::new("en")?,
        target_locale: TenantLocale::new("fr")?,
    };
    let initial = provider
        .read_resource(read_context(tenant_id, "handle-source"), request.clone())
        .await?;
    let patch = patch(
        &initial,
        "Produit",
        "  déjà-pris  ",
        "Description",
        "Titre méta",
        "Description méta",
        "handle-conflict",
    );
    let mut blocker = initial_product();
    blocker.translations[0].locale = "fr".into();
    blocker.translations[0].handle = Some("déjà-pris".into());
    blocker.variants[0].sku = Some("PRODUCT-HANDLE-BLOCKER".into());
    owner
        .create_product(unrelated_tenant_id, actor_id, blocker.clone())
        .await?;
    let free = provider
        .validate_patch(read_context(tenant_id, "handle-other-scope"), patch.clone())
        .await?;
    assert!(
        free.accepted,
        "a handle in another locale or tenant must not collide"
    );

    owner.create_product(tenant_id, actor_id, blocker).await?;

    let taken = provider
        .validate_patch(read_context(tenant_id, "handle-taken"), patch.clone())
        .await?;
    assert!(!taken.accepted);
    assert!(taken.issues.iter().any(|issue| {
        issue.code == "target_handle_conflict"
            && issue
                .field
                .as_ref()
                .is_some_and(|key| key.as_str() == "handle")
    }));

    let conflict = provider
        .apply_patch(
            apply_context(tenant_id, "handle-taken-apply", "product-handle-taken"),
            patch,
        )
        .await
        .expect_err("the database must reject a duplicate normalized handle");
    assert_eq!(conflict.kind, PortErrorKind::Conflict);
    let unchanged = provider
        .read_resource(read_context(tenant_id, "handle-unchanged"), request)
        .await?;
    assert!(unchanged.target_revision.is_none());
    Ok(())
}

fn owner_service(db: DatabaseConnection) -> CatalogService {
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    CatalogService::new(db, event_bus)
}

fn registered_provider(
    db: DatabaseConnection,
    auth_config: AuthConfig,
) -> Arc<dyn TranslationTargetProvider> {
    let registry = ModuleRegistry::new().register(ProductModule);
    let settings = RustokSettings::default();
    let runtime = support::outbox_test_context(db, settings.clone());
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
        .expect("product/product provider")
}

fn initial_product() -> CreateProductInput {
    CreateProductInput {
        attribute_values: Default::default(),
        translations: vec![ProductTranslationInput {
            locale: "en".into(),
            title: "Autumn Product".into(),
            handle: Some("autumn-product".into()),
            description: Some("Seasonal product".into()),
            meta_title: Some("Autumn Product Meta".into()),
            meta_description: Some("Seasonal product meta description".into()),
        }],
        variant_axes: Vec::new(),
        variants: vec![CreateVariantInput {
            sku: Some("PRODUCT-EVIDENCE-SKU".into()),
            barcode: None,
            shipping_profile_slug: None,
            axis_values: Vec::new(),
            attribute_values: Vec::new(),
            prices: Vec::new(),
            inventory_quantity: 0,
            inventory_policy: "deny".into(),
            weight: None,
            weight_unit: None,
        }],
        seller_id: None,
        vendor: Some("Evidence Vendor".into()),
        product_type: Some("evidence".into()),
        shipping_profile_slug: None,
        primary_category_id: None,
        tags: Vec::new(),
        brands: Vec::new(),
        metadata: json!({"evidence": "product-translation"}),
        publish: false,
    }
}

fn patch(
    snapshot: &TranslationResourceSnapshot,
    title: &str,
    handle: &str,
    description: &str,
    meta_title: &str,
    meta_description: &str,
    suffix: &str,
) -> TranslationPatchRequest {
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
                    "title" => title.into(),
                    "handle" => handle.into(),
                    "description" => description.into(),
                    "meta_title" => meta_title.into(),
                    "meta_description" => meta_description.into(),
                    other => panic!("unexpected Product field: {other}"),
                },
                expected_source_hash: field.source_hash.clone(),
            })
            .collect(),
        proposal_id: format!("product-proposal-{suffix}"),
        approval_receipt_id: format!("product-approval-{suffix}"),
    }
}

fn owner_translations(snapshot: &TranslationResourceSnapshot) -> Vec<ProductTranslationInput> {
    vec![
        ProductTranslationInput {
            locale: snapshot.source_locale.as_str().into(),
            title: field(snapshot, "title").source_value.clone(),
            handle: Some(field(snapshot, "handle").source_value.clone()),
            description: optional_source(snapshot, "description"),
            meta_title: optional_source(snapshot, "meta_title"),
            meta_description: optional_source(snapshot, "meta_description"),
        },
        ProductTranslationInput {
            locale: snapshot.target_locale.as_str().into(),
            title: exact_target(snapshot, "title"),
            handle: Some(exact_target(snapshot, "handle")),
            description: optional_target(snapshot, "description"),
            meta_title: optional_target(snapshot, "meta_title"),
            meta_description: optional_target(snapshot, "meta_description"),
        },
    ]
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

fn exact_target(snapshot: &TranslationResourceSnapshot, key: &str) -> String {
    field(snapshot, key)
        .exact_target_value
        .clone()
        .unwrap_or_else(|| panic!("target {key}"))
}

fn optional_source(snapshot: &TranslationResourceSnapshot, key: &str) -> Option<String> {
    let value = field(snapshot, key).source_value.clone();
    (!value.is_empty()).then_some(value)
}

fn optional_target(snapshot: &TranslationResourceSnapshot, key: &str) -> Option<String> {
    field(snapshot, key)
        .exact_target_value
        .clone()
        .filter(|value| !value.is_empty())
}

fn read_context(tenant_id: Uuid, suffix: &str) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::system(),
        "en",
        format!("product-postgres-{suffix}"),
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
                "Product translation evidence".into(),
                format!("{slug_prefix}-{}", tenant_id.simple()).into(),
            ],
        ))
        .await?;
    Ok(())
}
