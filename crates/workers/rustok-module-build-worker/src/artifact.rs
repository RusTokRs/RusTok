use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
};

use crate::{
    output::{OutputDirectory, OutputError},
    process::{ProcessError, run_process},
    tool::PinnedTool,
};
use rustok_modules::{
    ArtifactAdmissionLimits, MAX_MODULE_ARTIFACT_SOURCE_MANIFEST_BYTES,
    MODULE_ARTIFACT_SOURCE_MANIFEST_FILE, ModuleArtifactDescriptor, ModuleArtifactSourceManifest,
    ModuleBuildComponentInterface, ModuleBuildRequest, ModuleBuildResult, OciArtifactEvidence,
    OciArtifactPublicationBundle,
};
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use wasmparser::{Encoding, Parser, Payload, Validator};
use wit_parser::{Function, FunctionKind, Resolve, Type, TypeDefKind, WorldItem, WorldKey};

const COMPONENT_OUTPUT_FILE: &str = "component.wasm";
const SBOM_OUTPUT_FILE: &str = "sbom.cdx.json";
const PROVENANCE_OUTPUT_FILE: &str = "provenance.intoto.json";
const DESCRIPTOR_OUTPUT_FILE: &str = "module-artifact-descriptor.json";
const MAX_COMPONENT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_EVIDENCE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_INTERFACE_NAME_BYTES: usize = 256;
const MAX_SBOM_COMPONENTS: usize = 4_096;
const MAX_PROVENANCE_SUBJECTS: usize = 128;
const CANONICAL_MODULE_WIT: &str =
    include_str!("../../../utils/rustok-module-sdk/wit/module-runtime.wit");

struct BuildEvidenceExpectation {
    component_digest: String,
    sbom_digest: String,
    provenance_digest: String,
    source_digest: String,
    scenario_digest: String,
    scenario_result: serde_json::Value,
    dependency_lock_digest: String,
    toolchain_digest: String,
    wit_digest: String,
    sdk_version: String,
    template_version: String,
    expected_module_slug: String,
    expected_version: String,
    runtime_abi: String,
    attempt: u32,
    validation_profiles: serde_json::Value,
    validation_results: serde_json::Value,
}

/// A terminal fact about the fixed runner's component output.
#[derive(Debug, thiserror::Error)]
pub enum ComponentArtifactError {
    #[error("component artifact inspection failed")]
    InspectionFailed,
    #[error("component artifact resource limit exceeded")]
    ResourceLimit,
    #[error("internal component artifact inspection failure: {0}")]
    Internal(String),
}

/// A terminal fact about fixed SBOM and provenance evidence emitted alongside
/// a successful component.
#[derive(Debug, thiserror::Error)]
pub enum BuildEvidenceError {
    #[error("SBOM evidence is invalid")]
    SbomInvalid,
    #[error("provenance evidence is invalid")]
    ProvenanceInvalid,
    #[error("build evidence resource limit exceeded")]
    ResourceLimit,
    #[error("internal build evidence failure: {0}")]
    Internal(String),
}

/// A terminal fact that the Component's encoded WIT contract does not match
/// the immutable request or declares a capability outside that world.
#[derive(Debug, thiserror::Error)]
pub enum WitContractError {
    #[error("WIT contract mismatch")]
    Mismatch,
    #[error("WIT contract resource limit exceeded")]
    ResourceLimit,
    #[error("internal WIT contract failure: {0}")]
    Internal(String),
}

/// A terminal fact that the runner's fixed output directory cannot provide an
/// immutable OCI publication bundle bound to the verified build result.
#[derive(Debug, thiserror::Error)]
pub enum PublicationBundleError {
    #[error("publication bundle is invalid")]
    Invalid,
    #[error("publication bundle resource limit exceeded")]
    ResourceLimit,
    #[error("internal publication bundle failure: {0}")]
    Internal(String),
}

/// A terminal fact about the author source manifest or worker-owned descriptor
/// finalization step.
#[derive(Debug, thiserror::Error)]
pub enum ArtifactDescriptorError {
    #[error("artifact descriptor is invalid")]
    Invalid,
    #[error("artifact descriptor resource limit exceeded")]
    ResourceLimit,
    #[error("internal artifact descriptor failure: {0}")]
    Internal(String),
}

/// Validates the one fixed component payload path produced by the image-owned
/// runner. The runner cannot select another path through JSON or request data.
#[derive(Debug, Clone, Copy, Default)]
pub struct ComponentArtifactInspector;

/// Validates the fixed evidence file names and request-bound provenance facts.
#[derive(Debug, Clone, Copy, Default)]
pub struct BuildEvidenceInspector;

/// Extracts WIT from validated Component bytes through a fixed image-owned
/// wasm-tools executable. No runner-owned WIT text or request-selected tool
/// path participates in this check.
#[derive(Debug)]
pub struct WitContractInspector {
    wasm_tools: PinnedTool,
}

/// Collects the fixed descriptor, payload, SBOM, and provenance files only
/// after their independent inspection stages have succeeded.
#[derive(Debug, Clone, Copy, Default)]
pub struct PublicationBundleCollector;

/// Holds a validated source declaration across the untrusted runner call and
/// writes the final descriptor only after component inspection succeeds.
#[derive(Debug)]
pub struct ArtifactDescriptorFinalizer {
    source: ModuleArtifactSourceManifest,
}

/// The descriptor derived from the admitted source declaration and verified
/// component digest. Only the finalizer can construct this publication input.
#[derive(Debug)]
pub struct FinalizedDescriptor(ModuleArtifactDescriptor);

impl ArtifactDescriptorFinalizer {
    pub async fn load(
        source_dir: &Path,
        request: &ModuleBuildRequest,
    ) -> Result<Self, ArtifactDescriptorError> {
        let source_dir = source_dir.to_path_buf();
        let request = request.clone();
        tokio::task::spawn_blocking(move || load_source_manifest(&source_dir, &request))
            .await
            .map_err(|error| {
                ArtifactDescriptorError::Internal(format!(
                    "artifact source manifest inspection failed: {error}"
                ))
            })?
            .map(|source| Self { source })
    }

    pub async fn finalize(
        self,
        output_dir: &OutputDirectory,
        result: &ModuleBuildResult,
    ) -> Result<FinalizedDescriptor, ArtifactDescriptorError> {
        let output_dir = output_dir.clone();
        let component_digest = result
            .component_digest
            .clone()
            .ok_or(ArtifactDescriptorError::Invalid)?;
        tokio::task::spawn_blocking(move || {
            finalize_descriptor(self.source, &output_dir, component_digest)
        })
        .await
        .map_err(|error| {
            ArtifactDescriptorError::Internal(format!(
                "artifact descriptor finalization failed: {error}"
            ))
        })?
    }

    /// Capabilities declared by the validated source manifest. Scenario grants
    /// must remain a subset of this declaration before untrusted execution.
    pub fn capabilities(&self) -> &[rustok_sandbox::CapabilityName] {
        self.source.capabilities()
    }
}

impl ComponentArtifactInspector {
    pub async fn inspect(
        output_dir: &OutputDirectory,
        request: &ModuleBuildRequest,
        result: &ModuleBuildResult,
    ) -> Result<(), ComponentArtifactError> {
        let output_dir = output_dir.clone();
        let component_digest = result
            .component_digest
            .clone()
            .ok_or(ComponentArtifactError::InspectionFailed)?;
        let component_interface = result
            .component_interface
            .clone()
            .ok_or(ComponentArtifactError::InspectionFailed)?;
        let maximum_bytes = request
            .limits
            .disk_bytes
            .min(request.limits.memory_bytes / 4)
            .min(MAX_COMPONENT_BYTES);
        tokio::task::spawn_blocking(move || {
            inspect_component(
                &output_dir,
                &component_digest,
                &component_interface,
                maximum_bytes,
            )
        })
        .await
        .map_err(|error| {
            ComponentArtifactError::Internal(format!("component inspection failed: {error}"))
        })?
    }
}

