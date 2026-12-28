//! Pure owner validation for registry publish bundles.

use serde::{Deserialize, Serialize};

use crate::{
    MODULE_ARTIFACT_SOURCE_MANIFEST_FILE, ModuleArtifactDescriptor, ModuleArtifactSourceManifest,
    ModuleExternalArtifactIdentity, ModulePublicationArtifactOrigin,
    ModulePublishValidationContract,
};

/// Maximum accepted serialized publish bundle size. The bundle carries only
/// registry metadata and bounded manifest text, never an executable payload.
pub const MODULE_PUBLISH_ARTIFACT_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Maximum text size for any embedded TOML manifest in a publish bundle.
pub const MODULE_PUBLISH_ARTIFACT_MANIFEST_MAX_BYTES: usize = 256 * 1024;
/// Maximum serialized canonical workspace accepted for an Alloy-authored
/// artifact. The exact bytes still have to match the reviewed source digest at
/// the owner staging boundary.
pub const MODULE_PUBLISH_ALLOY_WORKSPACE_MAX_BYTES: usize = 1024 * 1024;

/// Required `artifact_type` for an uploaded registry publish bundle.
pub const MODULE_PUBLISH_BUNDLE_TYPE: &str = "rustok-module-publish-bundle";
/// Canonical media type for the bounded registry metadata bundle.
pub const MODULE_PUBLISH_BUNDLE_CONTENT_TYPE: &str = "application/json";

/// Content-free validation evidence suitable for durable governance events.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModulePublishBundleValidation {
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
}

/// Current authoring files embedded in the bounded registry metadata bundle.
/// Executable Component bytes are published and addressed separately in OCI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModulePublishBundleFiles {
    pub source_manifest: String,
    pub crate_manifest: String,
    pub admin_manifest: Option<String>,
    pub storefront_manifest: Option<String>,
}

/// Builds the one canonical metadata bundle and immediately validates the
/// serialized representation against the same owner contract used by the
/// isolated registry-validation worker.
pub fn build_module_publish_bundle(
    contract: &ModulePublishValidationContract,
    files: ModulePublishBundleFiles,
) -> Result<Vec<u8>, ModulePublishBundleValidation> {
    build_publish_bundle(contract, files, None)
}

/// The author-signed metadata bundle pins the independently distributed OCI
/// manifest, executable digest and finalized descriptor identity.
pub fn build_external_module_publish_bundle(
    contract: &ModulePublishValidationContract,
    files: ModulePublishBundleFiles,
    artifact: ModuleExternalArtifactIdentity,
) -> Result<Vec<u8>, ModulePublishBundleValidation> {
    build_publish_bundle(contract, files, Some(artifact))
}

fn build_publish_bundle(
    contract: &ModulePublishValidationContract,
    files: ModulePublishBundleFiles,
    external_artifact: Option<ModuleExternalArtifactIdentity>,
) -> Result<Vec<u8>, ModulePublishBundleValidation> {
    let external = external_artifact.is_some();
    let bundle = Bundle {
        schema_version: 1,
        external_artifact,
        artifact_type: MODULE_PUBLISH_BUNDLE_TYPE.to_string(),
        module: BundleModule {
            slug: contract.slug.clone(),
            version: contract.version.clone(),
            crate_name: contract.crate_name.clone(),
            module_name: contract.module_name.clone(),
            module_description: contract.module_description.clone(),
            ownership: contract.ownership.clone(),
            trust_level: contract.trust_level.clone(),
            license: contract.license.clone(),
            module_entry_type: contract.entry_type.clone(),
            marketplace: BundleMarketplace {
                category: contract.marketplace_category.clone(),
                tags: normalize_string_list(&contract.marketplace_tags),
            },
            ui_packages: BundleUiPackages {
                admin: contract
                    .admin_ui_crate_name
                    .as_ref()
                    .map(|crate_name| BundleUiPackage {
                        crate_name: crate_name.clone(),
                    }),
                storefront: contract
                    .storefront_ui_crate_name
                    .as_ref()
                    .map(|crate_name| BundleUiPackage {
                        crate_name: crate_name.clone(),
                    }),
                admin_support: contract
                    .admin_support_crate_name
                    .as_ref()
                    .map(|crate_name| BundleUiPackage {
                        crate_name: crate_name.clone(),
                    }),
                storefront_support: contract.storefront_support_crate_name.as_ref().map(
                    |crate_name| BundleUiPackage {
                        crate_name: crate_name.clone(),
                    },
                ),
            },
        },
        files: BundleFiles {
            source_manifest: Some(files.source_manifest),
            crate_manifest: Some(files.crate_manifest),
            admin_manifest: files.admin_manifest,
            storefront_manifest: files.storefront_manifest,
        },
    };
    let bytes = match serde_json::to_vec(&bundle) {
        Ok(bytes) => bytes,
        Err(_) => {
            return Err(ModulePublishBundleValidation {
                warnings: Vec::new(),
                errors: vec!["Registry publish bundle serialization failed.".to_string()],
            });
        }
    };
    let validation = validate_metadata_bundle(
        contract,
        MODULE_PUBLISH_BUNDLE_CONTENT_TYPE,
        &bytes,
        external,
    );
    if validation.errors.is_empty() {
        Ok(bytes)
    } else {
        Err(validation)
    }
}

