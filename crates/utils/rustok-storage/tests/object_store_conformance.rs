use std::io;

use bytes::Bytes;
use chrono::Utc;
use futures_util::TryStreamExt;
use object_store::{ObjectStoreExt, PutMode, PutOptions, path::Path};
use rustok_storage::{LocalStorageConfig, ObjectKey, ObjectScope, ObjectZone, StorageRuntime};
use uuid::Uuid;

type FenceError = Box<dyn std::error::Error + Send + Sync>;
type FenceResult = Result<(), FenceError>;

fn multipart_failure(primary: FenceError, abort: object_store::Result<()>) -> FenceError {
    match abort {
        Ok(()) => primary,
        Err(abort) => io::Error::other(format!(
            "{primary}; aborting the multipart upload also failed: {abort}"
        ))
        .into(),
    }
}

#[test]
fn multipart_failure_reports_primary_and_abort_errors() {
    let primary = || io::Error::other("part failed").into();
    assert_eq!(
        multipart_failure(primary(), Ok(())).to_string(),
        "part failed"
    );
    let error = multipart_failure(
        primary(),
        Err(object_store::Error::Generic {
            store: "test",
            source: Box::new(io::Error::other("abort failed")),
        }),
    );
    assert!(error.to_string().contains("part failed"));
    assert!(error.to_string().contains("abort failed"));
}

