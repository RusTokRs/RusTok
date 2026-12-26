use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use bytes::Bytes;
use object_store::{ObjectStoreExt, signer::Signer};
use rustok_api::{
    Action, Permission, PortActor, PortContext, PortErrorKind, Resource, TenantLocale,
};
use rustok_media::{
    ApplyExactMediaTranslationInput, AssetState, BlobState, CreateRenditionInput, ImageBackground,
    ImageOutputFormat, ImageRecipe, MediaAssetReferenceInput, MediaError, MediaService,
    MediaTranslationTargetProvider, PrepareUploadSessionInput, QuarterTurn, RenditionState,
    UploadInput, UploadState, UpsertTranslationInput,
    entities::{
        asset, asset_reference, blob, media_translation, rendition, translation_change,
        upload_session,
    },
    migrations,
};
use rustok_outbox_storage::migration::prepare_owner_operation_receipt_schema;
use rustok_storage::{LocalStorageConfig, StorageRuntime};
use rustok_translation_targets::{
    FieldKey, ListTranslationResourcesRequest, ReadTranslationResourceRequest,
    TranslationFieldPatch, TranslationPatchRequest, TranslationTargetCapability,
    TranslationTargetChangesRequest, TranslationTargetProgressRequest, TranslationTargetProvider,
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, Database, DbBackend, EntityTrait, PaginatorTrait, QueryFilter,
    Statement,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

#[derive(Debug)]
struct TestSigner;

#[async_trait]
impl Signer for TestSigner {
    async fn signed_url(
        &self,
        method: axum::http::Method,
        path: &object_store::path::Path,
        _expires_in: Duration,
    ) -> object_store::Result<url::Url> {
        Ok(format!("https://upload.invalid/{path}?method={method}")
            .parse()
            .expect("test URL should parse"))
    }
}

async fn test_runtime() -> (
    sea_orm::DatabaseConnection,
    StorageRuntime,
    tempfile::TempDir,
) {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("SQLite test database should connect");
    test_runtime_on(database).await
}

async fn test_runtime_on(
    database: sea_orm::DatabaseConnection,
) -> (
    sea_orm::DatabaseConnection,
    StorageRuntime,
    tempfile::TempDir,
) {
    let id_type = if database.get_database_backend() == DbBackend::Postgres {
        "UUID"
    } else {
        "TEXT"
    };
    database
        .execute_unprepared(&format!(
            "CREATE TABLE tenants (id {id_type} PRIMARY KEY NOT NULL)"
        ))
        .await
        .expect("tenant fixture table should be created");
    database
        .execute_unprepared(&format!(
            "CREATE TABLE users (id {id_type} PRIMARY KEY NOT NULL)"
        ))
        .await
        .expect("user fixture table should be created");

    let manager = SchemaManager::new(&database);
    prepare_owner_operation_receipt_schema(&manager)
        .await
        .expect("Media command receipts should initialize");
    assert!(!manager.has_table("sys_events").await.unwrap());
    let postgres = database.get_database_backend() == DbBackend::Postgres;
    if postgres {
        database.execute_unprepared("CREATE TABLE public.seaql_migrations (version varchar NOT NULL PRIMARY KEY, applied_at bigint NOT NULL)").await.unwrap();
    }
    for migration in migrations::migrations() {
        migration
            .up(&manager)
            .await
            .expect("Media fixture migration should apply");
        if postgres {
            database
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "INSERT INTO public.seaql_migrations(version,applied_at) VALUES ($1,$2)",
                    [migration.name().to_owned().into(), 1_i64.into()],
                ))
                .await
                .unwrap();
        }
    }

    let directory = tempfile::tempdir().expect("temporary object directory should be created");
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.path().display().to_string(),
        base_url: "/media".to_string(),
        fsync: false,
    })
    .expect("local object store should initialize");

    (database, storage, directory)
}

async fn seed_tenant(database: &sea_orm::DatabaseConnection, tenant_id: Uuid) {
    let backend = database.get_database_backend();
    let sql = if backend == DbBackend::Postgres {
        "INSERT INTO tenants (id) VALUES ($1)"
    } else {
        "INSERT INTO tenants (id) VALUES (?)"
    };
    database
        .execute_raw(Statement::from_sql_and_values(
            backend,
            sql,
            [tenant_id.into()],
        ))
        .await
        .expect("tenant fixture should be inserted");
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
        original_name: "hero.png".to_string(),
        content_type: "image/png".to_string(),
        data: Bytes::from(bytes.into_inner()),
        owner_module: None,
    }
}

fn webp_recipe() -> ImageRecipe {
    ImageRecipe {
        crop: None,
        resize: None,
        rotate: QuarterTurn::None,
        flip_horizontal: false,
        flip_vertical: false,
        output: ImageOutputFormat::Webp,
        quality: 82,
        background: ImageBackground::default(),
        strip_metadata: true,
    }
}

#[tokio::test]
async fn upload_decodes_primary_raster_and_supports_enabled_bmp_tiff() {
    use rustok_media::{MediaAssetWritePort, MediaUploadRequest};
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage);
    let mut broken = png_upload(tenant_id);
    // Retain the PNG signature and IHDR but remove the image data.
    broken.data = broken.data.slice(..33);
    assert!(service.upload(broken).await.is_err());
    assert_eq!(asset::Entity::find().count(&database).await.unwrap(), 0);
    for (format, mime) in [
        (image::ImageFormat::Bmp, "image/bmp"),
        (image::ImageFormat::Tiff, "image/tiff"),
    ] {
        let mut upload = png_upload(tenant_id);
        let pixels = image::DynamicImage::ImageRgb8(image::ImageBuffer::from_pixel(
            3,
            2,
            image::Rgb([10, 20, 30]),
        ));
        let mut encoded = std::io::Cursor::new(Vec::new());
        pixels.write_to(&mut encoded, format).unwrap();
        upload.data = Bytes::from(encoded.into_inner());
        upload.content_type = mime.into();
        let item = service.upload(upload).await.unwrap();
        assert_eq!(item.mime_type, mime);
        assert_eq!((item.width, item.height), (Some(3), Some(2)));
        let rendition = service
            .create_rendition(CreateRenditionInput {
                tenant_id,
                asset_id: item.id,
                purpose: "preview".into(),
                recipe: webp_recipe(),
            })
            .await
            .unwrap();
        assert_eq!((rendition.width, rendition.height), (3, 2));
    }
    if !image::ImageFormat::Avif.reading_enabled() {
        let error = service
            .prepare_upload(
                PortContext::new(
                    tenant_id.to_string(),
                    PortActor::system(),
                    "en",
                    "avif-input",
                )
                .with_deadline(Duration::from_secs(5))
                .with_idempotency_key("avif-input"),
                MediaUploadRequest {
                    original_name: "image.avif".into(),
                    content_type: "image/avif".into(),
                    content_length: Some(100),
                    owner_module: None,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "media.unsupported_mime_type");
    }
}

#[tokio::test]
async fn upload_persists_asset_and_immutable_blob_then_deletes_through_tombstones() {
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());

    let item = service
        .upload(png_upload(tenant_id))
        .await
        .expect("upload should succeed");
    service
        .upsert_translation(
            tenant_id,
            item.id,
            UpsertTranslationInput {
                locale: "en".to_string(),
                title: Some("Missing source asset".to_string()),
                alt_text: None,
                caption: None,
            },
        )
        .await
        .expect("translation evidence fixture should be created");
    assert!(
        item.storage_path
            .starts_with(&format!("media/objects/tenants/{tenant_id}/"))
    );

    let stored_asset = asset::Entity::find_by_id(item.id)
        .one(&database)
        .await
        .expect("asset query should succeed")
        .expect("asset should exist");
    assert_eq!(stored_asset.lifecycle_state, AssetState::Active.as_str());
    let stored_blob = blob::Entity::find()
        .filter(blob::Column::AssetId.eq(item.id))
        .one(&database)
        .await
        .expect("blob query should succeed")
        .expect("blob should exist");
    assert_eq!(stored_blob.state, BlobState::Ready.as_str());
    assert_eq!(stored_blob.checksum_sha256.len(), 64);

    service
        .delete(tenant_id, item.id)
        .await
        .expect("delete request should reconcile immediately");

    let deleted_asset = asset::Entity::find_by_id(item.id)
        .one(&database)
        .await
        .expect("deleted asset query should succeed")
        .expect("asset tombstone should remain");
    let deleted_blob = blob::Entity::find_by_id(stored_blob.id)
        .one(&database)
        .await
        .expect("deleted blob query should succeed")
        .expect("blob tombstone should remain");
    assert_eq!(deleted_asset.lifecycle_state, AssetState::Deleted.as_str());
    assert_eq!(deleted_blob.state, BlobState::Deleted.as_str());
    let delete_changes = translation_change::Entity::find()
        .filter(translation_change::Column::AssetId.eq(item.id))
        .count(&database)
        .await
        .expect("translation journal should query");
    service
        .delete(tenant_id, item.id)
        .await
        .expect("repeat delete must be idempotent");
    let after_repeat = asset::Entity::find_by_id(item.id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after_repeat.deleted_at, deleted_asset.deleted_at);
    assert_eq!(
        translation_change::Entity::find()
            .filter(translation_change::Column::AssetId.eq(item.id))
            .count(&database)
            .await
            .unwrap(),
        delete_changes
    );
    assert!(matches!(
        service.get(tenant_id, item.id).await,
        Err(MediaError::NotFound(_))
    ));
}

#[tokio::test]
async fn retained_reference_blocks_delete_until_released() {
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    let other_tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    seed_tenant(&database, other_tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());

    let item = service
        .upload(png_upload(tenant_id))
        .await
        .expect("upload should succeed");
    let other_item = service
        .upload(png_upload(tenant_id))
        .await
        .expect("second upload should succeed");
    let reference_id = Uuid::new_v4();
    let input = MediaAssetReferenceInput {
        owner_module: "forum".to_string(),
        reference_id,
    };

    let retained = service
        .retain_asset_reference(tenant_id, item.id, input.clone())
        .await
        .expect("active ready media should accept an owner reference");
    assert_eq!(retained.media_id, item.id);
    assert_eq!(retained.tenant_id, tenant_id);
    assert_eq!(retained.owner_module, "forum");
    assert_eq!(retained.reference_id, reference_id);

    let repeated = service
        .retain_asset_reference(tenant_id, item.id, input.clone())
        .await
        .expect("repeating the same owner reference should be idempotent");
    assert_eq!(repeated, retained);
    assert_eq!(
        asset_reference::Entity::find()
            .filter(asset_reference::Column::TenantId.eq(tenant_id))
            .filter(asset_reference::Column::MediaId.eq(item.id))
            .count(&database)
            .await
            .expect("reference count should query"),
        1
    );

    let retarget = service
        .retain_asset_reference(tenant_id, other_item.id, input.clone())
        .await
        .expect_err("one reference identity must never be retargetable");
    assert!(matches!(
        retarget,
        MediaError::AssetReferenceConflict(id) if id == reference_id
    ));

    let delete = service
        .delete(tenant_id, item.id)
        .await
        .expect_err("referenced media must not enter deletion");
    assert!(matches!(delete, MediaError::AssetReferenced(id) if id == item.id));

    let direct_delete = database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE media_assets SET lifecycle_state = 'delete_pending' WHERE id = ?",
            [item.id.into()],
        ))
        .await
        .expect_err("database lifecycle guard must reject referenced media deletion");
    assert!(
        direct_delete
            .to_string()
            .contains("media asset has retained references")
    );

    let active = asset::Entity::find_by_id(item.id)
        .one(&database)
        .await
        .expect("asset query should succeed")
        .expect("asset should still exist");
    assert_eq!(active.lifecycle_state, AssetState::Active.as_str());

    let cross_tenant = service
        .retain_asset_reference(
            other_tenant_id,
            item.id,
            MediaAssetReferenceInput {
                owner_module: "forum".to_string(),
                reference_id: Uuid::new_v4(),
            },
        )
        .await
        .expect_err("cross-tenant media references must not be admitted");
    assert!(matches!(cross_tenant, MediaError::NotFound(_)));

    for (tenant, media_id, module) in [
        (other_tenant_id, item.id, "forum"),
        (tenant_id, other_item.id, "forum"),
        (tenant_id, item.id, "product"),
    ] {
        let error = service
            .release_asset_reference(
                tenant,
                media_id,
                MediaAssetReferenceInput {
                    owner_module: module.to_string(),
                    reference_id,
                },
            )
            .await
            .expect_err("a different owner must not release the hold");
        assert!(matches!(
            error,
            MediaError::AssetReferenceConflict(id) if id == reference_id
        ));
        assert!(matches!(
            service.delete(tenant_id, item.id).await,
            Err(MediaError::AssetReferenced(id)) if id == item.id
        ));
    }

    service
        .release_asset_reference(tenant_id, item.id, input.clone())
        .await
        .expect("reference release should succeed");
    service
        .release_asset_reference(tenant_id, item.id, input)
        .await
        .expect("releasing an already absent reference should be idempotent");

    service
        .delete(tenant_id, item.id)
        .await
        .expect("media should be deletable after the last reference is released");
    service
        .delete(tenant_id, other_item.id)
        .await
        .expect("unreferenced media should remain independently deletable");
}

