use super::*;
use rustok_manifest::{
    deployment::{DeploymentPackage, validate_deployment_selection},
    native_build, validate_modules_manifest,
};
use std::collections::BTreeMap;

const PROFILE_OWNER: &str = "auth";
const PROFILE_CLIENT: &str = "leptos-admin";
const PROFILE_CASE: &str = "core_admin_login";
const PROFILE_TEST: &str = "tests/rust-hosts/core-admin-auth.spec.ts";
const PROFILE_TITLE: &str = "embedded Admin rejects invalid login and admits fixture operator";
const PROFILE_URL: &str = "http://127.0.0.1:5150";
const PROFILE_EMAIL: &str = "browser-smoke@example.invalid";
const FIXTURE_URL_ENV: &str = "RUSTOK_XTASK_BROWSER_BASE_URL";
const FIXTURE_OPT_IN_ENV: &str = "RUSTOK_XTASK_BROWSER_DISPOSABLE";
const FIXTURE_EMAIL_ENV: &str = "RUSTOK_XTASK_BROWSER_EMAIL";
const FIXTURE_PASSWORD_ENV: &str = "RUSTOK_XTASK_BROWSER_PASSWORD";

/// The current browser profile is a deliberately reviewed host fixture, not an
/// inferred test for every owner. The CI workflow owns host startup and teardown;
/// the CLI owns the exact reviewed composition preview and one browser case.
#[derive(Debug, Serialize)]
pub(crate) struct BrowserTestPlan {
    slug: String,
    profile: &'static str,
    case: &'static str,
    client: &'static str,
    base_url: &'static str,
    tenant_slug: &'static str,
    selected_owners: Vec<String>,
    server_feature_roots: Vec<String>,
    admin_feature_roots: Vec<String>,
    host_manifest_toml: String,
    preparation_workflow: &'static str,
    prerequisite_services: Vec<&'static str>,
    credential_environment: Vec<&'static str>,
    requires_prepared_host: bool,
    cli_starts_host: bool,
    unresolved: Vec<&'static str>,
    commands: Vec<ModuleCommandPreview>,
}

