//! Offline planning only. This is not a runtime parser or an application path.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const PAIRS: [(&str, &str, &str); 4] = [
    ("ai_blog_connector", "blog", "blog_drafts"),
    ("ai_media_connector", "media", "media_images"),
    ("ai_order_connector", "order", "order_status"),
    ("ai_product_connector", "product", "product_catalog"),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    source_manifest_sha256: String,
    tenants: Vec<Tenant>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tenant {
    tenant_id: String,
    ai_revision: u64,
    ai_settings: Value,
    retired_rows: Vec<RetiredRow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RetiredRow {
    slug: String,
    revision: u64,
    // Deliberately required: a missing field is not proof of inherited intent.
    enabled: Value,
    settings: Value,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Intent {
    Inherit,
    Enabled,
    Disabled,
}

impl Intent {
    fn from_destination(value: &Value) -> Option<Self> {
        match value.as_str()? {
            "inherit" => Some(Self::Inherit),
            "enabled" => Some(Self::Enabled),
            "disabled" => Some(Self::Disabled),
            _ => None,
        }
    }
}

#[derive(Serialize)]
struct Preview {
    status: &'static str,
    source_manifest_sha256: String,
    target_manifest_sha256: String,
    tenant_snapshot_sha256: String,
    inherited_defaults: BTreeMap<String, bool>,
    tenants: BTreeMap<String, TenantPreview>,
}

#[derive(Serialize)]
struct TenantPreview {
    expected_ai_revision: u64,
    decisions: BTreeMap<&'static str, Decision>,
}

#[derive(Serialize)]
struct Decision {
    retired_slug: &'static str,
    expected_retired_revision: u64,
    intent: Intent,
}

pub(crate) fn run(args: &[String]) -> Result<()> {
    let (source, target, snapshot, reviewed) = match args {
        [source, target, snapshot] => (source, target, snapshot, None),
        [source, target, snapshot, flag, reviewed] if flag == "--verify" => {
            (source, target, snapshot, Some(reviewed))
        }
        _ => anyhow::bail!(
            "usage: cargo xtask ai-cutover-preview <source.toml> <target.toml> <tenant-snapshot.json> [--verify <reviewed.json>]"
        ),
    };
    let read =
        |path: &str| std::fs::read_to_string(path).with_context(|| format!("read input {path}"));
    let (source, target, snapshot) = (read(source)?, read(target)?, read(snapshot)?);
    let preview = plan(&source, &target, &snapshot)?;
    if let Some(reviewed) = reviewed {
        verify_review(&preview, &read(reviewed)?)?;
        println!("Reviewed AI cutover preview matches the supplied inputs; nothing applied.");
    } else {
        print!("{}", render_review(&preview)?);
    }
    Ok(())
}

fn render_review(preview: &Preview) -> Result<String> {
    Ok(format!("{}\n", serde_json::to_string_pretty(preview)?))
}

/// A changed decision must not pass verification with its original input digests.
fn verify_review(preview: &Preview, reviewed: &str) -> Result<()> {
    ensure!(
        render_review(preview)? == reviewed,
        "reviewed AI cutover preview is stale or modified; regenerate it and review again"
    );
    Ok(())
}

fn digest(raw: &str) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(raw.as_bytes())))
}

