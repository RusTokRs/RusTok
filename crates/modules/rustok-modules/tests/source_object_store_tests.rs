use std::{fs, path::PathBuf};

use rustok_modules::{
    MAX_SOURCE_OBJECT_BYTES, ModuleInstallationScope, SourceObjectError, SourceObjectStore,
    migrations,
};
use sea_orm::{Database, DatabaseConnection};
use sea_orm_migration::MigratorTrait;
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn sha256_digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

struct TestTempDir {
    path: PathBuf,
}

impl TestTempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("rustok-test-cas-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for TestTempDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.path));
    }
}

async fn setup_test_db() -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("Failed to connect to in-memory SQLite");
    migrations::install_sqlite_platform_state_fixture(&db)
        .await
        .expect("platform composition fixture");

    struct Migrator;
    #[async_trait::async_trait]
    impl MigratorTrait for Migrator {
        fn migrations() -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
            migrations::migrations()
        }
    }

    Migrator::up(&db, None)
        .await
        .expect("Failed to run migrations");
    db
}

#[tokio::test]
async fn test_source_blob_create_only_and_deduplication() {
    let db = setup_test_db().await;
    let cas_dir = TestTempDir::new();
    let cas_root = cas_dir.path().to_path_buf();
    let store = SourceObjectStore::new(db, cas_root.clone()).expect("store");

    let preparation_1 = Uuid::new_v4();
    let scope_1 = ModuleInstallationScope::Platform;
    let payload = b"{\"rhai_script\": \"let x = 42;\"}";
    let digest = sha256_digest(payload);
    let hex = &digest[7..];

    // 1. Publish blob
    let receipt1 = store
        .publish_source_blob(
            preparation_1,
            &scope_1,
            "application/vnd.rustok.source.workspace.v1+json",
            &digest,
            payload,
            None,
        )
        .await
        .expect("publish");

    assert_eq!(receipt1.preparation_id, preparation_1);
    assert_eq!(receipt1.source_digest, digest);
    assert_eq!(receipt1.byte_length, payload.len() as u64);

    // Verify file exists at the two-level fan-out path <cas_root>/<2>/<2>/<hex>
    let blob_path = cas_root.join(&hex[0..2]).join(&hex[2..4]).join(hex);
    assert_eq!(blob_path, store.destination_path(&digest).expect("path"));
    assert!(blob_path.exists(), "blob must exist at canonical path");
    let content = fs::read(&blob_path).expect("read");
    assert_eq!(content, payload);

    // 2. Idempotent replay for same preparation returns existing receipt
    let receipt1_replay = store
        .publish_source_blob(
            preparation_1,
            &scope_1,
            "application/vnd.rustok.source.workspace.v1+json",
            &digest,
            payload,
            None,
        )
        .await
        .expect("replay");
    assert_eq!(
        receipt1.source_receipt_id,
        receipt1_replay.source_receipt_id
    );

    // 3. Different preparation sharing same blob converges without overwrite
    let preparation_2 = Uuid::new_v4();
    let receipt2 = store
        .publish_source_blob(
            preparation_2,
            &scope_1,
            "application/vnd.rustok.source.workspace.v1+json",
            &digest,
            payload,
            None,
        )
        .await
        .expect("publish 2");
    assert_eq!(receipt2.preparation_id, preparation_2);
    assert_ne!(receipt1.source_receipt_id, receipt2.source_receipt_id);

    // Read back via store
    let read_back = store.get_source_blob(&digest).await.expect("get_blob");
    assert_eq!(read_back, payload);
}

#[tokio::test]
async fn test_source_blob_digest_mismatch_fails_closed() {
    let db = setup_test_db().await;
    let cas_dir = TestTempDir::new();
    let store = SourceObjectStore::new(db, cas_dir.path().to_path_buf()).expect("store");

    let preparation = Uuid::new_v4();
    let scope = ModuleInstallationScope::Platform;
    let payload = b"legitimate content";
    let fake_digest = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    let result = store
        .publish_source_blob(
            preparation,
            &scope,
            "application/x-tar",
            fake_digest,
            payload,
            None,
        )
        .await;

    match result {
        Err(SourceObjectError::DigestMismatch { expected, actual }) => {
            assert_eq!(expected, fake_digest);
            assert_eq!(actual, sha256_digest(payload));
        }
        other => panic!("expected DigestMismatch, got {other:?}"),
    }

    // Verify no file or receipt was committed
    assert!(!store.destination_path(fake_digest).expect("path").exists());
}

