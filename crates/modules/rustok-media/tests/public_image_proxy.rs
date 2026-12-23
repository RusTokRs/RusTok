use std::time::Duration;

use bytes::Bytes;
use rustok_api::{PortActor, PortContext, PortErrorKind};
use rustok_media::{
    MediaAdminPort, MediaPublicImageReadPort, MediaPublicImageService, MediaService, UploadInput,
    migrations,
};
use rustok_media_ports::MediaOwnReadyImageReadPort;
use rustok_storage::{LocalStorageConfig, StorageRuntime};
use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

async fn setup() -> (
    sea_orm::DatabaseConnection,
    StorageRuntime,
    tempfile::TempDir,
    Uuid,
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
    for migration in migrations::migrations() {
        migration
            .up(&manager)
            .await
            .expect("Media migration should apply to SQLite");
    }

    let tenant_id = Uuid::new_v4();
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenants (id) VALUES (?)",
            [tenant_id.into()],
        ))
        .await
        .expect("tenant fixture should be inserted");

    let directory = tempfile::tempdir().expect("temporary object directory should be created");
    let storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.path().display().to_string(),
        base_url: String::new(),
        fsync: false,
    })
    .expect("local object store should initialize without a public base URL");

    (database, storage, directory, tenant_id)
}

fn png_bytes() -> Bytes {
    let image = image::DynamicImage::ImageRgba8(image::ImageBuffer::from_pixel(
        24,
        12,
        image::Rgba([10, 20, 30, 255]),
    ));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("PNG fixture should encode");
    Bytes::from(bytes.into_inner())
}

fn context(tenant_id: Uuid) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::service("media-public-image-test"),
        "en",
        "media-public-image-test-correlation",
    )
    .with_deadline(Duration::from_secs(2))
}

#[tokio::test]
async fn profile_image_upload_is_bounded_image_only_and_attributed() {
    let (database, storage, _directory, tenant_id) = setup().await;
    let owner = Uuid::new_v4();
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO users (id) VALUES (?)",
            [owner.into()],
        ))
        .await
        .unwrap();
    let service = MediaService::new(database, storage);

    assert!(matches!(
        service
            .upload_profile_image(
                tenant_id,
                owner,
                "large.png".into(),
                "image/png".into(),
                Bytes::from(vec![0; rustok_media::PROFILE_IMAGE_MAX_BYTES as usize + 1])
            )
            .await,
        Err(rustok_media::MediaError::FileTooLarge { .. })
    ));
    assert!(matches!(
        service
            .upload_profile_image(
                tenant_id,
                owner,
                "document.pdf".into(),
                "application/pdf".into(),
                Bytes::from_static(b"%PDF-1.7\n")
            )
            .await,
        Err(rustok_media::MediaError::UnsupportedMimeType(_))
    ));
    assert!(matches!(
        service
            .upload_profile_image(
                tenant_id,
                owner,
                "spoof.png".into(),
                "image/png".into(),
                Bytes::from_static(b"%PDF-1.7\n")
            )
            .await,
        Err(rustok_media::MediaError::InvalidMediaContent { .. })
    ));
    assert!(
        service
            .list_own_ready_images(tenant_id, owner)
            .await
            .unwrap()
            .is_empty()
    );
    let receipt = service
        .upload_profile_image(
            tenant_id,
            owner,
            "actual.png".into(),
            "image/png".into(),
            png_bytes(),
        )
        .await
        .unwrap();
    let item = service
        .get_own_ready_image(tenant_id, owner, receipt.id)
        .await
        .unwrap();
    assert_eq!(item.owner_module, "profiles");
    assert_eq!(item.uploaded_by, Some(owner));
    assert_eq!(receipt.original_name, item.original_name);
}

