use std::{sync::Arc, time::Duration};

use bytes::Bytes;
use rustok_api::{PortActor, PortContext, PortErrorKind};
use rustok_media::{
    MediaAssetReadPort, MediaAssetReferenceAdmissionState, MediaAssetReferenceInput,
    MediaAssetWritePort, MediaPublicImageReadPort, MediaPublicImageService,
    MediaReconciliationRequest, MediaService, MediaUploadRequest, MediaUploadTransport,
    TAXONOMY_MEDIA_REFERENCE_READ, TAXONOMY_MEDIA_REFERENCE_RELEASE,
    TAXONOMY_MEDIA_REFERENCE_RETAIN, UploadInput, UpsertTranslationInput, migrations,
};
use rustok_media_ports::grpc::{
    GrpcMediaProvider, GrpcMediaPublicImageConnectionConfig, MediaGrpcOperation, MediaGrpcService,
    TrustedMediaAuthority, proto::media_service_server::MediaServiceServer,
};
use rustok_outbox_storage::migration::prepare_owner_operation_receipt_schema;
use rustok_storage::{LocalStorageConfig, StorageRuntime};
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::SchemaManager;
use tokio::sync::oneshot;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::{Endpoint, Server};
use uuid::Uuid;

async fn test_service() -> (
    Arc<MediaService>,
    Arc<MediaPublicImageService>,
    DatabaseConnection,
    tempfile::TempDir,
) {
    let database = Database::connect("sqlite::memory:")
        .await
        .expect("SQLite test database should connect");
    database
        .execute_unprepared("CREATE TABLE tenants (id TEXT PRIMARY KEY NOT NULL)")
        .await
        .expect("tenant fixture table should be created");
    database
        .execute_unprepared("CREATE TABLE users (id TEXT PRIMARY KEY NOT NULL)")
        .await
        .expect("user fixture table should be created");
    let manager = SchemaManager::new(&database);
    prepare_owner_operation_receipt_schema(&manager)
        .await
        .expect("Media command receipts should initialize");
    assert!(!manager.has_table("sys_events").await.unwrap());
    for migration in migrations::migrations() {
        migration
            .up(&manager)
            .await
            .expect("Media migration should apply to SQLite");
    }

    let directory = tempfile::tempdir().expect("temporary object directory should be created");
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.path().display().to_string(),
        base_url: String::new(),
        fsync: false,
    })
    .expect("local object store should initialize without a direct public URL");

    (
        Arc::new(MediaService::new(database.clone(), storage.clone())),
        Arc::new(MediaPublicImageService::new(database.clone(), storage)),
        database,
        directory,
    )
}

async fn seed_tenant(database: &DatabaseConnection, tenant_id: Uuid) {
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenants (id) VALUES (?)",
            [tenant_id.into()],
        ))
        .await
        .expect("tenant fixture should be inserted");
}

fn read_context(tenant_id: Uuid) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::service("media-conformance"),
        "en",
        Uuid::new_v4().to_string(),
    )
    .with_deadline(Duration::from_secs(5))
}

fn write_context(tenant_id: Uuid, operation: &str) -> PortContext {
    read_context(tenant_id).with_idempotency_key(format!("{operation}-{}", Uuid::new_v4()))
}

fn png_upload(tenant_id: Uuid, name: &str) -> UploadInput {
    let image = image::DynamicImage::ImageRgba8(image::ImageBuffer::from_pixel(
        8,
        4,
        image::Rgba([20, 40, 60, 255]),
    ));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("PNG fixture should encode");
    UploadInput {
        tenant_id,
        uploaded_by: None,
        original_name: name.to_string(),
        content_type: "image/png".to_string(),
        data: Bytes::from(bytes.into_inner()),
        owner_module: None,
    }
}

