use crate::module_cli_args::cli_option_value;
use anyhow::{Result, bail};
use std::collections::HashSet;

/// Architectural roles are distinct even when their output is a Rust crate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScaffoldProfile {
    NativeModule,
    NativeConnector([String; 2]),
    SupportCrate,
    StandaloneWasi,
}

impl ScaffoldProfile {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "native" => Ok(Self::NativeModule),
            "support" => Ok(Self::SupportCrate),
            "wasi" => Ok(Self::StandaloneWasi),
            other => bail!("Unknown scaffold profile '{other}'; expected native, support, or wasi"),
        }
    }

    fn require_native(self) -> Result<Self> {
        match self {
            Self::NativeModule | Self::NativeConnector(_) => Ok(self),
            Self::SupportCrate => bail!(
                "The native module generator cannot scaffold a support crate: support crates have no module lifecycle or rustok-module.toml"
            ),
            Self::StandaloneWasi => bail!(
                "The native module generator cannot scaffold standalone WASI; use rustok-module-template instead"
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScaffoldUi {
    None,
    Admin,
    Storefront,
    Dual,
}

impl ScaffoldUi {
    pub fn has_admin(&self) -> bool {
        matches!(self, Self::Admin | Self::Dual)
    }

    pub fn has_storefront(&self) -> bool {
        matches!(self, Self::Storefront | Self::Dual)
    }
}

pub struct ScaffoldOptions {
    pub profile: ScaffoldProfile,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub category: String,
    pub with_db: bool,
    pub entity: Option<String>,
    pub local_records: bool,
    pub fba_resource: Option<String>,
    pub admin_resource: Option<String>,
    pub with_public_cache: bool,
    pub ui: ScaffoldUi,
    pub dry_run: bool,
    pub skip_server_wire: bool,
    pub skip_validate: bool,
}

/// Validate the complete CLI input before it can shape any source or registry edits.
/// Unknown arguments, repeated switches and missing values must never turn into
/// successful default scaffolds.
fn validate_scaffold_arguments(args: &[String]) -> Result<()> {
    let mut used = HashSet::new();
    let mut index = 1;
    while index < args.len() {
        let flag = args[index].as_str();
        let takes_value = matches!(
            flag,
            "--profile"
                | "--title"
                | "--name"
                | "--description"
                | "--category"
                | "--ui"
                | "--entity"
                | "--admin-resource"
                | "--fba-resource"
                | "--connector"
        );
        let is_switch = matches!(
            flag,
            "--dry-run"
                | "--skip-server-wire"
                | "--skip-validate"
                | "--no-db"
                | "--with-db"
                | "--local-records"
                | "--with-public-cache"
                | "--no-ui"
                | "--with-ui"
        );

        if !takes_value && !is_switch {
            bail!("Unknown scaffold argument '{flag}'");
        }
        if !used.insert(flag) {
            bail!("Scaffold option '{flag}' may only be provided once");
        }
        if takes_value {
            let value = args
                .get(index + 1)
                .filter(|value| !value.starts_with("--") && !value.trim().is_empty())
                .ok_or_else(|| {
                    anyhow::anyhow!("Scaffold option '{flag}' requires a non-empty value")
                })?;
            // Titles/descriptions appear unquoted in Markdown documents; the
            // description is also inserted into a registry table cell.
            if matches!(flag, "--title" | "--name" | "--description" | "--category")
                && value
                    .chars()
                    .any(|ch| ch.is_control() || ch == '|' || ch == '\u{2028}' || ch == '\u{2029}')
            {
                bail!(
                    "Scaffold option '{flag}' must be a single line without control characters or '|' table delimiters"
                );
            }
            index += 2;
        } else {
            index += 1;
        }
    }
    if used.contains("--title") && used.contains("--name") {
        bail!("--title and --name are aliases and cannot both be specified");
    }
    Ok(())
}

pub fn parse_options(args: &[String]) -> Result<Option<ScaffoldOptions>> {
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        print_scaffold_usage();
        if args.is_empty() {
            bail!("Missing module slug for scaffolding");
        }
        return Ok(None);
    }

    validate_scaffold_arguments(args)?;

    let raw_slug = args[0].trim().to_ascii_lowercase();
    if !is_valid_slug(&raw_slug) {
        bail!(
            "Invalid module slug '{raw_slug}'. Must contain only lowercase letters, digits, hyphens, or underscores (e.g. 'calls', 'page_builder', 'digital-wallet')."
        );
    }
    // Canonical slug format is snake_case per RusToK Naming Contract (docs/standards/coding.md)
    let slug = raw_slug.replace('-', "_");

    if args
        .iter()
        .filter(|arg| arg.as_str() == "--profile")
        .count()
        > 1
    {
        bail!("--profile may only be provided once");
    }
    let profile = match args.iter().position(|arg| arg == "--profile") {
        Some(index) => {
            let value = args
                .get(index + 1)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| anyhow::anyhow!("--profile requires native, support, or wasi"))?;
            ScaffoldProfile::parse(value)?.require_native()?
        }
        None => ScaffoldProfile::NativeModule,
    };

    let dry_run = args.iter().any(|arg| arg == "--dry-run");
    let skip_server_wire = args.iter().any(|arg| arg == "--skip-server-wire");
    let skip_validate = args.iter().any(|arg| arg == "--skip-validate");

    let title = cli_option_value(args, "--title")
        .or_else(|| cli_option_value(args, "--name"))
        .unwrap_or_else(|| default_title_from_slug(&slug));

    let description = cli_option_value(args, "--description")
        .unwrap_or_else(|| format!("{title} capability module for RusToK"));

    if description.trim().len() < 20 {
        bail!(
            "Module description must be at least 20 characters for publish readiness (got {} characters)",
            description.trim().len()
        );
    }

    let category =
        cli_option_value(args, "--category").unwrap_or_else(|| "collaboration".to_string());

    let no_db = args.iter().any(|arg| arg == "--no-db");
    let with_db = args.iter().any(|arg| arg == "--with-db");
    if no_db && with_db {
        bail!("--with-db and --no-db are conflicting persistence requests");
    }
    let entity = cli_option_value(args, "--entity");
    if let Some(entity) = &entity {
        anyhow::ensure!(with_db, "--entity requires --with-db");
        anyhow::ensure!(
            entity.len() <= 32
                && entity.split('_').all(|part| {
                    part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                        && part
                            .bytes()
                            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
                })
                && slug.len() <= 40,
            "Persisted scaffolds require a snake_case entity of up to 32 bytes and a module slug of up to 40 bytes"
        );
    }
    let admin_resource = cli_option_value(args, "--admin-resource");
    if let Some(resource) = &admin_resource {
        anyhow::ensure!(
            entity.is_some(),
            "--admin-resource requires --with-db --entity <name>"
        );
        anyhow::ensure!(!skip_server_wire, "--admin-resource requires server wiring");
        anyhow::ensure!(
            resource
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_uppercase)
                && resource.bytes().all(|byte| byte.is_ascii_alphanumeric()),
            "--admin-resource must name a platform Rust Resource variant such as Posts"
        );
    }

    let with_ui_alias = args.iter().any(|arg| arg == "--with-ui");
    if with_ui_alias
        && (args.iter().any(|arg| arg == "--no-ui") || args.iter().any(|arg| arg == "--ui"))
    {
        bail!("--with-ui cannot be combined with --ui or --no-ui");
    }
    if args.iter().any(|arg| arg == "--no-ui") && args.iter().any(|arg| arg == "--ui") {
        bail!("--no-ui and --ui are conflicting surface requests");
    }

    if args.iter().filter(|arg| arg.as_str() == "--ui").count() > 1 {
        bail!("--ui may only be provided once");
    }
    if let Some(index) = args.iter().position(|arg| arg == "--ui") {
        match args.get(index + 1) {
            Some(value) if !value.starts_with("--") => {}
            _ => bail!("--ui requires dual, admin, storefront, or none"),
        }
    }

    let ui = if with_ui_alias {
        ScaffoldUi::Dual
    } else if args.iter().any(|arg| arg == "--no-ui") {
        ScaffoldUi::None
    } else if let Some(ui_val) = cli_option_value(args, "--ui") {
        match ui_val.trim().to_ascii_lowercase().as_str() {
            "none" | "no-ui" => ScaffoldUi::None,
            "admin" | "admin-only" => ScaffoldUi::Admin,
            "storefront" | "storefront-only" => ScaffoldUi::Storefront,
            "dual" | "dual-surface" | "both" => ScaffoldUi::Dual,
            other => bail!(
                "Invalid --ui option '{other}'. Expected: 'dual', 'admin', 'storefront', or 'none'"
            ),
        }
    } else {
        // A new module has no service/transport contract to advertise yet.
        ScaffoldUi::None
    };

    anyhow::ensure!(
        ui != ScaffoldUi::Dual || entity.is_none() || skip_server_wire || admin_resource.is_some(),
        "A persisted dual workspace requires --admin-resource for its admin surface"
    );
    let with_public_cache = args.iter().any(|arg| arg == "--with-public-cache");
    anyhow::ensure!(
        !with_public_cache || (ui.has_storefront() && entity.is_some() && !skip_server_wire),
        "--with-public-cache requires a mounted storefront and --with-db --entity <name>"
    );
    let local_records = args.iter().any(|arg| arg == "--local-records");
    validate_local_records(
        local_records,
        with_db && entity.is_some(),
        ui,
        admin_resource.is_some(),
    )?;

    let fba_resource = cli_option_value(args, "--fba-resource");
    validate_fba(
        with_db && entity.is_some(),
        ui,
        admin_resource.as_deref(),
        fba_resource.as_deref(),
        skip_server_wire,
    )?;

    let profile = match cli_option_value(args, "--connector") {
        None => profile,
        Some(pair) => {
            let (left, right) = pair.split_once(',').ok_or_else(|| {
                anyhow::anyhow!("--connector requires two module slugs: <left>,<right>")
            })?;
            let [left, right] = [left, right].map(|owner| owner.trim().replace('-', "_"));
            ScaffoldProfile::NativeConnector([left, right])
        }
    };
    let options = ScaffoldOptions {
        profile,
        slug,
        title,
        description,
        category,
        with_db,
        entity,
        local_records,
        fba_resource,
        admin_resource,
        with_public_cache,
        ui,
        dry_run,
        skip_server_wire,
        skip_validate,
    };
    options.validate_connector()?;
    Ok(Some(options))
}