#[tokio::test]
async fn test_tenant_isolation_and_rls() {
    let db = setup_test_db().await;
    let cas_dir = TestTempDir::new();
    let store = SourceObjectStore::new(db, cas_dir.path().to_path_buf()).expect("store");

    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let prep_a = Uuid::new_v4();

    let payload = b"private tenant code";
    let digest = sha256_digest(payload);

    let receipt_a = store
        .publish_source_blob(
            prep_a,
            &ModuleInstallationScope::Tenant {
                tenant_id: tenant_a,
            },
            "application/vnd.rustok.source.workspace.v1+json",
            &digest,
            payload,
            None,
        )
        .await
        .expect("publish tenant a");

    // Tenant A can access its receipt
    let read_a = store
        .get_receipt(
            receipt_a.source_receipt_id,
            &ModuleInstallationScope::Tenant {
                tenant_id: tenant_a,
            },
        )
        .await
        .expect("read a");
    assert!(read_a.is_some());

    // Tenant B cannot access Tenant A's receipt
    let read_b = store
        .get_receipt(
            receipt_a.source_receipt_id,
            &ModuleInstallationScope::Tenant {
                tenant_id: tenant_b,
            },
        )
        .await;

    match read_b {
        Err(SourceObjectError::UnauthorizedTenant {
            receipt_id,
            target_tenant,
        }) => {
            assert_eq!(receipt_id, receipt_a.source_receipt_id);
            assert_eq!(target_tenant, tenant_b);
        }
        other => panic!("expected UnauthorizedTenant, got {other:?}"),
    }
}

#[tokio::test]
async fn test_retention_holds_lifecycle() {
    let db = setup_test_db().await;
    let cas_dir = TestTempDir::new();
    let store = SourceObjectStore::new(db, cas_dir.path().to_path_buf()).expect("store");

    let digest = sha256_digest(b"active deployment source");

    assert!(!store.is_held(&digest).await.expect("is_held"));

    let hold_id = store
        .add_retention_hold(
            &digest,
            "transition_coordinator",
            "active predecessor hold",
            None,
        )
        .await
        .expect("add hold");

    assert!(store.is_held(&digest).await.expect("is_held"));

    store
        .release_retention_hold(hold_id)
        .await
        .expect("release hold");

    assert!(!store.is_held(&digest).await.expect("is_held"));
}

#[tokio::test]
async fn test_publish_source_file_streams_and_verified_path() {
    let db = setup_test_db().await;
    let cas_dir = TestTempDir::new();
    let store = SourceObjectStore::new(db, cas_dir.path().to_path_buf()).expect("store");

    // Multi-chunk payload (larger than the 64 KiB stream chunk).
    let payload: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let digest = sha256_digest(&payload);
    let source_path = cas_dir.path().join("workspace-source.bin");
    fs::write(&source_path, &payload).expect("write source file");

    let receipt = store
        .publish_source_file(
            Uuid::new_v4(),
            &ModuleInstallationScope::Platform,
            "application/vnd.rustok.source.workspace.v1+json",
            &digest,
            &source_path,
            None,
        )
        .await
        .expect("publish file");
    assert_eq!(receipt.byte_length, payload.len() as u64);

    let verified_path = store.get_source_path(&digest).await.expect("verified path");
    assert_eq!(
        verified_path,
        store.destination_path(&digest).expect("path")
    );
    let read_back = store.get_source_blob(&digest).await.expect("get_blob");
    assert_eq!(read_back, payload);
}

