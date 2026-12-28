//! Offline packing, verification, and restore staging of PostgreSQL + Storage backups.

#[cfg(feature = "catalog-control")]
mod catalog;
#[cfg(feature = "catalog-control")]
pub use catalog::{verified_catalog_entry, verified_catalog_facts};
#[cfg(all(feature = "catalog-control", unix))]
mod database_fence;
#[cfg(all(feature = "catalog-control", unix))]
pub mod docker_drain;
#[cfg(all(feature = "catalog-control", unix))]
pub mod schedule_worker;
#[cfg(all(feature = "catalog-control", unix))]
pub mod scheduled_capture;
#[cfg(all(feature = "catalog-control", unix))]
pub mod vault;

mod capture;
mod composition;
mod identity;
mod journal;
#[cfg(unix)]
pub mod local_capture;
mod pack;
mod restore_db;
mod restore_storage;
mod restored_request;
mod reviewed_import;

pub use capture::capture_quiesced;
pub use composition::{
    CompositionPassport, DeclaredModule, RestoreCompositionPreview, preview as preview_composition,
};
pub use identity::{
    ForwardBlocker, ForwardReview, IdentityEvidence, IdentityPreview, MigrationIdentity,
    MigrationOwner, MigrationSourceEvidence, ModuleVersionChange, RegistryEvidence, RegistryModule,
    preview_identity, review_forward,
};
pub use journal::{
    AppliedMigration, MigrationJournal, MigrationNamePreview, observe_source_journal,
    preview_migration_names,
};
pub use pack::pack;
pub use restore_db::{
    DatabaseRestore, ReviewedDatabaseRestore, restore_database, restore_database_full,
    restore_database_partial,
};
pub use restore_storage::{LocalStorageVerification, restore_local_storage, verify_local_storage};
pub use restored_request::{
    prepare_full_migration_request, prepare_partial_migration_request,
    prepare_standard_scope_review, preview_restored_history,
};
pub use reviewed_import::{
    ExcludedOptionalModule, ReviewedRestorePlan, ReviewedRestorePreview, preview_full_restore,
    preview_partial_restore,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
};

const FORMAT_VERSION: u32 = 3;
const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const MAX_OBJECTS: usize = 100_000;
const MAX_TRAILER_BYTES: u64 = 64 * 1024;
const DUMP_MAGIC: &[u8] = b"PGDMP";

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format_version: u32,
    pub source_release: Option<String>,
    pub postgres_major: u16,
    pub composition: CompositionPassport,
    pub migration_journal: MigrationJournal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_evidence: Option<IdentityEvidence>,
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
    inspect(reader, None)
}

/// Copy the verified PostgreSQL and Storage bytes to a fresh private directory.
/// The caller owns the returned directory. Existing files and live services
/// are never changed. A failed verification does not retain staged files.
pub fn stage_restore(reader: impl Read, private_parent: &Path) -> Result<PathBuf> {
    let (directory, _) = stage_verified(reader, private_parent)?;
    Ok(directory.keep())
}

fn stage_verified(
    reader: impl Read,
    private_parent: &Path,
) -> Result<(tempfile::TempDir, Manifest)> {
    let directory = private_tempdir(private_parent, "rustok-restore-")
        .context("create private restore staging directory")?;
    fs::create_dir(directory.path().join("objects")).context("create Storage staging directory")?;
    let manifest = inspect(reader, Some(directory.path()))?;

    // This inventory is written last, only after all payload and archive checks.
    let mut file = create_private_file(&directory.path().join("manifest.json"))?;
    serde_json::to_writer(&mut file, &manifest).context("write verified restore inventory")?;
    file.sync_all()
        .context("flush verified restore inventory")?;
    Ok((directory, manifest))
}

