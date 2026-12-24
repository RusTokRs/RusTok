//! Deployment-owned executable identity for non-publication build tools.
use std::path::{Path, PathBuf};

use rustok_build_publication::validate_fixed_program;

#[derive(Debug)]
pub(crate) struct PinnedTool {
    path: PathBuf,
    digest: String,
    label: &'static str,
}

impl PinnedTool {
    pub(crate) fn new(path: PathBuf, digest: String, label: &'static str) -> Result<Self, String> {
        let tool = Self {
            path,
            digest,
            label,
        };
        tool.check()?;
        Ok(tool)
    }

    /// The image must protect the executable and its ancestors from jobs.
    /// Rehash after admission and immediately before the external invocation.
    pub(crate) fn check(&self) -> Result<(), String> {
        validate_fixed_program(&self.path, &self.digest, self.label)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let metadata = std::fs::symlink_metadata(&self.path)
                .map_err(|_| format!("{} cannot be inspected", self.label))?;
            if !metadata.is_file()
                || metadata.file_type().is_symlink()
                || metadata.permissions().mode() & 0o111 == 0
            {
                return Err(format!("{} is not an executable regular file", self.label));
            }
        }
        Ok(())
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn digest(&self) -> &str {
        &self.digest
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn fixed_tool_rejects_mutation_symlink_and_nonexecutable() {
        let root =
            std::env::temp_dir().join(format!("rustok-pinned-tool-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let path = root.join("program");
        let original = b"#!/bin/sh\nexit 0\n";
        let digest = format!("sha256:{}", hex::encode(Sha256::digest(original)));
        fs::write(&path, original).unwrap();
        assert!(PinnedTool::new(path.clone(), digest.clone(), "test tool").is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let tool = PinnedTool::new(path.clone(), digest.clone(), "test tool").unwrap();
        let link = root.join("symlink");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(PinnedTool::new(link, digest, "test tool").is_err());
        fs::write(&path, b"mutated").unwrap();
        assert!(tool.check().is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
