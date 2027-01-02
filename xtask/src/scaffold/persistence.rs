use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{NaiveDate, Utc};

use super::ScaffoldOptions;

pub(super) const PAGE_SIZE_KEY: &str = "admin_page_size";
pub(super) const DEFAULT_PAGE_SIZE: u16 = 25;
pub(super) const MAX_PAGE_SIZE: u16 = 100;
pub(super) const MAX_TITLE_CHARS: u32 = 200;
pub(super) const PUBLIC_DISCOVERY_KEY: &str = "public_discovery_enabled";

// Publication sections are selected at generation time. A local owner has no
// dormant capability code or Cargo features to remove after generation.
pub(super) fn select_profile(
    source: &str,
    publication: bool,
    embedded_projections: bool,
    admin: bool,
) -> String {
    let mut output = String::with_capacity(source.len());
    let mut include = true;
    for line in source.split_inclusive('\n') {
        match line.trim() {
            "// @admin" => include = admin,
            "// @public-only" => include = !admin,
            "// @end-admin" | "// @end-public-only" => include = true,
            "// @publication" => include = publication,
            "// @compact" => include = !publication,
            "// @embedded-projections" => include = embedded_projections,
            "// @standalone-publication" => include = publication && !embedded_projections,
            "// @end-publication"
            | "// @end-compact"
            | "// @end-embedded-projections"
            | "// @end-standalone-publication" => include = true,
            _ if include => output.push_str(line),
            _ => {}
        }
    }
    output
}

