//! Local backup source evidence for one already built Standard composition.
//! No fresh-install equivalence, build attestation or restore authority.
use super::{
    check_commit,
    discovery::{
        CompilerSources, compiler_sources_for, discover_observed, normalize, parse_dep_info,
    },
    fingerprint,
    inventory::{BoundEntry, Coverage, bind_entries, read_inventory},
    parse_declarations, write_report,
};
use crate::migrations::{
    SourceSnapshot, assert_regular, commit as resolve_commit, digest, file_digest, file_mode, git,
    read_source, run_process, runtime_command, safe_relative,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::Path;

const MAX_OBSERVATION_BYTES: usize = 40 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    composition_revision: String,
    composition_hash: String,
    event_delivery: String,
    target_inventory_sha256: String,
    migration_plan_json: String,
    module_registry_json: String,
    module_registry_sha256: String,
    schema_only_contributors: Vec<String>,
    execution_authorized: bool,
    restore_authorized: bool,
    serving_authorized: bool,
}

impl Observation {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let raw = std::str::from_utf8(bytes)?;
        let (message, data) = raw.split_once('\n').context("missing observation JSON")?;
        ensure!(
            message.trim_end_matches('\r')
                == "Linked backup composition observed; no restore authorized",
            "unexpected linked composition response"
        );
        let result: Self =
            serde_json::from_str(data).context("invalid linked composition observation")?;
        ensure!(
            result.event_delivery == "outbox"
                && !result.execution_authorized
                && !result.restore_authorized
                && !result.serving_authorized
                && result.target_inventory_sha256 == digest(result.migration_plan_json.as_bytes())
                && result.module_registry_sha256 == digest(result.module_registry_json.as_bytes()),
            "linked composition observation does not bind Standard inventory and registry"
        );
        Ok(result)
    }
}

#[derive(Serialize)]
struct Report<'a> {
    schema_version: u32,
    scope: &'static str,
    evidence_kind: &'static str,
    commit: &'a str,
    observed_source_snapshot_sha256: &'a str,
    executable_sha256: String,
    observation_sha256: String,
    inventory_sha256: String,
    source_declarations_sha256: String,
    compiler_sources: CompilerSources,
    coverage: Coverage,
    entries: Vec<BoundEntry>,
    observation: Observation,
    historical_compiler_reads_verified: bool,
    execution_authorized: bool,
    restore_authorized: bool,
    serving_authorized: bool,
}

pub(in crate::migrations) fn bind_observed_inventory(
    root: &Path,
    commit: &str,
    cli: &Path,
) -> Result<()> {
    check_commit(root, commit)?;
    verify_checkout(root, commit)?;

    let cli = root
        .join(cli)
        .canonicalize()
        .context("selected CLI executable missing")?;
    let dep_info_path = cli.with_extension("d");
    let dep_info = read_source(&dep_info_path).context("selected CLI Cargo dep-info missing")?;
    let root_path = root.to_str().context("checkout path is not UTF-8")?;
    let cli_path = cli.to_str().context("CLI path is not UTF-8")?;
    let (target, _) = parse_dep_info(&dep_info)?;
    ensure!(
        target == normalize(cli_path),
        "Cargo dep-info target differs from the selected CLI executable"
    );
    let (compiler_sources, observed) = compiler_sources_for(&dep_info, root_path, "rustok-cli")?;
    let executable_sha256 = file_digest(&cli)?;
    let bytes = run_process(
        runtime_command(&cli).current_dir(root).args([
            "install",
            "observe-backup-composition",
            "--event-delivery",
            "outbox",
        ]),
        60,
        MAX_OBSERVATION_BYTES,
    )?;
    let observation = Observation::parse(&bytes)?;
    let inventory = read_inventory(observation.migration_plan_json.as_bytes())?;
    let (discovered, source) =
        discover_observed(root, commit, &inventory, &compiler_sources, &observed)?;
    verify_observed_source_bytes(root, &source)?;
    let declaration_bytes = serde_json::to_vec(&discovered)?;
    let declarations = parse_declarations(&declaration_bytes)?;
    let inputs = fingerprint(root, commit, &declarations)?;
    let (entries, coverage) = bind_entries(inventory, inputs.entries)?;
    ensure!(
        coverage.inventory_steps == coverage.declared_source_steps
            && coverage.inventory_steps == coverage.local_link_checked_steps,
        "every observed migration must have a locally checked source"
    );
    verify_checkout(root, commit)?;
    verify_observed_source_bytes(root, &source)?;
    ensure!(
        file_digest(&cli)? == executable_sha256 && read_source(&dep_info_path)? == dep_info,
        "executable or compiler dep-info changed during observation"
    );

    write_report(&Report {
        schema_version: 1,
        scope: "local-executable-inventory-source-inputs",
        evidence_kind: "observed-standard-cli",
        commit,
        observed_source_snapshot_sha256: &source.sha256,
        executable_sha256,
        observation_sha256: digest(&bytes),
        inventory_sha256: observation.target_inventory_sha256.clone(),
        source_declarations_sha256: digest(&declaration_bytes),
        compiler_sources,
        coverage,
        entries,
        observation,
        historical_compiler_reads_verified: false,
        execution_authorized: false,
        restore_authorized: false,
        serving_authorized: false,
    })
}