async fn exercise_runtime(runtime: &StorageRuntime) -> FenceResult {
    let root = format!("storage-conformance/objects/tenants/{}/", Uuid::new_v4());
    let object = Path::from(format!("{root}object.bin"));
    let aborted = Path::from(format!("{root}aborted.bin"));
    let multipart = Path::from(format!("{root}multipart/completed.bin"));
    let neighbor = Path::from(format!(
        "{}-neighbor/object.bin",
        root.trim_end_matches('/')
    ));
    let sibling = Path::from(format!("{root}multipart/sibling.bin"));
    let result: FenceResult = async {
        let first = Bytes::from_static(b"first conditional creator");
        let second = Bytes::from_static(b"second conditional creator");
        let create = || PutOptions {
            mode: PutMode::Create,
            ..runtime.put_options("application/octet-stream")
        };
        // Two independent handles submit different bytes for one absent key.
        // Exactly one may succeed; the loser must not alter the winner.
        let (left, right) = tokio::join!(
            runtime
                .objects
                .put_opts(&object, first.clone().into(), create()),
            runtime
                .objects
                .put_opts(&object, second.clone().into(), create()),
        );
        let conflict = |error: &object_store::Error| {
            matches!(
                error,
                object_store::Error::AlreadyExists { .. }
                    | object_store::Error::Precondition { .. }
            )
        };
        let winner = match (left, right) {
            (Ok(_), Err(error)) if conflict(&error) => first,
            (Err(error), Ok(_)) if conflict(&error) => second,
            _ => {
                return Err(io::Error::other(
                    "conditional create did not admit exactly one writer",
                )
                .into());
            }
        };
        let stored = runtime.objects.get(&object).await?.bytes().await?;
        if stored != winner {
            return Err(io::Error::other("conditional create lost the winning payload").into());
        }

        // A prefix must be a component boundary, not a raw string prefix.
        runtime
            .objects
            .put(&neighbor, Bytes::from_static(b"neighbor").into())
            .await?;
        let listed = runtime
            .objects
            .list(Some(&Path::from(root.as_str())))
            .try_collect::<Vec<_>>()
            .await?;
        if listed.len() != 1 || listed[0].location != object {
            return Err(
                io::Error::other("prefix listing leaked or omitted a neighboring object").into(),
            );
        }

        // A successful overwrite publishes a whole object. A read admitted
        // before that overwrite must retain its original response snapshot.
        let before = runtime.objects.get(&object).await?;
        let replacement = Bytes::from_static(b"complete replacement object");
        runtime
            .objects
            .put_opts(
                &object,
                replacement.clone().into(),
                runtime.put_options("application/octet-stream"),
            )
            .await?;
        if before.bytes().await? != winner
            || runtime.objects.get(&object).await?.bytes().await? != replacement
        {
            return Err(io::Error::other("overwrite violated object snapshot semantics").into());
        }

        // Test explicit abort and successful multipart publication separately.
        // Both use unique keys and clean up even if a later check fails.
        let first_part = Bytes::from(vec![7_u8; 5 * 1024 * 1024]);
        let tail = Bytes::from_static(b"multipart-tail");
        let mut upload = runtime.objects.put_multipart(&aborted).await?;
        if let Err(error) = upload.put_part(first_part.clone().into()).await {
            return Err(multipart_failure(error.into(), upload.abort().await));
        }
        let hidden = matches!(
            runtime.objects.head(&aborted).await,
            Err(object_store::Error::NotFound { .. })
        );
        upload.abort().await?;
        if !hidden
            || !matches!(
                runtime.objects.head(&aborted).await,
                Err(object_store::Error::NotFound { .. })
            )
        {
            return Err(io::Error::other("aborted multipart upload exposed an object").into());
        }

        // Abort an overwrite, not only a first upload. The previous
        // committed object must stay visible both before and after abort.
        let mut overwrite = runtime.objects.put_multipart(&object).await?;
        let overwrite_check: FenceResult = async {
            overwrite.put_part(first_part.clone().into()).await?;
            if runtime.objects.get(&object).await?.bytes().await? != replacement {
                return Err(io::Error::other(
                    "uncommitted overwrite replaced the published object",
                )
                .into());
            }
            Ok(())
        }
        .await;
        let abort = overwrite.abort().await;
        overwrite_check?;
        abort?;
        if runtime.objects.get(&object).await?.bytes().await? != replacement {
            return Err(io::Error::other("aborted overwrite changed the published object").into());
        }

        // A concurrent delete of a neighboring object must not remove an
        // in-progress multipart upload in the same physical directory.
        runtime
            .objects
            .put(&sibling, Bytes::from_static(b"temporary sibling").into())
            .await?;
        let mut upload = runtime.objects.put_multipart(&multipart).await?;
        let completed: FenceResult = async {
            let (part, deleted) = tokio::join!(
                upload.put_part(first_part.clone().into()),
                runtime.objects.delete(&sibling),
            );
            part?;
            deleted?;
            upload.put_part(tail.clone().into()).await?;
            if !matches!(
                runtime.objects.head(&multipart).await,
                Err(object_store::Error::NotFound { .. })
            ) {
                return Err(io::Error::other("multipart published before completion").into());
            }
            upload.complete().await?;
            Ok(())
        }
        .await;
        if let Err(error) = completed {
            // Completion can be ambiguous. Abort is best-effort; the common
            // cleanup below also removes any visible synthetic object.
            return Err(multipart_failure(error, upload.abort().await));
        }
        let stored = runtime.objects.get(&multipart).await?.bytes().await?;
        if stored.len() != first_part.len() + tail.len()
            || &stored[..first_part.len()] != first_part.as_ref()
            || &stored[first_part.len()..] != tail.as_ref()
        {
            return Err(
                io::Error::other("multipart completion changed bytes or part order").into(),
            );
        }
        let start = first_part.len() as u64 - 2;
        let end = first_part.len() as u64 + 2;
        let range = runtime.objects.get_range(&multipart, start..end).await?;
        if range.as_ref() != [7, 7, b'm', b'u'] {
            return Err(io::Error::other(
                "range read across multipart boundary returned wrong bytes",
            )
            .into());
        }

        runtime.objects.delete(&object).await?;
        if !matches!(
            runtime.objects.head(&object).await,
            Err(object_store::Error::NotFound { .. })
        ) {
            return Err(io::Error::other("deleted object remains readable").into());
        }
        if runtime.objects.get(&neighbor).await?.bytes().await? != Bytes::from_static(b"neighbor") {
            return Err(io::Error::other("deleting a key affected a neighboring prefix").into());
        }
        Ok(())
    }
    .await;

    // Never panic before attempting cleanup of every disposable key.
    let mut cleanup_result: FenceResult = Ok(());
    for key in [&object, &aborted, &multipart, &neighbor, &sibling] {
        match runtime.objects.delete(key).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => {}
            Err(error) => cleanup_result = Err(error.into()),
        }
    }
    result.and(cleanup_result)
}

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
    exercise_runtime(&runtime)
        .await
        .expect("Local object operations must conform");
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

