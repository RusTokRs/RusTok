//! Index-snapshot source selection and staged manifest context.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::{
    MAX_PATH_SELECTION_BYTES, SelectionBudget, SourceReader, Target, borrowed_git_path, git,
    is_rust_file, manifest_context, nul_records, reject_unmerged,
};

pub(crate) fn staged(root: &Path, include_manifest_context: bool) -> Result<Vec<Target>, String> {
    reject_unmerged(root)?;
    let data = git(
        root,
        &[
            "diff",
            "--cached",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "--diff-filter=ADMTU",
            "-z",
            "--",
        ],
    )?;
    let mut budget = SelectionBudget::new(MAX_PATH_SELECTION_BYTES, "Git staged");
    let mut targets = BTreeMap::new();
    let mut affected = BTreeSet::new();
    let mut reader = SourceReader::new(root);
    {
        let mut records = nul_records(&data)?;
        while let Some(record) = records.next() {
            let path = borrowed_git_path(records.next().ok_or("invalid Git index diff")?)?;
            let manifest = include_manifest_context && path.ends_with("Cargo.toml");
            if !manifest && !is_rust_file(path) {
                continue;
            }
            let metadata = index_metadata(record)?;
            let mut fields = metadata.split_ascii_whitespace();
            let (
                Some(old_mode),
                Some(new_mode),
                Some(old_blob),
                Some(new_blob),
                Some(status),
                None,
            ) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            )
            else {
                return Err("invalid Git index diff metadata".to_owned());
            };
            if status == "U" {
                return Err(format!(
                    "Unmerged Rust file in Git index: {}",
                    path.display()
                ));
            }
            if manifest {
                let regular = |mode| matches!(mode, "100644" | "100755");
                let old_regular = regular(old_mode.trim_start_matches(':'));
                let new_regular = regular(new_mode);
                let changed = if old_regular && new_regular {
                    let target = |blob: &str| Target {
                        path: path.to_path_buf(),
                        blob: Some(blob.to_owned()),
                    };
                    let old = manifest_context(&mut reader, &target(old_blob))?;
                    let new = manifest_context(&mut reader, &target(new_blob))?;
                    // Invalid TOML or UTF-8 cannot establish unchanged coverage.
                    // The current manifest is validated when selected sources are read.
                    old.is_none() || old != new
                } else {
                    old_regular != new_regular
                };
                if changed && let Some(dir) = path.parent() {
                    budget.insert_path(&mut affected, dir)?;
                }
                continue;
            }
            if matches!(new_mode, "100644" | "100755") {
                insert_target(&mut budget, &mut targets, path, new_blob)?;
            }
        }
    }
    // Release the raw diff before the independent index enumeration.
    drop(data);
    reader.finish()?;
    if !affected.is_empty() {
        expand_staged_manifest_targets(root, &affected, &mut targets, &mut budget)?;
    }
    Ok(targets
        .into_iter()
        .map(|(path, blob)| Target {
            path,
            blob: Some(blob),
        })
        .collect())
}

fn insert_target(
    budget: &mut SelectionBudget,
    targets: &mut BTreeMap<PathBuf, String>,
    path: &Path,
    blob: &str,
) -> Result<(), String> {
    // Copy the borrowed path only after admission. The map key becomes
    // the final Target path, without a second owned sorting key.
    budget.reserve_target(path, blob.len())?;
    targets.insert(path.to_path_buf(), blob.to_owned());
    Ok(())
}

fn index_metadata(bytes: &[u8]) -> Result<&str, String> {
    std::str::from_utf8(bytes)
        .map_err(|error| format!("invalid UTF-8 in Git index metadata: {error}"))
}

fn index_record(record: &[u8]) -> Result<(&[u8], &Path), String> {
    let separator = record
        .iter()
        .position(|byte| *byte == b'\t')
        .ok_or("invalid Git index record")?;
    // Borrow fields from the complete capture until a target is retained.
    let path = borrowed_git_path(&record[separator + 1..])?;
    Ok((&record[..separator], path))
}

