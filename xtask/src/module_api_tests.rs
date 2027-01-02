//! Operation selection over reviewed owner integration targets. No suite fallback.
use super::*;
use anyhow::ensure;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct Selection<'a> {
    pub operation: Option<&'a str>,
    pub check: Option<&'a str>,
    pub case: Option<&'a str>,
    pub database: bool,
    pub json: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Operation {
    target: String,
    features: Vec<String>,
    migration_owners: Vec<String>,
    providers: Vec<String>,
    audience: String,
    authority: String,
    exclusions: Vec<String>,
    write: bool,
    cases: BTreeMap<String, String>,
    #[serde(default)]
    database: Option<String>,
    #[serde(default)]
    database_check: Option<String>,
}

fn unique(values: &[String]) -> bool {
    !values.is_empty()
        && values.iter().all(|v| !v.trim().is_empty())
        && values.iter().collect::<BTreeSet<_>>().len() == values.len()
}

impl Operation {
    fn validate(
        &self,
        slug: &str,
        root: &Path,
        cargo: &TomlValue,
        rest: bool,
        graphql: bool,
    ) -> Result<()> {
        ensure!(
            exact_test_identifier(&self.target)
                && unique(&self.features)
                && self.features.iter().all(|f| !f.starts_with('-')
                    && f.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    && cargo
                        .get("features")
                        .is_some_and(|table| table.get(f).is_some())),
            "Invalid API target or undeclared features"
        );
        let target = root.join("tests").join(&self.target);
        ensure!(
            target.with_extension("rs").is_file() ^ target.join("main.rs").is_file(),
            "Missing or ambiguous integration target '{}'",
            self.target
        );
        ensure!(
            unique(&self.migration_owners)
                && self.migration_owners.iter().any(|s| s == slug)
                && unique(&self.providers)
                && unique(&self.exclusions)
                && !self.authority.trim().is_empty()
                && !self.audience.trim().is_empty(),
            "Missing API fixture or exclusions"
        );
        let http = self.cases.contains_key("rest");
        let schema = self.cases.contains_key("graphql");
        ensure!(http || schema, "Operation requires a wire contract");
        ensure!(!http || rest, "Missing published REST adapter");
        ensure!(!schema || graphql, "Missing published GraphQL adapter");
        let mut required = BTreeSet::new();
        if http {
            required.insert("rest");
        }
        if schema {
            required.insert("graphql");
        }
        if http && schema {
            required.insert("parity");
            if self.write {
                required.extend(["rest-to-graphql", "graphql-to-rest"]);
            }
        }
        ensure!(
            self.cases.keys().map(String::as_str).eq(required)
                && self.cases.values().collect::<BTreeSet<_>>().len() == self.cases.len()
                && self
                    .cases
                    .values()
                    .all(|name| name.split("::").all(exact_test_identifier)),
            "Missing, duplicate or unsupported API case"
        );
        ensure!(
            self.database
                .as_ref()
                .is_none_or(|case| case.split("::").all(exact_test_identifier))
                && self
                    .database_check
                    .as_ref()
                    .is_none_or(|kind| self.database.is_some() && self.cases.contains_key(kind)),
            "Unreviewed PostgreSQL operation comparison"
        );
        Ok(())
    }
}

fn owner_revision(root: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for name in [
        "Cargo.toml",
        "rustok-module.toml",
        "src",
        "tests",
        "contracts",
    ] {
        let path = root.join(name);
        if path.try_exists()? {
            hash.update(name);
            if path.is_dir() {
                hash.update(crate::migrations::copied_source_digest(&path)?);
            } else {
                hash.update(Sha256::digest(fs::read(path)?));
            }
        }
    }
    Ok(hex::encode(hash.finalize()))
}