impl BuildEvidenceInspector {
    pub async fn inspect(
        output_dir: &OutputDirectory,
        request: &ModuleBuildRequest,
        result: &ModuleBuildResult,
    ) -> Result<(), BuildEvidenceError> {
        let output_dir = output_dir.clone();
        let expectation = BuildEvidenceExpectation {
            component_digest: result
                .component_digest
                .clone()
                .ok_or(BuildEvidenceError::ProvenanceInvalid)?,
            sbom_digest: result
                .sbom_digest
                .clone()
                .ok_or(BuildEvidenceError::SbomInvalid)?,
            provenance_digest: result
                .provenance_digest
                .clone()
                .ok_or(BuildEvidenceError::ProvenanceInvalid)?,
            source_digest: request.source.digest.clone(),
            scenario_digest: request.scenario.digest.clone(),
            scenario_result: serde_json::to_value(
                &result
                    .evidence
                    .scenario_comparison
                    .as_ref()
                    .ok_or(BuildEvidenceError::ProvenanceInvalid)?
                    .result,
            )
            .map_err(|error| BuildEvidenceError::Internal(error.to_string()))?,
            dependency_lock_digest: request.dependency_policy.lock_digest.clone(),
            toolchain_digest: request.toolchain.protocol_digest(),
            wit_digest: request.wit.protocol_digest(),
            sdk_version: request.authoring.sdk_version.clone(),
            template_version: request.authoring.template_version.clone(),
            expected_module_slug: request.expected_module_slug.clone(),
            expected_version: request.expected_version.clone(),
            runtime_abi: request.runtime_abi.clone(),
            attempt: request.attempt,
            validation_profiles: serde_json::to_value(&request.validation_profiles)
                .map_err(|error| BuildEvidenceError::Internal(error.to_string()))?,
            validation_results: serde_json::to_value(&result.evidence.validation_results)
                .map_err(|error| BuildEvidenceError::Internal(error.to_string()))?,
        };
        let maximum_bytes = request
            .limits
            .disk_bytes
            .min(request.limits.memory_bytes / 4)
            .min(MAX_EVIDENCE_BYTES);
        tokio::task::spawn_blocking(move || {
            inspect_build_evidence(&output_dir, &expectation, maximum_bytes)
        })
        .await
        .map_err(|error| {
            BuildEvidenceError::Internal(format!("build evidence inspection failed: {error}"))
        })?
    }
}

impl WitContractInspector {
    pub fn new(wasm_tools_path: PathBuf, wasm_tools_digest: String) -> Result<Self, String> {
        Ok(Self {
            wasm_tools: PinnedTool::new(
                wasm_tools_path,
                wasm_tools_digest,
                "module build wasm-tools",
            )?,
        })
    }

    pub(crate) fn is_ready(&self) -> bool {
        self.wasm_tools.check().is_ok()
    }
    pub(crate) fn digest(&self) -> &str {
        self.wasm_tools.digest()
    }

    pub async fn inspect(
        &self,
        output_dir: &OutputDirectory,
        request: &ModuleBuildRequest,
        result: &ModuleBuildResult,
        deadline: Instant,
    ) -> Result<(), WitContractError> {
        let output_dir = output_dir.clone();
        let component_interface = result
            .component_interface
            .clone()
            .ok_or(WitContractError::Mismatch)?;
        let maximum_bytes = request
            .limits
            .disk_bytes
            .min(request.limits.memory_bytes / 4)
            .min(MAX_COMPONENT_BYTES);
        let expected_world = request.wit.world.clone();
        let expected_version = request.wit.version.clone();
        let component_digest = result
            .component_digest
            .clone()
            .ok_or(WitContractError::Mismatch)?;
        let component = tokio::task::spawn_blocking(move || {
            let bytes = output_dir
                .read(COMPONENT_OUTPUT_FILE, maximum_bytes)
                .map_err(|error| {
                    map_output_error(
                        error,
                        WitContractError::Mismatch,
                        WitContractError::ResourceLimit,
                        WitContractError::Internal,
                    )
                })?;
            if format!("sha256:{}", hex::encode(Sha256::digest(&bytes))) != component_digest {
                return Err(WitContractError::Mismatch);
            }
            Ok(bytes)
        })
        .await
        .map_err(|_| WitContractError::Internal("WIT component input read failed".into()))??;
        let wit = run_wasm_tools_wit(
            &self.wasm_tools,
            &component,
            request.limits.output_bytes,
            deadline,
        )
        .await?;
        tokio::task::spawn_blocking(move || {
            inspect_wit_contract(
                &component_interface,
                &expected_world,
                &expected_version,
                &wit,
            )
        })
        .await
        .map_err(|error| {
            WitContractError::Internal(format!("WIT contract inspection failed: {error}"))
        })?
    }
}

impl PublicationBundleCollector {
    pub async fn collect(
        output_dir: &OutputDirectory,
        request: &ModuleBuildRequest,
        result: &ModuleBuildResult,
        descriptor: FinalizedDescriptor,
    ) -> Result<OciArtifactPublicationBundle, PublicationBundleError> {
        let output_dir = output_dir.clone();
        let request = request.clone();
        let result = result.clone();
        tokio::task::spawn_blocking(move || {
            collect_publication_bundle(&output_dir, &request, &result, descriptor)
        })
        .await
        .map_err(|error| {
            PublicationBundleError::Internal(format!(
                "publication bundle collection failed: {error}"
            ))
        })?
    }
}

fn load_source_manifest(
    source_dir: &Path,
    request: &ModuleBuildRequest,
) -> Result<ModuleArtifactSourceManifest, ArtifactDescriptorError> {
    // Source is read before any external tool; use the same bounded,
    // no-follow reader even for that immutable extracted declaration.
    let bytes = OutputDirectory::open(source_dir)
        .and_then(|directory| {
            directory.read(
                MODULE_ARTIFACT_SOURCE_MANIFEST_FILE,
                MAX_MODULE_ARTIFACT_SOURCE_MANIFEST_BYTES as u64,
            )
        })
        .map_err(|error| {
            map_output_error(
                error,
                ArtifactDescriptorError::Invalid,
                ArtifactDescriptorError::ResourceLimit,
                ArtifactDescriptorError::Internal,
            )
        })?;
    let source = ModuleArtifactSourceManifest::parse(&bytes)
        .map_err(|_| ArtifactDescriptorError::Invalid)?;
    source
        .validate_build_identity(
            &request.expected_module_slug,
            &request.expected_version,
            &request.runtime_abi,
        )
        .map_err(|_| ArtifactDescriptorError::Invalid)?;
    Ok(source)
}

fn finalize_descriptor(
    source: ModuleArtifactSourceManifest,
    output_dir: &OutputDirectory,
    component_digest: String,
) -> Result<FinalizedDescriptor, ArtifactDescriptorError> {
    let descriptor = source
        .finalize(component_digest)
        .map_err(|_| ArtifactDescriptorError::Invalid)?;
    let bytes = serde_json::to_vec(&descriptor).map_err(|_| {
        ArtifactDescriptorError::Internal("artifact descriptor cannot be serialized".into())
    })?;
    if bytes.len() > ArtifactAdmissionLimits::default().max_descriptor_bytes as usize {
        return Err(ArtifactDescriptorError::ResourceLimit);
    }
    output_dir
        .write_new(DESCRIPTOR_OUTPUT_FILE, &bytes)
        .map_err(|error| {
            map_output_error(
                error,
                ArtifactDescriptorError::Invalid,
                ArtifactDescriptorError::ResourceLimit,
                ArtifactDescriptorError::Internal,
            )
        })?;
    // The diagnostic file is not an authority. The publisher receives
    // this exact worker-derived descriptor, not later runner-controlled bytes.
    Ok(FinalizedDescriptor(descriptor))
}

