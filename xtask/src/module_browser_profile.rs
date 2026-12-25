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
const NEXT_CLIENT: &str = "next-admin";
const NEXT_CASE: &str = "core_admin_session_recovery";
const NEXT_TEST: &str = "tests/auth-session/session-recovery.spec.ts";
const NEXT_TITLE: &str =
    "two tabs recover one session after a lost refresh response, then sign out";
const NEXT_URL: &str = "http://127.0.0.1:3517";
const PROFILE_EMAIL: &str = "browser-smoke@example.invalid";
const FIXTURE_URL_ENV: &str = "RUSTOK_XTASK_BROWSER_BASE_URL";
const FIXTURE_OPT_IN_ENV: &str = "RUSTOK_XTASK_BROWSER_DISPOSABLE";
const FIXTURE_EMAIL_ENV: &str = "RUSTOK_XTASK_BROWSER_EMAIL";
const FIXTURE_PASSWORD_ENV: &str = "RUSTOK_XTASK_BROWSER_PASSWORD";

/// Each browser profile is a deliberately reviewed host fixture, not an
/// inferred test for every owner. CI owns Rust host startup and teardown;
/// the CLI owns the exact reviewed composition preview and one browser case.
#[derive(Clone, Copy)]
struct ReviewedBrowserFixture {
    client: &'static str,
    case: &'static str,
    test: &'static str,
    title: &'static str,
    base_url: &'static str,
    config: &'static str,
    embed_admin: bool,
}

const LEPTOS_FIXTURE: ReviewedBrowserFixture = ReviewedBrowserFixture {
    client: PROFILE_CLIENT,
    case: PROFILE_CASE,
    test: PROFILE_TEST,
    title: PROFILE_TITLE,
    base_url: PROFILE_URL,
    config: "playwright.rust-hosts.config.ts",
    embed_admin: true,
};
const NEXT_FIXTURE: ReviewedBrowserFixture = ReviewedBrowserFixture {
    client: NEXT_CLIENT,
    case: NEXT_CASE,
    test: NEXT_TEST,
    title: NEXT_TITLE,
    base_url: NEXT_URL,
    config: "playwright.auth-session.config.ts",
    embed_admin: false,
};
#[derive(Debug, Serialize)]
pub(crate) struct BrowserTestPlan {
    slug: String,
    profile: &'static str,
    case: &'static str,
    client: &'static str,
    base_url: &'static str,
    backend_url: &'static str,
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
    runner_starts_client: bool,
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
    let fixture = match (slug, client, case) {
        (PROFILE_OWNER, PROFILE_CLIENT, PROFILE_CASE) => LEPTOS_FIXTURE,
        (PROFILE_OWNER, NEXT_CLIENT, NEXT_CASE) => NEXT_FIXTURE,
        _ => anyhow::bail!(
            "No reviewed browser fixture for owner '{slug}', client '{client}', case '{case}'"
        ),
    };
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
    server.embed_admin = Some(fixture.embed_admin);
    server.embed_storefront = Some(false);
    let admin = build
        .admin
        .as_mut()
        .context("Browser fixture has no Admin topology")?;
    anyhow::ensure!(
        admin.stack.as_deref() == Some("leptos"),
        "Browser fixture must use Leptos Admin"
    );
    if fixture.embed_admin {
        admin.public_url = Some(format!("{PROFILE_URL}/admin/"));
        admin.redirect_uris = Some(vec![format!("{PROFILE_URL}/admin/auth/callback")]);
    } else {
        admin.stack = Some("next".into());
        admin.public_url = Some(NEXT_URL.into());
        admin.redirect_uris = Some(vec![format!("{NEXT_URL}/auth/callback")]);
    }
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
        .composition_roots(&installed, fixture.embed_admin, false)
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
    let admin_feature_roots = if fixture.embed_admin {
        native_build::leptos_features(native_build::LeptosSurface::Admin, "csr", installed)
    } else {
        Vec::new()
    };
    let owner_test = root.join("apps/next-admin").join(fixture.test);
    let runner_config = root.join("apps/next-admin").join(fixture.config);
    anyhow::ensure!(
        owner_test.is_file() && runner_config.is_file(),
        "Reviewed browser test source or runner configuration is missing"
    );

