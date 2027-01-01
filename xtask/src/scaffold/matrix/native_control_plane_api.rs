use super::{
    GENERATED_POSTGRES_URL, Matrix, port_api, preview_cargo,
    remote_port_api::{FIXTURE, OWNER},
    selected_public_projection_api as shared,
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};
use toml::{Table, Value};

const PUBLICATION_CASE: &str = "postgres_generated_native_server_publication_contract";
const CASES: &[&str] = &[
    "postgres_generated_native_control_plane_governance_contract",
    "postgres_generated_native_control_plane_candidate_contract",
];
const SOURCE: &str = include_str!("native_control_plane_fixture.rs.in");
const GOVERNANCE: &str = include_str!("native_control_plane_governance.rs.in");
const CANDIDATE: &str = include_str!("native_control_plane_candidate.rs.in");
const PUBLICATION: &str = include_str!("native_control_plane_publication.rs.in");

fn selected_cases(publication: bool) -> &'static [&'static str] {
    if publication {
        &[PUBLICATION_CASE]
    } else {
        CASES
    }
}

fn test_args<'a>(manifest: &'a str, case: &'a str) -> Vec<&'a str> {
    vec![
        "--locked",
        "--manifest-path",
        manifest,
        "--test",
        "native_control_plane",
        case,
        "--",
        "--exact",
        "--ignored",
        "--show-output",
        "--test-threads=1",
    ]
}

