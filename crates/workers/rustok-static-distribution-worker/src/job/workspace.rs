use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

use rustok_build_source::{ArchiveLimits, CasArchiveError, CasArchiveReceipt, CasArchiveStore};
use rustok_distribution::generate_static_distribution;
use rustok_manifest::{
    deployment::{DeploymentPackage, validate_deployment_selection},
    parse_modules_manifest, validate_modules_manifest,
};

use super::{
    PreparedStaticDistributionWorkspace, StaticDistributionJobConfig, StaticDistributionJobError,
    StaticDistributionJobRequest, create_directory_path, digest_bytes, io_error,
    remove_owned_workspace, validate_directory, write_new_file,
};

const MAX_CARGO_MANIFEST_BYTES: u64 = 2 * 1024 * 1024;
const MAX_CARGO_LOCK_BYTES: u64 = 32 * 1024 * 1024;

fn create_source_store_and_limits(
    config: &StaticDistributionJobConfig,
) -> Result<(CasArchiveStore, ArchiveLimits), StaticDistributionJobError> {
    let source_store = CasArchiveStore::new(config.cas_root.clone())?;
    let limits = ArchiveLimits::new(
        config.max_archive_bytes,
        config.max_source_extracted_bytes,
        config.max_archive_entries,
    )?;
    Ok((source_store, limits))
}

/// Candidate preparation outputs; the consumer must use this exact snapshot
/// and digest instead of the platform archive's default modules.toml.
#[derive(Debug)]
pub struct PreparedNativeCandidateWorkspace {
    pub(super) files: NativeCandidateFiles,
    pub(super) binding: rustok_build::NativeCandidateOverlayBinding,
    pub(super) source_lock_digest: String,
}

#[derive(Debug)]
pub(super) struct NativeCandidateFiles {
    pub(super) workspace: PathBuf,
    pub(super) manifest_path: PathBuf,
    pub(super) manifest_sha256: String,
}

impl PreparedNativeCandidateWorkspace {
    pub fn workspace(&self) -> &Path {
        &self.files.workspace
    }

    pub fn manifest_path(&self) -> &Path {
        &self.files.manifest_path
    }

    pub fn manifest_sha256(&self) -> &str {
        &self.files.manifest_sha256
    }
}

/// Stage reviewed native code and its exact admitted manifest for later
/// execution. No promoted-module generator, Cargo, signer, or rollout is
/// invoked here. A native worker claim must still recheck serving freshness.
pub fn materialize_native_candidate_workspace(
    job_dir: &Path,
    input: &rustok_modules::NativeCandidateSource,
    config: &StaticDistributionJobConfig,
) -> Result<PreparedNativeCandidateWorkspace, StaticDistributionJobError> {
    let release = input.release_input();
    materialize_native_workspace_input(
        job_dir,
        &input.admission().binding,
        release.manifest_bytes(),
        release.manifest_sha256(),
        release.execution_plan(),
        config,
    )
}

/// Remote claim DTO: checked worker input, not an owner authorization.
pub fn materialize_native_candidate_descriptor(
    job_dir: &Path,
    input: &rustok_modules::NativeCandidateWorkDescriptor,
    config: &StaticDistributionJobConfig,
) -> Result<PreparedNativeCandidateWorkspace, StaticDistributionJobError> {
    input
        .validate()
        .map_err(|err| StaticDistributionJobError::InvalidInput(err.to_string()))?;
    let (source_store, _) = create_source_store_and_limits(config)?;
    let overlay = rustok_build::load_native_candidate_overlay(
        &source_store,
        &input.overlay_digest,
        &input.binding,
    )
    .map_err(|err| StaticDistributionJobError::InvalidInput(err.to_string()))?;
    if overlay != input.manifest_toml.as_bytes() {
        return Err(StaticDistributionJobError::InvalidInput(
            "remote native overlay differs from the pinned manifest".into(),
        ));
    }
    materialize_native_workspace_input(
        job_dir,
        &input.binding,
        input.manifest_toml.as_bytes(),
        &input.binding.manifest_sha256,
        &input.execution_plan,
        config,
    )
}

