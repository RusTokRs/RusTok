use std::io;

use bytes::Bytes;
use chrono::Utc;
use futures_util::TryStreamExt;
use object_store::{ObjectStoreExt, PutMode, PutOptions, path::Path};
use rustok_storage::{LocalStorageConfig, ObjectKey, ObjectScope, ObjectZone, StorageRuntime};
use uuid::Uuid;

async fn exercise_runtime(runtime: &StorageRuntime) {
    let root = format!("conformance/{}/", Uuid::new_v4());
    let object = Path::from(format!("{root}object.bin"));
    let multipart = Path::from(format!("{root}aborted.bin"));
    let payload = Bytes::from_static(b"rustok-object-store-conformance");

    runtime
        .objects
        .put_opts(
            &object,
            payload.clone().into(),
            PutOptions {
                mode: PutMode::Create,
                ..runtime.put_options("application/octet-stream")
            },
        )
        .await
        .expect("conditional create should store a new object");
    let duplicate = runtime
        .objects
        .put_opts(
            &object,
            payload.clone().into(),
            PutOptions {
                mode: PutMode::Create,
                ..runtime.put_options("application/octet-stream")
            },
        )
        .await
        .expect_err("conditional create should reject an existing object");
    assert!(matches!(
        duplicate,
        object_store::Error::AlreadyExists { .. } | object_store::Error::Precondition { .. }
    ));

    let bytes = runtime
        .objects
        .get(&object)
        .await
        .expect("object should be readable")
        .bytes()
        .await
        .expect("object body should be readable");
    assert_eq!(bytes, payload);
    let listed = runtime
        .objects
        .list(Some(&Path::from(root.as_str())))
        .try_collect::<Vec<_>>()
        .await
        .expect("prefix listing should succeed");
    assert!(listed.iter().any(|meta| meta.location == object));

    let mut upload = runtime
        .objects
        .put_multipart(&multipart)
        .await
        .expect("multipart upload should start");
    upload
        .put_part(Bytes::from(vec![7_u8; 5 * 1024 * 1024]).into())
        .await
        .expect("multipart part should upload");
    upload.abort().await.expect("multipart upload should abort");
    assert!(matches!(
        runtime.objects.head(&multipart).await,
        Err(object_store::Error::NotFound { .. })
    ));

    runtime
        .objects
        .delete(&object)
        .await
        .expect("test object should delete");
}

type FenceResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

async fn exercise_expiry_fence(runtime: &StorageRuntime) -> FenceResult {
    let tenant = ObjectScope::Tenant(Uuid::new_v4());
    // Use the real namespace under a random, synthetic tenant so the probe
    // exercises the storage policy without touching any live artifact.
    let key = || {
        ObjectKey::chronological(
            "translation-exchange",
            ObjectZone::Objects,
            tenant.clone(),
            Utc::now(),
            Uuid::new_v4(),
            "json",
        )
    };
    let written_first = key()?.into_path();
    let expired_first = key()?.into_path();

    let result: FenceResult = async {
        let payload = Bytes::from_static(b"synthetic interchange conformance payload");
        let create = || PutOptions {
            mode: PutMode::Create,
            ..runtime.put_options("application/json")
        };
        runtime
            .objects
            .put_opts(&written_first, payload.clone().into(), create())
            .await?;

        for object in [&written_first, &expired_first] {
            runtime
                .objects
                .put_opts(
                    object,
                    Bytes::new().into(),
                    runtime.put_options("application/octet-stream"),
                )
                .await?;
            match runtime
                .objects
                .put_opts(object, payload.clone().into(), create())
                .await
            {
                Err(
                    object_store::Error::AlreadyExists { .. }
                    | object_store::Error::Precondition { .. },
                ) => {}
                Err(error) => return Err(error.into()),
                Ok(_) => return Err(io::Error::other("late create overwrote the marker").into()),
            }
            if !runtime.objects.get(object).await?.bytes().await?.is_empty() {
                return Err(io::Error::other("expiry marker still contains payload bytes").into());
            }
        }
        Ok(())
    }
    .await;

    // Always clean both synthetic keys, including on an unsupported backend.
    // These are probe keys, not live marker keys.
    let mut cleanup_result: FenceResult = Ok(());
    for object in [&written_first, &expired_first] {
        match runtime.objects.delete(object).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => {}
            Err(error) => cleanup_result = Err(error.into()),
        }
    }
    result.and(cleanup_result)
}

