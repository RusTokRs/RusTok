//! Offline packing and verification of PostgreSQL + Storage backups. Never restores.

mod capture;
mod pack;

pub use capture::capture_quiesced;
pub use pack::pack;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io::Read};

const FORMAT_VERSION: u32 = 1;
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const MAX_OBJECTS: usize = 100_000;
const MAX_TRAILER_BYTES: u64 = 64 * 1024;
const DUMP_MAGIC: &[u8] = b"PGDMP";

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format_version: u32,
    pub source_release: String,
    pub postgres_major: u16,
    pub database: Payload,
    pub objects: Vec<StorageObject>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Payload {
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StorageObject {
    /// Logical Storage namespace, never a credential or provider endpoint.
    pub store: String,
    /// Storage object key, never a path to extract on the filesystem.
    pub key: String,
    pub source_version: Option<String>,
    pub payload: Payload,
}

/// Validate structure and payload digests without opening any destination.
/// This proves byte integrity, not archive provenance or database/Storage consistency.
pub fn verify(reader: impl Read) -> Result<Manifest> {
    let mut archive = tar::Archive::new(reader);
    let manifest = {
        let mut entries = archive.entries()?.raw(true);
        let mut database = entries.next().context("missing PostgreSQL payload")??;
        check_entry(&database, b"postgres.dump")?;
        let database = hash(&mut database, DUMP_MAGIC).context("invalid PostgreSQL payload")?;

        let mut objects = Vec::new();
        let manifest = loop {
            let mut entry = entries.next().context("missing manifest")??;
            if entry.path_bytes().as_ref() == b"manifest.json" {
                check_entry(&entry, b"manifest.json")?;
                ensure!(entry.size() <= MAX_MANIFEST_BYTES, "manifest too large");
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes)?;
                break serde_json::from_slice::<Manifest>(&bytes).context("invalid manifest")?;
            }
            let index = objects.len();
            ensure!(index < MAX_OBJECTS, "too many Storage objects");
            check_entry(&entry, object_entry_name(index).as_bytes())?;
            objects
                .push(hash(&mut entry, b"").with_context(|| format!("Storage payload {index}"))?);
        };
        ensure!(
            entries.next().transpose()?.is_none(),
            "entry after manifest"
        );
        ensure!(
            manifest.format_version == FORMAT_VERSION,
            "unsupported backup format"
        );
        ensure!(
            valid_label(&manifest.source_release, 128) && manifest.postgres_major > 0,
            "invalid source release or PostgreSQL major"
        );
        ensure!(
            manifest.database == database,
            "PostgreSQL payload digest or size mismatch"
        );
        ensure!(
            manifest.objects.len() == objects.len(),
            "Storage payload count mismatch"
        );
        let mut keys = BTreeSet::new();
        for (index, (object, actual)) in manifest.objects.iter().zip(objects).enumerate() {
            check_storage_identity(
                &object.store,
                &object.key,
                object.source_version.as_deref(),
                index,
            )?;
            ensure!(
                keys.insert((&object.store, &object.key)),
                "duplicate Storage key at entry {index}"
            );
            ensure!(
                object.payload == actual,
                "Storage payload {index} digest or size mismatch"
            );
        }
        manifest
    };
    // tar stops at the first zero block. Require the second and reject appended
    // archives or hidden payloads; tolerate ordinary tar record padding.
    let mut trailer = Vec::new();
    archive
        .into_inner()
        .take(MAX_TRAILER_BYTES + 1)
        .read_to_end(&mut trailer)?;
    ensure!(
        (512..=MAX_TRAILER_BYTES as usize).contains(&trailer.len())
            && trailer.len().is_multiple_of(512)
            && trailer.iter().all(|&byte| byte == 0),
        "invalid tar terminator"
    );
    Ok(manifest)
}

fn object_entry_name(index: usize) -> String {
    format!("objects/{index:08}")
}

fn valid_label(value: &str, max_len: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max_len && !value.chars().any(char::is_control)
}

fn check_storage_identity(
    store: &str,
    key: &str,
    source_version: Option<&str>,
    index: usize,
) -> Result<()> {
    ensure!(
        valid_label(store, 128)
            && valid_label(key, 1024)
            && source_version.is_none_or(|v| valid_label(v, 1024)),
        "invalid Storage identity at entry {index}"
    );
    Ok(())
}

fn check_entry<R: Read>(entry: &tar::Entry<'_, R>, name: &[u8]) -> Result<()> {
    ensure!(
        entry.header().entry_type().is_file() && entry.path_bytes().as_ref() == name,
        "unexpected archive entry; expected {}",
        String::from_utf8_lossy(name)
    );
    Ok(())
}

fn hash(mut reader: impl Read, prefix: &[u8]) -> Result<Payload> {
    let mut hasher = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    reader.read_exact(&mut buffer[..prefix.len()])?;
    ensure!(
        buffer[..prefix.len()] == *prefix,
        "unexpected payload signature"
    );
    hasher.update(prefix);
    let mut bytes = prefix.len() as u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        bytes = bytes
            .checked_add(read as u64)
            .context("payload too large")?;
        hasher.update(&buffer[..read]);
    }
    Ok(Payload {
        bytes,
        sha256: hex::encode(hasher.finalize()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn append(builder: &mut tar::Builder<Vec<u8>>, name: &str, data: &[u8]) {
        let mut header = tar::Header::new_ustar();
        header.set_mode(0o600);
        header.set_size(data.len() as u64);
        builder.append_data(&mut header, name, data).unwrap();
    }

    fn fixture(data: &[u8], duplicate: bool) -> Vec<u8> {
        let database = b"PGDMPexample";
        let mut builder = tar::Builder::new(Vec::new());
        append(&mut builder, "postgres.dump", database);
        append(&mut builder, "objects/00000000", data);
        if duplicate {
            append(&mut builder, "objects/00000001", data);
        }
        let manifest = Manifest {
            format_version: 1,
            source_release: "example".into(),
            postgres_major: 16,
            database: hash(&database[..], b"").unwrap(),
            objects: (0..if duplicate { 2 } else { 1 })
                .map(|_| StorageObject {
                    store: "media".into(),
                    key: "attachments/hello".into(),
                    source_version: None,
                    payload: hash(&b"hello"[..], b"").unwrap(),
                })
                .collect(),
        };
        append(
            &mut builder,
            "manifest.json",
            &serde_json::to_vec(&manifest).unwrap(),
        );
        builder.into_inner().unwrap()
    }

    #[test]
    fn verifies_an_archive_without_extracting() {
        let bytes = fixture(b"hello", false);
        let manifest = verify(bytes.as_slice()).unwrap();
        assert_eq!(manifest.objects[0].key, "attachments/hello");
    }

    #[test]
    fn rejects_corruption_duplicate_keys_and_bad_terminators() {
        assert!(verify(fixture(b"world", false).as_slice()).is_err());
        assert!(verify(fixture(b"hello", true).as_slice()).is_err());
        let mut bytes = fixture(b"hello", false);
        assert!(verify(&bytes[..bytes.len() - 512]).is_err());
        bytes.extend_from_slice(b"trailing");
        assert!(verify(bytes.as_slice()).is_err());
    }
}