fn materialize_native_workspace_input(
    job_dir: &Path,
    binding: &rustok_build::NativeCandidateOverlayBinding,
    manifest: &[u8],
    manifest_sha256: &str,
    plan: &rustok_build::BuildExecutionPlan,
    config: &StaticDistributionJobConfig,
) -> Result<PreparedNativeCandidateWorkspace, StaticDistributionJobError> {
    config.validate_runtime()?;
    if plan.cargo_package != "rustok-server"
        || !plan.cargo_no_default_features
        || plan.cargo_target.as_deref() != Some(config.build_target.as_str())
    {
        return Err(StaticDistributionJobError::InvalidInput(
            "native candidate does not match the worker target and explicit server build policy"
                .into(),
        ));
    }
    let (source_store, limits) = create_source_store_and_limits(config)?;
    let prepared = prepare_native_workspace(
        job_dir,
        &source_store,
        &binding.platform_source_digest,
        manifest,
        manifest_sha256,
        limits,
        config.max_total_extracted_bytes,
    )?;
    // The CAS archive can be from a different source revision than the
    // control plane. Never hand that workspace back as build-ready on drift.
    let validation = (|| {
        validate_native_workspace_plan(&prepared, manifest, plan, config)?;
        super::digest_bounded_regular(
            &prepared.workspace.join(super::WORKSPACE_LOCK_FILE),
            MAX_CARGO_LOCK_BYTES,
        )
    })();
    match validation {
        Ok(source_lock_digest) => Ok(PreparedNativeCandidateWorkspace {
            files: prepared,
            binding: binding.clone(),
            source_lock_digest,
        }),
        Err(error) => {
            if let Some(parent) = prepared.workspace.parent() {
                remove_owned_workspace(parent, &prepared.workspace);
            }
            Err(error)
        }
    }
}

pub(super) fn validate_native_workspace_plan(
    files: &NativeCandidateFiles,
    admitted_manifest: &[u8],
    plan: &rustok_build::BuildExecutionPlan,
    config: &StaticDistributionJobConfig,
) -> Result<(), StaticDistributionJobError> {
    let manifest = read_bounded_regular(&files.manifest_path, admitted_manifest.len() as u64)?;
    if manifest != admitted_manifest {
        return Err(StaticDistributionJobError::InvalidInput(
            "native candidate manifest no longer matches the owner's exact bytes".into(),
        ));
    }
    validate_native_package_selection(&files.workspace, &manifest)?;
    let server_cargo = read_bounded_regular(
        &files.workspace.join("apps/server/Cargo.toml"),
        MAX_CARGO_MANIFEST_BYTES,
    )?;
    super::native_plan::validate_native_server_plan(
        &manifest,
        &server_cargo,
        plan,
        &config.build_target,
    )
}

fn validate_native_package_selection(
    workspace: &Path,
    manifest: &[u8],
) -> Result<(), StaticDistributionJobError> {
    let invalid = StaticDistributionJobError::InvalidInput;
    let manifest = parse_modules_manifest(
        std::str::from_utf8(manifest)
            .map_err(|_| invalid("native manifest is not UTF-8".into()))?,
    )
    .map_err(|error| invalid(format!("invalid native manifest: {error}")))?;
    validate_modules_manifest(&manifest)
        .map_err(|error| invalid(format!("invalid native manifest: {error}")))?;

    let root = fs::canonicalize(workspace).map_err(io_error)?;
    let mut packages = BTreeMap::new();
    for (slug, spec) in &manifest.modules {
        let relative = spec
            .path
            .as_ref()
            .filter(|_| spec.source == "path")
            .ok_or_else(|| {
                invalid(format!(
                    "Module '{slug}' package evidence is not materialized"
                ))
            })?;
        let directory = root.join(validated_relative_path(relative)?);
        let canonical = fs::canonicalize(&directory).map_err(io_error)?;
        if canonical != directory || !canonical.starts_with(&root) {
            return Err(invalid(format!(
                "Module '{slug}' package path is redirected"
            )));
        }
        validate_directory(&canonical, "native package directory")?;

        let cargo = read_bounded_regular(&canonical.join("Cargo.toml"), MAX_CARGO_MANIFEST_BYTES)?;
        let cargo = std::str::from_utf8(&cargo)
            .map_err(|_| invalid(format!("Module '{slug}' Cargo manifest is not UTF-8")))?;
        let cargo: toml::Value = toml::from_str(cargo).map_err(|error| {
            invalid(format!(
                "Module '{slug}' Cargo manifest is invalid: {error}"
            ))
        })?;
        if cargo
            .get("package")
            .and_then(|package| package.get("name"))
            .and_then(toml::Value::as_str)
            != Some(spec.crate_name.as_str())
        {
            return Err(invalid(format!(
                "Module '{slug}' release crate identity mismatch"
            )));
        }

        let raw = read_bounded_regular(
            &canonical.join("rustok-module.toml"),
            MAX_CARGO_MANIFEST_BYTES,
        )?;
        let raw = std::str::from_utf8(&raw)
            .map_err(|_| invalid(format!("Module '{slug}' package is not UTF-8")))?;
        let package = DeploymentPackage::parse(raw)
            .map_err(|error| invalid(format!("Module '{slug}' package is invalid: {error}")))?;
        packages.insert(slug.clone(), package);
    }
    validate_deployment_selection(&manifest, &packages)
        .map_err(|error| invalid(format!("invalid native package selection: {error}")))
}

