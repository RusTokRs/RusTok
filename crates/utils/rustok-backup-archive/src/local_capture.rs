//! Exact physical Local Storage staging for an already drained installation.
//! Object ownership and the global writer/mount fence remain external.

use crate::{
    MAX_MANIFEST_BYTES, MAX_OBJECTS, create_private_file, object_entry_name,
    pack::{open_regular, read_capture},
    private_tempdir,
    restore_storage::portable_local_segment,
};
use anyhow::{Context, Result, ensure};
use rustok_storage::object_store::path::Path as ObjectPath;
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const MAX_ENTRIES: usize = 200_000;
const MAX_INDEX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct LocalCaptureRoot {
    root: PathBuf,
    device: u64,
    inode: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    directory: bool,
    device: u64,
    inode: u64,
    links: u64,
    mode: u32,
    bytes: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    fn from(meta: &Metadata) -> Self {
        Self {
            directory: meta.is_dir(),
            device: meta.dev(),
            inode: meta.ino(),
            links: meta.nlink(),
            mode: meta.mode(),
            bytes: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

type Inventory = BTreeMap<PathBuf, Stamp>;

impl LocalCaptureRoot {
    pub fn from_env() -> Result<Self> {
        Self::open(
            Path::new(
                &std::env::var_os("RUSTOK_BACKUP_CAPTURE_LOCAL_ROOT")
                    .context("missing Local Storage source root")?,
            ),
            std::env::var("RUSTOK_BACKUP_CAPTURE_LOCAL_DEVICE")?.parse()?,
            std::env::var("RUSTOK_BACKUP_CAPTURE_LOCAL_INODE")?.parse()?,
        )
    }

    pub fn open(root: &Path, device: u64, inode: u64) -> Result<Self> {
        ensure!(
            root.is_absolute() && root.parent().is_some() && fs::canonicalize(root)? == root,
            "Local Storage source must be an existing canonical directory"
        );
        let source = Self {
            root: root.to_path_buf(),
            device,
            inode,
        };
        source.check_root()?;
        Ok(source)
    }

    pub fn path(&self) -> &Path {
        &self.root
    }

    fn check_root(&self) -> Result<Stamp> {
        let meta = fs::symlink_metadata(&self.root)?;
        ensure!(
            fs::canonicalize(&self.root)? == self.root
                && meta.is_dir()
                && meta.permissions().mode() & 0o077 == 0
                && (meta.dev(), meta.ino()) == (self.device, self.inode),
            "Local Storage source identity changed or root is not private"
        );
        Ok(Stamp::from(&meta))
    }

    fn inventory(&self) -> Result<Inventory> {
        let mut found = BTreeMap::new();
        found.insert(PathBuf::new(), self.check_root()?);
        let mut dirs = vec![PathBuf::new()];
        let mut indexed_bytes = 0usize;
        let mut objects = 0usize;
        while let Some(relative) = dirs.pop() {
            let dir = self.root.join(&relative);
            let current = fs::symlink_metadata(&dir)?;
            ensure!(
                current.is_dir() && Stamp::from(&current) == found[&relative],
                "Local Storage directory changed during inventory"
            );
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let name = entry.file_name();
                ensure!(
                    name.to_str().is_some_and(portable_local_segment),
                    "noncanonical or hidden Local Storage entry"
                );
                let key = relative.join(name);
                let text = key.to_str().context("non-UTF-8 Local Storage key")?;
                let parsed = ObjectPath::parse(text)?;
                ensure!(
                    text.len() <= 1024 && parsed.as_ref() == text,
                    "noncanonical Local Storage key"
                );
                let meta = fs::symlink_metadata(entry.path())?;
                ensure!(
                    meta.dev() == self.device
                        && meta.permissions().mode() & 0o022 == 0
                        && (meta.is_dir() || (meta.is_file() && meta.nlink() == 1)),
                    "Local Storage entry is linked, special, cross-device or writable by others"
                );
                indexed_bytes = indexed_bytes
                    .checked_add(text.len())
                    .context("Local Storage index overflow")?;
                ensure!(
                    found.len() < MAX_ENTRIES && indexed_bytes <= MAX_INDEX_BYTES,
                    "Local Storage inventory exceeds bounds"
                );
                if meta.is_dir() {
                    dirs.push(key.clone());
                } else {
                    objects += 1;
                    ensure!(objects <= MAX_OBJECTS, "too many Local Storage objects");
                }
                ensure!(
                    found.insert(key, Stamp::from(&meta)).is_none(),
                    "duplicate Local Storage entry"
                );
            }
        }
        ensure!(
            self.check_root()? == found[&PathBuf::new()],
            "Local Storage root changed during inventory"
        );
        Ok(found)
    }
}

pub struct StagedLocalCapture {
    directory: TempDir,
    source: LocalCaptureRoot,
    inventory: Inventory,
}

impl StagedLocalCapture {
    pub fn path(&self) -> &Path {
        self.directory.path()
    }

    /// Re-observe the exact tree after PostgreSQL capture; this is a change
    /// detector, not proof that all application writers were fenced.
    pub fn verify_unchanged(&self) -> Result<()> {
        ensure!(
            self.source.inventory()? == self.inventory,
            "Local Storage source changed during capture"
        );
        Ok(())
    }
}

fn copy_evidence(evidence: &Path, dest: &Path) -> Result<()> {
    ensure!(
        evidence.is_absolute()
            && fs::canonicalize(evidence)? == evidence
            && fs::symlink_metadata(evidence)?.is_dir(),
        "source evidence must be a real canonical directory"
    );
    for (name, required) in [
        ("modules.toml", true),
        ("module-registry.json", false),
        ("migration-plan.json", false),
        ("migration-source-report.json", false),
    ] {
        let path = evidence.join(name);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound && !required => continue,
            Err(e) => return Err(e.into()),
            Ok(meta) => ensure!(
                meta.is_file() && meta.nlink() == 1 && meta.len() <= MAX_MANIFEST_BYTES,
                "invalid staged source evidence file"
            ),
        }
        let mut bytes = Vec::new();
        open_regular(&path)?
            .take(MAX_MANIFEST_BYTES + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_MANIFEST_BYTES,
            "source evidence exceeds bounds"
        );
        let mut output = create_private_file(&dest.join(name))?;
        output.write_all(&bytes)?;
        output.sync_all()?;
    }
    Ok(())
}

/// Copy every canonical regular object under a pinned private Local Storage
/// root. The shared physical store label is diagnostic; keys are preserved
/// verbatim, including unreferenced data. No owner completeness is inferred.
pub fn stage_local_storage(
    source: LocalCaptureRoot,
    evidence: &Path,
    postgres_major: u16,
    private_parent: &Path,
) -> Result<StagedLocalCapture> {
    ensure!(postgres_major > 0, "invalid PostgreSQL major");
    let evidence_root = fs::canonicalize(evidence)?;
    ensure!(
        !evidence_root.starts_with(source.path()) && !source.path().starts_with(&evidence_root),
        "source evidence and Local Storage must be disjoint"
    );
    let parent = fs::canonicalize(private_parent)?;
    ensure!(
        !parent.starts_with(source.path()),
        "capture staging cannot be placed inside source Storage"
    );
    let inventory = source.inventory()?;
    let directory = private_tempdir(&parent, ".rustok-local-capture-")?;
    let dest = directory.path();
    copy_evidence(evidence, dest)?;
    fs::create_dir(dest.join("objects"))?;
    let mut objects = Vec::new();
    for (key, stamp) in inventory.iter().filter(|(_, stamp)| !stamp.directory) {
        let original = source.path().join(key);
        let before = fs::symlink_metadata(&original)?;
        ensure!(
            before.is_file() && Stamp::from(&before) == *stamp,
            "Local Storage entry changed before copy"
        );
        let input = File::open(&original)?;
        ensure!(
            Stamp::from(&input.metadata()?) == *stamp,
            "Local Storage entry changed during open"
        );
        let mut output = create_private_file(&dest.join(object_entry_name(objects.len())))?;
        let bytes = io::copy(
            &mut (&input).take(
                stamp
                    .bytes
                    .checked_add(1)
                    .context("Storage object size overflow")?,
            ),
            &mut output,
        )?;
        ensure!(
            bytes == stamp.bytes
                && Stamp::from(&input.metadata()?) == *stamp
                && Stamp::from(&fs::symlink_metadata(&original)?) == *stamp,
            "Local Storage object changed during copy"
        );
        output.sync_all()?;
        objects.push(json!({"store":"local","key":key.to_str().context("non-UTF-8 Storage key")?,"source_version":null}));
    }
    let manifest = serde_json::to_vec(&json!({"postgres_major":postgres_major,"objects":objects}))?;
    ensure!(
        manifest.len() as u64 <= MAX_MANIFEST_BYTES,
        "Storage inventory exceeds archive bounds"
    );
    let mut capture = create_private_file(&dest.join("capture.json"))?;
    capture.write_all(&manifest)?;
    capture.sync_all()?;
    read_capture(dest)?;
    let result = StagedLocalCapture {
        directory,
        source,
        inventory,
    };
    result.verify_unchanged()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stages_exact_local_tree_and_rejects_drift_links_and_wrong_root() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("root");
        let evidence = parent.path().join("evidence");
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir(&evidence).unwrap();
        fs::write(
            evidence.join("modules.toml"),
            "schema=2\n[modules]\nfixture={crate='rustok-fixture',required=true}\n",
        )
        .unwrap();
        fs::create_dir(root.join("media")).unwrap();
        fs::write(root.join("media/a.bin"), b"abc").unwrap();
        fs::write(root.join("media/b.bin"), []).unwrap();
        let meta = fs::metadata(&root).unwrap();
        let pin = LocalCaptureRoot::open(&root, meta.dev(), meta.ino()).unwrap();
        assert!(LocalCaptureRoot::open(&root, meta.dev(), meta.ino() + 1).is_err());
        let staged = stage_local_storage(pin.clone(), &evidence, 16, parent.path()).unwrap();
        assert_eq!(
            fs::read(staged.path().join("objects/00000000")).unwrap(),
            b"abc"
        );
        assert!(
            fs::read(staged.path().join("objects/00000001"))
                .unwrap()
                .is_empty()
        );
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(staged.path().join("capture.json")).unwrap()).unwrap();
        assert_eq!(manifest["objects"][0]["key"], "media/a.bin");
        fs::write(root.join("media/a.bin"), b"xyz").unwrap();
        assert!(staged.verify_unchanged().is_err());
        std::os::unix::fs::symlink(root.join("media/a.bin"), root.join("media/link")).unwrap();
        assert!(stage_local_storage(pin.clone(), &evidence, 16, parent.path()).is_err());
        fs::remove_file(root.join("media/link")).unwrap();
        fs::hard_link(root.join("media/a.bin"), root.join("media/link")).unwrap();
        assert!(stage_local_storage(pin.clone(), &evidence, 16, parent.path()).is_err());
        fs::remove_file(root.join("media/link")).unwrap();
        fs::write(root.join(".hidden"), b"hidden").unwrap();
        assert!(stage_local_storage(pin.clone(), &evidence, 16, parent.path()).is_err());
        fs::remove_file(root.join(".hidden")).unwrap();
        assert!(stage_local_storage(pin, &evidence, 16, &root).is_err());
    }
}
