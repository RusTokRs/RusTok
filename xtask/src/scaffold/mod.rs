use crate::manifest_io::workspace_root;
use crate::manifest_validation::{module_validate_command, to_pascal_case};
use crate::module_commands::module_lint_command;
use anyhow::{Context, Result};
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

mod backend;
pub(crate) mod cli;
mod fba;
pub(crate) mod matrix;
mod next_admin;
mod next_storefront;
mod options;
mod persistence;
mod preview;
pub(crate) mod registration;
mod registration_docs;
mod registration_rust;
mod registration_toml;
mod transaction;
mod ui;

#[cfg(test)]
use transaction::ScaffoldTransaction;
use transaction::ScaffoldWorkspace;

#[expect(
    unused_imports,
    reason = "scaffold options re-exported for cli and test consumers"
)]
pub use options::{
    ScaffoldOptions, ScaffoldProfile, ScaffoldUi, default_title_from_slug, is_valid_slug,
    parse_options, print_scaffold_usage,
};

pub(crate) fn scaffold_command(args: &[String]) -> Result<()> {
    if args.first().is_some_and(|argument| argument == "--recover") {
        anyhow::ensure!(
            args.len() == 1,
            "scaffold --recover accepts no module or additional options"
        );
        ScaffoldWorkspace::recover_command(&workspace_root())?;
        println!("Scaffold recovery complete.");
        return Ok(());
    }
    let options = match options::parse_options(args)? {
        Some(opts) => opts,
        None => return Ok(()),
    };

    scaffold(&options, std::io::stdout())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScaffoldValidation {
    Verified,
    Skipped,
}

fn validate_scaffold_with(
    slug: &str,
    skip_validate: bool,
    lint: impl FnOnce(&[String]) -> Result<()>,
    validate: impl FnOnce(&[String]) -> Result<()>,
) -> Result<ScaffoldValidation> {
    if skip_validate {
        return Ok(ScaffoldValidation::Skipped);
    }
    let args = vec![slug.to_owned()];
    lint(&args).with_context(|| {
        format!("Module '{slug}' files were written but architecture lint failed; scaffold is NOT verified")
    })?;
    validate(&args).with_context(|| {
        format!("Module '{slug}' files were written but publish-readiness validation failed; scaffold is NOT verified")
    })?;
    Ok(ScaffoldValidation::Verified)
}

fn validate_scaffold(slug: &str, skip_validate: bool) -> Result<ScaffoldValidation> {
    validate_scaffold_with(
        slug,
        skip_validate,
        module_lint_command,
        module_validate_command,
    )
}

#[derive(Debug, Clone)]
struct PlannedFile {
    path: PathBuf,
    content: String,
    original: Option<Vec<u8>>,
}

fn ensure_no_symlink_ancestors(root: &Path, path: &Path) -> Result<()> {
    let relative = path
        .strip_prefix(root)
        .with_context(|| format!("Scaffold target escapes workspace: {}", path.display()))?;
    anyhow::ensure!(
        relative
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_))),
        "Scaffold target contains a non-normal path component: {}",
        path.display()
    );
    let mut current = root.to_path_buf();
    for component in std::iter::once(None).chain(relative.components().map(Some)) {
        if let Some(component) = component {
            current.push(component);
        }
        match fs::symlink_metadata(&current) {
            Ok(metadata) if is_link(&metadata) => {
                anyhow::bail!("Scaffold target traverses a symlink: {}", current.display());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("Failed to inspect {}", current.display()));
            }
        }
    }
    Ok(())
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn build_scaffold_plan(
    root: &Path,
    module_dir: &Path,
    options: &ScaffoldOptions,
    pascal_name: &str,
) -> Result<Vec<PlannedFile>> {
    if let Some(resource) = options
        .admin_resource
        .as_ref()
        .or(options.fba_resource.as_ref())
        .or(options.flex_resource.as_ref())
    {
        let permissions = crate::permission_policy::load_core_permission_contract(
            &root.join("crates/libs/rustok-core"),
        )?;
        anyhow::ensure!(
            permissions.resources.contains(resource),
            "Unknown platform Resource variant '{resource}'"
        );
    }
    transaction::require_vacant_directory(module_dir)?;

    let migration_prefix = options
        .entity
        .as_ref()
        .map(|_| persistence::migration_prefix(root))
        .transpose()?;
    let mut plan = Vec::new();
    for (relative, content) in
        backend::render_backend(options, pascal_name, migration_prefix.as_deref())
            .into_iter()
            .chain(ui::render_ui_templates(options, pascal_name))
            .chain(fba::render(options, pascal_name))
    {
        plan.push(PlannedFile {
            path: module_dir.join(relative),
            content,
            original: None,
        });
    }

    if options.has_record_admin() {
        plan.extend(next_admin::render(
            root,
            module_dir,
            options,
            pascal_name,
            &plan,
        )?);
    }
    if options.mounts_record_storefront() {
        plan.extend(next_storefront::render(
            root,
            module_dir,
            options,
            pascal_name,
            &plan,
        )?);
    }

    for change in registration::plan_module_registration(root, options, pascal_name)? {
        plan.push(PlannedFile {
            path: change.path,
            content: change.content,
            original: Some(change.original.into_bytes()),
        });
    }

    let mut seen = HashSet::new();
    for file in &plan {
        if !file.path.starts_with(root) {
            anyhow::bail!("Scaffold target escapes workspace: {}", file.path.display());
        }
        if !seen.insert(file.path.clone()) {
            anyhow::bail!(
                "Scaffold plan contains duplicate target {}",
                file.path.display()
            );
        }
        ensure_no_symlink_ancestors(root, &file.path)?;
        match &file.original {
            None => match fs::symlink_metadata(&file.path) {
                Ok(_) => anyhow::bail!(
                    "Scaffold create target already exists: {}",
                    file.path.display()
                ),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("Failed to inspect {}", file.path.display()));
                }
            },
            Some(_) => {
                let metadata = fs::symlink_metadata(&file.path).with_context(|| {
                    format!("Registration target is missing: {}", file.path.display())
                })?;
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    anyhow::bail!(
                        "Registration target must be a regular file: {}",
                        file.path.display()
                    );
                }
            }
        }
    }

    Ok(plan)
}

fn print_scaffold_plan(root: &Path, plan: &[PlannedFile]) {
    for file in plan {
        let display_path = file.path.strip_prefix(root).unwrap_or(&file.path);
        let action = if file.original.is_some() {
            "UPDATE"
        } else {
            "CREATE"
        };
        println!("  [{action}] {}", display_path.display());
    }
}

pub fn scaffold(options: &ScaffoldOptions, preview_output: impl Write) -> Result<()> {
    scaffold_in_workspace(
        &workspace_root(),
        options,
        preview_output,
        validate_scaffold,
    )
}

