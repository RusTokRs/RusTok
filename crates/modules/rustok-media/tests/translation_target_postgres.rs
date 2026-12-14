use std::{collections::BTreeMap, error::Error, io, sync::Arc, time::Duration};

use bytes::Bytes;
use rustok_api::{PortActor, PortContext, PortErrorKind, TenantLocale};
use rustok_media::{
    MediaService, MediaTranslationTargetProvider, UploadInput, UpsertTranslationInput, migrations,
};
use rustok_outbox_storage::migration::prepare_owner_operation_receipt_schema;
use rustok_storage::{LocalStorageConfig, StorageRuntime};
use rustok_test_utils::translation::assert_change_cursor_replay;
use rustok_translation_targets::{
    OpaqueCursor, ReadTranslationResourceRequest, TranslationFieldPatch, TranslationPatchRequest,
    TranslationTargetChangesRequest, TranslationTargetProgressRequest, TranslationTargetProvider,
};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseBackend, DatabaseConnection, Statement,
    TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

const POSTGRES_URL_ENV: &str = "RUSTOK_MEDIA_TEST_POSTGRES_URL";
type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

struct TestDatabase {
    control: DatabaseConnection,
    database_url: String,
    schema_name: String,
}

impl TestDatabase {
    async fn setup() -> TestResult<Self> {
        let database_url = std::env::var(POSTGRES_URL_ENV)
            .map_err(|_| test_error(format!("{POSTGRES_URL_ENV} must be configured")))?;
        let control = connect(&database_url).await?;
        let schema_name = format!("media_translation_{}", Uuid::new_v4().simple());
        control
            .execute_unprepared(&format!(r#"CREATE SCHEMA "{schema_name}""#))
            .await?;

        let migration = scoped_connection(&database_url, &schema_name).await?;
        migration
            .execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY NOT NULL)")
            .await?;
        migration
            .execute_unprepared("CREATE TABLE users (id UUID PRIMARY KEY NOT NULL)")
            .await?;
        let manager = SchemaManager::new(&migration);
        prepare_owner_operation_receipt_schema(&manager).await?;
        assert!(!manager.has_table("sys_events").await?);
        for step in migrations::migrations() {
            step.up(&manager).await?;
        }
        migration.close().await?;

        Ok(Self {
            control,
            database_url,
            schema_name,
        })
    }

    async fn connection(&self) -> TestResult<DatabaseConnection> {
        scoped_connection(&self.database_url, &self.schema_name).await
    }

    async fn cleanup(self) -> TestResult<()> {
        self.control
            .execute_unprepared(&format!(
                r#"DROP SCHEMA IF EXISTS "{}" CASCADE"#,
                self.schema_name
            ))
            .await?;
        self.control.close().await?;
        Ok(())
    }
}

#[tokio::test]
#[ignore = "requires RUSTOK_MEDIA_TEST_POSTGRES_URL"]
async fn media_translation_target_multi_replica_apply_and_cursor_recovery_postgres()
-> TestResult<()> {
    let database = TestDatabase::setup().await?;
    let result = run_contract(&database).await;
    let cleanup = database.cleanup().await;
    result?;
    cleanup
}

#[tokio::test]
#[ignore = "requires RUSTOK_MEDIA_TEST_POSTGRES_URL"]
async fn media_change_cursor_follows_commit_order_not_uuid_order() -> TestResult<()> {
    let database = TestDatabase::setup().await?;
    let result = run_commit_order_contract(&database).await;
    let cleanup = database.cleanup().await;
    result?;
    cleanup
}

#[tokio::test]
#[ignore = "requires RUSTOK_MEDIA_TEST_POSTGRES_URL"]
async fn concurrent_media_translation_upserts_advance_distinct_revisions() -> TestResult<()> {
    let database = TestDatabase::setup().await?;
    let result = run_concurrent_upserts(&database).await;
    let cleanup = database.cleanup().await;
    result?;
    cleanup
}

#[tokio::test]
#[ignore = "requires RUSTOK_MEDIA_TEST_POSTGRES_URL"]
async fn media_usage_decodes_bigint_sum_and_isolates_tenants_postgres() -> TestResult<()> {
    let database = TestDatabase::setup().await?;
    let result = run_usage_contract(&database).await;
    let cleanup = database.cleanup().await;
    result?;
    cleanup
}

async fn run_usage_contract(database: &TestDatabase) -> TestResult<()> {
    let directory = tempfile::tempdir()?;
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.path().display().to_string(),
        base_url: "/media".to_string(),
        fsync: false,
    })?;
    let tenant_id = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    let connection = database.connection().await?;
    for id in [tenant_id, other_tenant] {
        connection
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "INSERT INTO tenants (id) VALUES ($1)",
                [id.into()],
            ))
            .await?;
    }
    let service = MediaService::new(connection, storage);

    let empty = service.usage_snapshot(tenant_id).await?;
    assert_eq!((empty.file_count, empty.total_bytes), (0, 0));

    let first = service.upload(png_upload(tenant_id)).await?;
    let second = service.upload(png_upload(tenant_id)).await?;
    let foreign = service.upload(png_upload(other_tenant)).await?;
    let usage = service.usage_snapshot(tenant_id).await?;
    assert_eq!(usage.tenant_id, tenant_id);
    assert_eq!(
        (usage.file_count, usage.total_bytes),
        (2, first.size + second.size)
    );
    let foreign_usage = service.usage_snapshot(other_tenant).await?;
    assert_eq!(
        (foreign_usage.file_count, foreign_usage.total_bytes),
        (1, foreign.size)
    );

    service.delete(tenant_id, first.id).await?;
    let remaining = service.usage_snapshot(tenant_id).await?;
    assert_eq!(
        (remaining.file_count, remaining.total_bytes),
        (1, second.size)
    );
    service.delete(tenant_id, second.id).await?;
    let empty = service.usage_snapshot(tenant_id).await?;
    assert_eq!((empty.file_count, empty.total_bytes), (0, 0));
    let foreign_usage = service.usage_snapshot(other_tenant).await?;
    assert_eq!(
        (foreign_usage.file_count, foreign_usage.total_bytes),
        (1, foreign.size)
    );
    Ok(())
}