#[tokio::test]
async fn forum_image_upload_is_selectable_by_its_uploader_only() {
    let (database, storage, _directory, tenant_id) = setup().await;
    let owner = Uuid::new_v4();
    let other = Uuid::new_v4();
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO users (id) VALUES (?), (?)",
            [owner.into(), other.into()],
        ))
        .await
        .unwrap();
    let media = MediaService::new(database.clone(), storage.clone());
    // The Forum storefront uses the existing multipart Media owner command
    // with module=forum, then re-reads its author-scoped ready-image choices.
    let item = media
        .upload(UploadInput {
            tenant_id,
            owner_module: Some("forum".into()),
            uploaded_by: Some(owner),
            original_name: "topic-cover.png".into(),
            content_type: "image/png".into(),
            data: png_bytes(),
        })
        .await
        .unwrap();
    assert_eq!(item.owner_module, "forum");
    assert_eq!(item.uploaded_by, Some(owner));

    let port: &dyn MediaOwnReadyImageReadPort = &media;
    let actor_context = |actor: Uuid| {
        PortContext::new(
            tenant_id.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "forum-cover-upload",
        )
        .with_deadline(Duration::from_secs(2))
    };
    let choices = port
        .list_own_ready_images(actor_context(owner))
        .await
        .unwrap();
    assert_eq!(choices.len(), 1);
    assert_eq!(choices[0].id, item.id);
    assert_eq!(choices[0].original_name, "topic-cover.png");
    assert_eq!(
        port.get_own_ready_image(actor_context(owner), item.id)
            .await
            .unwrap()
            .id,
        item.id
    );
    assert!(
        port.list_own_ready_images(actor_context(other))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        port.get_own_ready_image(actor_context(other), item.id)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound
    );

    let public_images = MediaPublicImageService::new(database, storage);
    let public = MediaPublicImageReadPort::get_public_image_asset(
        &public_images,
        context(tenant_id),
        item.id,
        None,
    )
    .await
    .unwrap();
    let descriptor = public
        .descriptor
        .expect("ready Forum image has a public descriptor");
    assert_eq!(public.asset.id, item.id);
    assert_eq!(descriptor.mime_type.as_deref(), Some("image/png"));
    assert!(
        descriptor
            .url
            .starts_with(&format!("/api/media/public/images/{}/", item.id))
    );
    assert_ne!(descriptor.url, item.storage_path);
}

#[tokio::test]
async fn non_image_without_public_base_has_no_public_url() {
    let (database, storage, _directory, tenant_id) = setup().await;
    let item = MediaService::new(database, storage)
        .upload(UploadInput {
            tenant_id,
            uploaded_by: None,
            original_name: "document.pdf".to_string(),
            content_type: "application/pdf".to_string(),
            data: Bytes::from_static(b"%PDF-1.7\n"),
            owner_module: None,
        })
        .await
        .expect("PDF upload should succeed");

    assert!(item.public_url.is_empty());
    assert_ne!(item.public_url, item.storage_path);
}

