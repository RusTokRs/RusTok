use super::*;

pub(crate) fn validate_module_event_listener_contract(
    slug: &str,
    module_root: &Path,
) -> Result<()> {
    let (target_path, content) = if let Some(source) = load_runtime_module_source(module_root)? {
        (source.path, source.content)
    } else {
        let lib_rs_path = module_root.join("src").join("lib.rs");
        let content = fs::read_to_string(&lib_rs_path)
            .with_context(|| format!("Failed to read {}", lib_rs_path.display()))?;
        (lib_rs_path, content)
    };

    if slug == "index" {
        let legacy_listener_path = module_root.join("src").join("listener.rs");
        if legacy_listener_path.exists() {
            anyhow::bail!(
                "Module '{slug}' event listener contract drift: legacy file {} must remain removed",
                legacy_listener_path.display()
            );
        }
        for forbidden in [
            "IndexerRuntimeConfig",
            "ContentIndexer::with_runtime",
            "ProductIndexer::with_runtime",
        ] {
            if content.contains(forbidden) {
                anyhow::bail!(
                    "Module '{slug}' event listener contract drift: {} must not contain legacy fragment '{}'",
                    target_path.display(),
                    forbidden
                );
            }
        }
        return Ok(());
    }

    let expected_fragments: &[&str] = match slug {
        "search" => &[
            "fn register_event_listeners(",
            "search_projection_source_registry_from_extensions",
            "SearchIngestionHandler::with_",
        ],
        "workflow" => &[
            "fn register_event_listeners(",
            "registry.register(WorkflowTriggerHandler::with_event_bus(",
            "ctx.extensions.get().cloned()",
        ],
        _ => return Ok(()),
    };

    for fragment in expected_fragments {
        if !content.contains(fragment) {
            anyhow::bail!(
                "Module '{slug}' event listener contract drift: {} must contain '{}'",
                target_path.display(),
                fragment
            );
        }
    }

    Ok(())
}

pub(crate) fn validate_module_event_ingress_contract(
    _manifest_path: &Path,
    slug: &str,
    module_root: &Path,
) -> Result<()> {
    if slug != "workflow" {
        return Ok(());
    }

    let controllers_mod_path = module_root.join("src").join("controllers").join("mod.rs");
    let trigger_handler_path = module_root
        .join("src")
        .join("services")
        .join("trigger_handler.rs");
    let controllers_mod = fs::read_to_string(&controllers_mod_path)
        .with_context(|| format!("Failed to read {}", controllers_mod_path.display()))?;
    let trigger_handler = fs::read_to_string(&trigger_handler_path)
        .with_context(|| format!("Failed to read {}", trigger_handler_path.display()))?;

    if !controllers_mod.contains("pub fn axum_webhook_router(") {
        anyhow::bail!(
            "Module '{slug}' event ingress contract drift: {} must export axum_webhook_router()",
            controllers_mod_path.display()
        );
    }
    if !controllers_mod.contains("/webhooks/{tenant_slug}/{webhook_slug}") {
        anyhow::bail!(
            "Module '{slug}' event ingress contract drift: {} must keep webhook ingress under the '/webhooks' path",
            controllers_mod_path.display()
        );
    }
    if !trigger_handler.contains("impl EventHandler for WorkflowTriggerHandler") {
        anyhow::bail!(
            "Module '{slug}' event ingress contract drift: {} must implement EventHandler for WorkflowTriggerHandler",
            trigger_handler_path.display()
        );
    }

    Ok(())
}
