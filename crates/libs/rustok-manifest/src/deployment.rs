//! Package-owned dependency evidence for a reviewed deployment selection.

use crate::{
    ManifestError, ModulePackageManifest, ModulesManifest, Result, is_valid_module_slug,
    parse_module_package_manifest, parse_package_corequisites, validate_modules_manifest,
};
use semver::{Version, VersionReq};
use std::collections::{BTreeMap, BTreeSet};

/// The caller supplies the package facts from the exact source it intends to
/// build. Neither the manifest membership nor tenant defaults are evidence
/// that an absent package has no requirements.
pub struct DeploymentPackage {
    pub manifest: ModulePackageManifest,
    pub corequisites: BTreeMap<String, String>,
}

impl DeploymentPackage {
    pub fn parse(raw: &str) -> Result<Self> {
        Ok(Self {
            manifest: parse_module_package_manifest(raw)?,
            corequisites: parse_package_corequisites(raw)
                .map_err(|error| ManifestError::TomlParse("package co-requisites".into(), error))?,
        })
    }
}

/// Validate all selected package identities, version pins, ordinary dependencies
/// and deployment co-requisites. Co-requisites constrain membership, not
/// dependency order or tenant activation. Package discovery remains with callers.
pub fn validate_deployment_selection(
    manifest: &ModulesManifest,
    packages: &BTreeMap<String, DeploymentPackage>,
) -> Result<()> {
    validate_modules_manifest(manifest)?;
    let invalid = ManifestError::Validation;
    let mut versions = BTreeMap::new();

    for (slug, spec) in &manifest.modules {
        let package = packages
            .get(slug)
            .ok_or_else(|| invalid(format!("Module '{slug}' package evidence is missing")))?;
        let metadata = &package.manifest.module;
        if metadata.slug != *slug || metadata.runtime != spec.runtime {
            return Err(invalid(format!(
                "Module '{slug}' package identity mismatch"
            )));
        }
        let version = Version::parse(&metadata.version).map_err(|error| {
            invalid(format!(
                "Module '{slug}' package version is invalid: {error}"
            ))
        })?;
        if let Some(pin) = &spec.version {
            let pinned = Version::parse(pin).map_err(|error| {
                invalid(format!(
                    "Module '{slug}' selected version is invalid: {error}"
                ))
            })?;
            if pinned != version {
                return Err(invalid(format!(
                    "Module '{slug}' selects version {pinned}, but package version is {version}"
                )));
            }
        }
        versions.insert(slug.as_str(), version);
    }

    for (slug, spec) in &manifest.modules {
        let package = &packages[slug];
        let declared: BTreeSet<_> = spec
            .depends_on
            .iter()
            .flatten()
            .map(String::as_str)
            .collect();
        let ordinary: BTreeSet<_> = package
            .manifest
            .dependencies
            .keys()
            .map(String::as_str)
            .collect();
        if declared != ordinary {
            return Err(invalid(format!(
                "Module '{slug}' package dependency mismatch: declared {declared:?}, package {ordinary:?}"
            )));
        }

        for (dependency, contract) in &package.manifest.dependencies {
            check_requirement(
                slug,
                dependency,
                contract.version_req.as_deref(),
                &versions,
                "dependency",
            )?;
        }
        for (provider, requirement) in &package.corequisites {
            if !is_valid_module_slug(provider)
                || provider == slug
                || ordinary.contains(provider.as_str())
            {
                return Err(invalid(format!(
                    "Module '{slug}' declares invalid or duplicate deployment co-requisite '{provider}'"
                )));
            }
            check_requirement(
                slug,
                provider,
                Some(requirement),
                &versions,
                "deployment co-requisite",
            )?;
        }
    }
    Ok(())
}

fn check_requirement(
    consumer: &str,
    provider: &str,
    requirement: Option<&str>,
    versions: &BTreeMap<&str, Version>,
    kind: &str,
) -> Result<()> {
    let selected = versions.get(provider).ok_or_else(|| {
        ManifestError::Validation(format!(
            "Module '{consumer}' requires missing {kind} '{provider}'"
        ))
    })?;
    if let Some(requirement) = requirement {
        let parsed = VersionReq::parse(requirement).map_err(|error| {
            ManifestError::Validation(format!(
                "Module '{consumer}' has invalid {kind} '{provider}' version requirement '{requirement}': {error}"
            ))
        })?;
        if !parsed.matches(selected) {
            return Err(ManifestError::Validation(format!(
                "Module '{consumer}' requires {kind} '{provider}' version {requirement}, but selected {selected}"
            )));
        }
    }
    Ok(())
}
