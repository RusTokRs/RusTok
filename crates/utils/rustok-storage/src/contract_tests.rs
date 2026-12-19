use chrono::{TimeZone, Utc};
use object_store::path::Path;
use uuid::Uuid;

use crate::key::{DigestObjectKey, KeyError, ObjectKey, ObjectScope, ObjectZone};
use crate::runtime::{S3StorageConfig, StorageConfig, StorageDriver, StorageKind, StorageRuntime};

#[test]
fn test_chronological_key_construction_and_formatting() {
    let tenant_id = Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap();
    let object_id = Uuid::parse_str("22222222-2222-4222-8222-22222222223a").unwrap();
    let created_at = Utc.with_ymd_and_hms(2026, 10, 31, 12, 0, 0).unwrap();

    let key = ObjectKey::chronological(
        "media",
        ObjectZone::Objects,
        ObjectScope::Tenant(tenant_id),
        created_at,
        object_id,
        "webp",
    )
    .expect("chronological key should construct cleanly");

    let expected_shard = "3a";
    let expected =
        format!("media/objects/tenants/{tenant_id}/2026/10/31/{expected_shard}/{object_id}.webp");
    assert_eq!(key.as_path().as_ref(), expected);
    assert_eq!(key.to_string(), expected);
}

#[test]
fn test_chronological_key_validation_errors() {
    let tenant_id = Uuid::new_v4();
    let object_id = Uuid::new_v4();
    let now = Utc::now();

    // Invalid namespace: empty
    assert!(matches!(
        ObjectKey::chronological(
            "",
            ObjectZone::Objects,
            ObjectScope::Tenant(tenant_id),
            now,
            object_id,
            "png"
        ),
        Err(KeyError::InvalidSegment {
            name: "namespace",
            ..
        })
    ));

    // Invalid namespace: uppercase or illegal character
    assert!(matches!(
        ObjectKey::chronological(
            "Media_Uploads",
            ObjectZone::Objects,
            ObjectScope::Tenant(tenant_id),
            now,
            object_id,
            "png"
        ),
        Err(KeyError::InvalidSegment {
            name: "namespace",
            ..
        })
    ));

    // Invalid namespace: path traversal sequence
    assert!(matches!(
        ObjectKey::chronological(
            "../escape",
            ObjectZone::Objects,
            ObjectScope::Tenant(tenant_id),
            now,
            object_id,
            "png"
        ),
        Err(KeyError::InvalidSegment {
            name: "namespace",
            ..
        })
    ));

    // Invalid extension: empty
    assert!(matches!(
        ObjectKey::chronological(
            "media",
            ObjectZone::Objects,
            ObjectScope::Tenant(tenant_id),
            now,
            object_id,
            ""
        ),
        Err(KeyError::InvalidExtension(_))
    ));

    // Invalid extension: uppercase
    assert!(matches!(
        ObjectKey::chronological(
            "media",
            ObjectZone::Objects,
            ObjectScope::Tenant(tenant_id),
            now,
            object_id,
            "PNG"
        ),
        Err(KeyError::InvalidExtension(_))
    ));

    // Invalid extension: contains dot
    assert!(matches!(
        ObjectKey::chronological(
            "media",
            ObjectZone::Objects,
            ObjectScope::Tenant(tenant_id),
            now,
            object_id,
            ".png"
        ),
        Err(KeyError::InvalidExtension(_))
    ));
}

#[test]
fn test_digest_key_validation_and_formatting() {
    let tenant_id = Uuid::new_v4();
    let valid_digest = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    let key = DigestObjectKey::sha256("artifacts", ObjectScope::Tenant(tenant_id), valid_digest)
        .expect("valid digest key should build");
    let expected = format!("artifacts/objects/tenants/{tenant_id}/sha256/e3/b0/{valid_digest}");
    assert_eq!(key.as_path().as_ref(), expected);

    // Invalid digest: uppercase hex
    let upper_digest = "E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855";
    assert_eq!(
        DigestObjectKey::sha256("artifacts", ObjectScope::Tenant(tenant_id), upper_digest),
        Err(KeyError::InvalidSha256Digest)
    );

    // Invalid digest: wrong length
    assert_eq!(
        DigestObjectKey::sha256("artifacts", ObjectScope::Tenant(tenant_id), "tooshort"),
        Err(KeyError::InvalidSha256Digest)
    );
}

