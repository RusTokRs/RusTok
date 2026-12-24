//! Index-snapshot source selection and staged manifest context.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::{
    SourceReader, Target, git, is_rust_file, manifest_context, nul_records, path_from_bytes,
    reject_unmerged,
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
    let records: Vec<_> = data
        .split(|byte| *byte == 0)
        .filter(|item| !item.is_empty())
        .collect();
    if records.len() % 2 != 0 {
        return Err("invalid Git index diff".to_owned());
    }
    let mut targets = BTreeMap::new();
    let mut affected = BTreeSet::new();
    let mut reader = SourceReader::new(root);
    for pair in records.as_chunks::<2>().0 {
        let path = path_from_bytes(pair[1])?;
        let manifest = include_manifest_context && path.ends_with("Cargo.toml");
        if !manifest && !is_rust_file(&path) {
            continue;
        }
        let metadata = std::str::from_utf8(pair[0]).map_err(|error| error.to_string())?;
        let fields: Vec<_> = metadata.split_whitespace().collect();
        if fields.len() != 5 {
            return Err("invalid Git index diff metadata".to_owned());
        }
        if fields[4] == "U" {
            return Err(format!(
                "Unmerged Rust file in Git index: {}",
                path.display()
            ));
        }
        if manifest {
            let regular = |mode| matches!(mode, "100644" | "100755");
            let old_regular = regular(fields[0].trim_start_matches(':'));
            let new_regular = regular(fields[1]);
            let changed = if old_regular && new_regular {
                let target = |blob: &str| Target {
                    path: path.clone(),
                    blob: Some(blob.to_owned()),
                };
                let old = manifest_context(&mut reader, &target(fields[2]))?;
                let new = manifest_context(&mut reader, &target(fields[3]))?;
                // Invalid TOML or UTF-8 cannot establish unchanged coverage.
                // The current manifest is validated when selected sources are read.
                old.is_none() || old != new
            } else {
                old_regular != new_regular
            };
            if changed && let Some(dir) = path.parent() {
                affected.insert(dir.to_path_buf());
            }
            continue;
        }
        if matches!(fields[1], "100644" | "100755") {
            targets.insert(
                path.clone(),
                Target {
                    path,
                    blob: Some(fields[3].to_owned()),
                },
            );
        }
    }
    reader.finish()?;
    if !affected.is_empty() {
        expand_staged_manifest_targets(root, &affected, &mut targets)?;
    }
    Ok(targets.into_values().collect())
}

fn expand_staged_manifest_targets(
    root: &Path,
    affected: &BTreeSet<PathBuf>,
    targets: &mut BTreeMap<PathBuf, Target>,
) -> Result<(), String> {
    // The index (not the working tree) owns both source bytes and the nearest
    // manifest boundary. Explicit source changes remain selected independently.
    let entries = git(root, &["ls-files", "--stage", "-z", "--"])?;
    let mut boundaries = BTreeSet::new();
    let mut candidates = Vec::new();
    for record in nul_records(&entries) {
        let separator = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or("invalid Git index record")?;
        let path = path_from_bytes(&record[separator + 1..])?;
        let manifest = path.ends_with("Cargo.toml");
        if (!manifest && !is_rust_file(&path))
            || !path.ancestors().skip(1).any(|dir| affected.contains(dir))
        {
            continue;
        }
        let metadata =
            std::str::from_utf8(&record[..separator]).map_err(|error| error.to_string())?;
        let mut fields = metadata.split_ascii_whitespace();
        match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some("100644" | "100755"), Some(blob), Some("0"), None) => {
                if manifest {
                    if let Some(dir) = path.parent() {
                        boundaries.insert(dir.to_path_buf());
                    }
                } else if !targets.contains_key(&path) {
                    candidates.push(Target {
                        path,
                        blob: Some(blob.to_owned()),
                    });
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
    for target in candidates {
        if target
            .path
            .ancestors()
            .skip(1)
            .find(|dir| affected.contains(*dir) || boundaries.contains(*dir))
            .is_some_and(|dir| affected.contains(dir))
        {
            targets.insert(target.path.clone(), target);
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
    let mut selected: Vec<&Path> = targets.iter().map(|target| target.path.as_path()).collect();
    selected.sort_unstable();
    let entries = git(
        root,
        &["ls-files", "--stage", "-z", "--", ":(glob)**/Cargo.toml"],
    )?;
    let mut manifests = BTreeMap::new();
    for record in nul_records(&entries) {
        let separator = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or("invalid Git index record")?;
        let path = path_from_bytes(&record[separator + 1..])?;
        if !path
            .parent()
            .is_some_and(|directory| has_selected_descendant(&selected, directory))
        {
            continue;
        }
        let metadata =
            std::str::from_utf8(&record[..separator]).map_err(|error| error.to_string())?;
        let mut fields = metadata.split_ascii_whitespace();
        match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some("100644" | "100755"), Some(blob), Some("0"), None) => {
                manifests.insert(
                    path.clone(),
                    Target {
                        path,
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
