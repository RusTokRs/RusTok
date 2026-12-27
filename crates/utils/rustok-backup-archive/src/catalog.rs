//! Typed offline adapter to the Backup-owned digest index.

use crate::{reviewed_import::ArchiveDigestReader, verify};
use anyhow::{Result, ensure};
use rustok_backup::{ArchiveFacts, ArchiveOwnerDeclaration, ArchivePassport};
use std::io::Read;

/// Verify the entire exact tar stream before constructing any catalog facts.
/// An expected digest from trusted operator input is mandatory; structural
/// integrity is not provenance, coordinated capture, or serving authority.
pub fn verified_catalog_facts(reader: impl Read, expected_sha256: &str) -> Result<ArchiveFacts> {
    Ok(verified_catalog_entry(reader, expected_sha256)?.0)
}

/// Verify exact archive bytes and derive both catalog projections together.
pub fn verified_catalog_entry(
    reader: impl Read,
    expected_sha256: &str,
) -> Result<(ArchiveFacts, ArchivePassport)> {
    ensure!(
        expected_sha256.len() == 64
            && expected_sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "invalid expected archive digest"
    );
    let (facts, passport) = catalog_entry(reader)?;
    ensure!(
        facts.archive_sha256 == expected_sha256,
        "archive digest mismatch"
    );
    Ok((facts, passport))
}

pub(crate) fn catalog_entry(reader: impl Read) -> Result<(ArchiveFacts, ArchivePassport)> {
    let mut reader = ArchiveDigestReader::new(reader);
    let manifest = verify(&mut reader)?;
    let archive_bytes = i64::try_from(reader.bytes_read())?;
    let archive_sha256 = reader.finish();
    let registry = manifest
        .identity_evidence
        .as_ref()
        .and_then(|identity| identity.module_registry.as_ref());
    let passport = ArchivePassport {
        archive_sha256: archive_sha256.clone(),
        composition_sha256: manifest.composition.declared_manifest_sha256.clone(),
        migration_journal_sha256: manifest.migration_journal.entries_sha256.clone(),
        migration_count: u32::try_from(manifest.migration_journal.entries.len())?,
        modules: manifest
            .composition
            .modules
            .iter()
            .map(|module| ArchiveOwnerDeclaration {
                slug: module.slug.clone(),
                always_on: module.required || module.runtime == "extension",
                enabled_by_default: module.enabled_by_default,
                declared_version: module.version.clone(),
                registry_version: registry.and_then(|r| {
                    r.modules
                        .binary_search_by(|row| row.slug.cmp(&module.slug))
                        .ok()
                        .map(|i| r.modules[i].version.clone())
                }),
            })
            .collect(),
    };
    Ok((
        ArchiveFacts {
            archive_sha256,
            archive_bytes,
            database_bytes: i64::try_from(manifest.database.bytes)?,
            format_version: i32::try_from(manifest.format_version)?,
            postgres_major: i32::from(manifest.postgres_major),
            composition_sha256: manifest.composition.declared_manifest_sha256,
            module_count: i32::try_from(manifest.composition.modules.len())?,
            object_count: i32::try_from(manifest.objects.len())?,
        },
        passport,
    ))
}