#[tokio::test]
async fn reconciliation_marks_missing_blob_and_preserves_database_evidence() {
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let item = service
        .upload(png_upload(tenant_id))
        .await
        .expect("upload should succeed");
    service
        .upsert_translation(
            tenant_id,
            item.id,
            UpsertTranslationInput {
                locale: "en".to_string(),
                title: Some("Missing source asset".to_string()),
                alt_text: None,
                caption: None,
            },
        )
        .await
        .expect("translation evidence fixture should be created");

    storage
        .objects
        .delete(&object_store::path::Path::from(item.storage_path.as_str()))
        .await
        .expect("fixture object should be removed");
    let report = service
        .reconcile_storage(tenant_id, 100)
        .await
        .expect("reconciliation should succeed");
    assert_eq!(report.missing_marked, 1);

    let failed_asset = asset::Entity::find_by_id(item.id)
        .one(&database)
        .await
        .expect("asset query should succeed")
        .expect("failed asset evidence should remain");
    let failed_blob = blob::Entity::find()
        .filter(blob::Column::AssetId.eq(item.id))
        .one(&database)
        .await
        .expect("blob query should succeed")
        .expect("failed blob evidence should remain");
    assert_eq!(failed_asset.lifecycle_state, AssetState::Failed.as_str());
    assert_eq!(failed_blob.state, BlobState::Failed.as_str());
    assert_eq!(failed_blob.reconcile_attempts, 1);
    assert!(failed_blob.last_error.is_some());
    let unavailable_changes = translation_change::Entity::find()
        .filter(translation_change::Column::TenantId.eq(tenant_id))
        .filter(translation_change::Column::AssetId.eq(item.id))
        .filter(translation_change::Column::Lifecycle.eq("unavailable"))
        .all(&database)
        .await
        .expect("unavailable translation changes should query");
    assert_eq!(unavailable_changes.len(), 1);
    assert_eq!(unavailable_changes[0].operation, "unavailable");
}

