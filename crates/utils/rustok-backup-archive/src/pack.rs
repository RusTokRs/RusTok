use super::{
    CompositionPassport, MAX_MANIFEST_BYTES, MAX_OBJECTS, Manifest, MigrationJournal, Payload,
    StorageObject, valid_label, verify,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{BufReader, BufWriter, Read, Write},
    path::Path,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureInventory {
    source_release: Option<String>,
    postgres_major: u16,
    objects: Vec<Object>,
}

pub(crate) struct Capture {
    source_release: Option<String>,
    pub(crate) postgres_major: u16,
    objects: Vec<Object>,
    composition: CompositionPassport,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Object {
    store: String,
    key: String,
    source_version: Option<String>,
}

/// Pack a private, immutable staging directory. This operation does not take
/// a live database snapshot or synchronize it with Storage by itself.
pub fn pack(staging: &Path, destination: &Path) -> Result<Manifest> {
    pack_from_dump(
        staging,
        &staging.join("postgres.dump"),
        destination,
        read_capture(staging)?,
        MigrationJournal::read(&staging.join("migration-journal.json"))?,
    )
}

pub(crate) fn read_capture(staging: &Path) -> Result<Capture> {
    let mut description = Vec::new();
    open_regular(&staging.join("capture.json"))?
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut description)?;
    ensure!(
        description.len() as u64 <= MAX_MANIFEST_BYTES,
        "capture inventory too large"
    );
    let inventory: CaptureInventory =
        serde_json::from_slice(&description).context("invalid capture inventory")?;
    let capture = Capture {
        source_release: inventory.source_release,
        postgres_major: inventory.postgres_major,
        objects: inventory.objects,
        composition: CompositionPassport::read(&staging.join("modules.toml"))
            .context("read declared source composition")?,
    };
    ensure!(
        capture
            .source_release
            .as_deref()
            .is_none_or(|label| valid_label(label, 128))
            && capture.postgres_major > 0,
        "invalid source release or PostgreSQL major"
    );
    ensure!(
        capture.objects.len() <= MAX_OBJECTS,
        "too many Storage objects"
    );
    let mut keys = BTreeSet::new();
    for (index, object) in capture.objects.iter().enumerate() {
        super::check_storage_identity(
            &object.store,
            &object.key,
            object.source_version.as_deref(),
            index,
        )?;
        ensure!(
            keys.insert((&object.store, &object.key)),
            "duplicate Storage key at entry {index}"
        );
    }
    check_staged_objects(&staging.join("objects"), capture.objects.len())?;
    Ok(capture)
}

pub(crate) fn destination_parent(destination: &Path) -> &Path {
    destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

pub(crate) fn pack_from_dump(
    staging: &Path,
    dump: &Path,
    destination: &Path,
    capture: Capture,
    migration_journal: MigrationJournal,
) -> Result<Manifest> {
    let identity_evidence = crate::IdentityEvidence::read(staging, None, &migration_journal)?;
    let parent = destination_parent(destination);
    let mut temp = tempfile::Builder::new()
        .prefix(".rustok-backup-")
        .tempfile_in(parent)
        .context("create private temporary archive")?;
    {
        let mut writer = BufWriter::new(temp.as_file_mut());
        let mut archive = tar::Builder::new(&mut writer);
        let database = append_file(&mut archive, dump, "postgres.dump")?;
        let mut objects = Vec::with_capacity(capture.objects.len());
        for (index, object) in capture.objects.into_iter().enumerate() {
            let name = super::object_entry_name(index);
            let payload = append_file(&mut archive, &staging.join(&name), &name)?;
            objects.push(StorageObject {
                store: object.store,
                key: object.key,
                source_version: object.source_version,
                payload,
            });
        }
        let manifest = Manifest {
            format_version: super::FORMAT_VERSION,
            source_release: capture.source_release,
            postgres_major: capture.postgres_major,
            composition: capture.composition,
            migration_journal,
            identity_evidence,
            database,
            objects,
        };
        let manifest = serde_json::to_vec(&manifest)?;
        ensure!(
            manifest.len() as u64 <= MAX_MANIFEST_BYTES,
            "manifest too large"
        );
        archive.append_data(
            &mut header(manifest.len() as u64),
            "manifest.json",
            manifest.as_slice(),
        )?;
        archive.into_inner()?.flush()?;
    }
    // Verify the finished bytes using the same path as a future restore would.
    let manifest = verify(BufReader::new(temp.reopen()?)).context("verify staged archive")?;
    temp.as_file()
        .sync_all()
        .context("flush verified archive")?;
    temp.persist_noclobber(destination)
        .context("publish archive without overwriting destination")?;
    Ok(manifest)
}

pub(crate) fn open_regular(path: &Path) -> Result<File> {
    // The staging tree belongs to the trusted capture process, not an archive.
    ensure!(
        fs::symlink_metadata(path)
            .with_context(|| format!("inspect {}", path.display()))?
            .is_file(),
        "expected a regular staging file: {}",
        path.display()
    );
    File::open(path).with_context(|| format!("open {}", path.display()))
}

fn check_staged_objects(directory: &Path, expected: usize) -> Result<()> {
    match fs::symlink_metadata(directory) {
        Ok(meta) => ensure!(meta.is_dir(), "expected a Storage staging directory"),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound && expected == 0 => return Ok(()),
        Err(err) => return Err(err).context("inspect Storage staging directory"),
    }
    let mut count = 0;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().context("invalid Storage staging file name")?;
        ensure!(
            name.len() == 8
                && name.bytes().all(|b| b.is_ascii_digit())
                && name.parse::<usize>()? < expected
                && entry.file_type()?.is_file(),
            "unexpected file in Storage staging directory"
        );
        count += 1;
    }
    ensure!(
        count == expected,
        "Storage staging file count does not match inventory"
    );
    Ok(())
}

fn header(size: u64) -> tar::Header {
    let mut header = tar::Header::new_ustar();
    header.set_mode(0o600);
    header.set_size(size);
    header
}

fn append_file<W: Write>(
    archive: &mut tar::Builder<W>,
    path: &Path,
    name: &str,
) -> Result<Payload> {
    let mut file = open_regular(path)?;
    let size = file.metadata()?.len();
    let mut source = HashReader {
        stream: (&mut file).take(size),
        hasher: Sha256::new(),
    };
    archive
        .append_data(&mut header(size), name, &mut source)
        .with_context(|| format!("pack {name}"))?;
    ensure!(
        source.stream.limit() == 0,
        "staging file shrank while packing: {name}"
    );
    let payload = Payload {
        bytes: size,
        sha256: hex::encode(source.hasher.finalize()),
    };
    ensure!(
        file.read(&mut [0])? == 0,
        "staging file grew while packing: {name}"
    );
    Ok(payload)
}

struct HashReader<R> {
    stream: R,
    hasher: Sha256,
}

impl<R: Read> Read for HashReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.stream.read(buffer)?;
        self.hasher.update(&buffer[..read]);
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_and_verifies_without_overwriting_an_archive() {
        let root = tempfile::tempdir().unwrap();
        let staging = root.path().join("staging");
        fs::create_dir_all(staging.join("objects")).unwrap();
        fs::write(staging.join("postgres.dump"), b"PGDMPsample").unwrap();
        fs::write(staging.join("objects/00000000"), b"attachment").unwrap();
        fs::write(staging.join("capture.json"), br#"{"source_release":"test","postgres_major":16,"objects":[{"store":"media","key":"photo.jpg","source_version":"old"}]}"#).unwrap();
        let destination = root.path().join("archive.tar");
        assert!(pack(&staging, &destination).is_err());
        assert!(!destination.exists());
        fs::write(
            staging.join("modules.toml"),
            b"schema=2\n[modules]\nmedia={crate='rustok-media'}",
        )
        .unwrap();
        assert!(pack(&staging, &destination).is_err());
        assert!(!destination.exists());
        let journal = MigrationJournal::new(vec![crate::AppliedMigration {
            version: "m_fixture".into(),
            applied_at: 1,
        }])
        .unwrap();
        fs::write(
            staging.join("migration-journal.json"),
            serde_json::to_vec(&journal).unwrap(),
        )
        .unwrap();
        let result = pack(&staging, &destination).unwrap();
        assert_eq!(result.migration_journal, journal);
        assert_eq!(result.objects[0].key, "photo.jpg");
        let bytes = fs::read(&destination).unwrap();
        assert!(pack(&staging, &destination).is_err());
        assert_eq!(fs::read(&destination).unwrap(), bytes);
        fs::write(staging.join("objects/00000001"), b"unlisted").unwrap();
        let other = root.path().join("other.tar");
        assert!(pack(&staging, &other).is_err());
        assert!(!other.exists());
    }
}