#[test]
fn test_scope_segment_nil_uuid_rejection() {
    let nil_id = Uuid::nil();
    let valid_id = Uuid::new_v4();
    let now = Utc::now();

    assert_eq!(
        ObjectKey::chronological(
            "media",
            ObjectZone::Objects,
            ObjectScope::Tenant(nil_id),
            now,
            valid_id,
            "bin",
        ),
        Err(KeyError::InvalidTenantIdentity)
    );

    assert_eq!(
        ObjectKey::chronological(
            "media",
            ObjectZone::Objects,
            ObjectScope::TenantModule {
                tenant_id: nil_id,
                module: "catalog".to_string(),
            },
            now,
            valid_id,
            "bin",
        ),
        Err(KeyError::InvalidTenantIdentity)
    );

    assert_eq!(
        ObjectKey::chronological(
            "media",
            ObjectZone::Objects,
            ObjectScope::Tenant(valid_id),
            now,
            nil_id,
            "bin",
        ),
        Err(KeyError::InvalidObjectIdentity)
    );

    assert_eq!(
        ObjectKey::chronological(
            "media",
            ObjectZone::Objects,
            ObjectScope::Namespace {
                tenant_id: nil_id,
                owner_id: valid_id,
                instance_id: valid_id,
            },
            now,
            valid_id,
            "bin",
        ),
        Err(KeyError::InvalidNamespaceIdentity)
    );

    assert_eq!(
        ObjectKey::chronological(
            "media",
            ObjectZone::Objects,
            ObjectScope::Namespace {
                tenant_id: valid_id,
                owner_id: nil_id,
                instance_id: valid_id,
            },
            now,
            valid_id,
            "bin",
        ),
        Err(KeyError::InvalidNamespaceIdentity)
    );
}

#[test]
fn test_s3_storage_config_debug_redaction() {
    let config = S3StorageConfig {
        bucket: "my-bucket".to_string(),
        region: Some("eu-central-1".to_string()),
        endpoint_url: Some("https://s3.example.com".to_string()),
        access_key_id: Some("AKIAEXAMPLE".to_string()),
        secret_access_key: Some("SUPER_SECRET_KEY_12345".to_string()),
        session_token: Some("SESSION_TOKEN_XYZ".to_string()),
        public_base_url: Some("https://cdn.example.com".to_string()),
        allow_http: false,
        virtual_hosted_style_request: true,
    };

    let debug_str = format!("{config:?}");
    assert!(!debug_str.contains("SUPER_SECRET_KEY_12345"));
    assert!(!debug_str.contains("AKIAEXAMPLE"));
    assert!(!debug_str.contains("SESSION_TOKEN_XYZ"));
    assert!(debug_str.contains("secret_access_key_configured: true"));
    assert!(debug_str.contains("access_key_id_configured: true"));
    assert!(debug_str.contains("session_token_configured: true"));
}

#[test]
fn test_storage_runtime_in_memory_and_options() {
    let runtime = StorageRuntime::in_memory();
    assert_eq!(runtime.kind, StorageKind::Local);
    assert_eq!(runtime.kind.as_str(), "local");

    // Local runtime put_options does not attach custom ContentType
    let opts = runtime.put_options("image/png");
    assert!(opts.attributes.is_empty());

    // Ephemeral storage is not an implicit public serving origin.
    let path = ObjectKey::chronological(
        "media",
        ObjectZone::Objects,
        ObjectScope::Tenant(Uuid::new_v4()),
        Utc::now(),
        Uuid::new_v4(),
        "png",
    )
    .unwrap();
    assert!(runtime.public_url(path.as_path()).is_none());
}

#[test]
fn test_storage_config_bind_local_base_dir() {
    let mut config = StorageConfig::default();
    assert_eq!(config.driver, StorageDriver::Local);
    assert_eq!(config.local.base_dir, "storage");
    assert!(config.local.base_url.is_empty());

    config.bind_local_base_dir("/var/data/rustok-storage");
    assert_eq!(config.local.base_dir, "/var/data/rustok-storage");
}