#[tokio::test]
async fn reconciliation_reports_size_mismatch_and_recovers_after_object_repair() {
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let input = png_upload(tenant_id);
    let original = input.data.clone();
    let item = service.upload(input).await.unwrap();
    let path = object_store::path::Path::from(item.storage_path.as_str());

    // Simulate an external storage incident, not a supported owner mutation.
    storage
        .objects
        .put(&path, Bytes::from_static(b"damaged").into())
        .await
        .unwrap();
    let report = service.reconcile_storage(tenant_id, 100).await.unwrap();
    assert_eq!(report.inspected, 1);
    assert_eq!(report.healthy, 0);
    assert_eq!(report.retry_later, 1);
    assert_eq!(report.missing_marked, 0);
    let observed = blob::Entity::find()
        .filter(blob::Column::AssetId.eq(item.id))
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(observed.state, BlobState::Ready.as_str());
    assert_eq!(observed.reconcile_attempts, 1);
    assert!(
        observed
            .last_error
            .as_deref()
            .is_some_and(|message| message.contains("size mismatch"))
    );
    assert_eq!(storage.objects.head(&path).await.unwrap().size, 7);

    storage.objects.put(&path, original.into()).await.unwrap();
    let report = service.reconcile_storage(tenant_id, 100).await.unwrap();
    assert_eq!(report.healthy, 1);
    assert_eq!(report.retry_later, 0);
    let repaired = blob::Entity::find_by_id(observed.id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert!(repaired.last_error.is_none());
    assert_eq!(repaired.state, BlobState::Ready.as_str());
}

#[tokio::test]
async fn corrupt_blob_locator_cannot_read_or_delete_another_tenants_object() {
    use sea_orm::{ActiveModelTrait, Set};
    let (database, storage, _directory) = test_runtime().await;
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    seed_tenant(&database, tenant).await;
    seed_tenant(&database, other).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let own = service.upload(png_upload(tenant)).await.unwrap();
    // The unique object-key constraint prevents assigning another tracked
    // row's locator directly. Model a foreign physical object without a row.
    let foreign_key = rustok_storage::ObjectKey::chronological(
        "media",
        rustok_storage::ObjectZone::Objects,
        rustok_storage::ObjectScope::Tenant(other),
        chrono::Utc::now(),
        Uuid::new_v4(),
        "png",
    )
    .unwrap();
    let foreign_path = foreign_key.into_path();
    storage
        .objects
        .put(&foreign_path, png_upload(other).data.into())
        .await
        .unwrap();
    let own_blob = blob::Entity::find()
        .filter(blob::Column::AssetId.eq(own.id))
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    let checksum = own_blob.checksum_sha256.clone();
    let id = own_blob.id;
    let mut corrupt: blob::ActiveModel = own_blob.into();
    corrupt.object_key = Set(foreign_path.to_string());
    corrupt.update(&database).await.unwrap();

    assert!(service.get(tenant, own.id).await.is_err());
    let public = rustok_media::MediaPublicImageService::new(database.clone(), storage.clone());
    assert!(
        public
            .read_public_image(tenant, own.id, &checksum)
            .await
            .is_err()
    );

    assert!(storage.objects.head(&foreign_path).await.is_ok());
    service.delete(tenant, own.id).await.unwrap();
    let report = service.reconcile_storage(tenant, 100).await.unwrap();
    assert!(report.retry_later > 0);
    assert!(storage.objects.head(&foreign_path).await.is_ok());
    let row = blob::Entity::find_by_id(id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, BlobState::DeletePending.as_str());
    assert!(row.deleted_at.is_none());
}

#[tokio::test]
async fn wrong_module_locator_is_not_delivery_or_cleanup_authority() {
    use rustok_storage::{ObjectKey, ObjectScope, ObjectZone};
    use sea_orm::{ActiveModelTrait, Set};

    let (database, storage, _directory) = test_runtime().await;
    let tenant = Uuid::new_v4();
    seed_tenant(&database, tenant).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let own = service.upload(png_upload(tenant)).await.unwrap();
    let row = blob::Entity::find()
        .filter(blob::Column::AssetId.eq(own.id))
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    let id = row.id;
    let checksum = row.checksum_sha256.clone();
    let wrong = ObjectKey::chronological(
        "media",
        ObjectZone::Objects,
        ObjectScope::TenantModule {
            tenant_id: tenant,
            module: "other-module".into(),
        },
        row.created_at.with_timezone(&chrono::Utc),
        id,
        "png",
    )
    .unwrap()
    .into_path();
    storage
        .objects
        .put(&wrong, png_upload(tenant).data.into())
        .await
        .unwrap();
    let mut corrupt: blob::ActiveModel = row.into();
    corrupt.object_key = Set(wrong.to_string());
    corrupt.update(&database).await.unwrap();

    assert!(service.get(tenant, own.id).await.is_err());
    let public = rustok_media::MediaPublicImageService::new(database.clone(), storage.clone());
    assert!(
        public
            .read_public_image(tenant, own.id, &checksum)
            .await
            .is_err()
    );
    let inventory = service.inventory_storage(tenant, 10).await.unwrap();
    assert!(
        inventory
            .counts
            .get(&rustok_media::storage_inventory::InventoryFinding::MetadataConflict)
            .copied()
            .unwrap_or_default()
            >= 1
    );
    service.delete(tenant, own.id).await.unwrap();
    let report = service.reconcile_storage(tenant, 100).await.unwrap();
    assert!(report.retry_later > 0);
    assert!(storage.objects.head(&wrong).await.is_ok());
    let row = blob::Entity::find_by_id(id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, BlobState::DeletePending.as_str());
    assert!(row.deleted_at.is_none());
}

#[tokio::test]
async fn storage_inventory_is_read_only_and_scoped_even_with_small_sample_limit() {
    use rustok_media::{
        entities::object_write_intent,
        storage_inventory::{InventoryFinding, UnconfirmedPutObservation},
    };
    use rustok_storage::{ObjectKey, ObjectScope, ObjectZone};
    use sea_orm::{ActiveModelTrait, Set};

    let (database, storage, _directory) = test_runtime().await;
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    seed_tenant(&database, tenant).await;
    seed_tenant(&database, other).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let published = service.upload(png_upload(tenant)).await.unwrap();
    service.upload(png_upload(other)).await.unwrap();
    let now = chrono::Utc::now();
    let key = |tenant_id, zone, id| {
        ObjectKey::chronological(
            "media",
            zone,
            ObjectScope::Tenant(tenant_id),
            now,
            id,
            "png",
        )
        .unwrap()
    };
    let mut orphans = Vec::new();
    for zone in [ObjectZone::Objects, ObjectZone::Staging] {
        let path = key(tenant, zone, Uuid::new_v4()).into_path();
        storage
            .objects
            .put(&path, Bytes::from_static(b"legacy").into())
            .await
            .unwrap();
        orphans.push(path);
    }
    let unknown_id = Uuid::new_v4();
    let unknown_key = key(tenant, ObjectZone::Objects, unknown_id);
    object_write_intent::ActiveModel {
        id: Set(unknown_id),
        tenant_id: Set(tenant),
        object_key: Set(unknown_key.to_string()),
        state: Set("writing".into()),
        created_at: Set(now.fixed_offset()),
        updated_at: Set(now.fixed_offset()),
    }
    .insert(&database)
    .await
    .unwrap();

    let report = service.inventory_storage(tenant, 1).await.unwrap();
    assert_eq!(report.inspected, 3);
    assert_eq!(report.counts.get(&InventoryFinding::BlobTracked), Some(&1));
    assert_eq!(
        report.counts.get(&InventoryFinding::UntrackedCandidate),
        Some(&2)
    );
    assert_eq!(
        report
            .bytes_by_finding
            .get(&InventoryFinding::UntrackedCandidate),
        Some(&12)
    );
    assert_eq!(
        report.samples[&InventoryFinding::UntrackedCandidate].len(),
        1
    );
    assert_eq!(report.unconfirmed_put_count, 1);
    assert!(matches!(
        report.unconfirmed_put_samples[0].observation,
        UnconfirmedPutObservation::NotFound
    ));
    for path in orphans {
        assert!(storage.objects.head(&path).await.is_ok());
    }
    assert!(
        object_write_intent::Entity::find_by_id(unknown_id)
            .one(&database)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        service.get(tenant, published.id).await.unwrap().id,
        published.id
    );

    storage
        .objects
        .put(
            unknown_key.as_path(),
            Bytes::from_static(b"late PUT").into(),
        )
        .await
        .unwrap();
    let report = service.inventory_storage(tenant, 1).await.unwrap();
    assert_eq!(
        report.counts.get(&InventoryFinding::WriteIntentTracked),
        Some(&1)
    );
    assert!(matches!(
        report.unconfirmed_put_samples[0].observation,
        UnconfirmedPutObservation::Visible
    ));
    assert!(storage.objects.head(unknown_key.as_path()).await.is_ok());

    // A second key using a published blob identity is a conflict, not an
    // orphan candidate, even when the exact key has no metadata.
    let published_blob = blob::Entity::find()
        .filter(blob::Column::AssetId.eq(published.id))
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    let duplicate = key(tenant, ObjectZone::Objects, published_blob.id);
    storage
        .objects
        .put(
            duplicate.as_path(),
            Bytes::from_static(b"duplicate identity").into(),
        )
        .await
        .unwrap();
    let report = service.inventory_storage(tenant, 1).await.unwrap();
    assert_eq!(
        report.counts.get(&InventoryFinding::MetadataConflict),
        Some(&1)
    );
    assert!(storage.objects.head(duplicate.as_path()).await.is_ok());
}

#[tokio::test]
async fn restored_ready_references_detect_missing_and_corrupt_objects() {
    use rustok_media::storage_inventory::InventoryFinding;
    let (database, storage, _directory) = if std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").as_deref()
        == Ok("1")
    {
        // The targeted backup CI provisions this exact disposable database.
        // Never use an ambient DATABASE_URL for owner fixture DDL.
        let url = "postgresql://forward_restore:backup-fixture-only@127.0.0.1:5433/rustok_restore_media_refs";
        test_runtime_on(Database::connect(url).await.unwrap()).await
    } else {
        test_runtime().await
    };
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    seed_tenant(&database, tenant).await;
    seed_tenant(&database, other).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let published = service.upload(png_upload(tenant)).await.unwrap();
    service.upload(png_upload(other)).await.unwrap();
    let row = blob::Entity::find()
        .filter(blob::Column::AssetId.eq(published.id))
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    let path = object_store::path::Path::from(row.object_key.as_str());
    let bytes = storage
        .objects
        .get(&path)
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let healthy = service
        .verify_ready_storage_references(tenant)
        .await
        .unwrap();
    assert_eq!(healthy.ready_blobs, 1);
    assert_eq!(healthy.active_assets, 1);
    assert_eq!(
        healthy
            .blob_findings
            .get(&InventoryFinding::BlobChecksumVerified),
        Some(&1)
    );
    assert!(healthy.ready_references_match && !healthy.serving_authorized);
    if database.get_database_backend() == DbBackend::Postgres {
        let evidence = healthy.recovery_observation.as_ref().unwrap();
        assert_eq!(evidence.owner, "media");
        assert_eq!(evidence.tenant_id, tenant);
        assert_eq!(evidence.database.database, "rustok_restore_media_refs");
        assert!(evidence.verified);
        assert_eq!(Some(evidence.root_inode), healthy.root_inode);
    }

    storage.objects.delete(&path).await.unwrap();
    let missing = service
        .verify_ready_storage_references(tenant)
        .await
        .unwrap();
    assert_eq!(
        missing
            .blob_findings
            .get(&InventoryFinding::ReadyBlobMissing),
        Some(&1)
    );
    assert!(!missing.ready_references_match);
    assert!(storage.objects.head(&path).await.is_err());
    let mut damaged = bytes.to_vec();
    damaged[0] ^= 1;
    storage
        .objects
        .put(&path, Bytes::from(damaged.clone()).into())
        .await
        .unwrap();
    let corrupt = service
        .verify_ready_storage_references(tenant)
        .await
        .unwrap();
    assert_eq!(
        corrupt
            .blob_findings
            .get(&InventoryFinding::BlobChecksumMismatch),
        Some(&1)
    );
    assert!(!corrupt.ready_references_match);
    assert_eq!(
        blob::Entity::find_by_id(row.id)
            .one(&database)
            .await
            .unwrap(),
        Some(row.clone())
    );
    assert_eq!(
        storage
            .objects
            .get(&path)
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        damaged.as_slice()
    );
    let other_ok = service
        .verify_ready_storage_references(other)
        .await
        .unwrap();
    assert_eq!(other_ok.ready_blobs, 1);
    assert!(other_ok.ready_references_match);
    storage.objects.put(&path, bytes.into()).await.unwrap();
    let mut broken: asset::ActiveModel = asset::Entity::find_by_id(published.id)
        .one(&database)
        .await
        .unwrap()
        .unwrap()
        .into();
    broken.active_blob_id = sea_orm::ActiveValue::Set(None);
    sea_orm::ActiveModelTrait::update(broken, &database)
        .await
        .unwrap();
    let broken_link = service
        .verify_ready_storage_references(tenant)
        .await
        .unwrap();
    assert_eq!(broken_link.invalid_active_asset_links, 1);
    assert!(!broken_link.ready_references_match);
}

#[tokio::test]
async fn deep_inventory_detects_same_size_corruption_without_mutating_metadata() {
    use rustok_media::storage_inventory::InventoryFinding;

    let (database, storage, _directory) = test_runtime().await;
    let tenant = Uuid::new_v4();
    let other = Uuid::new_v4();
    seed_tenant(&database, tenant).await;
    seed_tenant(&database, other).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let published = service.upload(png_upload(tenant)).await.unwrap();
    service.upload(png_upload(other)).await.unwrap();
    let row = blob::Entity::find()
        .filter(blob::Column::AssetId.eq(published.id))
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    let path = object_store::path::Path::from(row.object_key.as_str());
    let healthy = service.verify_storage_checksums(tenant, 1).await.unwrap();
    assert!(healthy.verify_checksums);
    assert_eq!(healthy.inspected, 1);
    assert_eq!(
        healthy.counts.get(&InventoryFinding::BlobChecksumVerified),
        Some(&1)
    );

    let mut damaged = storage
        .objects
        .get(&path)
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap()
        .to_vec();
    damaged[0] ^= 1;
    storage
        .objects
        .put(&path, Bytes::from(damaged.clone()).into())
        .await
        .unwrap();

    let shallow = service.inventory_storage(tenant, 1).await.unwrap();
    assert!(!shallow.verify_checksums);
    assert_eq!(shallow.counts.get(&InventoryFinding::BlobTracked), Some(&1));
    let deep = service.verify_storage_checksums(tenant, 1).await.unwrap();
    assert_eq!(
        deep.counts.get(&InventoryFinding::BlobChecksumMismatch),
        Some(&1)
    );
    assert_eq!(
        deep.samples[&InventoryFinding::BlobChecksumMismatch][0].key,
        row.object_key
    );
    assert_eq!(
        blob::Entity::find_by_id(row.id)
            .one(&database)
            .await
            .unwrap(),
        Some(row)
    );
    assert_eq!(
        storage
            .objects
            .get(&path)
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        damaged.as_slice()
    );
}

#[tokio::test]
async fn reconciliation_reclaims_confirmed_unpublished_writes_but_preserves_unknown_puts() {
    use rustok_media::entities::object_write_intent;
    use rustok_storage::{ObjectKey, ObjectScope, ObjectZone};
    use sea_orm::{ActiveModelTrait, Set};

    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    seed_tenant(&database, other_tenant).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let now = chrono::Utc::now() - chrono::Duration::minutes(30);
    let mut paths = Vec::new();
    for (tenant, state, updated_at) in [
        (tenant_id, "written", now),
        (tenant_id, "writing", now),
        (other_tenant, "written", now),
        (tenant_id, "written", chrono::Utc::now()),
    ] {
        let id = Uuid::new_v4();
        let key = ObjectKey::chronological(
            "media",
            ObjectZone::Objects,
            ObjectScope::TenantModule {
                tenant_id: tenant,
                module: "general".into(),
            },
            now,
            id,
            "png",
        )
        .unwrap();
        object_write_intent::ActiveModel {
            id: Set(id),
            tenant_id: Set(tenant),
            object_key: Set(key.to_string()),
            state: Set(state.into()),
            created_at: Set(now.fixed_offset()),
            updated_at: Set(updated_at.fixed_offset()),
        }
        .insert(&database)
        .await
        .unwrap();
        storage
            .objects
            .put(key.as_path(), Bytes::from_static(b"unpublished").into())
            .await
            .unwrap();
        paths.push((id, key.into_path()));
    }

    let published = service.upload(png_upload(tenant_id)).await.unwrap();
    assert_eq!(
        object_write_intent::Entity::find()
            .count(&database)
            .await
            .unwrap(),
        4
    );
    let report = service.reconcile_storage(tenant_id, 100).await.unwrap();
    assert_eq!(report.deletions_completed, 1);
    assert!(matches!(
        storage.objects.head(&paths[0].1).await,
        Err(object_store::Error::NotFound { .. })
    ));
    assert!(
        object_write_intent::Entity::find_by_id(paths[0].0)
            .one(&database)
            .await
            .unwrap()
            .is_none()
    );
    for (id, path) in &paths[1..] {
        assert!(storage.objects.head(path).await.is_ok());
        assert!(
            object_write_intent::Entity::find_by_id(*id)
                .one(&database)
                .await
                .unwrap()
                .is_some()
        );
    }
    assert_eq!(
        service.get(tenant_id, published.id).await.unwrap().id,
        published.id
    );
}

#[tokio::test]
async fn reconciliation_rotates_ready_and_delete_pending_rows_with_limit_one() {
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let ready = service.upload(png_upload(tenant_id)).await.unwrap();
    let pending = service.upload(png_upload(tenant_id)).await.unwrap();

    // Seed the durable state immediately after delete admission, before
    // object-store deletion. No direct object removal has happened yet.
    asset::Entity::update_many()
        .col_expr(
            asset::Column::LifecycleState,
            sea_orm::sea_query::Expr::value(AssetState::DeletePending.as_str()),
        )
        .col_expr(
            asset::Column::ActiveBlobId,
            sea_orm::sea_query::Expr::value(Option::<Uuid>::None),
        )
        .filter(asset::Column::Id.eq(pending.id))
        .exec(&database)
        .await
        .unwrap();
    let now = chrono::Utc::now().fixed_offset();
    blob::Entity::update_many()
        .col_expr(
            blob::Column::State,
            sea_orm::sea_query::Expr::value(BlobState::DeletePending.as_str()),
        )
        .col_expr(
            blob::Column::DeleteRequestedAt,
            sea_orm::sea_query::Expr::value(Some(now)),
        )
        .col_expr(
            blob::Column::LastReconciledAt,
            sea_orm::sea_query::Expr::value(now - chrono::Duration::minutes(1)),
        )
        .filter(blob::Column::AssetId.eq(pending.id))
        .exec(&database)
        .await
        .unwrap();
    blob::Entity::update_many()
        .col_expr(
            blob::Column::LastReconciledAt,
            sea_orm::sea_query::Expr::value(now - chrono::Duration::minutes(2)),
        )
        .filter(blob::Column::AssetId.eq(ready.id))
        .exec(&database)
        .await
        .unwrap();

    let first = service.reconcile_storage(tenant_id, 1).await.unwrap();
    assert_eq!(first.inspected, 1);
    assert_eq!(first.healthy, 1);
    assert_eq!(first.deletions_completed, 0);
    let pending_path = object_store::path::Path::from(pending.storage_path.as_str());
    assert!(storage.objects.head(&pending_path).await.is_ok());

    let second = service.reconcile_storage(tenant_id, 1).await.unwrap();
    assert_eq!(second.inspected, 1);
    assert_eq!(second.deletions_completed, 1);
    assert!(matches!(
        storage.objects.head(&pending_path).await,
        Err(object_store::Error::NotFound { .. })
    ));
    assert_eq!(
        asset::Entity::find_by_id(pending.id)
            .one(&database)
            .await
            .unwrap()
            .unwrap()
            .lifecycle_state,
        AssetState::Deleted.as_str()
    );
    assert_eq!(service.get(tenant_id, ready.id).await.unwrap().id, ready.id);
}

#[tokio::test]
async fn deletion_finalization_limit_skips_assets_with_remaining_blob_work() {
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let blocked = service.upload(png_upload(tenant_id)).await.unwrap();
    let eligible = service.upload(png_upload(tenant_id)).await.unwrap();
    let now = chrono::Utc::now().fixed_offset();
    // Simulate interruption after tombstone admission for both assets and
    // after physical deletion for the newer one only.
    for (id, requested_at) in [
        (blocked.id, now - chrono::Duration::minutes(2)),
        (eligible.id, now),
    ] {
        asset::Entity::update_many()
            .col_expr(
                asset::Column::LifecycleState,
                sea_orm::sea_query::Expr::value(AssetState::DeletePending.as_str()),
            )
            .col_expr(
                asset::Column::ActiveBlobId,
                sea_orm::sea_query::Expr::value(Option::<Uuid>::None),
            )
            .col_expr(
                asset::Column::DeleteRequestedAt,
                sea_orm::sea_query::Expr::value(Some(requested_at)),
            )
            .filter(asset::Column::Id.eq(id))
            .exec(&database)
            .await
            .unwrap();
    }
    storage
        .objects
        .delete(&object_store::path::Path::from(
            eligible.storage_path.as_str(),
        ))
        .await
        .unwrap();
    blob::Entity::update_many()
        .col_expr(
            blob::Column::State,
            sea_orm::sea_query::Expr::value(BlobState::Deleted.as_str()),
        )
        .col_expr(
            blob::Column::DeletedAt,
            sea_orm::sea_query::Expr::value(Some(now)),
        )
        .filter(blob::Column::AssetId.eq(eligible.id))
        .exec(&database)
        .await
        .unwrap();
    // An invalid locator leaves the oldest candidate retryable; it must
    // not monopolize the independently bounded asset finalization page.
    blob::Entity::update_many()
        .col_expr(
            blob::Column::State,
            sea_orm::sea_query::Expr::value(BlobState::DeletePending.as_str()),
        )
        .col_expr(
            blob::Column::ObjectKey,
            sea_orm::sea_query::Expr::value("invalid/blocked.png"),
        )
        .filter(blob::Column::AssetId.eq(blocked.id))
        .exec(&database)
        .await
        .unwrap();

    let report = service.reconcile_storage(tenant_id, 1).await.unwrap();
    assert_eq!(report.retry_later, 1);
    let blocked = asset::Entity::find_by_id(blocked.id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    let eligible = asset::Entity::find_by_id(eligible.id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(blocked.lifecycle_state, AssetState::DeletePending.as_str());
    assert_eq!(eligible.lifecycle_state, AssetState::Deleted.as_str());
    assert!(eligible.deleted_at.is_some());
}

#[tokio::test]
async fn rendition_is_content_addressed_by_source_and_recipe_and_reuses_ready_result() {
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let asset = service
        .upload(png_upload(tenant_id))
        .await
        .expect("upload should succeed");

    let create = || CreateRenditionInput {
        tenant_id,
        asset_id: asset.id,
        purpose: "card-thumbnail".to_string(),
        recipe: webp_recipe(),
    };
    let first = service
        .create_rendition(create())
        .await
        .expect("rendition should be created");
    let second = service
        .create_rendition(create())
        .await
        .expect("ready rendition should be reused");

    assert_eq!(first.id, second.id);
    assert_eq!(first.result_blob_id, second.result_blob_id);
    assert_eq!((first.width, first.height), (24, 12));
    assert_eq!(first.mime_type, "image/webp");
    assert!(
        first
            .storage_path
            .starts_with(&format!("media/objects/tenants/{tenant_id}/"))
    );
    storage
        .objects
        .head(&object_store::path::Path::from(first.storage_path.as_str()))
        .await
        .expect("rendition object should exist");

    assert_eq!(
        rendition::Entity::find()
            .all(&database)
            .await
            .expect("renditions should query")
            .len(),
        1
    );
    let stored = rendition::Entity::find_by_id(first.id)
        .one(&database)
        .await
        .expect("rendition should query")
        .expect("rendition should exist");
    assert_eq!(stored.state, RenditionState::Ready.as_str());
    assert_eq!(
        blob::Entity::find()
            .filter(blob::Column::AssetId.eq(asset.id))
            .all(&database)
            .await
            .expect("blobs should query")
            .len(),
        2
    );
}

#[tokio::test]
async fn rendition_reuse_rejects_corrupt_ready_result_without_replacing_it() {
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let item = service.upload(png_upload(tenant_id)).await.unwrap();
    let create = || CreateRenditionInput {
        tenant_id,
        asset_id: item.id,
        purpose: "thumbnail".into(),
        recipe: webp_recipe(),
    };
    let ready = service.create_rendition(create()).await.unwrap();
    blob::Entity::update_many()
        .col_expr(
            blob::Column::Width,
            sea_orm::sea_query::Expr::value(Option::<i32>::None),
        )
        .filter(blob::Column::Id.eq(ready.result_blob_id))
        .exec(&database)
        .await
        .unwrap();
    assert!(matches!(
        service.create_rendition(create()).await,
        Err(MediaError::Db(_))
    ));
    let row = rendition::Entity::find_by_id(ready.id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, RenditionState::Ready.as_str());
    assert_eq!(row.result_blob_id, Some(ready.result_blob_id));
    assert_eq!(
        blob::Entity::find()
            .filter(blob::Column::AssetId.eq(item.id))
            .count(&database)
            .await
            .unwrap(),
        2
    );
    assert!(
        storage
            .objects
            .head(&object_store::path::Path::from(ready.storage_path.as_str()))
            .await
            .is_ok()
    );
    blob::Entity::update_many()
        .col_expr(
            blob::Column::Width,
            sea_orm::sea_query::Expr::value(Some(ready.width)),
        )
        .filter(blob::Column::Id.eq(ready.result_blob_id))
        .exec(&database)
        .await
        .unwrap();
    assert_eq!(
        service
            .create_rendition(create())
            .await
            .unwrap()
            .result_blob_id,
        ready.result_blob_id
    );
}

#[tokio::test]
async fn source_deletion_or_loss_invalidates_ready_and_processing_renditions() {
    use sea_orm::{ActiveModelTrait, Set};
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());

    for delete in [true, false] {
        let item = service.upload(png_upload(tenant_id)).await.unwrap();
        let ready = service
            .create_rendition(CreateRenditionInput {
                tenant_id,
                asset_id: item.id,
                purpose: "thumbnail".into(),
                recipe: webp_recipe(),
            })
            .await
            .unwrap();
        let mut pending_recipe = webp_recipe();
        pending_recipe.quality = 70;
        let id = Uuid::new_v4();
        let now = chrono::Utc::now().fixed_offset();
        rendition::ActiveModel {
            id: Set(id),
            tenant_id: Set(tenant_id),
            asset_id: Set(item.id),
            source_blob_id: Set(ready.source_blob_id),
            result_blob_id: Set(None),
            recipe_hash: Set(pending_recipe.digest().unwrap()),
            recipe: Set(serde_json::to_value(&pending_recipe).unwrap()),
            purpose: Set("preview".into()),
            state: Set(RenditionState::Processing.as_str().into()),
            attempt_id: Set(Some(Uuid::new_v4())),
            created_at: Set(now),
            updated_at: Set(now),
            last_error: Set(None),
        }
        .insert(&database)
        .await
        .unwrap();

        if delete {
            service.delete(tenant_id, item.id).await.unwrap();
        } else {
            storage
                .objects
                .delete(&object_store::path::Path::from(item.storage_path.as_str()))
                .await
                .unwrap();
            service.reconcile_storage(tenant_id, 100).await.unwrap();
        }

        let ready_row = rendition::Entity::find_by_id(ready.id)
            .one(&database)
            .await
            .unwrap()
            .unwrap();
        let pending_row = rendition::Entity::find_by_id(id)
            .one(&database)
            .await
            .unwrap()
            .unwrap();
        for row in [&ready_row, &pending_row] {
            assert_eq!(row.state, RenditionState::Failed.as_str());
            assert!(row.attempt_id.is_none());
            assert!(row.last_error.is_some());
        }
        assert_eq!(ready_row.result_blob_id, Some(ready.result_blob_id));
        assert!(pending_row.result_blob_id.is_none());
        assert!(matches!(service.create_rendition(CreateRenditionInput {
            tenant_id, asset_id: item.id, purpose: "preview".into(), recipe: pending_recipe,
        }).await, Err(MediaError::NotFound(found)) if found == item.id));
        let result_blob = blob::Entity::find_by_id(ready.result_blob_id)
            .one(&database)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            result_blob.state,
            if delete {
                BlobState::Deleted.as_str()
            } else {
                BlobState::Ready.as_str()
            }
        );
    }
}

#[tokio::test]
async fn rendition_reclaims_stale_processing_attempt_and_clears_fence() {
    use sea_orm::{ActiveModelTrait, Set};
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage);
    let item = service.upload(png_upload(tenant_id)).await.unwrap();
    let source = blob::Entity::find()
        .filter(blob::Column::AssetId.eq(item.id))
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    let id = Uuid::new_v4();
    let now = chrono::Utc::now().fixed_offset();
    let recipe = webp_recipe();
    rendition::ActiveModel {
        id: Set(id),
        tenant_id: Set(tenant_id),
        asset_id: Set(item.id),
        source_blob_id: Set(source.id),
        result_blob_id: Set(None),
        recipe_hash: Set(recipe.digest().unwrap()),
        recipe: Set(serde_json::to_value(&recipe).unwrap()),
        purpose: Set("thumbnail".to_string()),
        state: Set(RenditionState::Processing.as_str().to_string()),
        attempt_id: Set(Some(Uuid::new_v4())),
        created_at: Set(now),
        updated_at: Set(now),
        last_error: Set(None),
    }
    .insert(&database)
    .await
    .unwrap();
    let create = || CreateRenditionInput {
        tenant_id,
        asset_id: item.id,
        purpose: "thumbnail".into(),
        recipe: webp_recipe(),
    };
    assert!(
        matches!(service.create_rendition(create()).await, Err(MediaError::RenditionInProgress(found)) if found == id)
    );
    rendition::Entity::update_many()
        .col_expr(
            rendition::Column::UpdatedAt,
            sea_orm::sea_query::Expr::value(now - chrono::Duration::minutes(6)),
        )
        .filter(rendition::Column::Id.eq(id))
        .exec(&database)
        .await
        .unwrap();
    let result = service.create_rendition(create()).await.unwrap();
    assert_eq!(result.id, id);
    let ready = rendition::Entity::find_by_id(id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ready.state, RenditionState::Ready.as_str());
    assert!(ready.attempt_id.is_none());
    assert_eq!(ready.result_blob_id, Some(result.result_blob_id));
    assert_eq!(
        blob::Entity::find()
            .filter(blob::Column::AssetId.eq(item.id))
            .count(&database)
            .await
            .unwrap(),
        2
    );
}