/// Validates the delivery representation selected by immutable artifact
/// origin. Platform-built and external artifacts retain the registry metadata
/// bundle contract; Alloy-authored releases carry the executable canonical
/// workspace whose exact digest is later bound to reviewed source evidence.
pub fn validate_module_publish_artifact(
    artifact_origin: ModulePublicationArtifactOrigin,
    contract: &ModulePublishValidationContract,
    alloy_descriptor: Option<&ModuleArtifactDescriptor>,
    content_type: &str,
    bytes: &[u8],
) -> ModulePublishBundleValidation {
    match artifact_origin {
        ModulePublicationArtifactOrigin::AlloyAuthored => {
            validate_alloy_workspace_delivery(contract, alloy_descriptor, content_type, bytes)
        }
        ModulePublicationArtifactOrigin::PlatformBuilt => {
            validate_module_publish_bundle(contract, content_type, bytes)
        }
        ModulePublicationArtifactOrigin::ExternalPrebuilt => {
            validate_metadata_bundle(contract, content_type, bytes, true)
        }
    }
}

fn validate_alloy_workspace_delivery(
    contract: &ModulePublishValidationContract,
    descriptor: Option<&ModuleArtifactDescriptor>,
    content_type: &str,
    bytes: &[u8],
) -> ModulePublishBundleValidation {
    let mut validation = ModulePublishBundleValidation::default();
    let Some(descriptor) = descriptor else {
        validation.errors.push(
            "Alloy workspace artifact is missing its immutable owner receipt descriptor."
                .to_string(),
        );
        return validation;
    };
    if descriptor.validate().is_err()
        || descriptor.slug != contract.slug
        || descriptor.version != contract.version
        || descriptor.payload_kind != crate::ArtifactPayloadKind::Rhai
        || descriptor.module_kind != crate::ArtifactModuleKind::Optional
        || descriptor.runtime_abi != rustok_sandbox::RHAI_SANDBOX_RUNTIME_ABI
    {
        validation.errors.push(
            "Alloy workspace artifact descriptor does not match the immutable publish contract."
                .to_string(),
        );
        return validation;
    }
    if bytes.len() > MODULE_PUBLISH_ALLOY_WORKSPACE_MAX_BYTES {
        validation.errors.push(format!(
            "Alloy workspace artifact exceeds the {} byte validation limit.",
            MODULE_PUBLISH_ALLOY_WORKSPACE_MAX_BYTES
        ));
        return validation;
    }
    if content_type != rustok_sandbox::RHAI_WORKSPACE_MEDIA_TYPE {
        validation
            .errors
            .push("Alloy workspace artifact content type is unsupported.".to_string());
        return validation;
    }
    let workspace = match serde_json::from_slice::<rustok_sandbox::RhaiWorkspace>(bytes) {
        Ok(workspace) => workspace,
        _ => {
            validation
                .errors
                .push("Alloy workspace artifact is not a valid canonical workspace.".to_string());
            return validation;
        }
    };
    let canonical_bytes = match workspace.canonical_bytes() {
        Ok(canonical_bytes) => canonical_bytes,
        Err(_) => {
            validation
                .errors
                .push("Alloy workspace artifact is not a valid canonical workspace.".to_string());
            return validation;
        }
    };
    if canonical_bytes != bytes {
        validation
            .errors
            .push("Alloy workspace artifact bytes are not in canonical form.".to_string());
        return validation;
    }
    let digest = match workspace.digest() {
        Ok(digest) => digest,
        Err(_) => {
            validation
                .errors
                .push("Alloy workspace artifact digest could not be verified.".to_string());
            return validation;
        }
    };
    if descriptor.artifact_digest != digest || descriptor.entrypoint != workspace.entrypoint {
        validation
            .errors
            .push("Alloy workspace artifact does not match its immutable descriptor.".to_string());
        return validation;
    }
    if workspace
        .validate_declared_capabilities(&descriptor.capabilities)
        .is_err()
    {
        validation.errors.push(
            "Alloy workspace artifact capabilities do not match its immutable descriptor."
                .to_string(),
        );
    }
    validation
}

#[derive(Debug, Serialize, Deserialize)]
struct Bundle {
    schema_version: u32,
    artifact_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    external_artifact: Option<ModuleExternalArtifactIdentity>,
    module: BundleModule,
    files: BundleFiles,
}