async fn run_concurrent_upserts(database: &TestDatabase) -> TestResult<()> {
    let directory = tempfile::tempdir()?;
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.path().display().to_string(),
        base_url: "/media".to_string(),
        fsync: false,
    })?;
    let tenant_id = Uuid::new_v4();
    let observer = database.connection().await?;
    observer
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO tenants (id) VALUES ($1)",
            [tenant_id.into()],
        ))
        .await?;
    let left = MediaService::new(database.connection().await?, storage.clone());
    let right = MediaService::new(database.connection().await?, storage);
    let media = left.upload(png_upload(tenant_id)).await?;
    let input = |title: &str| UpsertTranslationInput {
        locale: "en".to_string(),
        title: Some(title.to_string()),
        alt_text: None,
        caption: None,
    };
    let initial = left
        .upsert_translation(tenant_id, media.id, input("initial"))
        .await?;
    assert_eq!(initial.revision, 1);

    // Both ordinary writers must use the same asset fence as exact apply.
    let lock = observer.begin().await?;
    lock.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE media_assets SET updated_at = updated_at WHERE id = $1 AND tenant_id = $2",
        [media.id.into(), tenant_id.into()],
    ))
    .await?;
    let writes = async {
        tokio::join!(
            left.upsert_translation(tenant_id, media.id, input("left")),
            right.upsert_translation(tenant_id, media.id, input("right")),
        )
    };
    tokio::pin!(writes);
    assert!(
        tokio::time::timeout(Duration::from_millis(250), &mut writes)
            .await
            .is_err(),
        "ordinary writes must wait for the asset fence"
    );
    lock.commit().await?;
    let (left_result, right_result) =
        tokio::time::timeout(Duration::from_secs(5), &mut writes).await?;
    let mut revisions = [left_result?.revision, right_result?.revision];
    revisions.sort_unstable();
    assert_eq!(revisions, [2, 3]);
    let translations = left.get_translations(tenant_id, media.id).await?;
    assert_eq!(translations.len(), 1);
    assert_eq!(translations[0].revision, 3);
    Ok(())
}