#[tokio::test]
async fn rendition_requires_ready_source_and_rejects_same_size_corruption() {
    let (database, storage, directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage);
    let upload = png_upload(tenant_id);
    let source = upload.data.clone();
    let item = service.upload(upload).await.unwrap();
    let create = || CreateRenditionInput {
        tenant_id,
        asset_id: item.id,
        purpose: "thumbnail".to_string(),
        recipe: webp_recipe(),
    };
    blob::Entity::update_many()
        .col_expr(
            blob::Column::State,
            sea_orm::sea_query::Expr::value(BlobState::Failed.as_str()),
        )
        .filter(blob::Column::AssetId.eq(item.id))
        .exec(&database)
        .await
        .unwrap();
    assert!(
        matches!(service.create_rendition(create()).await, Err(MediaError::NotFound(id)) if id == item.id)
    );
    assert_eq!(rendition::Entity::find().count(&database).await.unwrap(), 0);
    blob::Entity::update_many()
        .col_expr(
            blob::Column::State,
            sea_orm::sea_query::Expr::value(BlobState::Ready.as_str()),
        )
        .filter(blob::Column::AssetId.eq(item.id))
        .exec(&database)
        .await
        .unwrap();

    let path = directory.path().join(&item.storage_path);
    let mut corrupt = source.to_vec();
    corrupt[0] ^= 1;
    std::fs::write(&path, corrupt).unwrap();
    assert!(matches!(
        service.create_rendition(create()).await,
        Err(MediaError::InvalidMediaContent { .. })
    ));
    let failed = rendition::Entity::find()
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(failed.state, RenditionState::Failed.as_str());
    assert!(failed.result_blob_id.is_none());
    std::fs::write(&path, source).unwrap();
    let recovered = service.create_rendition(create()).await.unwrap();
    assert_eq!(recovered.id, failed.id);
    assert_eq!(
        blob::Entity::find()
            .filter(blob::Column::AssetId.eq(item.id))
            .count(&database)
            .await
            .unwrap(),
        2
    );
}