#[derive(Debug, Serialize, Deserialize)]
struct BundleModule {
    slug: String,
    version: String,
    crate_name: String,
    module_name: String,
    module_description: String,
    ownership: String,
    trust_level: String,
    license: String,
    module_entry_type: Option<String>,
    marketplace: BundleMarketplace,
    ui_packages: BundleUiPackages,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct BundleMarketplace {
    category: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct BundleUiPackages {
    admin: Option<BundleUiPackage>,
    storefront: Option<BundleUiPackage>,
    #[serde(default)]
    admin_support: Option<BundleUiPackage>,
    #[serde(default)]
    storefront_support: Option<BundleUiPackage>,
}

#[derive(Debug, Serialize, Deserialize)]
struct BundleUiPackage {
    crate_name: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct BundleFiles {
    #[serde(rename = "module-artifact.json")]
    source_manifest: Option<String>,
    #[serde(rename = "Cargo.toml")]
    crate_manifest: Option<String>,
    #[serde(rename = "admin/Cargo.toml")]
    admin_manifest: Option<String>,
    #[serde(rename = "storefront/Cargo.toml")]
    storefront_manifest: Option<String>,
}

/// Validates an uploaded artifact against immutable owner-supplied request
/// facts. Diagnostics deliberately never include untrusted bundle text.
pub fn validate_module_publish_bundle(
    contract: &ModulePublishValidationContract,
    content_type: &str,
    bytes: &[u8],
) -> ModulePublishBundleValidation {
    validate_metadata_bundle(contract, content_type, bytes, false)
}

fn validate_metadata_bundle(
    contract: &ModulePublishValidationContract,
    content_type: &str,
    bytes: &[u8],
    external: bool,
) -> ModulePublishBundleValidation {
    let mut validation = ModulePublishBundleValidation::default();
    if bytes.len() > MODULE_PUBLISH_ARTIFACT_MAX_BYTES {
        validation.errors.push(format!(
            "Artifact bundle exceeds the {} byte validation limit.",
            MODULE_PUBLISH_ARTIFACT_MAX_BYTES
        ));
        return validation;
    }
    if !content_type.eq_ignore_ascii_case("application/json") {
        validation.warnings.push(
            "Artifact upload content type is accepted, but application/json is the canonical bundle content type."
                .to_string(),
        );
    }
    let bundle = match serde_json::from_slice::<Bundle>(bytes) {
        Ok(bundle) => bundle,
        Err(_) => {
            validation.errors.push(
                "Artifact bundle is not valid JSON for the registry publish contract.".to_string(),
            );
            return validation;
        }
    };
    if bundle.schema_version != 1 {
        validation
            .errors
            .push("Artifact bundle schema_version is unsupported.".to_string());
    }
    if bundle.artifact_type != MODULE_PUBLISH_BUNDLE_TYPE {
        validation
            .errors
            .push("Artifact bundle type is unsupported.".to_string());
    }
    validate_module_contract(contract, &bundle, &mut validation);
    validate_file_contract(contract, &bundle, &mut validation);
    if external {
        if checked_external_identity(&bundle).is_none() {
            validation.errors.push("External prebuilt bundle must pin the exact OCI manifest, executable and finalized descriptor.".into());
        }
        if !content_type.eq_ignore_ascii_case(MODULE_PUBLISH_BUNDLE_CONTENT_TYPE) {
            validation
                .errors
                .push("External prebuilt metadata must use application/json.".into());
        }
    } else if bundle.external_artifact.is_some() {
        validation
            .errors
            .push("Only external prebuilt publication may declare external OCI identity.".into());
    }
    dedupe(&mut validation.warnings);
    dedupe(&mut validation.errors);
    validation
}

/// Reads the same validated author-signed identity for the external worker.
/// It cannot be inferred from the JSON attachment checksum.
pub fn external_artifact_identity_from_bundle(
    bytes: &[u8],
) -> Option<ModuleExternalArtifactIdentity> {
    if bytes.len() > MODULE_PUBLISH_ARTIFACT_MAX_BYTES {
        return None;
    }
    let bundle: Bundle = serde_json::from_slice(bytes).ok()?;
    if bundle.schema_version != 1 || bundle.artifact_type != MODULE_PUBLISH_BUNDLE_TYPE {
        return None;
    }
    checked_external_identity(&bundle)
}

fn checked_external_identity(bundle: &Bundle) -> Option<ModuleExternalArtifactIdentity> {
    let identity = bundle.external_artifact.as_ref()?;
    identity.validate().ok()?;
    let manifest =
        ModuleArtifactSourceManifest::parse(bundle.files.source_manifest.as_deref()?.as_bytes())
            .ok()?;
    let descriptor = manifest.finalize(identity.payload_digest.clone()).ok()?;
    if descriptor.slug != bundle.module.slug
        || descriptor.version != bundle.module.version
        || descriptor.payload_kind == crate::ArtifactPayloadKind::StaticPromoted
        || crate::canonical_artifact_descriptor_digest(&descriptor) != identity.descriptor_digest
    {
        return None;
    }
    Some(identity.clone())
}

fn validate_module_contract(
    contract: &ModulePublishValidationContract,
    bundle: &Bundle,
    validation: &mut ModulePublishBundleValidation,
) {
    validate_exact(
        "module.slug",
        &bundle.module.slug,
        &contract.slug,
        validation,
    );
    validate_exact(
        "module.version",
        &bundle.module.version,
        &contract.version,
        validation,
    );
    validate_exact(
        "module.crate_name",
        &bundle.module.crate_name,
        &contract.crate_name,
        validation,
    );
    validate_exact(
        "module.name",
        &bundle.module.module_name,
        &contract.module_name,
        validation,
    );
    validate_exact(
        "module.description",
        &bundle.module.module_description,
        &contract.module_description,
        validation,
    );
    validate_exact(
        "module.ownership",
        &bundle.module.ownership,
        &contract.ownership,
        validation,
    );
    validate_exact(
        "module.trust_level",
        &bundle.module.trust_level,
        &contract.trust_level,
        validation,
    );
    validate_exact(
        "module.license",
        &bundle.module.license,
        &contract.license,
        validation,
    );
    validate_optional(
        "module.entry_type",
        bundle.module.module_entry_type.as_deref(),
        contract.entry_type.as_deref(),
        validation,
    );
    validate_optional(
        "module.marketplace.category",
        bundle.module.marketplace.category.as_deref(),
        contract.marketplace_category.as_deref(),
        validation,
    );
    if normalize_string_list(&bundle.module.marketplace.tags)
        != normalize_string_list(&contract.marketplace_tags)
    {
        validation.errors.push(
            "Artifact bundle module.marketplace.tags does not match the publish request."
                .to_string(),
        );
    }
    validate_optional(
        "module.ui_packages.admin.crate_name",
        bundle
            .module
            .ui_packages
            .admin
            .as_ref()
            .map(|ui| ui.crate_name.as_str()),
        contract.admin_ui_crate_name.as_deref(),
        validation,
    );
    validate_optional(
        "module.ui_packages.storefront.crate_name",
        bundle
            .module
            .ui_packages
            .storefront
            .as_ref()
            .map(|ui| ui.crate_name.as_str()),
        contract.storefront_ui_crate_name.as_deref(),
        validation,
    );
    validate_optional(
        "module.ui_packages.admin_support.crate_name",
        bundle
            .module
            .ui_packages
            .admin_support
            .as_ref()
            .map(|ui| ui.crate_name.as_str()),
        contract.admin_support_crate_name.as_deref(),
        validation,
    );
    validate_optional(
        "module.ui_packages.storefront_support.crate_name",
        bundle
            .module
            .ui_packages
            .storefront_support
            .as_ref()
            .map(|ui| ui.crate_name.as_str()),
        contract.storefront_support_crate_name.as_deref(),
        validation,
    );
}

fn validate_file_contract(
    contract: &ModulePublishValidationContract,
    bundle: &Bundle,
    validation: &mut ModulePublishBundleValidation,
) {
    let source_manifest = require_file(
        MODULE_ARTIFACT_SOURCE_MANIFEST_FILE,
        bundle.files.source_manifest.as_deref(),
        validation,
    );
    let crate_manifest = require_file(
        "Cargo.toml",
        bundle.files.crate_manifest.as_deref(),
        validation,
    );
    let admin_manifest = optional_file(
        "admin/Cargo.toml",
        bundle.files.admin_manifest.as_deref(),
        validation,
    );
    let storefront_manifest = optional_file(
        "storefront/Cargo.toml",
        bundle.files.storefront_manifest.as_deref(),
        validation,
    );
    validate_ui_file_presence(
        "admin/Cargo.toml",
        contract.admin_ui_crate_name.is_some() || contract.admin_support_crate_name.is_some(),
        admin_manifest.is_some(),
        validation,
    );
    validate_ui_file_presence(
        "storefront/Cargo.toml",
        contract.storefront_ui_crate_name.is_some()
            || contract.storefront_support_crate_name.is_some(),
        storefront_manifest.is_some(),
        validation,
    );
    if let Some(source) = source_manifest {
        validate_source_manifest(source, contract, validation);
    }
    if let Some(source) = crate_manifest {
        validate_cargo_manifest(
            "Cargo.toml",
            source,
            &contract.crate_name,
            &contract.version,
            Some(&contract.license),
            validation,
        );
    }
    let admin_crate_name = contract
        .admin_ui_crate_name
        .as_ref()
        .or(contract.admin_support_crate_name.as_ref());
    if let (Some(crate_name), Some(source)) = (admin_crate_name, admin_manifest) {
        validate_cargo_manifest(
            "admin/Cargo.toml",
            source,
            crate_name,
            &contract.version,
            None,
            validation,
        );
    }
    let storefront_crate_name = contract
        .storefront_ui_crate_name
        .as_ref()
        .or(contract.storefront_support_crate_name.as_ref());
    if let (Some(crate_name), Some(source)) = (storefront_crate_name, storefront_manifest) {
        validate_cargo_manifest(
            "storefront/Cargo.toml",
            source,
            crate_name,
            &contract.version,
            None,
            validation,
        );
    }
}

fn validate_ui_file_presence(
    label: &str,
    declared: bool,
    present: bool,
    validation: &mut ModulePublishBundleValidation,
) {
    match (declared, present) {
        (true, false) => validation.errors.push(format!(
            "Artifact bundle must include {label} because the publish request declares that UI package."
        )),
        (false, true) => validation.errors.push(format!(
            "Artifact bundle includes {label}, but the publish request does not declare that UI package."
        )),
        _ => {}
    }
}

fn validate_source_manifest(
    source: &str,
    contract: &ModulePublishValidationContract,
    validation: &mut ModulePublishBundleValidation,
) {
    let manifest = match ModuleArtifactSourceManifest::parse(source.as_bytes()) {
        Ok(manifest) => manifest,
        Err(_) => {
            validation.errors.push(format!(
                "Artifact file {MODULE_ARTIFACT_SOURCE_MANIFEST_FILE} is not a valid current source manifest."
            ));
            return;
        }
    };
    if manifest.slug() != contract.slug {
        validation
            .errors
            .push("Artifact source manifest slug does not match the publish request.".to_string());
    }
    if manifest.version() != contract.version {
        validation.errors.push(
            "Artifact source manifest version does not match the publish request.".to_string(),
        );
    }
}

fn validate_cargo_manifest(
    label: &str,
    source: &str,
    expected_name: &str,
    expected_version: &str,
    expected_license: Option<&str>,
    validation: &mut ModulePublishBundleValidation,
) {
    let manifest = match source.parse::<toml::Table>() {
        Ok(manifest) => toml::Value::Table(manifest),
        Err(_) => {
            validation
                .errors
                .push(format!("Artifact file {label} is not valid TOML."));
            return;
        }
    };
    validate_toml_string(
        &manifest,
        &["package", "name"],
        &format!("{label} [package].name"),
        expected_name,
        validation,
    );
    validate_toml_workspace_aware(
        &manifest,
        &["package", "version"],
        &format!("{label} [package].version"),
        expected_version,
        validation,
    );
    if let Some(expected_license) = expected_license {
        validate_toml_workspace_aware(
            &manifest,
            &["package", "license"],
            &format!("{label} [package].license"),
            expected_license,
            validation,
        );
    }
}

fn validate_exact(
    label: &str,
    actual: &str,
    expected: &str,
    validation: &mut ModulePublishBundleValidation,
) {
    if actual.trim() != expected.trim() {
        validation.errors.push(format!(
            "Artifact bundle {label} does not match the publish request."
        ));
    }
}

fn validate_optional(
    label: &str,
    actual: Option<&str>,
    expected: Option<&str>,
    validation: &mut ModulePublishBundleValidation,
) {
    let actual = actual.map(str::trim).filter(|value| !value.is_empty());
    let expected = expected.map(str::trim).filter(|value| !value.is_empty());
    if actual != expected {
        validation.errors.push(format!(
            "Artifact bundle {label} does not match the publish request."
        ));
    }
}

fn require_file<'a>(
    label: &str,
    source: Option<&'a str>,
    validation: &mut ModulePublishBundleValidation,
) -> Option<&'a str> {
    match source.map(str::trim) {
        Some(source)
            if !source.is_empty() && source.len() <= MODULE_PUBLISH_ARTIFACT_MANIFEST_MAX_BYTES =>
        {
            Some(source)
        }
        Some(source) if source.len() > MODULE_PUBLISH_ARTIFACT_MANIFEST_MAX_BYTES => {
            validation.errors.push(format!(
                "Artifact bundle file '{label}' exceeds the {} byte validation limit.",
                MODULE_PUBLISH_ARTIFACT_MANIFEST_MAX_BYTES
            ));
            None
        }
        _ => {
            validation.errors.push(format!(
                "Artifact bundle must include non-empty file '{label}'."
            ));
            None
        }
    }
}

fn optional_file<'a>(
    label: &str,
    source: Option<&'a str>,
    validation: &mut ModulePublishBundleValidation,
) -> Option<&'a str> {
    match source.map(str::trim).filter(|source| !source.is_empty()) {
        Some(source) if source.len() <= MODULE_PUBLISH_ARTIFACT_MANIFEST_MAX_BYTES => Some(source),
        Some(_) => {
            validation.errors.push(format!(
                "Artifact bundle file '{label}' exceeds the {} byte validation limit.",
                MODULE_PUBLISH_ARTIFACT_MANIFEST_MAX_BYTES
            ));
            None
        }
        None => None,
    }
}