fn prepare_native_workspace(
    job_dir: &Path,
    source_store: &CasArchiveStore,
    code_digest: &str,
    manifest: &[u8],
    manifest_sha256: &str,
    limits: ArchiveLimits,
    max_total_extracted_bytes: u64,
) -> Result<NativeCandidateFiles, StaticDistributionJobError> {
    if digest_bytes(manifest).strip_prefix("sha256:") != Some(manifest_sha256) {
        return Err(StaticDistributionJobError::InvalidInput(
            "native candidate manifest digest does not match its admitted bytes".into(),
        ));
    }
    validate_directory(job_dir, "native candidate job directory")?;
    let job_dir = fs::canonicalize(job_dir).map_err(io_error)?;
    let workspace = job_dir.join("native-candidate-workspace");
    let extracted = source_store.materialize(
        &format!("cas://{code_digest}"),
        code_digest,
        &workspace,
        limits,
    )?;
    // Only the call that successfully created this workspace may clean it up.
    let result = (|| {
        if extracted
            .extracted_bytes
            .checked_add(manifest.len() as u64)
            .is_none_or(|total| total > max_total_extracted_bytes)
        {
            return Err(StaticDistributionJobError::Source(
                CasArchiveError::ResourceLimit,
            ));
        }
        let manifest_path = workspace.join(".rustok-native-candidate.toml");
        write_new_file(&manifest_path, manifest)?;
        Ok(NativeCandidateFiles {
            workspace: workspace.clone(),
            manifest_path,
            manifest_sha256: manifest_sha256.to_owned(),
        })
    })();
    if result.is_err() {
        remove_owned_workspace(&job_dir, &workspace);
    }
    result
}

pub fn materialize_static_distribution_workspace(
    job_dir: &Path,
    request: &StaticDistributionJobRequest,
    generated_manifest_bytes: &[u8],
    cargo_dependencies_bytes: &[u8],
    registry_source_bytes: &[u8],
    config: &StaticDistributionJobConfig,
) -> Result<PreparedStaticDistributionWorkspace, StaticDistributionJobError> {
    let payloads = GeneratedDistributionPayloads {
        manifest_bytes: generated_manifest_bytes,
        cargo_dependencies_bytes,
        registry_source_bytes,
    };
    let generated = validate_materialization_inputs(job_dir, request, config, &payloads)?;
    let job_dir = fs::canonicalize(job_dir).map_err(io_error)?;
    let workspace = job_dir.join("workspace");
    let (source_store, limits) = create_source_store_and_limits(config)?;
    materialize_owned_workspace(
        &source_store,
        &workspace,
        request,
        &generated,
        &payloads,
        config,
        limits,
    )
}

fn materialize_owned_workspace(
    source_store: &CasArchiveStore,
    workspace: &Path,
    request: &StaticDistributionJobRequest,
    generated: &rustok_distribution::GeneratedStaticDistributionFiles,
    payloads: &GeneratedDistributionPayloads<'_>,
    config: &StaticDistributionJobConfig,
    limits: ArchiveLimits,
) -> Result<PreparedStaticDistributionWorkspace, StaticDistributionJobError> {
    let job_dir = workspace.parent().ok_or_else(|| {
        StaticDistributionJobError::InvalidInput("static workspace has no job directory".into())
    })?;
    // CAS owns cleanup if its create-new extraction fails. Only a call
    // which successfully created the platform workspace may remove it.
    let platform_source = source_store.materialize(
        &request.work_item.build.platform_source_reference,
        &request.work_item.build.platform_source_digest,
        workspace,
        limits,
    )?;
    let result = materialize_sources_and_apply(
        source_store,
        workspace,
        platform_source,
        generated,
        payloads,
        config,
        limits,
    );
    if result.is_err() {
        remove_owned_workspace(job_dir, workspace);
    }
    result
}

struct GeneratedDistributionPayloads<'a> {
    manifest_bytes: &'a [u8],
    cargo_dependencies_bytes: &'a [u8],
    registry_source_bytes: &'a [u8],
}