pub(crate) fn build_browser_plan(
    manifest_path: &Path,
    project: &Manifest,
    slug: &str,
    client: &str,
    case: &str,
) -> Result<BrowserTestPlan> {
    anyhow::ensure!(
        (slug, client, case) == (PROFILE_OWNER, PROFILE_CLIENT, PROFILE_CASE),
        "No reviewed browser fixture for owner '{slug}', client '{client}', case '{case}'"
    );
    let root = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let mut selected = load_manifest_from(&root.join("modules.browser-smoke.toml"))?;
    let core = project
        .modules
        .iter()
        .filter(|(_, spec)| spec.required)
        .map(|(slug, spec)| (slug.clone(), spec.clone()))
        .collect::<BTreeMap<_, _>>();
    anyhow::ensure!(
        selected.modules == core && selected.modules.contains_key(PROFILE_OWNER),
        "Browser Core fixture no longer matches the reviewed required project owners"
    );

    let build = selected
        .build
        .as_mut()
        .context("Browser fixture has no build topology")?;
    build.target = Some("x86_64-unknown-linux-gnu".into());
    build.profile = Some("dev".into());
    let server = build
        .server
        .as_mut()
        .context("Browser fixture has no server topology")?;
    server.embed_admin = Some(true);
    server.embed_storefront = Some(false);
    let admin = build
        .admin
        .as_mut()
        .context("Browser fixture has no Admin topology")?;
    anyhow::ensure!(
        admin.stack.as_deref() == Some("leptos"),
        "Browser fixture must use Leptos Admin"
    );
    admin.public_url = Some(format!("{PROFILE_URL}/admin/"));
    admin.redirect_uris = Some(vec![format!("{PROFILE_URL}/admin/auth/callback")]);
    build.storefront = None;

    validate_modules_manifest(&selected).context("Invalid browser Core project")?;
    let workspace = load_workspace_manifest()?;
    let mut packages = BTreeMap::new();
    for (owner_slug, spec) in &selected.modules {
        let path = module_package_manifest_path(manifest_path, spec)
            .with_context(|| format!("Browser Core owner '{owner_slug}' is not materialized"))?;
        let raw =
            fs::read_to_string(&path).with_context(|| format!("Cannot read {}", path.display()))?;
        let package = DeploymentPackage::parse(&raw)
            .with_context(|| format!("Cannot parse {}", path.display()))?;
        let cargo = load_resolved_cargo_package(&path.with_file_name("Cargo.toml"), &workspace)?;
        anyhow::ensure!(
            cargo.name == spec.crate_name && cargo.version == package.manifest.module.version,
            "Browser Core owner '{owner_slug}' package identity or version mismatch"
        );
        packages.insert(owner_slug.clone(), package);
    }
    validate_deployment_selection(&selected, &packages)?;

    let server_cargo = fs::read_to_string(root.join("apps/server/Cargo.toml"))?;
    let graph = native_build::ServerFeatureGraph::from_cargo_toml(&server_cargo)?;
    let installed = |owner: &str| selected.modules.contains_key(owner);
    let server_feature_roots = graph
        .composition_roots(&installed, true, false)
        .map_err(|error| anyhow::anyhow!(error))?;
    let effective = graph
        .effective_module_slugs(&server_feature_roots)
        .map_err(|error| anyhow::anyhow!(error))?;
    anyhow::ensure!(
        graph
            .omitted_module_features(&effective, &installed)
            .is_empty()
            && native_build::unexpected_module_features(&effective, installed).is_empty(),
        "Browser Core feature roots do not match the selected owner composition"
    );
    let admin_feature_roots =
        native_build::leptos_features(native_build::LeptosSurface::Admin, "csr", installed);
    let owner_test = root.join("apps/next-admin").join(PROFILE_TEST);
    anyhow::ensure!(
        owner_test.is_file(),
        "Reviewed browser test source is missing"
    );

    Ok(BrowserTestPlan {
        slug: slug.to_owned(),
        profile: "browser",
        case: PROFILE_CASE,
        client: PROFILE_CLIENT,
        base_url: PROFILE_URL,
        tenant_slug: "default",
        selected_owners: selected.modules.keys().cloned().collect(),
        server_feature_roots,
        admin_feature_roots,
        host_manifest_toml: toml::to_string_pretty(&selected)?,
        preparation_workflow: ".github/workflows/rust-host-browser-smoke.yml",
        prerequisite_services: vec!["disposable PostgreSQL", "one Rust monolith", "Chromium"],
        credential_environment: vec![
            FIXTURE_OPT_IN_ENV,
            FIXTURE_URL_ENV,
            FIXTURE_EMAIL_ENV,
            FIXTURE_PASSWORD_ENV,
        ],
        requires_prepared_host: true,
        cli_starts_host: false,
        unresolved: vec![
            "compiled_migration_features",
            "host_readiness",
            "browser_execution",
        ],
        commands: vec![ModuleCommandPreview {
            label: "one reviewed live Leptos Admin browser case (apps/next-admin runner)"
                .to_owned(),
            argv: vec![
                "npx".into(),
                "--no-install".into(),
                "playwright".into(),
                "test".into(),
                "--config".into(),
                "playwright.rust-hosts.config.ts".into(),
                PROFILE_TEST.into(),
                "--grep".into(),
                format!("{PROFILE_TITLE}$"),
                "--reporter=json".into(),
            ],
        }],
    })
}

fn require_disposable_fixture(opt_in: &str, url: &str, email: &str, password: &str) -> Result<()> {
    anyhow::ensure!(
        opt_in == "1" && url == PROFILE_URL && email == PROFILE_EMAIL && !password.is_empty(),
        "Browser profile requires an explicitly opted-in loopback fixture and disposable credentials"
    );
    Ok(())
}

fn verify_browser_report(report: &serde_json::Value) -> Result<()> {
    let stats = report
        .get("stats")
        .context("Browser runner has no execution statistics")?;
    anyhow::ensure!(
        stats.get("expected").and_then(|value| value.as_u64()) == Some(1)
            && ["unexpected", "flaky", "skipped"]
                .into_iter()
                .all(|key| { stats.get(key).and_then(|value| value.as_u64()) == Some(0) }),
        "Browser profile did not execute exactly one passing, unskipped case"
    );
    Ok(())
}