impl Selection<'_> {
    pub fn run(self, slug: &str, dry_run: bool, resolve: bool) -> Result<()> {
        let operation = self.operation.context("Missing --operation")?;
        ensure!(exact_test_identifier(operation), "Invalid operation");
        let path = manifest_path();
        let manifest = load_manifest_from(&path)?;
        let workspace = load_workspace_manifest()?;
        let spec = manifest.modules.get(slug).context("Unknown module")?;
        let (owner_path, package) = load_exact_profile_owner(&path, slug, spec, &workspace)?;
        let owner = load_module_package_manifest(&owner_path)?;
        let root = owner_path.parent().context("Missing owner directory")?;
        let cargo_path = root.join("Cargo.toml");
        let cargo = load_toml_value(&cargo_path)?;
        let recipe: Operation = cargo
            .get("package")
            .and_then(|p| p.get("metadata"))
            .and_then(|m| m.get("rustok"))
            .and_then(|m| m.get("api-tests"))
            .and_then(|ops| ops.get(operation))
            .with_context(|| format!("Unreviewed API operation '{slug}/{operation}'"))?
            .clone()
            .try_into()
            .context("Invalid owner API recipe")?;
        recipe.validate(
            slug,
            root,
            &cargo,
            owner.provides.http.is_some_and(|h| h.axum_router.is_some()),
            owner
                .provides
                .graphql
                .is_some_and(|g| g.query.is_some() && (!recipe.write || g.mutation.is_some())),
        )?;
        let mut labels = Vec::new();
        let mut plan = if self.database {
            let case = recipe
                .database
                .as_deref()
                .context("No reviewed PostgreSQL case for this operation")?;
            let kind = recipe.database_check.as_deref().unwrap_or("database");
            ensure!(
                self.check.is_none_or(|value| value == kind) && self.case.is_none_or(|v| v == case),
                "Unsupported database selection"
            );
            labels.push((kind, case));
            let mut reviewed =
                build_module_database_test_plan(&path, &manifest, slug, spec, &workspace, case)?;
            let fixture = &reviewed
                .database_case
                .as_ref()
                .expect("reviewed database plan")
                .fixture;
            if recipe.database_check.is_some() {
                ensure!(
                    fixture.features == recipe.features,
                    "Database comparison fixture features differ from the reviewed operation"
                );
            }
            // The API report consumes the same redacted effect counters as integration.
            reviewed.commands[0].argv.push("--show-output".into());
            reviewed
        } else {
            let mut commands = Vec::new();
            for (kind, name) in &recipe.cases {
                if self.check.is_some_and(|v| v != kind) || self.case.is_some_and(|v| v != name) {
                    continue;
                }
                labels.push((kind.as_str(), name.as_str()));
                commands.push(ModuleCommandPreview {
                    label: format!("{operation} {kind}"),
                    argv: vec![
                        "cargo".into(),
                        "test".into(),
                        "--locked".into(),
                        "-p".into(),
                        package.name.clone(),
                        "--no-default-features".into(),
                        "--features".into(),
                        recipe.features.join(","),
                        "--test".into(),
                        recipe.target.clone(),
                        name.clone(),
                        "--".into(),
                        "--exact".into(),
                        "--show-output".into(),
                    ],
                });
            }
            ensure!(
                !commands.is_empty(),
                "Unsupported API selection for '{slug}/{operation}': {}",
                recipe.exclusions.join(", ")
            );
            let target = module_test_cargo_target("module crate", &package.name, &cargo_path)?;
            let migration_sources = module_test_migration_sources(root)?;
            ensure!(!migration_sources.is_empty(), "Missing owner migrations");
            ModuleTestPlanPreview {
                slug: slug.to_owned(),
                version: package.version.clone(),
                scope: Some(ModuleTestScopePreview {
                    selected_owners: vec![ModuleTestOwnerPreview {
                        slug: slug.into(),
                        crate_name: package.name,
                        version: package.version,
                        migration_sources,
                    }],
                    required_edges: Vec::new(),
                    cargo_targets: vec![target],
                    starts_host: false,
                    starts_services: false,
                    explicit_wasm_target: false,
                    unresolved: vec!["resolved_transitive_cargo_packages_and_features"],
                }),
                unit_case: None,
                integration_case: None,
                database_case: None,
                cargo_graphs: None,
                commands,
            }
        };
        if resolve {
            crate::module_cargo_graph::resolve_module_test_graphs(&mut plan, &manifest)?;
        }
        let mut report = json!({
            "owner_revision_sha256": owner_revision(root)?, "operation": operation,
            "profile": if self.database {"database"} else {"integration"},
            "database": if self.database {"disposable-postgres"} else {"sqlite-memory"},
            "audience":recipe.audience, "authority":recipe.authority,
            "binding":"embedded owner", "client_host_required":false,
            "selected":labels, "plan":plan,
        });
        if !self.database {
            report["fixture"] = json!({"providers":recipe.providers,"migration_owners":recipe.migration_owners,
                "features":recipe.features,"exclusions":recipe.exclusions,"external_services":[]});
        }
        if dry_run {
            println!("{}", serde_json::to_string_pretty(&report)?);
            return Ok(());
        }
        if !self.json {
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        let mut results = Vec::new();
        let mut passed = 0;
        let mut failed = 0;
        let mut missing = 0;
        for ((kind, case), command) in labels.iter().zip(&plan.commands) {
            let output = if let Some(db) = &plan.database_case {
                disposable_postgres_url()
                    .and_then(|url| exact_output(command, Some((&db.fixture.owner_url_env, &url))))
            } else {
                exact_output(command, None)
            };
            let effects = output
                .as_ref()
                .map(|out| safe_counts(&String::from_utf8_lossy(&out.stdout)))
                .unwrap_or_default();
            let (status, observed) = match output {
                Ok(out) => observation(
                    out.status.success(),
                    &String::from_utf8_lossy(&out.stdout),
                    case,
                ),
                Err(_) => ("unverified", "fixture or process unavailable"),
            };
            passed += usize::from(status == "passed");
            failed += usize::from(status == "failed");
            missing += usize::from(status == "missing");
            if !self.json {
                println!(
                    "{slug}/{operation} {kind} {case} {status} (expected one pass, observed {observed})"
                );
            }
            if !self.json {
                for count in &effects {
                    println!(
                        "  {} expected {}, observed {}",
                        count.measure, count.expected, count.observed
                    );
                }
            }
            results.push(json!({"effects":effects,"check":kind,"case":case,"status":status,"expected":"one exact passing case","observed":observed}));
        }
        let total = labels.len();
        let unverified = total - passed - failed - missing;
        report["results"] = results.into();
        report["totals"] = json!({"selected":total,"passed":passed,"failed":failed,"missing":missing,"unverified":unverified});
        if self.json {
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            println!(
                "{passed}/{total} passed, {failed} failed, {missing} missing, {unverified} unverified"
            );
        }
        ensure!(passed == total, "Required API evidence incomplete");
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Count {
    measure: &'static str,
    expected: u64,
    observed: u64,
}

// --show-output keeps per-test capture. Admit only explicitly instrumented counts.
fn safe_counts(stdout: &str) -> Vec<Count> {
    let mut counts = Vec::new();
    for line in stdout.lines() {
        let Some(value) = line.strip_prefix("rustok-api-count ") else {
            continue;
        };
        let mut parts = value.split_ascii_whitespace();
        let label = parts.next();
        let Some(measure) = ["rows", "translations", "events", "receipts"]
            .into_iter()
            .find(|&m| label == Some(m))
        else {
            continue;
        };
        if let (Some(expected), Some(observed), None) = (
            parts.next().and_then(|s| s.parse().ok()),
            parts.next().and_then(|s| s.parse().ok()),
            parts.next(),
        ) {
            let count = Count {
                measure,
                expected,
                observed,
            };
            if !counts.contains(&count) {
                counts.push(count);
            }
        }
    }
    counts
}

// Never copy a child diagnostic, body, fixture URL or panic value into a report.
fn observation(success: bool, stdout: &str, case: &str) -> (&'static str, &'static str) {
    if success && verify_exact_library_result(stdout, case).is_ok() {
        return ("passed", "one exact passing case");
    }
    let test_lines = || {
        stdout
            .lines()
            .filter(|line| line.starts_with("test ") && !line.starts_with("test result:"))
    };
    let summaries = || {
        stdout
            .lines()
            .filter(|line| line.starts_with("test result:"))
    };
    if success
        && test_lines().count() == 0
        && summaries().count() == 1
        && summaries().any(|l| l.starts_with("test result: ok. 0 passed; 0 failed; 0 ignored;"))
    {
        return ("missing", "zero matching tests");
    }
    if !success
        && summaries().count() == 1
        && summaries()
            .any(|line| line.starts_with("test result: FAILED. 0 passed; 1 failed; 0 ignored;"))
        && test_lines().eq([format!("test {case} ... FAILED").as_str()])
    {
        // Only finite, fixed assertion categories cross the reporting boundary.
        for (marker, description) in [
            ("rustok-api:response-field", "response field mismatch"),
            ("rustok-api:row-count", "row count mismatch"),
            ("rustok-api:event-count", "event count mismatch"),
        ] {
            if stdout
                .lines()
                .any(|line| line.starts_with("assertion ") && line.ends_with(marker))
            {
                return ("failed", description);
            }
        }
        return ("failed", "named test failed");
    }
    ("unverified", "missing, skipped, ambiguous or not executed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsupported_combinations_before_launch() {
        for flags in [
            "--parity",
            "--operation create_post --profile unit",
            "--operation create_post --test post_creation",
            "--operation create_post --contract native",
            "--operation create_post --parity --contract graphql",
            "--operation create_post --parity --case arbitrary",
            "--operation create_post --cross-transport both",
            "--operation create_post --case unreviewed",
            "--operation create_post --profile database --parity",
            "--operation missing",
        ] {
            let args = format!("blog {flags} --dry-run")
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>();
            assert!(module_test_command(&args).is_err(), "{flags}");
        }
    }

    #[test]
    fn matching_case_must_run_once_and_reports_do_not_forward_diagnostics() {
        let pass = "test a ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored;";
        assert_eq!(observation(true, pass, "a").0, "passed");
        assert_eq!(
            observation(true, &format!("{pass}\n{pass}"), "a").0,
            "unverified"
        );
        assert_eq!(observation(true, pass, "b").0, "unverified");
        assert_eq!(
            observation(true, "test result: ok. 0 passed; 0 failed; 0 ignored;", "a").0,
            "missing"
        );
        assert_eq!(observation(false, "compiler error", "a").0, "unverified");
        let failure = "test a ... FAILED\nassertion failed: rustok-api:response-field\nsecret\ntest result: FAILED. 0 passed; 1 failed; 0 ignored;";
        assert_eq!(
            observation(false, failure, "a"),
            ("failed", "response field mismatch")
        );
        assert_eq!(observation(false, failure, "other").0, "unverified");
        assert_eq!(
            observation(false, &format!("test unexpected ... ok\n{failure}"), "a").0,
            "unverified"
        );
        let empty = "test result: ok. 0 passed; 0 failed; 0 ignored;";
        assert_eq!(
            observation(true, &format!("{empty}\n{empty}"), "a").0,
            "unverified"
        );
        assert_eq!(
            observation(true, &format!("test a ... ok\n{empty}"), "a").0,
            "unverified"
        );
    }

    #[test]
    fn blog_contracts_require_wired_distinct_cases() {
        let root = workspace_root().join("crates/modules/rustok-blog");
        let cargo = load_toml_value(&root.join("Cargo.toml")).unwrap();
        for name in ["create_post", "edit_post"] {
            let mut operation: Operation = cargo["package"]["metadata"]["rustok"]["api-tests"]
                [name]
                .clone()
                .try_into()
                .unwrap();
            operation
                .validate("blog", &root, &cargo, true, true)
                .unwrap();
            assert!(
                operation
                    .validate("blog", &root, &cargo, false, true)
                    .is_err()
            );
            assert!(
                operation
                    .validate("blog", &root, &cargo, true, false)
                    .is_err()
            );
            operation.cases.remove("parity");
            assert!(
                operation
                    .validate("blog", &root, &cargo, true, true)
                    .is_err()
            );
            operation
                .cases
                .insert("parity".into(), operation.cases["rest"].clone());
            assert!(
                operation
                    .validate("blog", &root, &cargo, true, true)
                    .is_err()
            );
        }
    }
}