#[tokio::test]
async fn local_fsync_backend_conforms_to_required_object_operations() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = StorageRuntime::local_async(&LocalStorageConfig {
        base_dir: directory.path().display().to_string(),
        fsync: true,
        ..Default::default()
    })
    .await
    .unwrap();
    exercise_runtime(&runtime)
        .await
        .expect("Local fsync object operations must conform");
}

// This subprocess exits without dropping multipart handles. It exercises
// process restart, not a power cut or filesystem-cache loss.
const CRASH_ROOT_ENV: &str = "RUSTOK_STORAGE_CRASH_TEST_ROOT";
const CRASH_FSYNC_ENV: &str = "RUSTOK_STORAGE_CRASH_TEST_FSYNC";
const CRASH_EXIT_CODE: i32 = 73;
const CRASH_PREFIX: &str = "storage-conformance/objects/platform/restart";

#[tokio::test]
#[ignore = "subprocess helper; invoked by local_process_restart_preserves_publication"]
async fn local_process_restart_child() {
    let Ok(root) = std::env::var(CRASH_ROOT_ENV) else {
        // An ordinary --include-ignored run must not terminate its runner.
        return;
    };
    let fsync = std::env::var(CRASH_FSYNC_ENV).expect("parent supplies fsync policy") == "1";
    let runtime = StorageRuntime::local_async(&LocalStorageConfig {
        base_dir: root,
        fsync,
        ..Default::default()
    })
    .await
    .unwrap();
    let committed = Path::from(format!("{CRASH_PREFIX}/committed.bin"));
    let incomplete = Path::from(format!("{CRASH_PREFIX}/incomplete.bin"));
    runtime
        .objects
        .put(&committed, Bytes::from_static(b"committed").into())
        .await
        .unwrap();

    // Neither an abandoned overwrite nor an abandoned first upload may
    // expose partial bytes as a published object.
    let mut overwrite = runtime.objects.put_multipart(&committed).await.unwrap();
    overwrite
        .put_part(Bytes::from_static(b"partial overwrite").into())
        .await
        .unwrap();
    let mut upload = runtime.objects.put_multipart(&incomplete).await.unwrap();
    upload
        .put_part(Bytes::from_static(b"partial upload").into())
        .await
        .unwrap();
    std::process::exit(CRASH_EXIT_CODE);
}

