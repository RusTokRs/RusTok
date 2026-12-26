//! Data-free projection of a reviewed native composition and a read-only
//! membership preview. This is not a verified installed release or tenant grant.

use crate::{pack::open_regular, valid_label};
use anyhow::{Context, Result, ensure};
use rustok_manifest::{
    ModuleSpec, ModulesManifest, Settings, parse_modules_manifest, validate_modules_manifest,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
};

const MAX_COMPOSITION_BYTES: u64 = 1024 * 1024;
const MAX_MODULES: usize = 256;
const MAX_MODULE_EDGES: usize = 256;

/// Only the non-secret module membership and declaration facts from the
/// canonical modules.toml model. Source paths, URLs, deployment settings,
/// integration defaults and tenant policy are intentionally not archived.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompositionPassport {
    pub declared_manifest_sha256: String,
    pub modules: Vec<DeclaredModule>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclaredModule {
    pub slug: String,
    pub crate_name: String,
    pub source: String,
    pub version: Option<String>,
    pub source_revision: Option<String>,
    pub runtime: String,
    pub required: bool,
    pub dependencies: Vec<String>,
    pub features: Vec<String>,
    /// Manifest default, not effective enablement or a tenant grant.
    /// None means no explicit default list was supplied.
    pub enabled_by_default: Option<bool>,
}

impl CompositionPassport {
    pub fn read(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        open_regular(path)?
            .take(MAX_COMPOSITION_BYTES + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_COMPOSITION_BYTES,
            "composition manifest too large"
        );
        Self::parse(&bytes)
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() as u64 <= MAX_COMPOSITION_BYTES,
            "composition manifest too large"
        );
        let manifest = parse_modules_manifest(std::str::from_utf8(bytes)?)
            .context("parse canonical modules.toml")?;
        validate_modules_manifest(&manifest).context("validate canonical module graph")?;
        let defaults = manifest
            .settings
            .as_ref()
            .and_then(|s| s.default_enabled.as_ref());
        let modules = manifest
            .modules
            .iter()
            .map(|(slug, spec)| DeclaredModule {
                slug: slug.clone(),
                crate_name: spec.crate_name.clone(),
                source: spec.source.clone(),
                version: spec.version.clone(),
                source_revision: spec.rev.clone(),
                runtime: spec.runtime.clone(),
                required: spec.required,
                dependencies: normalized(spec.depends_on.as_deref()),
                features: normalized(spec.features.as_deref()),
                enabled_by_default: if spec.required || spec.runtime == "extension" {
                    Some(true)
                } else {
                    defaults.map(|list| list.contains(slug))
                },
            })
            .collect();
        let passport = Self {
            declared_manifest_sha256: hex::encode(Sha256::digest(bytes)),
            modules,
        };
        passport.validate()?;
        Ok(passport)
    }

    /// Validate the archived projection using the original graph owner. The
    /// reconstructed value exists only for graph validation, not installation.
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.declared_manifest_sha256.len() == 64
                && self
                    .declared_manifest_sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "invalid declared composition digest"
        );
        ensure!(
            !self.modules.is_empty() && self.modules.len() <= MAX_MODULES,
            "invalid composition size"
        );
        ensure!(
            self.modules.windows(2).all(|w| w[0].slug < w[1].slug),
            "noncanonical or duplicate module inventory"
        );
        let mut graph = BTreeMap::new();
        let mut defaults = Vec::new();
        let mut optional_default_known = None;
        for module in &self.modules {
            ensure!(
                identifier(&module.crate_name, 128)
                    && matches!(
                        module.source.as_str(),
                        "path" | "git" | "registry" | "crates-io"
                    )
                    && module.version.as_ref().is_none_or(|v| version_label(v))
                    && module
                        .source_revision
                        .as_ref()
                        .is_none_or(|v| identifier(v, 128))
                    && matches!(module.runtime.as_str(), "module" | "extension"),
                "invalid declared module identity"
            );
            ensure!(
                canonical_edges(&module.dependencies) && canonical_edges(&module.features),
                "invalid declared module edges"
            );
            if module.required || module.runtime == "extension" {
                ensure!(
                    module.enabled_by_default == Some(true),
                    "always-on module has contradictory default"
                );
            } else {
                let known = module.enabled_by_default.is_some();
                ensure!(
                    optional_default_known.is_none_or(|previous| previous == known),
                    "inconsistent optional module defaults"
                );
                optional_default_known = Some(known);
            }
            if !module.required && module.enabled_by_default == Some(true) {
                defaults.push(module.slug.clone());
            }
            graph.insert(
                module.slug.clone(),
                ModuleSpec {
                    crate_name: module.crate_name.clone(),
                    source: module.source.clone(),
                    path: None,
                    required: module.required,
                    version: module.version.clone(),
                    git: None,
                    rev: module.source_revision.clone(),
                    depends_on: Some(module.dependencies.clone()),
                    features: Some(module.features.clone()),
                    runtime: module.runtime.clone(),
                },
            );
        }
        validate_modules_manifest(&ModulesManifest {
            schema: 2,
            app: "rustok-server".to_owned(),
            build: None,
            modules: graph,
            settings: Some(Settings {
                integration_defaults: BTreeMap::new(),
                default_enabled: Some(defaults),
            }),
        })
        .context("validate archived module graph")
    }
}