    Ok(BrowserTestPlan {
        slug: slug.to_owned(),
        profile: "browser",
        case: fixture.case,
        client: fixture.client,
        base_url: fixture.base_url,
        backend_url: PROFILE_URL,
        tenant_slug: "default",
        selected_owners: selected.modules.keys().cloned().collect(),
        server_feature_roots,
        admin_feature_roots,
        host_manifest_toml: toml::to_string_pretty(&selected)?,
        preparation_workflow: ".github/workflows/rust-host-browser-smoke.yml",
        prerequisite_services: if fixture.embed_admin {
            vec!["disposable PostgreSQL", "one Rust monolith", "Chromium"]
        } else {
            vec![
                "disposable PostgreSQL",
                "one Rust monolith",
                "loopback Next Admin and session fault proxy (browser runner)",
                "Chromium",
            ]
        },
        credential_environment: vec![
            FIXTURE_OPT_IN_ENV,
            FIXTURE_URL_ENV,
            FIXTURE_EMAIL_ENV,
            FIXTURE_PASSWORD_ENV,
        ],
        requires_prepared_host: true,
        cli_starts_host: false,
        runner_starts_client: !fixture.embed_admin,
        unresolved: vec![
            "compiled_migration_features",
            "host_readiness",
            "browser_execution",
        ],
        commands: vec![ModuleCommandPreview {
            label: format!("one reviewed live {} browser case", fixture.client),
            argv: vec![
                "npx".into(),
                "--no-install".into(),
                "playwright".into(),
                "test".into(),
                "--config".into(),
                fixture.config.into(),
                fixture.test.into(),
                "--grep".into(),
                format!("{}$", fixture.title),
                "--reporter=json".into(),
            ],
        }],
    })
}