fn collect_publication_bundle(
    output_dir: &OutputDirectory,
    request: &ModuleBuildRequest,
    result: &ModuleBuildResult,
    descriptor: FinalizedDescriptor,
) -> Result<OciArtifactPublicationBundle, PublicationBundleError> {
    let maximum_payload_bytes = request
        .limits
        .disk_bytes
        .min(request.limits.memory_bytes / 4)
        .min(MAX_COMPONENT_BYTES);
    let payload =
        read_regular_publication_output(output_dir, COMPONENT_OUTPUT_FILE, maximum_payload_bytes)?;
    let maximum_evidence_bytes = maximum_payload_bytes.min(MAX_EVIDENCE_BYTES);
    let sbom =
        read_regular_publication_output(output_dir, SBOM_OUTPUT_FILE, maximum_evidence_bytes)?;
    let provenance = read_regular_publication_output(
        output_dir,
        PROVENANCE_OUTPUT_FILE,
        maximum_evidence_bytes,
    )?;
    OciArtifactPublicationBundle::from_verified_component(
        request,
        result,
        descriptor.0,
        payload,
        OciArtifactEvidence {
            digest: result
                .sbom_digest
                .clone()
                .ok_or(PublicationBundleError::Invalid)?,
            bytes: sbom,
        },
        OciArtifactEvidence {
            digest: result
                .provenance_digest
                .clone()
                .ok_or(PublicationBundleError::Invalid)?,
            bytes: provenance,
        },
        ArtifactAdmissionLimits {
            max_descriptor_bytes: ArtifactAdmissionLimits::default().max_descriptor_bytes,
            max_payload_bytes: maximum_payload_bytes,
        },
    )
    .map_err(|_| PublicationBundleError::Invalid)
}

fn read_regular_publication_output(
    output_dir: &OutputDirectory,
    file_name: &str,
    maximum_bytes: u64,
) -> Result<Vec<u8>, PublicationBundleError> {
    output_dir.read(file_name, maximum_bytes).map_err(|error| {
        map_output_error(
            error,
            PublicationBundleError::Invalid,
            PublicationBundleError::ResourceLimit,
            PublicationBundleError::Internal,
        )
    })
}

async fn run_wasm_tools_wit(
    wasm_tools: &PinnedTool,
    component: &[u8],
    output_limit: u64,
    deadline: Instant,
) -> Result<String, WitContractError> {
    wasm_tools.check().map_err(WitContractError::Internal)?;
    let mut command = Command::new(wasm_tools.path());
    // The released wasm-tools 1.263.0 WIT decoder reads stdin only when the
    // positional input is omitted; an explicit dash is treated as a file.
    // Omit the input path entirely and keep the verified bytes on stdin.
    command.env_clear().args(["component", "wit"]);
    let output = run_process(&mut command, Some(component), deadline, output_limit)
        .await
        .map_err(|error| match error {
            ProcessError::ResourceLimit => WitContractError::ResourceLimit,
            ProcessError::Unavailable(message) => WitContractError::Internal(message.into()),
        })?;
    if !output.status.success() {
        return Err(WitContractError::Internal(
            "wasm-tools WIT inspection exited unsuccessfully".into(),
        ));
    }
    let wit = std::str::from_utf8(&output.stdout)
        .map_err(|_| WitContractError::Internal("wasm-tools WIT output is not UTF-8".into()))?;
    if wit.trim().is_empty() {
        return Err(WitContractError::Internal(
            "wasm-tools WIT output is empty".into(),
        ));
    }
    Ok(wit.to_owned())
}

fn inspect_component(
    output_dir: &OutputDirectory,
    expected_digest: &str,
    expected_interface: &ModuleBuildComponentInterface,
    maximum_bytes: u64,
) -> Result<(), ComponentArtifactError> {
    let bytes = output_dir
        .read(COMPONENT_OUTPUT_FILE, maximum_bytes)
        .map_err(|error| {
            map_output_error(
                error,
                ComponentArtifactError::InspectionFailed,
                ComponentArtifactError::ResourceLimit,
                ComponentArtifactError::Internal,
            )
        })?;
    let actual_digest = format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
    if actual_digest != expected_digest {
        return Err(ComponentArtifactError::InspectionFailed);
    }
    Validator::new()
        .validate_all(&bytes)
        .map_err(|_| ComponentArtifactError::InspectionFailed)?;
    let actual_interface = inspect_component_interface(&bytes)?;
    if normalized_interface(expected_interface)? != actual_interface {
        return Err(ComponentArtifactError::InspectionFailed);
    }
    Ok(())
}

fn inspect_wit_contract(
    actual_interface: &ModuleBuildComponentInterface,
    expected_world: &str,
    expected_version: &str,
    wit: &str,
) -> Result<(), WitContractError> {
    if expected_world != rustok_modules::MODULE_BUILD_WIT_WORLD
        || expected_version != rustok_modules::MODULE_BUILD_WIT_VERSION
    {
        return Err(WitContractError::Mismatch);
    }
    let (expected_namespace, expected_package, expected_world_name) =
        parse_expected_world(expected_world)?;

    // The request selects the canonical SDK contract, never a world chosen
    // by the extracted text. Parse the shared source, not a second ABI.
    let mut canonical = Resolve::default();
    let canonical_package = canonical
        .push_str("module-runtime.wit", CANONICAL_MODULE_WIT)
        .map_err(|_| WitContractError::Mismatch)?;
    let package = &canonical.packages[canonical_package];
    if package.name.namespace != expected_namespace
        || package.name.name != expected_package
        || package
            .name
            .version
            .as_ref()
            .map(ToString::to_string)
            .as_deref()
            != Some(expected_version)
        || package.worlds.len() != 1
    {
        return Err(WitContractError::Mismatch);
    }
    let canonical_world = &canonical.worlds[*package
        .worlds
        .get(&expected_world_name)
        .ok_or(WitContractError::Mismatch)?];
    if canonical_world.name != expected_world_name {
        return Err(WitContractError::Mismatch);
    }

    let mut resolve = Resolve::default();
    let package_id = resolve
        .push_str("component.wit", wit)
        .map_err(|_| WitContractError::Mismatch)?;
    let package = &resolve.packages[package_id];
    if package.worlds.len() != 1 {
        return Err(WitContractError::Mismatch);
    }
    // wit-parser's concrete-component decoder assigns root:component/root:
    // the original source package/world label is not encoded in that binary.
    // This one synthetic identity is not authority to change the requested
    // contract. The versioned interface and complete signature shape below
    // must still exactly match the canonical SDK.
    let root_name = if package.name.namespace == expected_namespace
        && package.name.name == expected_package
        && package
            .name
            .version
            .as_ref()
            .map(ToString::to_string)
            .as_deref()
            == Some(expected_version)
    {
        expected_world_name.as_str()
    } else if package.name.namespace == "root"
        && package.name.name == "component"
        && package.name.version.is_none()
    {
        "root"
    } else {
        return Err(WitContractError::Mismatch);
    };
    let world = &resolve.worlds[*package
        .worlds
        .get(root_name)
        .ok_or(WitContractError::Mismatch)?];
    if world.name != root_name {
        return Err(WitContractError::Mismatch);
    }

    let imports = wit_surface_shape(&resolve, world.imports.iter())?;
    let exports = wit_surface_shape(&resolve, world.exports.iter())?;
    let expected_imports = wit_surface_shape(&canonical, canonical_world.imports.iter())?;
    let expected_exports = wit_surface_shape(&canonical, canonical_world.exports.iter())?;
    let actual = normalize_interface_for_wit(actual_interface)?;
    if imports != expected_imports
        || exports != expected_exports
        || actual.imports != imports.keys().cloned().collect::<Vec<_>>()
        || actual.exports != exports.keys().cloned().collect::<Vec<_>>()
    {
        return Err(WitContractError::Mismatch);
    }
    Ok(())
}

