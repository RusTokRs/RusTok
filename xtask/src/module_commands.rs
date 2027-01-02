use super::*;
use crate::manifest_validation::module_validate_command;

const MODULE_TEST_USAGE: &str = "cargo xtask module test <slug> --operation <name> [--profile integration|database] [--contract rest|graphql | --parity | --cross-transport rest-to-graphql|graphql-to-rest | --case <name>] [--dry-run] [--resolve-cargo-graph] [--expect-selection <sha256>] [--json] | cargo xtask module test <slug> [--test <target> | --profile <unit|integration|database|browser> --case <exact-case> [--client <leptos-admin|next-admin>]] [--dry-run [--resolve-cargo-graph]] | cargo xtask module test <slug> --profile platform --composition <core|content|digital-case> --dry-run";

pub(crate) fn module_command(args: &[String]) -> Result<()> {
    if args.is_empty() {
        print_module_usage();
        anyhow::bail!("Missing module subcommand");
    }

    match args[0].as_str() {
        "new" | "scaffold" => scaffold_command(&args[1..]),
        "scaffold-cli" => crate::scaffold::cli::command(&args[1..]),
        "verify-scaffold" => crate::scaffold::matrix::command(&args[1..]),
        "validate" => module_validate_command(&args[1..]),
        "lint" => module_lint_command(&args[1..]),
        "test" => module_test_command(&args[1..]),
        "stage-run" => module_stage_run_command(&args[1..]),
        "runner" => module_runner_command(&args[1..]),
        "publish" => module_publish_command(&args[1..]),
        "request-changes" => module_request_changes_command(&args[1..]),
        "hold" => module_hold_command(&args[1..]),
        "resume" => module_resume_command(&args[1..]),
        "stage" => module_stage_command(&args[1..]),
        "owner-transfer" => module_owner_transfer_command(&args[1..]),
        "yank" => module_yank_command(&args[1..]),
        other => {
            print_module_usage();
            anyhow::bail!("Unknown module subcommand: {other}");
        }
    }
}

pub(crate) fn print_module_usage() {
    println!("Usage:");
    println!(
        "  cargo xtask module new <slug> [--title <title>] [--description <desc>] [--category <cat>] [--with-db --entity <name>] [--ui <dual|admin|storefront|none>]"
    );
    println!("  cargo xtask module lint <slug> [--embedded | --fba | --cli]");
    println!("  {}", crate::scaffold::cli::USAGE);
    println!("  {}", crate::scaffold::matrix::USAGE);
    println!("  cargo xtask module validate [slug]");
    println!("  {MODULE_TEST_USAGE}");
    println!(
        "  cargo xtask module stage-run <slug> <request-id> <stage> [--dry-run] [--detail <text>] (local diagnostic only)"
    );
    println!(
        "  cargo xtask module runner <runner-id> [--dry-run] [--once] [--registry-url <url>] [--runner-token <token>] [--poll-interval-ms <ms>] [--heartbeat-interval-ms <ms>] [--confirm-manual-review]"
    );
    println!(
        "  cargo xtask module publish <slug> [--dry-run] [--registry-url <url>] [--auth-token <token>] [--auto-approve --approve-auth-token <independent-reviewer-token>] [--approve-reason <text>] [--approve-reason-code <code>]"
    );
    println!(
        "  cargo xtask module request-changes <request-id> [--dry-run] [--registry-url <url>] --auth-token <token> --reason <text> --reason-code <code> --expected-revision <reviewed-revision> --idempotency-key <uuid>"
    );
    println!(
        "  cargo xtask module hold <request-id> [--dry-run] [--registry-url <url>] --auth-token <token> --reason <text> --reason-code <code> --expected-revision <reviewed-revision> --idempotency-key <uuid>"
    );
    println!(
        "  cargo xtask module resume <request-id> [--dry-run] [--registry-url <url>] --auth-token <token> --reason <text> --reason-code <code> --expected-revision <reviewed-revision> --idempotency-key <uuid>"
    );
    println!(
        "  cargo xtask module stage <request-id> <stage> <status> [--dry-run] [--reason-code <code>] [--registry-url <url>] [--auth-token <token>] [--expected-revision <revision>] [--idempotency-key <uuid>] [--requeue]"
    );
    println!(
        "  cargo xtask module owner-transfer <slug> <new-owner-user-id> [--dry-run] [--reason <text>] [--reason-code <code> --expected-revision <reviewed-revision> --idempotency-key <uuid>] [--registry-url <url>] [--auth-token <token>]"
    );
    println!(
        "  cargo xtask module yank <slug> <version> [--dry-run] [--reason <text>] [--reason-code <code> --expected-revision <reviewed-revision> --idempotency-key <uuid>] [--registry-url <url>] [--auth-token <token>]"
    );
}