fn require_disposable_fixture(
    expected_url: &str,
    opt_in: &str,
    url: &str,
    email: &str,
    password: &str,
) -> Result<()> {
    anyhow::ensure!(
        opt_in == "1" && url == expected_url && email == PROFILE_EMAIL && !password.is_empty(),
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
    require_disposable_fixture(plan.base_url, &opt_in, &url, &email, &password)?;
    let command = plan
        .commands
        .first()
        .context("Browser plan has no exact command")?;
    let mut process = Command::new(&command.argv[0]);
    process
        .args(&command.argv[1..])
        .current_dir(workspace_root().join("apps/next-admin"));
    if plan.client == NEXT_CLIENT {
        // Only the test worker gets the disposable credentials. The existing
        // Playwright auth config blanks these for the Next.js child process.
        // Do not forward the host/xtask password aliases to that child.
        process
            .env("RUSTOK_AUTH_E2E_API_ORIGIN", plan.backend_url)
            .env("RUSTOK_AUTH_E2E_EMAIL", &email)
            .env("RUSTOK_AUTH_E2E_PASSWORD", &password)
            .env("RUSTOK_AUTH_E2E_TENANT", plan.tenant_slug)
            .env_remove(FIXTURE_PASSWORD_ENV)
            .env_remove("SUPERADMIN_PASSWORD");
    } else {
        process
            .env("RUSTOK_BROWSER_BASE_URL", &url)
            .env("RUSTOK_BROWSER_TENANT_SLUG", plan.tenant_slug);
    }
    let output = process
        .output()
        .context("Cannot launch the reviewed Chromium case")?;
    let redact = |value: &[u8]| {
        String::from_utf8_lossy(value).replace(password.as_str(), "[redacted fixture password]")
    };
    if !output.status.success() {
        if plan.client == NEXT_CLIENT {
            // The auth runner's report may include credentials or session
            // material if a future assertion changes. Emit only numeric facts.
            if let Ok(report) = serde_json::from_slice::<serde_json::Value>(&output.stdout) {
                let counter = |key: &str| {
                    report["stats"][key]
                        .as_u64()
                        .map_or("unknown".to_owned(), |n| n.to_string())
                };
                eprintln!(
                    "Next Admin browser report: expected={}, unexpected={}, flaky={}, skipped={}",
                    counter("expected"),
                    counter("unexpected"),
                    counter("flaky"),
                    counter("skipped"),
                );
                // This reviewed case is a top-level test. Report only bounded
                // numeric locations, never assertion text, URLs or stack frames.
                let locations = report["suites"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|suite| suite["specs"].as_array())
                    .flatten()
                    .filter_map(|spec| spec["tests"].as_array())
                    .flatten()
                    .filter_map(|test| test["results"].as_array())
                    .flatten()
                    .filter_map(|result| result["errors"].as_array())
                    .flatten()
                    .filter_map(|error| error["location"]["line"].as_u64())
                    .take(4);
                for line in locations {
                    eprintln!("Auth runner failure location: line {line}");
                }
            }
            eprintln!("Raw auth runner output withheld from diagnostics");
        } else {
            eprintln!("{}", redact(&output.stdout));
            eprintln!("{}", redact(&output.stderr));
        }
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
    fn browser_plan_selects_exact_core_external_next_admin_and_no_embedded_ui() {
        let path = workspace_root().join("modules.toml");
        let project = load_manifest_from(&path).unwrap();
        let plan =
            build_browser_plan(&path, &project, PROFILE_OWNER, NEXT_CLIENT, NEXT_CASE).unwrap();
        let manifest = rustok_manifest::parse_modules_manifest(&plan.host_manifest_toml).unwrap();
        assert_eq!(manifest.modules.len(), 13);
        assert!(manifest.modules.values().all(|spec| spec.required));
        let build = manifest.build.unwrap();
        let server = build.server.unwrap();
        assert_eq!(server.embed_admin, Some(false));
        assert_eq!(server.embed_storefront, Some(false));
        assert!(build.storefront.is_none());
        let admin = build.admin.unwrap();
        assert_eq!(admin.stack.as_deref(), Some("next"));
        assert_eq!(admin.public_url.as_deref(), Some(NEXT_URL));
        assert!(plan.admin_feature_roots.is_empty());
        assert!(
            !plan
                .server_feature_roots
                .iter()
                .any(|root| { root == "embed-admin" || root == "embed-storefront" })
        );
        assert_eq!(plan.base_url, NEXT_URL);
        assert_eq!(plan.backend_url, PROFILE_URL);
        assert!(plan.requires_prepared_host && !plan.cli_starts_host && plan.runner_starts_client);
        assert_eq!(plan.commands.len(), 1);
        let args = &plan.commands[0].argv;
        assert!(args.iter().any(|arg| arg == NEXT_TEST));
        assert!(args.iter().any(|arg| arg == NEXT_FIXTURE.config));
        assert!(args.iter().any(|arg| arg == &format!("{NEXT_TITLE}$")));
        assert!(
            build_browser_plan(&path, &project, PROFILE_OWNER, PROFILE_CLIENT, NEXT_CASE).is_err()
        );
        assert!(build_browser_plan(&path, &project, "blog", NEXT_CLIENT, NEXT_CASE).is_err());
    }

    #[test]
    fn browser_execution_refuses_unsafe_fixture_and_nonpassing_report() {
        assert!(
            require_disposable_fixture(PROFILE_URL, "1", PROFILE_URL, PROFILE_EMAIL, "secret")
                .is_ok()
        );
        assert!(
            require_disposable_fixture(NEXT_URL, "1", NEXT_URL, PROFILE_EMAIL, "secret").is_ok()
        );
        assert!(
            require_disposable_fixture(NEXT_URL, "1", PROFILE_URL, PROFILE_EMAIL, "secret")
                .is_err()
        );
        assert!(
            require_disposable_fixture(PROFILE_URL, "1", NEXT_URL, PROFILE_EMAIL, "secret")
                .is_err()
        );
        for (opt_in, url, email, password) in [
            ("0", PROFILE_URL, PROFILE_EMAIL, "secret"),
            ("1", "https://example.com", PROFILE_EMAIL, "secret"),
            ("1", PROFILE_URL, "real@example.com", "secret"),
            ("1", PROFILE_URL, PROFILE_EMAIL, ""),
        ] {
            assert!(require_disposable_fixture(PROFILE_URL, opt_in, url, email, password).is_err());
            assert!(require_disposable_fixture(NEXT_URL, opt_in, url, email, password).is_err());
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