pub(super) fn validate_local_records(
    local: bool,
    persisted: bool,
    ui: ScaffoldUi,
    admin_resource: bool,
) -> Result<()> {
    anyhow::ensure!(
        !local || (persisted && ui == ScaffoldUi::None && !admin_resource),
        "--local-records requires --with-db --entity <name> and generates a headless owner without --admin-resource"
    );
    Ok(())
}

pub(super) fn validate_fba(
    persisted: bool,
    ui: ScaffoldUi,
    admin_resource: Option<&str>,
    resource: Option<&str>,
    skip_server_wire: bool,
) -> Result<()> {
    if let Some(resource) = resource {
        anyhow::ensure!(
            persisted,
            "--fba-resource requires --with-db --entity <name>"
        );
        anyhow::ensure!(
            (!ui.has_admin() || admin_resource.is_some())
                && admin_resource.is_none_or(|admin| admin == resource && !skip_server_wire),
            "FBA administration requires a wired --admin-resource matching --fba-resource"
        );
        anyhow::ensure!(
            !ui.has_storefront() || !skip_server_wire,
            "--fba-resource with a storefront requires server wiring"
        );
        anyhow::ensure!(
            resource
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_uppercase)
                && resource.bytes().all(|byte| byte.is_ascii_alphanumeric()),
            "--fba-resource must name a platform Rust Resource variant"
        );
    }
    Ok(())
}