#[tokio::test]
async fn test_corrupt_existing_blob_fails_closed() {
    let db = setup_test_db().await;
    let cas_dir = TestTempDir::new();
    let store = SourceObjectStore::new(db, cas_dir.path().to_path_buf()).expect("store");

    let payload = b"integrity matters";
    let digest = sha256_digest(payload);
    store
        .publish_source_blob(
            Uuid::new_v4(),
            &ModuleInstallationScope::Platform,
            "application/x-tar",
            &digest,
            payload,
            None,
        )
        .await
        .expect("publish");

    // Corrupt the blob in place.
    let blob_path = store.destination_path(&digest).expect("path");
    fs::write(&blob_path, b"tampered bytes").expect("corrupt blob");

    // Republishing must surface the corruption instead of trusting existence.
    let republish = store
        .publish_source_blob(
            Uuid::new_v4(),
            &ModuleInstallationScope::Platform,
            "application/x-tar",
            &digest,
            payload,
            None,
        )
        .await;
    assert!(matches!(
        republish,
        Err(SourceObjectError::DigestMismatch { .. })
    ));

    // Verified reads fail closed as well.
    assert!(matches!(
        store.get_source_path(&digest).await,
        Err(SourceObjectError::DigestMismatch { .. })
    ));
    assert!(matches!(
        store.get_source_blob(&digest).await,
        Err(SourceObjectError::DigestMismatch { .. })
    ));
}

#[tokio::test]
async fn test_oversize_rejected_before_commit() {
    let db = setup_test_db().await;
    let cas_dir = TestTempDir::new();
    let store = SourceObjectStore::new(db, cas_dir.path().to_path_buf()).expect("store");

    let any_digest = sha256_digest(b"anything");

    // In-memory path: size is checked before hashing or writing.
    let oversize = vec![0u8; (MAX_SOURCE_OBJECT_BYTES + 1) as usize];
    let blob_result = store
        .publish_source_blob(
            Uuid::new_v4(),
            &ModuleInstallationScope::Platform,
            "application/x-tar",
            &any_digest,
            &oversize,
            None,
        )
        .await;
    assert!(matches!(
        blob_result,
        Err(SourceObjectError::TooLarge { .. })
    ));

    // File path: sparse file above the ceiling is rejected from metadata.
    let big_path = cas_dir.path().join("oversize.bin");
    let big_file = fs::File::create(&big_path).expect("create sparse file");
    big_file
        .set_len(MAX_SOURCE_OBJECT_BYTES + 1)
        .expect("set sparse length");
    drop(big_file);
    let file_result = store
        .publish_source_file(
            Uuid::new_v4(),
            &ModuleInstallationScope::Platform,
            "application/x-tar",
            &any_digest,
            &big_path,
            None,
        )
        .await;
    assert!(matches!(
        file_result,
        Err(SourceObjectError::TooLarge { .. })
    ));
}

#[tokio::test]
async fn test_oversize_blob_is_rejected_on_verified_read() {
    let db = setup_test_db().await;
    let cas_dir = TestTempDir::new();
    let store = SourceObjectStore::new(db, cas_dir.path().to_path_buf()).expect("store");

    // Place a sparse oversize blob directly at its canonical CAS location,
    // bypassing the publish paths that would have rejected it.
    let digest = sha256_digest(b"oversize resident blob");
    let destination = store.destination_path(&digest).expect("destination");
    fs::create_dir_all(destination.parent().expect("fan-out directory"))
        .expect("create fan-out directory");
    let blob = fs::File::create(&destination).expect("create sparse blob");
    blob.set_len(MAX_SOURCE_OBJECT_BYTES + 1)
        .expect("set sparse length");
    drop(blob);

    assert!(matches!(
        store.get_source_blob(&digest).await,
        Err(SourceObjectError::TooLarge { .. })
    ));
}

#[tokio::test]
async fn test_verified_path_not_found() {
    let db = setup_test_db().await;
    let cas_dir = TestTempDir::new();
    let store = SourceObjectStore::new(db, cas_dir.path().to_path_buf()).expect("store");

    let missing = sha256_digest(b"never published");
    assert!(matches!(
        store.get_source_path(&missing).await,
        Err(SourceObjectError::NotFound(_))
    ));
    assert!(matches!(
        store.get_source_blob(&missing).await,
        Err(SourceObjectError::NotFound(_))
    ));
}
