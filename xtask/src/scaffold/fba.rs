use std::path::PathBuf;

use super::ScaffoldOptions;

pub(super) fn render(options: &ScaffoldOptions, module: &str) -> Vec<(PathBuf, String)> {
    let Some(resource) = &options.fba_resource else {
        return Vec::new();
    };
    let name = crate::manifest_validation::to_pascal_case(
        options
            .entity
            .as_deref()
            .expect("validated persisted FBA profile"),
    );
    let package = options.crate_name();
    let port_path = format!("ports/proto/rustok/{}/record.proto", options.slug);
    let common = [
        ("ports/Cargo.toml", include_str!("fba/ports.toml.in")),
        ("ports/src/lib.rs", include_str!("fba/contract.rs.in")),
        (
            "src/services/record/port.rs",
            include_str!("fba/owner.rs.in"),
        ),
        (
            "tests/record/port_fixture.rs",
            include_str!("fba/record_port_fixture.rs.in"),
        ),
        (
            "tests/record/port_consumer.rs",
            include_str!("fba/port_consumer.rs.in"),
        ),
    ];
    let grpc = [
        ("ports/build.rs", include_str!("fba/build.rs.in")),
        ("ports/src/grpc/mod.rs", include_str!("fba/grpc.rs.in")),
        ("ports/src/grpc/client.rs", include_str!("fba/client.rs.in")),
        ("ports/src/grpc/server.rs", include_str!("fba/server.rs.in")),
        (port_path.as_str(), include_str!("fba/record.proto.in")),
        (
            "src/services/record/deployment.rs",
            include_str!("fba/deployment.rs.in"),
        ),
        ("src/bin/service.rs", include_str!("fba/service.rs.in")),
        ("tests/fba.rs", include_str!("fba/scenario.rs.in")),
        (
            "tests/remote_record_port.rs",
            include_str!("fba/remote_scenario.rs.in"),
        ),
        (
            "tests/record/remote_consumer.rs",
            include_str!("fba/remote_consumer.rs.in"),
        ),
        (
            "tests/remote_record_tls.rs",
            include_str!("fba/remote_tls_scenario.rs.in"),
        ),
        (
            "tests/record/tls_identity.rs",
            include_str!("fba/tls_identity.rs.in"),
        ),
    ];
    common
        .into_iter()
        .chain(options.has_fba_service().then_some(grpc).into_iter().flatten())
        .chain(options.fba_embedded.then_some((
            "tests/embedded_record_port.rs",
            include_str!("fba/embedded_scenario.rs.in"),
        )))
        .chain(
            options
                .has_publication()
                .then_some([
                    (
                        "src/services/record/visibility.rs",
                        include_str!("fba/visibility.rs.in"),
                    ),
                    (
                        "src/services/record/index/mod.rs",
                        include_str!("fba/index.rs.in"),
                    ),
                    (
                        "src/services/record/index/reader.rs",
                        include_str!("persistence/index_reader.rs.in"),
                    ),
                    ("ports/src/grpc/replay.rs", include_str!("fba/replay.rs.in")),
                    ("ports/src/grpc/admin.rs", include_str!("fba/admin_grpc.rs.in")),
                ])
                .into_iter()
                .flatten(),
        )
        .chain(
            options
                .has_fba_public_graphql()
                .then_some([
                    ("src/graphql/mod.rs", include_str!("fba/storefront.rs.in")),
                    ("tests/record/public_policy.rs", include_str!("persistence/tests/public_policy.rs.in")),
                    ("tests/record/fba_public_fixture.rs", include_str!("fba/public_fixture.rs.in")),
                    ("tests/fba_public_graphql.rs", include_str!("fba/public_api_tests.rs.in")),
                    (
                        "src/services/record/public_list.rs",
                        include_str!("fba/storefront_reader.rs.in"),
                    ),
                    (
                        "contracts/graphql/storefront_records.graphql",
                        include_str!("persistence/graphql/storefront_records.graphql.in"),
                    ),
                    (
                        "contracts/graphql/storefront_record.graphql",
                        include_str!("persistence/graphql/storefront_record.graphql.in"),
                    ),
                ])
                .into_iter()
                .flatten(),
        )
        .chain(options.has_fba_admin().then_some([
            ("src/graphql/admin.rs", include_str!("fba/admin_graphql.rs.in")),
            ("src/services/record/admin_gateway.rs", include_str!("fba/admin_gateway.rs.in")),
            ("tests/fba_graphql.rs", include_str!("fba/admin_api_tests.rs.in")),
        ]).into_iter().flatten())
        .map(|(path, source)| {
            let source = if let Some((portable, transport)) = source.split_once("# @grpc\n") {
                if options.has_fba_service() {
                    format!("{portable}{transport}")
                } else {
                    portable.to_owned()
                }
            } else {
                source.to_owned()
            };
            let code = super::persistence::select_profile(&source, options.has_publication(), false, options.has_fba_admin())
                .replace("__GRPC_MODULE__", if options.has_fba_service() {
                    "#[cfg(any(feature = \"grpc-client\", feature = \"grpc-server\"))]\npub mod grpc;"
                } else { "" })
                .replace("__PACKAGE__", &package)
                .replace("__OWNER__", &package.replace('-', "_"))
                .replace("__SLUG__", &options.slug)
                .replace("__FBA_ADMIN_GRAPHQL__", if options.has_fba_admin() {
                    "mod admin;\nmod types;\npub use admin::__MODULE_STEM__AdminMutation;\n\n#[derive(Default, async_graphql::MergedObject)]\npub struct __MODULE_STEM__Query(admin::AdminQuery, StorefrontQuery);"
                } else { "" })
                .replace("__FBA_ADMIN_DATA__", if options.has_fba_admin() { "admin: crate::admin::AdminGateway," } else { "" })
                .replace("__FBA_ADMIN_DATA_INIT__", if options.has_fba_admin() { "admin: crate::admin::AdminGateway::new(inputs.host().clone())," } else { "" })
                .replace("__FBA_STOREFRONT_QUERY__", if options.has_fba_admin() { "StorefrontQuery" } else { "__MODULE_STEM__Query" })
                .replace("__ENV__", &options.slug.to_ascii_uppercase())
                .replace("__MODULE__", module)
                .replace("__MODULE_STEM__", module)
                .replace("__MODULE_FIELD__", &super::options::graphql_field_prefix(module))
                .replace("__ENTITY__", &name)
                .replace(
                    "__ENTITY_SLUG__",
                    options.entity.as_deref().unwrap_or_default(),
                )
                .replace("__RESOURCE__", resource)
                .replace("__PAGE_SIZE_KEY__", super::persistence::PAGE_SIZE_KEY)
                .replace(
                    "__STOREFRONT_ROUTE__",
                    &format!(
                        "{:?}",
                        options
                            .mounts_record_storefront()
                            .then(|| options.kebab_name())
                    ),
                )
                .replace(
                    "__PUBLIC_CACHE_ENABLED__",
                    if options.with_public_cache {
                        "true"
                    } else {
                        "false"
                    },
                )
                .replace(
                    "__PUBLIC_DISCOVERY_KEY__",
                    super::persistence::PUBLIC_DISCOVERY_KEY,
                );
            (PathBuf::from(path), code)
        })
        .collect()
}
