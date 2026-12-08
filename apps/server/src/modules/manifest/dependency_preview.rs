//! Read-only dependency impact for native platform composition changes.

use std::collections::{BTreeSet, HashMap};

use super::{
    ManifestError, ManifestManager, ManifestModuleSpec, ModulesManifest,
    apply_module_package_manifest, builtin_module_catalog, resolve_module_specs,
};

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ModuleDependencyImpact {
    pub missing_dependencies: Vec<String>,
    pub blocking_dependents: Vec<String>,
    pub retained_dependencies: Vec<String>,
}

impl ManifestManager {
    pub(crate) fn preview_install_dependencies(
        manifest: &ModulesManifest,
        slug: &str,
    ) -> Result<ModuleDependencyImpact, ManifestError> {
        if manifest.modules.contains_key(slug) {
            return Err(ManifestError::ModuleAlreadyInstalled(slug.to_owned()));
        }
        let catalog = builtin_module_catalog();
        let spec = catalog
            .get(slug)
            .ok_or_else(|| ManifestError::UnknownModule(slug.to_owned()))?;
        let root = apply_module_package_manifest(slug, spec)?;
        let installed = resolve_module_specs(manifest)?;
        Ok(ModuleDependencyImpact {
            missing_dependencies: dependency_closure(slug, &root, |dependency| {
                if let Some(spec) = installed.get(dependency) {
                    return Ok(spec.depends_on.clone());
                }
                catalog
                    .get(dependency)
                    .map(|spec| {
                        apply_module_package_manifest(dependency, spec)
                            .map(|resolved| resolved.depends_on)
                    })
                    .transpose()
                    .map(Option::unwrap_or_default)
            })?
            .into_iter()
            .filter(|dependency| !manifest.modules.contains_key(dependency))
            .collect(),
            ..Default::default()
        })
    }

    pub(crate) fn preview_uninstall_dependencies(
        manifest: &ModulesManifest,
        slug: &str,
    ) -> Result<ModuleDependencyImpact, ManifestError> {
        let spec = manifest
            .modules
            .get(slug)
            .ok_or_else(|| ManifestError::ModuleNotInstalled(slug.to_owned()))?;
        if spec.required {
            return Err(ManifestError::RequiredModule(slug.to_owned()));
        }
        let installed = resolve_module_specs(manifest)?;
        let root = installed
            .get(slug)
            .ok_or_else(|| ManifestError::ModuleNotInstalled(slug.to_owned()))?;
        Ok(ModuleDependencyImpact {
            blocking_dependents: installed_dependents(&installed, slug),
            retained_dependencies: dependency_closure(slug, root, |dependency| {
                Ok(installed
                    .get(dependency)
                    .map(|spec| spec.depends_on.clone())
                    .unwrap_or_default())
            })?
            .into_iter()
            .filter(|dependency| manifest.modules.contains_key(dependency))
            .collect(),
            ..Default::default()
        })
    }
}

/// Keep the preview and the mutation's mandatory dependency guard identical.
pub(super) fn installed_dependents(
    installed: &HashMap<String, ManifestModuleSpec>,
    slug: &str,
) -> Vec<String> {
    let mut dependents = installed
        .iter()
        .filter(|(candidate, spec)| {
            candidate.as_str() != slug && spec.depends_on.iter().any(|dep| dep == slug)
        })
        .map(|(candidate, _)| candidate.clone())
        .collect::<Vec<_>>();
    dependents.sort();
    dependents
}

fn dependency_closure(
    slug: &str,
    root: &ManifestModuleSpec,
    lookup: impl Fn(&str) -> Result<Vec<String>, ManifestError>,
) -> Result<BTreeSet<String>, ManifestError> {
    let mut seen = BTreeSet::from([slug.to_owned()]);
    let mut pending = root.depends_on.clone();
    while let Some(dependency) = pending.pop() {
        if seen.insert(dependency.clone()) {
            pending.extend(lookup(&dependency)?);
        }
    }
    seen.remove(slug);
    Ok(seen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_reports_transitive_missing_dependencies_without_duplicates() {
        let mut manifest = ManifestManager::load().unwrap();
        for slug in ["product", "product_relations", "taxonomy"] {
            manifest.modules.remove(slug);
        }
        let preview =
            ManifestManager::preview_install_dependencies(&manifest, "product_relations").unwrap();
        assert_eq!(preview.missing_dependencies, ["product", "taxonomy"]);
        assert!(preview.blocking_dependents.is_empty());
    }

    #[test]
    fn docs_reports_missing_flex_and_uninstall_does_not_remove_flex() {
        let manifest = ManifestManager::load().unwrap();
        let docs = ManifestManager::preview_uninstall_dependencies(&manifest, "docs").unwrap();
        assert_eq!(docs.retained_dependencies, ["flex"]);
        let flex = ManifestManager::preview_uninstall_dependencies(&manifest, "flex").unwrap();
        assert_eq!(flex.blocking_dependents, ["docs"]);
        let mut without = manifest.clone();
        without.modules.remove("docs");
        without.modules.remove("flex");
        let preview = ManifestManager::preview_install_dependencies(&without, "docs").unwrap();
        assert_eq!(preview.missing_dependencies, ["flex"]);
    }

    #[test]
    fn removing_blog_retains_taxonomy_and_removing_taxonomy_reports_consumers() {
        let manifest = ManifestManager::load().unwrap();
        let blog = ManifestManager::preview_uninstall_dependencies(&manifest, "blog").unwrap();
        assert!(blog.blocking_dependents.is_empty());
        assert_eq!(
            blog.retained_dependencies,
            ["channel", "content", "events", "taxonomy"]
        );
        let taxonomy =
            ManifestManager::preview_uninstall_dependencies(&manifest, "taxonomy").unwrap();
        assert_eq!(
            taxonomy.blocking_dependents,
            ["blog", "forum", "product", "profiles"]
        );
        let mut same_manifest = manifest.clone();
        let error = ManifestManager::uninstall_module(&mut same_manifest, "taxonomy").unwrap_err();
        assert!(
            matches!(error, ManifestError::HasDependents { dependents, .. } if dependents == taxonomy.blocking_dependents.join(", "))
        );
        assert!(same_manifest.modules.contains_key("taxonomy"));
    }
}