fn validate_materialization_inputs(
    job_dir: &Path,
    request: &StaticDistributionJobRequest,
    config: &StaticDistributionJobConfig,
    payloads: &GeneratedDistributionPayloads<'_>,
) -> Result<rustok_distribution::GeneratedStaticDistributionFiles, StaticDistributionJobError> {
    config.validate_runtime()?;
    request.work_item.validate().map_err(|error| {
        StaticDistributionJobError::InvalidInput(format!("work item is invalid: {error}"))
    })?;
    if request.toolchain_digest != config.toolchain_digest
        || request.build_target != config.build_target
    {
        return Err(StaticDistributionJobError::InvalidInput(
            "request does not match the job-config toolchain and target".to_string(),
        ));
    }
    validate_directory(job_dir, "job directory")?;
    let generated = generate_static_distribution(&request.work_item).map_err(|error| {
        StaticDistributionJobError::InvalidInput(format!(
            "generated distribution is invalid: {error}"
        ))
    })?;
    if generated.manifest.output_digest != request.generated_output_digest
        || generated.manifest_json != payloads.manifest_bytes
        || generated.cargo_dependencies_toml.as_bytes() != payloads.cargo_dependencies_bytes
        || generated.registry_source.as_bytes() != payloads.registry_source_bytes
    {
        return Err(StaticDistributionJobError::InvalidInput(
            "generated files do not match the immutable request".to_string(),
        ));
    }
    Ok(generated)
}

fn apply_workspace_modifications(
    workspace: &Path,
    generated: &rustok_distribution::GeneratedStaticDistributionFiles,
    payloads: &GeneratedDistributionPayloads<'_>,
) -> Result<(), StaticDistributionJobError> {
    apply_cargo_dependencies(
        workspace,
        &generated.manifest.cargo_manifest_path,
        payloads.cargo_dependencies_bytes,
    )?;
    replace_generated_file(
        workspace,
        &generated.manifest.registry_source_path,
        payloads.registry_source_bytes,
        false,
    )?;
    replace_generated_file(
        workspace,
        &generated.manifest.manifest_path,
        payloads.manifest_bytes,
        true,
    )
}

fn materialize_sources_and_apply(
    source_store: &CasArchiveStore,
    workspace: &Path,
    platform_source: CasArchiveReceipt,
    generated: &rustok_distribution::GeneratedStaticDistributionFiles,
    payloads: &GeneratedDistributionPayloads<'_>,
    config: &StaticDistributionJobConfig,
    limits: ArchiveLimits,
) -> Result<PreparedStaticDistributionWorkspace, StaticDistributionJobError> {
    if platform_source.extracted_bytes > config.max_total_extracted_bytes {
        return Err(StaticDistributionJobError::Source(
            CasArchiveError::ResourceLimit,
        ));
    }
    let source_parent = workspace.join(".rustok").join("static-sources");
    create_directory_path(&source_parent)?;
    let (promoted_sources, total_extracted_bytes) = materialize_promoted_sources(
        source_store,
        workspace,
        &source_parent,
        &generated.manifest.sources,
        limits,
        config.max_total_extracted_bytes,
        platform_source.extracted_bytes,
    )?;
    apply_workspace_modifications(workspace, generated, payloads)?;
    Ok(PreparedStaticDistributionWorkspace {
        workspace: workspace.to_path_buf(),
        platform_source,
        promoted_sources,
        total_extracted_bytes,
    })
}

fn materialize_promoted_sources(
    source_store: &CasArchiveStore,
    workspace: &Path,
    source_parent: &Path,
    sources: &[rustok_distribution::GeneratedStaticDistributionSource],
    limits: ArchiveLimits,
    max_total_extracted_bytes: u64,
    mut total_extracted_bytes: u64,
) -> Result<(Vec<CasArchiveReceipt>, u64), StaticDistributionJobError> {
    let mut promoted_sources = Vec::with_capacity(sources.len());
    for source in sources {
        let relative = validated_relative_path(&source.materialization_path)?;
        let destination = workspace.join(relative);
        if destination.parent() != Some(source_parent) {
            return Err(StaticDistributionJobError::InvalidInput(
                "generated source path escaped the fixed materialization root".to_string(),
            ));
        }
        let receipt = source_store.materialize(
            &source.source_reference,
            &source.source_digest,
            &destination,
            limits,
        )?;
        total_extracted_bytes = total_extracted_bytes
            .checked_add(receipt.extracted_bytes)
            .ok_or(CasArchiveError::ResourceLimit)?;
        if total_extracted_bytes > max_total_extracted_bytes {
            return Err(StaticDistributionJobError::Source(
                CasArchiveError::ResourceLimit,
            ));
        }
        validate_promoted_package(&destination, source)?;
        promoted_sources.push(receipt);
    }
    Ok((promoted_sources, total_extracted_bytes))
}