#[tokio::test]
async fn staging_owner_mismatch_never_finalizes_or_deletes_the_object() {
    use rustok_storage::{ObjectKey, ObjectScope, ObjectZone};
    use sea_orm::{ActiveModelTrait, Set};

    let (database, storage, _directory) = test_runtime().await;
    let storage = storage.with_signer(Arc::new(TestSigner));
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let upload = png_upload(tenant_id);
    let prepared = service
        .prepare_upload_session(PrepareUploadSessionInput {
            tenant_id,
            actor_id: None,
            original_name: upload.original_name,
            content_type: upload.content_type,
            content_length: Some(upload.data.len() as u64),
            expires_in: Duration::from_secs(300),
            owner_module: Some("blog".into()),
        })
        .await
        .unwrap();
    let row = upload_session::Entity::find_by_id(prepared.id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.owner_module.as_deref(), Some("blog"));
    let wrong = ObjectKey::chronological(
        "media",
        ObjectZone::Staging,
        ObjectScope::TenantModule {
            tenant_id,
            module: "forum".into(),
        },
        row.created_at.with_timezone(&chrono::Utc),
        row.id,
        "upload",
    )
    .unwrap()
    .into_path();
    storage
        .objects
        .put(&wrong, upload.data.into())
        .await
        .unwrap();
    let mut corrupt: upload_session::ActiveModel = row.into();
    corrupt.staging_key = Set(wrong.to_string());
    corrupt.update(&database).await.unwrap();
    assert!(
        service
            .complete_upload_session(tenant_id, prepared.id)
            .await
            .is_err()
    );
    let row = upload_session::Entity::find_by_id(prepared.id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, UploadState::Pending.as_str());
    assert!(row.attempt_id.is_none());
    let mut expired: upload_session::ActiveModel = row.into();
    expired.expires_at = Set((chrono::Utc::now() - chrono::Duration::seconds(1)).fixed_offset());
    expired.update(&database).await.unwrap();
    let report = service.reconcile_storage(tenant_id, 100).await.unwrap();
    assert!(report.retry_later > 0);
    assert!(storage.objects.head(&wrong).await.is_ok());
    let row = upload_session::Entity::find_by_id(prepared.id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert!(row.staging_deleted_at.is_none());
    assert!(row.last_error.is_some());
}

#[tokio::test]
async fn presigned_finalization_retries_missing_staging_and_reclaims_stale_attempt() {
    let (database, storage, _directory) = test_runtime().await;
    let storage = storage.with_signer(Arc::new(TestSigner));
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let upload = png_upload(tenant_id);
    let prepared = service
        .prepare_upload_session(PrepareUploadSessionInput {
            tenant_id,
            actor_id: None,
            original_name: upload.original_name.clone(),
            content_type: upload.content_type.clone(),
            content_length: Some(upload.data.len() as u64),
            expires_in: Duration::from_secs(300),
            owner_module: None,
        })
        .await
        .unwrap();

    assert!(matches!(
        service
            .complete_upload_session(tenant_id, prepared.id)
            .await,
        Err(MediaError::Storage(_))
    ));
    let session = upload_session::Entity::find_by_id(prepared.id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(session.state, UploadState::Pending.as_str());
    assert!(session.attempt_id.is_none());
    storage
        .objects
        .put(
            &object_store::path::Path::from(session.staging_key.as_str()),
            upload.data.into(),
        )
        .await
        .unwrap();

    let old_attempt = Uuid::new_v4();
    upload_session::Entity::update_many()
        .col_expr(
            upload_session::Column::State,
            sea_orm::sea_query::Expr::value(UploadState::Finalizing.as_str()),
        )
        .col_expr(
            upload_session::Column::AttemptId,
            sea_orm::sea_query::Expr::value(old_attempt),
        )
        .col_expr(
            upload_session::Column::UpdatedAt,
            sea_orm::sea_query::Expr::value(chrono::Utc::now().fixed_offset()),
        )
        .filter(upload_session::Column::Id.eq(prepared.id))
        .exec(&database)
        .await
        .unwrap();
    assert!(
        matches!(service.complete_upload_session(tenant_id, prepared.id).await,
        Err(MediaError::RenditionInProgress(id)) if id == prepared.id)
    );

    // A temporary conflict must release the command receipt, so callers
    // may resume using the exact same idempotency key after takeover.
    use rustok_media::MediaAssetWritePort;
    let context = || {
        PortContext::new(
            tenant_id.to_string(),
            PortActor::system(),
            "en",
            "media-recovery",
        )
        .with_deadline(Duration::from_secs(5))
        .with_idempotency_key("complete-stale-media-upload")
    };
    let conflict = service
        .complete_upload(context(), prepared.id)
        .await
        .unwrap_err();
    assert_eq!(conflict.kind, PortErrorKind::Conflict);
    assert_eq!(conflict.code, "media.rendition_in_progress");
    assert!(conflict.retryable);

    upload_session::Entity::update_many()
        .col_expr(
            upload_session::Column::UpdatedAt,
            sea_orm::sea_query::Expr::value(
                (chrono::Utc::now() - chrono::Duration::seconds(61)).fixed_offset(),
            ),
        )
        .filter(upload_session::Column::Id.eq(prepared.id))
        .exec(&database)
        .await
        .unwrap();
    let published = service
        .complete_upload(context(), prepared.id)
        .await
        .unwrap();
    assert_eq!(
        service
            .complete_upload(context(), prepared.id)
            .await
            .unwrap()
            .id,
        published.id
    );
    let completed = upload_session::Entity::find_by_id(prepared.id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(completed.state, UploadState::Completed.as_str());
    assert!(completed.attempt_id.is_none());
    assert_eq!(
        service
            .complete_upload_session(tenant_id, prepared.id)
            .await
            .unwrap()
            .id,
        published.id
    );
    assert_eq!(
        asset::Entity::find()
            .filter(asset::Column::UploadSessionId.eq(prepared.id))
            .count(&database)
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn presigned_write_port_enforces_user_session_ownership_before_completion_and_replay() {
    use rustok_media::{MediaAssetWritePort, MediaUploadRequest};
    let (database, storage, _directory) = test_runtime().await;
    let storage = storage.with_signer(Arc::new(TestSigner));
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let user_id = Uuid::new_v4();
    let other_id = Uuid::new_v4();
    for id in [user_id, other_id] {
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO users (id) VALUES (?)",
                [id.into()],
            ))
            .await
            .unwrap();
    }
    let ctx = |actor, key: &str| {
        PortContext::new(tenant_id.to_string(), actor, "en", "upload-owner")
            .with_deadline(Duration::from_secs(5))
            .with_idempotency_key(key)
    };
    let upload = png_upload(tenant_id);
    let request = MediaUploadRequest {
        original_name: upload.original_name.clone(),
        content_type: upload.content_type.clone(),
        content_length: Some(upload.data.len() as u64),
        owner_module: None,
    };
    let invalid = service
        .prepare_upload(
            ctx(PortActor::user("not-a-uuid"), "invalid-actor"),
            request.clone(),
        )
        .await
        .unwrap_err();
    assert_eq!(invalid.code, "media.invalid_upload_actor");
    let target = service
        .prepare_upload(
            ctx(PortActor::user(user_id.to_string()), "owner-prepare"),
            request.clone(),
        )
        .await
        .unwrap();
    let session_id = target.session_id.unwrap();
    let session = upload_session::Entity::find_by_id(session_id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(session.actor_id, Some(user_id));
    storage
        .objects
        .put(
            &object_store::path::Path::from(session.staging_key.as_str()),
            upload.data.into(),
        )
        .await
        .unwrap();
    for actor in [
        PortActor::user(other_id.to_string()),
        PortActor::service(user_id.to_string()),
        PortActor::system(),
    ] {
        let error = service
            .complete_upload(ctx(actor, "owner-complete"), session_id)
            .await
            .unwrap_err();
        assert_eq!(error.kind, PortErrorKind::Forbidden);
    }
    let first = service
        .complete_upload(
            ctx(PortActor::user(user_id.to_string()), "owner-complete"),
            session_id,
        )
        .await
        .unwrap();
    assert_eq!(first.uploaded_by, Some(user_id));
    let completed_prepare = service
        .prepare_upload(
            ctx(PortActor::user(user_id.to_string()), "owner-prepare"),
            request.clone(),
        )
        .await
        .unwrap_err();
    assert!(!completed_prepare.retryable);
    assert_eq!(
        service
            .complete_upload(
                ctx(PortActor::user(user_id.to_string()), "owner-complete"),
                session_id
            )
            .await
            .unwrap()
            .id,
        first.id
    );
    assert_eq!(
        service
            .complete_upload(
                ctx(PortActor::user(other_id.to_string()), "after-completion"),
                session_id
            )
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    let service_context = || ctx(PortActor::service(user_id.to_string()), "service-prepare");
    let service_target = service
        .prepare_upload(service_context(), request.clone())
        .await
        .unwrap();
    let service_session = upload_session::Entity::find_by_id(service_target.session_id.unwrap())
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert!(service_session.actor_id.is_none());
    assert_eq!(
        service
            .prepare_upload(service_context(), request.clone())
            .await
            .unwrap(),
        service_target
    );
    // Finalizing is a temporary conflict, not permission to return the old URL.
    upload_session::Entity::update_many()
        .col_expr(
            upload_session::Column::State,
            sea_orm::sea_query::Expr::value(UploadState::Finalizing.as_str()),
        )
        .col_expr(
            upload_session::Column::AttemptId,
            sea_orm::sea_query::Expr::value(Some(Uuid::new_v4())),
        )
        .filter(upload_session::Column::Id.eq(service_session.id))
        .exec(&database)
        .await
        .unwrap();
    let busy = service
        .prepare_upload(service_context(), request.clone())
        .await
        .unwrap_err();
    assert_eq!(busy.kind, PortErrorKind::Conflict);
    assert!(busy.retryable);
    upload_session::Entity::update_many()
        .col_expr(
            upload_session::Column::State,
            sea_orm::sea_query::Expr::value(UploadState::Pending.as_str()),
        )
        .col_expr(
            upload_session::Column::AttemptId,
            sea_orm::sea_query::Expr::value(Option::<Uuid>::None),
        )
        .filter(upload_session::Column::Id.eq(service_session.id))
        .exec(&database)
        .await
        .unwrap();
    assert_eq!(
        service
            .prepare_upload(service_context(), request.clone())
            .await
            .unwrap(),
        service_target
    );
    // Persisted owner expiry is independently authoritative. No real sleep
    // or test-clock support is needed to exercise rejection of a stale receipt.
    upload_session::Entity::update_many()
        .col_expr(
            upload_session::Column::ExpiresAt,
            sea_orm::sea_query::Expr::value(
                chrono::Utc::now().fixed_offset() - chrono::Duration::seconds(1),
            ),
        )
        .filter(upload_session::Column::Id.eq(service_session.id))
        .exec(&database)
        .await
        .unwrap();
    let expired = service
        .prepare_upload(service_context(), request.clone())
        .await
        .unwrap_err();
    assert_eq!(expired.code, "media.upload_session_expired");
    assert!(!expired.retryable);
    let fresh = service
        .prepare_upload(
            ctx(
                PortActor::service(user_id.to_string()),
                "fresh-service-prepare",
            ),
            request,
        )
        .await
        .unwrap();
    assert_ne!(fresh.session_id, service_target.session_id);
}

#[tokio::test]
async fn presigned_session_finalization_is_idempotent_and_cleans_staging() {
    let (database, storage, _directory) = test_runtime().await;
    let storage = storage.with_signer(Arc::new(TestSigner));
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let upload = png_upload(tenant_id);
    let prepared = service
        .prepare_upload_session(PrepareUploadSessionInput {
            tenant_id,
            actor_id: None,
            original_name: upload.original_name.clone(),
            content_type: upload.content_type.clone(),
            content_length: Some(upload.data.len() as u64),
            expires_in: Duration::from_secs(300),
            owner_module: None,
        })
        .await
        .expect("upload session should be prepared");
    assert!(prepared.endpoint.contains("method=PUT"));

    let session = upload_session::Entity::find_by_id(prepared.id)
        .one(&database)
        .await
        .expect("session should query")
        .expect("session should exist");
    storage
        .objects
        .put(
            &object_store::path::Path::from(session.staging_key.as_str()),
            upload.data.clone().into(),
        )
        .await
        .expect("staging object should be written");

    let first = service
        .complete_upload_session(tenant_id, prepared.id)
        .await
        .expect("session should finalize");
    let first_session = upload_session::Entity::find_by_id(prepared.id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    let second = service
        .complete_upload_session(tenant_id, prepared.id)
        .await
        .expect("completed session should be idempotent");
    assert_eq!(first.id, second.id);

    let completed = upload_session::Entity::find_by_id(prepared.id)
        .one(&database)
        .await
        .expect("completed session should query")
        .expect("completed session should remain");
    assert_eq!(completed.state, UploadState::Completed.as_str());
    assert!(completed.completed_at.is_some());
    assert_eq!(completed.completed_at, first_session.completed_at);
    assert!(completed.staging_deleted_at.is_none());
    let staging = object_store::path::Path::from(completed.staging_key.as_str());
    let early = service.reconcile_storage(tenant_id, 100).await.unwrap();
    assert_eq!(early.staging_objects_deleted, 0);
    storage
        .objects
        .put(&staging, Bytes::from_static(b"late PUT").into())
        .await
        .unwrap();
    upload_session::Entity::update_many()
        .col_expr(
            upload_session::Column::ExpiresAt,
            sea_orm::sea_query::Expr::value(
                (chrono::Utc::now() - chrono::Duration::minutes(1)).fixed_offset(),
            ),
        )
        .filter(upload_session::Column::Id.eq(prepared.id))
        .exec(&database)
        .await
        .unwrap();
    let cleanup = service.reconcile_storage(tenant_id, 100).await.unwrap();
    assert_eq!(cleanup.staging_objects_deleted, 1);
    assert!(storage.objects.head(&staging).await.is_err());
    let after = upload_session::Entity::find_by_id(prepared.id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.completed_at, completed.completed_at);
    assert!(after.staging_deleted_at.is_some());
    assert_eq!(
        service
            .complete_upload_session(tenant_id, prepared.id)
            .await
            .unwrap()
            .id,
        first.id
    );
    assert_eq!(
        asset::Entity::find()
            .filter(asset::Column::UploadSessionId.eq(prepared.id))
            .all(&database)
            .await
            .expect("session assets should query")
            .len(),
        1
    );
}

#[tokio::test]
async fn inconsistent_completed_session_does_not_starve_expired_staging_cleanup() {
    let (database, storage, _directory) = test_runtime().await;
    let storage = storage.with_signer(Arc::new(TestSigner));
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let upload = png_upload(tenant_id);
    let input = || PrepareUploadSessionInput {
        tenant_id,
        actor_id: None,
        original_name: upload.original_name.clone(),
        content_type: upload.content_type.clone(),
        content_length: Some(upload.data.len() as u64),
        expires_in: Duration::from_secs(300),
        owner_module: None,
    };
    let inconsistent = service.prepare_upload_session(input()).await.unwrap();
    let expired = service.prepare_upload_session(input()).await.unwrap();
    let now = chrono::Utc::now().fixed_offset();
    for (id, state, updated_at) in [
        (
            inconsistent.id,
            UploadState::Completed,
            now - chrono::Duration::minutes(2),
        ),
        (
            expired.id,
            UploadState::Pending,
            now - chrono::Duration::minutes(1),
        ),
    ] {
        let row = upload_session::Entity::find_by_id(id)
            .one(&database)
            .await
            .unwrap()
            .unwrap();
        storage
            .objects
            .put(
                &object_store::path::Path::from(row.staging_key.as_str()),
                upload.data.clone().into(),
            )
            .await
            .unwrap();
        upload_session::Entity::update_many()
            .col_expr(
                upload_session::Column::State,
                sea_orm::sea_query::Expr::value(state.as_str()),
            )
            .col_expr(
                upload_session::Column::ExpiresAt,
                sea_orm::sea_query::Expr::value(now - chrono::Duration::seconds(1)),
            )
            .col_expr(
                upload_session::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(updated_at),
            )
            .filter(upload_session::Column::Id.eq(id))
            .exec(&database)
            .await
            .unwrap();
    }

    let first = service.reconcile_storage(tenant_id, 1).await.unwrap();
    assert_eq!(first.retry_later, 1);
    let row = upload_session::Entity::find_by_id(inconsistent.id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, UploadState::Completed.as_str());
    assert!(row.staging_deleted_at.is_none());
    assert!(row.last_error.as_deref().unwrap().contains("has no asset"));
    assert!(
        storage
            .objects
            .head(&object_store::path::Path::from(row.staging_key.as_str()))
            .await
            .is_ok()
    );
    let second = service.reconcile_storage(tenant_id, 1).await.unwrap();
    assert_eq!(second.staging_objects_deleted, 1);
    let row = upload_session::Entity::find_by_id(expired.id)
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, UploadState::Expired.as_str());
    assert!(row.staging_deleted_at.is_some());
    assert!(matches!(
        storage
            .objects
            .head(&object_store::path::Path::from(row.staging_key.as_str()))
            .await,
        Err(object_store::Error::NotFound { .. })
    ));
}

#[tokio::test]
async fn reconciliation_expires_upload_session_and_removes_staging_object() {
    let (database, storage, _directory) = test_runtime().await;
    let storage = storage.with_signer(Arc::new(TestSigner));
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let upload = png_upload(tenant_id);
    let prepared = service
        .prepare_upload_session(PrepareUploadSessionInput {
            tenant_id,
            actor_id: None,
            original_name: upload.original_name,
            content_type: upload.content_type,
            content_length: Some(upload.data.len() as u64),
            expires_in: Duration::from_secs(300),
            owner_module: None,
        })
        .await
        .expect("upload session should prepare");
    let session = upload_session::Entity::find_by_id(prepared.id)
        .one(&database)
        .await
        .expect("session should query")
        .expect("session should exist");
    storage
        .objects
        .put(
            &object_store::path::Path::from(session.staging_key.as_str()),
            upload.data.into(),
        )
        .await
        .expect("staging object should write");
    upload_session::Entity::update_many()
        .col_expr(
            upload_session::Column::State,
            sea_orm::sea_query::Expr::value(UploadState::Finalizing.as_str()),
        )
        .filter(upload_session::Column::Id.eq(prepared.id))
        .exec(&database)
        .await
        .unwrap();
    upload_session::Entity::update_many()
        .col_expr(
            upload_session::Column::ExpiresAt,
            sea_orm::sea_query::Expr::value(
                (chrono::Utc::now() - chrono::Duration::minutes(1)).fixed_offset(),
            ),
        )
        .filter(upload_session::Column::Id.eq(prepared.id))
        .exec(&database)
        .await
        .expect("session expiry should update");

    let report = service
        .reconcile_storage(tenant_id, 100)
        .await
        .expect("reconciliation should succeed");
    assert_eq!(report.upload_sessions_expired, 1);
    assert_eq!(report.staging_objects_deleted, 1);
    let expired = upload_session::Entity::find_by_id(prepared.id)
        .one(&database)
        .await
        .expect("expired session should query")
        .expect("expired session should remain");
    assert_eq!(expired.state, UploadState::Expired.as_str());
    assert!(expired.staging_deleted_at.is_some());
    assert!(matches!(
        service.complete_upload_session(tenant_id, prepared.id).await,
        Err(MediaError::UploadSessionExpired(id)) if id == prepared.id
    ));
    assert_eq!(
        asset::Entity::find()
            .filter(asset::Column::UploadSessionId.eq(prepared.id))
            .count(&database)
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn exact_translation_apply_checks_source_and_target_revisions_atomically() {
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database, storage);
    let media = service
        .upload(png_upload(tenant_id))
        .await
        .expect("media fixture should upload");
    let source = service
        .upsert_translation(
            tenant_id,
            media.id,
            UpsertTranslationInput {
                locale: "en".to_string(),
                title: Some("Hero".to_string()),
                alt_text: Some("Hero image".to_string()),
                caption: None,
            },
        )
        .await
        .expect("exact source should be created");
    assert_eq!(source.revision, 1);
    let resource_revision = service
        .translation_resource_revision(tenant_id, media.id)
        .await
        .expect("media resource revision should be available");

    let target_values = || {
        UpsertTranslationInput {
            locale: "fr".to_string(),
            title: Some("Héros".to_string()),
            alt_text: Some("Image du héros".to_string()),
            caption: None,
        }
        .normalize()
        .expect("target values should normalize")
    };
    let applied = service
        .apply_exact_translation(
            tenant_id,
            media.id,
            ApplyExactMediaTranslationInput {
                source_locale: rustok_api::TenantLocale::new("en").unwrap(),
                target: target_values(),
                expected_resource_revision: resource_revision.clone(),
                expected_source_revision: 1,
                expected_target_revision: None,
            },
        )
        .await
        .expect("first exact target should apply");
    assert_eq!(applied.revision, 1);

    let stale_target = service
        .apply_exact_translation(
            tenant_id,
            media.id,
            ApplyExactMediaTranslationInput {
                source_locale: rustok_api::TenantLocale::new("en").unwrap(),
                target: target_values(),
                expected_resource_revision: resource_revision.clone(),
                expected_source_revision: 1,
                expected_target_revision: None,
            },
        )
        .await
        .expect_err("missing target revision must fail after target creation");
    assert!(matches!(
        stale_target,
        MediaError::TranslationRevisionConflict { .. }
    ));

    let source = service
        .upsert_translation(
            tenant_id,
            media.id,
            UpsertTranslationInput {
                locale: "en".to_string(),
                title: Some("Updated hero".to_string()),
                alt_text: Some("Updated hero image".to_string()),
                caption: None,
            },
        )
        .await
        .expect("source edit should advance its revision");
    assert_eq!(source.revision, 2);

    let stale_source = service
        .apply_exact_translation(
            tenant_id,
            media.id,
            ApplyExactMediaTranslationInput {
                source_locale: rustok_api::TenantLocale::new("en").unwrap(),
                target: target_values(),
                expected_resource_revision: resource_revision.clone(),
                expected_source_revision: 1,
                expected_target_revision: Some(1),
            },
        )
        .await
        .expect_err("stale source revision must fail");
    assert!(matches!(
        stale_source,
        MediaError::TranslationRevisionConflict { .. }
    ));

    let reapplied = service
        .apply_exact_translation(
            tenant_id,
            media.id,
            ApplyExactMediaTranslationInput {
                source_locale: rustok_api::TenantLocale::new("en").unwrap(),
                target: target_values(),
                expected_resource_revision: resource_revision,
                expected_source_revision: 2,
                expected_target_revision: Some(1),
            },
        )
        .await
        .expect("current source and target revisions should apply");
    assert_eq!(reapplied.revision, 2);
}

#[tokio::test]
async fn translation_write_rolls_back_when_owner_change_record_cannot_persist() {
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage);
    let media = service
        .upload(png_upload(tenant_id))
        .await
        .expect("media fixture should upload");
    database
        .execute_unprepared("DROP TABLE media_translation_changes")
        .await
        .expect("change journal should be removable for the failure fixture");

    let error = service
        .upsert_translation(
            tenant_id,
            media.id,
            UpsertTranslationInput {
                locale: "en-US".to_string(),
                title: Some("Hero".to_string()),
                alt_text: None,
                caption: None,
            },
        )
        .await
        .expect_err("translation write must fail when the owner change record cannot persist");
    assert!(matches!(error, MediaError::Db(_)));
    assert!(
        media_translation::Entity::find()
            .filter(media_translation::Column::TenantId.eq(tenant_id))
            .all(&database)
            .await
            .expect("translation rows should query")
            .is_empty()
    );
}

#[tokio::test]
async fn translation_target_provider_applies_and_replays_one_exact_locale_patch() {
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = Arc::new(MediaService::new(database.clone(), storage));
    let media = service
        .upload(png_upload(tenant_id))
        .await
        .expect("media fixture should upload");
    service
        .upsert_translation(
            tenant_id,
            media.id,
            UpsertTranslationInput {
                locale: "en-US".to_string(),
                title: Some("Hero".to_string()),
                alt_text: Some("Hero image".to_string()),
                caption: None,
            },
        )
        .await
        .expect("exact source should be created");
    let provider = MediaTranslationTargetProvider::new(service.clone());
    let read_context = PortContext::new(
        tenant_id.to_string(),
        PortActor::system(),
        "en-US",
        "translation-read",
    )
    .with_deadline(Duration::from_secs(5));
    let source_change_page = provider
        .read_changes(
            read_context.clone(),
            TranslationTargetChangesRequest {
                after: None,
                limit: 10,
            },
        )
        .await
        .expect("direct Media translation writes should publish change evidence");
    assert_eq!(source_change_page.changes.len(), 1);
    let source_change_cursor = source_change_page
        .next_cursor
        .expect("direct Media translation change must return a checkpoint cursor");

    let page = provider
        .list_resources(
            read_context.clone(),
            ListTranslationResourcesRequest {
                source_locale: TenantLocale::new("en-US").unwrap(),
                target_locale: TenantLocale::new("fr").unwrap(),
                cursor: None,
                limit: 10,
            },
        )
        .await
        .expect("Media resources should be discoverable");
    assert_eq!(page.resources.len(), 1);
    let identity = page.resources[0].identity.clone();
    let snapshot = provider
        .read_resource(
            read_context.clone(),
            ReadTranslationResourceRequest {
                identity: identity.clone(),
                source_locale: TenantLocale::new("en-US").unwrap(),
                target_locale: TenantLocale::new("fr").unwrap(),
            },
        )
        .await
        .expect("exact Media source should be readable");
    let title = snapshot
        .fields
        .iter()
        .find(|field| field.descriptor.key.as_str() == "title")
        .expect("title field should be exposed");
    let patch = TranslationPatchRequest {
        identity,
        source_locale: snapshot.source_locale.clone(),
        target_locale: snapshot.target_locale.clone(),
        expected_resource_revision: snapshot.summary.resource_revision.clone(),
        expected_source_revision: snapshot.source_revision.clone(),
        expected_target_revision: snapshot.target_revision.clone(),
        fields: vec![TranslationFieldPatch {
            key: FieldKey::new("title").unwrap(),
            value: "Héros".to_string(),
            expected_source_hash: title.source_hash.clone(),
        }],
        proposal_id: "proposal-media-1".to_string(),
        approval_receipt_id: "approval-media-1".to_string(),
    };
    let validation = provider
        .validate_patch(read_context.clone(), patch.clone())
        .await
        .expect("Media patch validation should complete");
    assert!(validation.accepted);

    let apply_context = PortContext::new(
        tenant_id.to_string(),
        PortActor::system(),
        "en-US",
        "translation-apply",
    )
    .with_idempotency_key("media-translation-apply-1")
    .with_deadline(Duration::from_secs(5));
    let first_receipt = provider
        .apply_patch(apply_context.clone(), patch.clone())
        .await
        .expect("Media patch should apply");
    assert_eq!(first_receipt.target_revision.as_str(), "1");
    assert_eq!(
        first_receipt.applied_field_keys,
        vec![FieldKey::new("title").unwrap()]
    );
    let replay_receipt = provider
        .apply_patch(apply_context.clone(), patch.clone())
        .await
        .expect("same idempotency request should replay");
    assert_eq!(replay_receipt, first_receipt);
    let recovery_context = PortContext::new(
        tenant_id.to_string(),
        PortActor::user(Uuid::new_v4().to_string()),
        "en-US",
        "translation-apply-recovery",
    )
    .with_claim(Permission::new(Resource::Media, Action::Update).to_string())
    .with_role("manager")
    .with_idempotency_key("media-translation-apply-1")
    .with_deadline(Duration::from_secs(5));
    let recovered_receipt = provider
        .apply_patch(recovery_context, patch.clone())
        .await
        .expect("authorized recovery actor should reconcile the same owner mutation");
    assert_eq!(recovered_receipt, first_receipt);
    let mut conflicting_patch = patch;
    conflicting_patch.proposal_id = "proposal-media-2".to_string();
    let conflict = provider
        .apply_patch(apply_context, conflicting_patch)
        .await
        .expect_err("same idempotency key must reject a different request");
    assert_eq!(conflict.kind, PortErrorKind::Conflict);
    assert_eq!(conflict.code, "outbox.operation_receipt_conflict");
    let change_page = provider
        .read_changes(
            read_context.clone(),
            TranslationTargetChangesRequest {
                after: Some(source_change_cursor),
                limit: 10,
            },
        )
        .await
        .expect("Media translation changes should be readable");
    assert_eq!(change_page.changes.len(), 1);
    assert_eq!(change_page.changes[0].identity, page.resources[0].identity);
    assert_eq!(
        change_page.changes[0].resource_revision,
        first_receipt.resource_revision
    );
    let change_cursor = change_page
        .next_cursor
        .expect("non-empty change page must return a checkpoint cursor");
    let after_change = provider
        .read_changes(
            read_context.clone(),
            TranslationTargetChangesRequest {
                after: Some(change_cursor),
                limit: 10,
            },
        )
        .await
        .expect("Media change cursor should resume after the checkpoint");
    assert!(after_change.changes.is_empty());
    assert!(after_change.next_cursor.is_none());
    let foreign_tenant_page = provider
        .read_changes(
            PortContext::new(
                Uuid::new_v4().to_string(),
                PortActor::system(),
                "en-US",
                "translation-change-tenant-isolation",
            )
            .with_deadline(Duration::from_secs(5)),
            TranslationTargetChangesRequest {
                after: None,
                limit: 10,
            },
        )
        .await
        .expect("tenant-isolated Media change query should complete");
    assert!(foreign_tenant_page.changes.is_empty());
    assert!(foreign_tenant_page.next_cursor.is_none());

    let updated = provider
        .read_resource(
            read_context,
            ReadTranslationResourceRequest {
                identity: page.resources[0].identity.clone(),
                source_locale: TenantLocale::new("en-US").unwrap(),
                target_locale: TenantLocale::new("fr").unwrap(),
            },
        )
        .await
        .expect("applied target should be readable");
    assert_eq!(
        updated
            .fields
            .iter()
            .find(|field| field.descriptor.key.as_str() == "title")
            .and_then(|field| field.exact_target_value.as_deref()),
        Some("Héros")
    );
}

#[tokio::test]
async fn translation_target_progress_counts_only_exact_locale_values_and_source_eligible_assets() {
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = Arc::new(MediaService::new(database, storage));

    let first = service
        .upload(png_upload(tenant_id))
        .await
        .expect("first media fixture should upload");
    service
        .upsert_translation(
            tenant_id,
            first.id,
            UpsertTranslationInput {
                locale: "en-US".to_string(),
                title: Some("Hero".to_string()),
                alt_text: Some("Hero image".to_string()),
                caption: None,
            },
        )
        .await
        .expect("first exact source should be created");
    service
        .upsert_translation(
            tenant_id,
            first.id,
            UpsertTranslationInput {
                locale: "fr".to_string(),
                title: Some("Héros".to_string()),
                alt_text: None,
                caption: None,
            },
        )
        .await
        .expect("first exact target should be created");

    let second = service
        .upload(png_upload(tenant_id))
        .await
        .expect("second media fixture should upload");
    service
        .upsert_translation(
            tenant_id,
            second.id,
            UpsertTranslationInput {
                locale: "en-US".to_string(),
                title: None,
                alt_text: None,
                caption: Some("Source caption".to_string()),
            },
        )
        .await
        .expect("second exact source should be created");

    let target_only = service
        .upload(png_upload(tenant_id))
        .await
        .expect("target-only media fixture should upload");
    service
        .upsert_translation(
            tenant_id,
            target_only.id,
            UpsertTranslationInput {
                locale: "fr".to_string(),
                title: Some("Target without requested source".to_string()),
                alt_text: Some("Target-only alt text".to_string()),
                caption: Some("Target-only caption".to_string()),
            },
        )
        .await
        .expect("target-only exact locale should be created");

    let provider = MediaTranslationTargetProvider::new(service.clone());
    assert!(
        provider
            .descriptor()
            .capabilities
            .contains(&TranslationTargetCapability::AggregateProgress)
    );
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::system(),
        "en-US",
        "translation-progress",
    )
    .with_deadline(Duration::from_secs(5));
    let exact = provider
        .read_progress(
            context.clone(),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en-US").unwrap(),
                target_locale: TenantLocale::new("fr").unwrap(),
            },
        )
        .await
        .expect("exact Media progress should aggregate");
    assert_eq!(exact.resources, 2);
    assert_eq!(exact.required_units, 0);
    assert_eq!(exact.optional_units, 6);
    assert_eq!(exact.exact_optional_units, 1);
    assert_eq!(exact.complete_resources, 2);
    assert!(exact.owner_change_cursor.is_some());

    let fallback_candidate = provider
        .read_progress(
            context,
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en-US").unwrap(),
                target_locale: TenantLocale::new("fr-CA").unwrap(),
            },
        )
        .await
        .expect("fallback-candidate progress should aggregate");
    assert_eq!(fallback_candidate.resources, 2);
    assert_eq!(fallback_candidate.exact_optional_units, 0);

    let exact_cursor = exact
        .owner_change_cursor
        .clone()
        .expect("non-empty progress should expose the owner cursor");
    service
        .delete(tenant_id, first.id)
        .await
        .expect("deleting a translated asset should succeed");
    let after_delete = provider
        .read_progress(
            PortContext::new(
                tenant_id.to_string(),
                PortActor::system(),
                "en-US",
                "translation-progress-after-delete",
            )
            .with_deadline(Duration::from_secs(5)),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en-US").unwrap(),
                target_locale: TenantLocale::new("fr").unwrap(),
            },
        )
        .await
        .expect("progress after owner lifecycle change should aggregate");
    assert_eq!(after_delete.resources, 1);
    assert_eq!(after_delete.exact_optional_units, 0);
    assert_ne!(
        after_delete
            .owner_change_cursor
            .as_ref()
            .map(|cursor| cursor.as_str()),
        Some(exact_cursor.as_str())
    );
    let lifecycle_changes = provider
        .read_changes(
            PortContext::new(
                tenant_id.to_string(),
                PortActor::system(),
                "en-US",
                "translation-progress-delete-cursor",
            )
            .with_deadline(Duration::from_secs(5)),
            TranslationTargetChangesRequest {
                after: Some(exact_cursor),
                limit: 10,
            },
        )
        .await
        .expect("owner lifecycle changes should be cursor-readable");
    assert_eq!(lifecycle_changes.changes.len(), 2);
    assert!(lifecycle_changes.changes.iter().all(|change| {
        change.lifecycle == rustok_translation_targets::TranslationResourceLifecycle::Deleted
    }));

    let foreign_tenant = provider
        .read_progress(
            PortContext::new(
                Uuid::new_v4().to_string(),
                PortActor::system(),
                "en-US",
                "translation-progress-tenant-isolation",
            )
            .with_deadline(Duration::from_secs(5)),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en-US").unwrap(),
                target_locale: TenantLocale::new("fr").unwrap(),
            },
        )
        .await
        .expect("foreign tenant progress should aggregate");
    assert_eq!(foreign_tenant.resources, 0);
    assert_eq!(foreign_tenant.exact_optional_units, 0);
    assert!(foreign_tenant.owner_change_cursor.is_none());
}