fn normalize_string_list(values: &[String]) -> Vec<String> {
    let mut values = values
        .iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>();
    values.sort();
    values.dedup();
    values
}

fn toml_value_at_path<'a>(value: &'a toml::Value, path: &[&str]) -> Option<&'a toml::Value> {
    let mut current = value;
    for segment in path {
        current = current.get(*segment)?;
    }
    Some(current)
}

fn toml_string(value: &toml::Value, path: &[&str]) -> Option<String> {
    toml_value_at_path(value, path)
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
}

fn toml_is_workspace_inherited(value: &toml::Value, path: &[&str]) -> bool {
    toml_value_at_path(value, path)
        .and_then(toml::Value::as_table)
        .and_then(|table| table.get("workspace"))
        .and_then(toml::Value::as_bool)
        == Some(true)
}

fn validate_toml_string(
    manifest: &toml::Value,
    path: &[&str],
    label: &str,
    expected: &str,
    validation: &mut ModulePublishBundleValidation,
) {
    if toml_string(manifest, path).as_deref() != Some(expected.trim()) {
        validation.errors.push(format!(
            "Artifact file {label} does not match the publish request."
        ));
    }
}

fn validate_toml_workspace_aware(
    manifest: &toml::Value,
    path: &[&str],
    label: &str,
    expected: &str,
    validation: &mut ModulePublishBundleValidation,
) {
    if let Some(actual) = toml_string(manifest, path) {
        if actual != expected.trim() {
            validation.errors.push(format!(
                "Artifact file {label} does not match the publish request."
            ));
        }
        return;
    }
    if toml_is_workspace_inherited(manifest, path) {
        validation.warnings.push(format!(
            "Artifact file {label} uses workspace inheritance, so the registry validator cannot verify it from the uploaded bundle alone."
        ));
        return;
    }
    validation.warnings.push(format!(
        "Artifact file {label} is missing, so the registry validator could not verify it from the uploaded bundle."
    ));
}