// This is a deliberately bounded projection of the current SDK world. New
// WIT value kinds or resources must be reviewed as an ABI change; unsupported
// shapes fail closed rather than being compared by their arena IDs or names.
#[derive(Debug, PartialEq, Eq)]
enum WitValueShape {
    String,
    StringResult,
}

#[derive(Debug, PartialEq, Eq)]
struct WitFunctionShape {
    params: Vec<(String, WitValueShape)>,
    result: Option<WitValueShape>,
}

#[derive(Debug, PartialEq, Eq)]
enum WitMemberShape {
    Function(WitFunctionShape),
    Interface(BTreeMap<String, WitFunctionShape>),
}

fn wit_value_shape(resolve: &Resolve, ty: Type) -> Result<WitValueShape, WitContractError> {
    match ty {
        Type::String => Ok(WitValueShape::String),
        Type::Id(id) => {
            let definition = &resolve.types[id];
            if definition.name.is_none()
                && definition.external_id.is_none()
                && matches!(&definition.kind, TypeDefKind::Result(result)
                    if result.ok == Some(Type::String) && result.err == Some(Type::String))
            {
                Ok(WitValueShape::StringResult)
            } else {
                Err(WitContractError::Mismatch)
            }
        }
        _ => Err(WitContractError::Mismatch),
    }
}

fn wit_function_shape(
    resolve: &Resolve,
    name: &str,
    function: &Function,
) -> Result<WitFunctionShape, WitContractError> {
    if function.name != name
        || function.kind != FunctionKind::Freestanding
        || function.external_id.is_some()
    {
        return Err(WitContractError::Mismatch);
    }
    let params = function
        .params
        .iter()
        .map(|param| Ok((param.name.clone(), wit_value_shape(resolve, param.ty)?)))
        .collect::<Result<Vec<_>, WitContractError>>()?;
    let result = function
        .result
        .map(|ty| wit_value_shape(resolve, ty))
        .transpose()?;
    Ok(WitFunctionShape { params, result })
}

fn wit_surface_shape<'a>(
    resolve: &Resolve,
    entries: impl Iterator<Item = (&'a WorldKey, &'a WorldItem)>,
) -> Result<BTreeMap<String, WitMemberShape>, WitContractError> {
    let mut surface = BTreeMap::new();
    for (key, item) in entries {
        let name = world_surface_name(resolve, key)?;
        let member = match (key, item) {
            (WorldKey::Name(_), WorldItem::Function(function)) => {
                WitMemberShape::Function(wit_function_shape(resolve, &name, function)?)
            }
            (
                WorldKey::Interface(key_id),
                WorldItem::Interface {
                    id, external_id, ..
                },
            ) if key_id == id && external_id.is_none() => {
                let interface = &resolve.interfaces[*id];
                if !interface.types.is_empty() {
                    return Err(WitContractError::Mismatch);
                }
                let functions = interface
                    .functions
                    .iter()
                    .map(|(name, function)| {
                        Ok((name.clone(), wit_function_shape(resolve, name, function)?))
                    })
                    .collect::<Result<BTreeMap<_, _>, WitContractError>>()?;
                WitMemberShape::Interface(functions)
            }
            _ => return Err(WitContractError::Mismatch),
        };
        if surface.insert(name, member).is_some() {
            return Err(WitContractError::Mismatch);
        }
    }
    Ok(surface)
}

fn parse_expected_world(value: &str) -> Result<(String, String, String), WitContractError> {
    let (package, world) = value.rsplit_once('/').ok_or(WitContractError::Mismatch)?;
    let (namespace, package) = package.split_once(':').ok_or(WitContractError::Mismatch)?;
    if !valid_wit_identifier(namespace)
        || !valid_wit_identifier(package)
        || !valid_wit_identifier(world)
        || value.matches('/').count() != 1
        || value.matches(':').count() != 1
    {
        return Err(WitContractError::Mismatch);
    }
    Ok((namespace.to_owned(), package.to_owned(), world.to_owned()))
}

fn world_surface_name(resolve: &Resolve, key: &WorldKey) -> Result<String, WitContractError> {
    let name = match key {
        WorldKey::Name(name) => name.clone(),
        WorldKey::Interface(interface_id) => {
            let interface = &resolve.interfaces[*interface_id];
            let interface_name = interface.name.as_ref().ok_or(WitContractError::Mismatch)?;
            let package_id = interface.package.ok_or(WitContractError::Mismatch)?;
            resolve.packages[package_id]
                .name
                .interface_id(interface_name)
        }
    };
    if !valid_interface_name(&name) {
        return Err(WitContractError::Mismatch);
    }
    Ok(name)
}

#[cfg(test)]
fn world_surface_names<'a>(
    resolve: &Resolve,
    keys: impl Iterator<Item = &'a WorldKey>,
) -> Result<Vec<String>, WitContractError> {
    let mut names = BTreeSet::new();
    for key in keys {
        if !names.insert(world_surface_name(resolve, key)?) {
            return Err(WitContractError::Mismatch);
        }
    }
    Ok(names.into_iter().collect())
}

fn inspect_build_evidence(
    output_dir: &OutputDirectory,
    expectation: &BuildEvidenceExpectation,
    maximum_bytes: u64,
) -> Result<(), BuildEvidenceError> {
    let sbom = read_verified_json_output(
        output_dir,
        SBOM_OUTPUT_FILE,
        &expectation.sbom_digest,
        maximum_bytes,
        BuildEvidenceError::SbomInvalid,
    )?;
    inspect_cyclonedx_sbom(&sbom)?;
    let provenance = read_verified_json_output(
        output_dir,
        PROVENANCE_OUTPUT_FILE,
        &expectation.provenance_digest,
        maximum_bytes,
        BuildEvidenceError::ProvenanceInvalid,
    )?;
    inspect_slsa_provenance(&provenance, expectation)
}

fn read_verified_json_output(
    output_dir: &OutputDirectory,
    name: &str,
    expected_digest: &str,
    maximum_bytes: u64,
    invalid: BuildEvidenceError,
) -> Result<serde_json::Value, BuildEvidenceError> {
    let bytes = match output_dir.read(name, maximum_bytes) {
        Ok(bytes) => bytes,
        Err(OutputError::Invalid) => return Err(invalid),
        Err(OutputError::ResourceLimit) => return Err(BuildEvidenceError::ResourceLimit),
        Err(error) => return Err(BuildEvidenceError::Internal(error.to_string())),
    };
    if format!("sha256:{}", hex::encode(Sha256::digest(&bytes))) != expected_digest {
        return Err(invalid);
    }
    serde_json::from_slice(&bytes).map_err(|_| invalid)
}

fn map_output_error<E>(
    error: OutputError,
    invalid: E,
    resource_limit: E,
    unavailable: impl FnOnce(String) -> E,
) -> E {
    match error {
        OutputError::Invalid => invalid,
        OutputError::ResourceLimit => resource_limit,
        other => unavailable(other.to_string()),
    }
}