#[tokio::test]
async fn module_scoped_media_isolation_and_purge_flow() {
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());

    let mut png_upload_blog = png_upload(tenant_id);
    png_upload_blog.owner_module = Some("blog".to_string());
    png_upload_blog.original_name = "blog-post-cover.png".to_string();
    let blog_asset = service
        .upload(png_upload_blog)
        .await
        .expect("blog upload should succeed");
    assert_eq!(blog_asset.owner_module, "blog");
    assert!(
        blog_asset
            .storage_path
            .contains(&format!("tenants/{tenant_id}/modules/blog/")),
        "blog asset path should contain tenant and blog module namespace, got: {}",
        blog_asset.storage_path
    );

    let mut png_upload_product = png_upload(tenant_id);
    png_upload_product.owner_module = Some("product".to_string());
    png_upload_product.original_name = "product-image.png".to_string();
    let product_asset = service
        .upload(png_upload_product)
        .await
        .expect("product upload should succeed");
    assert_eq!(product_asset.owner_module, "product");
    assert!(
        product_asset
            .storage_path
            .contains(&format!("tenants/{tenant_id}/modules/product/")),
        "product asset path should contain tenant and product module namespace, got: {}",
        product_asset.storage_path
    );

    let default_asset = service
        .upload(png_upload(tenant_id))
        .await
        .expect("default upload should succeed");
    assert_eq!(default_asset.owner_module, "general");
    assert!(
        default_asset
            .storage_path
            .contains(&format!("tenants/{tenant_id}/modules/general/")),
        "default asset path should contain tenant and general module namespace, got: {}",
        default_asset.storage_path
    );

    let (blog_items, blog_total) = service
        .list_by_module(tenant_id, "blog", 10, 0)
        .await
        .expect("list blog media should succeed");
    assert_eq!(blog_total, 1);
    assert_eq!(blog_items.len(), 1);
    assert_eq!(blog_items[0].id, blog_asset.id);

    let (product_items, product_total) = service
        .list_by_module(tenant_id, "product", 10, 0)
        .await
        .expect("list product media should succeed");
    assert_eq!(product_total, 1);
    assert_eq!(product_items.len(), 1);
    assert_eq!(product_items[0].id, product_asset.id);

    // Purge blog media completely
    let purged_count = service
        .purge_module_media(tenant_id, "blog")
        .await
        .expect("purge blog media should succeed");
    assert_eq!(purged_count, 1);

    // Verify blog media is gone
    let (blog_after, blog_after_total) = service
        .list_by_module(tenant_id, "blog", 10, 0)
        .await
        .expect("list blog media after purge should succeed");
    assert_eq!(blog_after_total, 0);
    assert!(blog_after.is_empty());

    // Verify product and general media remain unaffected
    let (product_after, product_after_total) = service
        .list_by_module(tenant_id, "product", 10, 0)
        .await
        .expect("list product media after blog purge should succeed");
    assert_eq!(product_after_total, 1);
    assert_eq!(product_after.len(), 1);
    assert_eq!(product_after[0].id, product_asset.id);

    let (general_after, general_after_total) = service
        .list_by_module(tenant_id, "general", 10, 0)
        .await
        .expect("list general media after blog purge should succeed");
    assert_eq!(general_after_total, 1);
    assert_eq!(general_after.len(), 1);
    assert_eq!(general_after[0].id, default_asset.id);
}