fn validate_promoted_package(
    source_root: &Path,
    source: &rustok_distribution::GeneratedStaticDistributionSource,
) -> Result<(), StaticDistributionJobError> {
    let manifest_path = source_root.join("Cargo.toml");
    let manifest_bytes = read_bounded_regular(&manifest_path, MAX_CARGO_MANIFEST_BYTES)?;
    let manifest_text = std::str::from_utf8(&manifest_bytes).map_err(|_| {
        StaticDistributionJobError::InvalidInput("promoted Cargo manifest is not UTF-8".to_string())
    })?;
    let manifest = manifest_text.parse::<toml::Table>().map_err(|error| {
        StaticDistributionJobError::InvalidInput(format!(
            "promoted Cargo manifest is invalid: {error}"
        ))
    })?;
    let package = manifest
        .get("package")
        .and_then(toml::Value::as_table)
        .ok_or_else(|| {
            StaticDistributionJobError::InvalidInput(
                "promoted Cargo package table is missing".to_string(),
            )
        })?;
    if package.get("name").and_then(toml::Value::as_str) != Some(source.cargo_package.as_str())
        || package.get("version").and_then(toml::Value::as_str)
            != Some(source.module_version.as_str())
    {
        return Err(StaticDistributionJobError::InvalidInput(
            "promoted Cargo package identity does not match the reviewed release".to_string(),
        ));
    }
    let lock_path = source_root.join("Cargo.lock");
    let lock_bytes = read_bounded_regular(&lock_path, MAX_CARGO_LOCK_BYTES)?;
    if digest_bytes(&lock_bytes) != source.dependency_lock_digest {
        return Err(StaticDistributionJobError::InvalidInput(
            "promoted Cargo.lock does not match the reviewed dependency graph".to_string(),
        ));
    }
    Ok(())
}

fn apply_cargo_dependencies(
    workspace: &Path,
    relative_manifest_path: &str,
    cargo_dependencies_bytes: &[u8],
) -> Result<(), StaticDistributionJobError> {
    let relative = validated_relative_path(relative_manifest_path)?;
    let manifest_path = workspace.join(relative);
    let manifest_bytes = read_bounded_regular(&manifest_path, MAX_CARGO_MANIFEST_BYTES)?;
    let manifest_text = std::str::from_utf8(&manifest_bytes).map_err(|_| {
        StaticDistributionJobError::InvalidInput(
            "distribution Cargo manifest is not UTF-8".to_string(),
        )
    })?;
    let mut manifest = manifest_text.parse::<toml::Table>().map_err(|error| {
        StaticDistributionJobError::InvalidInput(format!(
            "distribution Cargo manifest is invalid: {error}"
        ))
    })?;
    let generated_dependencies = parse_dependencies_fragment(cargo_dependencies_bytes)?;
    insert_cargo_dependencies(&mut manifest, generated_dependencies)?;
    let output = toml::to_string_pretty(&manifest).map_err(|error| {
        StaticDistributionJobError::InvalidInput(format!(
            "distribution Cargo manifest could not be serialized: {error}"
        ))
    })?;
    overwrite_regular_file(&manifest_path, output.as_bytes())
}

fn parse_dependencies_fragment(
    cargo_dependencies_bytes: &[u8],
) -> Result<toml::Table, StaticDistributionJobError> {
    let fragment_text = std::str::from_utf8(cargo_dependencies_bytes).map_err(|_| {
        StaticDistributionJobError::InvalidInput(
            "generated Cargo dependency fragment is not UTF-8".to_string(),
        )
    })?;
    let fragment = format!("[dependencies]\n{fragment_text}")
        .parse::<toml::Table>()
        .map_err(|error| {
            StaticDistributionJobError::InvalidInput(format!(
                "generated Cargo dependency fragment is invalid: {error}"
            ))
        })?;
    fragment
        .get("dependencies")
        .and_then(toml::Value::as_table)
        .cloned()
        .ok_or_else(|| {
            StaticDistributionJobError::InvalidInput(
                "generated Cargo dependencies are missing".to_string(),
            )
        })
}

fn insert_cargo_dependencies(
    manifest: &mut toml::Table,
    generated_dependencies: toml::Table,
) -> Result<(), StaticDistributionJobError> {
    let dependencies = manifest
        .entry("dependencies")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        .as_table_mut()
        .ok_or_else(|| {
            StaticDistributionJobError::InvalidInput(
                "distribution dependencies are not a table".to_string(),
            )
        })?;
    for (alias, dependency) in generated_dependencies {
        if dependencies.contains_key(&alias) {
            return Err(StaticDistributionJobError::InvalidInput(format!(
                "generated dependency alias already exists: {alias}"
            )));
        }
        dependencies.insert(alias, dependency);
    }
    Ok(())
}