pub(super) fn migration_prefix(root: &Path) -> Result<String> {
    let crates = root.join("crates");
    let crates = crates
        .to_str()
        .context("Migration source path must be valid UTF-8")?;
    let pattern = format!("{}/**/m[0-9]*", glob::Pattern::escape(crates));
    let mut latest = None;
    for path in glob::glob(&pattern)? {
        let path = path?;
        if path.extension().is_some_and(|extension| extension != "rs") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let mut parts = stem.split('_');
        let (Some(date), Some(sequence), Some(_)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let date = date.trim_start_matches('m');
        if date.len() != 8
            || sequence.len() != 6
            || !sequence.bytes().all(|byte| byte.is_ascii_digit())
        {
            continue;
        }
        if let (Ok(date), Ok(sequence)) = (
            NaiveDate::parse_from_str(date, "%Y%m%d"),
            sequence.parse::<u32>(),
        ) {
            latest = latest.max(Some((date, sequence)));
        }
    }
    next_migration_prefix(Utc::now().date_naive(), latest)
}

fn next_migration_prefix(today: NaiveDate, latest: Option<(NaiveDate, u32)>) -> Result<String> {
    let (date, sequence) = match latest {
        Some((date, sequence)) if date >= today && sequence < 999_999 => (date, sequence + 1),
        Some((date, _)) if date >= today => {
            (date.succ_opt().context("Migration date exhausted")?, 1)
        }
        _ => (today, 1),
    };
    Ok(format!("m{}_{sequence:06}", date.format("%Y%m%d")))
}

pub(super) fn record_settings_manifest(with_admin_settings: bool) -> String {
    let mut manifest = String::from("\n[settings]\n");
    if with_admin_settings {
        manifest.push_str(&format!(
            "# A display option starts with a typed manifest key. Add the field to both\n# admin forms and apply the option to their presentation models.\n# show_record_id = {{ type = \"boolean\", default = false, description = \"Show record IDs in the admin table\" }}\n{PAGE_SIZE_KEY} = {{ type = \"integer\", default = {DEFAULT_PAGE_SIZE}, min = 1, max = {MAX_PAGE_SIZE}, description = \"Default number of records per page in the admin table\" }}\n"
        ));
    }
    manifest.push_str(&format!(
        "{PUBLIC_DISCOVERY_KEY} = {{ type = \"boolean\", default = false, description = \"Expose published records to public reads\" }}\n"
    ));
    manifest
}

pub(super) fn render(
    options: &ScaffoldOptions,
    entity: &str,
    module: &str,
    migration_prefix: &str,
) -> Vec<(PathBuf, String)> {
    let entity_type = crate::manifest_validation::to_pascal_case(entity);
    let table = format!("{}_records", options.slug);
    let translations = format!("{}_record_translations", options.slug);
    let migration = format!("{migration_prefix}_create_{}_records", options.slug);
    let crate_path = options.crate_name().replace('-', "_");
    let module_stem = module
        .strip_suffix("Module")
        .expect("generated module name");
    let module_field = super::options::graphql_field_prefix(module_stem);
    let search_route = if options.mounts_record_storefront() {
        format!(
            r#"Some(format!("/{{}}/modules/{}?id={{}}", copy.locale, row.id))"#,
            options.kebab_name()
        )
    } else {
        "Option::<String>::None".into()
    };
    let publication = options.has_publication();
    let embedded_projections = options.has_embedded_projections();
    let render = |source: &str| {
        select_profile(source, publication, embedded_projections, options.admin_resource.is_some())
            .replace("// __RECORD_PORT_MODULE__", if options.fba_resource.is_some() {
                if options.fba_embedded {
                    "mod port;\npub use port::EmbeddedRecords;"
                } else if publication {
                    "mod port;\nmod index;\npub(crate) use index::register as register_index;\nmod visibility;\npub use port::EmbeddedRecords;\n#[cfg(feature = \"grpc-client\")]\nmod deployment;\n#[cfg(feature = \"grpc-client\")]\npub use deployment::RecordDeployment;"
                } else {
                    "mod port;\npub use port::EmbeddedRecords;\n#[cfg(feature = \"grpc-client\")]\nmod deployment;\n#[cfg(feature = \"grpc-client\")]\npub use deployment::RecordDeployment;"
                }
            } else { "" })
            .replace("// __RECORD_PORT_EXPORT__", if options.fba_resource.is_some() {
                if options.fba_embedded {
                    "pub use record::EmbeddedRecords;"
                } else if publication {
                    "pub(crate) use record::register_index;\npub use record::EmbeddedRecords;\n#[cfg(feature = \"grpc-client\")]\npub use record::RecordDeployment;"
                } else {
                    "pub use record::EmbeddedRecords;\n#[cfg(feature = \"grpc-client\")]\npub use record::RecordDeployment;"
                }
            } else { "" })
            .replace("// __FBA_ADMIN_MODULE__", if options.has_fba_admin() {
                "#[cfg(feature = \"admin\")]\npub mod admin_gateway;"
            } else { "" })
            .replace("// __FBA_ADMIN_EXPORT__", if options.has_fba_admin() {
                "#[cfg(feature = \"admin\")]\npub use record::admin_gateway;"
            } else { "" })
            .replace("__ENTITY__", &entity_type)
            .replace("__PUBLIC_SEARCH_ROUTE__", &search_route)
            .replace("__STOREFRONT_ROUTE_SEGMENT__", &format!("{:?}", options.mounts_record_storefront().then(|| options.kebab_name())))
            .replace("__PUBLIC_CACHE_ENABLED__", if options.with_public_cache { "true" } else { "false" })
            .replace("__TABLE__", &table)
            .replace("__TRANSLATIONS__", &translations)
            .replace("__MIGRATION__", &migration)
            .replace("__OWNER__", &crate_path)
            .replace("__MODULE__", module)
            .replace("__MODULE_STEM__", module_stem)
            .replace("__MODULE_FIELD__", &module_field)
            .replace("// __GRAPHQL_ADMIN_MODULES__", if options.admin_resource.is_some() {
                "mod mutation;\nmod query;\nmod types;\n\npub use mutation::__MODULE_STEM__AdminMutation;\npub use query::__MODULE_STEM__AdminQuery;"
            } else { "" })
            .replace("__GRAPHQL_ADMIN_ROOT__", if options.admin_resource.is_some() { "__MODULE_STEM__AdminQuery, " } else { "" })
            .replace("__MODULE_STEM__", module_stem)
            .replace("// __GRAPHQL_ADMIN_RUNTIME__", if options.admin_resource.is_some() { "mod admin;\npub(super) use admin::{AdminRequest, record_error, revision};" } else { "" })
            .replace("    // __GRAPHQL_ADMIN_SETTINGS__", if options.admin_resource.is_some() { "    settings: SharedStaticModuleSettingsReader,\n    events: rustok_core::events::TransactionalEventBus," } else { "" })
            .replace("        // __GRAPHQL_ADMIN_SETTINGS_INIT__", if options.admin_resource.is_some() { "        settings: settings.clone(),\n        events: inputs.shared_get().unwrap_or_else(rustok_core::events::TransactionalEventBus::read_only)," } else { "" })
            .replace("// __GRAPHQL_TEST_MODULE__", if options.has_record_graphql() {
                "#[cfg(feature = \"graphql\")]\nmod graphql;"
            } else {
                ""
            })
            .replace("        // __GRAPHQL_POSTGRES_CASE__", if options.admin_resource.is_some() {
                "        #[cfg(feature = \"graphql\")]\n        {\n            let (tenant, foreign) = seed_tenants(&db).await;\n            super::graphql::assert_graphql_contract(db.clone(), tenant, foreign).await;\n        }"
            } else {
                ""
            })
            .replace("__OWNER_TEST_POSTGRES_URL__", &format!("RUSTOK_{}_TEST_POSTGRES_URL", options.slug.to_ascii_uppercase().replace('-', "_")))
            .replace("__SLUG__", &options.slug)
            .replace("__ENTITY_SLUG__", entity)
            .replace("__PAGE_SIZE_KEY__", PAGE_SIZE_KEY)
            .replace("__PUBLIC_DISCOVERY_KEY__", PUBLIC_DISCOVERY_KEY)
            .replace("__ADMIN_KEY_VARIABLE__", if options.has_fba_admin() { ", $idempotencyKey: UUID!" } else { "" })
            .replace("__ADMIN_KEY_ARGUMENT__", if options.has_fba_admin() { ", idempotencyKey: $idempotencyKey" } else { "" })
            .replace("__LIST_DEFAULT_PAGE_SIZE__", if embedded_projections { "self.default_page_size(tenant_id).await?" } else { "DEFAULT_PAGE_SIZE" })
            .replace("__DEFAULT_PAGE_SIZE__", &DEFAULT_PAGE_SIZE.to_string())
            .replace("__MAX_PAGE_SIZE__", &MAX_PAGE_SIZE.to_string())
            .replace("__MAX_TITLE_CHARS__", &MAX_TITLE_CHARS.to_string())
            .replace("__MAX_LOCALIZED_COPIES__", if embedded_projections {
                "rustok_search_ports::MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY"
            } else { "32" })
    };
    let migration_path = format!("src/migrations/{migration}.rs");
    let owner = [
        (
            "src/domain/mod.rs",
            include_str!("persistence/domain.rs.in"),
        ),
        ("src/dto/mod.rs", include_str!("persistence/dto.rs.in")),
        (
            "src/entities/mod.rs",
            "pub(crate) mod record;\npub(crate) mod translation;\n",
        ),
        (
            "src/entities/record.rs",
            include_str!("persistence/record.rs.in"),
        ),
        (
            "src/entities/translation.rs",
            include_str!("persistence/translation.rs.in"),
        ),
        ("src/error/mod.rs", include_str!("persistence/error.rs.in")),
        (
            "src/migrations/mod.rs",
            "mod __MIGRATION__;\n\npub(crate) use __MIGRATION__::Migration;\npub(crate) const ID: &str = stringify!(__MIGRATION__);\n",
        ),
        (&migration_path, include_str!("persistence/migration.rs.in")),
        (
            "src/services/mod.rs",
            include_str!("persistence/services.rs.in"),
        ),
        (
            "src/services/record/mod.rs",
            include_str!("persistence/service.rs.in"),
        ),
        (
            "src/services/record/commands.rs",
            include_str!("persistence/commands.rs.in"),
        ),
        (
            "src/services/record/queries.rs",
            include_str!("persistence/queries.rs.in"),
        ),
        (
            "src/services/record/repository/mod.rs",
            include_str!("persistence/repository.rs.in"),
        ),
        (
            "tests/record/fixtures.rs",
            include_str!("persistence/tests/fixtures.rs.in"),
        ),
    ];
    let rich = [
        (
            "src/integrations/mod.rs",
            "pub(crate) mod cache;\npub(crate) mod index;\npub(crate) mod search;\n",
        ),
        (
            "src/integrations/cache.rs",
            include_str!("persistence/cache.rs.in"),
        ),
        (
            "src/integrations/index.rs",
            include_str!("persistence/index.rs.in"),
        ),
        (
            "src/integrations/index/reader.rs",
            include_str!("persistence/index_reader.rs.in"),
        ),
        (
            "src/integrations/index/publication.rs",
            include_str!("persistence/index_publication.rs.in"),
        ),
        (
            "src/integrations/search.rs",
            include_str!("persistence/search.rs.in"),
        ),
        (
            "src/integrations/search/visibility.rs",
            include_str!("persistence/search_visibility.rs.in"),
        ),
        (
            "src/services/record/settings.rs",
            include_str!("persistence/settings.rs.in"),
        ),
        (
            "tests/record/main.rs",
            include_str!("persistence/tests/main.rs.in"),
        ),
        (
            "tests/record/discovery.rs",
            include_str!("persistence/tests/discovery.rs.in"),
        ),
        (
            "tests/record/admission.rs",
            include_str!("persistence/tests/admission.rs.in"),
        ),
        (
            "tests/record/lifecycle.rs",
            include_str!("persistence/tests/lifecycle.rs.in"),
        ),
        (
            "tests/record/rollback.rs",
            include_str!("persistence/tests/rollback.rs.in"),
        ),
        (
            "tests/record/search.rs",
            include_str!("persistence/tests/search.rs.in"),
        ),
        (
            "tests/record/public_policy.rs",
            include_str!("persistence/tests/public_policy.rs.in"),
        ),
        (
            "tests/record/settings.rs",
            include_str!("persistence/tests/settings.rs.in"),
        ),
    ];
    owner.into_iter()
    .chain(publication.then_some([
        ("src/services/record/publication.rs", include_str!("persistence/publication.rs.in")),
        ("src/services/record/list.rs", include_str!("persistence/list.rs.in")),
        ("src/services/record/repository/list.rs", include_str!("persistence/list_repository.rs.in")),
        ("src/dto/list.rs", include_str!("persistence/list_dto.rs.in")),
        ("tests/record/list.rs", include_str!("persistence/tests/list.rs.in")),
    ]).into_iter().flatten())
    .chain(embedded_projections.then_some(rich).into_iter().flatten())
    .chain((!embedded_projections).then_some(("tests/record/main.rs", include_str!("persistence/tests/local.rs.in"))))
    .chain(options.with_rest.then_some([
        ("src/controllers/mod.rs", include_str!("persistence/controllers.rs.in")),
        ("tests/record/graphql/rest.rs", include_str!("persistence/tests/rest.rs.in")),
    ]).into_iter().flatten())
    .chain(options.has_record_graphql().then_some([
        ("tests/record/graphql.rs", include_str!("persistence/tests/graphql.rs.in")),
        ("src/services/record/public_list.rs", include_str!("persistence/public_list.rs.in")),
        ("src/graphql/mod.rs", include_str!("persistence/graphql/mod.rs.in")),
        ("src/graphql/runtime.rs", include_str!("persistence/graphql/runtime.rs.in")),
        ("src/graphql/storefront.rs", include_str!("persistence/graphql/storefront.rs.in")),
        ("contracts/graphql/storefront_records.graphql", include_str!("persistence/graphql/storefront_records.graphql.in")),
        ("contracts/graphql/storefront_record.graphql", include_str!("persistence/graphql/storefront_record.graphql.in")),
    ]).into_iter().flatten())
    .chain(options.admin_resource.as_ref().into_iter().flat_map(|_| [
        ("src/services/record/admin.rs", include_str!("persistence/admin.rs.in")),
        ("src/graphql/query.rs", include_str!("persistence/graphql/query.rs.in")),
        ("src/graphql/runtime/admin.rs", include_str!("persistence/graphql/admin_runtime.rs.in")),
        ("src/graphql/mutation.rs", include_str!("persistence/graphql/mutation.rs.in")),
        ("src/graphql/types.rs", include_str!("persistence/graphql/types.rs.in")),
        ("contracts/graphql/admin_record_fields.graphql", include_str!("persistence/graphql/admin_record_fields.graphql.in")),
        ("contracts/graphql/admin_records.graphql", include_str!("persistence/graphql/admin_records.graphql.in")),
        ("contracts/graphql/admin_record.graphql", include_str!("persistence/graphql/admin_record.graphql.in")),
        ("contracts/graphql/create_admin_record.graphql", include_str!("persistence/graphql/create_admin_record.graphql.in")),
        ("contracts/graphql/save_admin_record_title.graphql", include_str!("persistence/graphql/save_admin_record_title.graphql.in")),
        ("contracts/graphql/set_admin_record_publication.graphql", include_str!("persistence/graphql/set_admin_record_publication.graphql.in")),
    ]).filter(|(path, _)| !options.has_fba_admin() || !matches!(
        *path,
        "src/services/record/admin.rs" | "src/graphql/query.rs" | "src/graphql/runtime/admin.rs" |
        "src/graphql/mutation.rs"
    )))
    .map(|(path, source)| {
        let source = if options.flex_resource.is_some() {
            match path {
                "src/services/record/mod.rs" => include_str!("flex/service.rs.in"),
                "src/services/record/commands.rs" => include_str!("flex/commands.rs.in"),
                "src/services/record/queries.rs" => include_str!("flex/queries.rs.in"),
                "tests/record/main.rs" => include_str!("flex/tests.rs.in"),
                _ => source,
            }
        } else { source };
        let source = render(source);
        let source = if let Some(resource) = &options.flex_resource {
            let source = source.replace("__FLEX_RESOURCE__", resource);
            match path {
                "src/services/mod.rs" => source + "\npub use record::{FlexRecordSnapshot, FLEX_ENTITY_TYPE};\n",
                "src/services/record/repository/mod.rs" => source
                    .replace("available_locales_from, resolve_by_locale_with_fallback", "available_locales_from")
                    .replace("    let resolved =\n        resolve_by_locale_with_fallback(&copies, requested_locale, tenant_default_locale, |copy| {\n            copy.locale.as_str()\n        });\n    let chosen = resolved.item.ok_or(RecordError::MissingCopy)?;",
                        "    let chosen = copies.iter().find(|copy| copy.locale == requested_locale).or_else(|| tenant_default_locale.and_then(|fallback| copies.iter().find(|copy| copy.locale == fallback))).ok_or(RecordError::MissingCopy)?;"),
                "src/error/mod.rs" => source.replace("pub enum RecordError {", "pub enum RecordError {\n    #[error(\"Flex contract failed\")]\n    Flex(#[from] rustok_api::PortError),"),
                _ => source,
            }
        } else { source };
        let source = if path == "src/dto/mod.rs" && options.fba_resource.is_some() {
            let exports = format!(
                "pub use {crate_path}_ports::{{RecordView as {entity_type}View, SaveTitle as Save{entity_type}Title}};\n"
            );
            exports
        } else { source };
        let source = if path == "src/dto/mod.rs" && publication {
            source + &format!(
                "\nmod list;\npub use list::{{List{entity_type}Records, {entity_type}Page, RecordOrder, RecordPublication}};\n"
            )
        } else { source };
        let source = if options.has_graphql() {
            source.replace("// __PUBLIC_ADAPTER__", "#[cfg(feature = \"storefront\")]\npub(super) mod public_list;")
                .replace("// __PUBLIC_EXPORTS__", "#[cfg(feature = \"storefront\")]\npub use record::public_list::{PublicRecord, PublicRecordPage, PublicRecordReader};")
        } else {
            source.replace("// __PUBLIC_ADAPTER__\n", "").replace("// __PUBLIC_EXPORTS__\n", "")
        };
        let source = if let Some(resource) = &options.admin_resource {
            source
                .replace("__RESOURCE__", resource)
                .replace("// __ADMIN_ADAPTER__", "#[cfg(feature = \"admin\")]\nmod admin;\n#[cfg(feature = \"admin\")]\npub use admin::{admin_record_revision, admin_record_security};")
                .replace("// __ADMIN_EXPORTS__", "#[cfg(feature = \"admin\")]\npub use record::{admin_record_revision, admin_record_security};")
        } else {
            source
                .replace("// __ADMIN_ADAPTER__\n", "")
                .replace("// __ADMIN_EXPORTS__\n", "")
        };
        let source = if path == "tests/record/graphql.rs" && options.with_rest {
            format!("{source}\n#[cfg(feature = \"rest\")]\nmod rest;\n")
        } else { source };
        (PathBuf::from(path), source)
    })
    .collect()
}

pub(super) fn documentation(
    options: &ScaffoldOptions,
    entity: &str,
    module: &str,
    ui: &str,
) -> (String, String, String, String) {
    let name = crate::manifest_validation::to_pascal_case(entity);
    let package = options.crate_name();
    let slug = &options.slug;
    let ffa_status = if options.has_record_admin() {
        "in_progress"
    } else {
        "not_started"
    };
    let graphql_doc = options.admin_resource.as_ref().map_or_else(String::new, |resource| {
        format!(
            "\n\n## GraphQL\n\nThe server's module feature selects the `graphql` contribution. Its admin list, detail, draft, title edit and publication operations use `Resource::{resource}` with the required action. Tenant and actor come from authenticated request context. Edit revisions are decimal strings.\n\nThe public records operation uses the host-resolved tenant, verified Channel language projection and exact admitted locale. It checks Channel availability, reads currently published rows through Index, and resolves detail only through the Channel policy's exact fallback chain. The module's discovery setting must be enabled for the tenant. The operation accepts a bounded page size and an opaque continuation cursor. [Operation documents](./contracts/graphql/)"
        )
    });
    let mut checks = String::new();
    if options.has_graphql() {
        checks.push_str(&format!("\n## Scoped API checks\n\nResolve the new package once with `cargo tree -p {package} --depth 0`. Preview the public contract with `cargo xtask module test {slug} --operation public_record --dry-run`. Remove `--dry-run` to execute it.\n"));
        if options.admin_resource.is_some() {
            checks.push_str(&format!("Run the admin contract with `cargo xtask module test {slug} --operation draft --contract graphql`.\n"));
        }
        if options.with_rest {
            checks.push_str(&format!(
                r#"
The authenticated REST adapter uses the same tenant, permission resource and owner service.
`POST /api/{slug}/admin/records` accepts JSON with `title` and `locale` and returns 201.
`GET /api/{slug}/admin/records/{{id}}?locale=fr` returns 200 or 404 for hidden or missing records.
Draft creation has no shared retry identity. No refresh event is expected for a draft.

```sh
cargo xtask module test {slug} --operation draft --parity --dry-run
cargo xtask module test {slug} --operation draft --cross-transport rest-to-graphql
cargo xtask module test {slug} --operation draft --json
```
"#
            ));
        }
    }
    let readme = format!(
        r#"# {package}

{}

## Purpose
Own localized {entity} titles and record revisions.

## Entry points
- `{module}` registers the owner and its migrations.
- `{name}Service` exposes embedded draft creation, localized reads, paged admin listing, title edits, publication and withdrawal.
{checks}
## Documentation
- [Owner contract](./CRATE_API.md)
- [Architecture](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
"#,
        options.description
    );
    let docs = format!(
        r#"# {name} owner architecture

## Purpose

Store tenant-owned records with localized titles and explicit edit revisions.

## Responsibility Zone

- `src/domain/` validates the owner's locale and title.
- `src/entities/` and `src/migrations/` own the schema and tenant relations.
- `src/services/record/` owns commands, queries and the private repository.
- `src/integrations/search.rs` maps published owner copy to the Search-owned `rustok-search-ports` contract.
- `src/integrations/index.rs` supplies exact locale copies and owner revisions to relational Index replay and live refresh.
- `src/integrations/index/publication.rs` supplies the exact published-locale and revision predicate used by Index pagination and counts.
- `src/integrations/cache.rs` binds the host-selected Cache backend to a revision-scoped published view.
- `tests/record/` applies platform identity, Outbox and owner migrations and verifies the PostgreSQL Search path when selected.

## Integration

{ui}

Compose the service with the owner permission resource. A public transport derives tenant and authorization from platform context and checks the resolved channel. Storefront Search admission is configured by its host. Distribution composes the Index source, listener and query admission from the owner declaration. Index applies current publication, revision and the tenant discovery setting before pagination and counting.
An embedding host can call `with_public_cache` with the selected public-record cache port. Each hit is gated by the current database publication and owner revision. Keys include requested and fallback locales. The Channel-scoped public reader uses only its admitted exact candidates and rejects fallback cache values that do not match the candidate locale; owner-local reads retain their separate fallback behavior.
Use `with_settings_reader` with the platform static settings reader to apply the tenant's `admin_page_size` to lists without an explicit page size.
Public record reads also use that reader. The snapshot must explicitly enable this optional module and set `public_discovery_enabled` to `true` before a published record can be read or returned from cache.

## Verification

Run `cargo test -p {package} --test record`.

## Related Documentation

See the [platform integration guide](../../../../docs/backend/module-backend-implementation.md#connecting-platform-capabilities) and [owner plan](./implementation-plan.md).
"#
    );
    let plan = format!(
        r#"# {package} implementation plan

## Current state
Localized {entity} persistence, publication through the host-selected Events writer and sources for Search and relational Index are implemented. Run the generated integration tests against the actual module and platform migrations.

## FFA/FBA status

- FFA status: `{ffa_status}`
- FBA status: `not_started`
- Evidence: {ui}
- Last verified at (UTC): not verified
- Owner: {slug} module owner.

## Release and Data Rollback Readiness

- Runtime kind: Optional
- Rollback unit: Component
- Data boundary owner: `{slug}`
- Native migrations: owner record and translation tables
- Supported migration policy: additive baseline, production execution unverified
- Predecessor standby strategy: none
- Rollback eligibility: `DeniedMaintenanceOnly`
- Recovery invariants: one owner transaction covers revision, localized copy and required Events writes.

## Verification

- `cargo xtask module lint {slug}`
- `cargo xtask module validate {slug}`
- `cargo test -p {package} --test record`

Record PostgreSQL migration, Search and Index delivery evidence before production use. Compose trusted tenant and principal context before attaching a published transport.
"#
    );
    let api = format!(
        r#"# {package} / CRATE_API

## Embedded owner service

`{name}Service` accepts a trusted tenant, an explicit write locale and title, and a predecessor revision on edits. Its constructor requires the permission resource governing the record. Privileged commands and reads require tenant-wide authority. The service returns the applied or resolved copy with requested, effective and available locales.

## Platform Capability Bindings

The module uses platform locale policy, RBAC, SeaORM migrations, the host-selected transactional Events writer, an optional host-bound public view cache and module-owned sources for Search and relational Index.

## Domain Collaborations

Platform identity owns tenant records. The generated owner owns record identity and localized titles.

## Minimum Contract Set

### Input DTOs/Commands

`Save{name}Title` contains a required locale and title. Use `create` for a draft, `save_title` for explicit-locale edits, `set_publication` for lifecycle changes, and `get` or `get_published` for reads.

`List{name}Records` accepts a one-based page, optional page size, publication filter, order by update time, and title search through `rustok_core::table_search::TableSearch`. PostgreSQL supports shared full-text syntax and literal substrings. SQLite supports literal substrings. The service searches the stored titles in every locale, then returns the requested or fallback title for each result. The total counts each matching record once. Count and rows share one read snapshot. An explicit page size overrides the tenant setting.

`get_published` checks `public_discovery_allowed` before reading records or cache entries. The check requires an explicit enablement intent and a true `public_discovery_enabled` setting from the same static settings snapshot. Missing configuration denies public access. A read error or malformed enabled policy is reported to the caller.

### Domain Invariants

The base identity is locale-neutral. Localized writes never infer a locale from a fallback read. A stale revision or foreign tenant cannot mutate the owner.

### Events / Outbox Side Effects

Publication, withdrawal and edits to published copy append the Search and sealed Index refresh requests through the host-selected Events writer in the owner transaction. An absent or non-transactional writer rejects publication; it does not prevent reads or draft edits. Outbox is supplied by the SQLite fixture, not chosen by the generated owner. Search loads published locale copies and removes the entity from its corpus on withdrawal. Index reads all exact locale copies from one owner snapshot and persists revisioned tombstones for withdrawals. Live refresh and replay share mutation identities. Storefront corpus admission belongs to the host.

### Errors / Failure Codes

`RecordError` distinguishes invalid input, denial, missing records, revision conflicts, database and Events publication failures.{graphql_doc}
"#
    );
    (readme, docs, plan, api)
}

pub(super) fn local_documentation(
    options: &ScaffoldOptions,
    entity: &str,
    module: &str,
) -> (String, String, String, String) {
    let name = crate::manifest_validation::to_pascal_case(entity);
    let package = options.crate_name();
    let slug = &options.slug;
    let environment = slug.to_ascii_uppercase();
    let publication = if options.has_publication() {
        "The published port supports publication, withdrawal and exact current publication checks. Lifecycle changes commit a sealed refresh fact with the owner write. Search and Index consume the fact through the same read-only owner port. The owner service's list requires tenant-wide List permission and filters live drafts and published records through the shared table predicate. The separate administration port accepts authenticated gateway delegation for list, detail, create, edit and publication. Writes carry the delegated user's UUID into the owner receipt identity and Outbox fact."
    } else {
        ""
    };
    let (fba_status, fba_evidence) = if options.fba_embedded {
        (
            "in_progress",
            "Embedded RecordPort generated without network adapters. Run the named generated fixture with `cargo test --no-default-features --test embedded_record_port embedded_record_port_preserves_authority_revision_and_replay -- --exact`. The portable consumer in `tests/record/port_consumer.rs` uses only the published contract; the owner harness supplies the actual provider and migrated database. To execute the identical contract on a supervised isolated PostgreSQL database, supply an explicitly disposable `RUSTOK_SCAFFOLD_TEST_POSTGRES_URL` with CREATE DATABASE and run `cargo test --no-default-features --test embedded_record_port postgres_embedded_record_port_preserves_authority_revision_and_replay -- --exact --ignored`.",
        )
    } else if options.has_fba_service() {
        (
            "in_progress",
            "Embedded and gRPC bindings generated. Run the fixture with `--features service,grpc-client --test fba`.",
        )
    } else {
        (
            "not_started",
            "Headless embedded owner. Run the generated migration and service tests.",
        )
    };
    let index = if options.has_publication() && options.fba_resource.is_some() {
        let cache = if options.with_public_cache {
            "The mounted storefront shares the host's detail cache between the native and GraphQL adapters. The host probes the exact published revision with the Index read credential before a cache hit. A miss fills only from the matching owner revision. A cache outage falls back to the owner. An owner outage is returned as a read error even if the title was cached.\n"
        } else {
            ""
        };
        format!(
            "\nFor a separate owner, set `{environment}_INDEX_TOKEN` on both processes to a dedicated read-only credential. On the host set `{environment}_INDEX_PROVIDER=grpc`, `{environment}_INDEX_ENDPOINT` to the owner HTTPS origin, and `{environment}_GRPC_ACTOR` to the owner service actor. Search and Index consume the committed facts. The host reads the exact locale copies from the owner. Public browse requires explicit tenant and Channel enablement, the `public_discovery_enabled` setting, and the host Index continuation keyring. Continue from `nextCursor` even when a stale-only page is empty. Generic Index queries keep remote rows hidden.\n{cache}"
        )
    } else {
        String::new()
    };
    let admin = if options.has_publication() && options.fba_resource.is_some() {
        format!(
            "\nThe optional `{environment}_ADMIN_TOKEN` enables the gRPC admin port for a trusted gateway. Use a secret distinct from the service and replay credentials. Revalidate the authenticated user and tenant-wide owner permission for each attempt before forwarding it. Pass the original operation UUID on an uncertain write retry. The generated admin package uses the same provider and endpoint settings as Index and a separate gateway credential on the host.\n"
        )
    } else {
        String::new()
    };

    let embedded_port = if options.fba_embedded {
        format!(
            "\n## Published RecordPort\nConsumers depend on `{package}-ports` and receive `RecordPort` from host composition. Only the host constructs `EmbeddedRecords`, with a dedicated service actor and tenant allowlist. Writes require an idempotency key and use the shared operation receipts. No gRPC or service is generated.\n"
        )
    } else {
        String::new()
    };
    let readme = format!(
        r#"# {package}

{}

## Purpose
Own tenant-scoped {entity} records with localized titles.

## Entry points
- `{module}` registers the schema migration.
- `{name}Service` creates records, reads localized titles and saves explicit locale copies.
{embedded_port}
## Documentation
- [Owner contract](./CRATE_API.md)
- [Architecture](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
"#,
        options.description
    );
    let docs = format!(
        r#"# {name} owner architecture

## Purpose
Keep the locale-neutral owner identity and localized titles in separate tenant-scoped tables.

## Responsibility Zone
- `src/domain/` validates locale, title and revision.
- `src/entities/` and `src/migrations/` own schema and relations.
- `src/services/record/` owns the transaction, typed access checks and private repository.

## Integration
Compose the service with its platform permission resource. The caller supplies the resolved tenant and principal. See the [capability integration guide](../../../../docs/backend/module-backend-implementation.md#connecting-platform-capabilities) when a consumer requires an additional adapter.
{index}
{admin}

## Verification
Run `cargo test -p {package} --test record`.

## Related Documentation
See the [owner plan](./implementation-plan.md).
"#
    );
    let plan = format!(
        r#"# {package} implementation plan

## Current state
The embedded localized record service and its schema are implemented.
{publication}

## FFA/FBA status

- FFA status: `not_started`
- FBA status: `{fba_status}`
- Evidence: {fba_evidence}
- Last verified at (UTC): not verified
- Owner: {slug} module owner.

## Release and Data Rollback Readiness

- Runtime kind: Optional
- Rollback unit: Component
- Data boundary owner: `{slug}`
- Native migrations: owner record and translation tables
- Supported migration policy: additive baseline, production execution unverified
- Predecessor standby strategy: none
- Rollback eligibility: `DeniedMaintenanceOnly`
- Recovery invariants: revision and locale copy commit in one owner transaction.

## Verification

- `cargo xtask module lint {slug}`
- `cargo xtask module validate {slug}`
- `cargo test -p {package} --lib --test record`
"#
    );
    let api = format!(
        r#"# {package} / CRATE_API

## Embedded owner service
`{name}Service` requires a typed platform permission resource. Operations accept a trusted tenant and security context.
{embedded_port}
## Platform Capability Bindings
The service uses the platform's typed permissions, locale policy and migration composition.

## Domain Collaborations
Platform identity owns tenants. The module owns the records and their translations.

## Minimum Contract Set

### Input DTOs/Commands
`Save{name}Title` carries an explicit write locale and title. Use `create` for a new record, `save_title` with the predecessor revision to edit a locale, and `get` to resolve a requested locale.

### Domain Invariants
The base row is locale-neutral. The owner reports requested, effective and available locales. Fallback applies to reads. The record and its locale copy commit together.

### Events / Outbox Side Effects
Create and edit commit the owner record and translation in one transaction. {publication}

### Errors / Failure Codes
`RecordError` distinguishes denial, invalid input, missing records or translations, revision conflicts and storage failures.
"#
    );
    (readme, docs, plan, api)
}

#[cfg(test)]
mod migration_prefix_tests {
    use super::*;

    #[test]
    fn scaffold_appends_even_when_latest_migration_is_ahead_of_the_clock() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let later = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        assert_eq!(
            next_migration_prefix(today, None).unwrap(),
            "m20261202_000001"
        );
        assert_eq!(
            next_migration_prefix(today, Some((later, 242))).unwrap(),
            "m20261203_000243"
        );
        assert_eq!(
            next_migration_prefix(today, Some((later, 999_999))).unwrap(),
            "m20261204_000001"
        );
    }
}

pub(super) fn flex_documentation(
    options: &ScaffoldOptions,
    entity: &str,
    module: &str,
) -> (String, String, String, String) {
    let name = crate::manifest_validation::to_pascal_case(entity);
    let package = options.crate_name();
    let donor = format!("{}.{}", options.slug, entity);
    let resource = options.flex_resource.as_deref().unwrap_or_default();
    let readme = format!(
        "# {package}\n\n{}\n\n## Purpose\nOwn tenant-scoped {entity} records and their Flex lifecycle.\n\n## Entry points\n- `{module}` declares the native donor `{donor}`.\n- `{name}Service::from_host` requires the selected admission and storage contracts.\n\n## Known Limitations / Pending Implementation\nHeadless native owner only; no standalone, generic values GraphQL or Translation progress target is generated.\n\n## Documentation\n- [Owner contract](./CRATE_API.md)\n- [Architecture](./docs/README.md)\n- [Implementation plan](./docs/implementation-plan.md)\n",
        options.description
    );
    let docs = format!(
        "# {name} owner architecture\n\n## Purpose\nOwn record identity and localized titles; Flex owns shared/localized extension storage.\n\n## Integration\nRegister `{donor}` in the selected owner hook. Require Flex and selected native transaction admission, then acquire the schema fence before the owner row when patching fields. Check `Resource::{resource}` and exact tenant, locale, revision and returned proof. Never construct a local Flex owner or call GraphQL from a backend. Follow the [uniform Flex donor standard](../../flex/docs/README.md#uniform-attached-donor-standard).\n\n## Verification\nRun `cargo test -p {package} --test record`. Run the ignored PostgreSQL scenario with an empty disposable database.\n"
    );
    let plan = format!(
        "# {package} implementation plan\n\n## Current state\nOptional registered native Flex donor with localized record and transactional value lifecycle.\n\n## FFA/FBA status\n- FFA status: `not_started` (headless).\n- FBA status: `in_progress` (consumes selected Flex contracts; no independent exported RecordPort).\n- Last verified at (UTC): not verified\n- Evidence: generated SQLite/PostgreSQL scenario; run against actual selected host before deployment.\n\n## Release and Data Rollback Readiness\n- Runtime kind: Optional\n- Rollback unit: Component\n- Data boundary owner: `{}`\n- Native migrations: owner record and title translations\n- Supported migration policy: additive baseline, production execution unverified\n- Predecessor standby strategy: none\n- Rollback eligibility: `DeniedMaintenanceOnly`\n- Recovery invariants: custom values, owner revision and deletion tombstone commit together.\n\n## Remaining\n- Actual mounted generic values GraphQL, Translation progress target and standalone profile are not generated.\n- Verify selected host and locale lifecycle acceptance, including disabled module retention.\n",
        options.slug
    );
    let api = format!(
        "# {package} / CRATE_API\n\n## Embedded owner service\n`{name}Service::from_host` requires selected Flex admission and storage.\n\n## Platform Capability Bindings\n`flex-ports` only in normal dependencies. `flex` is a required selected runtime module for this opt-in donor.\n\n## Domain Collaborations\nOnly Flex stores shared and localized custom values. Tenant admission and schema fence remain selected owner contracts.\n\n## Minimum Contract Set\n\n### Input DTOs/Commands\n`create` uses a caller-selected stable UUID; repeated create cannot allocate a second aggregate with that identity. `get`, `save_title` with optional atomic field patch, `save_fields`, `clear_fields` and `delete` require a trusted direct-user PortContext. Writes use exact expected owner revision; revision CAS is not a durable command receipt.\n\n### Domain Invariants\nNon-nil exact tenant/record, enabled exact locale, tenant-wide owner permission, selected provider proof and one atomic transaction.\n\n### Events / Outbox Side Effects\nFlex owns schema events and attached Translation deletion tombstone; this native headless owner has no publication/index side effects.\n\n### Errors / Failure Codes\n`RecordError` includes typed Flex port failures, denial, conflict, missing identity and database failures.\n"
    );
    (readme, docs, plan, api)
}

fn draft_directional_evidence(with_rest: bool) -> String {
    let mut cases: Vec<(&str, &[&str])> = vec![(
        "graphql::admin_graphql_uses_the_tenant_settings_and_owner_commands",
        &["graphql"],
    )];
    if with_rest {
        cases.extend([
            ("graphql::rest::rest_contract", &["rest"][..]),
            (
                "graphql::rest::draft_parity",
                &["rest", "graphql", "wire-comparison"],
            ),
            ("graphql::rest::rest_to_graphql", &["rest-to-graphql"]),
            ("graphql::rest::graphql_to_rest", &["graphql-to-rest"]),
            (
                "graphql::rest::postgres_draft_parity",
                &[
                    "rest",
                    "graphql",
                    "wire-comparison",
                    "rest-to-graphql",
                    "graphql-to-rest",
                    "cross-comparison",
                ],
            ),
        ]);
    }
    let mut table =
        String::from("\n[package.metadata.rustok.api-tests.draft.directional-evidence]\n");
    for (case, directions) in cases {
        table.push_str(&format!("{case:?} = [\n"));
        let mut fact = |direction: &str, phase: &str, measure: &str, expected: u64| {
            table.push_str(&format!("    {{ direction = {direction:?}, phase = {phase:?}, measure = {measure:?}, expected = {expected} }},\n"));
        };
        for direction in directions {
            if direction.ends_with("-comparison") {
                fact(direction, "compare", "projection-match", 1);
            } else {
                for (phase, count) in [("before-create", 0), ("after-create", 1), ("read-back", 1)]
                {
                    for (measure, expected) in
                        [("rows", count), ("translations", count), ("events", 0)]
                    {
                        fact(direction, phase, measure, expected);
                    }
                    if phase != "before-create" {
                        fact(direction, phase, "projection-match", 1);
                    }
                }
            }
        }
        table.push_str("]\n");
    }
    table
}

pub(super) fn api_tests(options: &ScaffoldOptions) -> String {
    if !options.has_graphql() {
        return String::new();
    }
    let slug = &options.slug;
    let (target, case, providers, module_schema) = if options.has_fba_public_graphql() {
        (
            "fba_public_graphql",
            "generated_fba_public_graphql_contract",
            "embedded-record-port",
            "",
        )
    } else {
        (
            "record",
            "graphql::public_graphql_requires_active_channel_and_effective_policy",
            "embedded-record-reader",
            ", \"modules\"",
        )
    };
    let public = format!(
        r#"
[package.metadata.rustok.api-tests.public_record]
target = "{target}"
features = ["graphql"]
migration-owners = ["{slug}"{module_schema}]
foundation-migrations = ["rustok-migrations::identity", "rustok-outbox-storage::SysEventsMigration"]
providers = ["{providers}", "fixture-channel", "fixture-effective-policy"]
audience = "storefront"
authority = "tenant, active channel and admitted locale"
exclusions = ["No REST storefront operation", "No UI host or remote process"]
write = false
cases = {{ graphql = "{case}" }}
"#
    );
    if options.admin_resource.is_none() {
        return public;
    }
    if options.has_fba_admin() {
        return format!(
            r#"{public}
[package.metadata.rustok.api-tests.draft]
target = "fba_graphql"
features = ["graphql"]
migration-owners = ["{slug}"]
foundation-migrations = ["rustok-migrations::identity", "rustok-outbox-storage::SysEventsMigration"]
providers = ["embedded-record-port", "transactional-outbox"]
audience = "admin"
authority = "authenticated tenant and permission snapshot"
exclusions = ["REST inapplicable to the generated port", "No remote process or login"]
write = true
cases = {{ graphql = "generated_fba_admin_graphql_receipts" }}
"#
        );
    }
    let (features, exclusions, cases) = if options.with_rest {
        (
            r#""graphql", "rest""#,
            "no replay key, no list HTTP contract",
            r#"
rest = "graphql::rest::rest_contract"
parity = "graphql::rest::draft_parity"
rest-to-graphql = "graphql::rest::rest_to_graphql"
graphql-to-rest = "graphql::rest::graphql_to_rest""#,
        )
    } else {
        (
            r#""graphql""#,
            "REST inapplicable, no HTTP integration selected",
            "",
        )
    };
    let directional_evidence = draft_directional_evidence(options.with_rest);
    let database_binding = if options.with_rest {
        "database = \"graphql::rest::postgres_draft_parity\"\ndatabase-check = \"parity\"\n"
    } else {
        ""
    };
    let database_fixture = if options.with_rest {
        let env_slug = slug.to_ascii_uppercase().replace('-', "_");
        format!(
            r#"
[package.metadata.rustok.database-cases."graphql::rest::postgres_draft_parity"]
test-target = "record"
owner-url-env = "RUSTOK_{env_slug}_TEST_POSTGRES_URL"
features = ["graphql", "rest"]
foundation-migrations = ["rustok-migrations::identity", "rustok-outbox-storage::SysEventsMigration"]
fixture-providers = ["database-settings", "transactional-outbox", "tenant-module-policy"]
supervisor = "rustok-test-utils::postgres_fixture"

[package.metadata.rustok.database-cases."graphql::rest::postgres_draft_parity".migration-selections]
"{slug}" = ["all"]
modules = [
    "m20250101_000060_create_tenant_modules",
    "m20261127_000105_static_intent_authority_generation",
    "m20261225_000354_native_module_grants",
]
"#
        )
    } else {
        String::new()
    };
    format!(
        r#"{public}
[package.metadata.rustok.api-tests.draft]
target = "record"
features = [{features}]
migration-owners = ["{slug}", "modules"]
foundation-migrations = ["rustok-migrations::identity", "rustok-outbox-storage::SysEventsMigration"]
providers = ["database-settings", "transactional-outbox", "tenant-module-policy"]
audience = "admin"
authority = "authenticated tenant and permission snapshot"
exclusions = ["{exclusions}", "no login, UI host, broker or remote process"]
write = true
{database_binding}
[package.metadata.rustok.api-tests.draft.cases]
graphql = "graphql::admin_graphql_uses_the_tenant_settings_and_owner_commands"{cases}
{directional_evidence}
{database_fixture}
"#
    )
}
