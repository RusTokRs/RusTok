use rustok_build::{BuildExecutionPlan, BuildRuntimeMode};
use rustok_manifest::{native_build, parse_modules_manifest, validate_modules_manifest};

use super::StaticDistributionJobError;

/// The owner planned against its own compiled source tree. The worker has to
/// check the same backend roots independently against the reviewed CAS tree.
pub(super) fn validate_native_server_plan(
    manifest: &[u8],
    server_cargo: &[u8],
    plan: &BuildExecutionPlan,
    worker_target: &str,
) -> Result<(), StaticDistributionJobError> {
    let invalid = |message: &str| StaticDistributionJobError::InvalidInput(message.to_owned());
    let manifest = parse_modules_manifest(
        std::str::from_utf8(manifest).map_err(|_| invalid("native manifest is not UTF-8"))?,
    )
    .map_err(|error| invalid(&format!("invalid native manifest: {error}")))?;
    validate_modules_manifest(&manifest)
        .map_err(|error| invalid(&format!("invalid native manifest: {error}")))?;
    let build = manifest.build.unwrap_or_default();
    let app = manifest.app.trim();
    let profile = build
        .profile
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let target = build.target.as_deref().map(str::trim);
    if app != "rustok-server"
        || plan.cargo_package != "rustok-server"
        || plan.runtime_mode != BuildRuntimeMode::Full
        || !plan.cargo_no_default_features
        || target != Some(worker_target)
        || plan.cargo_target.as_deref() != target
        || plan.cargo_profile != profile.unwrap_or("release")
    {
        return Err(invalid(
            "native candidate server plan does not match the manifest and worker target",
        ));
    }

    let graph = native_build::ServerFeatureGraph::from_cargo_toml(
        std::str::from_utf8(server_cargo)
            .map_err(|_| invalid("reviewed server Cargo manifest is not UTF-8"))?,
    )
    .map_err(|error| invalid(&format!("invalid reviewed server Cargo manifest: {error}")))?;
    let installed = |slug: &str| manifest.modules.contains_key(slug);
    let server = build.server.unwrap_or_default();
    let roots = graph
        .composition_roots(
            installed,
            manifest.modules.iter().filter_map(|(slug, spec)| {
                (spec.automatic_connector == Some(true)).then_some(slug.as_str())
            }),
            server.embed_admin.unwrap_or(false),
            server.embed_storefront.unwrap_or(false),
        )
        .map_err(|error| invalid(&error))?;
    if roots != plan.cargo_features {
        return Err(invalid(
            "native candidate server features differ from the reviewed source and manifest",
        ));
    }
    let effective = graph
        .effective_module_slugs(&roots)
        .map_err(|error| invalid(&error))?;
    let unexpected = native_build::unexpected_module_features(&effective, installed);
    if !unexpected.is_empty() {
        return Err(invalid(&format!(
            "reviewed server graph enables modules absent from the native manifest: {}",
            unexpected.join(", ")
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET: &str = "x86_64-unknown-linux-gnu";
    const MANIFEST: &str = r#"
schema = 2
app = "rustok-server"
[build]
target = "x86_64-unknown-linux-gnu"
profile = "release"
[build.server]
embed_admin = true
embed_storefront = true
[modules]
content = { crate = "rustok-content", source = "registry" }
events = { crate = "rustok-events", source = "registry" }
taxonomy = { crate = "rustok-taxonomy", source = "registry" }
ai = { crate = "rustok-ai", source = "registry" }
blog = { crate = "rustok-blog", source = "registry", depends_on = ["content", "events", "taxonomy"] }
forum = { crate = "rustok-forum", source = "registry", depends_on = ["content", "events", "taxonomy"] }
ai_blog_connector = { crate = "rustok-ai-blog-connector", source = "path", path = "crates/rustok-ai-blog-connector", automatic_connector = true, depends_on = ["ai", "blog"] }
"#;
    const CARGO: &str = r#"
[features]
default = ["mod-blog", "mod-forum", "mod-forms", "mod-tax", "mod-ai", "mod-content", "mod-events", "mod-taxonomy", "embed-admin", "embed-storefront"]
mod-blog = ["mod-content", "mod-events", "mod-taxonomy"]
mod-forum = ["mod-content", "mod-events", "mod-taxonomy"]
mod-forms = []
mod-tax = []
mod-ai = []
mod-content = []
mod-events = []
mod-taxonomy = []
mod-ai_blog_connector = ["mod-ai", "mod-blog"]
embed-admin = []
embed-storefront = []
"#;

    fn plan() -> BuildExecutionPlan {
        BuildExecutionPlan {
            runtime_mode: BuildRuntimeMode::Full,
            cargo_package: "rustok-server".to_owned(),
            cargo_profile: "release".to_owned(),
            cargo_target: Some(TARGET.to_owned()),
            cargo_no_default_features: true,
            cargo_features: [
                "mod-blog",
                "mod-forum",
                "mod-ai",
                "mod-content",
                "mod-events",
                "mod-taxonomy",
                "mod-ai_blog_connector",
                "embed-admin",
                "embed-storefront",
            ]
            .map(str::to_owned)
            .to_vec(),
            cargo_command: "diagnostics only".to_owned(),
            admin_build: None,
            storefront_build: None,
        }
    }

    fn check(
        manifest: &str,
        cargo: &str,
        plan: &BuildExecutionPlan,
        target: &str,
    ) -> Result<(), StaticDistributionJobError> {
        validate_native_server_plan(manifest.as_bytes(), cargo.as_bytes(), plan, target)
    }

    #[test]
    fn blog_and_forum_exactly_reuse_shared_roots_with_the_reviewed_connector() {
        check(MANIFEST, CARGO, &plan(), TARGET).unwrap();
        for feature in [
            "mod-blog",
            "mod-forum",
            "mod-ai_blog_connector",
            "embed-admin",
        ] {
            let mut plan = plan();
            plan.cargo_features.retain(|f| f != feature);
            assert!(check(MANIFEST, CARGO, &plan, TARGET).is_err(), "{feature}");
        }
        let mut stale_plan = plan();
        stale_plan.cargo_features.push("mod-forms".to_owned());
        assert!(check(MANIFEST, CARGO, &stale_plan, TARGET).is_err());
    }

    #[test]
    fn shipped_source_selects_only_blog_forum_and_the_connector_on_restore() {
        use std::collections::BTreeSet;

        let cargo = include_str!("../../../../../apps/server/Cargo.toml");
        let restored = parse_modules_manifest(include_str!("../../../../../modules.toml"))
            .expect("parse shipped composition");
        let mut serving = restored.clone();
        let added = ["blog", "forum", "ai_blog_connector"];
        for slug in added {
            assert!(serving.modules.remove(slug).is_some(), "{slug}");
        }
        let defaults = serving
            .settings
            .as_mut()
            .unwrap()
            .default_enabled
            .as_mut()
            .unwrap();
        defaults.retain(|slug| !added.contains(&slug.as_str()));
        let mut candidate = restored;
        candidate.settings = serving.settings.clone();

        let select_plan = |manifest: &rustok_manifest::ModulesManifest| {
            let graph = native_build::ServerFeatureGraph::from_cargo_toml(cargo).unwrap();
            let mut plan = plan();
            plan.cargo_features = graph
                .composition_roots(
                    |slug| manifest.modules.contains_key(slug),
                    manifest.modules.iter().filter_map(|(slug, spec)| {
                        (spec.automatic_connector == Some(true)).then_some(slug.as_str())
                    }),
                    true,
                    true,
                )
                .unwrap();
            plan
        };
        let serving_plan = select_plan(&serving);
        let expected = select_plan(&candidate);
        let serving_toml = toml::to_string(&serving).unwrap();
        let candidate_toml = toml::to_string(&candidate).unwrap();
        check(&serving_toml, cargo, &serving_plan, TARGET).unwrap();
        check(&candidate_toml, cargo, &expected, TARGET).unwrap();
        assert!(check(&candidate_toml, cargo, &serving_plan, TARGET).is_err());
        assert!(check(&serving_toml, cargo, &expected, TARGET).is_err());

        let base: BTreeSet<_> = serving_plan
            .cargo_features
            .iter()
            .map(String::as_str)
            .collect();
        let target: BTreeSet<_> = expected.cargo_features.iter().map(String::as_str).collect();
        assert!(base.is_subset(&target));
        assert_eq!(
            target.difference(&base).copied().collect::<Vec<_>>(),
            ["mod-ai_blog_connector", "mod-blog", "mod-forum"]
        );
    }

    #[test]
    fn reviewed_source_cannot_pull_in_an_unselected_module_via_a_feature_edge() {
        let drifted = CARGO.replace("embed-admin = []", "embed-admin = [\"mod-forms\"]");
        let result = check(MANIFEST, &drifted, &plan(), TARGET).unwrap_err();
        assert!(
            result
                .to_string()
                .contains("absent from the native manifest: forms")
        );
    }

    #[test]
    fn verifies_profile_target_and_forbids_cargo_defaults() {
        assert!(check(MANIFEST, CARGO, &plan(), "aarch64-unknown-linux-gnu").is_err());
        let mut altered = plan();
        altered.cargo_profile = "dev".to_owned();
        assert!(check(MANIFEST, CARGO, &altered, TARGET).is_err());
        let mut altered = plan();
        altered.cargo_no_default_features = false;
        assert!(check(MANIFEST, CARGO, &altered, TARGET).is_err());
        let stale = MANIFEST.replace("embed_admin = true", "embed_admin = false");
        assert!(check(&stale, CARGO, &plan(), TARGET).is_err());
    }
}