fn normalized(values: Option<&[String]>) -> Vec<String> {
    values
        .unwrap_or_default()
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn identifier(value: &str, max: usize) -> bool {
    valid_label(value, max)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+'))
}

fn version_label(value: &str) -> bool {
    valid_label(value, 128)
        && value.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'-' | b'_'
                        | b'.'
                        | b'+'
                        | b'='
                        | b'^'
                        | b'~'
                        | b'<'
                        | b'>'
                        | b'*'
                        | b','
                        | b' '
                )
        })
}

fn safe_token(value: &str, max: usize) -> bool {
    valid_label(value, max)
        && value.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b':' | b'/' | b'?')
        })
        && !value.contains("://")
}

fn canonical_edges(edges: &[String]) -> bool {
    edges.len() <= MAX_MODULE_EDGES
        && edges.iter().all(|value| safe_token(value, 128))
        && edges.windows(2).all(|w| w[0] < w[1])
}

#[derive(Debug, Serialize)]
pub struct RestoreCompositionPreview {
    pub source_manifest_sha256: String,
    pub target_manifest_sha256: String,
    /// All selected source owners count, including those disabled by default:
    /// disabled owners can still have retained data.
    pub missing_modules: Vec<String>,
    pub additional_target_modules: Vec<String>,
    pub target_default_disabled: Vec<String>,
    /// Only source-default-on modules that are target-default-off. These are
    /// suggestions for operator review, never enable or grant commands.
    pub enablement_candidates: Vec<String>,
    pub target_default_unknown: Vec<String>,
    pub declaration_changes: Vec<String>,
    pub unresolved_versions: Vec<String>,
    pub membership_complete: bool,
    /// Membership is not proof of release, runtime or schema compatibility.
    pub restore_authorized: bool,
}