impl ScaffoldOptions {
    pub(super) fn connector_dependencies(&self) -> &[String] {
        match &self.profile {
            ScaffoldProfile::NativeConnector(owners) => owners,
            _ => &[],
        }
    }

    pub(super) fn validate_connector(&self) -> Result<()> {
        if let [left, right] = self.connector_dependencies() {
            anyhow::ensure!(
                is_valid_slug(left)
                    && is_valid_slug(right)
                    && !left.contains('-')
                    && !right.contains('-')
                    && left != right
                    && left != &self.slug
                    && right != &self.slug,
                "--connector requires two distinct canonical module slugs other than the connector"
            );
            anyhow::ensure!(
                !self.with_db
                    && self.entity.is_none()
                    && !self.local_records
                    && self.ui == ScaffoldUi::None
                    && self.admin_resource.is_none()
                    && self.fba_resource.is_none()
                    && !self.with_public_cache
                    && !self.skip_server_wire,
                "--connector requires a wired, headless module with no DB, UI or FBA resource"
            );
        }
        Ok(())
    }

    /// Kebab-case name used for Cargo package and directory names (e.g. `rustok-page-builder`).
    pub fn kebab_name(&self) -> String {
        self.slug.replace('_', "-")
    }

    /// Full canonical crate name (e.g. `rustok-page-builder`).
    pub fn crate_name(&self) -> String {
        format!("rustok-{}", self.kebab_name())
    }