pub(crate) fn run_browser_case(plan: &BrowserTestPlan) -> Result<()> {
    let read = |name: &str| {
        std::env::var(name)
            .with_context(|| format!("Set {name} explicitly for the disposable host fixture"))
    };
    let opt_in = read(FIXTURE_OPT_IN_ENV)?;
    let url = read(FIXTURE_URL_ENV)?;
    let email = read(FIXTURE_EMAIL_ENV)?;
    let password = read(FIXTURE_PASSWORD_ENV)?;
    require_disposable_fixture(&opt_in, &url, &email, &password)?;
    let command = plan
        .commands
        .first()
        .context("Browser plan has no exact command")?;
    let output = Command::new(&command.argv[0])
        .args(&command.argv[1..])
        .env("RUSTOK_BROWSER_BASE_URL", &url)
        .env("RUSTOK_BROWSER_TENANT_SLUG", plan.tenant_slug)
        .current_dir(workspace_root().join("apps/next-admin"))
        .output()
        .context("Cannot launch the reviewed Chromium case")?;
    let redact = |value: &[u8]| {
        String::from_utf8_lossy(value).replace(password.as_str(), "[redacted fixture password]")
    };
    if !output.status.success() {
        eprintln!("{}", redact(&output.stdout));
        eprintln!("{}", redact(&output.stderr));
        anyhow::bail!("Browser case '{}' failed: {}", plan.case, output.status);
    }
    let report: serde_json::Value = serde_json::from_slice(&output.stdout)
        .context("Cannot read the browser execution report")?;
    verify_browser_report(&report)?;
    println!("Browser profile: 1 passed; 0 failed; 0 skipped");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_plan_selects_exact_core_embedded_admin_and_refuses_other_clients() {
        let path = workspace_root().join("modules.toml");
        let project = load_manifest_from(&path).unwrap();
        let plan = build_browser_plan(&path, &project, PROFILE_OWNER, PROFILE_CLIENT, PROFILE_CASE)
            .unwrap();
        let selected = rustok_manifest::parse_modules_manifest(&plan.host_manifest_toml).unwrap();
        assert_eq!(selected.modules.len(), 13);
        assert!(selected.modules.values().all(|spec| spec.required));
        let build = selected.build.unwrap();
        let server = build.server.unwrap();
        assert_eq!(server.embed_admin, Some(true));
        assert_eq!(server.embed_storefront, Some(false));
        assert!(build.storefront.is_none());
        assert!(
            plan.server_feature_roots
                .iter()
                .any(|feature| feature == "embed-admin")
        );
        assert!(
            !plan
                .server_feature_roots
                .iter()
                .any(|feature| feature == "embed-storefront")
        );
        assert_eq!(plan.commands.len(), 1);
        assert!(plan.commands[0].argv.iter().any(|arg| arg == PROFILE_TEST));
        assert!(
            build_browser_plan(&path, &project, PROFILE_OWNER, "next-admin", PROFILE_CASE).is_err()
        );
        assert!(build_browser_plan(&path, &project, "blog", PROFILE_CLIENT, PROFILE_CASE).is_err());
    }

    #[test]
    fn browser_execution_refuses_unsafe_fixture_and_nonpassing_report() {
        assert!(require_disposable_fixture("1", PROFILE_URL, PROFILE_EMAIL, "secret").is_ok());
        for (opt_in, url, email, password) in [
            ("0", PROFILE_URL, PROFILE_EMAIL, "secret"),
            ("1", "https://example.com", PROFILE_EMAIL, "secret"),
            ("1", PROFILE_URL, "real@example.com", "secret"),
            ("1", PROFILE_URL, PROFILE_EMAIL, ""),
        ] {
            assert!(require_disposable_fixture(opt_in, url, email, password).is_err());
        }
        let report = |expected, skipped| {
            serde_json::json!({
                "stats": {"expected": expected, "unexpected": 0, "flaky": 0, "skipped": skipped}
            })
        };
        assert!(verify_browser_report(&report(1, 0)).is_ok());
        assert!(verify_browser_report(&report(0, 1)).is_err());
        assert!(verify_browser_report(&report(2, 0)).is_err());
    }
}