pub fn preview(
    source: &CompositionPassport,
    target: &CompositionPassport,
) -> Result<RestoreCompositionPreview> {
    source.validate()?;
    target.validate()?;
    let source_by_slug: BTreeMap<_, _> = source
        .modules
        .iter()
        .map(|m| (m.slug.as_str(), m))
        .collect();
    let target_by_slug: BTreeMap<_, _> = target
        .modules
        .iter()
        .map(|m| (m.slug.as_str(), m))
        .collect();
    let mut report = RestoreCompositionPreview {
        source_manifest_sha256: source.declared_manifest_sha256.clone(),
        target_manifest_sha256: target.declared_manifest_sha256.clone(),
        missing_modules: vec![],
        additional_target_modules: target_by_slug
            .keys()
            .filter(|slug| !source_by_slug.contains_key(*slug))
            .map(|s| (*s).to_owned())
            .collect(),
        target_default_disabled: vec![],
        enablement_candidates: vec![],
        target_default_unknown: vec![],
        declaration_changes: vec![],
        unresolved_versions: vec![],
        membership_complete: false,
        restore_authorized: false,
    };
    for (slug, from) in source_by_slug {
        let Some(to) = target_by_slug.get(slug) else {
            report.missing_modules.push(slug.to_owned());
            continue;
        };
        match to.enabled_by_default {
            Some(false) => {
                report.target_default_disabled.push(slug.to_owned());
                if from.enabled_by_default == Some(true) {
                    report.enablement_candidates.push(slug.to_owned());
                }
            }
            None => report.target_default_unknown.push(slug.to_owned()),
            Some(true) => {}
        }
        if from.version.is_none() || to.version.is_none() {
            report.unresolved_versions.push(slug.to_owned());
        }
        if from.crate_name != to.crate_name
            || from.source != to.source
            || from.source_revision != to.source_revision
            || from.runtime != to.runtime
            || from.required != to.required
            || from.dependencies != to.dependencies
            || from.features != to.features
            || matches!((&from.version, &to.version), (Some(a), Some(b)) if a != b)
        {
            report.declaration_changes.push(slug.to_owned());
        }
    }
    report.membership_complete = report.missing_modules.is_empty();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewed_digital_case_to_content_reports_missing_and_disabled() {
        let digital =
            CompositionPassport::parse(include_bytes!("../../../../modules.digital-case.toml"))
                .unwrap();
        let content =
            CompositionPassport::parse(include_bytes!("../../../../modules.content.toml")).unwrap();
        let report = preview(&digital, &content).unwrap();
        assert_eq!(
            report.missing_modules,
            ["accounting", "digital_key", "digiseller_connector"]
        );
        assert_eq!(report.enablement_candidates, ["flex", "media"]);
        assert_eq!(report.target_default_disabled, ["flex", "media"]);
        assert!(
            report
                .additional_target_modules
                .contains(&"blog".to_owned())
        );
        assert!(!report.membership_complete && !report.restore_authorized);
        let same = preview(&digital, &digital).unwrap();
        assert!(same.membership_complete && !same.restore_authorized);
        assert!(same.missing_modules.is_empty() && same.declaration_changes.is_empty());
        assert!(!same.unresolved_versions.is_empty());
    }

    #[test]
    fn preview_reports_definition_drift_and_rejects_invalid_projection() {
        let mut source = CompositionPassport::parse(b"schema=2\n[modules]\nblog={crate='rustok-blog',version='0.1.0'}\n[settings]\ndefault_enabled=['blog']\n").unwrap();
        let target = CompositionPassport::parse(b"schema=2\n[modules]\nblog={crate='rustok-blog',version='0.2.0'}\n[settings]\ndefault_enabled=[]\n").unwrap();
        let report = preview(&source, &target).unwrap();
        assert_eq!(report.declaration_changes, ["blog"]);
        assert_eq!(report.enablement_candidates, ["blog"]);
        assert!(report.membership_complete && !report.restore_authorized);
        let superset = CompositionPassport::parse(b"schema=2\n[modules]\nblog={crate='rustok-blog',version='0.1.0'}\nmedia={crate='rustok-media'}\n[settings]\ndefault_enabled=['blog']").unwrap();
        let superset_report = preview(&source, &superset).unwrap();
        assert!(superset_report.membership_complete && !superset_report.restore_authorized);
        assert_eq!(superset_report.additional_target_modules, ["media"]);
        source.modules.push(source.modules[0].clone());
        assert!(preview(&source, &target).is_err());
        assert!(
            CompositionPassport::parse(
                b"schema=2\n[modules]\nblog={crate='rustok-blog',depends_on=['missing']}"
            )
            .is_err()
        );
    }

    #[test]
    fn unknown_default_is_not_inferred_as_disabled_or_granted() {
        let source = CompositionPassport::parse(b"schema=2\n[modules]\nblog={crate='rustok-blog'}\n[settings]\ndefault_enabled=['blog']").unwrap();
        let target =
            CompositionPassport::parse(b"schema=2\n[modules]\nblog={crate='rustok-blog'}").unwrap();
        let report = preview(&source, &target).unwrap();
        assert_eq!(report.target_default_unknown, ["blog"]);
        assert!(report.enablement_candidates.is_empty());
        assert!(!report.restore_authorized);
    }
}