async fn exercise_provider(
    read: &dyn MediaAssetReadPort,
    public_images: &dyn MediaPublicImageReadPort,
    write: &dyn MediaAssetWritePort,
    tenant_id: Uuid,
    asset_id: Uuid,
) {
    let item = read
        .get_asset(read_context(tenant_id), asset_id)
        .await
        .expect("get_asset should preserve the owner DTO");
    assert_eq!(item.id, asset_id);
    assert_eq!(item.tenant_id, tenant_id);
    assert_eq!(item.mime_type, "image/png");

    let (items, total) = read
        .list_assets(read_context(tenant_id), 100, 0)
        .await
        .expect("list_assets should succeed");
    assert!(total >= 1);
    assert!(items.iter().any(|candidate| candidate.id == asset_id));

    let admission = read
        .get_asset_reference_admission(read_context(tenant_id), asset_id)
        .await
        .expect("get_asset_reference_admission should preserve the lifecycle admission contract");
    assert_eq!(admission.media_id, asset_id);
    assert_eq!(admission.tenant_id, tenant_id);
    assert_eq!(admission.state, MediaAssetReferenceAdmissionState::Admitted);

    let reference_page = read
        .list_asset_references(
            read_context(tenant_id),
            rustok_media::MediaAssetReferenceListRequest {
                owner_module: "conformance".to_string(),
                after_reference_id: None,
                limit: 25,
            },
        )
        .await
        .expect("list_asset_references should expose a bounded owner-reference page");
    assert!(reference_page.references.is_empty());
    assert!(!reference_page.has_more);

    let descriptor = read
        .get_image_descriptor(
            read_context(tenant_id),
            asset_id,
            Some("  Product hero  ".to_string()),
        )
        .await
        .expect("get_image_descriptor should succeed")
        .expect("PNG should expose an image descriptor");
    assert_eq!(descriptor.alt.as_deref(), Some("Product hero"));
    assert_eq!(
        (descriptor.width, descriptor.height),
        (item.width, item.height)
    );
    assert_eq!(descriptor.url, item.public_url);
    assert_ne!(item.public_url, item.storage_path);

    let public_asset = public_images
        .get_public_image_asset(
            read_context(tenant_id),
            asset_id,
            Some("  Public profile image  ".to_string()),
        )
        .await
        .expect("public image selection should cross the provider boundary");
    assert_eq!(public_asset.asset.id, item.id);
    assert_eq!(public_asset.asset.tenant_id, tenant_id);
    let public_descriptor = public_asset
        .descriptor
        .expect("storage-relative image should receive an owner capability URL");
    assert_eq!(
        public_descriptor.alt.as_deref(),
        Some("Public profile image")
    );
    assert_eq!(
        (public_descriptor.width, public_descriptor.height),
        (item.width, item.height)
    );
    assert!(
        public_descriptor
            .url
            .starts_with(&format!("/api/media/public/images/{asset_id}/"))
    );
    assert_ne!(public_descriptor.url, item.storage_path);

    assert!(
        read.get_translations(read_context(tenant_id), asset_id)
            .await
            .expect("initial translations should load")
            .is_empty()
    );
    let translation = write
        .upsert_translation(
            write_context(tenant_id, "translation"),
            asset_id,
            UpsertTranslationInput {
                locale: "EN_us".to_string(),
                title: Some(" Hero ".to_string()),
                alt_text: Some(" Accessible hero ".to_string()),
                caption: None,
            },
        )
        .await
        .expect("upsert_translation should preserve normalization");
    assert_eq!(translation.locale, "en-US");
    assert_eq!(translation.revision, 1);
    assert_eq!(translation.title.as_deref(), Some("Hero"));
    let replay_context = read_context(tenant_id)
        .with_idempotency_key(format!("translation-replay-{}", Uuid::new_v4()));
    let replay_input = UpsertTranslationInput {
        locale: "en-us".to_string(),
        title: Some("Replay-safe hero".to_string()),
        alt_text: None,
        caption: None,
    };
    let first = write
        .upsert_translation(replay_context.clone(), asset_id, replay_input.clone())
        .await
        .expect("first receipted translation should succeed");
    let replay = write
        .upsert_translation(replay_context, asset_id, replay_input)
        .await
        .expect("same idempotency key should replay its response");
    assert_eq!(replay, first);
    assert_eq!(first.revision, 2);
    assert_eq!(
        read.get_translations(read_context(tenant_id), asset_id)
            .await
            .expect("translations should load")
            .len(),
        1
    );

    // The same control-plane validation applies to embedded and gRPC callers
    // even when the selected backend is the owner-streaming transport.
    for (content_type, owner_module, expected_code) in [
        ("text/html", None, "media.unsupported_mime_type"),
        ("image/svg+xml", None, "media.unsupported_mime_type"),
        ("image/png", Some("../forum"), "media.invalid_owner_module"),
    ] {
        let error = write
            .prepare_upload(
                write_context(tenant_id, "invalid-prepare"),
                MediaUploadRequest {
                    original_name: "next.png".to_string(),
                    content_type: content_type.to_string(),
                    content_length: Some(128),
                    owner_module: owner_module.map(str::to_string),
                },
            )
            .await
            .expect_err("invalid upload metadata must fail before transport selection");
        assert_eq!(error.kind, PortErrorKind::Validation);
        assert_eq!(error.code, expected_code);
        assert!(!error.retryable);
    }

    let upload_target = write
        .prepare_upload(
            write_context(tenant_id, "prepare"),
            MediaUploadRequest {
                original_name: "next.png".to_string(),
                content_type: "image/png".to_string(),
                content_length: Some(128),
                owner_module: None,
            },
        )
        .await
        .expect("Local provider should return its owner streaming endpoint");
    assert_eq!(
        upload_target.transport,
        MediaUploadTransport::OwnerStreamingRest
    );
    assert!(upload_target.session_id.is_none());

    let missing_session = write
        .complete_upload(write_context(tenant_id, "complete"), Uuid::new_v4())
        .await
        .expect_err("unknown upload session should retain typed not-found semantics");
    assert_eq!(missing_session.kind, PortErrorKind::NotFound);
    assert_eq!(missing_session.code, "media.not_found");

    write
        .reconcile_storage(
            write_context(tenant_id, "reconcile"),
            MediaReconciliationRequest { limit: 100 },
        )
        .await
        .expect("reconcile_storage should preserve its report contract");

    let missing_deadline = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("media-conformance"),
        "en",
        Uuid::new_v4().to_string(),
    );
    let policy_error = read
        .get_asset(missing_deadline.clone(), asset_id)
        .await
        .expect_err("deadline policy should cross the provider boundary");
    assert_eq!(policy_error.kind, PortErrorKind::Timeout);
    assert_eq!(policy_error.code, "port.deadline_required");
    let public_policy_error = public_images
        .get_public_image_asset(missing_deadline, asset_id, None)
        .await
        .expect_err("public image deadline policy should cross the provider boundary");
    assert_eq!(public_policy_error.kind, PortErrorKind::Timeout);
    assert_eq!(public_policy_error.code, "port.deadline_required");

    let reference = MediaAssetReferenceInput {
        owner_module: "conformance".to_string(),
        reference_id: Uuid::new_v4(),
    };
    let retain_context = write_context(tenant_id, "retain-reference");
    let retained = write
        .retain_asset_reference(retain_context.clone(), asset_id, reference.clone())
        .await
        .expect("retain_asset_reference should persist a durable owner hold");
    let retained_replay = write
        .retain_asset_reference(retain_context, asset_id, reference.clone())
        .await
        .expect("same retain idempotency key should replay the original hold");
    assert_eq!(retained_replay, retained);

    let reference_page_after_retain = read
        .list_asset_references(
            read_context(tenant_id),
            rustok_media::MediaAssetReferenceListRequest {
                owner_module: "conformance".to_string(),
                after_reference_id: None,
                limit: 1,
            },
        )
        .await
        .expect("list_asset_references should expose retained owner holds");
    assert_eq!(reference_page_after_retain.references.len(), 1);
    assert_eq!(
        reference_page_after_retain.references[0].reference_id,
        retained.reference_id
    );
    assert_eq!(reference_page_after_retain.references[0].media_id, asset_id);
    assert!(!reference_page_after_retain.has_more);

    let empty_after_cursor = read
        .list_asset_references(
            read_context(tenant_id),
            rustok_media::MediaAssetReferenceListRequest {
                owner_module: "conformance".to_string(),
                after_reference_id: Some(retained.reference_id),
                limit: 25,
            },
        )
        .await
        .expect("reference keyset cursor should advance strictly");
    assert!(empty_after_cursor.references.is_empty());
    assert!(!empty_after_cursor.has_more);

    let lookup = read
        .lookup_asset_references(
            read_context(tenant_id),
            rustok_media::MediaAssetReferenceLookupRequest {
                owner_module: "conformance".to_string(),
                reference_ids: vec![retained.reference_id],
            },
        )
        .await
        .expect("exact owner reference lookup should return retained hold");
    assert_eq!(lookup.references.len(), 1);
    assert_eq!(lookup.references[0], retained);

    let foreign_owner_lookup = read
        .lookup_asset_references(
            read_context(tenant_id),
            rustok_media::MediaAssetReferenceLookupRequest {
                owner_module: "other-module".to_string(),
                reference_ids: vec![retained.reference_id],
            },
        )
        .await
        .expect("foreign owner lookup should be an empty result");
    assert!(foreign_owner_lookup.references.is_empty());

    let unknown_lookup = read
        .lookup_asset_references(
            read_context(tenant_id),
            rustok_media::MediaAssetReferenceLookupRequest {
                owner_module: "conformance".to_string(),
                reference_ids: vec![Uuid::new_v4()],
            },
        )
        .await
        .expect("unknown reference lookup should remain successful");
    assert!(unknown_lookup.references.is_empty());

    let delete_while_retained = write
        .delete_asset(write_context(tenant_id, "delete-retained"), asset_id)
        .await
        .expect_err("retained media must reject deletion");
    assert_eq!(delete_while_retained.kind, PortErrorKind::Conflict);
    assert_eq!(delete_while_retained.code, "media.asset_referenced");

    write
        .release_asset_reference(
            write_context(tenant_id, "release-reference"),
            asset_id,
            reference.clone(),
        )
        .await
        .expect("release_asset_reference should remove the durable owner hold");
    write
        .release_asset_reference(
            write_context(tenant_id, "release-reference-repeat"),
            asset_id,
            reference,
        )
        .await
        .expect("releasing an already absent reference should remain idempotent");

    write
        .delete_asset(write_context(tenant_id, "delete"), asset_id)
        .await
        .expect("delete_asset should complete through reconciliation");
    let deleted = read
        .get_asset(read_context(tenant_id), asset_id)
        .await
        .expect_err("deleted asset should retain typed not-found semantics");
    assert_eq!(deleted.kind, PortErrorKind::NotFound);
    assert_eq!(deleted.code, "media.not_found");
    let deleted_public = public_images
        .get_public_image_asset(read_context(tenant_id), asset_id, None)
        .await
        .expect_err("deleted public image should retain typed not-found semantics");
    assert_eq!(deleted_public.kind, PortErrorKind::NotFound);
    assert_eq!(deleted_public.code, "media.public_image_not_found");
}

