//! Local archive-file vault. The application Storage root is deliberately
//! not used: archive files are operator-owned offline recovery points.

use crate::verified_catalog_facts;
use anyhow::{Context, Result, ensure};
use rustok_backup::{ArchiveFacts, VaultPin};
use std::{
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

/// Independently configured pre-existing private root. The operator fences
/// all other writers and mount changes, including privileged local access.
pub struct LocalVault {
    root: PathBuf,
    pin: VaultPin,
}

impl LocalVault {
    pub fn from_env() -> Result<Self> {
        let root =
            std::env::var_os("RUSTOK_BACKUP_VAULT_ROOT").context("missing Backup vault root")?;
        let id = std::env::var("RUSTOK_BACKUP_VAULT_ID")?;
        Self::open(Path::new(&root), &id)
    }

    pub fn open(root: &Path, id: &str) -> Result<Self> {
        ensure!(root.is_absolute(), "invalid local vault configuration");
        let canonical = fs::canonicalize(root)?;
        ensure!(
            canonical == root && canonical.parent().is_some(),
            "vault root must be an existing canonical path"
        );
        let meta = fs::symlink_metadata(root)?;
        ensure!(
            meta.is_dir() && meta.permissions().mode() & 0o077 == 0,
            "vault must be a private real directory"
        );
        let pin = VaultPin::observed(id, meta.dev(), meta.ino())?;
        let vault = Self {
            root: canonical,
            pin,
        };
        vault.root_file()?;
        Ok(vault)
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub fn pin(&self) -> &VaultPin {
        &self.pin
    }

    fn root_file(&self) -> Result<File> {
        ensure!(
            fs::canonicalize(&self.root)? == self.root,
            "vault path changed"
        );
        let meta = fs::symlink_metadata(&self.root)?;
        let file = File::open(&self.root)?;
        let opened = file.metadata()?;
        ensure!(
            meta.is_dir()
                && opened.is_dir()
                && meta.permissions().mode() & 0o077 == 0
                && opened.permissions().mode() & 0o077 == 0
                && (meta.dev(), meta.ino()) == (self.pin.root_device, self.pin.root_inode)
                && (opened.dev(), opened.ino()) == (self.pin.root_device, self.pin.root_inode),
            "vault root identity changed"
        );
        Ok(file)
    }

    pub fn is_empty(&self) -> Result<bool> {
        self.root_file()?;
        Ok(fs::read_dir(&self.root)?.next().transpose()?.is_none())
    }

    fn destination(&self, sha: &str) -> Result<PathBuf> {
        ensure!(
            sha.len() == 64 && sha.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f')),
            "invalid archive digest"
        );
        Ok(self.root.join(format!("{sha}.tar")))
    }

    fn verify_copy(&self, facts: &ArchiveFacts, sync: bool) -> Result<()> {
        self.root_file()?;
        let dest = self.destination(&facts.archive_sha256)?;
        let expected_size = u64::try_from(facts.archive_bytes)?;
        let before = fs::symlink_metadata(&dest)?;
        ensure!(
            before.is_file()
                && before.len() == expected_size
                && before.nlink() == 1
                && before.dev() == self.pin.root_device
                && before.permissions().mode() & 0o077 == 0,
            "vault entry must be private single-link regular file on the vault device"
        );
        let file = File::open(&dest)?;
        let meta = file.metadata()?;
        ensure!(
            (before.dev(), before.ino()) == (meta.dev(), meta.ino())
                && meta.is_file()
                && meta.len() == expected_size
                && meta.nlink() == 1
                && meta.permissions().mode() & 0o077 == 0,
            "vault entry changed during open"
        );
        let observed = verified_catalog_facts(&file, &facts.archive_sha256)?;
        ensure!(observed == *facts, "vault bytes differ from catalog facts");
        let after = fs::symlink_metadata(&dest)?;
        ensure!(
            after.is_file()
                && after.len() == expected_size
                && after.nlink() == 1
                && after.permissions().mode() & 0o077 == 0
                && (after.dev(), after.ino()) == (meta.dev(), meta.ino()),
            "vault entry changed during readback"
        );
        if sync {
            file.sync_all()?;
            self.root_file()?.sync_all()?;
        } else {
            self.root_file()?;
        }
        Ok(())
    }

    /// Create-only publication. A previous successful but unjournaled copy
    /// is recovered through exact re-verification, never replacement.
    pub fn store(&self, input: impl Read, facts: &ArchiveFacts) -> Result<()> {
        self.root_file()?;
        let dest = self.destination(&facts.archive_sha256)?;
        match fs::symlink_metadata(&dest) {
            Ok(_) => return self.verify_copy(facts, true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let size = u64::try_from(facts.archive_bytes)?;
        let mut stage = tempfile::Builder::new()
            .prefix(".backup-stage-")
            .permissions(fs::Permissions::from_mode(0o600))
            .tempfile_in(&self.root)?;
        let count = io::copy(
            &mut input.take(size.checked_add(1).context("archive size overflow")?),
            stage.as_file_mut(),
        )?;
        ensure!(count == size, "archive input differs from catalog length");
        let observed = verified_catalog_facts(stage.reopen()?, &facts.archive_sha256)?;
        ensure!(
            observed == *facts,
            "archive input differs from catalog facts"
        );
        stage.as_file().sync_all()?;
        self.root_file()?;
        match stage.persist_noclobber(&dest) {
            Ok(_) => {}
            Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err.into()),
        }
        self.verify_copy(facts, true)
    }

    /// Live observation only. The catalog is not mutated or trusted in place
    /// of reading the file.
    pub fn verify(&self, facts: &ArchiveFacts) -> Result<()> {
        self.verify_copy(facts, false)
    }
}
