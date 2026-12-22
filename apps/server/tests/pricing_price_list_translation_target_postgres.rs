#![cfg(feature = "mod-pricing")]

mod support;
use support::test_auth_config;

use std::{error::Error, sync::Arc, time::Duration};

use rustok_api::{PortActor, PortContext, PortErrorKind, TenantLocale};
use rustok_core::ModuleRegistry;
use rustok_migrations::Migrator;
use rustok_pricing::{
    CreatePriceListOwnerInput, PriceListOwnerService, PriceListOwnerTranslationInput,
    PricingModule, UpdatePriceListOwnerInput,
};
use rustok_server::{
    auth::AuthConfig,
    common::settings::RustokSettings,
    services::{
        module_event_dispatcher::build_shared_runtime_extensions_with_host_providers,
        server_runtime_context::ServerRuntimeContext,
    },
};
use rustok_test_utils::translation::{
    assert_change_cursor_replay, assert_trimmed_patch_text_bounds,
};
use rustok_test_utils::{
    assert_postgres_url, connect_postgres, create_postgres_database,
    drop_postgres_database_if_exists, postgres_database_url, unique_postgres_database_name,
};
use rustok_translation_targets::{
    ListTranslationResourcesRequest, OpaqueCursor, OwnerSlug, ReadTranslationResourceRequest,
    ResourceKind, TranslationFieldPatch, TranslationPatchRequest, TranslationResourceLifecycle,
    TranslationResourceSnapshot, TranslationTargetChangesRequest, TranslationTargetProgressRequest,
    TranslationTargetProvider, translation_target_registry,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use sea_orm_migration::MigratorTrait;
use uuid::Uuid;

const ADMIN_URL_ENV: &str = "RUSTOK_MIGRATION_SMOKE_ADMIN_URL";
const OWNER_SLUG: &str = "pricing";
const RESOURCE_KIND: &str = "price_list_copy";

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires PostgreSQL admin access"]
async fn pricing_price_list_registered_translation_provider_multi_replica_evidence_postgres()
-> TestResult<()> {
    let admin_url = std::env::var(ADMIN_URL_ENV)
        .unwrap_or_else(|_| "postgres://postgres:postgres@localhost:5432/postgres".to_string());
    assert_postgres_url(&admin_url);
    let database_name = unique_postgres_database_name("rustok_price_list_translation_evidence");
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
    seed_tenant(&seed_connection, tenant_id, "pricing-main").await?;
    seed_tenant(&seed_connection, other_tenant_id, "pricing-isolated").await?;

    let owner = PriceListOwnerService::new(seed_connection.clone()).with_channel_runtime(Some(
        rustok_pricing::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(seed_connection.clone()),
        ),
    ));
    let price_list = owner
        .create_price_list(
            tenant_id,
            CreatePriceListOwnerInput {
                translations: vec![PriceListOwnerTranslationInput {
                    locale: "en".into(),
                    name: "Autumn Sale".into(),
                    description: Some("Seasonal pricing".into()),
                }],
                list_type: "sale".into(),
                status: "active".into(),
                channel_id: None,
                channel_slug: None,
                starts_at: None,
                ends_at: None,
            },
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
    let price_list_id = price_list.id.to_string();
    assert_eq!(identity.owner_slug.as_str(), OWNER_SLUG);
    assert_eq!(identity.resource_kind.as_str(), RESOURCE_KIND);
    assert_eq!(identity.resource_id.as_str(), price_list_id.as_str());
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
    assert_eq!(field(&initial, "name").source_value, "Autumn Sale");
    assert!(field(&initial, "name").exact_target_value.is_none());

    let first_connection = connect_postgres(database_url).await?;
    let second_connection = connect_postgres(database_url).await?;
    let first_provider = registered_provider(first_connection.clone(), auth_config.clone());
    let second_provider = registered_provider(second_connection.clone(), auth_config.clone());

    let first_patch = patch(
        &initial,
        "Vente d'automne",
        "Tarification saisonnière",
        "first",
    );
    assert_trimmed_patch_text_bounds(
        first_provider.as_ref(),
        apply_context(tenant_id, "name-bounds", "name-bounds"),
        first_patch.clone(),
        "name",
        100,
        true,
    )
    .await?;
    assert_trimmed_patch_text_bounds(
        first_provider.as_ref(),
        apply_context(tenant_id, "description-bounds", "description-bounds"),
        first_patch.clone(),
        "description",
        10_000,
        false,
    )
    .await?;

    let mut description_only = first_patch.clone();
    description_only
        .fields
        .retain(|field| field.key.as_str() == "description");
    let missing_name = first_provider
        .validate_patch(
            read_context(tenant_id, "missing-target-name"),
            description_only,
        )
        .await?;
    assert!(!missing_name.accepted);
    assert!(missing_name.issues.iter().any(|issue| {
        issue.code == "required_target_value_missing"
            && issue
                .field
                .as_ref()
                .is_some_and(|key| key.as_str() == "name")
    }));

    let first_receipt = first_provider
        .apply_patch(
            apply_context(tenant_id, "first-apply", "pricing-first-apply"),
            first_patch.clone(),
        )
        .await?;
    let replay = second_provider
        .apply_patch(
            apply_context(tenant_id, "first-replay", "pricing-first-apply"),
            first_patch,
        )
        .await?;
    assert_eq!(
        replay.provider_receipt_id,
        first_receipt.provider_receipt_id
    );
    assert_eq!(replay.resource_revision, first_receipt.resource_revision);
    assert_eq!(replay.target_revision, first_receipt.target_revision);

    let first_snapshot = first_provider
        .read_resource(read_context(tenant_id, "replica-one"), read_request.clone())
        .await?;
    let second_snapshot = second_provider
        .read_resource(read_context(tenant_id, "replica-two"), read_request.clone())
        .await?;
    assert_eq!(
        first_snapshot.summary.resource_revision,
        second_snapshot.summary.resource_revision
    );
    let first_apply = first_provider.apply_patch(
        apply_context(tenant_id, "race-one", "pricing-race-one"),
        patch(&first_snapshot, "Vente A", "Description A", "race-one"),
    );
    let second_apply = second_provider.apply_patch(
        apply_context(tenant_id, "race-two", "pricing-race-two"),
        patch(&second_snapshot, "Vente B", "Description B", "race-two"),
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
    let frozen_cursor = frozen_first.next_cursor.expect("frozen cursor");

    let before_operational = provider
        .read_resource(
            read_context(tenant_id, "before-operational"),
            read_request.clone(),
        )
        .await?;
    owner
        .update_price_list(
            tenant_id,
            price_list.id,
            UpdatePriceListOwnerInput {
                list_type: Some("promotion".into()),
                status: Some("draft".into()),
                ..Default::default()
            },
        )
        .await?;
    let after_operational = provider
        .read_resource(
            read_context(tenant_id, "after-operational"),
            read_request.clone(),
        )
        .await?;
    assert_eq!(
        before_operational.summary.resource_revision,
        after_operational.summary.resource_revision
    );
    let progress_after_operational = provider
        .read_progress(
            read_context(tenant_id, "progress-operational"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    assert_eq!(
        progress.owner_change_cursor,
        progress_after_operational.owner_change_cursor
    );

    owner
        .update_price_list(
            tenant_id,
            price_list.id,
            UpdatePriceListOwnerInput {
                translations: Some(owner_translations(&after_operational)),
                ..Default::default()
            },
        )
        .await?;
    let progress_after_noop = provider
        .read_progress(
            read_context(tenant_id, "progress-noop"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    assert_eq!(
        progress.owner_change_cursor,
        progress_after_noop.owner_change_cursor
    );

    let late_snapshot = provider
        .read_resource(read_context(tenant_id, "late-read"), read_request.clone())
        .await?;
    let late_receipt = provider
        .apply_patch(
            apply_context(tenant_id, "late-apply", "pricing-late-apply"),
            patch(&late_snapshot, "Vente finale", "Description finale", "late"),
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
    assert_eq!(next_window.changes.len(), 1);
    assert_eq!(
        next_window.changes[0].resource_revision,
        late_receipt.resource_revision
    );
    let pre_delete_cursor = next_window.next_cursor.expect("pre-delete cursor");
    let revision_before_delete = provider
        .read_resource(read_context(tenant_id, "pre-delete"), read_request.clone())
        .await?
        .summary
        .resource_revision;
    assert_eq!(revision_before_delete, late_receipt.resource_revision);

    owner.delete_price_list(tenant_id, price_list.id).await?;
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
    assert_eq!(deleted.changes[0].resource_revision, revision_before_delete);
    let deleted_cursor = deleted.next_cursor.expect("deleted cursor");

    let read_error = provider
        .read_resource(read_context(tenant_id, "deleted-read"), read_request)
        .await
        .expect_err("deleted Price List must not remain readable");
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

    // Allocate the lower row identity first, but commit it after the other writer.
    let insert = |revision: &str| {
        Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO price_list_translation_change_journal
             (operation_id, tenant_id, price_list_id, resource_revision, lifecycle)
             VALUES ($1, $2, $3, $4, 'active')",
            [
                Uuid::new_v4().into(),
                tenant_id.into(),
                Uuid::new_v4().into(),
                revision.to_string().into(),
            ],
        )
    };
    let slow = first_connection.begin().await?;
    slow.execute_raw(insert("late-commit")).await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        let fast = second_connection.begin().await?;
        fast.execute_raw(insert("early-commit")).await?;
        fast.commit().await
    })
    .await??;

    let first = provider
        .read_changes(
            read_context(tenant_id, "commit-order-first"),
            TranslationTargetChangesRequest {
                after: Some(deleted_cursor),
                limit: 1,
            },
        )
        .await?;
    assert_eq!(first.changes.len(), 1);
    assert_eq!(first.changes[0].resource_revision.as_str(), "early-commit");
    assert!(first.next_cursor.is_some());

    slow.commit().await?;
    let second = provider
        .read_changes(
            read_context(tenant_id, "commit-order-second"),
            TranslationTargetChangesRequest {
                after: first.next_cursor,
                limit: 1,
            },
        )
        .await?;
    assert_eq!(second.changes.len(), 1);
    assert_eq!(second.changes[0].resource_revision.as_str(), "late-commit");
    assert!(second.next_cursor.is_some());

    let legacy = provider
        .read_changes(
            read_context(tenant_id, "commit-order-legacy-replay"),
            TranslationTargetChangesRequest {
                after: Some(OpaqueCursor::new("v1:999:999")?),
                limit: 100,
            },
        )
        .await?;
    assert!(
        legacy
            .changes
            .iter()
            .any(|change| change.resource_revision.as_str() == "late-commit")
    );
    assert_eq!(legacy.next_cursor, second.next_cursor);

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

fn registered_provider(
    db: DatabaseConnection,
    auth_config: AuthConfig,
) -> Arc<dyn TranslationTargetProvider> {
    let registry = ModuleRegistry::new().register(PricingModule);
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
        .expect("pricing/price_list_copy provider")
}

fn patch(
    snapshot: &TranslationResourceSnapshot,
    name: &str,
    description: &str,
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
                    "name" => name.into(),
                    "description" => description.into(),
                    other => panic!("unexpected Pricing field: {other}"),
                },
                expected_source_hash: field.source_hash.clone(),
            })
            .collect(),
        proposal_id: format!("pricing-proposal-{suffix}"),
        approval_receipt_id: format!("pricing-approval-{suffix}"),
    }
}

fn owner_translations(
    snapshot: &TranslationResourceSnapshot,
) -> Vec<PriceListOwnerTranslationInput> {
    let source_description = field(snapshot, "description").source_value.clone();
    let target_description = field(snapshot, "description")
        .exact_target_value
        .clone()
        .filter(|value| !value.is_empty());
    vec![
        PriceListOwnerTranslationInput {
            locale: snapshot.source_locale.as_str().into(),
            name: field(snapshot, "name").source_value.clone(),
            description: (!source_description.is_empty()).then_some(source_description),
        },
        PriceListOwnerTranslationInput {
            locale: snapshot.target_locale.as_str().into(),
            name: field(snapshot, "name")
                .exact_target_value
                .clone()
                .expect("target name"),
            description: target_description,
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

fn read_context(tenant_id: Uuid, suffix: &str) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::system(),
        "en",
        format!("pricing-postgres-{suffix}"),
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
                "Pricing translation evidence".into(),
                format!("{slug_prefix}-{}", tenant_id.simple()).into(),
            ],
        ))
        .await?;
    Ok(())
}
