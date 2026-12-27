//! Typed offline adapter to the Backup-owned digest index.

use crate::{reviewed_import::ArchiveDigestReader, verify};
use anyhow::{Result, ensure};
use rustok_backup::ArchiveFacts;
use std::io::Read;

/// Verify the entire exact tar stream before constructing any catalog facts.
/// An expected digest from trusted operator input is mandatory; structural
/// integrity is not provenance, coordinated capture, or serving authority.
pub fn verified_catalog_facts(reader: impl Read, expected_sha256: &str) -> Result<ArchiveFacts> {
    ensure!(
        expected_sha256.len() == 64
            && expected_sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "invalid expected archive digest"
    );
    let facts = catalog_facts(reader)?;
    ensure!(
        facts.archive_sha256 == expected_sha256,
        "archive digest mismatch"
    );
    Ok(facts)
}

pub(crate) fn catalog_facts(reader: impl Read) -> Result<ArchiveFacts> {
    let mut reader = ArchiveDigestReader::new(reader);
    let manifest = verify(&mut reader)?;
    let archive_bytes = i64::try_from(reader.bytes_read())?;
    let archive_sha256 = reader.finish();
    Ok(ArchiveFacts {
        archive_sha256,
        archive_bytes,
        database_bytes: i64::try_from(manifest.database.bytes)?,
        format_version: i32::try_from(manifest.format_version)?,
        postgres_major: i32::from(manifest.postgres_major),
        composition_sha256: manifest.composition.declared_manifest_sha256,
        module_count: i32::try_from(manifest.composition.modules.len())?,
        object_count: i32::try_from(manifest.objects.len())?,
    })
}