/// Static architecture validation over a registered or explicitly embedded native module.
/// Does not certify compilation, transport, or FBA/FFA readiness.
pub(crate) fn module_lint_command(args: &[String]) -> Result<()> {
    if let [slug, mode] = args
        && mode == "--fba"
    {
        crate::fba_layout::lint(&crate::manifest_io::workspace_root(), slug)?;
        println!("FBA owner ports layout passed for '{slug}'.");
        return Ok(());
    }
    let (slug, selector) = match args {
        [slug] => (slug, "--module"),
        [slug, mode] if mode == "--embedded" => (slug, "--embedded"),
        [slug, mode] if mode == "--cli" => (slug, "--cli"),
        _ => anyhow::bail!("Usage: cargo xtask module lint <slug> [--embedded | --fba | --cli]"),
    };
    if slug.starts_with('-') {
        anyhow::bail!("module lint requires a native module slug, not an option");
    }
    let root = crate::manifest_io::workspace_root();
    if selector == "--embedded"
        && load_manifest_from(&root.join(manifest_path()))?
            .modules
            .contains_key(slug)
    {
        anyhow::bail!("Module '{slug}' is registered; omit --embedded");
    }
    lint_module_source(&root, slug, selector)
}

pub(crate) fn lint_module_source(root: &Path, slug: &str, selector: &str) -> Result<()> {
    let script = root
        .join("scripts")
        .join("verify")
        .join("verify-module-source-layout.mjs");
    let status = Command::new("node")
        .arg(&script)
        .arg(selector)
        .arg(slug)
        .current_dir(root)
        .status()
        .with_context(|| format!("Cannot execute native source verifier {}", script.display()))?;
    if !status.success() {
        anyhow::bail!("Architecture lint failed for '{slug}' (status {status})");
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum ModuleTestProfile {
    Exact(ExactModuleTestProfile),
    Database,
    Browser,
    Platform,
}

pub(crate) fn module_test_command(args: &[String]) -> Result<()> {
    let Some((slug, options)) = args.split_first() else {
        anyhow::bail!("module test requires a module slug");
    };
    anyhow::ensure!(
        !slug.is_empty() && !slug.starts_with('-'),
        "Usage: {MODULE_TEST_USAGE}"
    );
    let mut dry_run = false;
    let mut resolve_cargo_graph = false;
    let mut api = crate::module_api_tests::Selection::default();
    let mut integration_test = None;
    let mut profile = None;
    let mut exact_case = None;
    let mut client = None;
    let mut composition = None;
    let mut options = options.iter().map(String::as_str);
    while let Some(option) = options.next() {
        match option {
            "--dry-run" if !dry_run => dry_run = true,
            "--resolve-cargo-graph" if !resolve_cargo_graph => resolve_cargo_graph = true,
            "--operation" if api.operation.is_none() => {
                api.operation = Some(options.next().context("Missing operation")?)
            }
            "--contract" if api.check.is_none() => {
                api.check = Some(match options.next() {
                    Some(value @ ("rest" | "graphql")) => value,
                    _ => anyhow::bail!("Expected --contract rest or graphql"),
                });
            }
            "--parity" if api.check.is_none() => api.check = Some("parity"),
            "--cross-transport" if api.check.is_none() => {
                api.check = Some(match options.next() {
                    Some(value @ ("rest-to-graphql" | "graphql-to-rest")) => value,
                    _ => anyhow::bail!("Expected a supported cross-transport direction"),
                });
            }
            "--json" if !api.json => api.json = true,
            "--expect-selection" if api.expected_selection.is_none() => {
                api.expected_selection = Some(options.next().context("Missing selection SHA-256")?);
            }
            "--profile" if profile.is_none() => {
                profile = Some(match options.next() {
                    Some("unit") => ModuleTestProfile::Exact(ExactModuleTestProfile::Unit),
                    Some("integration") => {
                        ModuleTestProfile::Exact(ExactModuleTestProfile::Integration)
                    }
                    Some("database") => ModuleTestProfile::Database,
                    Some("browser") => ModuleTestProfile::Browser,
                    Some("platform") => ModuleTestProfile::Platform,
                    _ => {
                        anyhow::bail!(
                            "Only unit, integration, database, browser and platform profiles are available"
                        )
                    }
                });
            }
            "--case" if exact_case.is_none() => {
                exact_case = Some(
                    options
                        .next()
                        .context("--case requires an exact test name")?,
                );
            }
            "--client" if client.is_none() => {
                client = Some(
                    options
                        .next()
                        .context("--client requires a browser client")?,
                );
            }
            "--composition" if composition.is_none() => {
                composition = Some(
                    options
                        .next()
                        .context("--composition requires a reviewed composition")?,
                );
            }
            "--test" if integration_test.is_none() => {
                integration_test = Some(
                    options
                        .next()
                        .filter(|target| !target.trim().is_empty() && !target.starts_with('-'))
                        .context("--test requires a Cargo integration test target")?,
                );
            }
            _ => anyhow::bail!("Usage: {MODULE_TEST_USAGE}"),
        }
    }
    if api.operation.is_some()
        || api.check.is_some()
        || api.json
        || api.expected_selection.is_some()
    {
        anyhow::ensure!(
            api.operation.is_some()
                && integration_test.is_none()
                && client.is_none()
                && composition.is_none()
                && !(api.check.is_some() && exact_case.is_some()),
            "Usage: {MODULE_TEST_USAGE}"
        );
        api.database = match profile {
            None | Some(ModuleTestProfile::Exact(ExactModuleTestProfile::Integration)) => false,
            Some(ModuleTestProfile::Database) => true,
            _ => anyhow::bail!("API checks require integration or database profile"),
        };
        api.case = exact_case;
        // API operations always resolve their narrow Cargo graph for both
        // preview and execution; the explicit graph flag remains accepted.
        return api.run(slug, dry_run);
    }
    if matches!(profile, Some(ModuleTestProfile::Platform)) {
        anyhow::ensure!(
            dry_run
                && !resolve_cargo_graph
                && exact_case.is_none()
                && client.is_none()
                && integration_test.is_none(),
            "Platform requires --dry-run and separate CI or maintainer execution; it cannot run local tests or accept narrower profile options"
        );
        let composition = composition.context("Platform requires exactly one --composition")?;
        let manifest_path = manifest_path();
        let project = load_manifest_from(&manifest_path)?;
        let plan = crate::module_platform_profile::build_platform_plan(
            &manifest_path,
            &project,
            slug,
            composition,
        )?;
        println!("{}", serde_json::to_string_pretty(&plan)?);
        return Ok(());
    }
    anyhow::ensure!(
        composition.is_none(),
        "--composition is only available for the Platform profile"
    );
    anyhow::ensure!(
        !resolve_cargo_graph || dry_run,
        "--resolve-cargo-graph requires --dry-run"
    );
    anyhow::ensure!(
        profile.is_some() == exact_case.is_some()
            && !(profile.is_some() && integration_test.is_some()),
        "Use --profile with exactly one --case and without --test"
    );
    let browser = matches!(profile, Some(ModuleTestProfile::Browser));
    anyhow::ensure!(
        browser == client.is_some(),
        "The browser profile requires exactly one --client; other profiles do not accept it"
    );
    anyhow::ensure!(
        !browser || !resolve_cargo_graph,
        "Browser profile uses explicit host composition, not an isolated owner Cargo graph"
    );
    let manifest_path = manifest_path();
    let manifest = load_manifest_from(&manifest_path)?;
    if browser {
        let plan = crate::module_browser_profile::build_browser_plan(
            &manifest_path,
            &manifest,
            slug,
            client.context("Missing browser client")?,
            exact_case.context("Missing browser case")?,
        )?;
        if dry_run {
            println!("{}", serde_json::to_string_pretty(&plan)?);
        } else {
            crate::module_browser_profile::run_browser_case(&plan)?;
        }
        return Ok(());
    }
    let workspace_manifest = load_workspace_manifest()?;
    let spec = manifest
        .modules
        .get(slug.as_str())
        .with_context(|| format!("Unknown module slug '{slug}'"))?;
    let mut plan = if let (Some(profile), Some(case)) = (profile, exact_case) {
        match profile {
            ModuleTestProfile::Exact(profile) => build_module_exact_test_plan(
                &manifest_path,
                slug,
                spec,
                &workspace_manifest,
                profile,
                case,
            )?,
            ModuleTestProfile::Database => build_module_database_test_plan(
                &manifest_path,
                &manifest,
                slug,
                spec,
                &workspace_manifest,
                case,
            )?,
            ModuleTestProfile::Browser | ModuleTestProfile::Platform => {
                anyhow::bail!("Host profiles require their explicit reviewed composition")
            }
        }
    } else {
        let preview =
            build_module_publish_preview(&manifest_path, slug, spec, &workspace_manifest)?;
        let mut plan = build_module_test_plan(&preview, integration_test);
        plan.scope = Some(build_module_test_scope(
            &manifest_path,
            &manifest,
            &preview,
        )?);
        plan
    };

    if dry_run {
        if resolve_cargo_graph {
            crate::module_cargo_graph::resolve_module_test_graphs(&mut plan, &manifest)?;
        }
        let payload = serde_json::to_string_pretty(&plan)?;
        println!("{payload}");
        return Ok(());
    }

    println!(
        "Running local checks and tests for {slug} v{}...",
        plan.version
    );
    for command in &plan.commands {
        println!("  > {}", command.argv.join(" "));
        if let Some(database) = &plan.database_case {
            run_exact_database_case(command, database)?;
        } else if let Some(case) = plan.unit_case.as_deref().or_else(|| {
            plan.integration_case
                .as_ref()
                .map(|case| case.case.as_str())
        }) {
            run_exact_library_case(command, case)?;
        } else {
            run_command(command)?;
        }
    }

    Ok(())
}

pub(crate) fn module_stage_run_command(args: &[String]) -> Result<()> {
    if args.len() < 3 {
        print_module_usage();
        anyhow::bail!("module stage-run requires a module slug, request id, and stage key");
    }

    let slug = args[0].trim();
    let request_id = args[1].trim();
    let stage = args[2].trim().to_ascii_lowercase();
    if slug.is_empty() {
        anyhow::bail!("module stage-run requires a non-empty module slug");
    }
    if request_id.is_empty() {
        anyhow::bail!("module stage-run requires a non-empty request id");
    }

    let dry_run = args.iter().skip(3).any(|arg| arg == "--dry-run");
    if args[3..].iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--registry-url" | "--auth-token" | "--confirm-manual-review"
        )
    }) {
        anyhow::bail!(
            "module stage-run is a local diagnostic only; registry publication requires origin-specific owner evidence"
        );
    }
    let manifest_path = manifest_path();
    let manifest = load_manifest_from(&manifest_path)?;
    let workspace_manifest = load_workspace_manifest()?;
    let spec = manifest
        .modules
        .get(slug)
        .with_context(|| format!("Unknown module slug '{slug}'"))?;
    let preview = build_module_publish_preview(&manifest_path, slug, spec, &workspace_manifest)?;
    let mut plan = build_module_validation_stage_run_preview(
        &preview,
        request_id,
        &stage,
        detail_argument(&args[3..]),
    )?;

    plan.action = "local_validation_diagnostic".to_string();
    plan.requires_manual_confirmation = false;
    if dry_run {
        println!("{}", serde_json::to_string_pretty(&plan)?);
        return Ok(());
    }

    for command in &plan.commands {
        run_command(command)?;
    }
    println!("{}", serde_json::to_string_pretty(&plan)?);
    Ok(())
}