#[tokio::test]
async fn invalid_checksum_does_not_mint_a_capability_and_non_image_has_no_descriptor() {
    let (database, storage, directory, tenant_id) = setup().await;
    let service = MediaService::new(database.clone(), storage.clone());
    let item = service
        .upload(UploadInput {
            tenant_id,
            uploaded_by: None,
            original_name: "image.png".into(),
            content_type: "image/png".into(),
            data: png_bytes(),
            owner_module: None,
        })
        .await
        .unwrap();
    let checksum = item.public_url.rsplit('/').next().unwrap().to_owned();
    let reader = MediaPublicImageService::new(database.clone(), storage);
    for invalid in ["../invalid".to_owned(), format!(" {checksum} ")] {
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE media_blobs SET checksum_sha256 = ? WHERE asset_id = ?",
                [invalid.into(), item.id.into()],
            ))
            .await
            .unwrap();
        let public = reader
            .get_public_image_asset(context(tenant_id), item.id, None)
            .await
            .unwrap();
        assert!(public.asset.public_url.is_empty());
        assert!(public.descriptor.is_none());
        assert!(
            service
                .get(tenant_id, item.id)
                .await
                .unwrap()
                .public_url
                .is_empty()
        );
        assert_eq!(
            reader
                .read_public_image(tenant_id, item.id, &checksum)
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::NotFound
        );
    }
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE media_blobs SET checksum_sha256 = ? WHERE asset_id = ?",
            [checksum.to_ascii_uppercase().into(), item.id.into()],
        ))
        .await
        .unwrap();
    let restored = reader
        .get_public_image_asset(context(tenant_id), item.id, None)
        .await
        .unwrap();
    assert_eq!(restored.descriptor.unwrap().url, item.public_url);
    assert!(
        reader
            .read_public_image(tenant_id, item.id, &checksum)
            .await
            .is_ok()
    );

    let direct_storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.path().display().to_string(),
        base_url: "/media".to_string(),
        fsync: false,
    })
    .unwrap();
    let pdf = MediaService::new(database.clone(), direct_storage.clone())
        .upload(UploadInput {
            tenant_id,
            uploaded_by: None,
            original_name: "document.pdf".into(),
            content_type: "application/pdf".into(),
            data: Bytes::from_static(b"%PDF-1.7\n"),
            owner_module: None,
        })
        .await
        .unwrap();
    let public = MediaPublicImageService::new(database, direct_storage)
        .get_public_image_asset(context(tenant_id), pdf.id, None)
        .await
        .unwrap();
    assert_eq!(public.asset.public_url, pdf.public_url);
    assert!(!public.asset.public_url.is_empty());
    assert!(public.descriptor.is_none());
}

#[tokio::test]
async fn missing_public_base_image_gets_owner_capability_url_and_immutable_body() {
    let (database, storage, directory, tenant_id) = setup().await;
    let expected = png_bytes();
    let item = MediaService::new(database.clone(), storage.clone())
        .upload(UploadInput {
            tenant_id,
            uploaded_by: None,
            original_name: "profile.png".to_string(),
            content_type: "image/png".to_string(),
            data: expected.clone(),
            owner_module: None,
        })
        .await
        .expect("image upload should succeed");
    let expected_item_prefix = format!("/api/media/public/images/{}/", item.id);
    assert!(item.public_url.starts_with(&expected_item_prefix));
    assert_ne!(item.public_url, item.storage_path);

    let service = MediaPublicImageService::new(database.clone(), storage);
    let public_asset = MediaPublicImageReadPort::get_public_image_asset(
        &service,
        context(tenant_id),
        item.id,
        Some("Profile image".to_string()),
    )
    .await
    .expect("owner public image descriptor should resolve");
    let descriptor = public_asset
        .descriptor
        .expect("storage-relative image should receive a capability URL");
    let expected_prefix = format!("/api/media/public/images/{}/", item.id);
    assert!(descriptor.url.starts_with(&expected_prefix));
    assert_eq!(descriptor.url, item.public_url);
    assert_ne!(descriptor.url, item.storage_path);
    assert_eq!(descriptor.mime_type.as_deref(), Some("image/png"));
    assert_eq!((descriptor.width, descriptor.height), (Some(24), Some(12)));

    let checksum = descriptor
        .url
        .strip_prefix(&expected_prefix)
        .expect("capability URL should end in checksum");
    assert_eq!(checksum.len(), 64);
    let body = service
        .read_public_image(tenant_id, item.id, checksum)
        .await
        .expect("capability should read immutable owner bytes");
    assert_eq!(body.bytes, expected);
    assert_eq!(body.mime_type, "image/png");
    assert_eq!(body.etag(), format!("\"sha256-{checksum}\""));

    let wrong_checksum = "0".repeat(64);
    let wrong = service
        .read_public_image(tenant_id, item.id, &wrong_checksum)
        .await
        .expect_err("wrong checksum must not expose the object");
    assert_eq!(wrong.kind, PortErrorKind::NotFound);
    let cross_tenant = service
        .read_public_image(Uuid::new_v4(), item.id, checksum)
        .await
        .expect_err("cross-tenant capability must not expose the object");
    assert_eq!(cross_tenant.kind, PortErrorKind::NotFound);

    let direct_storage = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.path().display().to_string(),
        base_url: "/media".to_string(),
        fsync: false,
    })
    .expect("direct-public runtime should initialize");
    let direct = MediaPublicImageReadPort::get_public_image_asset(
        &MediaPublicImageService::new(database.clone(), direct_storage),
        context(tenant_id),
        item.id,
        None,
    )
    .await
    .expect("direct-public descriptor should resolve")
    .descriptor
    .expect("image descriptor should remain available");
    assert!(direct.url.starts_with("/media/"));
    assert!(!direct.url.contains("/api/media/public/images/"));

    // Nil UUID validation guards
    let nil_media = MediaPublicImageReadPort::get_public_image_asset(
        &service,
        context(tenant_id),
        Uuid::nil(),
        None,
    )
    .await
    .expect_err("nil media ID must be rejected");
    assert_eq!(nil_media.kind, PortErrorKind::Validation);

    let nil_tenant = MediaPublicImageReadPort::get_public_image_asset(
        &service,
        context(Uuid::nil()),
        item.id,
        None,
    )
    .await
    .expect_err("nil tenant ID must be rejected");
    assert_eq!(nil_tenant.kind, PortErrorKind::Validation);

    let nil_read_tenant = service
        .read_public_image(Uuid::nil(), item.id, checksum)
        .await
        .expect_err("nil tenant must return not found");
    assert_eq!(nil_read_tenant.kind, PortErrorKind::NotFound);

    let nil_read_media = service
        .read_public_image(tenant_id, Uuid::nil(), checksum)
        .await
        .expect_err("nil media must return not found");
    assert_eq!(nil_read_media.kind, PortErrorKind::NotFound);
}