#[tokio::test]
async fn retain_reference_rolls_back_if_receipt_completion_fails() {
    let (service, _, database, _directory) = test_service().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let asset = service
        .upload(png_upload(tenant_id, "receipt-rollback.png"))
        .await
        .expect("asset should upload");
    database
        .execute_unprepared(
            "CREATE TRIGGER reject_completed_receipt BEFORE UPDATE ON owner_operation_receipts \
             WHEN NEW.status = 'completed' BEGIN SELECT RAISE(ABORT, 'receipt failed'); END",
        )
        .await
        .expect("failure injection trigger should be installed");

    let request = MediaAssetReferenceInput {
        owner_module: "conformance".to_string(),
        reference_id: Uuid::new_v4(),
    };
    let context = write_context(tenant_id, "retain-rollback");
    let port: &dyn MediaAssetWritePort = service.as_ref();
    let error = port
        .retain_asset_reference(context.clone(), asset.id, request.clone())
        .await
        .expect_err("completion failure must reject the retain");
    assert!(error.retryable);

    let read: &dyn MediaAssetReadPort = service.as_ref();
    let page = read
        .list_asset_references(
            read_context(tenant_id),
            rustok_media::MediaAssetReferenceListRequest {
                owner_module: request.owner_module.clone(),
                after_reference_id: None,
                limit: 10,
            },
        )
        .await
        .expect("owner references should be readable after rollback");
    assert!(page.references.is_empty());

    database
        .execute_unprepared("DROP TRIGGER reject_completed_receipt")
        .await
        .expect("failure injection trigger should be removed");
    let retained = port
        .retain_asset_reference(context.clone(), asset.id, request.clone())
        .await
        .expect("the same key should retry after rollback");
    let replayed = port
        .retain_asset_reference(context, asset.id, request)
        .await
        .expect("the successful retry should be replayed");
    assert_eq!(replayed, retained);
}