#[tokio::test]
async fn module_media_pages_use_stable_id_order_for_equal_timestamps() {
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage);
    let mut ids = Vec::new();
    for _ in 0..3 {
        let mut input = png_upload(tenant_id);
        input.owner_module = Some("blog".to_string());
        ids.push(service.upload(input).await.unwrap().id);
    }
    let timestamp = asset::Entity::find_by_id(ids[0])
        .one(&database)
        .await
        .unwrap()
        .unwrap()
        .created_at;
    asset::Entity::update_many()
        .col_expr(
            asset::Column::CreatedAt,
            sea_orm::sea_query::Expr::value(timestamp),
        )
        .filter(asset::Column::TenantId.eq(tenant_id))
        .exec(&database)
        .await
        .unwrap();
    ids.sort_unstable_by(|left, right| right.cmp(left));
    for (offset, expected) in ids.into_iter().enumerate() {
        let (items, total) = service
            .list_by_module(tenant_id, "blog", 1, offset as u64)
            .await
            .unwrap();
        assert_eq!(total, 3);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, expected);
    }
}

#[tokio::test]
async fn module_purge_pages_past_pending_deletion_and_retries_it_later() {
    let (database, storage, _directory) = test_runtime().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let service = MediaService::new(database.clone(), storage.clone());
    let mut ids = Vec::new();
    for _ in 0..101 {
        let item = service
            .upload(UploadInput {
                tenant_id,
                uploaded_by: None,
                original_name: "fixture.pdf".into(),
                content_type: "application/pdf".into(),
                data: Bytes::from_static(b"%PDF-1.7\n"),
                owner_module: Some("blog".into()),
            })
            .await
            .unwrap();
        ids.push(item.id);
    }
    ids.sort_unstable();
    let pending = ids[0];
    let row = blob::Entity::find()
        .filter(blob::Column::AssetId.eq(pending))
        .one(&database)
        .await
        .unwrap()
        .unwrap();
    let original_key = row.object_key.clone();
    let blob_id = row.id;
    // An invalid owner locator keeps the first tombstone pending without
    // failing delete admission. It must not prevent reaching the next page.
    blob::Entity::update_many()
        .col_expr(
            blob::Column::ObjectKey,
            sea_orm::sea_query::Expr::value("invalid-media-key"),
        )
        .filter(blob::Column::Id.eq(blob_id))
        .exec(&database)
        .await
        .unwrap();

    assert_eq!(
        service.purge_module_media(tenant_id, "blog").await.unwrap(),
        101
    );
    for id in ids {
        let row = asset::Entity::find_by_id(id)
            .one(&database)
            .await
            .unwrap()
            .unwrap();
        let expected = if id == pending {
            AssetState::DeletePending
        } else {
            AssetState::Deleted
        };
        assert_eq!(row.lifecycle_state, expected.as_str());
    }
    assert_eq!(
        service.purge_module_media(tenant_id, "blog").await.unwrap(),
        1
    );
    blob::Entity::update_many()
        .col_expr(
            blob::Column::ObjectKey,
            sea_orm::sea_query::Expr::value(original_key),
        )
        .filter(blob::Column::Id.eq(blob_id))
        .exec(&database)
        .await
        .unwrap();

    assert_eq!(
        service.purge_module_media(tenant_id, "blog").await.unwrap(),
        1
    );
    assert_eq!(
        service.purge_module_media(tenant_id, "blog").await.unwrap(),
        0
    );
}