fn expand_staged_manifest_targets(
    root: &Path,
    affected: &BTreeSet<PathBuf>,
    targets: &mut BTreeMap<PathBuf, String>,
    budget: &mut SelectionBudget,
) -> Result<(), String> {
    // The index owns both source bytes and nearest manifest boundaries.
    // Enumerate actual boundaries first, then admit only unshielded targets.
    // No heap vector of potentially shielded source candidates is needed.
    let entries = git(root, &["ls-files", "--stage", "-z", "--"])?;
    let mut boundaries = BTreeSet::new();
    let under_affected = |path: &Path| path.ancestors().skip(1).any(|dir| affected.contains(dir));
    for record in nul_records(&entries)? {
        let (metadata_bytes, path) = index_record(record)?;
        if !path.ends_with("Cargo.toml") || !under_affected(path) {
            continue;
        }
        let metadata = index_metadata(metadata_bytes)?;
        let mut fields = metadata.split_ascii_whitespace();
        match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some("100644" | "100755"), Some(_), Some("0"), None) => {
                if let Some(dir) = path.parent() {
                    budget.insert_path(&mut boundaries, dir)?;
                }
            }
            (Some(_), Some(_), Some("0"), None) => {}
            _ => {
                return Err(format!(
                    "unexpected Git index record for {}",
                    path.display()
                ));
            }
        }
    }
    for record in nul_records(&entries)? {
        let (metadata_bytes, path) = index_record(record)?;
        if !is_rust_file(path) || !under_affected(path) {
            continue;
        }
        let metadata = index_metadata(metadata_bytes)?;
        let mut fields = metadata.split_ascii_whitespace();
        match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some("100644" | "100755"), Some(blob), Some("0"), None) => {
                if !targets.contains_key(path)
                    && path
                        .ancestors()
                        .skip(1)
                        .find(|dir| affected.contains(*dir) || boundaries.contains(*dir))
                        .is_some_and(|dir| affected.contains(dir))
                {
                    insert_target(budget, targets, path, blob)?;
                }
            }
            (Some(_), Some(_), Some("0"), None) => {}
            _ => {
                return Err(format!(
                    "unexpected Git index record for {}",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

// Path ordering is component-wise: all strict descendants of a directory
// occupy a contiguous range immediately after that directory. Query only
// actual manifest records against sorted borrowed target paths instead of
// materializing every possible ancestor manifest path.
fn has_selected_descendant(sorted_targets: &[&Path], directory: &Path) -> bool {
    let first = sorted_targets.partition_point(|target| *target <= directory);
    sorted_targets
        .get(first)
        .is_some_and(|target| target.starts_with(directory))
}

pub(crate) fn staged_manifests(
    root: &Path,
    targets: &[Target],
) -> Result<BTreeMap<PathBuf, Target>, String> {
    if targets.is_empty() {
        return Ok(BTreeMap::new());
    }
    // The targets vector remains live while manifest entries are retained.
    // Account its actual payload and the borrowed sort slots as well.
    let mut budget = SelectionBudget::new(MAX_PATH_SELECTION_BYTES, "Git staged manifest");
    for target in targets {
        budget.reserve_retained_target(target)?;
        budget.reserve(std::mem::size_of::<&Path>())?;
    }
    let mut selected: Vec<&Path> = targets.iter().map(|target| target.path.as_path()).collect();
    selected.sort_unstable();
    let entries = git(
        root,
        &["ls-files", "--stage", "-z", "--", ":(glob)**/Cargo.toml"],
    )?;
    let mut manifests = BTreeMap::new();
    for record in nul_records(&entries)? {
        let (metadata_bytes, path) = index_record(record)?;
        if !path
            .parent()
            .is_some_and(|directory| has_selected_descendant(&selected, directory))
        {
            continue;
        }
        let metadata = index_metadata(metadata_bytes)?;
        let mut fields = metadata.split_ascii_whitespace();
        match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some("100644" | "100755"), Some(blob), Some("0"), None) => {
                budget.reserve_target_entry(path, blob)?;
                manifests.insert(
                    path.to_path_buf(),
                    Target {
                        path: path.to_path_buf(),
                        blob: Some(blob.to_owned()),
                    },
                );
            }
            (Some(_), Some(_), Some("0"), None) => {}
            (Some(_), Some(_), Some("1" | "2" | "3"), None) => {
                return Err(format!(
                    "Unmerged Cargo manifest in Git index: {}",
                    path.display()
                ));
            }
            _ => return Err(format!("invalid Git index record for {}", path.display())),
        }
    }
    Ok(manifests)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_records_borrow_paths_and_preserve_literal_bytes() {
        let record = b"100644 deadbeef 0\tnested/file.rs";
        let (metadata, path) = index_record(record).unwrap();
        assert_eq!(metadata, b"100644 deadbeef 0");
        assert_eq!(path, Path::new("nested/file.rs"));
        assert_eq!(metadata.as_ptr(), record.as_ptr());
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let bytes = path.as_os_str().as_bytes();
            assert_eq!(bytes.as_ptr(), record[metadata.len() + 1..].as_ptr());
            let (_, unusual) = index_record(b"100644 deadbeef 0\tnested/\xff.rs").unwrap();
            assert_eq!(unusual.as_os_str().as_bytes(), b"nested/\xff.rs");
        }
        assert!(index_record(b"100644 deadbeef 0").is_err());
    }

    #[test]
    fn staged_budget_charges_owned_record_and_unique_boundaries_before_insertion() {
        let path = Path::new("nested/source.rs");
        let dir = Path::new("nested");
        let blob = "0123456789abcdef";
        let entry_bytes = std::mem::size_of::<Target>() + path.as_os_str().len() + blob.len();
        let directory_bytes = SelectionBudget::path_bytes(dir);
        let mut budget = SelectionBudget::new(entry_bytes + directory_bytes, "Git staged");
        let mut directories = BTreeSet::new();
        let mut targets = BTreeMap::new();
        budget.insert_path(&mut directories, dir).unwrap();
        budget.insert_path(&mut directories, dir).unwrap();
        insert_target(&mut budget, &mut targets, path, blob).unwrap();
        assert_eq!(budget.remaining, 0);
        assert_eq!(targets[path], blob);
        let error =
            insert_target(&mut budget, &mut targets, Path::new("other.rs"), blob).unwrap_err();
        assert!(error.contains("Git staged selection exceeds"));
        assert_eq!(targets.len(), 1);

        let mut small = SelectionBudget::new(entry_bytes - 1, "Git staged");
        let mut empty = BTreeMap::new();
        assert!(insert_target(&mut small, &mut empty, path, blob).is_err());
        assert!(empty.is_empty());
        let manifest_bytes =
            std::mem::size_of::<(PathBuf, Target)>() + 2 * path.as_os_str().len() + blob.len();
        let mut manifest_budget = SelectionBudget::new(manifest_bytes, "Git staged manifest");
        manifest_budget.reserve_target_entry(path, blob).unwrap();
        assert_eq!(manifest_budget.remaining, 0);
    }

    #[test]
    fn selected_descendant_lookup_preserves_component_boundaries() {
        let mut targets = [
            Path::new("a/b/source.rs"),
            Path::new("a/b-other/lib.rs"),
            Path::new("root.rs"),
            Path::new("z/lib.rs"),
        ];
        targets.sort_unstable();
        for directory in ["", "a", "a/b", "a/b-other", "z"] {
            assert!(has_selected_descendant(&targets, Path::new(directory)));
        }
        for directory in ["a/b-oth", "a/ba", "a/b/source.rs", "b", "zz"] {
            assert!(!has_selected_descendant(&targets, Path::new(directory)));
        }
        assert!(!has_selected_descendant(&[], Path::new("")));
    }
}