#[tokio::test]
async fn lifecycle_receipt_completion_failure_allows_immediate_delete_retry() {
    let (service, _, database, _directory) = test_service().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;
    let asset = service
        .upload(png_upload(tenant_id, "lifecycle-receipt.png"))
        .await
        .unwrap();
    database
        .execute_unprepared(
            "CREATE TRIGGER reject_lifecycle_receipt BEFORE UPDATE ON owner_operation_receipts \
             WHEN NEW.status = 'completed' BEGIN SELECT RAISE(ABORT, 'receipt failed'); END",
        )
        .await
        .unwrap();

    let port: &dyn MediaAssetWritePort = service.as_ref();
    let context = write_context(tenant_id, "delete-receipt-retry");
    let error = port
        .delete_asset(context.clone(), asset.id)
        .await
        .expect_err("failed receipt completion must return an error");
    assert!(error.retryable);
    assert!(matches!(
        service.get(tenant_id, asset.id).await,
        Err(rustok_media::MediaError::NotFound(_))
    ));

    database
        .execute_unprepared("DROP TRIGGER reject_lifecycle_receipt")
        .await
        .unwrap();
    port.delete_asset(context.clone(), asset.id)
        .await
        .expect("same key should retry immediately against the durable deletion");
    port.delete_asset(context, asset.id)
        .await
        .expect("successful retry should be replayed");
}

