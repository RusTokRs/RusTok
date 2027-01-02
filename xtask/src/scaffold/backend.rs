use super::options::ScaffoldOptions;
use std::path::PathBuf;

/// Render an intentionally minimal native runtime module. There is no generic
/// business entity, CRUD contract or persistence schema that can be generated
/// correctly from a slug alone.
pub(crate) fn render_backend(
    opts: &ScaffoldOptions,
    pascal: &str,
    migration_prefix: Option<&str>,
) -> Vec<(PathBuf, String)> {
    let slug = &opts.slug;
    let crate_name = opts.crate_name();
    let title = &opts.title;
    let description = &opts.description;
    let title_toml = toml::Value::String(title.clone()).to_string();
    let description_toml = toml::Value::String(description.clone()).to_string();
    let category_toml = toml::Value::String(opts.category.clone()).to_string();
    let title_rust = format!("{title:?}");
    let description_rust = format!("{description:?}");
    let module_type = format!("{pascal}Module");
    let entity = opts.entity.as_deref();
    let embedded_projections = opts.has_embedded_projections();
    let fba_dependency = opts.fba_resource.as_ref().map_or_else(String::new, |_| {
        let events = if opts.local_records { "" } else { "rustok-events.workspace = true\n" };
        let transport = if opts.has_fba_service() {
            "tonic = { workspace = true, optional = true, features = [\"tls-ring\"] }\nrustls = { workspace = true, optional = true }\n"
        } else {
            ""
        };
        format!("{crate_name}-ports = {{ path = \"ports\" }}\n{events}serde_json.workspace = true\ntokio.workspace = true\nrustok-outbox-storage.workspace = true\n{transport}")
    });
    let flex_dependency = if opts.flex_resource.is_some() {
        "flex-ports.workspace = true\nserde_json.workspace = true\ntokio.workspace = true\n"
    } else {
        ""
    };
    let fba_metadata = if opts.has_fba_service() {
        "autobins = false\n"
    } else {
        ""
    };
    let public_api_target = if opts.has_fba_public_graphql() {
        "\n[[test]]\nname = \"fba_public_graphql\"\npath = \"tests/fba_public_graphql.rs\"\nrequired-features = [\"graphql\"]\n"
    } else {
        ""
    };
    let fba_api_target = if opts.has_fba_admin() {
        "\n[[test]]\nname = \"fba_graphql\"\npath = \"tests/fba_graphql.rs\"\nrequired-features = [\"graphql\"]\n"
    } else {
        ""
    };
    let fba_service = if opts.has_fba_service() {
        format!(
            "\nservice = [\"dep:tonic\", \"dep:rustls\", \"{crate_name}-ports/grpc-server\"]\ngrpc-client = [\"{crate_name}-ports/grpc-client\"]\n\n[[bin]]\nname = \"{crate_name}-service\"\npath = \"src/bin/service.rs\"\nrequired-features = [\"service\"]\n\n[[test]]\nname = \"fba\"\npath = \"tests/fba.rs\"\nrequired-features = [\"service\", \"grpc-client\"]\n\n[[test]]\nname = \"remote_record_port\"\npath = \"tests/remote_record_port.rs\"\nrequired-features = [\"service\", \"grpc-client\"]\n\n[[test]]\nname = \"remote_record_tls\"\npath = \"tests/remote_record_tls.rs\"\nrequired-features = [\"service\", \"grpc-client\"]\n{fba_api_target}{public_api_target}"
        )
    } else {
        String::new()
    };
    let storage_dependencies = if entity.is_some() && !embedded_projections {
        let api = if opts.flex_resource.is_some() {
            "rustok-api = { workspace = true, features = [\"runtime\"] }"
        } else if opts.has_publication() {
            "rustok-api = { workspace = true, features = [\"runtime\"] }\ntracing.workspace = true"
        } else {
            "rustok-api.workspace = true"
        };
        let admin_api_test = if opts.has_fba_admin() {
            "rustok-core = { workspace = true, features = [\"server\"] }\n"
        } else {
            ""
        };
        let public_api_test = if opts.has_fba_public_graphql() {
            "rustok-channel-ports.workspace = true\nserde.workspace = true\n"
        } else {
            ""
        };
        let relay_test = if opts.flex_resource.is_some() {
            "flex = { workspace = true, features = [\"attached\"] }\nrustok-outbox-storage.workspace = true\n"
        } else if opts.local_records {
            if opts.fba_embedded || opts.has_fba_service() {
                "rustok-test-utils.workspace = true\n"
            } else {
                ""
            }
        } else {
            "rustok-outbox.workspace = true\nrustok-test-utils.workspace = true\n"
        };
        let tls_fixture = if opts.has_fba_service() {
            "tempfile.workspace = true\n"
        } else {
            ""
        };
        format!(
            "chrono.workspace = true\n{api}\nsea-orm.workspace = true\nthiserror.workspace = true\nuuid.workspace = true\n\n[dev-dependencies]\nrustok-migrations.workspace = true\ntokio.workspace = true\n{relay_test}{admin_api_test}{public_api_test}{tls_fixture}"
        )
    } else if entity.is_some() {
        "chrono.workspace = true\nrustok-api = { workspace = true, features = [\"runtime\"] }\nrustok-cache-ports.workspace = true\nrustok-events.workspace = true\nrustok-search-ports = { workspace = true, features = [\"public-query\"] }\nrustok-search-embedded.workspace = true\nsea-orm.workspace = true\nserde.workspace = true\nserde_json.workspace = true\nthiserror.workspace = true\ntracing.workspace = true\nuuid.workspace = true\n\n[dev-dependencies]\nrustok-cache.workspace = true\nrustok-channel-ports.workspace = true\nrustok-migrations.workspace = true\nrustok-modules.workspace = true\nrustok-outbox-storage.workspace = true\nrustok-search.workspace = true\nrustok-settings.workspace = true\nrustok-test-utils.workspace = true\ntokio.workspace = true\ntoml.workspace = true\n".to_owned()
    } else {
        String::new()
    };
    let (graphql_dependency, graphql_feature) = if opts.has_record_graphql() {
        (
            "async-graphql = { workspace = true, optional = true }\nrustok-channel-ports = { workspace = true, optional = true }\nrustok-index-ports = { workspace = true, optional = true }\ntokio = { workspace = true, optional = true }\n",
            if opts.admin_resource.is_some() {
                "admin = [\"rustok-api/server\"]\nstorefront = [\"rustok-api/server\", \"dep:rustok-channel-ports\", \"dep:rustok-index-ports\", \"dep:tokio\"]\ngraphql = [\"dep:async-graphql\", \"storefront\", \"admin\"]\n"
            } else {
                "storefront = [\"rustok-api/server\", \"dep:rustok-channel-ports\", \"dep:rustok-index-ports\", \"dep:tokio\"]\ngraphql = [\"dep:async-graphql\", \"storefront\"]\n"
            },
        )
    } else if opts.has_fba_public_graphql() {
        (
            "async-graphql = { workspace = true, optional = true }\n",
            if opts.has_fba_admin() {
                "storefront = [\"rustok-api/server\"]\nadmin = [\"rustok-api/server\"]\ngraphql = [\"dep:async-graphql\", \"storefront\", \"admin\"]\n"
            } else {
                "storefront = [\"rustok-api/server\"]\ngraphql = [\"dep:async-graphql\", \"storefront\"]\n"
            },
        )
    } else {
        ("", "")
    };
    let ui_requested = opts.ui != super::options::ScaffoldUi::None;
    let ui_classification = match (opts.mounts_record_admin(), opts.mounts_record_storefront()) {
        (true, true) => "dual_surface",
        (true, false) => "admin_only",
        (false, true) => "storefront_only",
        (false, false) if ui_requested => "future_ui",
        (false, false) => "no_ui",
    };
    let recommended_admin_surfaces = if opts.mounts_record_admin() {
        r#"["leptos-admin", "next-admin"]"#
    } else {
        "[]"
    };
    let ui_summary = match (opts.ui, opts.has_record_admin()) {
        (super::options::ScaffoldUi::None, _) => "No UI packages requested.",
        (super::options::ScaffoldUi::Admin, true) => {
            "Leptos and Next Admin register a record table, localized editor and settings. Runtime parity requires operator verification."
        }
        (super::options::ScaffoldUi::Dual, true) => {
            "Leptos and Next.js register the admin workspace and the public record listing, search and detail."
        }
        (super::options::ScaffoldUi::Storefront, _) if opts.mounts_record_storefront() => {
            "Leptos and Next.js register public record listing, search and detail."
        }
        (super::options::ScaffoldUi::Admin, false) => {
            "Draft Leptos admin crate created but NOT mounted in the host."
        }
        (super::options::ScaffoldUi::Storefront, _) => {
            "Draft Leptos storefront crate created but NOT mounted in the host."
        }
        (super::options::ScaffoldUi::Dual, false) => {
            "Draft Leptos admin and storefront crates created but NOT mounted in hosts."
        }
    };
    let ui_readiness = if opts.mounts_record_admin() || opts.mounts_record_storefront() {
        "wired FFA packages; verify the selected host routes on an enabled tenant"
    } else if ui_requested {
        "draft FFA packages, not_started; no live host route or owner operations"
    } else {
        "not applicable; no UI packages or live UI routes"
    };
    let ui_work_phases = if ui_requested {
        "- [ ] Implement owner-specific native/GraphQL transports and mount Leptos UI after real operations.\n- [ ] Implement and verify the independent classic Next.js client before publishing a live UI surface."
    } else {
        "- [ ] Preserve the headless contract; add UI only if a real owner API and new product scope justify it."
    };

    let (rest_deps, rest_feature, rest_manifest, rest_module) = if opts.with_rest {
        (
            "axum = { workspace = true, optional = true }\nrustok-web = { workspace = true, optional = true }\n",
            "rest = [\"dep:axum\", \"dep:rustok-web\", \"admin\"]\n",
            "\n[provides.http]\naxum_router = \"controllers::axum_router\"\n",
            "#[cfg(feature = \"rest\")]\npub mod controllers;\n",
        )
    } else {
        ("", "", "", "")
    };
    let storage_dependencies = if opts.with_rest {
        storage_dependencies.replace("rustok-test-utils.workspace = true",
            "rustok-test-utils = { workspace = true, features = [\"axum\"] }\ntower = { workspace = true, features = [\"util\"] }")
    } else {
        storage_dependencies
    };
    let api_tests = super::persistence::api_tests(opts);
    let cargo = format!(
        r#"[package]
name = "{crate_name}"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
description = {description_toml}
repository.workspace = true
readme = "README.md"
{fba_metadata}
[lints]
workspace = true

[package.metadata.docs.rs]
all-features = true
rustdoc-args = ["--cfg", "docsrs"]

[dependencies]
async-trait.workspace = true
rustok-core.workspace = true
sea-orm-migration.workspace = true
{rest_deps}{graphql_dependency}{fba_dependency}{flex_dependency}{storage_dependencies}
[features]
default = []
{rest_feature}{graphql_feature}{fba_service}{api_tests}"#
    );

    let record_settings = if opts.has_publication() {
        super::persistence::record_settings_manifest(embedded_projections)
    } else {
        String::new()
    };
    let admin_manifest = if opts.mounts_record_admin() {
        let route = opts.kebab_name();
        let mut admin = format!(
            r#"
[provides.admin_ui]
leptos_crate = "{crate_name}-admin"
next_package = "@rustok/{route}-admin"
route_segment = "{route}"
nav_label = {title_toml}
protected_document_subpath = "records"

[provides.admin_ui.i18n]
default_locale = "en"
supported_locales = ["en", "ru"]
leptos_locales_path = "admin/locales"

# To add a sidebar page, mount the subpath in both admin clients and add the
# navigation key to both Fluent catalogs. Keep route segments in kebab-case.
# [[provides.admin_ui.child_pages]]
# subpath = "review"
# title = "Review"
# nav_label = "Review"
# nav_label_key = "review-heading"
"#
        );
        for (subpath, title, label_key) in super::ui::ADMIN_PAGES {
            admin.push_str(&format!(
                "\n[[provides.admin_ui.child_pages]]\nsubpath = {subpath:?}\ntitle = {title:?}\nnav_label = {title:?}\nnav_label_key = {label_key:?}\n"
            ));
        }
        admin
    } else {
        String::new()
    };
    let storefront_manifest = if opts.mounts_record_storefront() {
        let route = opts.kebab_name();
        format!(
            "\n[provides.storefront_ui]\nleptos_crate = \"{crate_name}-storefront\"\nnext_package = \"@rustok/{route}-frontend\"\nroute_segment = \"{route}\"\npage_title = {title_toml}\n\n[[provides.storefront_ui.components]]\nid = \"{route}-public-records-link\"\ncomponent = \"StorefrontLink\"\nslot = \"home_after_catalog\"\n\n[provides.storefront_ui.i18n]\ndefault_locale = \"en\"\nsupported_locales = [\"en\", \"ru\"]\nleptos_locales_path = \"storefront/locales\"\n"
        )
    } else {
        String::new()
    };
    let graphql_manifest = if opts.has_graphql() {
        let mutation = if opts.admin_resource.is_some() {
            format!("mutation = \"graphql::{pascal}AdminMutation\"\n")
        } else {
            String::new()
        };
        format!(
            "\n[provides.graphql]\nquery = \"graphql::{pascal}Query\"\n{mutation}runtime_data_factory = \"graphql::attach_schema_data\"\n"
        )
    } else {
        String::new()
    };
    let dependency_body = if opts.flex_resource.is_some() {
        "&[\"flex\"]"
    } else {
        "// Declare required runtime modules when an owner operation consumes\n        // them. See docs/README.md for provider wiring and verification.\n        &[]"
    };
    let dependency_assertion = if opts.flex_resource.is_some() {
        "assert_eq!(module.dependencies(), &[\"flex\"]);"
    } else {
        "assert!(module.dependencies().is_empty());"
    };
    let flex_manifest = if opts.flex_resource.is_some() {
        "\n[dependencies]\nflex = { version_req = \">=0.1.0\" }\n"
    } else {
        ""
    };
    let manifest = format!(
        r#"[module]
slug = "{slug}"
name = {title_toml}
version = "0.1.0"
description = {description_toml}
ownership = "first_party"
trust_level = "private"
ui_classification = "{ui_classification}"
recommended_admin_surfaces = {recommended_admin_surfaces}

[marketplace]
category = {category_toml}
tags = ["{slug}"]

[crate]
entry_type = "{module_type}"
{flex_manifest}{record_settings}{graphql_manifest}{rest_manifest}{admin_manifest}{storefront_manifest}"#
    );

    let purpose = format!(
        "Native runtime module identity for {title}. No domain capability has been implemented yet."
    );
    let interactions = "- Platform runtime discovery only. No external capability or module dependency is required.";
    let implementation_work = "- [ ] Specify domain rules, owner service/DTO commands and typed context/errors.\n- [ ] Design real persistence and migrations if required.";
    let readme = format!(
        r#"# {crate_name}

{description}

## Purpose
{purpose}

## Responsibilities
- Own the module identity and its future domain contract.
- Keep domain, persistence and transport implementation absent until an owner
  operation and its invariants have been specified.

## Entry points
- `{module_type}` implements `RusToKModule` and `MigrationSource`.
- No services, persistence tables, business GraphQL/HTTP endpoints or event producers are declared.
- {ui_summary} No `[provides.*_ui]` live surface is declared.

## Interactions
{interactions}

## Known Limitations / Pending Implementation
- There are no domain commands, durable persistence, migrations or business transports yet.
- No live UI route is declared; any requested UI development package is unmounted.
- Compilation, runtime composition and FBA/FFA readiness require separate evidence.
- Track owner operations and verification in [the implementation plan](./docs/implementation-plan.md).

## Verification
- `cargo xtask module lint {slug}`
- `cargo xtask module validate {slug}`
- `cargo check -p {crate_name}`
- `cargo test -p {crate_name} --lib`

## Documentation
- [Owner contract](./CRATE_API.md)
- [Architecture](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
"#
    );

    let docs = format!(
        r#"# {title} native module

## Purpose
Define the native runtime identity of the {slug} module.

## Responsibility Zone
Only `src/module.rs` composes the module registration metadata.
Domain state, application services and storage have not been defined.

## Integration
The module can be registered by the platform runtime; it contributes no
business transport, active UI routes, migrations, outbox producers or external capability adapters.
{ui_summary}

### Connecting a capability

Start in the owner command or query. When it needs a platform capability:

1. Use the [platform integration guide](../../../../docs/backend/module-backend-implementation.md#connecting-platform-capabilities)
   to select the canonical library, owner contract and file. It covers cache,
   RBAC, relational Index, Search, Media, outbox, i18n, Flex and Page Builder / Fly.
   For optional custom fields follow the [uniform Flex donor standard](../../flex/docs/README.md#uniform-attached-donor-standard).
   Do not create per-module definition CRUD or register an entity that has no
   actual custom-field consumer; backend access is through selected Flex FBA
   contracts, never GraphQL.
2. Keep pure invariants in `src/domain/` and the use case in `src/services/`.
   Put any required provider adapter in `src/integrations/<provider>.rs` and its
   module-local registration in `src/module.rs`. Update `Cargo.toml`,
   `rustok-module.toml` and the selected runtime composition when required by
   that contract.
3. Document the operation, typed context, authority, transaction boundary and
   failure behavior in [the implementation plan](./implementation-plan.md).
   Keep a short source comment where the binding or ordering needs explanation.
4. Verify the owner operation through the selected provider and exercise the
   relevant denial, rollback, invalidation or retry paths. Retain exact commands
   and results for the applicable reference gates.

## Verification
- `cargo xtask module lint {slug}` — static source architecture
- `cargo xtask module validate {slug}` — publish metadata and composition
- `cargo check -p {crate_name}` and `cargo test -p {crate_name} --lib` — Rust evidence

## Related Documentation
- [Owner implementation plan](./implementation-plan.md)
- [Backend contract](../../../../docs/backend/module-backend-implementation.md)
"#
    );

    let plan = format!(
        r#"# {title} implementation plan

## Scope
Establish native ownership before implementing a business capability.

## Current state
- Runtime identity: scaffolded, not independently verified
- Domain operations: not_started
- Data schema and persistence: not_started
- UI surfaces: {ui_summary}
- UI readiness: {ui_readiness}
- No business functionality or runtime transport parity is claimed.

## FFA/FBA status

- FFA status: `not_started`
- FBA status: `not_started`
- Evidence: {ui_summary} No owner operations, native/GraphQL parity or live client parity are verified.
- Last verified at (UTC): not verified; record scoped execution evidence before promotion.
- Owner: {slug} module owner.

### FBA owner ports and deployment

Use the [canonical FBA layout](../../../../docs/backend/module-backend-implementation.md#remote-fba-module-layout)
for each published owner contract. Put real ports and their DTOs in
`ports/` (`{crate_name}-ports`). The owner implements the same ports in-process
and through optional gRPC adapters. Put standalone composition in the root
`src/bin/service.rs` binary behind the `service` feature.

Choose providers in the host and keep data ownership and transactions in the
owner. Configuration, schemas and policies stay with their defining owners;
values attached to this owner's records stay in this owner's transactions.
Apply the same layout when converting an existing owner. Run
`cargo xtask module lint {slug} --fba` after publishing the ports package and
verify both execution profiles before promoting readiness.

## Release and Data Rollback Readiness

- Runtime kind: Optional
- Rollback unit: Component
- Data boundary owner: `data boundary: none`
- Native migrations: none
- Supported migration policy: none
- Predecessor standby strategy: none
- Rollback eligibility: `DeniedMaintenanceOnly`
- Recovery invariants: no persistent state or mutation path exists; release execution,
  predecessor retention and rollback are unverified. Specify epoch/idempotency
  invariants when owner operations are implemented.

## Local work phases
- [x] Define native module runtime metadata and contract tests.
{implementation_work}
{ui_work_phases}
- [ ] Verify runtime, FBA/FFA evidence, registration and release readiness.

## Reference verification

Use the [integration steps](./README.md#connecting-a-capability) to record
how each implemented owner operation binds to a platform capability.

Use the [file placement rules](../../../../docs/backend/module-backend-implementation.md#file-placement-for-reference-capabilities)
and the [storage and Page Builder reference variants](../../../../docs/backend/module-backend-implementation.md#storage-and-page-builder-reference-variants)
to select paths for each implemented capability.

Use the [applicable reference evidence matrix](../../../../docs/backend/module-backend-verification.md#applicable-reference-evidence)
to record scenario names, exact commands, revision, build/database profile,
prerequisites and results in this plan as owner operations are implemented.
Record an owner-contract reason for each inapplicable family; missing execution
infrastructure leaves applicable evidence pending. Test counts and static guards
alone do not establish behavioral coverage.

If persistence is introduced, verify the same owner invariants on PostgreSQL
and SQLite within their supported profiles through real migrations. PostgreSQL
is the production profile; SQLite is local/demo/test. Database generation is not
provided by this identity scaffold.

Reuse the canonical backend, FFA/UI and i18n libraries for implemented consumers;
do not add unused layers or dependencies to fill the reference checklist.

## Verification
- `cargo xtask module lint {slug}`
- `cargo xtask module validate {slug}`
- `cargo check -p {crate_name}`
- `cargo test -p {crate_name} --lib`

## Change rules
Synchronize implementation, manifest, local contracts and central registry.
Do not promote FBA/FFA readiness without executable evidence.
"#
    );

    let api = format!(
        r#"# {crate_name} / CRATE_API

## Role
Native runtime owner identity for {title}. No business API is published yet.

## Public surface
- `{module_type}`: module metadata and runtime registration.
- `src/lib.rs` is a thin facade. There are no public persistence entities.

## Primary entry points
- `{module_type}` from `src/module.rs`.

## Platform Capability Bindings
- Runtime module registration through `RusToKModule`.
- `MigrationSource` returns no migrations because no owner schema exists.

## Domain Collaborations
- None. External capabilities are not declared speculatively.

## Minimum Contract Set

### Input DTOs/Commands
- Not implemented. No create/update/delete commands are advertised.

### Domain Invariants
- Not implemented until the business aggregate is specified.

### Events / Outbox Side Effects
- None. There are no state-changing operations.

### Errors / Failure Codes
- No business error contract exists yet. No transport is exposed.
"#
    );

    let (lib_summary, modules, service_exports, migration_body, migration_assertion) = match entity
    {
        Some(entity) => {
            let name = crate::manifest_validation::to_pascal_case(entity);
            let exports = if opts.has_publication() {
                format!("List{name}Records, {name}Page, {name}View, RecordOrder, RecordPublication, Save{name}Title")
            } else {
                format!("{name}View, Save{name}Title")
            };
            let (integrations, outbox_dependency) = if !embedded_projections {
                (
                    "",
                    if opts.fba_resource.is_some() { ", \"m20260211_000002_create_sys_events\"" } else { "" },
                )
            } else {
                (
                    "mod integrations;\n",
                    ", \"m20260211_000002_create_sys_events\"",
                )
            };
            (
                "//! The owner service exposes a tenant-scoped localized record.",
                format!("mod domain;\nmod dto;\nmod entities;\nmod error;\n{integrations}mod migrations;\nmod services;\n"),
                format!("pub use dto::{{{exports}}};\npub use error::RecordError;\npub use services::{name}Service;\n"),
                format!(
                    r#"vec![Box::new(crate::migrations::Migration)]
    }}

    fn migration_dependencies(&self) -> Vec<rustok_core::MigrationDependencyDescriptor> {{
        vec![rustok_core::MigrationDependencyDescriptor::new(
            crate::migrations::ID,
            vec!["m20250101_000001_create_tenants"{outbox_dependency}],
        )]
"#
                ),
                "assert_eq!(module.migrations().len(), 1);",
            )
        }
        None => (
            "//! Business API and persistence are intentionally absent until specified.",
            String::new(),
            String::new(),
            "// Export real owner migrations from src/migrations/mod.rs once the\n        // schema and its ordering and safety contracts have been defined.\n        Vec::new()\n".to_owned(),
            "assert!(module.migrations().is_empty());",
        ),
    };
    let flex_export = if opts.flex_resource.is_some() {
        "pub use services::{FlexRecordSnapshot, FLEX_ENTITY_TYPE};\n"
    } else {
        ""
    };
    let port_export = if opts.has_fba_service() {
        "pub use services::EmbeddedRecords;\n#[cfg(feature = \"grpc-client\")]\npub use services::RecordDeployment;\n"
    } else if opts.fba_embedded {
        "pub use services::EmbeddedRecords;\n"
    } else {
        ""
    };
    let graphql_module = if opts.has_graphql() {
        let admin = if opts.has_fba_admin() {
            "#[cfg(feature = \"admin\")]\npub use services::admin_gateway as admin;\n\n"
        } else if opts.admin_resource.is_some() {
            "#[cfg(feature = \"admin\")]\npub use services::{admin_record_revision, admin_record_security};\n\n"
        } else {
            ""
        };
        let search_transport = if opts.has_embedded_projections() {
            "#[cfg(feature = \"storefront\")]\npub use rustok_search_ports::public_query::StorefrontSearchTransport;\n"
        } else {
            ""
        };
        format!(
            "{admin}#[cfg(feature = \"storefront\")]\npub use services::{{PublicRecord, PublicRecordPage, PublicRecordReader}};\n{search_transport}\n#[cfg(feature = \"graphql\")]\npub mod graphql;\n\n"
        )
    } else {
        String::new()
    };
    let lib = format!(
        r#"//! Native runtime module for {title}.
//!
{lib_summary}

#![doc = include_str!("../CRATE_API.md")]

{modules}{rest_module}mod module;

{service_exports}{flex_export}{port_export}{graphql_module}pub use module::{module_type};

#[cfg(test)]
mod tests;
"#
    );

    let flex_registration;
    let register_search = if let Some(resource) = &opts.flex_resource {
        flex_registration = format!(
            r#"
    fn register_runtime_extensions(
        &self,
        extensions: &mut rustok_core::ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {{
        let owner = extensions.registering_module_slug().ok_or_else(|| rustok_core::Error::Validation("Flex donor registration requires selected owner".into()))?;
        extensions.get_or_insert_with(flex_ports::FlexDonorRegistry::default)
            .register(owner, crate::FLEX_ENTITY_TYPE, rustok_api::Resource::{resource})
            .map_err(|error| rustok_core::Error::Validation(error.to_string()))
    }}
"#
        );
        flex_registration.as_str()
    } else if embedded_projections {
        r#"
    fn register_runtime_extensions(
        &self,
        extensions: &mut rustok_core::ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        crate::integrations::search::register(extensions)?;
        crate::integrations::index::register(extensions);
        Ok(())
    }
"#
    } else if opts.has_fba_admin() {
        r#"
    fn register_runtime_extensions(
        &self,
        extensions: &mut rustok_core::ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        #[cfg(feature = "admin")]
        crate::admin::register(extensions)?;
        crate::services::register_index(extensions)
    }
"#
    } else if opts.has_publication() && opts.fba_resource.is_some() {
        r#"
    fn register_runtime_extensions(
        &self,
        extensions: &mut rustok_core::ModuleRuntimeExtensions,
    ) -> rustok_core::Result<()> {
        crate::services::register_index(extensions)
    }
"#
    } else {
        ""
    };
    let permissions = opts
        .admin_resource
        .as_ref()
        .or(opts.fba_resource.as_ref())
        .or(opts.flex_resource.as_ref())
        .map_or_else(String::new, |resource| {
            let actions: &[&str] = if opts.flex_resource.is_some() {
                &["Read", "Create", "Update", "Delete", "Manage"]
            } else if opts.fba_resource.is_some() && opts.local_records {
                &["Read", "Create", "Update"]
            } else {
                &["List", "Read", "Create", "Update", "Publish"]
            };
            let permissions = actions
                .iter()
                .map(|action| {
                    format!(
                        "            Permission::new(Resource::{resource}, Action::{action}),\n"
                    )
                })
                .collect::<String>();
            format!(
                r#"
    fn permissions(&self) -> Vec<rustok_api::Permission> {{
        use rustok_api::{{Action, Permission, Resource}};
        vec![
{permissions}        ]
    }}
"#
            )
        });
    let module = format!(
        r#"use async_trait::async_trait;
use rustok_core::module::{{MigrationSource, ModuleKind, RusToKModule}};
use sea_orm_migration::MigrationTrait;

/// Native runtime registration for this owner.
pub struct {module_type};

#[async_trait]
impl RusToKModule for {module_type} {{
    fn slug(&self) -> &'static str {{
        "{slug}"
    }}

    fn name(&self) -> &'static str {{
        {title_rust}
    }}

    fn description(&self) -> &'static str {{
        {description_rust}
    }}

    fn version(&self) -> &'static str {{
        env!("CARGO_PKG_VERSION")
    }}

    fn kind(&self) -> ModuleKind {{
        ModuleKind::Optional
    }}

    fn dependencies(&self) -> &[&'static str] {{
        {dependency_body}
    }}
{permissions}{register_search}}}

impl MigrationSource for {module_type} {{
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {{
        {migration_body}    }}
}}
"#
    );

    let tests = format!(
        r####"use crate::{module_type};
use rustok_core::module::{{MigrationSource, ModuleKind, RusToKModule}};

#[test]
fn native_contract_matches_the_declared_module() {{
    let module = {module_type};
    assert_eq!(module.slug(), "{slug}");
    assert_eq!(module.name(), {title_rust});
    assert_eq!(module.description(), {description_rust});
    assert_eq!(module.kind(), ModuleKind::Optional);
    {dependency_assertion}
    {migration_assertion}
}}

#[test]
fn public_contract_does_not_claim_unimplemented_capabilities() {{
    let api = include_str!("../../CRATE_API.md");
    for section in [
        "## Platform Capability Bindings",
        "## Domain Collaborations",
        "## Minimum Contract Set",
        "### Input DTOs/Commands",
        "### Domain Invariants",
        "### Events / Outbox Side Effects",
        "### Errors / Failure Codes",
    ] {{
        assert!(api.contains(section), "Missing CRATE_API section: {{section}}");
    }}
    assert!(api.contains({contract_marker:?}));
}}
"####,
        contract_marker = if entity.is_some() {
            "## Embedded owner service"
        } else {
            "No create/update/delete commands are advertised"
        }
    );

    let (readme, docs, plan, api) = entity.map_or((readme, docs, plan, api), |entity| {
        if opts.flex_resource.is_some() {
            super::persistence::flex_documentation(opts, entity, &module_type)
        } else if !embedded_projections {
            super::persistence::local_documentation(opts, entity, &module_type)
        } else {
            super::persistence::documentation(opts, entity, &module_type, ui_summary)
        }
    });
    [
        ("Cargo.toml", cargo),
        ("rustok-module.toml", manifest),
        ("README.md", readme),
        ("docs/README.md", docs),
        ("docs/implementation-plan.md", plan),
        ("CRATE_API.md", api),
        ("src/lib.rs", lib),
        ("src/module.rs", module),
        ("src/tests/mod.rs", "mod contract;\n".to_string()),
        ("src/tests/contract.rs", tests),
    ]
    .into_iter()
    .map(|(file, content)| (PathBuf::from(file), content))
    .chain(entity.into_iter().flat_map(|entity| {
        super::persistence::render(
            opts,
            entity,
            &module_type,
            migration_prefix.expect("the plan assigns a prefix to persisted owners"),
        )
    }))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::render_backend;
    use crate::scaffold::options::{ScaffoldOptions, ScaffoldProfile, ScaffoldUi};

    #[test]
    fn opt_in_flex_is_a_real_native_donor_without_runtime_dependency() {
        let args = [
            "example",
            "--with-db",
            "--entity",
            "article",
            "--local-records",
            "--with-flex",
            "Posts",
        ]
        .map(str::to_owned);
        let options = super::super::options::parse_options(&args)
            .unwrap()
            .unwrap();
        let files = render_backend(&options, "Example", Some("m20261126_000001"));
        let file = |name: &str| {
            files
                .iter()
                .find(|(path, _)| path == std::path::Path::new(name))
                .unwrap()
                .1
                .as_str()
        };
        let cargo: toml::Value = toml::from_str(file("Cargo.toml")).unwrap();
        assert!(cargo["dependencies"].get("flex-ports").is_some());
        assert!(cargo["dependencies"].get("flex").is_none());
        assert!(cargo["dev-dependencies"].get("flex").is_some());
        let manifest: toml::Value = toml::from_str(file("rustok-module.toml")).unwrap();
        assert!(manifest["dependencies"].get("flex").is_some());
        assert!(file("src/module.rs").contains("registering_module_slug"));
        assert!(
            file("src/services/record/mod.rs")
                .contains(r#"FLEX_ENTITY_TYPE: &str = "example.article""#)
        );
        assert!(
            file("src/services/record/mod.rs").contains("FlexDonorId(FLEX_ENTITY_TYPE.into())")
        );
        assert!(!file("src/services/record/mod.rs").contains("FlexGenericDonor(FLEX_ENTITY_TYPE"));
        let commands = file("src/services/record/commands.rs");
        for method in [
            "lock_schema_in_tx",
            "update_in_tx",
            "clear_in_tx",
            "delete_donor_in_tx",
            "session.transaction.commit",
        ] {
            assert!(commands.contains(method), "missing {method}");
        }
        assert!(file("tests/record/main.rs").contains("generated_flex_owner_postgres"));
        assert!(
            !file("src/services/record/repository/mod.rs")
                .contains("resolve_by_locale_with_fallback")
        );
        assert!(
            !files
                .iter()
                .any(|(path, _)| path.starts_with("src/graphql"))
        );
        for (path, source) in &files {
            assert!(
                !source.contains("__FLEX_RESOURCE__"),
                "unresolved marker in {path:?}"
            );
        }
        for invalid in [
            vec!["example", "--with-flex", "Posts"],
            vec![
                "example",
                "--with-db",
                "--entity",
                "article",
                "--with-flex",
                "Posts",
            ],
            vec![
                "example",
                "--with-db",
                "--entity",
                "article",
                "--local-records",
                "--with-flex",
                "Posts",
                "--skip-server-wire",
            ],
            vec![
                "example",
                "--with-db",
                "--entity",
                "article",
                "--local-records",
                "--with-flex",
                "Posts",
                "--fba-resource",
                "Posts",
            ],
        ] {
            assert!(
                super::super::options::parse_options(
                    &invalid.into_iter().map(str::to_owned).collect::<Vec<_>>()
                )
                .is_err()
            );
        }
    }

    #[test]
    fn local_record_profile_has_only_owner_storage_and_embedded_api() {
        let args = [
            "example",
            "--with-db",
            "--entity",
            "article",
            "--local-records",
        ]
        .map(str::to_owned);
        let options = super::super::options::parse_options(&args)
            .unwrap()
            .unwrap();
        let files = render_backend(&options, "Example", Some("m20261126_000001"));
        let file = |path: &str| {
            files
                .iter()
                .find(|(name, _)| name == std::path::Path::new(path))
                .unwrap()
                .1
                .as_str()
        };
        let cargo = file("Cargo.toml");
        for capability in [
            "rustok-cache",
            "rustok-search",
            "rustok-index",
            "rustok-outbox",
            "async-graphql",
        ] {
            assert!(
                !cargo.contains(capability),
                "unexpected dependency {capability}"
            );
        }
        assert!(!file("src/entities/record.rs").contains("published_at"));
        assert!(!file("src/module.rs").contains("create_sys_events"));
        assert!(!file("rustok-module.toml").contains("[provides"));
        for (path, source) in &files {
            assert!(!path.starts_with("src/integrations"));
            assert!(!source.contains("// @publication"));
        }
        assert!(file("src/services/record/commands.rs").contains("pub async fn save_title"));
        assert!(
            file("tests/record/main.rs")
                .contains("local_records_enforce_tenant_permissions_and_revision")
        );
    }

    #[test]
    fn localized_record_renders_owner_files_and_registered_migration() {
        let mut options = options();
        options.with_db = true;
        options.entity = Some("knowledge_entry".to_owned());
        let files = render_backend(&options, "Example", Some("m20261126_000001"));
        let file = |expected: &str| {
            &files
                .iter()
                .find(|(path, _)| path == std::path::Path::new(expected))
                .unwrap()
                .1
        };

        let cargo: toml::Table = toml::from_str(file("Cargo.toml")).unwrap();
        assert!(cargo["dependencies"].get("rustok-outbox-storage").is_none());
        assert!(
            cargo["dev-dependencies"]
                .get("rustok-outbox-storage")
                .is_some()
        );
        let publication = file("src/services/record/publication.rs");
        assert!(publication.contains(".append_contract_in_tx("));
        assert!(publication.contains(".write_event("));
        assert!(!publication.contains("OutboxEventWriter"));
        assert!(cargo["dependencies"].get("rustok-search").is_none());
        assert!(cargo["dev-dependencies"].get("rustok-search").is_some());
        assert!(cargo["dependencies"].get("rustok-cache").is_none());
        assert!(cargo["dev-dependencies"].get("rustok-cache").is_some());
        assert!(cargo["dependencies"].get("rustok-settings").is_none());
        assert_eq!(
            cargo["dev-dependencies"]["rustok-settings"]["workspace"].as_bool(),
            Some(true)
        );
        for name in ["admission", "discovery", "settings"] {
            assert!(file(&format!("tests/record/{name}.rs")).contains("use rustok_settings::"));
        }
        let search_ports = &cargo["dependencies"]["rustok-search-ports"];
        assert_eq!(search_ports["workspace"].as_bool(), Some(true));
        assert_eq!(
            cargo["dependencies"]["rustok-search-embedded"]["workspace"].as_bool(),
            Some(true)
        );
        assert_eq!(
            search_ports["features"].as_array().unwrap(),
            &[toml::Value::String("public-query".into())]
        );
        assert!(file("src/integrations/search.rs").contains("use rustok_search_embedded::{"));
        assert!(
            file("src/domain/mod.rs")
                .contains("rustok_search_ports::MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY")
        );
        assert!(file("src/lib.rs").contains("KnowledgeEntryService"));
        assert!(file("src/module.rs").contains("crate::migrations::Migration"));
        assert!(
            file("src/migrations/m20261126_000001_create_example_records.rs")
                .contains("example_record_translations")
        );
        let suite = syn::parse_file(file("tests/record/main.rs")).unwrap();
        let declared: std::collections::BTreeSet<_> = suite
            .items
            .into_iter()
            .map(|item| match item {
                syn::Item::Mod(module) if module.content.is_none() => {
                    format!("{}.rs", module.ident)
                }
                _ => panic!("integration entrypoint must only declare modules"),
            })
            .collect();
        let emitted: std::collections::BTreeSet<_> = files
            .iter()
            .filter_map(|(path, _)| path.strip_prefix("tests/record").ok())
            .filter(|path| *path != std::path::Path::new("main.rs"))
            .map(|path| path.to_str().unwrap().to_owned())
            .collect();
        assert_eq!(declared, emitted);
        assert!(file("tests/record/fixtures.rs").contains("use rustok_example"));
        assert!(file("tests/record/lifecycle.rs").contains("assert_owner_contract"));
        assert!(file("tests/record/rollback.rs").contains("translation_failure_rolls_back"));
        assert!(file("tests/record/list.rs").contains("assert_list_contract"));
        assert!(file("tests/record/search.rs").contains("execute_audience_eligible_search"));
        let manifest: toml::Table = toml::from_str(file("rustok-module.toml")).unwrap();
        let page_size = &manifest["settings"]["admin_page_size"];
        assert_eq!(page_size["type"].as_str(), Some("integer"));
        assert_eq!(page_size["default"].as_integer(), Some(25));
        assert_eq!(page_size["min"].as_integer(), Some(1));
        assert_eq!(page_size["max"].as_integer(), Some(100));
        for (path, source) in files {
            if path.extension().is_some_and(|extension| extension == "rs") {
                syn::parse_file(&source)
                    .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            }
        }
    }

    #[test]
    fn published_admin_graphql_uses_owner_specific_symbols_and_an_explicit_resource() {
        let mut options = options();
        options.with_db = true;
        options.entity = Some("article".to_owned());
        options.admin_resource = Some("Posts".to_owned());
        let files = render_backend(&options, "Example", Some("m20261126_000001"));
        let file = |expected: &str| {
            &files
                .iter()
                .find(|(path, _)| path == std::path::Path::new(expected))
                .unwrap()
                .1
        };
        assert!(file("src/graphql/query.rs").contains("exampleAdminRecords"));
        assert!(file("src/graphql/types.rs").contains("ExampleAdminRecordTitleInput"));
        assert!(file("src/services/record/admin.rs").contains("Resource::Posts"));
        assert!(file("src/lib.rs").contains("#[cfg(feature = \"graphql\")]"));
        assert!(file("src/module.rs").contains("Permission::new(Resource::Posts, Action::List)"));
        let test = file("tests/record/graphql.rs");
        let public = file("src/services/record/public_list.rs");
        assert!(public.contains("resolve_verified_active_selection"));
        assert!(public.contains("SharedModuleEffectivePolicyReader"));
        assert!(!public.contains("ChannelPublicModuleReadPort"));
        assert!(test.contains("rustok_test_utils::response::GraphqlCheck"));
        assert!(test.contains("generated create response title"));
        assert!(test.contains("data_missing(path)"));
        assert!(test.contains("postgres_admin_graphql_contract"));
        assert!(test.contains("postgres_public_graphql_contract"));
        assert!(test.contains("postgres_fixture::with_postgres_database"));
        assert!(test.contains("assert_public_graphql_contract(fixture.connection())"));
        assert!(test.contains("SysEvents::find().count(&db)"));
        let cargo: toml::Table = toml::from_str(file("Cargo.toml")).unwrap();
        assert!(cargo["dev-dependencies"].get("rustok-test-utils").is_some());
        assert!(cargo["dependencies"].get("rustok-test-utils").is_none());
        let manifest: toml::Table = toml::from_str(file("rustok-module.toml")).unwrap();
        let graphql = &manifest["provides"]["graphql"];
        assert_eq!(graphql["query"].as_str(), Some("graphql::ExampleQuery"));
        assert_eq!(
            graphql["mutation"].as_str(),
            Some("graphql::ExampleAdminMutation")
        );
        assert_eq!(
            graphql["runtime_data_factory"].as_str(),
            Some("graphql::attach_schema_data")
        );
        for (path, source) in files {
            if path.extension().is_some_and(|extension| extension == "rs") {
                syn::parse_file(&source)
                    .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            }
        }
    }

    #[test]
    fn generated_api_profiles_emit_only_real_contracts() {
        let mut opts = options();
        opts.with_db = true;
        opts.entity = Some("article".into());
        for (admin, rest) in [(false, false), (true, false), (true, true)] {
            opts.admin_resource = admin.then(|| "Posts".into());
            opts.ui = if admin {
                ScaffoldUi::None
            } else {
                ScaffoldUi::Storefront
            };
            opts.with_rest = rest;
            let render = || render_backend(&opts, "Example", Some("m20261126_000001"));
            let files = render();
            assert_eq!(files, render());
            let file = |name: &str| {
                files
                    .iter()
                    .find(|(path, _)| path == std::path::Path::new(name))
                    .map(|(_, bytes)| bytes.as_str())
            };
            let cargo: toml::Value = toml::from_str(file("Cargo.toml").unwrap()).unwrap();
            let manifest: toml::Value =
                toml::from_str(file("rustok-module.toml").unwrap()).unwrap();
            assert_eq!(file("src/controllers/mod.rs").is_some(), rest);
            assert_eq!(file("tests/record/graphql/rest.rs").is_some(), rest);
            assert_eq!(manifest["provides"].get("http").is_some(), rest);
            assert_eq!(cargo["dependencies"].get("axum").is_some(), rest);
            assert_eq!(cargo["dev-dependencies"].get("tower").is_some(), rest);
            assert!(cargo["dependencies"].get("rustok-test-utils").is_none());
            let recipes = &cargo["package"]["metadata"]["rustok"]["api-tests"];
            assert_eq!(recipes.get("draft").is_some(), admin);
            let schema = file("tests/record/graphql.rs").unwrap();
            assert_eq!(schema.contains("ExampleAdminMutation"), admin);
            assert!(schema.contains("public_graphql_requires_active_channel_and_effective_policy"));
            if admin {
                let checks = recipes["draft"]["cases"].as_table().unwrap();
                assert_eq!(checks.len(), if rest { 5 } else { 1 });
                if rest {
                    let name = "graphql::rest::postgres_draft_parity";
                    assert_eq!(recipes["draft"]["database"].as_str(), Some(name));
                    assert_eq!(recipes["draft"]["database-check"].as_str(), Some("parity"));
                    let database = &cargo["package"]["metadata"]["rustok"]["database-cases"][name];
                    assert_eq!(database["test-target"].as_str(), Some("record"));
                    assert_eq!(
                        database["owner-url-env"].as_str(),
                        Some("RUSTOK_EXAMPLE_TEST_POSTGRES_URL")
                    );
                    assert!(
                        file("tests/record/graphql/rest.rs")
                            .unwrap()
                            .contains("async fn postgres_draft_parity()")
                    );
                } else {
                    assert!(recipes["draft"].get("database").is_none());
                }
                for case in checks.values() {
                    let name = case.as_str().unwrap().rsplit("::").next().unwrap();
                    let method = format!("async fn {name}(");
                    assert!(
                        schema.contains(&method)
                            || file("tests/record/graphql/rest.rs")
                                .unwrap()
                                .contains(&method)
                    );
                }
            }
            for (path, source) in files {
                if path.extension().is_some_and(|ext| ext == "rs") {
                    syn::parse_file(&source)
                        .unwrap_or_else(|err| panic!("{}: {err}", path.display()));
                }
            }
        }
    }

    #[test]
    fn fba_admin_api_tests_have_explicit_dev_dependencies_and_named_target() {
        let mut options = options();
        options.with_db = true;
        options.entity = Some("article".to_owned());
        options.fba_resource = Some("Posts".to_owned());
        options.admin_resource = Some("Posts".to_owned());
        let files = render_backend(&options, "Example", Some("m20261126_000001"));
        let manifest = files
            .iter()
            .find(|(p, _)| p == std::path::Path::new("Cargo.toml"))
            .unwrap();
        let cargo: toml::Table = toml::from_str(&manifest.1).unwrap();
        assert!(
            cargo["dev-dependencies"]["rustok-core"]["features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("server"))
        );
        assert!(cargo["dev-dependencies"].get("serde").is_some());
        assert!(cargo["dev-dependencies"].get("rustok-test-utils").is_some());
        assert!(cargo["dependencies"].get("rustok-test-utils").is_none());
        assert!(
            cargo["test"]
                .as_array()
                .unwrap()
                .iter()
                .any(|target| target["name"].as_str() == Some("fba_graphql")
                    && target["required-features"].as_array().unwrap()
                        == &[toml::Value::String("graphql".to_owned())])
        );
        let rendered = super::super::fba::render(&options, "Example");
        let test = rendered
            .iter()
            .find(|(path, _)| path == std::path::Path::new("tests/fba_graphql.rs"))
            .unwrap();
        assert!(syn::parse_file(&test.1).is_ok());
        assert!(test.1.contains("observe_receipt"));
        assert!(test.1.contains("generated FBA create response title"));
        assert!(
            test.1
                .contains("postgres_generated_fba_admin_graphql_receipts")
        );
        options.admin_resource = None;
        assert!(
            super::super::fba::render(&options, "Example")
                .iter()
                .all(|(path, _)| !path.ends_with("tests/fba_graphql.rs"))
        );
    }

    #[test]
    fn standalone_publication_registers_only_the_public_graphql_contract() {
        let mut options = options();
        options.with_db = true;
        options.entity = Some("article".to_owned());
        options.fba_resource = Some("Posts".to_owned());
        let files = render_backend(&options, "Example", Some("m20261126_000001"));
        let manifest = files
            .iter()
            .find(|(path, _)| path.ends_with("rustok-module.toml"))
            .unwrap();
        let manifest: toml::Table = toml::from_str(&manifest.1).unwrap();
        let provides = manifest["provides"].as_table().unwrap();
        assert_eq!(provides.len(), 1);
        let graphql = provides["graphql"].as_table().unwrap();
        assert_eq!(graphql["query"].as_str(), Some("graphql::ExampleQuery"));
        assert!(!graphql.contains_key("mutation"));
        let settings = manifest["settings"].as_table().unwrap();
        assert_eq!(settings.len(), 1);
        assert_eq!(
            settings["public_discovery_enabled"]["default"].as_bool(),
            Some(false)
        );
        let source = |relative: &str| {
            files
                .iter()
                .find(|(path, _)| path == std::path::Path::new(relative))
                .map(|(_, source)| source.as_str())
                .unwrap()
        };
        assert!(!source("Cargo.toml").contains("rustok-search"));
        assert!(!source("src/lib.rs").contains("StorefrontSearchTransport"));
        assert!(source("src/domain/mod.rs").contains("MAX_LOCALIZED_COPIES: usize = 32;"));
        assert!(!source("src/domain/mod.rs").contains("rustok_search"));
        assert!(source("src/module.rs").contains("Resource::Posts, Action::List"));
        let persistence = super::super::persistence::render(
            &options,
            "article",
            "ExampleModule",
            "m20261126_000001",
        );
        assert!(
            persistence
                .iter()
                .any(|(path, source)| path.ends_with("src/dto/mod.rs")
                    && source.contains("pub use list::{ListArticleRecords, ArticlePage"))
        );
        assert!(persistence.iter().any(|(path, source)| {
            path.ends_with("src/services/record/list.rs")
                && source.contains("table_search::TableSearch")
        }));

        let files = super::super::fba::render(&options, "Example");
        assert!(files.iter().any(|(path, source)| {
            path.ends_with("src/services/record/index/reader.rs")
                && source.contains("domain::MAX_LOCALIZED_COPIES")
                && !source.contains("rustok_search")
        }));
        assert!(
            files
                .iter()
                .any(|(path, source)| path.ends_with("src/graphql/mod.rs")
                    && source.contains("storefrontExampleRecords")
                    && syn::parse_file(source).is_ok())
        );
        options.local_records = true;
        assert!(!options.has_graphql());
        assert!(
            super::super::fba::render(&options, "Example")
                .iter()
                .all(|(path, _)| !path.starts_with("src/graphql")
                    && !path.starts_with("contracts/graphql"))
        );
    }

    #[test]
    fn fba_public_graphql_target_has_test_only_dependencies() {
        let mut opts = options();
        opts.with_db = true;
        opts.entity = Some("record".into());
        opts.fba_resource = Some("Posts".into());
        for admin in [false, true] {
            opts.admin_resource = admin.then(|| "Posts".into());
            let backend = render_backend(&opts, "Example", Some("m20261126_000001"));
            let manifest = backend
                .iter()
                .find(|(path, _)| path == std::path::Path::new("Cargo.toml"))
                .unwrap();
            let cargo: toml::Table = toml::from_str(&manifest.1).unwrap();
            assert!(
                cargo["dev-dependencies"]
                    .get("rustok-channel-ports")
                    .is_some()
            );
            assert!(cargo["dev-dependencies"].get("serde").is_some());
            assert!(cargo["dependencies"].get("rustok-channel-ports").is_none());
            assert!(
                cargo["test"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|test| test["name"].as_str() == Some("fba_public_graphql")
                        && test["required-features"].as_array().unwrap()
                            == &[toml::Value::String("graphql".into())])
            );
        }
    }

    #[test]
    fn generated_remote_record_port_keeps_supervision_test_only() {
        let mut opts = options();
        opts.with_db = true;
        opts.entity = Some("record".into());
        opts.local_records = true;
        opts.fba_resource = Some("Posts".into());
        let backend = render_backend(&opts, "Example", Some("m20261126_000001"));
        let manifest = backend
            .iter()
            .find(|(path, _)| path == std::path::Path::new("Cargo.toml"))
            .unwrap();
        let cargo: toml::Table = toml::from_str(&manifest.1).unwrap();
        assert!(cargo["dependencies"].get("rustok-test-utils").is_none());
        assert_eq!(
            cargo["dev-dependencies"]["rustok-test-utils"]["workspace"].as_bool(),
            Some(true)
        );
        assert!(
            cargo["test"]
                .as_array()
                .unwrap()
                .iter()
                .any(|test| test["name"].as_str() == Some("remote_record_port")
                    && test["required-features"].as_array().unwrap().len() == 2)
        );
        let files = super::super::fba::render(&opts, "Example");
        let adapter = files
            .iter()
            .find(|(p, _)| p.ends_with("tests/record/remote_consumer.rs"))
            .unwrap();
        assert!(syn::parse_file(&adapter.1).is_ok());
        assert!(adapter.1.contains("GrpcRecords"));
        assert!(!adapter.1.contains("use rustok_example::"));
        let runtime = files
            .iter()
            .find(|(p, _)| p.ends_with("tests/remote_record_port.rs"))
            .unwrap();
        assert!(syn::parse_file(&runtime.1).is_ok());
        assert!(runtime.1.contains("fixture.spawn_child"));
        assert!(runtime.1.contains("observe_receipt"));
        assert!(runtime.1.contains("restarted.terminate"));
        opts.fba_embedded = true;
        let files = super::super::fba::render(&opts, "Example");
        assert!(
            !files
                .iter()
                .any(|(path, _)| path.ends_with("tests/remote_record_port.rs"))
        );
    }

    #[test]
    fn generated_remote_tls_profile_is_service_only() {
        let mut opts = options();
        opts.with_db = true;
        opts.entity = Some("record".into());
        opts.local_records = true;
        opts.fba_resource = Some("Posts".into());
        for embedded in [false, true] {
            opts.fba_embedded = embedded;
            let backend = render_backend(&opts, "Example", Some("m20261126_000001"));
            let manifest = backend
                .iter()
                .find(|(path, _)| path == std::path::Path::new("Cargo.toml"))
                .unwrap();
            let cargo: toml::Table = toml::from_str(&manifest.1).unwrap();
            assert!(cargo["dependencies"].get("tempfile").is_none());
            assert_eq!(
                cargo["dev-dependencies"].get("tempfile").is_some(),
                !embedded
            );
            assert_eq!(cargo["dependencies"].get("rustls").is_some(), !embedded);
            if !embedded {
                assert_eq!(
                    cargo["dependencies"]["rustls"]["optional"].as_bool(),
                    Some(true)
                );
                assert!(
                    cargo["features"]["service"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|value| value.as_str() == Some("dep:rustls"))
                );
            }
            let target = cargo
                .get("test")
                .and_then(toml::Value::as_array)
                .and_then(|targets| {
                    targets
                        .iter()
                        .find(|test| test["name"].as_str() == Some("remote_record_tls"))
                });
            assert_eq!(target.is_some(), !embedded);
            if let Some(target) = target {
                assert_eq!(
                    target["required-features"].as_array().unwrap(),
                    &[
                        toml::Value::String("service".into()),
                        toml::Value::String("grpc-client".into())
                    ]
                );
            }
            let files = super::super::fba::render(&opts, "Example");
            for expected in ["tests/remote_record_tls.rs", "tests/record/tls_identity.rs"] {
                let source = files.iter().find(|(path, _)| path.ends_with(expected));
                assert_eq!(source.is_some(), !embedded);
                if let Some((_, source)) = source {
                    syn::parse_file(source).unwrap();
                }
            }
        }
    }

    #[test]
    fn generated_port_consumer_uses_only_published_contract() {
        let mut opts = options();
        opts.with_db = true;
        opts.entity = Some("record".into());
        opts.local_records = true;
        assert!(super::super::fba::render(&opts, "Example").is_empty());
        opts.fba_resource = Some("Posts".into());
        opts.fba_embedded = true;
        let backend = render_backend(&opts, "Example", Some("m20261126_000001"));
        let manifest = backend
            .iter()
            .find(|(path, _)| path == std::path::Path::new("Cargo.toml"))
            .unwrap();
        let cargo: toml::Table = toml::from_str(&manifest.1).unwrap();
        assert!(cargo["dependencies"].get("rustok-test-utils").is_none());
        assert_eq!(
            cargo["dev-dependencies"]["rustok-test-utils"]["workspace"].as_bool(),
            Some(true)
        );
        let files = super::super::fba::render(&opts, "Example");
        let consumer = files
            .iter()
            .find(|(p, _)| p.ends_with("tests/record/port_consumer.rs"))
            .unwrap();
        assert!(syn::parse_file(&consumer.1).is_ok());
        assert!(consumer.1.contains("use rustok_example_ports::"));
        assert!(!consumer.1.contains("use rustok_example::"));
        assert!(consumer.1.contains("provider.execute("));
        assert!(
            consumer
                .1
                .contains("generated RecordPort create response title")
        );
        let fixture = files
            .iter()
            .find(|(p, _)| p.ends_with("tests/record/port_fixture.rs"))
            .unwrap();
        assert!(fixture.1.contains("port_consumer.rs"));
        let runtime = files
            .iter()
            .find(|(p, _)| p.ends_with("tests/embedded_record_port.rs"))
            .unwrap();
        assert!(syn::parse_file(&runtime.1).is_ok());
        assert!(runtime.1.contains("observe_receipt"));
        assert!(
            runtime
                .1
                .contains("postgres_embedded_record_port_preserves_authority_revision_and_replay")
        );
        assert!(runtime.1.contains("with_postgres_database"));
        assert_eq!(
            runtime
                .1
                .matches("assert_embedded_record_port_contract(")
                .count(),
            3
        );
        assert!(files.iter().all(
            |(path, _)| !path.starts_with("src/graphql") && !path.starts_with("ports/src/grpc")
        ));
    }

    fn options() -> ScaffoldOptions {
        ScaffoldOptions {
            profile: ScaffoldProfile::NativeModule,
            slug: "example".into(),
            title: "Example".into(),
            description: "A native example module without business logic".into(),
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

    #[test]
    fn minimal_backend_has_only_real_responsibilities() {
        let files = render_backend(&options(), "Example", Some("m20261126_000001"));
        let paths: Vec<_> = files
            .iter()
            .map(|(path, _)| path.to_str().unwrap())
            .collect();
        assert_eq!(paths.len(), 10);
        assert!(paths.contains(&"src/tests/contract.rs"));
        assert!(!paths.contains(&"src/contract_tests.rs"));
        assert!(!paths.iter().any(|path| path.contains("entities")
            || path.contains("migrations")
            || path.contains("services")
            || path.contains("integrations")
            || path.contains("domain")));
        let lib = files
            .iter()
            .find(|(path, _)| path.to_str() == Some("src/lib.rs"))
            .unwrap()
            .1
            .as_str();
        assert!(lib.contains("mod module;"));
        assert!(lib.contains("#![doc = include_str!(\"../CRATE_API.md\")]"));
        assert!(!lib.contains("pub mod entities;"));
    }

    #[test]
    fn native_module_manifest_matches_the_golden_snapshot() {
        let files = render_backend(&options(), "Example", Some("m20261126_000001"));
        let manifest = files
            .iter()
            .find(|(path, _)| path.to_str() == Some("rustok-module.toml"))
            .unwrap()
            .1
            .as_str();
        assert_eq!(
            manifest,
            include_str!("goldens/native-module-manifest.golden")
        );
    }

    #[test]
    fn metadata_is_parseable_and_reports_no_ui_or_fake_dependencies() {
        let files = render_backend(&options(), "Example", Some("m20261126_000001"));
        let manifest = files
            .iter()
            .find(|(path, _)| path.to_str() == Some("rustok-module.toml"))
            .unwrap();
        let value: toml::Value = toml::from_str(&manifest.1).unwrap();
        assert_eq!(value["module"]["ui_classification"].as_str(), Some("no_ui"));
        assert_eq!(value["module"]["trust_level"].as_str(), Some("private"));
        assert!(value.get("provides").is_none());
        assert!(value.get("dependencies").is_none());
        let cargo = files
            .iter()
            .find(|(path, _)| path.to_str() == Some("Cargo.toml"))
            .unwrap();
        let parsed: toml::Value = toml::from_str(&cargo.1).unwrap();
        assert!(parsed["dependencies"].get("sea-orm").is_none());
        assert!(parsed["dependencies"].get("rustok-outbox").is_none());
        assert!(parsed["dependencies"].get("flex").is_none());
        assert!(parsed["dependencies"].get("flex-ports").is_none());
        let docs = files
            .iter()
            .find(|(path, _)| path.to_str() == Some("docs/README.md"))
            .unwrap();
        assert!(docs.1.contains("uniform Flex donor standard"));
        assert!(docs.1.contains("never GraphQL"));
        assert!(docs.1.contains("Do not create per-module definition CRUD"));
    }

    #[test]
    fn no_ui_plan_does_not_pretend_a_draft_ui_exists() {
        let files = render_backend(&options(), "Example", Some("m20261126_000001"));
        let plan = files
            .iter()
            .find(|(path, _)| path.to_str() == Some("docs/implementation-plan.md"))
            .unwrap()
            .1
            .as_str();
        assert!(plan.contains("no UI packages or live UI routes"));
        assert!(plan.contains("Preserve the headless contract"));
        assert!(!plan.contains("draft skeleton"));
        assert!(!plan.contains("mount Leptos UI"));
        let readme = files
            .iter()
            .find(|(path, _)| path.to_str() == Some("README.md"))
            .unwrap()
            .1
            .as_str();
        assert!(readme.contains("No UI packages requested"));
        assert!(readme.contains("No live UI route is declared"));
    }

    #[test]
    fn requested_ui_creates_only_future_ui_metadata_without_live_provides() {
        for ui in [ScaffoldUi::Admin, ScaffoldUi::Storefront, ScaffoldUi::Dual] {
            let mut opts = options();
            opts.ui = ui;
            let files = render_backend(&opts, "Example", Some("m20261126_000001"));
            let manifest = &files
                .iter()
                .find(|(p, _)| p.to_str() == Some("rustok-module.toml"))
                .unwrap()
                .1;
            let value: toml::Value = toml::from_str(manifest).unwrap();
            assert_eq!(
                value["module"]["ui_classification"].as_str(),
                Some("future_ui")
            );
            assert!(
                value.get("provides").is_none(),
                "draft UI must not mount a live surface"
            );
            let plan = &files
                .iter()
                .find(|(p, _)| p.to_str() == Some("docs/implementation-plan.md"))
                .unwrap()
                .1;
            assert!(plan.contains("not_started"));
            assert!(plan.contains("NOT mounted"));
        }
    }

    #[test]
    fn every_mode_declares_owner_readiness_without_claiming_safe_release() {
        for ui in [
            ScaffoldUi::None,
            ScaffoldUi::Admin,
            ScaffoldUi::Storefront,
            ScaffoldUi::Dual,
        ] {
            let mut request = options();
            request.ui = ui;
            let files = render_backend(&request, "Example", Some("m20261126_000001"));
            let plan = &files
                .iter()
                .find(|(path, _)| path.to_str() == Some("docs/implementation-plan.md"))
                .unwrap()
                .1;
            for required in [
                "## FFA/FBA status",
                "#remote-fba-module-layout",
                "`ports/` (`rustok-example-ports`)",
                "`src/bin/service.rs` binary behind the `service` feature",
                "cargo xtask module lint example --fba",
                "## Release and Data Rollback Readiness",
                "Runtime kind: Optional",
                "Rollback unit: Component",
                "Data boundary owner: `data boundary: none`",
                "Native migrations: none",
                "Supported migration policy: none",
                "Predecessor standby strategy: none",
                "Rollback eligibility: `DeniedMaintenanceOnly`",
                "Recovery invariants:",
            ] {
                assert!(plan.contains(required), "missing {required} for {ui:?}");
            }
        }
    }

    #[test]
    fn caller_strings_are_escaped_for_rust_and_toml() {
        let mut opts = options();
        opts.title = "An \"Example\"".into();
        opts.description = "A \\quoted\\ module with a \"name\" and valid description".into();
        let files = render_backend(&opts, "Example", Some("m20261126_000001"));
        let metadata = files
            .iter()
            .find(|(path, _)| path.to_str() == Some("rustok-module.toml"))
            .unwrap();
        let parsed: toml::Value = toml::from_str(&metadata.1).unwrap();
        assert_eq!(parsed["module"]["name"].as_str(), Some(opts.title.as_str()));
        assert_eq!(
            parsed["module"]["description"].as_str(),
            Some(opts.description.as_str())
        );
        let module_rs = files
            .iter()
            .find(|(path, _)| path.to_str() == Some("src/module.rs"))
            .unwrap()
            .1
            .as_str();
        assert!(module_rs.contains(&format!("{:?}", opts.title)));
    }
}
