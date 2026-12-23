use std::{fs, path::PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("apps/server parent")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn extract_function_block(source: &str, signature: &str) -> Option<String> {
    let start = source.find(signature)?;
    let rest = &source[start..];
    let body_start = rest.find('{')?;
    let mut depth = 0usize;
    let mut end_idx = None;

    for (idx, ch) in rest[body_start..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                if depth == 0 {
                    return None;
                }
                depth -= 1;
                if depth == 0 {
                    end_idx = Some(body_start + idx + 1);
                    break;
                }
            }
            _ => {}
        }
    }

    end_idx.map(|end| rest[..end].to_string())
}

#[test]
fn graphql_module_composition_mutations_use_atomic_orchestration_service() {
    let path = repo_root().join("apps/server/src/graphql/mutations.rs");
    let source = fs::read_to_string(&path).expect("read mutations.rs");
    let request_helper =
        extract_function_block(&source, "async fn request_module_composition_build(")
            .expect("composition build request helper should exist");

    assert!(
        request_helper
            .contains("PlatformCompositionBuildService::apply_module_mutation_and_request_build("),
        "request helper must use atomic PlatformCompositionBuildService orchestration"
    );

    for signature in [
        "async fn install_module(",
        "async fn uninstall_module(",
        "async fn upgrade_module(",
    ] {
        let block = extract_function_block(&source, signature)
            .unwrap_or_else(|| panic!("expected mutation function {signature}"));
        assert!(
            block.contains("request_module_composition_build("),
            "{signature} must route through the atomic composition build service"
        );
        for required in [
            "expected_revision: i64",
            "idempotency_key: Uuid",
            "module_command_context(auth.user_id",
            "expected_revision,",
        ] {
            assert!(
                block.contains(required),
                "{signature} must provide typed owner mutation field `{required}`"
            );
        }
        assert!(
            !block.contains("requested_by:"),
            "{signature} must not accept caller-controlled actor text"
        );
    }
}

#[test]
fn platform_composition_manifest_hash_uses_canonical_snapshot_contract() {
    let path = repo_root().join("apps/server/src/services/platform_composition.rs");
    let source = fs::read_to_string(&path).expect("read platform_composition.rs");

    let helper = extract_function_block(
        &source,
        "pub fn manifest_hash(manifest: &ModulesManifest) -> Result<String, PlatformCompositionError>",
    )
    .expect("manifest_hash helper should exist");

    assert!(
        helper.contains("Self::manifest_snapshot_json("),
        "manifest_hash must serialize through the canonical composition snapshot contract"
    );
    assert!(
        helper.contains("hash_manifest_snapshot(&"),
        "manifest_hash must hash the canonical composition snapshot"
    );
}

#[test]
fn application_bootstrap_finalizes_one_provider_generation() {
    let root = repo_root().join("apps/server/src/services");
    let runtime = fs::read_to_string(root.join("app_runtime.rs")).expect("read app runtime");
    let router =
        fs::read_to_string(root.join("server_bootstrap.rs")).expect("read router bootstrap");
    let dispatcher = fs::read_to_string(root.join("module_event_dispatcher.rs"))
        .expect("read extension builder");
    let graphql =
        fs::read_to_string(root.join("graphql_schema.rs")).expect("read GraphQL composition");

    let standalone = extract_function_block(&runtime, "pub async fn bootstrap_app_runtime(")
        .expect("standalone bootstrap");
    let router = extract_function_block(&router, "pub async fn bootstrap_application_router(")
        .expect("router bootstrap");
    let inner =
        extract_function_block(&runtime, "pub(super) async fn bootstrap_app_runtime_inner(")
            .expect("common runtime operation");
    assert!(standalone.contains("bootstrap_app_runtime_inner("));
    assert!(router.contains("bootstrap_app_runtime_inner("));

    let manifest = inner
        .find("ManifestManager::validate(&manifest)")
        .expect("manifest validation");
    let build = inner
        .find("materialize_prepared_runtime_extensions_with_host_providers(")
        .expect("extension construction");
    let events = inner
        .find("build_event_runtime(&runtime_ctx)")
        .expect("event runtime selection");
    assert!(
        events < build,
        "select the publisher before providers capture it"
    );
    let prepared = inner
        .find("let prepared_runtime_extensions = prepare_module_runtime_extensions(&registry)?")
        .expect("pure declaration preparation");
    let selected_registry = inner
        .find("runtime_ctx.shared_insert(registry.clone())")
        .expect("validated module registry publication");
    assert!(manifest < prepared && prepared < selected_registry && selected_registry < events);
    assert!(inner[build..].starts_with(
        "materialize_prepared_runtime_extensions_with_host_providers(\n        prepared_runtime_extensions,"
    ));
    assert_eq!(
        inner.matches("prepare_module_runtime_extensions(").count(),
        1
    );

    for provider in [
        "configure_product_catalog_deployment(",
        "configure_profile_media_public_image_deployment(",
    ] {
        assert!(!standalone.contains(provider));
        assert!(!router.contains(provider));
        let select = inner.find(provider).expect("common deployment selection");
        assert!(selected_registry < select && select < build);
    }

    let builder = extract_function_block(
        &dispatcher,
        "pub(super) fn materialize_prepared_runtime_extensions_with_host_providers(",
    )
    .expect("host extension builder");
    let selected = builder
        .find("register_profile_media_public_image_provider(")
        .expect("Profiles port selected during extension construction");
    assert!(
        selected
            < builder
                .find("Ok(extensions)")
                .expect("owned extension materialization")
    );
    if let Some(snapshot) = builder.find("extensions.apply_to_host_runtime(") {
        assert!(selected < snapshot);
    }

    let entry = extract_function_block(&graphql, "pub fn init_graphql_schema(")
        .expect("GraphQL schema entrypoint");
    assert!(entry.contains("compose_schema_once(ctx, || compose_graphql_schema(ctx))"));
    let once = extract_function_block(&graphql, "fn compose_schema_once(")
        .expect("shared schema composition fence");
    let lock = once
        .find("GraphqlSchemaCompositionLock::default")
        .expect("schema composition lock");
    let construct = once.find("let schema = compose()?").expect("build once");
    let publish = once
        .find("ctx.shared_insert(SharedGraphqlSchema(schema.clone()))")
        .expect("publish only built schema");
    let reads = once
        .match_indices("ctx.shared_get::<SharedGraphqlSchema>()")
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    assert_eq!(reads.len(), 2);
    assert!(reads[0] < lock && lock < reads[1] && reads[1] < construct && construct < publish);
    let schema = extract_function_block(&graphql, "fn compose_graphql_schema(")
        .expect("GraphQL schema composition");
    let extension_read = schema
        .find("shared_get::<Arc<ModuleRuntimeExtensions>>()")
        .expect("read boot-owned extension generation");
    let build_schema = schema
        .find("build_schema(GraphqlSchemaDependencies {")
        .expect("consume boot-owned dependencies");
    assert!(extension_read < build_schema);
    assert!(schema[build_schema..].contains("runtime_extensions,"));
    for body in [&entry, &once, &schema] {
        assert!(!body.contains("attach_profile_media_public_image_provider("));
        assert!(!body.contains("shared_insert(runtime_extensions"));
        assert!(!body.contains("build_shared_runtime_extensions"));
    }
}
