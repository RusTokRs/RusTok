use crate::{StorageObject, object_entry_name, private_tempdir, stage_verified};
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
pub fn restore_local_storage(reader: impl Read, private_parent: &Path) -> Result<PathBuf> {
    let (staged, manifest) = stage_verified(reader, private_parent)?;
    let paths = local_keys(&manifest.objects)?;
    let destination = private_tempdir(private_parent, "rustok-storage-restore-")
        .context("create isolated Local Storage root")?;
    let root = destination
        .path()
        .to_str()
        .context("Local Storage root must be UTF-8")?;
    let runtime = StorageRuntime::local(&LocalStorageConfig {
        base_dir: root.to_owned(),
        base_url: String::new(),
        fsync: true,
    })
    .context("open isolated Local Storage root")?;
    // Isolated operator CLI. No network backend is created and the private
    // destination is kept only after every object passes final readback.
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    executor.block_on(async {
        for (index, (key, object)) in paths.iter().zip(&manifest.objects).enumerate() {
            let input = staged.path().join(object_entry_name(index));
            write_object(runtime.objects.as_ref(), key, &input, object.payload.bytes)
                .await
                .with_context(|| format!("write Storage object {index}"))?;
        }
        for (index, (key, object)) in paths.iter().zip(&manifest.objects).enumerate() {
            let mut stream = runtime
                .objects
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
                digest.update(&chunk);
            }
            ensure!(
                bytes == object.payload.bytes
                    && hex::encode(digest.finalize()) == object.payload.sha256,
                "Storage object {index} differs after readback"
            );
        }
        Ok::<(), anyhow::Error>(())
    })?;
    Ok(destination.keep())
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

fn portable_local_segment(part: &str) -> bool {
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