#[tokio::test]
async fn public_image_rejects_same_size_corruption_and_recovers_after_restore() {
    let (database, storage, directory, tenant_id) = setup().await;
    let original = png_bytes();
    let item = MediaService::new(database.clone(), storage.clone())
        .upload(UploadInput {
            tenant_id,
            uploaded_by: None,
            original_name: "immutable.png".into(),
            content_type: "image/png".into(),
            data: original.clone(),
            owner_module: None,
        })
        .await
        .expect("image upload should succeed");
    let checksum = item.public_url.rsplit('/').next().unwrap();
    let object_path = directory.path().join(&item.storage_path);
    let mut corrupt = original.to_vec();
    corrupt[0] ^= 1;
    std::fs::write(&object_path, &corrupt).expect("simulate same-size object corruption");

    let service = MediaPublicImageService::new(database, storage);
    let error = service
        .read_public_image(tenant_id, item.id, checksum)
        .await
        .expect_err("same-size corruption must not receive the original immutable ETag");
    assert_eq!(error.kind, PortErrorKind::InvariantViolation);

    std::fs::write(&object_path, &original).expect("restore exact immutable bytes");
    let body = service
        .read_public_image(tenant_id, item.id, checksum)
        .await
        .expect("restored bytes should resolve");
    assert_eq!(body.bytes, original);
    assert_eq!(body.etag(), format!("\"sha256-{checksum}\""));
}