#[test]
fn public_delivery_rejects_unsafe_base_before_creating_local_directory() {
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("must-not-be-created");
    for base in [
        "//other.example",
        "javascript:alert(1)",
        "relative/path",
        "https://user:secret@cdn.example",
        "https://cdn.example?token=secret",
        "/media#fragment",
        "/media/../private",
        "/media/%2e%2e/private",
        "/\\other.example",
        "https:///other.example",
        "https://cdn.example//assets",
        "https://cdn.example//",
        "https://cdn.example/assets//",
        "/cdn//",
        "/cdn//assets",
    ] {
        let config = crate::LocalStorageConfig {
            base_dir: target.display().to_string(),
            base_url: base.to_string(),
            fsync: false,
        };
        let error = StorageRuntime::local(&config)
            .err()
            .expect("invalid base must fail");
        assert!(!error.to_string().contains("secret"));
        assert!(!format!("{config:?}").contains("secret"));
        assert!(!target.exists());
    }
}

#[tokio::test]
async fn public_delivery_base_and_key_contract() {
    let directory = tempfile::tempdir().unwrap();
    let object = ObjectKey::chronological(
        "media",
        ObjectZone::Objects,
        ObjectScope::Tenant(Uuid::new_v4()),
        Utc::now(),
        Uuid::new_v4(),
        "png",
    )
    .unwrap();
    let staging = ObjectKey::chronological(
        "media",
        ObjectZone::Staging,
        ObjectScope::Tenant(Uuid::new_v4()),
        Utc::now(),
        Uuid::new_v4(),
        "upload",
    )
    .unwrap();
    for (base, normalized) in [
        ("", None),
        ("/", Some("")),
        ("/cdn/", Some("/cdn")),
        (
            "https://cdn.example/assets/",
            Some("https://cdn.example/assets"),
        ),
        ("https://cdn.example/", Some("https://cdn.example")),
    ] {
        let expected = normalized.map(|base| format!("{base}/{object}"));
        let runtime = StorageRuntime::local_async(&crate::LocalStorageConfig {
            base_dir: directory.path().display().to_string(),
            base_url: base.to_string(),
            fsync: false,
        })
        .await
        .unwrap();
        assert_eq!(runtime.public_url(object.as_path()), expected);
        assert!(runtime.public_url(staging.as_path()).is_none());
        assert!(runtime.public_url(&Path::from("")).is_none());
        assert!(runtime.public_url(&Path::from("media/test.png")).is_none());
        assert!(
            runtime
                .public_url(&Path::from("media/objects/platform/a?b.png"))
                .is_none()
        );
        assert!(
            runtime
                .public_url(&Path::from("media/objects/platform/a#b.png"))
                .is_none()
        );
    }
}

#[cfg(feature = "s3")]
#[tokio::test]
async fn explicit_s3_credentials_and_endpoint_fail_closed() {
    for s3 in [
        S3StorageConfig {
            bucket: "assets".into(),
            access_key_id: Some("secret-id".into()),
            ..Default::default()
        },
        S3StorageConfig {
            bucket: "assets".into(),
            session_token: Some("secret-token".into()),
            ..Default::default()
        },
        S3StorageConfig {
            bucket: "assets".into(),
            endpoint_url: Some("https://user:secret@cdn.example".into()),
            ..Default::default()
        },
        S3StorageConfig {
            bucket: "assets".into(),
            endpoint_url: Some("http://localhost:9000".into()),
            ..Default::default()
        },
        S3StorageConfig {
            bucket: "assets".into(),
            endpoint_url: Some(" ".into()),
            ..Default::default()
        },
    ] {
        let error = StorageRuntime::from_config(&StorageConfig {
            driver: StorageDriver::S3,
            s3,
            ..Default::default()
        })
        .await
        .err()
        .expect("invalid S3 configuration must fail before builder initialization");
        assert!(!error.to_string().contains("secret-id"));
        assert!(!error.to_string().contains("secret-token"));
        assert!(!error.to_string().contains("user:secret"));
    }
}

#[tokio::test]
async fn default_local_storage_writes_without_implicit_public_delivery() {
    use object_store::ObjectStoreExt;
    let directory = tempfile::tempdir().unwrap();
    let config = crate::LocalStorageConfig {
        base_dir: directory.path().display().to_string(),
        ..Default::default()
    };
    let runtime = StorageRuntime::local_async(&config).await.unwrap();
    let key = ObjectKey::chronological(
        "documents",
        ObjectZone::Objects,
        ObjectScope::Tenant(Uuid::new_v4()),
        Utc::now(),
        Uuid::new_v4(),
        "pdf",
    )
    .unwrap();
    let payload = bytes::Bytes::from_static(b"private document");
    runtime
        .objects
        .put(key.as_path(), payload.clone().into())
        .await
        .unwrap();
    assert_eq!(
        runtime
            .objects
            .get(key.as_path())
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap(),
        payload
    );
    assert!(runtime.public_url(key.as_path()).is_none());
}