#[tokio::test]
async fn local_process_restart_preserves_publication() {
    for fsync in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("new").join("storage");
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--ignored", "--exact", "local_process_restart_child"])
            .env(CRASH_ROOT_ENV, &root)
            .env(CRASH_FSYNC_ENV, if fsync { "1" } else { "0" })
            .kill_on_drop(true);
        let status = tokio::time::timeout(std::time::Duration::from_secs(30), child.status())
            .await
            .expect("crash helper must exit")
            .unwrap();
        assert_eq!(status.code(), Some(CRASH_EXIT_CODE));

        let runtime = StorageRuntime::local_async(&LocalStorageConfig {
            base_dir: root.display().to_string(),
            fsync,
            ..Default::default()
        })
        .await
        .unwrap();
        let committed = Path::from(format!("{CRASH_PREFIX}/committed.bin"));
        let incomplete = Path::from(format!("{CRASH_PREFIX}/incomplete.bin"));
        let prefix = Path::from(CRASH_PREFIX);
        assert_eq!(
            runtime
                .objects
                .get(&committed)
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap(),
            Bytes::from_static(b"committed")
        );
        assert!(matches!(
            runtime.objects.head(&incomplete).await,
            Err(object_store::Error::NotFound { .. })
        ));
        let listed = runtime
            .objects
            .list(Some(&prefix))
            .try_collect::<Vec<_>>()
            .await
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].location, committed);

        // Adapter staging names are physical siblings, deliberately absent
        // from ObjectStore LIST. Pin the inventory naming assumption against
        // actual process-abandoned multipart uploads, not synthetic names.
        let physical = root.join(CRASH_PREFIX);
        let abandoned = std::fs::read_dir(&physical)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| {
                name.split_once('#').is_some_and(|(_, suffix)| {
                    !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
                })
            })
            .collect::<Vec<_>>();
        assert_eq!(abandoned.len(), 2);
        assert!(
            abandoned
                .iter()
                .any(|name| name.starts_with("committed.bin#"))
        );
        assert!(
            abandoned
                .iter()
                .any(|name| name.starts_with("incomplete.bin#"))
        );

        let replacement = Bytes::from_static(b"recovered upload");
        let mut retry = runtime.objects.put_multipart(&incomplete).await.unwrap();
        retry.put_part(replacement.clone().into()).await.unwrap();
        retry.complete().await.unwrap();
        assert_eq!(
            runtime
                .objects
                .get(&incomplete)
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap(),
            replacement
        );
        assert_eq!(
            runtime
                .objects
                .get(&committed)
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap(),
            Bytes::from_static(b"committed")
        );
    }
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
        .expect("explicit test bucket is required when the S3 endpoint is configured");
    let runtime = s3_runtime(endpoint, bucket).await;
    exercise_runtime(&runtime)
        .await
        .expect("S3 object operations must conform");
    exercise_signed_roundtrip(&runtime)
        .await
        .expect("signed PUT and GET must transfer the expected bytes");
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
async fn exercise_signed_roundtrip(runtime: &StorageRuntime) -> FenceResult {
    let path = ObjectKey::chronological(
        "storage-conformance",
        ObjectZone::Staging,
        ObjectScope::Platform,
        Utc::now(),
        Uuid::new_v4(),
        "bin",
    )?
    .into_path();
    let payload = Bytes::from_static(b"presigned roundtrip payload");
    let result: FenceResult = async {
        let ttl = std::time::Duration::from_secs(60);
        let upload_url = runtime
            .signed_upload_url(&path, ttl)
            .await?
            .ok_or_else(|| io::Error::other("missing S3 PUT signer"))?;
        // Never print bearer URLs in test errors or follow unexpected redirects.
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|_| io::Error::other("could not construct signed URL client"))?;
        let uploaded = client
            .put(upload_url)
            .body(payload.clone())
            .send()
            .await
            .map_err(|_| io::Error::other("signed PUT request failed"))?;
        if !uploaded.status().is_success() {
            return Err(io::Error::other("signed PUT returned a non-success status").into());
        }
        let stored = runtime.objects.get(&path).await?.bytes().await?;
        if stored != payload {
            return Err(io::Error::other("signed PUT stored unexpected bytes").into());
        }
        // Give GET its own full validity window; it must not expire while
        // the earlier PUT and readback are still being checked.
        let download_url = runtime
            .signed_download_url(&path, ttl)
            .await?
            .ok_or_else(|| io::Error::other("missing S3 GET signer"))?;
        let downloaded = client
            .get(download_url)
            .send()
            .await
            .map_err(|_| io::Error::other("signed GET request failed"))?;
        if !downloaded.status().is_success() {
            return Err(io::Error::other("signed GET returned a non-success status").into());
        }
        let body = downloaded
            .bytes()
            .await
            .map_err(|_| io::Error::other("signed GET body failed"))?;
        if body != payload {
            return Err(io::Error::other("signed GET returned unexpected bytes").into());
        }
        Ok(())
    }
    .await;
    let cleanup: FenceResult = match runtime.objects.delete(&path).await {
        Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
        Err(error) => Err(error.into()),
    };
    result.and(cleanup)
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
                    .expect("explicit S3 test access key is required"),
            ),
            secret_access_key: Some(
                std::env::var("RUSTOK_TEST_S3_SECRET_KEY")
                    .expect("explicit S3 test secret key is required"),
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
