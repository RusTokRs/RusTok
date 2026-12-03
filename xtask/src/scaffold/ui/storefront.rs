use std::path::PathBuf;

use super::ScaffoldOptions;

pub(super) fn render(opts: &ScaffoldOptions, module: &str) -> Vec<(PathBuf, String)> {
    let package = opts.crate_name();
    let embedded = opts.has_embedded_projections();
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
        ("src/tests/mod.rs", "mod contract;\n"),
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
    .map(|(path, template)| {
        (PathBuf::from("storefront").join(path), template
            .replace("__SEARCH_SSR__", if embedded { ", \"dep:rustok-search\"" } else { "" })
            .replace("__SEARCH_DEP__\n", if embedded { "rustok-search = { workspace = true, optional = true }\n" } else { "" })
            .replace("__MODULE_STEM__", module)
            .replace("__CRATE__", &package)
            .replace("__OWNER__", &package.replace('-', "_"))
            .replace("__ROUTE__", &opts.kebab_name())
            .replace("__SLUG__", &opts.slug)
            .replace("__TITLE__", &format!("{:?}", opts.title)))
    })
    .collect()
}