#[tokio::test]
async fn public_image_pages_filter_before_counting_and_offset() {
    let (database, storage, _directory, tenant_id) = setup().await;
    let other_tenant = Uuid::new_v4();
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenants (id) VALUES (?)",
            [other_tenant.into()],
        ))
        .await
        .expect("second tenant should exist");

    let owner = Uuid::new_v4();
    let another_owner = Uuid::new_v4();
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO users (id) VALUES (?), (?)",
            [owner.into(), another_owner.into()],
        ))
        .await
        .expect("media uploader fixtures");
    let service = MediaService::new(database.clone(), storage);
    let mut image_ids = Vec::new();
    let mut owned_image = None;
    let mut foreign_uploader_image = None;
    for (tenant, filename) in [
        (tenant_id, "Герб_100%!.png"),
        (tenant_id, "ГербX100Y!.png"),
        (tenant_id, "pending.png"),
        (tenant_id, "disabled.png"),
        (other_tenant, "foreign.png"),
    ] {
        let asset = service
            .upload(UploadInput {
                tenant_id: tenant,
                uploaded_by: Some(if filename == "ГербX100Y!.png" {
                    another_owner
                } else {
                    owner
                }),
                original_name: filename.to_owned(),
                content_type: "image/png".into(),
                data: png_bytes(),
                owner_module: None,
            })
            .await
            .expect("upload fixture image");
        match filename {
            "Герб_100%!.png" => {
                owned_image = Some(asset.id);
                image_ids.push(asset.id);
            }
            "ГербX100Y!.png" => {
                foreign_uploader_image = Some(asset.id);
                image_ids.push(asset.id);
            }
            "pending.png" => {
                database
                    .execute_raw(Statement::from_sql_and_values(
                        DbBackend::Sqlite,
                        "UPDATE media_blobs SET state = 'pending' WHERE asset_id = ?",
                        [asset.id.into()],
                    ))
                    .await
                    .expect("seed a non-ready active blob");
            }
            "disabled.png" => {
                database
                    .execute_raw(Statement::from_sql_and_values(
                        DbBackend::Sqlite,
                        "UPDATE media_assets SET lifecycle_state = 'delete_pending' WHERE id = ?",
                        [asset.id.into()],
                    ))
                    .await
                    .expect("seed an inactive image asset");
            }
            _ => {}
        }
    }

    let document = service
        .upload(UploadInput {
            tenant_id,
            uploaded_by: Some(owner),
            original_name: "document.pdf".into(),
            content_type: "application/pdf".into(),
            data: Bytes::from_static(b"%PDF-1.7\n"),
            owner_module: None,
        })
        .await
        .expect("upload a newer non-image fixture");
    // Ties in timestamps must have the same ordering on every page.
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE media_assets SET created_at = '2026-12-01T10:00:00+00:00' WHERE id IN (?, ?)",
            [image_ids[0].into(), image_ids[1].into()],
        ))
        .await
        .expect("seed identical timestamps");
    image_ids.sort_unstable_by(|a, b| b.cmp(a));

    let owned_image = owned_image.expect("own ready image");
    let port: &dyn MediaOwnReadyImageReadPort = &service;
    let context = |tenant: Uuid, actor: PortActor| {
        PortContext::new(tenant.to_string(), actor, "en", "self-service-image")
            .with_deadline(Duration::from_secs(2))
    };
    let own = context(tenant_id, PortActor::user(owner.to_string()));
    let choices = port.list_own_ready_images(own.clone()).await.unwrap();
    assert_eq!(choices.len(), 1);
    assert_eq!(choices[0].id, owned_image);
    assert_eq!(choices[0].original_name, "Герб_100%!.png");
    assert_eq!(
        port.get_own_ready_image(own.clone(), owned_image)
            .await
            .unwrap()
            .id,
        owned_image,
    );
    for id in [
        foreign_uploader_image.expect("other user's ready image"),
        document.id,
    ] {
        assert_eq!(
            port.get_own_ready_image(own.clone(), id)
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::NotFound,
        );
    }
    let foreign = context(Uuid::new_v4(), PortActor::user(owner.to_string()));
    assert!(
        port.list_own_ready_images(foreign.clone())
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        port.get_own_ready_image(foreign, owned_image)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::NotFound,
    );
    for actor in [
        PortActor::service("profiles"),
        PortActor::user(Uuid::nil().to_string()),
    ] {
        assert_eq!(
            port.list_own_ready_images(context(tenant_id, actor))
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Forbidden,
        );
    }
    let mut unbounded = own;
    unbounded.deadline_ms = None;
    assert_eq!(
        port.get_own_ready_image(unbounded, owned_image)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Timeout,
    );

    let (all_assets, all_total) = service.list(tenant_id, 10, 0).await.unwrap();
    assert_eq!(all_total, 4);
    assert!(all_assets.iter().any(|asset| asset.id == document.id));

    for (offset, id) in image_ids.iter().copied().enumerate() {
        let (items, total) = service
            .list_with_filters(tenant_id, 1, offset as u64, true, None)
            .await
            .unwrap();
        assert_eq!(total, 2);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, id);
        assert_eq!(items[0].tenant_id, tenant_id);
        assert!(!items[0].public_url.is_empty());
    }
    let (out_of_range, total) = service
        .list_with_filters(tenant_id, 1, 2, true, None)
        .await
        .unwrap();
    assert!(out_of_range.is_empty());
    assert_eq!(total, 2);

    for (term, expected) in [
        (" Герб ", 2),
        (".PNG", 2),
        ("_", 1),
        ("%!", 1),
        ("!", 2),
        ("document", 0),
    ] {
        let (items, total) = service
            .list_with_filters(tenant_id, 10, 0, true, Some(term))
            .await
            .unwrap();
        assert_eq!(total, expected, "literal filename filter: {term:?}");
        assert_eq!(items.len() as u64, expected);
    }
    let admin: &dyn MediaAdminPort = &service;
    let (page_two, search_total) = admin
        .list(tenant_id, 1, 1, true, Some("Герб"))
        .await
        .unwrap();
    assert_eq!(search_total, 2);
    assert_eq!(page_two[0].id, image_ids[1]);

    assert!(matches!(
        service
            .list_with_filters(tenant_id, 1, 0, true, Some(&"x".repeat(256)))
            .await,
        Err(rustok_media::MediaError::InvalidFilenameSearch),
    ));
}

