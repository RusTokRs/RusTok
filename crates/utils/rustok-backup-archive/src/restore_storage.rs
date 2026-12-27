use crate::{
    StorageObject, object_entry_name, private_tempdir, reviewed_import::ArchiveDigestReader,
    stage_verified, verify,
};
use anyhow::{Context, Result, bail, ensure};
use futures_util::TryStreamExt;
use rustok_storage::{
    LocalStorageConfig, StorageRuntime,
    object_store::{
        self, ObjectStore, ObjectStoreExt, PutMode, PutOptions, PutPayload,
        path::Path as ObjectPath,
    },
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::Read,
    path::{Path, PathBuf},
};
use tokio::io::AsyncReadExt;

const PART_BYTES: usize = 8 * 1024 * 1024;

/// Rebuild one local Storage root without changing any configured serving root.
pub async fn restore_local_storage(
    reader: impl Read + Send + 'static,
    private_parent: &Path,
) -> Result<PathBuf> {
    let private_parent = private_parent.to_path_buf();
    let (staged, manifest, paths, destination) = tokio::task::spawn_blocking(move || {
        let (staged, manifest) = stage_verified(reader, &private_parent)?;
        let paths = local_keys(&manifest.objects)?;
        let destination = private_tempdir(&private_parent, "rustok-storage-restore-")
            .context("create isolated Local Storage root")?;
        Ok::<_, anyhow::Error>((staged, manifest, paths, destination))
    })
    .await
    .context("join isolated Storage staging")??;
    let root = destination
        .path()
        .to_str()
        .context("Local Storage root must be UTF-8")?;
    let runtime = StorageRuntime::local_async(&LocalStorageConfig {
        base_dir: root.to_owned(),
        base_url: String::new(),
        fsync: true,
    })
    .await
    .context("open isolated Local Storage root")?;
    // The caller owns the async runtime. No network backend is created, and
    // the private destination is retained only after every object passes.
    for (index, (key, object)) in paths.iter().zip(&manifest.objects).enumerate() {
        let input = staged.path().join(object_entry_name(index));
        write_object(runtime.objects.as_ref(), key, &input, object.payload.bytes)
            .await
            .with_context(|| format!("write Storage object {index}"))?;
    }
    verify_objects(runtime.objects.as_ref(), &paths, &manifest.objects).await?;
    Ok(destination.keep())
}

pub use rustok_migrations::execution::LocalStorageVerification;

/// Verify the archive's exact digest before opening the existing root.
/// The operator must keep all writers and mount changes fenced for the
/// entire observation. This is not proof of quiescence or storage authority.
pub async fn verify_local_storage(
    reader: impl Read + Send + 'static,
    root: &Path,
    expected_archive_sha256: &str,
) -> Result<LocalStorageVerification> {
    let expected_archive_sha256 = expected_archive_sha256.to_owned();
    let (manifest, archive_sha256, paths) = tokio::task::spawn_blocking(move || {
        let mut reader = ArchiveDigestReader::new(reader);
        let manifest = verify(&mut reader)?;
        let archive_sha256 = reader.finish();
        ensure!(
            archive_sha256 == expected_archive_sha256,
            "archive differs from reviewed recovery point"
        );
        let paths = local_keys(&manifest.objects)?;
        Ok::<_, anyhow::Error>((manifest, archive_sha256, paths))
    })
    .await
    .context("join archive verification")??;
    #[cfg(unix)]
    {
        use std::{
            fs,
            os::unix::fs::{MetadataExt, PermissionsExt},
        };
        let root = root.components().collect::<PathBuf>();
        let (root, canonical, identity, paths, store) = tokio::task::spawn_blocking(move || {
            let meta = fs::symlink_metadata(&root)?;
            ensure!(
                meta.is_dir() && meta.permissions().mode() & 0o077 == 0,
                "verification requires an existing private real Local Storage root"
            );
            let canonical = fs::canonicalize(&root)?;
            ensure!(
                canonical.parent().is_some(),
                "filesystem root is not a restore target"
            );
            let identity = (meta.dev(), meta.ino());
            inspect_tree(&canonical, identity, &paths)?;
            // The native read adapter opens an existing prefix, rather
            // than provisioning a configured runtime root.
            let store = object_store::local::LocalFileSystem::new_with_prefix(&canonical)?;
            Ok::<_, anyhow::Error>((root, canonical, identity, paths, store))
        })
        .await
        .context("join Local Storage tree inspection")??;
        let object_bytes = verify_objects(&store, &paths, &manifest.objects).await?;
        let object_count = paths.len();
        tokio::task::spawn_blocking(move || {
            inspect_tree(&canonical, identity, &paths)?;
            let observed = fs::symlink_metadata(&root)?;
            ensure!(
                observed.is_dir() && (observed.dev(), observed.ino()) == identity,
                "Local Storage root changed during observation"
            );
            Ok::<_, anyhow::Error>(())
        })
        .await
        .context("join final Local Storage tree inspection")??;
        Ok(LocalStorageVerification {
            archive_sha256,
            root_device: identity.0,
            root_inode: identity.1,
            object_count,
            object_bytes,
            archive_objects_match: true,
            owner_references_verified: false,
            serving_authorized: false,
        })
    }
    #[cfg(not(unix))]
    {
        let _ = (root, paths, manifest, archive_sha256);
        bail!("exact Local Storage placement verification requires Unix")
    }
}