fn run_selected_cases(publication: bool, mut run: impl FnMut(&str) -> Result<()>) -> Result<()> {
    let mut failures = Vec::new();
    for case in selected_cases(publication) {
        if let Err(error) = run(case) {
            failures.push(format!("{case}: {error:#}"));
        }
    }
    ensure!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

fn assert_single_case_passed(case: &str, success: bool, log: &str) -> Result<()> {
    ensure!(
        success
            && log
                .lines()
                .any(|line| line == format!("test {case} ... ok"))
            && log
                .lines()
                .any(|line| line.starts_with("test result: ok. 1 passed; 0 failed; 0 ignored;")),
        "Expected exactly one successful {case}:\n{log}"
    );
    Ok(())
}

pub(super) fn preview(offline: bool, postgres: bool, publication: bool) -> serde_json::Value {
    let manifest = "<disposable>/native-control-plane/Cargo.toml";
    let positive: Vec<_> = selected_cases(publication)
        .iter()
        .map(|case| preview_cargo(offline, "test", &test_args(manifest, case)))
        .collect();
    if publication {
        return serde_json::json!({
            "profile": "generated-native-server-publication-tests-only",
            "fixture": FIXTURE,
            "requires_postgres": true,
            "postgres_selected": postgres,
            "external_services": [format!("explicit disposable PostgreSQL via {GENERATED_POSTGRES_URL}"), "private source CAS; local Ed25519 fixture key"],
            "providers": ["production native admission, lease and verified server publication receipt", "actual digest-pinned OCI manifest/config inventory, independently hashed local executable and local cryptographic signature"],
            "negative": ["signed wrong code/lease/toolchain, wrong signer, mismatched layer, missing independent file proof, stale lease, revoked authority, receipt conflict and mutation"],
            "boundary": "fixture signature over the exact OCI reference and local executable hash; not production Cosign/KMS, compiled Core, full release or serving activation",
            "graph": preview_cargo(offline, "tree", &port_api::external_graph(manifest)),
            "positive": positive,
        });
    }
    serde_json::json!({
        "profile": "generated-native-control-plane-api-tests-only",
        "fixture": FIXTURE,
        "requires_postgres": true,
        "postgres_selected": postgres,
        "external_services": [format!("explicit disposable PostgreSQL via {GENERATED_POSTGRES_URL}"), "private filesystem object storage and source CAS"],
        "providers": ["actual Modules control-plane governance and production reduced composition migrations", "actual generated native module metadata, durable registry request/upload/claim/validation", "real build candidate owner transaction, generated source CAS, immutable overlay, native intake and worker lease"],
        "negative": ["wrong actor, mismatched attachment checksum, wrong version bundle, missing canonical publication evidence, unready candidate cannot publish or change serving composition", "unreviewed source, conflicting intake, unauthorized worker, competing lease"],
        "boundary": "native source/metadata and build-intake admission; no fake WASM/sidecar artifact, no signing, serving activation or external deployment",
        "graph": preview_cargo(offline, "tree", &port_api::external_graph(manifest)),
        "positive": positive,
    })
}

fn manifest(workspace: &Value) -> Result<String> {
    let mut root: Table = toml::from_str(
        "[workspace]\n[package]\nname = \"scaffold-native-control-plane\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
    )?;
    let mut dependencies = Table::new();
    for (name, features) in [
        ("rustok-modules", &[][..]),
        ("rustok-migrations", &["composition-base"][..]),
        ("rustok-test-utils", &[][..]),
        ("rustok-storage", &[][..]),
        ("rustok-build", &[][..]),
        ("rustok-build-source", &[][..]),
        ("rustok-manifest", &[][..]),
        ("rustok-api", &[][..]),
        ("sea-orm", &[][..]),
        ("sea-orm-migration", &[][..]),
        ("tokio", &[][..]),
        ("uuid", &[][..]),
        ("serde_json", &[][..]),
        ("toml", &[][..]),
        ("sha2", &[][..]),
        ("hex", &[][..]),
        ("tempfile", &[][..]),
        ("async-trait", &[][..]),
        ("ed25519-dalek", &[][..]),
    ] {
        dependencies.insert(name.into(), shared::dependency(workspace, name, features)?);
    }
    root.insert("dependencies".into(), Value::Table(dependencies));
    if let Some(patches) = workspace.get("patch").and_then(|v| v.get("crates-io")) {
        let mut patches = patches.clone();
        for (_, entry) in patches
            .as_table_mut()
            .context("Invalid workspace patches")?
        {
            if let Some(Value::String(path)) = entry.as_table_mut().and_then(|t| t.get_mut("path"))
            {
                *path = format!("../ws/{path}");
            }
        }
        root.insert(
            "patch".into(),
            Value::Table(Table::from_iter([("crates-io".into(), patches)])),
        );
    }
    Ok(toml::to_string_pretty(&root)?)
}

impl Matrix {
    pub(super) fn generated_native_control_plane_api_tests(
        &self,
        scratch: &Path,
        publication: bool,
    ) -> Result<()> {
        let base_manifest = fs::read(self.source.join("modules.toml"))?;
        self.generate_with_matching_previews(FIXTURE)?;
        let harness = scratch.join("native-control-plane");
        fs::create_dir_all(harness.join("src"))?;
        fs::create_dir_all(harness.join("tests/support"))?;
        fs::write(harness.join("src/lib.rs"), "")?;
        fs::write(harness.join("tests/native_control_plane.rs"), SOURCE)?;
        fs::write(harness.join("tests/support/governance.rs"), GOVERNANCE)?;
        fs::write(harness.join("tests/support/candidate.rs"), CANDIDATE)?;
        fs::write(harness.join("tests/support/publication.rs"), PUBLICATION)?;
        fs::write(harness.join("base-modules.toml"), base_manifest)?;
        let workspace: Value =
            toml::from_str(&fs::read_to_string(self.source.join("Cargo.toml"))?)?;
        ensure!(
            self.source
                .join("crates/modules")
                .join(OWNER)
                .join("rustok-module.toml")
                .is_file(),
            "Missing generated native module manifest"
        );
        fs::write(harness.join("Cargo.toml"), manifest(&workspace)?)?;
        fs::copy(self.source.join("Cargo.lock"), harness.join("Cargo.lock"))?;
        let manifest = harness.join("Cargo.toml");
        let manifest = manifest
            .to_str()
            .context("Invalid native control manifest")?;
        let args = port_api::external_graph(manifest);
        self.cargo("tree", &args[1..])?;
        let graph = self.cargo_process("tree").args(&args).output()?;
        ensure!(
            graph.status.success(),
            "Control-plane dependency graph failed"
        );
        let graph = String::from_utf8(graph.stdout)?;
        for name in [
            "rustok-modules",
            "rustok-build",
            "rustok-build-source",
            "rustok-storage",
        ] {
            ensure!(
                graph
                    .lines()
                    .any(|l| l.split_whitespace().next() == Some(name)),
                "Missing actual owner dependency {name}"
            );
        }
        port_api::assert_absent(
            &graph,
            &[
                "rustok-server",
                "rustok-admin",
                "rustok-storefront",
                "rustok-blog",
                "rustok-forum",
                "rustok-product",
                "rustok-accounting",
            ],
        )?;
        // Execute each reviewed case individually: a newly added test with a
        // similar name must not silently expand this profile. Keep collecting
        // independent evidence even if a preceding case fails.
        let source = fs::canonicalize(&self.source)?;
        let base_manifest = harness.join("base-modules.toml");
        run_selected_cases(publication, |case| {
            let result = self
                .cargo_process("test")
                .args(test_args(manifest, case))
                .env("RUSTOK_SCAFFOLD_NATIVE_SOURCE", &source)
                .env("RUSTOK_SCAFFOLD_NATIVE_BASE_MANIFEST", &base_manifest)
                .output()
                .context("Cannot execute selected native control-plane case")?;
            let log = format!(
                "{}\n{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr),
            );
            assert_single_case_passed(case, result.status.success(), &log)?;
            for line in log
                .lines()
                .filter(|line| line.starts_with("NATIVE_CONTROL_EVIDENCE "))
            {
                println!("{line}");
            }
            println!("Generated API contract {case}: 1 passed, 0 failed.");
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_control_plane_runs_both_exact_cases_despite_first_failure() {
        let mut attempted = Vec::new();
        let error = run_selected_cases(false, |case| {
            attempted.push(case.to_owned());
            ensure!(case != CASES[0], "intentional governance failure");
            Ok(())
        })
        .unwrap_err();
        assert_eq!(attempted, CASES);
        assert!(error.to_string().contains("intentional governance failure"));
        let mut attempted = Vec::new();
        run_selected_cases(true, |case| {
            attempted.push(case.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(attempted, [PUBLICATION_CASE]);
    }

    #[test]
    fn native_control_plane_rejects_zero_extra_or_wrong_test_results() {
        let case = CASES[0];
        let log = format!(
            "running 1 test\ntest {case} ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 2 filtered out; finished in 0.01s\n"
        );
        assert_single_case_passed(case, true, &log).unwrap();
        assert!(assert_single_case_passed(case, false, &log).is_err());
        assert!(assert_single_case_passed(CASES[1], true, &log).is_err());
        assert!(
            assert_single_case_passed(case, true, &log.replace("1 passed", "0 passed")).is_err()
        );
        assert!(
            assert_single_case_passed(case, true, &log.replace("1 passed", "2 passed")).is_err()
        );
        assert!(
            assert_single_case_passed(case, true, &log.replace("0 ignored", "1 ignored")).is_err()
        );
    }

    #[test]
    fn native_control_plane_preview_requires_real_owner_and_postgres() {
        let workspace: Value = toml::from_str(include_str!("../../../../Cargo.toml")).unwrap();
        let manifest: Value = toml::from_str(&manifest(&workspace).unwrap()).unwrap();
        assert!(
            manifest["dependencies"]["rustok-migrations"]["features"]
                .as_array()
                .unwrap()
                .contains(&Value::String("composition-base".into()))
        );
        assert!(manifest["dependencies"].get("rustok-server").is_none());
        let plan = preview(false, true, false);
        assert_eq!(plan["positive"].as_array().unwrap().len(), CASES.len());
        assert!(plan["boundary"].as_str().unwrap().contains("no fake"));
        syn::parse_file(SOURCE).unwrap();
        syn::parse_file(GOVERNANCE).unwrap();
        syn::parse_file(CANDIDATE).unwrap();
        syn::parse_file(PUBLICATION).unwrap();
        let signed = preview(false, true, true);
        assert_eq!(signed["positive"].as_array().unwrap().len(), 1);
        for (profile, publication) in [(plan, false), (signed, true)] {
            for (command, case) in profile["positive"]
                .as_array()
                .unwrap()
                .iter()
                .zip(selected_cases(publication))
            {
                let exact = [
                    "--test",
                    "native_control_plane",
                    case,
                    "--",
                    "--exact",
                    "--ignored",
                    "--show-output",
                    "--test-threads=1",
                ];
                assert_eq!(command.as_array().unwrap().len(), 5 + exact.len());
                assert_eq!(
                    &command.as_array().unwrap()[5..],
                    exact.map(serde_json::Value::from).as_slice()
                );
            }
        }
    }
}