fn scaffold_in_workspace(
    root: &Path,
    options: &ScaffoldOptions,
    mut preview_output: impl Write,
    validate: impl FnOnce(&str, bool) -> Result<ScaffoldValidation>,
) -> Result<()> {
    // This renderer has native-only composition semantics. Never allow a
    // support crate or Component Model guest into native module registration.
    if !matches!(&options.profile, options::ScaffoldProfile::NativeModule) {
        anyhow::bail!("cargo xtask scaffold only generates native runtime modules");
    }
    // There is no safe generic owner schema or UI business contract. Fail
    // before writing anything instead of registering fake storage or routes.
    options.validate_rest()?;
    if options.with_db && options.entity.is_none() {
        anyhow::bail!(
            "--with-db requires an actual owner schema and migration contract. Supply --entity for the localized record contract"
        );
    }
    anyhow::ensure!(
        !options.with_public_cache || options.mounts_record_storefront(),
        "--with-public-cache requires a mounted record storefront"
    );
    options::validate_local_records(
        options.local_records,
        options.with_db && options.entity.is_some(),
        options.ui,
        options.admin_resource.is_some(),
    )?;
    options::validate_fba_embedded(
        options.fba_embedded,
        options.local_records,
        options.fba_resource.is_some(),
    )?;
    options::validate_fba(
        options.with_db && options.entity.is_some(),
        options.ui,
        options.admin_resource.as_deref(),
        options.fba_resource.as_deref(),
        options.skip_server_wire,
    )?;
    // Cargo package generation is independent of host registration.
    if options.ui != ScaffoldUi::None {
        if options.has_record_admin() {
            if options.mounts_record_admin() {
                println!(
                    "  [FFA] Registering the record administration workspace in Leptos and Next Admin"
                );
            } else {
                println!("  [FFA] Creating record administration packages for preview");
            }
        }
        if options.mounts_record_storefront() {
            println!("  [FFA] Registering the public record workspace in Leptos and Next.js");
        }
        if (options.ui.has_storefront() && !options.mounts_record_storefront())
            || (options.ui.has_admin() && !options.has_record_admin())
        {
            println!(
                "  [DRAFT FFA] Creating unmounted development skeletons for UI without an owner contract"
            );
        }
    }

    let preview_guard = if options.dry_run {
        ScaffoldWorkspace::preview(root)?
    } else {
        None
    };
    let workspace = if options.dry_run {
        None
    } else {
        let workspace = ScaffoldWorkspace::acquire(root)?;
        workspace.recover()?;
        Some(workspace)
    };
    let slug = &options.slug;
    let pascal_name = to_pascal_case(slug);
    let crate_name = options.crate_name();
    let module_dir = root.join("crates").join("modules").join(&crate_name);

    println!("Scaffolding module '{}' ({})...", slug, crate_name);
    let plan = build_scaffold_plan(root, &module_dir, options, &pascal_name)?;

    if options.dry_run {
        drop(preview_guard);
        println!("  [DRY-RUN] Target directory: {}", module_dir.display());
        preview::write_preview(&mut preview_output, root, &plan)?;
        preview_output.flush()?;
        println!(
            "\n  [DRY-RUN] Preview includes source files and every registration manifest; no files were changed."
        );
        return Ok(());
    }

    let workspace = workspace.context("Missing live scaffold workspace guard")?;
    workspace.retain_runner()?;
    let transaction = workspace.apply(&plan, &module_dir)?;
    print_scaffold_plan(root, &plan);
    println!("  Registration plan applied across workspace manifests and docs.");

    let validation = match validate(slug, options.skip_validate).and_then(|state| {
        if options.fba_resource.is_some() && state == ScaffoldValidation::Verified {
            crate::fba_layout::lint(root, slug)?;
        }
        Ok(state)
    }) {
        Ok(state) => state,
        Err(error) => {
            return match transaction.rollback() {
                Ok(()) => Err(error),
                Err(rollback_error) => Err(error).context(format!(
                    "Scaffold validation failed and rollback also failed: {rollback_error}"
                )),
            };
        }
    };

    transaction.commit()?;

    match validation {
        ScaffoldValidation::Verified => {
            println!(
                "\n  SCAFFOLDED: Module '{slug}' registered; architecture lint and publish metadata checks passed. Runtime behavior remains unverified."
            );
            println!("  Next steps:");
            if options.has_graphql() {
                let operation = if options.admin_resource.is_some() {
                    "draft"
                } else {
                    "public_record"
                };
                println!("    cargo tree -p {crate_name} --depth 0");
                println!("    cargo xtask module test {slug} --operation {operation} --dry-run");
                println!("    cargo xtask module test {slug} --operation {operation}");
            } else if options.entity.is_some() {
                println!("    cargo test -p {crate_name} --lib --test record");
                if options.fba_embedded {
                    println!("    cargo test -p {crate_name} --test embedded_record_port");
                }
            } else {
                println!("    cargo check -p {crate_name}");
            }
            if options.has_record_admin() {
                println!("    cargo test -p {crate_name}-admin --features ssr --lib");
            } else if options.ui.has_admin() {
                println!("    cargo check -p {crate_name}-admin");
            }
            if options.ui.has_storefront() {
                println!("    cargo check -p {crate_name}-storefront");
            }
        }
        ScaffoldValidation::Skipped => {
            println!(
                "\n  REGISTERED BUT UNVERIFIED: validation was explicitly skipped for '{slug}'."
            );
            let fba = if options.fba_resource.is_some() {
                " --fba"
            } else {
                ""
            };
            println!("  Run: cargo xtask module lint {slug}{fba}");
            println!("  Run: cargo xtask module validate {slug}");
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        PlannedFile, ScaffoldOptions, ScaffoldProfile, ScaffoldTransaction, ScaffoldUi,
        build_scaffold_plan, scaffold,
    };
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root() -> PathBuf {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "rustok-scaffold-transaction-test-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    pub(super) fn options() -> ScaffoldOptions {
        ScaffoldOptions {
            profile: ScaffoldProfile::NativeModule,
            slug: "example".into(),
            title: "Example".into(),
            description: "An example native runtime identity".into(),
            category: "collaboration".into(),
            with_db: false,
            entity: None,
            local_records: false,
            fba_resource: None,
            flex_resource: None,
            fba_embedded: false,
            admin_resource: None,
            with_rest: false,
            with_public_cache: false,
            ui: ScaffoldUi::None,
            dry_run: true,
            skip_server_wire: false,
            skip_validate: false,
        }
    }

    pub(super) fn copy_scaffold_inputs(root: &Path) {
        let workspace = crate::manifest_io::workspace_root();
        for relative in [
            "Cargo.toml",
            "modules.toml",
            "docs/modules/registry.md",
            "docs/modules/_index.md",
            "docs/modules/implementation-plans-registry.md",
            "docs/modules/UI_PACKAGES_INDEX.md",
            "apps/server/Cargo.toml",
            "crates/modules/rustok-distribution/Cargo.toml",
            "crates/modules/rustok-distribution/src/lib.rs",
            "crates/utils/rustok-migrations/Cargo.toml",
            "crates/utils/rustok-migrations/src/lib.rs",
        ] {
            let source = workspace.join(relative);
            let destination = root.join(relative);
            fs::create_dir_all(destination.parent().unwrap()).unwrap();
            fs::copy(&source, &destination)
                .unwrap_or_else(|error| panic!("failed to stage {relative}: {error}"));
        }
    }

    fn copy_record_admin_inputs(root: &Path) {
        use super::{next_admin, registration_toml::ADMIN_HOST};

        copy_scaffold_inputs(root);
        let workspace = crate::manifest_io::workspace_root();
        for relative in [
            "crates/libs/rustok-api/src/permissions.rs",
            ADMIN_HOST,
            next_admin::HOST_CONFIG,
            next_admin::HOST_REGISTRY,
        ]
        .into_iter()
        .chain(next_admin::CATALOGS)
        {
            let destination = root.join(relative);
            fs::create_dir_all(destination.parent().unwrap()).unwrap();
            fs::copy(workspace.join(relative), &destination)
                .unwrap_or_else(|error| panic!("failed to stage {relative}: {error}"));
        }
        for path in [next_admin::PACKAGES, next_admin::DASHBOARD] {
            fs::create_dir_all(root.join(path)).unwrap();
        }
    }

    fn record_admin_options(ui: ScaffoldUi) -> ScaffoldOptions {
        ScaffoldOptions {
            ui,
            with_db: true,
            entity: Some("article".into()),
            admin_resource: Some("Posts".into()),
            skip_validate: true,
            ..options()
        }
    }

    fn plan_path_snapshot(root: &Path, plan: &[PlannedFile]) -> String {
        let paths = plan
            .iter()
            .map(|file| {
                file.path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect::<Vec<_>>();
        paths.join("\n") + "\n"
    }

    #[test]
    fn dry_run_previews_the_same_content_twice_without_touching_workspace_bytes() {
        let root = temp_root();
        copy_scaffold_inputs(&root);
        let options = options();
        let module_dir = root.join("crates/modules").join(options.crate_name());
        let index = root.join("docs/modules/_index.md");
        let crlf = fs::read_to_string(&index).unwrap().replace("\r\n", "\n");
        fs::write(&index, crlf.trim_end_matches('\n').replace('\n', "\r\n")).unwrap();
        let inputs: Vec<_> = super::registration::registration_target_paths(&root, &options)
            .into_iter()
            .map(|path| {
                let bytes = fs::read(&path).unwrap();
                (path, bytes)
            })
            .collect();
        let plan = build_scaffold_plan(&root, &module_dir, &options, "Example").unwrap();
        let index_change = plan.iter().find(|file| file.path == index).unwrap();
        assert!(!index_change.content.ends_with('\n'));
        assert!(index_change.content.contains("\r\n"));
        assert!(
            index_change
                .content
                .split_inclusive('\n')
                .all(|line| !line.ends_with('\n') || line.ends_with("\r\n"))
        );
        let render = || {
            let mut output = Vec::new();
            super::scaffold_in_workspace(&root, &options, &mut output, |_, _| {
                panic!("dry-run must not run post-apply validation")
            })
            .unwrap();
            let output = String::from_utf8(output).unwrap();
            assert_eq!(
                output
                    .lines()
                    .filter(|line| line.starts_with("+++ b/"))
                    .count(),
                plan.len()
            );
            assert!(output.contains("+example = { crate = \"rustok-example\""));
            output
        };
        assert_eq!(render(), render());
        for (path, bytes) in inputs {
            assert_eq!(fs::read(path).unwrap(), bytes);
        }
        assert!(!root.join(".rustok").exists());
        assert!(!module_dir.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn every_scaffold_mode_matches_its_golden_tree_and_native_lint() {
        let root = temp_root();
        copy_scaffold_inputs(&root);
        let workspace = crate::manifest_io::workspace_root();
        let verification = Path::new("scripts/verify");
        fs::create_dir_all(root.join(verification)).unwrap();
        for script in [
            "verify-module-source-layout.mjs",
            "native-module-layout.mjs",
        ] {
            let path = verification.join(script);
            fs::copy(workspace.join(&path), root.join(&path)).unwrap();
        }

        let scenarios = [
            (
                "scaffold_golden_headless",
                ScaffoldUi::None,
                include_str!("goldens/plan-headless.golden"),
            ),
            (
                "scaffold_golden_admin",
                ScaffoldUi::Admin,
                include_str!("goldens/plan-admin.golden"),
            ),
            (
                "scaffold_golden_storefront",
                ScaffoldUi::Storefront,
                include_str!("goldens/plan-storefront.golden"),
            ),
            (
                "scaffold_golden_dual",
                ScaffoldUi::Dual,
                include_str!("goldens/plan-dual.golden"),
            ),
        ];

        for (slug, ui, expected) in scenarios {
            let mut request = options();
            request.slug = slug.to_string();
            request.title = format!("Golden {slug}");
            request.description =
                "Golden fixture for native module scaffold generation".to_string();
            request.ui = ui;

            let module_dir = root.join("crates/modules").join(request.crate_name());
            let pascal = crate::manifest_validation::to_pascal_case(slug);
            let plan = build_scaffold_plan(&root, &module_dir, &request, &pascal)
                .unwrap_or_else(|error| panic!("failed to build {slug} plan: {error}"));
            let actual = plan_path_snapshot(&root, &plan);

            assert_eq!(
                actual, expected,
                "generated file tree changed for scaffold mode {slug}"
            );
            for file in &plan {
                fs::create_dir_all(file.path.parent().unwrap()).unwrap();
                fs::write(&file.path, &file.content).unwrap();
            }
            crate::module_commands::lint_module_source(&root, slug, "--module")
                .unwrap_or_else(|error| panic!("generated {slug} failed source lint: {error}"));
        }

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn generated_draft_api_preview_and_apply_match_reviewed_golden_tree() {
        let scratch = super::registration::TempWorkspace::new().unwrap();
        let root = &scratch.root;
        copy_record_admin_inputs(root);
        // Use a fixed future migration anchor so that the reviewed path tree
        // does not depend on the wall clock or on the live migration ledger.
        let anchor = root.join("crates/modules/m20991231_000040_seed.rs");
        fs::write(&anchor, "// fixture migration name only").unwrap();
        let mut request = record_admin_options(ScaffoldUi::None);
        request.slug = "scaffold_golden_api_draft".into();
        request.title = "Golden generated draft API".into();
        request.with_rest = true;
        let module_dir = root.join("crates/modules").join(request.crate_name());
        let pascal = crate::manifest_validation::to_pascal_case(&request.slug);
        let plan = build_scaffold_plan(root, &module_dir, &request, &pascal).unwrap();

        assert_eq!(
            plan_path_snapshot(root, &plan),
            include_str!("goldens/plan-api-draft.golden"),
            "generated draft API file tree changed"
        );
        assert!(!module_dir.exists());
        let before = crate::migrations::copied_source_digest(root).unwrap();
        let mut expected_preview = Vec::new();
        super::preview::write_preview(&mut expected_preview, root, &plan).unwrap();
        for _ in 0..2 {
            let mut actual = Vec::new();
            super::scaffold_in_workspace(root, &request, &mut actual, |_, _| {
                panic!("preview must not validate or write")
            })
            .unwrap();
            assert_eq!(actual, expected_preview);
            assert_eq!(
                crate::migrations::copied_source_digest(root).unwrap(),
                before
            );
            assert!(!module_dir.exists());
        }
        request.dry_run = false;
        super::scaffold_in_workspace(root, &request, Vec::new(), |slug, skipped| {
            assert_eq!(slug, request.slug);
            assert!(skipped);
            Ok(super::ScaffoldValidation::Skipped)
        })
        .unwrap();
        for file in plan {
            assert_eq!(
                fs::read(&file.path).unwrap(),
                file.content.as_bytes(),
                "preview/application drift: {}",
                file.path.display()
            );
        }
        // Real executable owner coverage is exercised separately by the
        // selected generated API matrix, not by this isolated renderer test.
    }

    #[test]
    fn scaffold_validation_runs_architecture_before_publish_metadata() {
        let calls = std::cell::RefCell::new(Vec::new());
        let state = super::validate_scaffold_with(
            "example",
            false,
            |args| {
                assert_eq!(args, &[String::from("example")]);
                calls.borrow_mut().push("lint");
                Ok(())
            },
            |args| {
                assert_eq!(args, &["example"]);
                calls.borrow_mut().push("validate");
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(state, super::ScaffoldValidation::Verified);
        assert_eq!(calls.borrow().as_slice(), &["lint", "validate"][..]);
    }

    #[test]
    fn publish_validation_failure_does_not_claim_verified() {
        let calls = std::cell::RefCell::new(Vec::new());
        let state = super::validate_scaffold_with(
            "example",
            false,
            |_| {
                calls.borrow_mut().push("lint");
                Ok(())
            },
            |_| {
                calls.borrow_mut().push("validate");
                anyhow::bail!("publish failure")
            },
        );
        let error = state.unwrap_err().to_string();
        assert_eq!(calls.borrow().as_slice(), &["lint", "validate"][..]);
        assert!(error.contains("publish-readiness validation failed"));
        assert!(error.contains("NOT verified"));
    }

    #[test]
    fn skipped_scaffold_validation_never_claims_verified() {
        let state = super::validate_scaffold_with(
            "example",
            true,
            |_| panic!("lint must be skipped"),
            |_| panic!("publish validation must be skipped"),
        )
        .unwrap();
        assert_eq!(state, super::ScaffoldValidation::Skipped);
    }

    #[test]
    fn architecture_lint_failure_stops_before_publish_validation() {
        let state = super::validate_scaffold_with(
            "example",
            false,
            |_| anyhow::bail!("architecture failure"),
            |_| panic!("publish validation must not run after lint failure"),
        );
        let error = state.unwrap_err().to_string();
        assert!(error.contains("architecture lint failed"));
        assert!(error.contains("NOT verified"));
    }

    #[test]
    fn failed_validation_restores_the_entire_applied_owner_plan() {
        let root = temp_root();
        copy_record_admin_inputs(&root);
        let mut request = record_admin_options(ScaffoldUi::Admin);
        request.dry_run = false;
        request.skip_validate = false;
        let module_dir = root.join("crates/modules").join(request.crate_name());
        let plan = build_scaffold_plan(&root, &module_dir, &request, "Example").unwrap();
        let error = super::scaffold_in_workspace(&root, &request, Vec::new(), |slug, skip| {
            assert_eq!(slug, "example");
            assert!(!skip);
            // The failure occurs after files have been applied, not during preflight.
            for file in &plan {
                assert_eq!(
                    fs::read(&file.path).unwrap(),
                    file.content.as_bytes(),
                    "not applied: {}",
                    file.path.display(),
                );
            }
            anyhow::bail!("fixture validation refused the applied owner");
        })
        .unwrap_err();
        assert!(error.to_string().contains("fixture validation refused"));
        for file in &plan {
            if let Some(bytes) = &file.original {
                assert_eq!(&fs::read(&file.path).unwrap(), bytes);
            } else {
                assert!(
                    !file.path.exists(),
                    "not rolled back: {}",
                    file.path.display()
                );
            }
        }
        assert!(!module_dir.exists());
        assert!(!root.join(".rustok/scaffold/active").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scaffold_transaction_restores_manifests_and_removes_created_crate_on_rollback() {
        let root = temp_root();
        let module_dir = root.join("crates/modules/rustok-example");
        fs::create_dir_all(root.join("crates/modules")).unwrap();
        let manifest = root.join("modules.toml");
        fs::write(&manifest, "before\n").unwrap();

        let plan = vec![
            PlannedFile {
                path: module_dir.join("src/lib.rs"),
                content: "pub struct Example;\n".into(),
                original: None,
            },
            PlannedFile {
                path: manifest.clone(),
                content: "after\n".into(),
                original: Some(b"before\n".to_vec()),
            },
        ];

        let transaction = ScaffoldTransaction::apply(&root, &plan, &module_dir).unwrap();
        assert_eq!(fs::read_to_string(&manifest).unwrap(), "after\n");
        assert!(module_dir.join("src/lib.rs").is_file());

        transaction.rollback().unwrap();
        assert_eq!(fs::read_to_string(&manifest).unwrap(), "before\n");
        assert!(!module_dir.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn persisted_registration_appends_the_owner_migration_only_for_wired_modules() {
        let root = temp_root();
        copy_scaffold_inputs(&root);
        let latest = root.join("crates/modules/owner/src/migrations/m20990101_000006_existing.rs");
        fs::create_dir_all(latest.parent().unwrap()).unwrap();
        fs::write(latest, "").unwrap();
        let owner = root.join("crates/modules/rustok-example");
        let mut opts = options();
        opts.with_db = true;
        opts.entity = Some("article".into());
        let source = root.join(super::registration_rust::MIGRATION_SOURCE);
        let manifest = root.join(super::registration_toml::MIGRATIONS);

        let plan = build_scaffold_plan(&root, &owner, &opts, "Example").unwrap();
        assert!(plan.iter().any(|file| {
            file.path
                .ends_with("m20990101_000007_create_example_records.rs")
        }));
        let original_migration_source = fs::read(&source).unwrap();
        let migrated_source = &plan
            .iter()
            .find(|file| file.path == source)
            .unwrap()
            .content;
        assert!(migrated_source.contains(
            "#[cfg(feature = \"example-schema\")]\n            super::ModuleMigrationSource::new(&rustok_example::ExampleModule)"
        ));
        let migrations: toml::Value = toml::from_str(
            &plan
                .iter()
                .find(|file| file.path == manifest)
                .unwrap()
                .content,
        )
        .unwrap();
        let features = &migrations["features"];
        assert_eq!(
            features["example-schema"]
                .as_array()
                .unwrap()
                .iter()
                .map(toml::Value::as_str)
                .collect::<Vec<_>>(),
            [Some("composition-base"), Some("dep:rustok-example")]
        );
        let composition = features["composition"].as_array().unwrap();
        assert!(
            composition
                .iter()
                .any(|value| value.as_str() == Some("example-schema"))
        );
        assert!(
            !composition
                .iter()
                .any(|value| value.as_str() == Some("dep:rustok-example"))
        );
        let server: toml::Value = toml::from_str(
            &plan
                .iter()
                .find(|file| file.path == root.join(super::registration_toml::SERVER))
                .unwrap()
                .content,
        )
        .unwrap();
        assert!(
            server["features"]["mod-example"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value.as_str() == Some("rustok-migrations/example-schema"))
        );

        assert!(
            server["features"]["native-composition-opt-ins"]
                .as_array()
                .unwrap()
                .iter()
                .any(|feature| feature.as_str() == Some("mod-example"))
        );

        // The validator must reject an unguarded registration rather than
        // accepting a source that only compiles with the full composition.
        fs::write(
            &source,
            migrated_source.replace("#[cfg(feature = \"example-schema\")]", ""),
        )
        .unwrap();
        assert!(super::registration_rust::validate_migration(&root, &opts, "Example").is_err());
        fs::write(&source, migrated_source).unwrap();
        assert!(super::registration_rust::validate_migration(&root, &opts, "Example").is_ok());

        fs::write(&source, original_migration_source).unwrap();
        opts.skip_server_wire = true;
        let plan = build_scaffold_plan(&root, &owner, &opts, "Example").unwrap();
        assert!(
            plan.iter()
                .all(|file| file.path != source && file.path != manifest)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn persisted_admin_plan_binds_both_hosts_to_the_owner_route() {
        let root = crate::manifest_io::workspace_root();
        let mut opts = options();
        opts.slug = "scaffold_mount_contract_fixture".into();
        opts.title = "Knowledge \"Base\"".into();
        opts.with_db = true;
        opts.entity = Some("article".into());
        opts.admin_resource = Some("Posts".into());
        opts.ui = ScaffoldUi::Admin;
        let package = opts.crate_name();
        let route = opts.kebab_name();
        let module_dir = root.join("crates/modules").join(&package);
        let plan =
            build_scaffold_plan(&root, &module_dir, &opts, "ScaffoldMountContractFixture").unwrap();
        let planned = |path: &Path| {
            plan.iter()
                .find(|file| file.path == path)
                .unwrap_or_else(|| panic!("Missing scaffold target {}", path.display()))
                .content
                .as_str()
        };
        let manifest: toml::Value =
            toml::from_str(planned(&module_dir.join("rustok-module.toml"))).unwrap();
        assert_eq!(
            manifest["module"]["ui_classification"].as_str(),
            Some("admin_only")
        );
        let ui = &manifest["provides"]["admin_ui"];
        assert_eq!(ui["route_segment"].as_str(), Some(route.as_str()));

        let host_registry = planned(&root.join(super::next_admin::HOST_REGISTRY));
        assert!(host_registry.contains(&format!("import '@rustok/{route}-admin/register';")));
        let next_root = root.join("apps/next-admin/src/app/dashboard").join(&route);
        let next_package = root.join("apps/next-admin/packages").join(&route);
        let register = planned(&next_package.join("src/register.ts"));
        assert!(register.contains(&format!("id: '{}'", opts.slug)));
        assert!(register.contains("group: 'modulePlugins'"));
        assert!(!register.contains("access:"));
        let leptos = module_dir.join("admin/src/ui/leptos");
        let leptos_root = planned(&leptos.join("mod.rs"));
        assert_eq!(ui["protected_document_subpath"].as_str(), Some("records"));
        assert!(
            planned(&module_dir.join("admin/src/lib.rs"))
                .contains("pub use transport::read_admin_document;")
        );
        assert!(
            planned(&module_dir.join("admin/src/transport/mod.rs"))
                .contains("pub fn read_admin_document(")
        );
        let children = ui["child_pages"].as_array().unwrap();
        assert_eq!(children.len(), 3);
        for (page, (subpath, key)) in children.iter().zip([
            ("records", "records-heading"),
            ("settings", "settings-heading"),
            ("settings/records", "settings-records-nav"),
        ]) {
            assert_eq!(page["subpath"].as_str(), Some(subpath));
            assert_eq!(page["nav_label_key"].as_str(), Some(key));
            assert!(leptos_root.contains(&format!("{subpath:?}")));
            assert!(register.contains(&format!("url: '/dashboard/{route}/{subpath}'")));
            assert!(register.contains(&format!("i18nKey: '{route}-{key}'")));
            assert!(!planned(&next_root.join(subpath).join("page.tsx")).is_empty());
            for catalog in super::next_admin::CATALOGS {
                assert!(
                    planned(&root.join(catalog))
                        .contains(&format!("app-nav-{route}-{key} = {{ {route}-{key} }}"))
                );
            }
        }
        assert!(planned(&next_root.join("layout.tsx")).contains(&format!("slug='{}'", opts.slug)));
        assert!(planned(&next_root.join("settings/page.tsx")).contains("showRecords={false}"));
        assert!(
            planned(&next_root.join("settings/records/page.tsx")).contains("showRecords={true}")
        );
        assert!(leptos_root.contains("mod records;") && leptos_root.contains("mod table;"));
        assert!(planned(&leptos.join("records.rs")).contains("<RecordTable"));
        assert!(planned(&leptos.join("table.rs")).contains("<DataGrid"));
        assert!(planned(&leptos.join("settings.rs")).contains("client.save_settings("));
        assert!(planned(&leptos.join("settings.rs")).contains(&format!(
            "href=mounted_href(\"/modules/{route}/settings/records\")"
        )));
        let next_table = planned(&next_package.join("src/components/record-table.tsx"));
        assert!(
            next_table.contains(
                "serverPagination={{ pageIndex: page.page - 1, pageSize: page.perPage }}"
            )
        );
        assert!(next_table.contains("totalItems={page.total}"));
        assert!(
            planned(&next_package.join("src/components/settings-form.tsx"))
                .contains("mergeSettingsJson(snapshot.settings, {")
        );
        assert!(planned(&module_dir.join("rustok-module.toml")).contains("# show_record_id = "));
        assert!(
            planned(&root.join(super::registration_toml::ADMIN_HOST))
                .contains(&format!("{package}-admin/ssr"))
        );
        assert!(!module_dir.exists());
    }

    #[test]
    fn mounted_admin_plan_edits_only_the_compiler_paths_object() {
        let root = temp_root();
        copy_record_admin_inputs(&root);
        let config = root.join(super::next_admin::HOST_CONFIG);
        let module = root.join("crates/modules/rustok-example");
        let request = record_admin_options(ScaffoldUi::Admin);
        for (original, expected) in [
            (
                r#"{"paths": {"other": ["./other.ts"]}, "compilerOptions": {"paths" : {}}}"#,
                r#"{"paths": {"other": ["./other.ts"]}, "compilerOptions": {"paths" : {"@rustok/example-admin": ["./packages/example/src/index.ts"], "@rustok/example-admin/register": ["./packages/example/src/register.ts"]}}}"#.to_owned(),
            ),
            (
                "{\r\n  \"compilerOptions\": {\r\n    \"paths\": {\r\n      \"@/*\": [\"./src/*\"]\r\n    }\r\n  }\r\n}\r\n",
                concat!(
                    "{\r\n  \"compilerOptions\": {\r\n    \"paths\": {\r\n",
                    "      \"@rustok/example-admin\": [\"./packages/example/src/index.ts\"],\r\n",
                    "      \"@rustok/example-admin/register\": [\"./packages/example/src/register.ts\"],\r\n",
                    "      \"@/*\": [\"./src/*\"]\r\n    }\r\n  }\r\n}\r\n",
                ).to_owned(),
            ),
        ] {
            fs::write(&config, original).unwrap();
            let plan = build_scaffold_plan(&root, &module, &request, "Example").unwrap();
            let edit = plan.iter().find(|file| file.path == config).unwrap();
            assert_eq!(edit.content, expected);
            assert_eq!(fs::read_to_string(&config).unwrap(), original);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn mounted_admin_plan_rejects_conflicting_or_malformed_compiler_paths() {
        let root = temp_root();
        copy_record_admin_inputs(&root);
        let config = root.join(super::next_admin::HOST_CONFIG);
        let module = root.join("crates/modules/rustok-example");
        let request = record_admin_options(ScaffoldUi::Admin);
        for (original, reason) in [
            (
                r#"{"compilerOptions":{"paths": {"@rustok/example-admin":["./existing.ts"]}}}"#,
                "aliases already exist",
            ),
            (
                r#"{"compilerOptions":{"paths": {"@rustok/example-admin/register":["./existing.ts"]}}}"#,
                "aliases already exist",
            ),
            (
                r#"{"compilerOptions":{"paths": {"\u0040rustok/example-admin":["./existing.ts"]}}}"#,
                "aliases already exist",
            ),
            (
                r#"{"compilerOptions":{"paths": {}}, "compilerOptions":{"paths": {}}}"#,
                "duplicate field",
            ),
            (
                r#"{"compilerOptions":{"paths": {}, "paths": {}}}"#,
                "duplicate field",
            ),
            (
                r#"{"compilerOptions":[{}]}"#,
                "compilerOptions must be a JSON object",
            ),
            (
                r#"{"compilerOptions":{"paths": false}}"#,
                "compilerOptions.paths",
            ),
            (
                r#"{"compilerOptions":{"paths": {"@/*":"./src/*"}}}"#,
                "compilerOptions.paths",
            ),
        ] {
            fs::write(&config, original).unwrap();
            let error = build_scaffold_plan(&root, &module, &request, "Example").unwrap_err();
            assert!(format!("{error:#}").contains(reason), "{error:#}");
            assert_eq!(fs::read_to_string(&config).unwrap(), original);
            assert!(!module.exists());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scaffold_transaction_recovers_module_packages_route_and_host_registrations() {
        let root = temp_root();
        copy_record_admin_inputs(&root);
        let module_dir = root.join("crates/modules/rustok-example");
        let next_dir = root.join("apps/next-admin/packages/example");
        let route = root.join("apps/next-admin/src/app/dashboard/example");
        let request = record_admin_options(ScaffoldUi::Admin);
        let plan = build_scaffold_plan(&root, &module_dir, &request, "Example").unwrap();
        let transaction = ScaffoldTransaction::apply(&root, &plan, &module_dir).unwrap();
        assert!(module_dir.join("admin/src/lib.rs").is_file());
        assert!(next_dir.join("src/index.ts").is_file());
        assert!(route.join("settings/page.tsx").is_file());
        for file in &plan {
            assert_eq!(fs::read(&file.path).unwrap(), file.content.as_bytes());
        }
        transaction.rollback().unwrap();
        assert!(!next_dir.exists());
        assert!(!module_dir.exists());
        assert!(!route.exists());
        for file in &plan {
            if let Some(original) = &file.original {
                assert_eq!(&fs::read(&file.path).unwrap(), original);
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_registration_plan_fails_before_any_workspace_write() {
        let root = temp_root();
        copy_scaffold_inputs(&root);
        let module_dir = root.join("crates/modules/rustok-example");
        let plan = build_scaffold_plan(&root, &module_dir, &options(), "Example").unwrap();
        let manifest = root.join("modules.toml");
        let changed = fs::read_to_string(&manifest).unwrap() + "\n# external edit\n";
        fs::write(&manifest, &changed).unwrap();
        let error = ScaffoldTransaction::apply(&root, &plan, &module_dir)
            .err()
            .unwrap();
        assert!(error.to_string().contains("changed since planning"));
        assert_eq!(fs::read_to_string(manifest).unwrap(), changed);
        assert!(!module_dir.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_directory_created_after_planning_is_never_owned_or_removed() {
        let root = temp_root();
        copy_scaffold_inputs(&root);
        let module_dir = root.join("crates/modules/rustok-example");
        let plan = build_scaffold_plan(&root, &module_dir, &options(), "Example").unwrap();
        fs::create_dir(&module_dir).unwrap();
        let owner_file = module_dir.join("owner.txt");
        fs::write(&owner_file, "external work").unwrap();
        assert!(ScaffoldTransaction::apply(&root, &plan, &module_dir).is_err());
        assert_eq!(fs::read_to_string(owner_file).unwrap(), "external work");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rollback_preserves_external_edits_and_untracked_files() {
        let root = temp_root();
        copy_scaffold_inputs(&root);
        let module_dir = root.join("crates/modules/rustok-example");
        let plan = build_scaffold_plan(&root, &module_dir, &options(), "Example").unwrap();
        let transaction = ScaffoldTransaction::apply(&root, &plan, &module_dir).unwrap();
        let manifest = root.join("modules.toml");
        fs::write(&manifest, "external manifest edit").unwrap();
        let owner_file = module_dir.join("owner.txt");
        fs::write(&owner_file, "external work").unwrap();
        let error = transaction.rollback().unwrap_err();
        assert!(error.to_string().contains("Rollback preserved"));
        assert_eq!(
            fs::read_to_string(manifest).unwrap(),
            "external manifest edit"
        );
        assert_eq!(fs::read_to_string(owner_file).unwrap(), "external work");
        assert!(module_dir.join("src/lib.rs").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn mid_apply_failure_restores_only_written_files_and_owned_directories() {
        let root = temp_root();
        let module_dir = root.join("crates/modules/rustok-example");
        fs::create_dir_all(module_dir.parent().unwrap()).unwrap();
        let manifest = root.join("modules.toml");
        fs::write(&manifest, "before").unwrap();
        let plan = vec![
            PlannedFile {
                path: manifest.clone(),
                content: "after".into(),
                original: Some(b"before".to_vec()),
            },
            PlannedFile {
                path: module_dir.join("src"),
                content: "a file blocking the next parent".into(),
                original: None,
            },
            PlannedFile {
                path: module_dir.join("src/lib.rs"),
                content: "unreachable".into(),
                original: None,
            },
        ];
        assert!(ScaffoldTransaction::apply(&root, &plan, &module_dir).is_err());
        assert_eq!(fs::read_to_string(manifest).unwrap(), "before");
        assert!(!module_dir.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn partial_write_failure_restores_the_original_manifest() {
        use std::io::Write;
        let root = temp_root();
        let module_dir = root.join("crates/modules/rustok-example");
        fs::create_dir_all(module_dir.parent().unwrap()).unwrap();
        let manifest = root.join("modules.toml");
        fs::write(&manifest, "original manifest").unwrap();
        let plan = vec![PlannedFile {
            path: manifest.clone(),
            content: "replacement manifest".into(),
            original: Some(b"original manifest".to_vec()),
        }];
        let mut calls = 0;
        let result =
            ScaffoldTransaction::apply_with_writer(&root, &plan, &module_dir, |output, content| {
                calls += 1;
                if calls == 1 {
                    output.write(&content[..3])
                } else {
                    Err(std::io::Error::other("injected write failure"))
                }
            });
        assert!(result.is_err());
        assert_eq!(calls, 2);
        assert_eq!(fs::read_to_string(manifest).unwrap(), "original manifest");
        assert!(!module_dir.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn suffix_and_comment_matches_do_not_replace_a_real_module_key() {
        let root = temp_root();
        copy_scaffold_inputs(&root);
        let manifest = root.join("modules.toml");
        fs::write(&manifest, "schema = 2\n[modules]\nsome_example = { crate = \"rustok-some-example\" }\n# example = a comment, not a module\n").unwrap();
        let plan = build_scaffold_plan(
            &root,
            &root.join("crates/modules/rustok-example"),
            &options(),
            "Example",
        )
        .unwrap();
        let planned = &plan
            .iter()
            .find(|file| file.path == manifest)
            .unwrap()
            .content;
        let parsed: toml::Value = toml::from_str(planned).unwrap();
        assert!(parsed["modules"].get("example").is_some());
        assert!(parsed["modules"].get("some_example").is_some());
        assert!(
            !fs::read_to_string(manifest)
                .unwrap()
                .contains("crate = \"rustok-example\"")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn toml_registration_preserves_bytes_across_supported_layouts() {
        let root = temp_root();
        copy_scaffold_inputs(&root);
        let workspace = "['workspace'] # workspace\r\n'members' = ['crates/modules/*'] # keep [this]\r\n\n[ workspace . 'dependencies' ] # EOF";
        let modules = "schema = 2\n'modules'.blog.crate = 'rustok-blog'\nmarker = 'example = a lookalike'\n'modules'.blog.path = 'crates/modules/rustok-blog' # keep\n";
        let server = "[package.metadata.'cargo-udeps'.ignore]\r\n'normal' = [\r\n\t'rustok-rbac' # keep [this]\r\n]\r\n\r\n[ 'features' ] # reorder\r\nmod-workflow = [\r\n    'dep:workflow' # keep\r\n]\r\n# mod-example = a lookalike\r\n[dependencies.workflow]\r\nworkspace = true\r\noptional = true";
        let distribution = "features = { 'mod-blog' = ['dep:blog'] }\nmarker = 'rustok-example = lookalike'\ndependencies = { blog.workspace = true, other = '1', blog.optional = true } # EOF";
        let fixtures = [
            ("Cargo.toml", workspace, workspace
                .replace("'crates/modules/*'", "'crates/modules/*', \"crates/modules/rustok-example/admin\", \"crates/modules/rustok-example/storefront\"")
                + "\nrustok-example = { path = \"crates/modules/rustok-example\" }"),
            ("modules.toml", modules, modules.to_owned()
                + "modules.example = { crate = \"rustok-example\", source = \"path\", path = \"crates/modules/rustok-example\" }\n"),
            (super::registration_toml::SERVER, server, server
                .replace("'rustok-rbac' # keep [this]\r\n]", "'rustok-rbac', # keep [this]\r\n\t\"rustok-example\"\r\n]")
                .replace("# mod-example", "mod-example = [\"dep:rustok-example\", \"rustok-distribution/mod-example\"]\r\nnative-composition-opt-ins = [\"mod-example\"]\r\n# mod-example")
                + "\r\n[dependencies]\r\nrustok-example = { workspace = true, optional = true }"),
            (super::registration_toml::DISTRIBUTION, distribution, distribution
                .replace("['dep:blog']", "['dep:blog'], mod-example = [\"dep:rustok-example\"]")
                .replace("blog.optional = true", "blog.optional = true, rustok-example = { workspace = true, optional = true }")),
        ];
        for (relative, original, _) in &fixtures {
            fs::write(root.join(relative), original).unwrap();
        }
        let mut request = options();
        request.ui = ScaffoldUi::Dual;
        let plan = build_scaffold_plan(
            &root,
            &root.join("crates/modules/rustok-example"),
            &request,
            "Example",
        )
        .unwrap();
        for (relative, original, expected) in fixtures {
            let target = root.join(relative);
            let staged = plan.iter().find(|file| file.path == target).unwrap();
            assert_eq!(staged.content, expected, "{relative}");
            assert_eq!(fs::read_to_string(target).unwrap(), original);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn toml_conflicts_fail_before_apply_even_when_validation_is_skipped() {
        for (relative, input, reason) in [
            (
                "modules.toml",
                "schema = 2\nmodules = { other = { crate = 'rustok-example' } }",
                "already claims crate",
            ),
            (
                "modules.toml",
                "schema = 2\n[modules.other]\ncrate = 'rustok-other'\npath = './crates/modules/../modules/rustok-example'",
                "already claims crate",
            ),
            (
                "Cargo.toml",
                "workspace = { members = ['crates/modules/*'], exclude = ['crates/modules/rustok-example/admin/Cargo.toml'], dependencies = {} }",
                "excludes requested module path",
            ),
            (
                "Cargo.toml",
                "workspace = { members = ['crates/modules/rustok-example', './crates/modules/rustok-example'], dependencies = {} }",
                "Duplicate Cargo workspace member",
            ),
            (
                "Cargo.toml",
                "[workspace]\nmembers = []\n[workspace.dependencies]\n'rustok-example' = '1'",
                "already occupied",
            ),
            (
                super::registration_toml::SERVER,
                "features = { 'mod-example' = ['dep:rustok-example'] }\ndependencies = {}",
                "already occupied",
            ),
            (
                super::registration_toml::DISTRIBUTION,
                "features = {}\ndependencies.rustok-example.workspace = true",
                "already occupied",
            ),
            (
                super::registration_toml::DISTRIBUTION,
                "[dependencies\n",
                "TOML parse error",
            ),
        ] {
            let root = temp_root();
            copy_scaffold_inputs(&root);
            let target = root.join(relative);
            fs::write(&target, input).unwrap();
            let mut request = options();
            request.ui = ScaffoldUi::Admin;
            request.skip_validate = true;
            let originals = super::registration::registration_target_paths(&root, &request)
                .into_iter()
                .map(|path| (fs::read(&path).unwrap(), path))
                .collect::<Vec<_>>();
            let module = root.join("crates/modules/rustok-example");
            let error = build_scaffold_plan(&root, &module, &request, "Example").unwrap_err();
            assert!(
                format!("{error:#}").contains(reason),
                "{relative}: {error:#}"
            );
            for (before, path) in originals {
                assert_eq!(fs::read(path).unwrap(), before);
            }
            assert!(!module.exists());
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn skipping_host_wiring_keeps_workspace_and_manifest_registration() {
        let root = temp_root();
        copy_scaffold_inputs(&root);
        let mut request = options();
        request.skip_server_wire = true;
        for relative in [
            super::registration_toml::SERVER,
            super::registration_toml::DISTRIBUTION,
            super::registration_rust::DISTRIBUTION_SOURCE,
        ] {
            fs::remove_file(root.join(relative)).unwrap();
        }
        fs::write(
            root.join("Cargo.toml"),
            "workspace = { members = ['xtask'], dependencies = {} }",
        )
        .unwrap();
        fs::write(
            root.join("modules.toml"),
            "schema = 2\n[modules.existing]\ncrate = 'rustok-existing'",
        )
        .unwrap();
        let module = root.join("crates/modules/rustok-example");
        for ui in [
            ScaffoldUi::None,
            ScaffoldUi::Admin,
            ScaffoldUi::Storefront,
            ScaffoldUi::Dual,
        ] {
            request.ui = ui;
            let plan = build_scaffold_plan(&root, &module, &request, "Example").unwrap();
            let updates: Vec<_> = plan
                .iter()
                .filter(|file| file.original.is_some())
                .map(|file| file.path.clone())
                .collect();
            assert_eq!(
                updates,
                super::registration::registration_target_paths(&root, &request)
            );
            for (package, requested) in [
                ("admin", ui.has_admin()),
                ("storefront", ui.has_storefront()),
            ] {
                let manifest = module.join(package).join("Cargo.toml");
                assert_eq!(plan.iter().any(|file| file.path == manifest), requested);
            }
        }
        assert!(!module.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workspace_membership_honors_cargo_exclusion_precedence() {
        let path = "crates/modules/rustok-example";
        let root = std::env::temp_dir();
        let included = |members: &[&str], excludes: &[&str]| {
            super::registration_toml::workspace_has_member(&root, members, excludes, path)
        };
        assert!(included(&["crates/modules/*"], &["crates/modules/rustok-*"]).unwrap());
        assert!(included(&[path], &["crates/modules"]).unwrap());
        assert!(included(&["crates/modules/*"], &["crates/modules"]).is_err());
        assert!(!included(&["crates/modules/rustok-[A-Z]*"], &[]).unwrap());
    }

    #[test]
    fn markdown_and_rust_registration_ignore_examples_and_preserve_source_bytes() {
        let root = temp_root();
        copy_scaffold_inputs(&root);
        let index = root.join(super::registration_docs::INDEX);
        let original = fs::read_to_string(&index).unwrap();
        let fake_table = "```markdown\n## Domain Modules\n| Component | Documentation | Implementation Plan |\n| --- | --- | --- |\n| `rustok-example` | fake | fake |\n```\n\n";
        let source = format!("{fake_table}{original}").replace(
            "### Optional/Storefront Surfaces\n",
            "### *Optional/Storefront Surfaces* ###\r\n",
        );
        fs::write(&index, &source).unwrap();
        let rust = root.join(super::registration_rust::DISTRIBUTION_SOURCE);
        let rust_source = "\u{feff}#!/usr/bin/env rustx\r\n// é: feature = \"mod-example\"\r\nfn helper() { /* generated_promotions::register_promoted_modules(registry) */ }\nfn build_registry() -> ModuleRegistry { let registry = ModuleRegistry::new(); generated_promotions :: register_promoted_modules(\r\n    registry,\r\n) }";
        fs::write(&rust, rust_source).unwrap();

        let mut request = options();
        request.ui = ScaffoldUi::Dual;
        request.description = "Escaped [text] <tag> and `code`".into();
        let module = root.join("crates/modules/rustok-example");
        let plan = build_scaffold_plan(&root, &module, &request, "Example").unwrap();
        let changed =
            |path: &std::path::Path| &plan.iter().find(|file| file.path == path).unwrap().content;
        let planned_index = changed(&index);
        let removed: String = planned_index
            .split_inclusive('\n')
            .filter(|line| !line.contains("../../crates/modules/rustok-example/"))
            .collect();
        assert_eq!(removed, source);
        let ui = changed(&root.join(super::registration_docs::UI_INDEX));
        let storefront = ui
            .find("- `rustok-example` storefront UI (draft, unmounted)")
            .unwrap();
        assert!(storefront > ui.find("### Optional/Storefront Surfaces").unwrap());
        assert!(storefront < ui.find("### UI Support Crates").unwrap());
        let readiness = changed(&root.join(super::registration_docs::REGISTRY));
        assert!(readiness.contains("| `example` | admin + storefront (draft, unmounted) | `not_started` | `not_started` | `core_transport_ui` |"));
        assert!(readiness.contains(r"Escaped \[text\] \<tag\> and \`code\`"));
        let statement = "\r\n    #[cfg(feature = \"mod-example\")]\r\n    let registry = registry.register_package(rustok_example::ExampleModule, package!(\"rustok-example\"));\r\n    ";
        assert_eq!(changed(&rust).replacen(statement, "", 1), rust_source);
        assert_eq!(fs::read_to_string(&index).unwrap(), source);
        assert_eq!(fs::read_to_string(&rust).unwrap(), rust_source);
        assert!(!module.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn occupied_document_and_rust_identities_fail_preflight() {
        for (relative, before, after, reason) in [
            (
                super::registration_docs::INDEX,
                "| `rustok-content` |",
                "|`rustok-example`   |",
                "already registered",
            ),
            (
                super::registration_docs::PLANS,
                "## Live plans",
                "## Live plans\n\n## *Live plans*",
                "Ambiguous Markdown section",
            ),
            (
                super::registration_rust::DISTRIBUTION_SOURCE,
                "    generated_promotions::register_promoted_modules(registry)",
                "    let registry = registry.register(rustok_example :: ExampleModule);\n    generated_promotions::register_promoted_modules(registry)",
                "already uses feature",
            ),
            (
                super::registration_rust::DISTRIBUTION_SOURCE,
                "    generated_promotions::register_promoted_modules(registry)",
                "    // generated_promotions::register_promoted_modules(registry)\n    registry",
                "promotion tail",
            ),
        ] {
            let root = temp_root();
            copy_scaffold_inputs(&root);
            let path = root.join(relative);
            let source = fs::read_to_string(&path).unwrap();
            assert!(source.contains(before));
            let occupied = source.replacen(before, after, 1);
            fs::write(&path, &occupied).unwrap();
            let module = root.join("crates/modules/rustok-example");
            let mut request = options();
            request.skip_validate = true;
            let modules = fs::read(root.join("modules.toml")).unwrap();
            let error = build_scaffold_plan(&root, &module, &request, "Example").unwrap_err();
            assert!(
                format!("{error:#}").contains(reason),
                "{relative}: {error:#}"
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), occupied);
            assert_eq!(fs::read(root.join("modules.toml")).unwrap(), modules);
            assert!(!module.exists());
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn missing_composition_anchors_fail_during_preflight_even_when_validation_is_skipped() {
        for relative in [
            "Cargo.toml",
            "apps/server/Cargo.toml",
            "crates/modules/rustok-distribution/src/lib.rs",
        ] {
            let root = temp_root();
            copy_scaffold_inputs(&root);
            fs::write(
                root.join(relative),
                "# missing required registration anchors\n",
            )
            .unwrap();
            let before = fs::read(root.join("modules.toml")).unwrap();
            let mut request = options();
            request.skip_validate = true;
            let module_dir = root.join("crates/modules/rustok-example");
            assert!(
                build_scaffold_plan(&root, &module_dir, &request, "Example").is_err(),
                "accepted missing {relative}"
            );
            assert_eq!(fs::read(root.join("modules.toml")).unwrap(), before);
            assert!(!module_dir.exists());
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn mounted_admin_plan_requires_every_registration_input_even_when_validation_is_skipped() {
        let root = temp_root();
        copy_record_admin_inputs(&root);
        let module_dir = root.join("crates/modules/rustok-example");
        let request = record_admin_options(ScaffoldUi::Admin);
        let mut inputs = super::registration::registration_target_paths(&root, &request);
        inputs.extend(
            [
                super::next_admin::HOST_CONFIG,
                super::next_admin::HOST_REGISTRY,
            ]
            .into_iter()
            .chain(super::next_admin::CATALOGS)
            .map(|relative| root.join(relative)),
        );
        let saved = root.join("saved-registration-input");
        for path in &inputs {
            fs::rename(path, &saved).unwrap();
            let outcome = build_scaffold_plan(&root, &module_dir, &request, "Example");
            fs::rename(&saved, path).unwrap();
            let error = format!("{:#}", outcome.unwrap_err());
            assert!(error.contains(&path.display().to_string()), "{error}");
            assert!(!module_dir.exists());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dry_run_preflight_rejects_an_existing_module_directory() {
        let root = temp_root();
        let module_dir = root.join("crates/modules/rustok-example");
        fs::create_dir_all(&module_dir).unwrap();

        let error = build_scaffold_plan(&root, &module_dir, &options(), "Example").unwrap_err();
        assert!(error.to_string().contains("already exists"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn occupied_next_admin_directories_fail_before_preview_or_apply() {
        for (ui, relative) in [
            (ScaffoldUi::Admin, "apps/next-admin/packages/example"),
            (ScaffoldUi::Dual, "apps/next-admin/packages/example"),
            (
                ScaffoldUi::Admin,
                "apps/next-admin/src/app/dashboard/example",
            ),
        ] {
            let root = temp_root();
            copy_record_admin_inputs(&root);
            let occupied = root.join(relative);
            fs::create_dir_all(&occupied).unwrap();
            let foreign_file = occupied.join("foreign.txt");
            fs::write(&foreign_file, "existing owner content").unwrap();
            let manifest = root.join("modules.toml");
            let original = fs::read(&manifest).unwrap();
            let mut request = record_admin_options(ui);
            for dry_run in [true, false] {
                request.dry_run = dry_run;
                let mut preview = Vec::new();
                let outcome =
                    super::scaffold_in_workspace(&root, &request, &mut preview, |_, _| {
                        panic!("an occupied directory must fail before validation")
                    });
                assert!(
                    outcome.is_err(),
                    "accepted {relative} with dry_run={dry_run}"
                );
                let error = outcome.unwrap_err().to_string();
                assert!(error.contains("already exists"), "{error}");
                assert!(error.contains(&occupied.display().to_string()), "{error}");
                assert!(preview.is_empty());
                assert!(!root.join("crates/modules/rustok-example").exists());
                assert!(!root.join(".rustok/scaffold/active").exists());
                if dry_run {
                    assert!(!root.join(".rustok").exists());
                }
                assert_eq!(fs::read(&manifest).unwrap(), original);
                assert_eq!(
                    fs::read_to_string(&foreign_file).unwrap(),
                    "existing owner content"
                );
            }
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn dual_record_plan_rejects_an_occupied_admin_route() {
        let root = temp_root();
        copy_record_admin_inputs(&root);
        let route = root.join("apps/next-admin/src/app/dashboard/example");
        fs::create_dir_all(&route).unwrap();
        let module = root.join("crates/modules/rustok-example");
        let request = record_admin_options(ScaffoldUi::Dual);
        let error = build_scaffold_plan(&root, &module, &request, "Example").unwrap_err();
        assert!(error.to_string().contains(&route.display().to_string()));
        assert!(!module.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn persisted_dual_workspace_mounts_each_storefront_with_the_shared_owner_documents() {
        use super::{next_storefront, registration_toml::STOREFRONT_HOST};

        let root = temp_root();
        copy_record_admin_inputs(&root);
        let workspace = crate::manifest_io::workspace_root();
        for path in [next_storefront::PACKAGES, next_storefront::ROUTES] {
            fs::create_dir_all(root.join(path)).unwrap();
        }
        for file in [
            STOREFRONT_HOST,
            next_storefront::HOST_CONFIG,
            next_storefront::HOST_REGISTRY,
        ]
        .into_iter()
        .chain(next_storefront::CATALOGS)
        {
            let destination = root.join(file);
            fs::create_dir_all(destination.parent().unwrap()).unwrap();
            fs::copy(workspace.join(file), destination).unwrap();
        }

        let module = root.join("crates/modules/rustok-example");
        let request = record_admin_options(ScaffoldUi::Dual);
        let plan = build_scaffold_plan(&root, &module, &request, "Example").unwrap();
        let source = |path: &Path| {
            plan.iter()
                .find(|file| file.path == path)
                .unwrap()
                .content
                .as_str()
        };
        let manifest = source(&module.join("rustok-module.toml"));
        assert!(manifest.contains("ui_classification = \"dual_surface\""));
        assert!(manifest.contains("[provides.admin_ui]"));
        assert!(manifest.contains("[provides.storefront_ui]"));
        assert!(source(&root.join(STOREFRONT_HOST)).contains("rustok-example-storefront/ssr"));
        let operations = source(
            &root
                .join(next_storefront::PACKAGES)
                .join("example/src/operations.ts"),
        );
        for contract in ["storefront_records", "storefront_record"] {
            let document = source(&module.join(format!("contracts/graphql/{contract}.graphql")));
            assert!(operations.contains(&serde_json::to_string(document).unwrap()));
        }
        let route = source(&root.join(next_storefront::ROUTES).join("example/page.tsx"));
        assert!(route.contains("@rustok/example-frontend"));
        assert!(route.contains("from '@/shared/lib/graphql.server'"));
        assert!(!route.contains("from '@/shared/lib/graphql'"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn next_admin_plan_requires_the_parents_it_will_use_to_claim_directories() {
        for relative in [super::next_admin::PACKAGES, super::next_admin::DASHBOARD] {
            let root = temp_root();
            copy_record_admin_inputs(&root);
            let parent = root.join(relative);
            fs::remove_dir(&parent).unwrap();
            let module = root.join("crates/modules/rustok-example");
            let request = record_admin_options(ScaffoldUi::Admin);
            let error = build_scaffold_plan(&root, &module, &request, "Example").unwrap_err();
            let message = format!("{error:#}");
            assert!(
                message.contains("Cannot inspect scaffold parent directory"),
                "{message}"
            );
            assert!(message.contains(&parent.display().to_string()), "{message}");
            assert!(!parent.exists());
            assert!(!module.exists());
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn dry_run_preflight_rejects_an_existing_registry_slug() {
        let root = temp_root();
        let module_dir = root.join("crates/modules/rustok-example");
        copy_scaffold_inputs(&root);
        fs::write(
            root.join("modules.toml"),
            "schema = 2\n[modules]\nexample = { crate = \"rustok-example\" }\n",
        )
        .unwrap();

        let error = build_scaffold_plan(&root, &module_dir, &options(), "Example").unwrap_err();
        assert!(format!("{error:#}").contains("already registered"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn database_requests_fail_even_in_preview_mode() {
        let mut request = options();
        request.with_db = true;
        assert!(
            scaffold(&request, std::io::sink())
                .unwrap_err()
                .to_string()
                .contains("--with-db")
        );
    }

    #[test]
    fn every_requested_ui_mode_has_a_writable_render_plan() {
        let mut request = options();
        for mode in [ScaffoldUi::Admin, ScaffoldUi::Storefront, ScaffoldUi::Dual] {
            request.ui = mode;
            let planned = super::ui::render_ui_templates(&request, "Example");
            assert!(!planned.is_empty());
            assert!(
                planned
                    .iter()
                    .any(|(path, _)| path.ends_with("src/ui/leptos/mod.rs"))
            );
            assert!(
                scaffold(&request, std::io::sink()).is_ok(),
                "dry-run must preview every UI mode"
            );
        }
    }
}