fn plan(source: &str, target: &str, evidence: &str) -> Result<Preview> {
    // Only this offline command reads the retired inputs. The serving and build
    // parsers must continue rejecting both the retired slugs and old switch.
    let legacy: toml::Value = toml::from_str(source).context("parse source composition")?;
    ensure!(
        legacy.get("schema").and_then(toml::Value::as_integer) == Some(2),
        "unsupported source schema"
    );
    let legacy_modules = legacy
        .get("modules")
        .and_then(toml::Value::as_table)
        .context("source composition has no modules")?;
    let defaults = legacy
        .get("settings")
        .and_then(|s| s.get("default_enabled"))
        .and_then(toml::Value::as_array)
        .context("source default_enabled is required")?;
    let mut enabled_by_default = BTreeSet::new();
    for slug in defaults {
        let slug = slug
            .as_str()
            .context("source default_enabled must contain only module slugs")?;
        ensure!(
            legacy_modules.contains_key(slug),
            "source default references missing module {slug}"
        );
        ensure!(
            enabled_by_default.insert(slug),
            "duplicate source default for {slug}"
        );
    }

    let candidate =
        rustok_manifest::parse_modules_manifest(target).context("parse target composition")?;
    rustok_manifest::validate_modules_manifest(&candidate)
        .context("validate target composition")?;
    let target_defaults = candidate
        .settings
        .as_ref()
        .context("target composition has no settings")?;
    let source_integration_defaults = legacy
        .get("settings")
        .and_then(|settings| settings.get("integration_defaults"))
        .map(|defaults| {
            defaults
                .as_table()
                .context("source integration_defaults must be a table")
        })
        .transpose()?;
    let mut inherited_defaults = BTreeMap::new();
    let mut retired = BTreeMap::new();
    for (slug, owner, field) in PAIRS {
        let key = format!("ai.{field}");
        let existing_default = source_integration_defaults
            .and_then(|defaults| defaults.get(&key))
            .map(|value| {
                value
                    .as_bool()
                    .with_context(|| format!("source {key} must be boolean"))
            })
            .transpose()?;
        let target_default = target_defaults.integration_defaults.get(&key).copied();
        let Some(entry) = legacy_modules.get(slug) else {
            ensure!(
                target_default.unwrap_or(false) == existing_default.unwrap_or(false),
                "target changes {key} without source pair evidence"
            );
            continue;
        };
        ensure!(
            legacy_modules.contains_key("ai") && legacy_modules.contains_key(owner),
            "source owners of {slug} are missing"
        );
        let mut dependencies = module_dependencies(entry)?;
        dependencies.sort_unstable();
        ensure!(
            dependencies == ["ai", owner],
            "source {slug} does not declare the expected owners"
        );
        retired.insert(slug, field);
        let default = enabled_by_default.contains(slug);
        ensure!(
            existing_default.is_none_or(|existing| existing == default),
            "source contains conflicting defaults for {key}"
        );
        ensure!(
            target_default == Some(default),
            "target must explicitly preserve the source default for {key} ({default})"
        );
        inherited_defaults.insert(key, default);
    }
    ensure!(
        !retired.is_empty(),
        "source composition has no retired AI pairs to review"
    );
    let retained_defaults = enabled_by_default
        .iter()
        .copied()
        .filter(|slug| !retired.contains_key(slug))
        .collect::<BTreeSet<_>>();
    ensure!(
        target_defaults
            .default_enabled
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>()
            == retained_defaults,
        "target changes ordinary module defaults"
    );

    for (slug, entry) in legacy_modules {
        if !retired.contains_key(slug.as_str()) {
            ensure!(
                !module_dependencies(entry)?
                    .iter()
                    .any(|dep| retired.contains_key(dep)),
                "ordinary source module {slug} still depends on a retired AI pair"
            );
        }
    }
    let retained: BTreeSet<_> = legacy_modules
        .keys()
        .map(String::as_str)
        .filter(|slug| !retired.contains_key(slug))
        .collect();
    ensure!(
        candidate
            .modules
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>()
            == retained,
        "target module membership must equal the source minus the retired AI pairs"
    );

    let source_manifest_sha256 = digest(source);
    let snapshot: Snapshot = serde_json::from_str(evidence).context("parse tenant snapshot")?;
    ensure!(
        snapshot.source_manifest_sha256 == source_manifest_sha256,
        "tenant snapshot does not match the exact source composition bytes"
    );
    let mut tenants = BTreeMap::new();
    for tenant in snapshot.tenants {
        // Enforce a single representation before duplicate detection, as in the owner readers.
        ensure!(
            canonical_tenant_id(&tenant.tenant_id),
            "invalid or noncanonical tenant identity"
        );
        let id = tenant.tenant_id;
        let current = match &tenant.ai_settings {
            Value::Null => None,
            Value::Object(settings) => Some(settings),
            _ => anyhow::bail!("tenant {id}: AI settings must be an object or null"),
        };
        let mut decisions = BTreeMap::new();
        for row in tenant.retired_rows {
            let (slug, field) = retired.get_key_value(row.slug.as_str()).with_context(|| {
                format!("tenant {id}: retired pair is not in the source composition")
            })?;
            ensure!(
                row.settings
                    .as_object()
                    .is_some_and(|settings| settings.is_empty()),
                "tenant {id}: {slug} has unrecognized stored settings; review them without dropping data"
            );
            let intent = match row.enabled {
                Value::Null => Intent::Inherit,
                Value::Bool(true) => Intent::Enabled,
                Value::Bool(false) => Intent::Disabled,
                _ => anyhow::bail!("tenant {id}: {slug} enablement must be true, false or null"),
            };
            if let Some(value) = current.and_then(|settings| settings.get(*field)) {
                ensure!(
                    Intent::from_destination(value).as_ref() == Some(&intent),
                    "tenant {id}: AI policy for {field} conflicts with retired intent or is invalid"
                );
            }
            ensure!(
                decisions
                    .insert(
                        *field,
                        Decision {
                            retired_slug: *slug,
                            expected_retired_revision: row.revision,
                            intent,
                        }
                    )
                    .is_none(),
                "tenant {id}: duplicate retired row for {slug}"
            );
        }
        ensure!(
            tenants
                .insert(
                    id.clone(),
                    TenantPreview {
                        expected_ai_revision: tenant.ai_revision,
                        decisions,
                    }
                )
                .is_none(),
            "duplicate tenant {id}"
        );
    }

    Ok(Preview {
        status: "preview_only",
        source_manifest_sha256,
        target_manifest_sha256: digest(target),
        tenant_snapshot_sha256: digest(evidence),
        inherited_defaults,
        tenants,
    })
}