fn replace_generated_file(
    workspace: &Path,
    relative_path: &str,
    bytes: &[u8],
    create_parent: bool,
) -> Result<(), StaticDistributionJobError> {
    let relative = validated_relative_path(relative_path)?;
    let path = workspace.join(relative);
    let parent = path.parent().ok_or_else(|| {
        StaticDistributionJobError::InvalidInput("generated output path has no parent".to_string())
    })?;
    if create_parent {
        create_directory_path(parent)?;
    } else {
        validate_directory(parent, "generated output parent")?;
    }
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            Err(StaticDistributionJobError::InvalidInput(
                "generated output target is not a regular file".to_string(),
            ))
        }
        Ok(_) => overwrite_regular_file(&path, bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && create_parent => {
            write_new_file(&path, bytes)
        }
        Err(error) => Err(io_error(error)),
    }
}

fn validated_relative_path(value: &str) -> Result<PathBuf, StaticDistributionJobError> {
    let path = PathBuf::from(value);
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || !path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err(StaticDistributionJobError::InvalidInput(
            "generated output path is unsafe".to_string(),
        ));
    }
    Ok(path)
}

fn read_bounded_regular(
    path: &Path,
    max_bytes: u64,
) -> Result<Vec<u8>, StaticDistributionJobError> {
    let metadata = fs::symlink_metadata(path).map_err(io_error)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() > max_bytes {
        return Err(StaticDistributionJobError::InvalidInput(
            "job file is not a bounded regular file".to_string(),
        ));
    }
    let mut file = fs::File::open(path).map_err(io_error)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(io_error)?;
    Ok(bytes)
}

fn overwrite_regular_file(path: &Path, bytes: &[u8]) -> Result<(), StaticDistributionJobError> {
    let metadata = fs::symlink_metadata(path).map_err(io_error)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(StaticDistributionJobError::InvalidInput(
            "workspace output target is not a regular file".to_string(),
        ));
    }
    let mut file = OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .map_err(io_error)?;
    file.write_all(bytes).map_err(io_error)?;
    file.sync_all().map_err(io_error)
}