fn inspect_cyclonedx_sbom(document: &serde_json::Value) -> Result<(), BuildEvidenceError> {
    if document
        .get("bomFormat")
        .and_then(serde_json::Value::as_str)
        != Some("CycloneDX")
        || document
            .get("specVersion")
            .and_then(serde_json::Value::as_str)
            .is_none_or(str::is_empty)
    {
        return Err(BuildEvidenceError::SbomInvalid);
    }
    let metadata_component = document
        .pointer("/metadata/component")
        .and_then(serde_json::Value::as_object);
    let components = document
        .get("components")
        .and_then(serde_json::Value::as_array);
    if metadata_component.is_none()
        || components.is_none_or(|components| components.len() > MAX_SBOM_COMPONENTS)
    {
        return Err(BuildEvidenceError::SbomInvalid);
    }
    Ok(())
}

fn inspect_slsa_provenance(
    document: &serde_json::Value,
    expectation: &BuildEvidenceExpectation,
) -> Result<(), BuildEvidenceError> {
    if !document
        .get("_type")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|value| value.starts_with("https://in-toto.io/Statement/"))
        || !document
            .get("predicateType")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| value.starts_with("https://slsa.dev/provenance/"))
    {
        return Err(BuildEvidenceError::ProvenanceInvalid);
    }
    let expected_component_hash = expectation
        .component_digest
        .strip_prefix("sha256:")
        .ok_or(BuildEvidenceError::ProvenanceInvalid)?;
    let subjects = document
        .get("subject")
        .and_then(serde_json::Value::as_array)
        .filter(|subjects| !subjects.is_empty() && subjects.len() <= MAX_PROVENANCE_SUBJECTS)
        .ok_or(BuildEvidenceError::ProvenanceInvalid)?;
    if !subjects.iter().any(|subject| {
        subject
            .pointer("/digest/sha256")
            .and_then(serde_json::Value::as_str)
            == Some(expected_component_hash)
    }) {
        return Err(BuildEvidenceError::ProvenanceInvalid);
    }
    let rustok = document
        .pointer("/predicate/buildDefinition/externalParameters/rustok")
        .and_then(serde_json::Value::as_object)
        .ok_or(BuildEvidenceError::ProvenanceInvalid)?;
    for (key, expected) in [
        ("sourceDigest", expectation.source_digest.as_str()),
        (
            "dependencyLockDigest",
            expectation.dependency_lock_digest.as_str(),
        ),
        ("toolchainDigest", expectation.toolchain_digest.as_str()),
        ("witDigest", expectation.wit_digest.as_str()),
        ("scenarioDigest", expectation.scenario_digest.as_str()),
        ("sdkVersion", expectation.sdk_version.as_str()),
        ("templateVersion", expectation.template_version.as_str()),
        (
            "expectedModuleSlug",
            expectation.expected_module_slug.as_str(),
        ),
        ("expectedVersion", expectation.expected_version.as_str()),
        ("runtimeAbi", expectation.runtime_abi.as_str()),
    ] {
        if rustok.get(key).and_then(serde_json::Value::as_str) != Some(expected) {
            return Err(BuildEvidenceError::ProvenanceInvalid);
        }
    }
    if rustok.get("attempt").and_then(serde_json::Value::as_u64)
        != Some(u64::from(expectation.attempt))
        || rustok.get("validationProfiles") != Some(&expectation.validation_profiles)
        || rustok.get("validationResults") != Some(&expectation.validation_results)
        || rustok.get("scenarioResult") != Some(&expectation.scenario_result)
    {
        return Err(BuildEvidenceError::ProvenanceInvalid);
    }
    if !document
        .pointer("/predicate/runDetails/builder/id")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|value| !value.is_empty())
    {
        return Err(BuildEvidenceError::ProvenanceInvalid);
    }
    Ok(())
}

fn inspect_component_interface(
    bytes: &[u8],
) -> Result<ModuleBuildComponentInterface, ComponentArtifactError> {
    let mut root_encoding = None;
    let mut depth = 0_usize;
    let mut imports = BTreeSet::new();
    let mut exports = BTreeSet::new();
    for payload in Parser::new(0).parse_all(bytes) {
        match payload.map_err(|_| ComponentArtifactError::InspectionFailed)? {
            Payload::Version { encoding, .. } if root_encoding.is_none() => {
                root_encoding = Some(encoding);
            }
            Payload::ModuleSection { .. } | Payload::ComponentSection { .. } => {
                depth = depth
                    .checked_add(1)
                    .ok_or(ComponentArtifactError::InspectionFailed)?;
            }
            Payload::ComponentImportSection(section) if depth == 0 => {
                for import in section {
                    let import = import.map_err(|_| ComponentArtifactError::InspectionFailed)?;
                    if !imports.insert(component_name(import.name)?) {
                        return Err(ComponentArtifactError::InspectionFailed);
                    }
                }
            }
            Payload::ComponentExportSection(section) if depth == 0 => {
                for export in section {
                    let export = export.map_err(|_| ComponentArtifactError::InspectionFailed)?;
                    if !exports.insert(component_name(export.name)?) {
                        return Err(ComponentArtifactError::InspectionFailed);
                    }
                }
            }
            Payload::End(_) if depth > 0 => depth -= 1,
            _ => {}
        }
    }
    if root_encoding != Some(Encoding::Component) || exports.is_empty() || depth != 0 {
        return Err(ComponentArtifactError::InspectionFailed);
    }
    Ok(ModuleBuildComponentInterface {
        exports: exports.into_iter().collect(),
        imports: imports.into_iter().collect(),
    })
}

fn component_name(
    name: wasmparser::ComponentExternName<'_>,
) -> Result<String, ComponentArtifactError> {
    if name.implements.is_some() || name.version_suffix.is_some() || name.external_id.is_some() {
        return Err(ComponentArtifactError::InspectionFailed);
    }
    valid_interface_name(name.name)
        .then(|| name.name.to_owned())
        .ok_or(ComponentArtifactError::InspectionFailed)
}

fn normalized_interface(
    interface: &ModuleBuildComponentInterface,
) -> Result<ModuleBuildComponentInterface, ComponentArtifactError> {
    let exports = normalize_names(&interface.exports)?;
    let imports = normalize_names(&interface.imports)?;
    if exports.is_empty() {
        return Err(ComponentArtifactError::InspectionFailed);
    }
    Ok(ModuleBuildComponentInterface { exports, imports })
}

fn normalize_interface_for_wit(
    interface: &ModuleBuildComponentInterface,
) -> Result<ModuleBuildComponentInterface, WitContractError> {
    let exports = normalize_names(&interface.exports).map_err(|_| WitContractError::Mismatch)?;
    let imports = normalize_names(&interface.imports).map_err(|_| WitContractError::Mismatch)?;
    if exports.is_empty() {
        return Err(WitContractError::Mismatch);
    }
    Ok(ModuleBuildComponentInterface { exports, imports })
}

fn normalize_names(values: &[String]) -> Result<Vec<String>, ComponentArtifactError> {
    let names = values.iter().collect::<BTreeSet<_>>();
    if names.len() != values.len() || names.iter().any(|name| !valid_interface_name(name)) {
        return Err(ComponentArtifactError::InspectionFailed);
    }
    Ok(names.into_iter().cloned().collect())
}

fn valid_interface_name(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_INTERFACE_NAME_BYTES
        && !value.contains(char::is_control)
}