fn dedupe(values: &mut Vec<String>) {
    values.retain(|value| !value.trim().is_empty());
    values.sort();
    values.dedup();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contract() -> ModulePublishValidationContract {
        ModulePublishValidationContract {
            slug: "sample_module".to_string(),
            version: "1.0.0".to_string(),
            crate_name: "sample_module".to_string(),
            module_name: "Sample module".to_string(),
            module_description: "Sample module description".to_string(),
            ownership: "first_party".to_string(),
            trust_level: "sandboxed".to_string(),
            license: "MIT".to_string(),
            entry_type: None,
            marketplace_category: None,
            marketplace_tags: Vec::new(),
            admin_ui_crate_name: None,
            storefront_ui_crate_name: None,
            admin_support_crate_name: None,
            storefront_support_crate_name: None,
        }
    }

    fn bundle() -> serde_json::Value {
        serde_json::json!({
            "schema_version": 1,
            "artifact_type": MODULE_PUBLISH_BUNDLE_TYPE,
            "module": {
                "slug": "sample_module",
                "version": "1.0.0",
                "crate_name": "sample_module",
                "module_name": "Sample module",
                "module_description": "Sample module description",
                "ownership": "first_party",
                "trust_level": "sandboxed",
                "license": "MIT",
                "module_entry_type": null,
                "marketplace": { "category": null, "tags": [] },
                "ui_packages": { "admin": null, "storefront": null }
            },
            "files": {
                "module-artifact.json": serde_json::to_string(&serde_json::json!({
                    "schema_version": crate::MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
                    "slug": "sample_module",
                    "version": "1.0.0",
                    "payload_kind": "wasm_component",
                    "module_kind": "optional",
                    "runtime_abi": crate::MODULE_BUILD_RUNTIME_ABI,
                    "platform_compatibility": "^0.1",
                    "required_features": [],
                    "entrypoint": "run",
                    "capabilities": [],
                    "bindings": [],
                    "dependencies": [],
                    "permissions": [],
                    "schema_documents": [],
                    "settings_schema_digest": null,
                    "data_schema_digest": null,
                    "ui_contributions": [],
                    "persistence_contract": null
                })).expect("source manifest JSON"),
                "Cargo.toml": "[package]\nname = \"sample_module\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n"
            }
        })
    }

    fn validate_bundle(bundle: &serde_json::Value) -> ModulePublishBundleValidation {
        validate_module_publish_bundle(
            &contract(),
            "application/json",
            &serde_json::to_vec(bundle).expect("bundle JSON"),
        )
    }

    fn alloy_workspace() -> rustok_sandbox::RhaiWorkspace {
        rustok_sandbox::RhaiWorkspace::single_source("40 + 2")
    }

    fn alloy_descriptor(workspace: &rustok_sandbox::RhaiWorkspace) -> ModuleArtifactDescriptor {
        ModuleArtifactDescriptor {
            schema_version: crate::MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
            slug: "sample_module".to_string(),
            version: "1.0.0".to_string(),
            payload_kind: crate::ArtifactPayloadKind::Rhai,
            module_kind: crate::ArtifactModuleKind::Optional,
            runtime_abi: rustok_sandbox::RHAI_SANDBOX_RUNTIME_ABI.to_string(),
            platform_compatibility: "^0.1".to_string(),
            required_features: Vec::new(),
            artifact_digest: workspace.digest().expect("workspace digest"),
            entrypoint: workspace.entrypoint.clone(),
            capabilities: Vec::new(),
            bindings: Vec::new(),
            dependencies: Vec::new(),
            permissions: Vec::new(),
            schema_documents: Vec::new(),
            settings_schema_digest: None,
            data_schema_digest: None,
            localization_catalogs: Vec::new(),
            ui_contributions: Vec::new(),
            persistence_contract: None,
        }
    }

    #[test]
    fn external_metadata_binds_distinct_oci_payload_and_final_descriptor() {
        let fixture = bundle();
        let files = ModulePublishBundleFiles {
            source_manifest: fixture["files"]["module-artifact.json"]
                .as_str()
                .unwrap()
                .into(),
            crate_manifest: fixture["files"]["Cargo.toml"].as_str().unwrap().into(),
            admin_manifest: None,
            storefront_manifest: None,
        };
        let payload_digest = format!("sha256:{}", "a".repeat(64));
        let descriptor = ModuleArtifactSourceManifest::parse(files.source_manifest.as_bytes())
            .unwrap()
            .finalize(payload_digest.clone())
            .unwrap();
        let artifact = ModuleExternalArtifactIdentity {
            reference: crate::OciArtifactReference {
                registry: "registry.example.com".into(),
                repository: "modules/sample".into(),
                digest: format!("sha256:{}", "b".repeat(64)),
            },
            payload_digest,
            descriptor_digest: crate::canonical_artifact_descriptor_digest(&descriptor),
        };
        let bytes =
            build_external_module_publish_bundle(&contract(), files.clone(), artifact.clone())
                .unwrap();
        let validate = |bytes: &[u8]| {
            validate_module_publish_artifact(
                ModulePublicationArtifactOrigin::ExternalPrebuilt,
                &contract(),
                None,
                MODULE_PUBLISH_BUNDLE_CONTENT_TYPE,
                bytes,
            )
        };
        assert!(validate(&bytes).errors.is_empty());
        assert_eq!(
            external_artifact_identity_from_bundle(&bytes),
            Some(artifact.clone())
        );
        assert!(
            !validate_module_publish_bundle(
                &contract(),
                MODULE_PUBLISH_BUNDLE_CONTENT_TYPE,
                &bytes
            )
            .errors
            .is_empty()
        );
        assert!(
            !validate(&build_module_publish_bundle(&contract(), files.clone()).unwrap())
                .errors
                .is_empty()
        );
        let mut changed = artifact.clone();
        changed.payload_digest = format!("sha256:{}", "c".repeat(64));
        assert!(build_external_module_publish_bundle(&contract(), files.clone(), changed).is_err());
        let mut changed = artifact;
        changed.descriptor_digest = format!("sha256:{}", "d".repeat(64));
        assert!(build_external_module_publish_bundle(&contract(), files, changed).is_err());
    }

    #[test]
    fn canonical_writer_emits_the_current_source_manifest_bundle() {
        let fixture = bundle();
        let bytes = build_module_publish_bundle(
            &contract(),
            ModulePublishBundleFiles {
                source_manifest: fixture["files"]["module-artifact.json"]
                    .as_str()
                    .expect("source manifest")
                    .to_string(),
                crate_manifest: fixture["files"]["Cargo.toml"]
                    .as_str()
                    .expect("Cargo manifest")
                    .to_string(),
                admin_manifest: None,
                storefront_manifest: None,
            },
        )
        .expect("canonical bundle");
        let written: serde_json::Value = serde_json::from_slice(&bytes).expect("bundle JSON");

        assert_eq!(written["artifact_type"], MODULE_PUBLISH_BUNDLE_TYPE);
        assert!(written["files"]["module-artifact.json"].is_string());
        assert!(written["files"].get("rustok-module.toml").is_none());
        assert!(
            validate_module_publish_bundle(&contract(), MODULE_PUBLISH_BUNDLE_CONTENT_TYPE, &bytes)
                .errors
                .is_empty()
        );
    }

    #[test]
    fn registry_bundle_fixture_binds_metadata_and_manifests_to_owner_contract() {
        let accepted = validate_bundle(&bundle());
        assert!(accepted.errors.is_empty(), "{:?}", accepted.errors);

        let mut substituted_metadata = bundle();
        substituted_metadata["module"]["version"] = serde_json::json!("9.9.9");
        assert!(!validate_bundle(&substituted_metadata).errors.is_empty());

        let mut substituted_package_manifest = bundle();
        let mut source_manifest: serde_json::Value = serde_json::from_str(
            substituted_package_manifest["files"]["module-artifact.json"]
                .as_str()
                .expect("source manifest text"),
        )
        .expect("source manifest JSON");
        source_manifest["slug"] = serde_json::json!("other_module");
        substituted_package_manifest["files"]["module-artifact.json"] =
            serde_json::json!(serde_json::to_string(&source_manifest).expect("source manifest"));
        assert!(
            !validate_bundle(&substituted_package_manifest)
                .errors
                .is_empty()
        );

        let mut substituted_cargo_manifest = bundle();
        substituted_cargo_manifest["files"]["Cargo.toml"] = serde_json::json!(
            "[package]\nname = \"other_module\"\nversion = \"1.0.0\"\nlicense = \"GPL-3.0\"\n"
        );
        assert!(
            !validate_bundle(&substituted_cargo_manifest)
                .errors
                .is_empty()
        );
    }

    #[test]
    fn registry_bundle_fixture_rejects_undeclared_ui_manifest_without_echoing_it() {
        let marker = "<untrusted-ui-manifest-marker>";
        let mut unexpected_ui = bundle();
        unexpected_ui["files"]["admin/Cargo.toml"] = serde_json::json!(format!(
            "[package]\nname = \"unexpected\"\nversion = \"1.0.0\"\n# {marker}\n"
        ));

        let validation = validate_bundle(&unexpected_ui);
        assert!(!validation.errors.is_empty());
        assert!(
            validation
                .errors
                .iter()
                .all(|diagnostic| !diagnostic.contains(marker))
        );
    }

    #[test]
    fn registry_bundle_binds_storefront_support_crate_to_owner_contract() {
        let mut support_contract = contract();
        support_contract.storefront_support_crate_name =
            Some("sample_storefront_support".to_string());

        let mut support_bundle = bundle();
        support_bundle["module"]["ui_packages"]["storefront_support"] =
            serde_json::json!({ "crate_name": "sample_storefront_support" });
        support_bundle["files"]["storefront/Cargo.toml"] = serde_json::json!(
            "[package]\nname = \"sample_storefront_support\"\nversion = \"1.0.0\"\n"
        );
        let bytes = serde_json::to_vec(&support_bundle).expect("bundle JSON");
        let accepted =
            validate_module_publish_bundle(&support_contract, "application/json", &bytes);
        assert!(accepted.errors.is_empty(), "{:?}", accepted.errors);

        // The same bundle is undeclared UI for a contract without the
        // support crate.
        let undeclared = validate_module_publish_bundle(&contract(), "application/json", &bytes);
        assert!(!undeclared.errors.is_empty());

        // A support crate name that does not match the contract fails.
        let mut renamed_bundle = support_bundle.clone();
        renamed_bundle["module"]["ui_packages"]["storefront_support"]["crate_name"] =
            serde_json::json!("other_support");
        let renamed_bytes = serde_json::to_vec(&renamed_bundle).expect("bundle JSON");
        let renamed =
            validate_module_publish_bundle(&support_contract, "application/json", &renamed_bytes);
        assert!(!renamed.errors.is_empty());

        // A declared support crate whose manifest file is missing fails.
        let mut missing_file_bundle = support_bundle;
        missing_file_bundle["files"]
            .as_object_mut()
            .expect("files object")
            .remove("storefront/Cargo.toml");
        let missing_bytes = serde_json::to_vec(&missing_file_bundle).expect("bundle JSON");
        let missing =
            validate_module_publish_bundle(&support_contract, "application/json", &missing_bytes);
        assert!(!missing.errors.is_empty());
    }

    #[test]
    fn alloy_delivery_requires_the_exact_receipted_canonical_workspace() {
        let workspace = alloy_workspace();
        let descriptor = alloy_descriptor(&workspace);
        let bytes = workspace
            .canonical_bytes()
            .expect("canonical workspace bytes");
        let accepted = validate_module_publish_artifact(
            ModulePublicationArtifactOrigin::AlloyAuthored,
            &contract(),
            Some(&descriptor),
            rustok_sandbox::RHAI_WORKSPACE_MEDIA_TYPE,
            &bytes,
        );
        assert!(accepted.errors.is_empty());

        let wrong_type = validate_module_publish_artifact(
            ModulePublicationArtifactOrigin::AlloyAuthored,
            &contract(),
            Some(&descriptor),
            "application/json",
            &bytes,
        );
        assert_eq!(wrong_type.errors.len(), 1);

        let oversized = validate_module_publish_artifact(
            ModulePublicationArtifactOrigin::AlloyAuthored,
            &contract(),
            Some(&descriptor),
            rustok_sandbox::RHAI_WORKSPACE_MEDIA_TYPE,
            &vec![b'x'; MODULE_PUBLISH_ALLOY_WORKSPACE_MAX_BYTES + 1],
        );
        assert_eq!(oversized.errors.len(), 1);

        let missing_receipt = validate_module_publish_artifact(
            ModulePublicationArtifactOrigin::AlloyAuthored,
            &contract(),
            None,
            rustok_sandbox::RHAI_WORKSPACE_MEDIA_TYPE,
            &bytes,
        );
        assert_eq!(missing_receipt.errors.len(), 1);

        let mut substituted_workspace = workspace.clone();
        substituted_workspace.files[0].contents = "40 + 3".to_string();
        let substituted = substituted_workspace
            .canonical_bytes()
            .expect("substituted canonical workspace bytes");
        let substituted_validation = validate_module_publish_artifact(
            ModulePublicationArtifactOrigin::AlloyAuthored,
            &contract(),
            Some(&descriptor),
            rustok_sandbox::RHAI_WORKSPACE_MEDIA_TYPE,
            &substituted,
        );
        assert_eq!(substituted_validation.errors.len(), 1);
    }

    #[test]
    fn oversized_untrusted_artifact_text_never_enters_validation_diagnostics() {
        let marker = "<untrusted-prompt-injection-marker>";
        let source = marker.repeat(MODULE_PUBLISH_ARTIFACT_MANIFEST_MAX_BYTES / marker.len() + 1);
        let mut validation = ModulePublishBundleValidation::default();

        require_file("Cargo.toml", Some(&source), &mut validation);

        assert!(!validation.errors.is_empty());
        assert!(
            validation
                .errors
                .iter()
                .all(|diagnostic| !diagnostic.contains(marker))
        );
    }
}