#[cfg(test)]
mod native_candidate_tests {
    use super::*;
    use rustok_build_source::{CasArchivePublisher, SourceArchiveBuilder};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir()
                .join(format!("rustok-native-candidate-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn publish_source(&self, reserved_path: bool) -> (CasArchiveStore, String, ArchiveLimits) {
            let source = self.0.join("source");
            let cas = self.0.join("cas");
            let archive = self.0.join("source.tar");
            fs::create_dir(&source).unwrap();
            fs::create_dir(&cas).unwrap();
            fs::write(source.join("modules.toml"), b"schema = 2\n[modules]\n").unwrap();
            if reserved_path {
                fs::write(
                    source.join(".rustok-native-candidate.toml"),
                    b"not the candidate",
                )
                .unwrap();
            }
            let limits = ArchiveLimits::new(65536, 32768, 8).unwrap();
            let receipt = SourceArchiveBuilder::new(limits)
                .write(&source, &archive)
                .unwrap();
            CasArchivePublisher::new(cas.clone())
                .unwrap()
                .publish(&archive, &receipt.source_digest, limits)
                .unwrap();
            (
                CasArchiveStore::new(cas).unwrap(),
                receipt.source_digest,
                limits,
            )
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                tracing::warn!(%error, "failed to remove native candidate fixture");
            }
        }
    }

    #[test]
    fn native_owner_descriptor_rejects_wrong_cas_overlay_before_build_io() {
        use rustok_build::{
            BuildCandidateBinding, BuildExecutionPlan, BuildRuntimeMode,
            NativeCandidateOverlayBinding,
        };
        use rustok_modules::{NativeCandidateLease, NativeCandidateWorkDescriptor};
        use uuid::Uuid;

        let fixture = Fixture::new();
        let (_, source_digest, limits) = fixture.publish_source(false);
        let build_id = Uuid::new_v4();
        let manifest = "schema = 2\n[modules]\n".to_string();
        let binding = NativeCandidateOverlayBinding {
            build_id,
            candidate: BuildCandidateBinding {
                base_revision: 4,
                base_manifest_hash: "a".repeat(64),
                target_manifest_hash: "b".repeat(64),
            },
            request_hash: "c".repeat(64),
            platform_source_digest: source_digest,
            manifest_sha256: digest_bytes(manifest.as_bytes())
                .strip_prefix("sha256:")
                .unwrap()
                .to_owned(),
        };
        let cas = fixture.0.join("cas");
        let overlay = fixture.0.join("overlay");
        fs::create_dir(&overlay).unwrap();
        let mut foreign_binding = binding.clone();
        foreign_binding.request_hash = "d".repeat(64);
        fs::write(
            overlay.join("candidate-binding.json"),
            serde_json::to_vec(&foreign_binding).unwrap(),
        )
        .unwrap();
        fs::write(overlay.join("modules.toml"), manifest.as_bytes()).unwrap();
        let archive = fixture.0.join("overlay.tar");
        let packed = SourceArchiveBuilder::new(limits)
            .write(&overlay, &archive)
            .unwrap();
        CasArchivePublisher::new(cas.clone())
            .unwrap()
            .publish(&archive, &packed.source_digest, limits)
            .unwrap();
        let descriptor = NativeCandidateWorkDescriptor {
            lease: NativeCandidateLease {
                build_id,
                request_id: Uuid::new_v4(),
                worker_id: Uuid::new_v4(),
                lease_id: Uuid::new_v4(),
                issued_at_ms: 1,
                expires_at_ms: 2,
            },
            binding,
            overlay_digest: packed.source_digest,
            manifest_toml: manifest,
            execution_plan: BuildExecutionPlan {
                runtime_mode: BuildRuntimeMode::Full,
                cargo_package: "rustok-server".into(),
                cargo_profile: "release".into(),
                cargo_target: Some("x86_64-unknown-linux-gnu".into()),
                cargo_no_default_features: true,
                cargo_features: vec!["mod-blog".into()],
                cargo_command: "cargo build".into(),
                admin_build: None,
                storefront_build: None,
            },
        };
        descriptor.validate().unwrap();
        let mut config = crate::contract_tests::sample_job_config();
        config.cas_root = cas;
        assert!(matches!(
            materialize_native_candidate_descriptor(&fixture.0, &descriptor, &config),
            Err(StaticDistributionJobError::InvalidInput(ref message)) if message.contains("admitted binding")
        ));
        let mut tampered = descriptor;
        tampered.manifest_toml.push_str("# tamper");
        assert!(matches!(
            materialize_native_candidate_descriptor(&fixture.0, &tampered, &config),
            Err(StaticDistributionJobError::InvalidInput(_))
        ));
        assert!(!fixture.0.join("native-candidate-workspace").exists());
    }

    #[test]
    fn static_materialization_refuses_to_delete_an_existing_workspace() {
        let fixture = Fixture::new();
        let (store, digest, limits) = fixture.publish_source(false);
        let work_item = crate::contract_tests::sample_work_item(digest);
        let generated = generate_static_distribution(&work_item).unwrap();
        let request = StaticDistributionJobRequest {
            contract: "rustok.static_distribution.job".into(),
            distribution_build_id: work_item.build.distribution_build_id,
            claim_id: work_item.claim_id,
            attempt_number: work_item.attempt_number,
            composition_revision: work_item.build.composition_revision,
            composition_digest: work_item.build.composition_digest.clone(),
            generated_output_digest: generated.manifest.output_digest.clone(),
            runner_digest: digest_bytes(b"launcher"),
            job_config_digest: digest_bytes(b"config"),
            toolchain_digest: work_item.build.toolchain_digest.clone(),
            build_target: work_item.build.build_target.clone(),
            work_item,
        };
        let payloads = GeneratedDistributionPayloads {
            manifest_bytes: &generated.manifest_json,
            cargo_dependencies_bytes: generated.cargo_dependencies_toml.as_bytes(),
            registry_source_bytes: generated.registry_source.as_bytes(),
        };
        let workspace = fixture.0.join("workspace");
        fs::create_dir(&workspace).unwrap();
        fs::write(workspace.join("foreign-output"), b"still owned").unwrap();
        assert!(matches!(
            materialize_owned_workspace(
                &store,
                &workspace,
                &request,
                &generated,
                &payloads,
                &crate::contract_tests::sample_job_config(),
                limits,
            ),
            Err(StaticDistributionJobError::Source(
                CasArchiveError::DestinationExists
            ))
        ));
        assert_eq!(
            fs::read(workspace.join("foreign-output")).unwrap(),
            b"still owned"
        );
    }

    #[test]
    fn native_candidate_staging_preserves_platform_defaults_and_refuses_duplicate_workspaces() {
        let fixture = Fixture::new();
        let (source_store, code_digest, limits) = fixture.publish_source(false);
        let manifest = b"schema = 2\n[modules.ai_blog_connector]\nsource = 'path'\n";
        let digest = digest_bytes(manifest);
        let sha = digest.strip_prefix("sha256:").unwrap();
        assert!(
            prepare_native_workspace(
                &fixture.0,
                &source_store,
                &code_digest,
                manifest,
                &"0".repeat(64),
                limits,
                32768,
            )
            .is_err()
        );
        assert!(!fixture.0.join("native-candidate-workspace").exists());
        let prepared = prepare_native_workspace(
            &fixture.0,
            &source_store,
            &code_digest,
            manifest,
            sha,
            limits,
            32768,
        )
        .unwrap();
        assert_eq!(fs::read(&prepared.manifest_path).unwrap(), manifest);
        assert_eq!(prepared.manifest_sha256, sha);
        assert_eq!(
            fs::read(prepared.workspace.join("modules.toml")).unwrap(),
            b"schema = 2\n[modules]\n"
        );
        assert!(matches!(
            prepare_native_workspace(
                &fixture.0,
                &source_store,
                &code_digest,
                manifest,
                sha,
                limits,
                32768,
            ),
            Err(StaticDistributionJobError::Source(
                CasArchiveError::DestinationExists
            ))
        ));
        assert_eq!(fs::read(&prepared.manifest_path).unwrap(), manifest);
    }

    #[test]
    fn native_package_gate_uses_exact_materialized_source() {
        let fixture = Fixture::new();
        let source = fixture.0.join("source");
        let cas = fixture.0.join("cas");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&cas).unwrap();
        for (slug, contract) in [
            (
                "product",
                "[module]\nslug = 'product'\nversion = '0.1.0'\n[co_requisites]\ninventory = { version_req = '>=0.1.0' }\n",
            ),
            (
                "inventory",
                "[module]\nslug = 'inventory'\nversion = '0.1.0'\n[dependencies]\nproduct = {}\n",
            ),
        ] {
            let path = source.join("crates").join(slug);
            fs::create_dir_all(&path).unwrap();
            fs::write(
                path.join("Cargo.toml"),
                format!("[package]\nname = 'rustok-{slug}'\nversion = '0.1.0'\n"),
            )
            .unwrap();
            fs::write(path.join("rustok-module.toml"), contract).unwrap();
        }

        let limits = ArchiveLimits::new(131072, 65536, 32).unwrap();
        let archive = fixture.0.join("source.tar");
        let receipt = SourceArchiveBuilder::new(limits)
            .write(&source, &archive)
            .unwrap();
        CasArchivePublisher::new(cas.clone())
            .unwrap()
            .publish(&archive, &receipt.source_digest, limits)
            .unwrap();
        let store = CasArchiveStore::new(cas).unwrap();
        let manifest = r#"