fn module_dependencies(module: &toml::Value) -> Result<Vec<&str>> {
    ensure!(module.is_table(), "invalid source module specification");
    let Some(dependencies) = module.get("depends_on") else {
        return Ok(vec![]);
    };
    dependencies
        .as_array()
        .context("source depends_on must be an array")?
        .iter()
        .map(|dep| {
            dep.as_str()
                .context("source dependency must be a module slug")
        })
        .collect()
}

fn canonical_tenant_id(id: &str) -> bool {
    id.len() == 36
        && id.as_bytes().iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(byte)
            }
        })
        && id != "00000000-0000-0000-0000-000000000000"
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SOURCE: &str = r#"
schema = 2
[modules]
ai = { crate = "rustok-ai" }
media = { crate = "rustok-media" }
blog = { crate = "rustok-blog" }
ai_media_connector = { crate = "rustok-ai-media-connector", depends_on = ["media", "ai"], automatic_connector = true }
ai_blog_connector = { crate = "rustok-ai-blog-connector", depends_on = ["ai", "blog"], automatic_connector = true }
[settings]
default_enabled = ["media", "blog", "ai_blog_connector"]
"#;
    const TARGET: &str = r#"
schema = 2
[modules]
ai = { crate = "rustok-ai" }
media = { crate = "rustok-media" }
blog = { crate = "rustok-blog" }
[settings]
default_enabled = ["media", "blog"]
integration_defaults = { "ai.media_images" = false, "ai.blog_drafts" = true }
"#;
    const FIRST: &str = "4ad22d55-6cbc-42e3-a6a7-a98ace83d61c";
    const SECOND: &str = "1225cb18-7f1f-4216-a954-cb69186013bc";

    fn fixture(source: &str) -> Value {
        json!({
            "source_manifest_sha256": digest(source),
            "tenants": [
                {"tenant_id": FIRST, "ai_revision": 4, "ai_settings": {"unrelated": "do not echo", "media_images": "inherit"},
                 "retired_rows": [
                    {"slug": "ai_media_connector", "revision": 2, "enabled": null, "settings": {}},
                    {"slug": "ai_blog_connector", "revision": 9, "enabled": null, "settings": {}}
                 ]},
                {"tenant_id": SECOND, "ai_revision": 0, "ai_settings": null,
                 "retired_rows": [
                    {"slug": "ai_blog_connector", "revision": 11, "enabled": false, "settings": {}},
                    {"slug": "ai_media_connector", "revision": 12, "enabled": true, "settings": {}}
                 ]}
            ]
        })
    }

    #[test]
    fn keeps_profile_inheritance_and_explicit_choices_separate() {
        let input = fixture(SOURCE).to_string();
        let result = plan(SOURCE, TARGET, &input).unwrap();
        assert!(!result.inherited_defaults["ai.media_images"]);
        assert!(result.inherited_defaults["ai.blog_drafts"]);
        assert_eq!(result.tenants[FIRST].expected_ai_revision, 4);
        assert_eq!(
            result.tenants[FIRST].decisions["media_images"].intent,
            Intent::Inherit
        );
        assert_eq!(
            result.tenants[FIRST].decisions["blog_drafts"].intent,
            Intent::Inherit
        );
        assert_eq!(
            result.tenants[SECOND].decisions["blog_drafts"].intent,
            Intent::Disabled
        );
        assert_eq!(
            result.tenants[SECOND].decisions["media_images"].intent,
            Intent::Enabled
        );
        assert_eq!(
            result.tenants[SECOND].decisions["blog_drafts"].expected_retired_revision,
            11
        );
        assert_eq!(result.tenant_snapshot_sha256, digest(&input));
        let output = serde_json::to_string(&result).unwrap();
        assert!(!output.contains("do not echo") && !output.contains("settings"));
    }

    #[test]
    fn absent_retired_rows_do_not_invent_tenant_overrides() {
        let mut input = fixture(SOURCE);
        input["tenants"][0]["retired_rows"] = json!([]);
        input["tenants"][0]["ai_settings"] = json!({"blog_drafts": "disabled"});
        let result = plan(SOURCE, TARGET, &input.to_string()).unwrap();
        assert!(result.tenants[FIRST].decisions.is_empty());
        assert!(result.inherited_defaults["ai.blog_drafts"]);
    }

    #[test]
    fn blocks_drift_and_an_unreviewed_pair_activation() {
        let evidence = fixture(SOURCE).to_string();
        for bad_target in [
            TARGET.replace("\"ai.media_images\" = false", "\"ai.media_images\" = true"),
            TARGET.replace(
                "\"ai.blog_drafts\" = true",
                "\"ai.blog_drafts\" = true, \"ai.order_status\" = true",
            ),
            TARGET.replace(
                "default_enabled = [\"media\", \"blog\"]",
                "default_enabled = [\"blog\"]",
            ),
            TARGET
                .replace("blog = { crate = \"rustok-blog\" }\n", "")
                .replace(", \"blog\"", ""),
        ] {
            assert!(
                plan(SOURCE, &bad_target, &evidence).is_err(),
                "{bad_target}"
            );
        }
        let different_source = format!("{SOURCE}\n# Different reviewed bytes");
        assert!(plan(&different_source, TARGET, &evidence).is_err());
    }

    #[test]
    fn verifies_only_the_exact_review_and_inputs() {
        let evidence = fixture(SOURCE).to_string();
        let reviewed = render_review(&plan(SOURCE, TARGET, &evidence).unwrap()).unwrap();
        let recomputed = plan(SOURCE, TARGET, &evidence).unwrap();
        verify_review(&recomputed, &reviewed).unwrap();

        // Change a decision without changing the input digests or report layout.
        let altered = reviewed.replacen(r#""intent": "disabled""#, r#""intent": "enabled""#, 1);
        assert_ne!(altered, reviewed);
        assert!(verify_review(&recomputed, &altered).is_err());
        assert!(verify_review(&recomputed, reviewed.trim_end()).is_err());

        let new_source = format!("{SOURCE}\n# source changed");
        let new_target = format!("{TARGET}\n# target changed");
        let mut newer_snapshot = fixture(SOURCE);
        newer_snapshot["tenants"][0]["ai_revision"] = json!(5);
        for refreshed in [
            plan(&new_source, TARGET, &fixture(&new_source).to_string()).unwrap(),
            plan(SOURCE, &new_target, &evidence).unwrap(),
            plan(SOURCE, TARGET, &newer_snapshot.to_string()).unwrap(),
        ] {
            assert!(verify_review(&refreshed, &reviewed).is_err());
        }
    }

    #[test]
    fn blocks_ordinary_dependencies_on_retired_pairs() {
        let source = SOURCE.replace(
            "blog = { crate = \"rustok-blog\" }",
            "blog = { crate = \"rustok-blog\", depends_on = [\"ai_media_connector\"] }",
        );
        let err = plan(&source, TARGET, &fixture(&source).to_string())
            .err()
            .unwrap();
        assert!(err.to_string().contains("ordinary source module blog"));
    }

    #[test]
    fn fails_closed_on_scope_conflicts_and_malformed_evidence() {
        let changed = [
            (
                "/tenants/0/retired_rows/0/settings",
                json!({"unknown": true}),
            ),
            ("/tenants/0/ai_settings/media_images", json!("disabled")),
            ("/tenants/0/ai_settings/media_images", json!(true)),
            ("/tenants/0/retired_rows/0/enabled", json!("true")),
            (
                "/tenants/0/retired_rows/0/slug",
                json!("ai_order_connector"),
            ),
            ("/tenants/0/retired_rows/0/slug", json!("ai_blog_connector")),
            ("/tenants/0/tenant_id", json!(SECOND)),
            ("/tenants/0/tenant_id", json!(FIRST.to_uppercase())),
        ];
        for (path, value) in changed {
            let mut input = fixture(SOURCE);
            *input.pointer_mut(path).unwrap() = value;
            assert!(plan(SOURCE, TARGET, &input.to_string()).is_err(), "{path}");
        }
        let mut missing = fixture(SOURCE);
        missing["tenants"][0]["retired_rows"][0]
            .as_object_mut()
            .unwrap()
            .remove("enabled");
        assert!(plan(SOURCE, TARGET, &missing.to_string()).is_err());
    }
}