#[tokio::test]
async fn general_and_module_pages_exclude_missing_or_misowned_active_blobs() {
    let (database, storage, _directory, tenant_id) = setup().await;
    let other_tenant = Uuid::new_v4();
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenants (id) VALUES (?)",
            [other_tenant.into()],
        ))
        .await
        .unwrap();
    let service = MediaService::new(database.clone(), storage);
    let mut ids = Vec::new();
    for tenant in [tenant_id, tenant_id, tenant_id, tenant_id, other_tenant] {
        let item = service
            .upload(UploadInput {
                tenant_id: tenant,
                uploaded_by: None,
                original_name: "fixture.pdf".into(),
                content_type: "application/pdf".into(),
                data: Bytes::from_static(b"%PDF-1.7\n"),
                owner_module: Some("general".into()),
            })
            .await
            .unwrap();
        ids.push(item.id);
    }

    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE media_assets SET active_blob_id = NULL WHERE id = ?",
            [ids[1].into()],
        ))
        .await
        .unwrap();
    for (bad, target) in [(ids[2], ids[0]), (ids[3], ids[4])] {
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE media_assets SET active_blob_id = (SELECT active_blob_id FROM media_assets WHERE id = ?) WHERE id = ?",
                [target.into(), bad.into()],
            ))
            .await
            .unwrap();
    }

    let admin: &dyn MediaAdminPort = &service;
    let (items, total) = admin
        .list(tenant_id, 1, 0, false, Some("fixture"))
        .await
        .unwrap();
    assert_eq!(total, 1);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, ids[0]);

    let (items, total) = service
        .list_by_module(tenant_id, "general", 1, 0)
        .await
        .unwrap();
    assert_eq!(total, 1);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, ids[0]);

    for offset in [1, u64::MAX] {
        let (items, total) = service.list(tenant_id, 1, offset).await.unwrap();
        assert!(items.is_empty());
        assert_eq!(total, 1);
        let (items, total) = service
            .list_by_module(tenant_id, "general", 1, offset)
            .await
            .unwrap();
        assert!(items.is_empty());
        assert_eq!(total, 1);
    }
}