fn inspect(reader: impl Read, staging: Option<&Path>) -> Result<Manifest> {
    let mut archive = tar::Archive::new(reader);
    let manifest = {
        let mut entries = archive.entries()?.raw(true);
        let mut database = entries.next().context("missing PostgreSQL payload")??;
        let database = read_payload(&mut database, "postgres.dump", DUMP_MAGIC, staging)
            .context("invalid PostgreSQL payload")?;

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
            let name = object_entry_name(index);
            objects.push(
                read_payload(&mut entry, &name, b"", staging)
                    .with_context(|| format!("Storage payload {index}"))?,
            );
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
            manifest
                .source_release
                .as_deref()
                .is_none_or(|label| valid_label(label, 128))
                && manifest.postgres_major > 0,
            "invalid source release or PostgreSQL major"
        );
        manifest
            .composition
            .validate()
            .context("invalid archived composition")?;
        manifest
            .migration_journal
            .validate()
            .context("invalid archived migration journal")?;
        if let Some(evidence) = &manifest.identity_evidence {
            evidence
                .validate(&manifest.migration_journal)
                .context("invalid archived identity evidence")?;
        }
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

fn private_tempdir(parent: &Path, prefix: &str) -> io::Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix).rand_bytes(16);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.tempdir_in(parent)
}

fn create_private_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .context("create private restore staging file")
}

fn read_payload<R: Read>(
    entry: &mut tar::Entry<'_, R>,
    expected_name: &str,
    prefix: &[u8],
    staging: Option<&Path>,
) -> Result<Payload> {
    check_entry(entry, expected_name.as_bytes())?;
    if let Some(directory) = staging {
        // Only protocol-defined filenames enter this join; never a tar path,
        // Storage key, or source version taken from archive metadata.
        let file = create_private_file(&directory.join(expected_name))?;
        let mut writer = BufWriter::new(file);
        let result = hash(entry, prefix, &mut writer)?;
        writer.flush().context("flush staged payload")?;
        writer.get_ref().sync_all().context("sync staged payload")?;
        Ok(result)
    } else {
        hash(entry, prefix, io::sink())
    }
}

fn hash(mut reader: impl Read, prefix: &[u8], mut writer: impl Write) -> Result<Payload> {
    let mut hasher = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    reader.read_exact(&mut buffer[..prefix.len()])?;
    ensure!(
        buffer[..prefix.len()] == *prefix,
        "unexpected payload signature"
    );
    writer.write_all(prefix)?;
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
        writer.write_all(&buffer[..read])?;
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
            format_version: FORMAT_VERSION,
            source_release: None,
            postgres_major: 16,
            composition: CompositionPassport::parse(
                b"schema=2\n[modules]\nmedia={crate='rustok-media'}",
            )
            .unwrap(),
            migration_journal: MigrationJournal::new(vec![AppliedMigration {
                version: "m_fixture".into(),
                applied_at: 1,
            }])
            .unwrap(),
            identity_evidence: None,
            database: hash(&database[..], b"", io::sink()).unwrap(),
            objects: (0..if duplicate { 2 } else { 1 })
                .map(|_| StorageObject {
                    store: "media".into(),
                    key: "attachments/hello".into(),
                    source_version: None,
                    payload: hash(&b"hello"[..], b"", io::sink()).unwrap(),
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

    #[test]
    fn stages_only_verified_payloads_in_new_directories() {
        let parent = tempfile::tempdir().unwrap();
        let bytes = fixture(b"hello", false);
        let staged = stage_restore(bytes.as_slice(), parent.path()).unwrap();
        let second = stage_restore(bytes.as_slice(), parent.path()).unwrap();
        assert_ne!(staged, second);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&staged).unwrap().permissions().mode() & 0o077,
                0
            );
            assert_eq!(
                fs::metadata(staged.join("postgres.dump"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o077,
                0
            );
        }
        assert_eq!(
            fs::read(staged.join("postgres.dump")).unwrap(),
            b"PGDMPexample"
        );
        assert_eq!(fs::read(staged.join("objects/00000000")).unwrap(), b"hello");
        let manifest: Manifest =
            serde_json::from_slice(&fs::read(staged.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest.objects[0].key, "attachments/hello");
        assert!(!staged.join("attachments").exists());
        assert!(stage_restore(fixture(b"world", false).as_slice(), parent.path()).is_err());
        assert_eq!(fs::read_dir(parent.path()).unwrap().count(), 2);
    }
}