async fn run_commit_order_contract(database: &TestDatabase) -> TestResult<()> {
    let directory = tempfile::tempdir()?;
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.path().display().to_string(),
        base_url: "/media".to_string(),
        fsync: false,
    })?;
    let tenant_id = Uuid::new_v4();
    let observer = database.connection().await?;
    observer
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO tenants (id) VALUES ($1)",
            [tenant_id.into()],
        ))
        .await?;
    let service = Arc::new(MediaService::new(observer.clone(), storage));
    let late_asset = service.upload(png_upload(tenant_id)).await?;
    let early_asset = service.upload(png_upload(tenant_id)).await?;
    let provider = MediaTranslationTargetProvider::new(service);
    let baseline = provider
        .read_changes(
            read_context(tenant_id, "commit-order-baseline"),
            TranslationTargetChangesRequest {
                after: None,
                limit: 10,
            },
        )
        .await?
        .next_cursor;

    let delayed_writer = database.connection().await?;
    let fast_writer = database.connection().await?;
    let delayed = delayed_writer.begin().await?;
    let old_uuid = Uuid::from_u128(1);
    let new_uuid = Uuid::from_u128(u128::MAX - 1);
    let journal_insert = |id: Uuid, asset_id: Uuid, revision: &str| {
        Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO media_translation_changes
             (id, tenant_id, asset_id, locale, resource_revision, target_revision, operation, lifecycle)
             VALUES ($1, $2, $3, 'en', $4, 1, 'upsert', 'active')",
            [
                id.into(),
                tenant_id.into(),
                asset_id.into(),
                revision.to_string().into(),
            ],
        )
    };
    delayed
        .execute_raw(journal_insert(old_uuid, late_asset.id, "late-commit"))
        .await?;
    let fast = fast_writer.begin().await?;
    fast.execute_raw(journal_insert(new_uuid, early_asset.id, "early-commit"))
        .await?;
    tokio::time::timeout(Duration::from_secs(5), fast.commit()).await??;

    let first = provider
        .read_changes(
            read_context(tenant_id, "commit-order-first"),
            TranslationTargetChangesRequest {
                after: baseline,
                limit: 10,
            },
        )
        .await?;
    assert_eq!(first.changes.len(), 1);
    assert_eq!(first.changes[0].resource_revision.as_str(), "early-commit");
    assert!(first.next_cursor.is_some());
    delayed.commit().await?;
    let second = provider
        .read_changes(
            read_context(tenant_id, "commit-order-second"),
            TranslationTargetChangesRequest {
                after: first.next_cursor,
                limit: 10,
            },
        )
        .await?;
    assert_eq!(second.changes.len(), 1);
    assert_eq!(second.changes[0].resource_revision.as_str(), "late-commit");
    let progress = provider
        .read_progress(
            read_context(tenant_id, "commit-order-progress"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    assert_eq!(progress.owner_change_cursor, second.next_cursor);
    let legacy = provider
        .read_changes(
            read_context(tenant_id, "commit-order-legacy-replay"),
            TranslationTargetChangesRequest {
                after: Some(OpaqueCursor::new(new_uuid.to_string())?),
                limit: 10,
            },
        )
        .await?;
    assert!(
        legacy
            .changes
            .iter()
            .any(|change| change.resource_revision.as_str() == "late-commit")
    );
    assert_change_cursor_replay(&provider, read_context(tenant_id, "cursor-replay")).await?;
    observer.close().await?;
    delayed_writer.close().await?;
    fast_writer.close().await?;
    Ok(())
}

async fn run_contract(database: &TestDatabase) -> TestResult<()> {
    let directory = tempfile::tempdir()?;
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.path().display().to_string(),
        base_url: "/media".to_string(),
        fsync: false,
    })?;
    let tenant_id = Uuid::new_v4();

    let seed_connection = database.connection().await?;
    seed_connection
        .execute_unprepared(&format!("INSERT INTO tenants (id) VALUES ('{tenant_id}')"))
        .await?;
    let seed_service = Arc::new(MediaService::new(seed_connection.clone(), storage.clone()));
    let media = seed_service.upload(png_upload(tenant_id)).await?;
    seed_service
        .upsert_translation(
            tenant_id,
            media.id,
            UpsertTranslationInput {
                locale: "en".to_string(),
                title: Some("Launch image".to_string()),
                alt_text: Some("Product launch hero".to_string()),
                caption: Some("Launch campaign".to_string()),
            },
        )
        .await?;
    let seed_provider = MediaTranslationTargetProvider::new(seed_service);
    let source_changes = seed_provider
        .read_changes(
            read_context(tenant_id, "source-cursor"),
            TranslationTargetChangesRequest {
                after: None,
                limit: 10,
            },
        )
        .await?;
    assert!(!source_changes.changes.is_empty());
    let source_cursor = source_changes
        .next_cursor
        .ok_or_else(|| test_error("source Media change cursor is missing"))?;
    seed_connection.close().await?;

    // Media change IDs are time ordered. Separate the source checkpoint from
    // the concurrent target writes so cursor recovery proves a durable DB
    // boundary instead of relying on same-tick identifier ordering.
    tokio::time::sleep(Duration::from_millis(2)).await;

    let first_connection = database.connection().await?;
    let second_connection = database.connection().await?;
    let first_provider = MediaTranslationTargetProvider::new(Arc::new(MediaService::new(
        first_connection.clone(),
        storage.clone(),
    )));
    let second_provider = MediaTranslationTargetProvider::new(Arc::new(MediaService::new(
        second_connection.clone(),
        storage.clone(),
    )));
    let request = ReadTranslationResourceRequest {
        identity: rustok_translation_targets::TranslationResourceIdentity {
            owner_slug: rustok_translation_targets::OwnerSlug::new("media")?,
            resource_kind: rustok_translation_targets::ResourceKind::new("asset")?,
            resource_id: rustok_translation_targets::ResourceId::new(media.id.to_string())?,
            subresource_id: None,
        },
        source_locale: TenantLocale::new("en")?,
        target_locale: TenantLocale::new("fr")?,
    };
    let first_snapshot = first_provider
        .read_resource(read_context(tenant_id, "replica-one-read"), request.clone())
        .await?;
    let second_snapshot = second_provider
        .read_resource(read_context(tenant_id, "replica-two-read"), request.clone())
        .await?;
    assert_eq!(
        first_snapshot.summary.resource_revision,
        second_snapshot.summary.resource_revision
    );
    assert_eq!(
        first_snapshot.source_revision,
        second_snapshot.source_revision
    );
    assert!(first_snapshot.target_revision.is_none());
    assert!(second_snapshot.target_revision.is_none());

    let left_patch = patch_from_snapshot(&first_snapshot, "FR-A", "proposal-a", "approval-a");
    let right_patch = patch_from_snapshot(&second_snapshot, "FR-B", "proposal-b", "approval-b");
    let left_key = "media-postgres-apply-a";
    let right_key = "media-postgres-apply-b";
    let left = first_provider.apply_patch(
        apply_context(tenant_id, "replica-one-apply", left_key),
        left_patch.clone(),
    );
    let right = second_provider.apply_patch(
        apply_context(tenant_id, "replica-two-apply", right_key),
        right_patch.clone(),
    );
    let (left, right) = tokio::join!(left, right);

    let (winner_patch, winner_key, receipt, loser) = match (left, right) {
        (Ok(receipt), Err(loser)) => (left_patch, left_key, receipt, loser),
        (Err(loser), Ok(receipt)) => (right_patch, right_key, receipt, loser),
        other => panic!("exactly one concurrent Media translation apply must win: {other:?}"),
    };
    assert_eq!(loser.kind, PortErrorKind::Conflict);
    assert_eq!(
        receipt.resource_revision,
        first_snapshot.summary.resource_revision
    );
    assert_eq!(receipt.target_revision.as_str(), "1");

    first_connection.close().await?;
    second_connection.close().await?;

    let observer_connection = database.connection().await?;
    let observer_provider = MediaTranslationTargetProvider::new(Arc::new(MediaService::new(
        observer_connection.clone(),
        storage.clone(),
    )));
    let applied = observer_provider
        .read_resource(read_context(tenant_id, "observer-read"), request.clone())
        .await?;
    let expected_values = winner_patch
        .fields
        .iter()
        .map(|field| (field.key.as_str().to_string(), field.value.clone()))
        .collect::<BTreeMap<_, _>>();
    for field in &applied.fields {
        assert_eq!(
            field.exact_target_value.as_deref(),
            expected_values
                .get(field.descriptor.key.as_str())
                .map(String::as_str)
        );
    }

    let target_changes = observer_provider
        .read_changes(
            read_context(tenant_id, "observer-cursor"),
            TranslationTargetChangesRequest {
                after: Some(source_cursor),
                limit: 10,
            },
        )
        .await?;
    assert_eq!(target_changes.changes.len(), 1);
    assert_eq!(
        target_changes.changes[0].resource_revision,
        receipt.resource_revision
    );
    let target_cursor = target_changes
        .next_cursor
        .ok_or_else(|| test_error("target Media change cursor is missing"))?;
    observer_connection.close().await?;

    let recovery_connection = database.connection().await?;
    let recovery_provider = MediaTranslationTargetProvider::new(Arc::new(MediaService::new(
        recovery_connection.clone(),
        storage,
    )));
    let replay = recovery_provider
        .apply_patch(
            apply_context(tenant_id, "recovery-replay", winner_key),
            winner_patch,
        )
        .await?;
    assert_eq!(replay, receipt);
    let resumed = recovery_provider
        .read_changes(
            read_context(tenant_id, "recovery-cursor"),
            TranslationTargetChangesRequest {
                after: Some(target_cursor.clone()),
                limit: 10,
            },
        )
        .await?;
    assert!(resumed.changes.is_empty());

    let progress = recovery_provider
        .read_progress(
            read_context(tenant_id, "recovery-progress"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    assert_eq!(progress.resources, 1);
    assert_eq!(progress.complete_resources, 1);
    assert_eq!(progress.required_units, progress.exact_required_units);
    assert_eq!(progress.owner_change_cursor, Some(target_cursor));
    recovery_connection.close().await?;
    Ok(())
}

fn png_upload(tenant_id: Uuid) -> UploadInput {
    let image = image::DynamicImage::ImageRgba8(image::ImageBuffer::from_pixel(
        24,
        12,
        image::Rgba([10, 20, 30, 255]),
    ));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("PNG fixture should encode");
    UploadInput {
        tenant_id,
        uploaded_by: None,
        original_name: "translation-evidence.png".to_string(),
        content_type: "image/png".to_string(),
        data: Bytes::from(bytes.into_inner()),
        owner_module: None,
    }
}

fn patch_from_snapshot(
    snapshot: &rustok_translation_targets::TranslationResourceSnapshot,
    prefix: &str,
    proposal_id: &str,
    approval_receipt_id: &str,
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
                value: format!("{prefix} {}", field.source_value),
                expected_source_hash: field.source_hash.clone(),
            })
            .collect(),
        proposal_id: proposal_id.to_string(),
        approval_receipt_id: approval_receipt_id.to_string(),
    }
}

fn read_context(tenant_id: Uuid, suffix: &str) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::system(),
        "en",
        format!("media-postgres-{suffix}"),
    )
    .with_deadline(Duration::from_secs(30))
}

fn apply_context(tenant_id: Uuid, suffix: &str, idempotency_key: &str) -> PortContext {
    read_context(tenant_id, suffix).with_idempotency_key(idempotency_key)
}

async fn connect(database_url: &str) -> TestResult<DatabaseConnection> {
    let mut options = ConnectOptions::new(database_url.to_string());
    options
        .max_connections(8)
        .min_connections(1)
        .connect_timeout(Duration::from_secs(5))
        .acquire_timeout(Duration::from_secs(5))
        .sqlx_logging(false);
    Ok(Database::connect(options).await?)
}

async fn scoped_connection(
    database_url: &str,
    schema_name: &str,
) -> TestResult<DatabaseConnection> {
    let separator = if database_url.contains('?') { '&' } else { '?' };
    let scoped_url =
        format!("{database_url}{separator}options=-csearch_path%3D{schema_name}%2Cpublic");
    connect(&scoped_url).await
}

fn test_error(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}
