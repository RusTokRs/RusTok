use std::path::PathBuf;

use super::ScaffoldOptions;

pub(super) fn render(opts: &ScaffoldOptions, module: &str) -> Vec<(PathBuf, String)> {
    let package = opts.crate_name();
    let embedded = opts.has_embedded_projections();
    let fba_public = opts.has_fba_public_graphql();
    let entity =
        crate::manifest_validation::to_pascal_case(opts.entity.as_deref().unwrap_or_default());
    let native = if embedded {
        include_str!("storefront/src/transport/native_server_adapter.rs.in")
    } else {
        include_str!("storefront/src/transport/fba_server_adapter.rs.in")
    };
    [
        ("Cargo.toml", include_str!("storefront/Cargo.toml.in")),
        ("README.md", include_str!("storefront/README.md.in")),
        ("CRATE_API.md", "# Public API\n\n`__MODULE_STEM__View` is the module storefront entrypoint.\n"),
        ("locales/en.ftl", include_str!("storefront/locales/en.ftl.in")),
        ("locales/ru.ftl", include_str!("storefront/locales/ru.ftl.in")),
        ("src/lib.rs", "mod core;\nmod i18n;\nmod model;\nmod transport;\nmod ui;\n\npub use ui::{__MODULE_STEM__View, StorefrontLink};\n\n#[cfg(test)]\nmod tests;\n"),
        ("src/i18n/mod.rs", include_str!("storefront/src/i18n/mod.rs.in")),
        ("src/tests/mod.rs", if embedded { "mod contract;\n#[cfg(feature = \"ssr\")]\nmod native;\n" } else if fba_public { "mod contract;\n#[cfg(feature = \"ssr\")]\nmod fba;\n" } else { "mod contract;\n" }),
        ("src/tests/contract.rs", include_str!("storefront/src/tests/contract.rs.in")),
        ("src/model.rs", include_str!("storefront/src/model.rs.in")),
        ("src/core/mod.rs", include_str!("storefront/src/core/mod.rs.in")),
        ("src/transport/mod.rs", include_str!("storefront/src/transport/mod.rs.in")),
        ("src/transport/graphql_adapter.rs", include_str!("storefront/src/transport/graphql_adapter.rs.in")),
        ("src/transport/native_server_adapter.rs", native),
        ("src/ui/mod.rs", "mod leptos;\npub use leptos::{__MODULE_STEM__View, StorefrontLink};\n"),
        ("src/ui/leptos/mod.rs", include_str!("storefront/src/ui/leptos/mod.rs.in")),
    ]
    .into_iter()
    .chain(embedded.then_some(("src/tests/native.rs", include_str!("storefront/src/tests/native.rs.in"))))
    .chain(fba_public.then_some(("src/tests/fba.rs", include_str!("storefront/src/tests/fba.rs.in"))))
    .map(|(path, template)| {
        (PathBuf::from("storefront").join(path), template
            .replace("__NATIVE_TEST_DEPS__", if embedded || fba_public {
                "[dev-dependencies]\nany_spawner = { workspace = true, features = [\"tokio\"] }\nasync-trait.workspace = true\naxum.workspace = true\nrustok-channel-ports.workspace = true\nrustok-core.workspace = true\nrustok-migrations.workspace = true\nrustok-outbox-storage.workspace = true\nrustok-test-utils = { workspace = true, features = [\"axum\"] }\nsea-orm.workspace = true\nsea-orm-migration.workspace = true\ntokio.workspace = true\n__FBA_TEST_PORT_DEP__"
            } else { "" })
            .replace("__FBA_TEST_PORT_DEP__", if fba_public { "__CRATE__-ports = { path = \"../ports\", default-features = false }" } else { "" })
            .replace("__NATIVE_TEST_README__", if embedded {
                "The actual mounted detail contract runs with `cargo test -p __CRATE__-storefront --no-default-features --features ssr --lib tests::native::generated_public_mounted_detail_contract -- --exact`. It checks publication visibility, locale fallback, admission and foreign tenant isolation. For the identical test against an isolated supervised PostgreSQL database, set the explicitly disposable `RUSTOK_SCAFFOLD_TEST_POSTGRES_URL` and run `cargo test -p __CRATE__-storefront --no-default-features --features ssr --lib tests::native::postgres_generated_public_mounted_detail_contract -- --exact --ignored`."
            } else if fba_public {
                "The mounted FBA storefront detail contract uses the actual registered owner Index reader through an explicit fixture-local public reader; it does not claim Distribution, Index/Search or production middleware evidence. Run `cargo test -p __CRATE__-storefront --no-default-features --features ssr --lib tests::fba::generated_fba_public_mounted_detail_contract -- --exact`, or set the disposable `RUSTOK_SCAFFOLD_TEST_POSTGRES_URL` and run the same command with test `tests::fba::postgres_generated_fba_public_mounted_detail_contract` and `--exact --ignored`. The public collection contract verifies cursor and search forwarding through the explicit JSON codec: use test `tests::fba::generated_fba_public_mounted_collection_contract`, or the PostgreSQL variant `tests::fba::postgres_generated_fba_public_mounted_collection_contract` with the same URL and `--exact --ignored`."
            } else { "" })
            .replace("__ENTITY__", &entity)
            .replace("__PUBLIC_DISCOVERY_KEY__", super::super::persistence::PUBLIC_DISCOVERY_KEY)
            .replace("__MODULE_STEM__", module)
            .replace("__CRATE__", &package)
            .replace("__OWNER__", &package.replace('-', "_"))
            .replace("__ROUTE__", &opts.kebab_name())
            .replace("__SLUG__", &opts.slug)
            .replace("__TITLE__", &format!("{:?}", opts.title)))
    })
    .collect()
}