#[tokio::test]
async fn local_backend_conforms_to_required_object_operations() {
    let directory = tempfile::tempdir().expect("temporary directory should be created");
    let runtime = StorageRuntime::local(&LocalStorageConfig {
        base_dir: directory.path().display().to_string(),
        base_url: "/media".to_string(),
        fsync: false,
    })
    .expect("local runtime should initialize");
    exercise_runtime(&runtime).await;
    exercise_expiry_fence(&runtime)
        .await
        .expect("local backend must fence expired interchange artifacts");
    assert!(
        runtime
            .signed_upload_url(&Path::from("unsigned"), std::time::Duration::from_secs(60))
            .await
            .expect("local signer lookup should succeed")
            .is_none()
    );
}

#[cfg(feature = "s3")]
#[tokio::test]
#[allow(clippy::print_stderr)]
async fn s3_compatible_backend_conforms_when_environment_is_configured() {
    let Some(endpoint) = std::env::var("RUSTOK_TEST_S3_ENDPOINT").ok() else {
        eprintln!("skipping S3 conformance: RUSTOK_TEST_S3_ENDPOINT is not set");
        return;
    };
    let bucket = std::env::var("RUSTOK_TEST_S3_BUCKET")
        .unwrap_or_else(|_| "rustok-media-test".to_string());
    let runtime = s3_runtime(endpoint, bucket).await;
    exercise_runtime(&runtime).await;
    let path = Path::from("conformance/signed-put.bin");
    let upload_url = runtime
        .signed_upload_url(&path, std::time::Duration::from_secs(60))
        .await
        .expect("signed PUT should succeed")
        .expect("S3 runtime should provide a signer");
    let download_url = runtime
        .signed_download_url(&path, std::time::Duration::from_secs(60))
        .await
        .expect("signed GET should succeed")
        .expect("S3 runtime should provide a signer");
    assert!(upload_url.contains("X-Amz-Signature="));
    assert!(download_url.contains("X-Amz-Signature="));
}

#[cfg(feature = "s3")]
#[tokio::test]
#[ignore = "requires an explicitly configured S3-compatible test bucket"]
async fn s3_translation_expiry_fence_conforms() -> FenceResult {
    let required = |key| {
        std::env::var(key)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| io::Error::other(format!("{key} must be set")))
    };
    let endpoint = required("RUSTOK_TEST_S3_ENDPOINT")?;
    let bucket = required("RUSTOK_TEST_S3_BUCKET")?;
    required("RUSTOK_TEST_S3_ACCESS_KEY")?;
    required("RUSTOK_TEST_S3_SECRET_KEY")?;
    exercise_expiry_fence(&s3_runtime(endpoint, bucket).await).await
}

#[cfg(feature = "s3")]
async fn s3_runtime(endpoint: String, bucket: String) -> StorageRuntime {
    let allow_http = endpoint.starts_with("http://");
    StorageRuntime::from_config(&rustok_storage::StorageConfig {
        driver: rustok_storage::StorageDriver::S3,
        local: LocalStorageConfig::default(),
        s3: rustok_storage::S3StorageConfig {
            bucket,
            region: Some(
                std::env::var("RUSTOK_TEST_S3_REGION").unwrap_or_else(|_| "us-east-1".to_string()),
            ),
            endpoint_url: Some(endpoint),
            access_key_id: Some(
                std::env::var("RUSTOK_TEST_S3_ACCESS_KEY")
                    .unwrap_or_else(|_| "rustok-test".to_string()),
            ),
            secret_access_key: Some(
                std::env::var("RUSTOK_TEST_S3_SECRET_KEY")
                    .unwrap_or_else(|_| "rustok-test-secret".to_string()),
            ),
            session_token: None,
            public_base_url: None,
            allow_http,
            virtual_hosted_style_request: false,
        },
    })
    .await
    .expect("S3-compatible runtime should initialize")
}