fn verify_checkout(root: &Path, identity: &str) -> Result<()> {
    ensure!(
        resolve_commit(root, "HEAD")? == identity
            && git(
                root,
                &["status", "--porcelain=v1", "-z", "--untracked-files=all"]
            )?
            .is_empty(),
        "selected Git checkout must be clean at the exact commit"
    );
    Ok(())
}

fn verify_observed_source_bytes(root: &Path, snapshot: &SourceSnapshot) -> Result<()> {
    for file in &snapshot.files {
        let relative = safe_relative(&file.path)?;
        assert_regular(root, &relative)?;
        let absolute = root.join(relative);
        ensure!(
            file_digest(&absolute)? == file.sha256
                && file_mode(&absolute, Some(&file.mode))? == file.mode,
            "compiler-observed Git source differs from checkout: {}",
            file.path
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn refuses_changed_compiler_observed_source_bytes() -> Result<()> {
        use crate::migrations::{SourceFile, snapshot};
        use std::fs;

        let root = std::env::temp_dir().join(format!("backup-source-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root)?;
        let result = (|| -> Result<()> {
            let file = root.join("migration.rs");
            fs::write(&file, b"original\n")?;
            let source = snapshot(vec![SourceFile {
                path: "migration.rs".into(),
                mode: file_mode(&file, Some("100644"))?,
                sha256: digest(b"original\n"),
            }])?;
            verify_observed_source_bytes(&root, &source)?;
            fs::write(&file, b"original\r\n")?;
            assert!(verify_observed_source_bytes(&root, &source).is_err());
            fs::remove_file(&file)?;
            assert!(verify_observed_source_bytes(&root, &source).is_err());
            Ok(())
        })();
        fs::remove_dir_all(root)?;
        result
    }

    #[test]
    fn rejects_mismatched_observation_and_authority() -> Result<()> {
        let mut result = json!({
            "composition_revision": "fixture", "composition_hash": "fixture",
            "event_delivery": "outbox", "target_inventory_sha256": digest(b"plan\n"),
            "migration_plan_json": "plan\n", "module_registry_json": "registry\n",
            "module_registry_sha256": digest(b"registry\n"), "schema_only_contributors": [],
            "execution_authorized": false, "restore_authorized": false, "serving_authorized": false
        });
        let response = |result: &serde_json::Value| {
            format!("Linked backup composition observed; no restore authorized\n{result}\n")
        };
        Observation::parse(response(&result).as_bytes())?;
        for (field, value) in [
            ("event_delivery", json!("iggy")),
            ("target_inventory_sha256", json!(digest(b"wrong"))),
            ("module_registry_json", json!("substitute")),
            ("execution_authorized", json!(true)),
            ("restore_authorized", json!(true)),
            ("serving_authorized", json!(true)),
        ] {
            let previous = std::mem::replace(&mut result[field], value);
            assert!(Observation::parse(response(&result).as_bytes()).is_err());
            result[field] = previous;
        }
        Ok(())
    }
}