#[test]
fn portable_keys_reject_device_aliases_and_non_four_digit_years() {
    let tenant_id = Uuid::new_v4();
    let now = Utc::now();
    let id = Uuid::new_v4();
    let digest = "a".repeat(64);
    for reserved in ["con", "prn", "aux", "nul", "com1", "com9", "lpt1", "lpt9"] {
        assert!(matches!(
            DigestObjectKey::sha256(reserved, ObjectScope::Platform, &digest),
            Err(KeyError::InvalidSegment {
                name: "namespace",
                ..
            })
        ));
        assert!(matches!(
            ObjectKey::chronological(
                "media",
                ObjectZone::Objects,
                ObjectScope::TenantModule {
                    tenant_id,
                    module: reserved.to_string()
                },
                now,
                id,
                "bin"
            ),
            Err(KeyError::InvalidSegment { name: "module", .. })
        ));
    }
    for year in [-1, 0, 10000] {
        let date = Utc.with_ymd_and_hms(year, 1, 1, 0, 0, 0).unwrap();
        assert!(matches!(
            ObjectKey::chronological(
                "media",
                ObjectZone::Objects,
                ObjectScope::Tenant(tenant_id),
                date,
                id,
                "bin"
            ),
            Err(KeyError::InvalidSegment { name: "year", .. })
        ));
    }
    assert!(DigestObjectKey::sha256("company", ObjectScope::Platform, &digest).is_ok());
}

#[tokio::test]
async fn signed_url_admission_rejects_empty_keys_and_invalid_lifetimes() {
    use std::time::Duration;
    let runtime = StorageRuntime::in_memory();
    let path = Path::from("documents/objects/platform/example.pdf");
    for ttl in [
        Duration::ZERO,
        Duration::from_millis(999),
        Duration::from_secs(604_801),
    ] {
        assert!(runtime.signed_download_url(&path, ttl).await.is_err());
        assert!(runtime.signed_upload_url(&path, ttl).await.is_err());
    }
    let empty = Path::from("");
    assert!(
        runtime
            .signed_download_url(&empty, Duration::from_secs(60))
            .await
            .is_err()
    );
    assert!(
        runtime
            .signed_upload_url(&empty, Duration::from_secs(60))
            .await
            .is_err()
    );
    for ttl in [Duration::from_secs(1), Duration::from_secs(604_800)] {
        assert!(
            runtime
                .signed_download_url(&path, ttl)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            runtime
                .signed_upload_url(&path, ttl)
                .await
                .unwrap()
                .is_none()
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn local_root_bootstrap_rejects_symlinks_and_writable_roots() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("target");
    std::fs::create_dir(&target).unwrap();
    let alias = directory.path().join("alias");
    symlink(&target, &alias).unwrap();
    let config = |base_dir: String| crate::LocalStorageConfig {
        base_dir,
        ..Default::default()
    };
    for base in [alias.display().to_string(), format!("{}/", alias.display())] {
        assert!(StorageRuntime::local(&config(base.clone())).is_err());
        assert!(StorageRuntime::local_async(&config(base)).await.is_err());
    }
    let dangling = directory.path().join("dangling");
    let missing = directory.path().join("must-not-exist");
    symlink(&missing, &dangling).unwrap();
    assert!(StorageRuntime::local(&config(dangling.display().to_string())).is_err());
    assert!(!missing.exists());

    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(StorageRuntime::local(&config(target.display().to_string())).is_err());
    assert!(
        StorageRuntime::local_async(&config(target.display().to_string()))
            .await
            .is_err()
    );

    let fresh = directory.path().join("fresh").join("storage");
    StorageRuntime::local_async(&config(fresh.display().to_string()))
        .await
        .unwrap();
    assert_eq!(
        std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o077,
        0
    );
    assert!(StorageRuntime::local(&config("/".to_string())).is_err());
}

#[test]
fn local_root_cannot_be_a_regular_file() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("not-a-directory");
    std::fs::write(&file, b"unchanged").unwrap();
    let config = crate::LocalStorageConfig {
        base_dir: file.display().to_string(),
        ..Default::default()
    };
    assert!(StorageRuntime::local(&config).is_err());
    assert_eq!(std::fs::read(file).unwrap(), b"unchanged");
}