    pub(super) fn has_publication(&self) -> bool {
        self.entity.is_some() && !self.local_records
    }

    pub(super) fn has_embedded_projections(&self) -> bool {
        self.has_publication() && self.fba_resource.is_none()
    }

    pub(super) fn has_record_admin(&self) -> bool {
        self.ui.has_admin() && self.admin_resource.is_some()
    }

    pub(super) fn mounts_record_admin(&self) -> bool {
        self.has_record_admin()
    }

    pub(super) fn mounts_record_storefront(&self) -> bool {
        self.ui.has_storefront() && self.entity.is_some() && !self.skip_server_wire
    }

    pub(super) fn has_record_graphql(&self) -> bool {
        self.fba_resource.is_none()
            && (self.admin_resource.is_some() || self.mounts_record_storefront())
    }

    pub(super) fn has_fba_public_graphql(&self) -> bool {
        self.has_publication() && self.fba_resource.is_some() && !self.skip_server_wire
    }

    pub(super) fn has_fba_admin(&self) -> bool {
        self.has_fba_public_graphql() && self.admin_resource.is_some()
    }

    pub(super) fn has_graphql(&self) -> bool {
        self.has_record_graphql() || self.has_fba_public_graphql()
    }
}

pub fn print_scaffold_usage() {
    println!("Usage:");
    println!("  cargo xtask scaffold <slug> [OPTIONS]");
    println!(
        "  cargo xtask scaffold --recover   Recover an interrupted operation without creating a module"
    );
    println!("  cargo xtask module new <slug> [OPTIONS]");
    println!();
    println!("Options:");
    println!(
        "  --profile native         Native runtime module (default); support/WASI are separate workflows"
    );
    println!("  --title <title>          Human-readable title (defaults to Title Case of slug)");
    println!("  --description <desc>     Module description for documentation and manifests");
    println!("  --category <cat>         Marketplace category (default: 'collaboration')");
    println!(
        "  --connector <a>,<b>       Generate a headless native connector requiring two modules"
    );
    println!("  --no-db                  No storage schema (default)");
    println!("  --with-db --entity <name>  Generate a tenant-owned record with localized titles");
    println!("  --local-records          Generate the embedded localized record owner");
    println!(
        "  --fba-resource <Variant> Add the standalone FBA record service for that permission resource"
    );
    println!(
        "  --with-public-cache      Enable the platform cache for generated storefront details"
    );
    println!(
        "  --admin-resource <Variant>  Generate authenticated admin GraphQL operations for that platform permission resource"
    );
    println!(
        "  --ui <mode>              none (default), admin, storefront, dual; mounts implemented record surfaces"
    );
    println!(
        "  --with-ui                Alias for --ui dual; persisted dual requires --admin-resource"
    );
    println!("  --no-ui                  Explicit headless module (same as default)");
    println!(
        "  --skip-server-wire       Leave server, distribution and composed migrations unchanged"
    );
    println!("  --skip-validate          Skip post-scaffold contract validation");
    println!(
        "  --dry-run                Show source and registration diffs and apply preconditions"
    );
    println!();
    println!("Examples:");
    println!(
        "  cargo xtask scaffold calls --title \"WebRTC Calls & Conferencing\" --category collaboration"
    );
    println!(
        "  cargo xtask scaffold party --title \"Counterparty & Legal Entities\" --category crm"
    );
    println!(
        "  cargo xtask scaffold page_builder --title \"Visual Page Builder\" --category content"
    );
    println!(
        "  cargo xtask scaffold digital-wallet --title \"Digital Wallet & Balance\" --category fintech"
    );
}

