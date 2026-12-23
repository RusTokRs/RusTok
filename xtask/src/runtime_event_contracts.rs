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
            "WorkflowTriggerHandler::with_event_bus(",
            ".with_extensions(ctx.extensions)",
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
    if !matches!(slug, "workflow" | "automation") {
        return Ok(());
    }
    let manifest = module_root.join("rustok-module.toml");
    let package: toml::Table = fs::read_to_string(&manifest)
        .with_context(|| format!("Failed to read {}", manifest.display()))?
        .parse()?;
    let route = package
        .get("provides")
        .and_then(|p| p.get("http"))
        .and_then(|h| h.get("axum_webhook_router"))
        .and_then(toml::Value::as_str);
    if slug == "workflow" {
        if route.is_some() {
            anyhow::bail!("Workflow must not publish the Automation webhook router");
        }
        let source = module_root.join("src/services/trigger_handler.rs");
        let trigger = fs::read_to_string(&source)
            .with_context(|| format!("Failed to read {}", source.display()))?;
        if !trigger.contains("impl EventHandler for WorkflowTriggerHandler") {
            anyhow::bail!("Workflow event handler missing from {}", source.display());
        }
    } else {
        let source = module_root.join("src/webhook.rs");
        let webhook = fs::read_to_string(&source)
            .with_context(|| format!("Failed to read {}", source.display()))?;
        if route != Some("webhook::axum_webhook_router")
            || !webhook.contains("pub fn axum_webhook_router(")
            || !webhook.contains("/webhooks/{tenant_slug}/{webhook_slug}")
        {
            anyhow::bail!("Automation must publish axum_webhook_router under /webhooks");
        }
    }
    Ok(())
}