schema = 2
[modules]
product = { crate = "rustok-product", source = "path", path = "crates/product" }
inventory = { crate = "rustok-inventory", source = "path", path = "crates/inventory", depends_on = ["product"] }
"#;
        let digest = digest_bytes(manifest.as_bytes());
        let files = prepare_native_workspace(
            &fixture.0,
            &store,
            &receipt.source_digest,
            manifest.as_bytes(),
            digest.strip_prefix("sha256:").unwrap(),
            limits,
            65536,
        )
        .unwrap();
        validate_native_package_selection(&files.workspace, manifest.as_bytes()).unwrap();

        let without_inventory = manifest
            .lines()
            .filter(|line| !line.starts_with("inventory ="))
            .collect::<Vec<_>>()
            .join("\n");
        let error =
            validate_native_package_selection(&files.workspace, without_inventory.as_bytes())
                .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("missing deployment co-requisite 'inventory'")
        );

        // The same source gate runs again before compilation. A changed
        // provider version cannot be rescued by the previously valid plan.
        fs::write(
            files.workspace.join("crates/inventory/rustok-module.toml"),
            "[module]\nslug = 'inventory'\nversion = '0.0.1'\n[dependencies]\nproduct = {}\n",
        )
        .unwrap();
        let error =
            validate_native_package_selection(&files.workspace, manifest.as_bytes()).unwrap_err();
        assert!(error.to_string().contains("selected 0.0.1"));

        let escaped = manifest.replace("crates/product", "../source/crates/product");
        let error =
            validate_native_package_selection(&files.workspace, escaped.as_bytes()).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("generated output path is unsafe")
        );
    }

    #[test]
    fn native_candidate_staging_never_overwrites_a_reserved_path_in_the_archive() {
        let fixture = Fixture::new();
        let (source_store, code_digest, limits) = fixture.publish_source(true);
        let manifest = b"schema = 2\n";
        let digest = digest_bytes(manifest);
        assert!(
            prepare_native_workspace(
                &fixture.0,
                &source_store,
                &code_digest,
                manifest,
                digest.strip_prefix("sha256:").unwrap(),
                limits,
                32768,
            )
            .is_err()
        );
        assert!(!fixture.0.join("native-candidate-workspace").exists());
        assert_eq!(
            fs::read(fixture.0.join("source/.rustok-native-candidate.toml")).unwrap(),
            b"not the candidate"
        );
    }
}