fn valid_wit_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_INTERFACE_NAME_BYTES
        && value.chars().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
        })
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use std::{fs, io::Write, path::PathBuf};

    use serde_json::json;
    #[cfg(target_os = "linux")]
    use uuid::Uuid;

    use super::*;

    fn digest(marker: char) -> String {
        format!("sha256:{}", marker.to_string().repeat(64))
    }

    fn provenance() -> serde_json::Value {
        json!({
            "_type": "https://in-toto.io/Statement/v1",
            "predicateType": "https://slsa.dev/provenance/v1",
            "subject": [{ "digest": { "sha256": "c".repeat(64) } }],
            "predicate": {
                "buildDefinition": {
                    "externalParameters": {
                        "rustok": {
                            "sourceDigest": digest('a'),
                            "scenarioDigest": digest('g'),
                            "scenarioResult": "success",
                            "dependencyLockDigest": digest('b'),
                            "toolchainDigest": digest('d'),
                            "witDigest": digest('e'),
                            "sdkVersion": "1.2.3",
                            "templateVersion": "4.5.6",
                            "expectedModuleSlug": "example",
                            "expectedVersion": "1.0.0",
                            "runtimeAbi": "wit-component-v1",
                            "attempt": 1,
                            "validationProfiles": [
                                "format",
                                "check",
                                "lint",
                                "test",
                                "dependency_policy",
                                "vulnerability"
                            ],
                            "validationResults": [
                                { "profile": "check", "outcome": "passed" },
                                { "profile": "test", "outcome": "passed" }
                            ]
                        }
                    }
                },
                "runDetails": { "builder": { "id": "rustok.module.build" } }
            }
        })
    }

    fn evidence_expectation() -> BuildEvidenceExpectation {
        BuildEvidenceExpectation {
            component_digest: digest('c'),
            sbom_digest: digest('f'),
            provenance_digest: digest('9'),
            source_digest: digest('a'),
            scenario_digest: digest('g'),
            scenario_result: json!("success"),
            dependency_lock_digest: digest('b'),
            toolchain_digest: digest('d'),
            wit_digest: digest('e'),
            sdk_version: "1.2.3".to_string(),
            template_version: "4.5.6".to_string(),
            expected_module_slug: "example".to_string(),
            expected_version: "1.0.0".to_string(),
            runtime_abi: "wit-component-v1".to_string(),
            attempt: 1,
            validation_profiles: json!([
                "format",
                "check",
                "lint",
                "test",
                "dependency_policy",
                "vulnerability"
            ]),
            validation_results: json!([
                { "profile": "check", "outcome": "passed" },
                { "profile": "test", "outcome": "passed" }
            ]),
        }
    }

    #[cfg(target_os = "linux")]
    struct TestDirectory(PathBuf);

    #[cfg(target_os = "linux")]
    impl TestDirectory {
        fn create() -> Self {
            let path = std::env::temp_dir().join(format!(
                "rustok-module-build-artifact-test-{}",
                Uuid::new_v4()
            ));
            fs::create_dir(&path).expect("create test directory");
            Self(path)
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0)
                && error.kind() != std::io::ErrorKind::NotFound
                && !std::thread::panicking()
            {
                panic!(
                    "failed to remove test directory {}: {error}",
                    self.0.display()
                );
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn read_rendered_component_fixture() -> Vec<u8> {
        assert_eq!(
            std::env::var("RUSTOK_RENDERED_COMPONENT_CI")
                .ok()
                .as_deref(),
            Some("1")
        );
        let root = PathBuf::from(std::env::var_os("RUNNER_TEMP").expect("CI temp directory"))
            .canonicalize()
            .unwrap();
        let path = root
            .join("rendered-module-component-target/wasm32-wasip2/release/contract_module.wasm");
        let metadata = fs::symlink_metadata(&path).unwrap();
        assert!(metadata.is_file() && metadata.len() <= MAX_COMPONENT_BYTES);
        let bytes = fs::read(&path).unwrap();
        Validator::new().validate_all(&bytes).unwrap();
        bytes
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires the exact rendered WASI P2 component from the CI fixture"]
    fn rendered_template_component_has_admitted_root_interface() {
        let bytes = read_rendered_component_fixture();
        let interface =
            inspect_component_interface(&bytes).expect("valid component root interface");
        // Emit only the bounded root names of this generated fixture before
        // admission, so a mismatch can be diagnosed without changing policy.
        writeln!(
            std::io::stdout().lock(),
            "rendered-component-root: imports={:?} exports={:?}",
            interface.imports,
            interface.exports
        )
        .expect("write CI fixture evidence");
        // Compare actual binary imports/exports with the SDK's existing WIT,
        // using the worker's canonical surface comparison (not a second list).
        let wit = CANONICAL_MODULE_WIT;
        inspect_wit_contract(
            &interface,
            rustok_modules::MODULE_BUILD_WIT_WORLD,
            rustok_modules::MODULE_BUILD_WIT_VERSION,
            wit,
        )
        .expect("rendered component must expose exactly the admitted root surface");
        writeln!(
            std::io::stdout().lock(),
            "rendered-component: imports={} exports={} bytes={} sha256={}",
            interface.imports.len(),
            interface.exports.len(),
            bytes.len(),
            hex::encode(Sha256::digest(&bytes))
        )
        .expect("write CI fixture evidence");
    }

    /// Verify the actual pinned extractor's package/world identity and exact
    /// signature contract. Record the decision before asserting acceptance;
    /// this remains local prepublication evidence, not full worker admission.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires the rendered component and verified wasm-tools CI fixture"]
    async fn rendered_component_reports_extracted_wit_contract_decision() {
        let component = read_rendered_component_fixture();
        let interface = inspect_component_interface(&component).unwrap();
        let root = PathBuf::from(std::env::var_os("RUNNER_TEMP").expect("CI temp directory"))
            .canonicalize()
            .unwrap();
        let tool_digest = "sha256:694cb37dcda84a5d557334c1db882b986e43061abdb0af976b41b1614ee4530b";
        let inspector = WitContractInspector::new(
            root.join("rustok-wasm-tools/wasm-tools"),
            tool_digest.to_owned(),
        )
        .expect("exact verified wasm-tools release binary");
        assert!(inspector.is_ready());
        let wit = run_wasm_tools_wit(
            &inspector.wasm_tools,
            &component,
            16 * 1024,
            Instant::now() + std::time::Duration::from_secs(15),
        )
        .await
        .expect("actual pinned WIT extraction");
        let mut resolve = Resolve::default();
        let package_id = resolve
            .push_str("component.wit", &wit)
            .unwrap_or_else(|error| {
                panic!(
                    "actual extracted WIT could not be resolved: {error}; bounded output: {wit:?}"
                )
            });
        let package = &resolve.packages[package_id];
        assert_eq!(
            package.worlds.len(),
            1,
            "fixture must decode to one root world"
        );
        let world_id = *package.worlds.values().next().unwrap();
        let world = &resolve.worlds[world_id];
        let imports = world_surface_names(&resolve, world.imports.keys()).unwrap();
        let exports = world_surface_names(&resolve, world.exports.keys()).unwrap();
        let actual = normalize_interface_for_wit(&interface).unwrap();
        assert_eq!(imports, actual.imports);
        assert_eq!(exports, actual.exports);
        // Check the actual extractor output against the canonical SDK source.
        // Record any mismatch before failing the real extracted-WIT gate.
        let expected_world = rustok_modules::MODULE_BUILD_WIT_WORLD;
        let expected_version = rustok_modules::MODULE_BUILD_WIT_VERSION;
        let decision =
            match inspect_wit_contract(&interface, expected_world, expected_version, &wit) {
                Ok(()) => "accepted_by_current_wit_comparator",
                Err(WitContractError::Mismatch) => "wit_contract_mismatch",
                Err(other) => panic!("unexpected extractor/comparator error: {other}"),
            };
        let canonical = CANONICAL_MODULE_WIT;
        inspect_wit_contract(&interface, expected_world, expected_version, canonical)
            .expect("canonical source/root comparison control");
        assert!(matches!(
            inspect_wit_contract(
                &interface,
                "rustok:module/not-the-world",
                expected_version,
                canonical
            ),
            Err(WitContractError::Mismatch)
        ));
        writeln!(
            std::io::stdout().lock(),
            "rendered-extracted-wit: {}",
            json!({
                "scope": "packaged-sdk-extracted-wit-diagnostic",
                "component_sha256": hex::encode(Sha256::digest(&component)),
                "tool_sha256": inspector.digest(),
                "extracted_wit_sha256": hex::encode(Sha256::digest(wit.as_bytes())),
                "extracted_wit_bytes": wit.len(),
                "canonical_wit_sha256": hex::encode(Sha256::digest(canonical.as_bytes())),
                "decoded_package": package.name.to_string(),
                "decoded_world": world.name,
                "imports": imports,
                "exports": exports,
                "expected_world": expected_world,
                "expected_version": expected_version,
                "decision": decision,
            })
        )
        .expect("write CI fixture evidence");
        assert_eq!(
            decision, "accepted_by_current_wit_comparator",
            "actual extracted WIT must satisfy the canonical signature contract"
        );
    }

    fn canonical_root_surface() -> ModuleBuildComponentInterface {
        ModuleBuildComponentInterface {
            imports: vec!["rustok:module/host@1.0.0".into()],
            exports: vec!["run".into()],
        }
    }

    // Text fixture for the decoder's documented synthetic root packaging. The
    // real pinned extractor is exercised separately on both actual binaries.
    fn synthetic_root_wit() -> String {
        let (interface, world) = CANONICAL_MODULE_WIT
            .strip_prefix("package rustok:module@1.0.0;")
            .unwrap()
            .split_once("world module-runtime {")
            .unwrap();
        let world = world.replace("import host;", "import rustok:module/host@1.0.0;");
        format!(
            "package root:component;\nworld root {{{world}\npackage rustok:module@1.0.0 {{\n{interface}\n}}"
        )
    }

    fn check_canonical_wit(
        interface: &ModuleBuildComponentInterface,
        wit: &str,
    ) -> Result<(), WitContractError> {
        inspect_wit_contract(
            interface,
            rustok_modules::MODULE_BUILD_WIT_WORLD,
            rustok_modules::MODULE_BUILD_WIT_VERSION,
            wit,
        )
    }

    #[test]
    fn wit_contract_accepts_canonical_and_exact_synthetic_root() {
        let interface = canonical_root_surface();
        check_canonical_wit(&interface, CANONICAL_MODULE_WIT).unwrap();
        check_canonical_wit(&interface, &synthetic_root_wit()).unwrap();
    }

    #[test]
    fn wit_contract_rejects_substituted_request_and_decoded_identities() {
        let interface = canonical_root_surface();
        let synthetic = synthetic_root_wit();
        for (world, version) in [
            (
                "rustok:module/other",
                rustok_modules::MODULE_BUILD_WIT_VERSION,
            ),
            (rustok_modules::MODULE_BUILD_WIT_WORLD, "2.0.0"),
            ("root:component/root", "1.0.0"),
        ] {
            assert!(matches!(
                inspect_wit_contract(&interface, world, version, &synthetic),
                Err(WitContractError::Mismatch)
            ));
        }
        for (from, to) in [
            ("package root:component;", "package other:component;"),
            ("package root:component;", "package root:component@1.0.0;"),
            ("world root {", "world other {"),
            ("rustok:module@1.0.0", "rustok:module@2.0.0"),
        ] {
            // The versioned interface reference must be changed together
            // with the package declaration to form a valid alternate WIT.
            let changed = synthetic.replace(from, to);
            let changed = if from == "rustok:module@1.0.0" {
                changed.replace("rustok:module/host@1.0.0", "rustok:module/host@2.0.0")
            } else {
                changed
            };
            Resolve::default()
                .push_str("changed.wit", &changed)
                .unwrap();
            let mut actual = interface.clone();
            if from == "rustok:module@1.0.0" {
                actual.imports = vec!["rustok:module/host@2.0.0".into()];
            }
            assert!(
                matches!(
                    check_canonical_wit(&actual, &changed),
                    Err(WitContractError::Mismatch)
                ),
                "identity substitution must be rejected: {from} -> {to}"
            );
        }
    }

    #[test]
    fn wit_contract_rejects_signature_drift_with_unchanged_root_names() {
        let interface = canonical_root_surface();
        let synthetic = synthetic_root_wit();
        for (from, to) in [
            ("operation: string", "operation: u32"),
            (
                "export run: func(input: string)",
                "export run: func(input: u32)",
            ),
            ("result<string, string>", "result<string, u32>"),
            ("invoke: func(", "unexpected: func("),
            ("interface host {", "interface host { extra: func();"),
            ("interface host {", "interface host { type extra = u32;"),
            (
                "capability: string,\n        operation: string,",
                "operation: string,\n        capability: string,",
            ),
            (
                "export run: func(input: string)",
                "export run: async func(input: string)",
            ),
        ] {
            assert!(
                synthetic.contains(from),
                "mutation must change actual source: {from}"
            );
            let changed = synthetic.replace(from, to);
            Resolve::default()
                .push_str("changed.wit", &changed)
                .unwrap();
            assert!(
                matches!(
                    check_canonical_wit(&interface, &changed),
                    Err(WitContractError::Mismatch)
                ),
                "signature substitution must be rejected: {from} -> {to}"
            );
        }
    }

    #[test]
    fn wit_contract_rejects_root_drift_even_when_decoded_and_actual_agree() {
        let interface = canonical_root_surface();
        let synthetic = synthetic_root_wit();
        let mut missing = interface.clone();
        missing.imports.clear();
        assert!(matches!(
            check_canonical_wit(&missing, &synthetic),
            Err(WitContractError::Mismatch)
        ));

        let changed = synthetic.replace("world root {", "world root { export extra: func();");
        Resolve::default()
            .push_str("changed.wit", &changed)
            .unwrap();
        let mut actual = interface.clone();
        actual.exports.push("extra".into());
        assert!(matches!(
            check_canonical_wit(&actual, &changed),
            Err(WitContractError::Mismatch)
        ));

        let changed = synthetic.replace("world root {", "world root { import ambient: func();");
        Resolve::default()
            .push_str("changed.wit", &changed)
            .unwrap();
        let mut actual = interface;
        actual.imports.push("ambient".into());
        assert!(matches!(
            check_canonical_wit(&actual, &changed),
            Err(WitContractError::Mismatch)
        ));
    }

    #[test]
    fn provenance_rejects_a_substituted_immutable_request_fact() {
        let document = provenance();
        let expectation = evidence_expectation();
        assert!(inspect_slsa_provenance(&document, &expectation).is_ok());

        let mut substituted = evidence_expectation();
        substituted.sdk_version = "1.2.4".to_string();
        assert!(matches!(
            inspect_slsa_provenance(&document, &substituted),
            Err(BuildEvidenceError::ProvenanceInvalid)
        ));

        let mut substituted = evidence_expectation();
        substituted.scenario_digest = digest('h');
        assert!(matches!(
            inspect_slsa_provenance(&document, &substituted),
            Err(BuildEvidenceError::ProvenanceInvalid)
        ));

        let mut substituted = evidence_expectation();
        substituted.scenario_result = json!("expected_error");
        assert!(matches!(
            inspect_slsa_provenance(&document, &substituted),
            Err(BuildEvidenceError::ProvenanceInvalid)
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn worker_finalizes_the_descriptor_once_with_the_verified_component_digest() {
        let source_bytes = serde_json::to_vec(&json!({
            "schema_version": rustok_modules::MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
            "slug": "example",
            "version": "1.0.0",
            "payload_kind": "wasm_component",
            "module_kind": "optional",
            "runtime_abi": rustok_modules::MODULE_BUILD_RUNTIME_ABI,
            "platform_compatibility": "^0.1",
            "entrypoint": "run"
        }))
        .expect("serialize source manifest");
        let source =
            ModuleArtifactSourceManifest::parse(&source_bytes).expect("parse source manifest");
        let output = TestDirectory::create();

        let output_dir = OutputDirectory::open(&output.0).unwrap();
        let produced =
            finalize_descriptor(source, &output_dir, digest('c')).expect("finalize descriptor");
        let descriptor_bytes =
            fs::read(output.0.join(DESCRIPTOR_OUTPUT_FILE)).expect("read descriptor");
        let descriptor: ModuleArtifactDescriptor =
            serde_json::from_slice(&descriptor_bytes).expect("parse finalized descriptor");
        assert_eq!(descriptor, produced.0);
        assert_eq!(descriptor.artifact_digest, digest('c'));
        assert!(descriptor.validate().is_ok());

        let duplicate = ModuleArtifactSourceManifest::parse(&source_bytes)
            .expect("parse duplicate source manifest");
        assert!(matches!(
            finalize_descriptor(duplicate, &output_dir, digest('d')),
            Err(ArtifactDescriptorError::Invalid)
        ));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn failed_wasm_tools_exit_is_not_a_proven_wit_mismatch() {
        use std::os::unix::fs::PermissionsExt;
        let root = TestDirectory::create();
        let executable = root.0.join("wasm-tools");
        fs::write(&executable, b"#!/bin/sh\nexit 7\n").unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let pin = PinnedTool::new(
            executable,
            format!(
                "sha256:{}",
                hex::encode(Sha256::digest(b"#!/bin/sh\nexit 7\n"))
            ),
            "test wasm-tools",
        )
        .unwrap();
        let result = super::run_wasm_tools_wit(
            &pin,
            b"component bytes",
            1024,
            tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        )
        .await;
        assert!(matches!(result, Err(super::WitContractError::Internal(_))));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn wasm_tools_receives_exact_component_bytes_over_stdin() {
        use std::os::unix::fs::PermissionsExt;
        let root = TestDirectory::create();
        let executable = root.0.join("wasm-tools");
        let script = br#"#!/bin/sh
[ "$#" = 2 ] && [ "$1" = component ] && [ "$2" = wit ] || exit 7
/bin/cat
"#;
        fs::write(&executable, script).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let pin = PinnedTool::new(
            executable.clone(),
            format!("sha256:{}", hex::encode(Sha256::digest(script))),
            "test wasm-tools",
        )
        .unwrap();
        assert_eq!(
            run_wasm_tools_wit(
                &pin,
                b"exact component",
                1024,
                Instant::now() + std::time::Duration::from_secs(5)
            )
            .await
            .unwrap(),
            "exact component"
        );
        fs::write(executable, b"mutated").unwrap();
        assert!(matches!(
            run_wasm_tools_wit(
                &pin,
                b"exact component",
                1024,
                Instant::now() + std::time::Duration::from_secs(5)
            )
            .await,
            Err(WitContractError::Internal(_))
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn publication_uses_finalized_descriptor_not_mutable_diagnostic_file() {
        use rustok_modules::{
            ModuleBuildEvidence, ModuleBuildMetrics, ModuleBuildNextAction, ModuleBuildOutcome,
            ModuleBuildValidationOutcome, ModuleBuildValidationResult,
        };
        use rustok_sandbox::{LocalSandboxScenarioComparison, LocalSandboxScenarioResult};
        let request = crate::runner::tests::fixture_request();
        let root = TestDirectory::create();
        let directory = OutputDirectory::open(&root.0).unwrap();
        let component = b"component fixture for publication binding";
        let payload_digest = format!("sha256:{}", hex::encode(Sha256::digest(component)));
        let sbom = serde_json::to_vec(&json!({"bomFormat":"CycloneDX","specVersion":"1.6","metadata":{"component":{}},"components":[]})).unwrap();
        let provenance = serde_json::to_vec(&json!({"_type":"https://in-toto.io/Statement/v1","predicateType":"https://slsa.dev/provenance/v1","predicate":{},"subject":[{"digest":{"sha256":&payload_digest[7..]}}]})).unwrap();
        directory
            .write_new(COMPONENT_OUTPUT_FILE, component)
            .unwrap();
        directory.write_new(SBOM_OUTPUT_FILE, &sbom).unwrap();
        directory
            .write_new(PROVENANCE_OUTPUT_FILE, &provenance)
            .unwrap();
        let result = ModuleBuildResult {
            protocol_version: request.protocol_version,
            request_id: request.request_id,
            tenant_id: request.context.tenant_id.unwrap(),
            attempt: request.attempt,
            outcome: ModuleBuildOutcome::Succeeded,
            source_digest: request.source.digest.clone(),
            dependency_lock_digest: request.dependency_policy.lock_digest.clone(),
            toolchain_digest: request.toolchain.protocol_digest(),
            wit_digest: request.wit.protocol_digest(),
            component_digest: Some(payload_digest.clone()),
            sbom_digest: Some(format!("sha256:{}", hex::encode(Sha256::digest(&sbom)))),
            provenance_digest: Some(format!(
                "sha256:{}",
                hex::encode(Sha256::digest(&provenance))
            )),
            component_interface: Some(ModuleBuildComponentInterface {
                exports: vec!["run".into()],
                imports: vec![],
            }),
            evidence: ModuleBuildEvidence {
                log_reference: "cas://logs/1".into(),
                policy_report_reference: "cas://reports/1".into(),
                validation_results: request
                    .validation_profiles
                    .iter()
                    .map(|profile| ModuleBuildValidationResult {
                        profile: *profile,
                        outcome: ModuleBuildValidationOutcome::Passed,
                    })
                    .collect(),
                scenario_comparison: Some(LocalSandboxScenarioComparison {
                    scenario_digest: request.scenario.digest.clone(),
                    result: LocalSandboxScenarioResult::Success,
                }),
                diagnostics: vec![],
            },
            publication: None,
            metrics: ModuleBuildMetrics {
                duration_ms: 1,
                peak_memory_bytes: 1,
                output_bytes: 1,
            },
            retryable: false,
            next_action: ModuleBuildNextAction::AdmitArtifact,
        };
        result.validate_against(&request).unwrap();
        let source = ModuleArtifactSourceManifest::parse(&serde_json::to_vec(&json!({
            "schema_version":rustok_modules::MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
            "slug":request.expected_module_slug,"version":request.expected_version,
            "payload_kind":"wasm_component","module_kind":"optional",
            "runtime_abi":request.runtime_abi,"platform_compatibility":"^0.1","entrypoint":"run",
        })).unwrap()).unwrap();
        let descriptor = finalize_descriptor(source, &directory, payload_digest).unwrap();
        let mut substituted = descriptor.0.clone();
        substituted.platform_compatibility = "^9.0".into();
        fs::write(
            root.0.join(DESCRIPTOR_OUTPUT_FILE),
            serde_json::to_vec(&substituted).unwrap(),
        )
        .unwrap();
        let bundle = collect_publication_bundle(&directory, &request, &result, descriptor).unwrap();
        assert_eq!(bundle.descriptor.platform_compatibility, "^0.1");
        assert_eq!(bundle.payload, component);
    }
}