pub fn is_valid_slug(slug: &str) -> bool {
    // Enforce snake_case after CLI kebab-case normalization. Repeated
    // separators and leading digits do not form canonical module identities.
    let normalized = slug.replace('-', "_");
    normalized
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_lowercase())
        && normalized
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && normalized.split('_').all(|part| !part.is_empty())
}

pub fn default_title_from_slug(slug: &str) -> String {
    slug.split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn graphql_field_prefix(module_stem: &str) -> String {
    let (first, rest) = module_stem.split_at(1);
    format!("{}{rest}", first.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Result<ScaffoldOptions> {
        let args = arguments
            .iter()
            .map(|arg| (*arg).to_owned())
            .collect::<Vec<_>>();
        parse_options(&args)?.ok_or_else(|| anyhow::anyhow!("expected a scaffold request"))
    }

    #[test]
    fn native_slug_input_normalizes_to_one_valid_registry_identity() {
        for valid in ["example", "page_builder", "page-builder", "v2_calls"] {
            assert!(parse(&[valid]).is_ok(), "expected valid slug: {valid}");
        }
        for invalid in [
            "2example",
            "page__builder",
            "page--builder",
            "page-_builder",
            "_example",
            "example-",
        ] {
            assert!(
                parse(&[invalid]).is_err(),
                "must reject invalid slug: {invalid}"
            );
        }
    }

    #[test]
    fn connector_requires_two_distinct_canonical_owners_and_no_owned_surfaces() {
        let parse = |owners: &str, extra: &[&str]| {
            let args = ["example", "--connector", owners]
                .into_iter()
                .chain(extra.iter().copied())
                .map(str::to_owned)
                .collect::<Vec<_>>();
            parse_options(&args)
        };
        let request = parse("media, feature-owner", &["--dry-run"])
            .unwrap()
            .unwrap();
        assert_eq!(
            request.connector_dependencies(),
            &["media", "feature_owner"]
        );
        for invalid in [
            "media",
            "media,",
            "media,media",
            "media,example",
            "media,ai,order",
        ] {
            assert!(parse(invalid, &[]).is_err(), "{invalid}");
        }
        for options in [
            &["--with-db", "--entity", "note"][..],
            &["--with-ui"][..],
            &["--skip-server-wire"][..],
        ] {
            assert!(parse("media,ai", options).is_err(), "{options:?}");
        }
    }

    #[test]
    fn default_creates_only_native_runtime_identity() {
        let request = parse(&["example"]).expect("valid native request");
        assert_eq!(request.profile, ScaffoldProfile::NativeModule);
        assert!(!request.with_db);
        assert_eq!(request.ui, ScaffoldUi::None);
    }

    #[test]
    fn fba_requires_persistence_and_accepts_the_wired_public_storefront() {
        let full = [
            "example",
            "--with-db",
            "--entity",
            "note",
            "--fba-resource",
            "Posts",
        ];
        let compact = [&full[..], &["--local-records"]].concat();
        assert_eq!(
            parse(&compact).unwrap().fba_resource.as_deref(),
            Some("Posts")
        );
        assert_eq!(parse(&full).unwrap().fba_resource.as_deref(), Some("Posts"));
        let storefront = [&full[..], &["--ui", "storefront"]].concat();
        let options = parse(&storefront).unwrap();
        assert!(options.mounts_record_storefront() && options.has_fba_public_graphql());
        assert!(!options.has_record_graphql());
        let cached = [storefront.as_slice(), &["--with-public-cache"]].concat();
        assert!(parse(&cached).unwrap().with_public_cache);
        for unavailable in ["--local-records", "--skip-server-wire"] {
            assert!(parse(&[storefront.as_slice(), &[unavailable]].concat()).is_err());
        }
        let mismatch = [&full[..], &["--admin-resource", "Pages"]].concat();
        assert!(parse(&mismatch).is_err());
        for surface in ["admin", "dual"] {
            let admin = [&full[..], &["--admin-resource", "Posts", "--ui", surface]].concat();
            let options = parse(&admin).unwrap();
            assert!(options.mounts_record_admin() && options.has_fba_admin());
            assert!(!options.has_record_graphql());
        }
        assert!(parse(&[&full[..], &["--ui", "admin"]].concat()).is_err());
        let invalid = [
            "example",
            "--with-db",
            "--entity",
            "note",
            "--fba-resource",
            "posts",
        ];
        assert!(parse(&invalid).is_err());
        assert!(parse(&["example", "--fba-resource", "Posts"]).is_err());
    }

    #[test]
    fn local_records_require_persistence_without_published_routes() {
        let base = [
            "example",
            "--with-db",
            "--entity",
            "note",
            "--local-records",
        ];
        let options = parse(&base).unwrap();
        assert!(options.local_records);
        assert!(!options.has_record_graphql());
        for conflict in [
            ["--ui", "admin"],
            ["--ui", "storefront"],
            ["--admin-resource", "Posts"],
        ] {
            let request = [&base[..], &conflict[..]].concat();
            assert!(
                parse(&request)
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("--local-records")
            );
        }
        assert!(parse(&["example", "--local-records"]).is_err());
    }

    #[test]
    fn public_cache_is_selected_only_for_a_mounted_record_storefront() {
        let storefront = [
            "example",
            "--with-db",
            "--entity",
            "article",
            "--ui",
            "storefront",
        ];
        assert!(!parse(&storefront).unwrap().with_public_cache);
        let enabled = [&storefront[..], &["--with-public-cache"]].concat();
        assert!(parse(&enabled).unwrap().with_public_cache);
        let unwired = [&enabled[..], &["--skip-server-wire"]].concat();
        assert!(parse(&unwired).is_err());
        assert!(
            parse(&[
                "example",
                "--with-db",
                "--entity",
                "article",
                "--with-public-cache"
            ])
            .is_err()
        );
    }

    #[test]
    fn native_no_db_no_ui_request_keeps_both_capabilities_absent() {
        let request = parse(&["sample-module", "--profile", "native", "--no-db", "--no-ui"])
            .expect("valid native request");
        assert_eq!(request.slug, "sample_module");
        assert_eq!(request.crate_name(), "rustok-sample-module");
        assert_eq!(request.profile, ScaffoldProfile::NativeModule);
        assert!(!request.with_db);
        assert_eq!(request.ui, ScaffoldUi::None);
    }

    #[test]
    fn explicit_storage_request_is_never_implicit_or_conflicting() {
        assert!(parse(&["example", "--with-db"]).unwrap().with_db);
        assert!(parse(&["example", "--with-db", "--no-db"]).is_err());
        assert!(parse(&["example", "--entity", "notice"]).is_err());
        assert!(parse(&["example", "--with-db", "--entity", "../notice"]).is_err());
        assert_eq!(
            parse(&["example", "--with-db", "--entity", "knowledge_entry"])
                .unwrap()
                .entity
                .as_deref(),
            Some("knowledge_entry")
        );
    }

    #[test]
    fn admin_graphql_requires_storage_an_explicit_resource_and_server_wiring() {
        assert!(parse(&["example", "--admin-resource", "Posts"]).is_err());
        let args = [
            "example",
            "--with-db",
            "--entity",
            "article",
            "--admin-resource",
        ];
        for invalid in ["posts", "Posts;drop", "Resource::Posts"] {
            assert!(parse(&[args.as_slice(), &[invalid]].concat()).is_err());
        }
        let enabled = [args.as_slice(), &["Posts"]].concat();
        assert_eq!(
            parse(&enabled).unwrap().admin_resource.as_deref(),
            Some("Posts")
        );
        assert!(parse(&[enabled.as_slice(), &["--skip-server-wire"]].concat()).is_err());
    }

    #[test]
    fn support_and_wasi_are_not_native_modules() {
        for (profile, explanation) in [("support", "support crate"), ("wasi", "standalone WASI")] {
            let error = match parse(&["example", "--profile", profile]) {
                Ok(_) => panic!("profile {profile} must be rejected"),
                Err(error) => error,
            };
            assert!(
                error.to_string().contains(explanation),
                "unexpected profile error: {error}"
            );
        }
    }

    #[test]
    fn invalid_profile_inputs_fail_closed() {
        for args in [
            vec!["example", "--profile"],
            vec!["example", "--profile", "--no-ui"],
            vec!["example", "--profile", "unknown"],
            vec!["example", "--profile", "native", "--profile", "native"],
        ] {
            assert!(parse(&args).is_err(), "must reject: {args:?}");
        }
    }

    #[test]
    fn conflicting_ui_requests_fail_closed() {
        assert!(parse(&["example", "--ui", "admin", "--no-ui"]).is_err());
        assert!(parse(&["example", "--no-ui", "--ui", "dual"]).is_err());
    }

    #[test]
    fn with_ui_alias_never_silently_downgrades_to_headless() {
        assert_eq!(
            parse(&["example", "--with-ui"]).unwrap().ui,
            ScaffoldUi::Dual
        );
        assert!(parse(&["example", "--with-ui", "--no-ui"]).is_err());
        assert!(parse(&["example", "--with-ui", "--ui", "dual"]).is_err());
    }

    #[test]
    fn missing_or_duplicate_ui_mode_is_not_silently_defaulted() {
        for args in [
            vec!["example", "--ui"],
            vec!["example", "--ui", "--no-db"],
            vec!["example", "--ui", "dual", "--ui", "admin"],
        ] {
            assert!(parse(&args).is_err(), "must reject: {args:?}");
        }
    }

    #[test]
    fn malformed_arguments_never_turn_into_default_scaffolds() {
        for args in [
            vec!["example", "--unknown"],
            vec!["example", "stray"],
            vec!["example", "--ui", "dual", "stray"],
            vec!["example", "--dry-run", "--dry-run"],
            vec!["example", "--skip-validate", "--skip-validate"],
            vec!["example", "--title"],
            vec!["example", "--title", "--no-db"],
            vec!["example", "--description", ""],
            vec!["example", "--category", "  "],
            vec!["example", "--title", "One", "--title", "Two"],
            vec![
                "example",
                "--description",
                "One long description here",
                "--description",
                "Another long description here",
            ],
            vec!["example", "--name", "One", "--title", "Two"],
        ] {
            assert!(
                parse(&args).is_err(),
                "must reject malformed arguments: {args:?}"
            );
        }
    }

    #[test]
    fn metadata_cannot_break_generated_docs_or_registry_table_rows() {
        for args in [
            vec![
                "example",
                "--description",
                "An otherwise valid | description for a module",
            ],
            vec![
                "example",
                "--description",
                "First description line\nSecond description line",
            ],
            vec!["example", "--title", "First\rSecond"],
            vec!["example", "--title", "First\tSecond"],
            vec!["example", "--category", "content|other"],
        ] {
            assert!(
                parse(&args).is_err(),
                "must reject unsafe metadata: {args:?}"
            );
        }
        let valid = parse(&[
            "example",
            "--title",
            "WebRTC Calls & Conferencing",
            "--description",
            "A native capability with punctuation: quotes, ampersands & slashes.",
            "--category",
            "collaboration",
            "--dry-run",
        ])
        .unwrap();
        assert_eq!(valid.title, "WebRTC Calls & Conferencing");
        assert!(valid.dry_run);
    }

    #[test]
    fn all_ui_modes_are_requests_not_readiness_grades() {
        for (mode, expected) in [
            ("none", ScaffoldUi::None),
            ("admin", ScaffoldUi::Admin),
            ("storefront", ScaffoldUi::Storefront),
            ("dual", ScaffoldUi::Dual),
        ] {
            let request = parse(&["example", "--profile", "native", "--ui", mode])
                .expect("valid requested surface");
            assert_eq!(request.ui, expected);
        }
    }
}