// Walk only expected directories, including checking for otherwise hidden
// files or directories that the object-store list API may omit. No symlink,
// hardlink, special file, cross-device path or unrelated object is admitted.
#[cfg(unix)]
fn inspect_tree(root: &Path, identity: (u64, u64), paths: &[ObjectPath]) -> Result<()> {
    use std::{
        collections::BTreeMap,
        fs,
        os::unix::fs::{MetadataExt, PermissionsExt},
    };
    let root_meta = fs::symlink_metadata(root)?;
    ensure!(
        root_meta.is_dir()
            && (root_meta.dev(), root_meta.ino()) == identity
            && root_meta.permissions().mode() & 0o077 == 0,
        "Local Storage root changed during observation"
    );
    let mut expected: BTreeMap<PathBuf, BTreeSet<PathBuf>> = BTreeMap::new();
    let mut files: BTreeSet<PathBuf> = BTreeSet::new();
    expected.entry(PathBuf::new()).or_default();
    // The archive manifest itself is bounded, but materialized directory
    // prefixes can otherwise multiply deeply nested key lengths.
    let mut indexed_bytes = 0_usize;
    let mut indexed_entries = 0_usize;
    for object in paths {
        let raw: &str = object.as_ref();
        let key = PathBuf::from(raw);
        files.insert(key.clone());
        let mut child = key.as_path();
        while let Some(parent) = child.parent() {
            let name = child.file_name().context("invalid Local Storage path")?;
            if !expected
                .entry(parent.to_path_buf())
                .or_default()
                .insert(name.into())
            {
                break;
            }
            indexed_entries += 1;
            indexed_bytes = indexed_bytes
                .checked_add(child.as_os_str().len())
                .context("Local Storage tree index too large")?;
            ensure!(
                indexed_entries <= 200_000 && indexed_bytes <= 64 * 1024 * 1024,
                "Local Storage tree exceeds exact observation bounds"
            );
            child = parent;
        }
    }
    for (dir, names) in expected {
        let directory = root.join(&dir);
        let meta = fs::symlink_metadata(&directory)?;
        ensure!(
            meta.is_dir() && meta.dev() == identity.0 && meta.permissions().mode() & 0o022 == 0,
            "Local Storage directory is linked, writable by others, or on a different device"
        );
        let mut remaining = names;
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let name = PathBuf::from(entry.file_name());
            ensure!(
                remaining.remove(&name),
                "unexpected entry in isolated Local Storage root"
            );
            let relative = dir.join(name);
            let meta = fs::symlink_metadata(entry.path())?;
            ensure!(
                meta.dev() == identity.0 && !meta.file_type().is_symlink(),
                "Local Storage entry crosses a link or device"
            );
            if files.contains(&relative) {
                ensure!(
                    meta.is_file() && meta.nlink() == 1 && meta.permissions().mode() & 0o022 == 0,
                    "Local Storage object is not a single-link regular file protected from other writers"
                );
            } else {
                ensure!(
                    meta.is_dir(),
                    "Local Storage directory is not a real directory"
                );
            }
        }
        ensure!(
            remaining.is_empty(),
            "missing entry in isolated Local Storage root"
        );
    }
    Ok(())
}

async fn verify_objects(
    store: &dyn ObjectStore,
    paths: &[ObjectPath],
    objects: &[StorageObject],
) -> Result<u64> {
    ensure!(
        paths.len() == objects.len(),
        "Storage object inventory differs from resolved keys"
    );
    let mut total = 0_u64;
    for (index, (key, object)) in paths.iter().zip(objects).enumerate() {
        let mut stream = store
            .get(key)
            .await
            .with_context(|| format!("read back Storage object {index}"))?
            .into_stream();
        let mut digest = Sha256::new();
        let mut bytes = 0_u64;
        while let Some(chunk) = stream.try_next().await? {
            bytes = bytes
                .checked_add(chunk.len() as u64)
                .context("Storage object too large")?;
            ensure!(
                bytes <= object.payload.bytes,
                "Storage object {index} exceeds archived length"
            );
            digest.update(&chunk);
        }
        ensure!(
            bytes == object.payload.bytes
                && hex::encode(digest.finalize()) == object.payload.sha256,
            "Storage object {index} differs after readback"
        );
        total = total
            .checked_add(bytes)
            .context("Storage object total too large")?;
    }
    Ok(total)
}