#[tokio::test]
async fn embedded_taxonomy_reference_grants_are_operation_specific_and_checked_before_replay() {
    let (service, _, database, _directory) = test_service().await;
    let tenant = Uuid::new_v4();
    seed_tenant(&database, tenant).await;
    let asset = service
        .upload(png_upload(tenant, "taxonomy.png"))
        .await
        .unwrap();
    let read: &dyn MediaAssetReadPort = service.as_ref();
    let write: &dyn MediaAssetWritePort = service.as_ref();
    let input = MediaAssetReferenceInput {
        owner_module: " TAXONOMY ".to_owned(),
        reference_id: Uuid::new_v4(),
    };
    let context = write_context(tenant, "taxonomy-retain");
    assert_eq!(
        write
            .retain_asset_reference(context.clone(), asset.id, input.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    let retained = write
        .retain_asset_reference(
            context.clone().with_claim(TAXONOMY_MEDIA_REFERENCE_RETAIN),
            asset.id,
            input.clone(),
        )
        .await
        .unwrap();
    assert_eq!(retained.owner_module, "taxonomy");
    assert_eq!(
        write
            .retain_asset_reference(context, asset.id, input.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    let lookup = rustok_media::MediaAssetReferenceLookupRequest {
        owner_module: input.owner_module.clone(),
        reference_ids: vec![input.reference_id],
    };
    assert_eq!(
        read.lookup_asset_references(read_context(tenant), lookup.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    assert_eq!(
        read.lookup_asset_references(
            read_context(tenant).with_claim(TAXONOMY_MEDIA_REFERENCE_READ),
            lookup.clone()
        )
        .await
        .unwrap()
        .references,
        vec![retained]
    );
    let release = write_context(tenant, "taxonomy-release");
    assert_eq!(
        write
            .release_asset_reference(
                release.clone().with_claim(TAXONOMY_MEDIA_REFERENCE_RETAIN),
                asset.id,
                input.clone()
            )
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    let mut user = release.clone().with_claim(TAXONOMY_MEDIA_REFERENCE_RELEASE);
    user.actor = PortActor::user(Uuid::new_v4().to_string());
    assert_eq!(
        write
            .release_asset_reference(user, asset.id, input.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    let granted = release.clone().with_claim(TAXONOMY_MEDIA_REFERENCE_RELEASE);
    write
        .release_asset_reference(granted.clone(), asset.id, input.clone())
        .await
        .unwrap();
    write
        .release_asset_reference(granted, asset.id, input.clone())
        .await
        .unwrap();
    assert_eq!(
        write
            .release_asset_reference(release, asset.id, input)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    assert!(
        read.lookup_asset_references(
            read_context(tenant).with_claim(TAXONOMY_MEDIA_REFERENCE_READ),
            lookup
        )
        .await
        .unwrap()
        .references
        .is_empty()
    );
}

#[tokio::test]
async fn embedded_and_loopback_grpc_providers_pass_the_same_port_suite() {
    let (service, public_images, database, _directory) = test_service().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant(&database, tenant_id).await;

    let embedded_asset = service
        .upload(png_upload(tenant_id, "embedded.png"))
        .await
        .expect("embedded asset should upload");
    exercise_provider(
        service.as_ref(),
        public_images.as_ref(),
        service.as_ref(),
        tenant_id,
        embedded_asset.id,
    )
    .await;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("loopback listener should bind");
    let address = listener
        .local_addr()
        .expect("listener address should exist");
    let incoming = TcpListenerStream::new(listener);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let authority = TrustedMediaAuthority::new(
        tenant_id.to_string(),
        PortActor::service("media-conformance"),
    )
    .allow_operations([
        MediaGrpcOperation::GetAsset,
        MediaGrpcOperation::GetAssetReferenceAdmission,
        MediaGrpcOperation::ListAssetReferences,
        MediaGrpcOperation::LookupAssetReferences,
        MediaGrpcOperation::ListAssets,
        MediaGrpcOperation::GetImageDescriptor,
        MediaGrpcOperation::GetPublicImageAsset,
        MediaGrpcOperation::GetTranslations,
        MediaGrpcOperation::PrepareUpload,
        MediaGrpcOperation::CompleteUpload,
        MediaGrpcOperation::DeleteAsset,
        MediaGrpcOperation::RetainAssetReference,
        MediaGrpcOperation::ReleaseAssetReference,
        MediaGrpcOperation::UpsertTranslation,
        MediaGrpcOperation::ReconcileStorage,
    ]);
    let server_service = MediaServiceServer::with_interceptor(
        MediaGrpcService::new(service.clone()).with_public_image_provider(public_images.clone()),
        move |mut request: tonic::Request<()>| {
            request.extensions_mut().insert(authority.clone());
            Ok(request)
        },
    );
    let server = tokio::spawn(async move {
        Server::builder()
            .add_service(server_service)
            .serve_with_incoming_shutdown(incoming, async {
                drop(shutdown_rx.await);
            })
            .await
            .expect("loopback gRPC server should run");
    });
    let remote = GrpcMediaProvider::connect(
        Endpoint::from_shared(format!("http://{address}"))
            .expect("loopback endpoint should parse")
            .connect_timeout(Duration::from_secs(5)),
    )
    .await
    .expect("loopback gRPC client should connect");

    let remote_asset = service
        .upload(png_upload(tenant_id, "remote.png"))
        .await
        .expect("remote asset should upload through the Media-owned binary path");
    let forged =
        write_context(tenant_id, "taxonomy-spoof").with_claim(TAXONOMY_MEDIA_REFERENCE_RETAIN);
    let denied = remote
        .retain_asset_reference(
            forged,
            remote_asset.id,
            MediaAssetReferenceInput {
                owner_module: "Taxonomy".into(),
                reference_id: Uuid::new_v4(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(denied.kind, PortErrorKind::Forbidden);
    exercise_provider(&remote, &remote, &remote, tenant_id, remote_asset.id).await;

    let rebased_source_asset = service
        .upload(png_upload(tenant_id, "rebased.png"))
        .await
        .expect("rebased asset should upload through the Media-owned binary path");

    let public_remote = GrpcMediaPublicImageConnectionConfig::new(format!("http://{address}"))
        .allow_insecure_loopback(true)
        .with_public_origin(Some("https://cdn.example.com".to_string()))
        .connect()
        .await
        .expect("public image client with origin rebase should connect to loopback");

    let rebased_asset = public_remote
        .get_public_image_asset(
            read_context(tenant_id),
            rebased_source_asset.id,
            Some("Rebased public".to_string()),
        )
        .await
        .expect("rebased public image fetch should succeed over loopback gRPC");
    let rebased_descriptor = rebased_asset
        .descriptor
        .expect("image descriptor should be present");
    assert!(
        rebased_descriptor
            .url
            .starts_with("https://cdn.example.com/api/media/public/images/"),
        "URL was not properly rebased to public origin: {}",
        rebased_descriptor.url
    );

    shutdown_tx
        .send(())
        .expect("loopback server should receive shutdown");
    server.await.expect("loopback server task should stop");
}

#[tokio::test]
async fn taxonomy_release_fences_delayed_retain_even_when_the_hold_was_absent() {
    let (service, _, database, _directory) = test_service().await;
    let tenant = Uuid::new_v4();
    seed_tenant(&database, tenant).await;
    let asset = service
        .upload(png_upload(tenant, "retired.png"))
        .await
        .unwrap();
    let other = service
        .upload(png_upload(tenant, "other.png"))
        .await
        .unwrap();
    let write: &dyn MediaAssetWritePort = service.as_ref();
    let read: &dyn MediaAssetReadPort = service.as_ref();
    for initially_retained in [false, true] {
        let input = MediaAssetReferenceInput {
            owner_module: "taxonomy".into(),
            reference_id: Uuid::new_v4(),
        };
        let first =
            write_context(tenant, "first-retain").with_claim(TAXONOMY_MEDIA_REFERENCE_RETAIN);
        if initially_retained {
            write
                .retain_asset_reference(first.clone(), asset.id, input.clone())
                .await
                .unwrap();
        }
        let release = write_context(tenant, "retire").with_claim(TAXONOMY_MEDIA_REFERENCE_RELEASE);
        write
            .release_asset_reference(release.clone(), asset.id, input.clone())
            .await
            .unwrap();
        write
            .release_asset_reference(release, asset.id, input.clone())
            .await
            .unwrap();
        let fresh =
            write_context(tenant, "delayed-retain").with_claim(TAXONOMY_MEDIA_REFERENCE_RETAIN);
        assert_eq!(
            write
                .retain_asset_reference(fresh.clone(), asset.id, input.clone())
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Conflict
        );
        assert_eq!(
            write
                .retain_asset_reference(
                    write_context(tenant, "rebind").with_claim(TAXONOMY_MEDIA_REFERENCE_RETAIN),
                    other.id,
                    input.clone(),
                )
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Conflict
        );
        if initially_retained {
            // Receipt replay may return historical success, but cannot recreate a hold.
            write
                .retain_asset_reference(first, asset.id, input.clone())
                .await
                .unwrap();
        }
        let lookup = rustok_media::MediaAssetReferenceLookupRequest {
            owner_module: "taxonomy".into(),
            reference_ids: vec![input.reference_id],
        };
        assert!(
            read.lookup_asset_references(
                read_context(tenant).with_claim(TAXONOMY_MEDIA_REFERENCE_READ),
                lookup,
            )
            .await
            .unwrap()
            .references
            .is_empty()
        );
    }
}