fn local_keys(objects: &[StorageObject]) -> Result<Vec<ObjectPath>> {
    let mut seen = BTreeSet::new();
    let mut paths = Vec::with_capacity(objects.len());
    for (index, object) in objects.iter().enumerate() {
        ensure!(
            object.source_version.is_none(),
            "Storage object {index} needs provider-version reconciliation"
        );
        let parsed = ObjectPath::parse(&object.key)
            .with_context(|| format!("invalid Local Storage key at entry {index}"))?;
        ensure!(
            !parsed.as_ref().is_empty()
                && parsed.as_ref() == object.key
                && object.key.split('/').all(portable_local_segment),
            "noncanonical Local Storage key at entry {index}"
        );
        ensure!(
            seen.insert(parsed.as_ref().to_owned()),
            "duplicate key across Local Storage namespaces at entry {index}"
        );
        paths.push(parsed);
    }
    for (index, path) in paths.iter().enumerate() {
        let key: &str = path.as_ref();
        ensure!(
            key.match_indices('/')
                .all(|(i, _)| !seen.contains(&key[..i])),
            "file and directory key collision at Storage entry {index}"
        );
    }
    Ok(paths)
}

pub(crate) fn portable_local_segment(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default();
    !stem.is_empty()
        && !part.ends_with('.')
        && part.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
        && !matches!(stem, "con" | "prn" | "aux" | "nul")
        && !["com", "lpt"].into_iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
        })
}

async fn write_object(
    store: &dyn ObjectStore,
    key: &ObjectPath,
    input: &Path,
    expected: u64,
) -> Result<()> {
    // The process has exclusive access to the fresh private directory. The
    // lookup also detects aliases (for example case-insensitive filesystems).
    match store.head(key).await {
        Ok(_) => bail!("Local Storage key already exists"),
        Err(object_store::Error::NotFound { .. }) => {}
        Err(error) => return Err(error).context("check destination key"),
    }
    if expected == 0 {
        ensure!(
            tokio::fs::metadata(input).await?.len() == 0,
            "staged empty object changed size"
        );
        store
            .put_opts(
                key,
                PutPayload::default(),
                PutOptions {
                    mode: PutMode::Create,
                    ..Default::default()
                },
            )
            .await?;
        return Ok(());
    }
    let mut file = tokio::fs::File::open(input).await?;
    let mut upload = store.put_multipart(key).await?;
    let result = async {
        let mut remaining = expected;
        let mut buffer = vec![0_u8; PART_BYTES.min(expected.try_into().unwrap_or(usize::MAX))];
        while remaining > 0 {
            let length = remaining.min(buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..length]).await?;
            upload.put_part(buffer[..length].to_vec().into()).await?;
            remaining -= length as u64;
        }
        ensure!(
            file.read(&mut [0_u8]).await? == 0,
            "staged object grew during import"
        );
        upload.complete().await?;
        Ok::<(), anyhow::Error>(())
    }
    .await;
    if let Err(error) = result {
        // Even if abort fails, dropping the isolated root removes its payloads.
        let _abort_result = upload.abort().await;
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(store: &str, key: &str) -> StorageObject {
        StorageObject {
            store: store.into(),
            key: key.into(),
            source_version: None,
            payload: crate::Payload {
                bytes: 0,
                sha256: String::new(),
            },
        }
    }

    #[test]
    fn preserves_keys_but_rejects_local_collisions_and_versioned_objects() {
        let paths = local_keys(&[object("media", "tenant/media/item")]).unwrap();
        assert_eq!(paths[0].as_ref(), "tenant/media/item");
        assert!(local_keys(&[object("media", "../item")]).is_err());
        assert!(local_keys(&[object("media", "folder/con.jpg")]).is_err());
        assert!(local_keys(&[object("media", "item"), object("module", "item")]).is_err());
        assert!(local_keys(&[object("media", "item"), object("module", "item/child")]).is_err());
        let mut versioned = object("media", "item");
        versioned.source_version = Some("version".into());
        assert!(local_keys(&[versioned]).is_err());
    }
}
