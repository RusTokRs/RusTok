#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const workerRoot = path.join(root, 'crates/workers/rustok-module-build-worker');
const workerManifest = path.join(workerRoot, 'Cargo.toml');
const jobLauncherPath = path.join(workerRoot, 'src/runner.rs');
const processOwnerPath = path.join(workerRoot, 'src/process.rs');
const outputOwnerPath = path.join(workerRoot, 'src/output.rs');
const toolOwnerPath = path.join(workerRoot, 'src/tool.rs');
const readinessProbePath = path.join(workerRoot, 'src/bin/rustok-module-build-worker-probe.rs');
const artifactPath = path.join(workerRoot, 'src/artifact.rs');
const artifactContractPath = path.join(root, 'crates/modules/rustok-modules/ports/src/artifact.rs');
const buildContractPath = path.join(root, 'crates/modules/rustok-modules/ports/src/build_protocol.rs');
const buildSubmissionContractPath = path.join(root, 'crates/modules/rustok-modules/ports/src/build_submission.rs');
const authoringPath = path.join(root, 'crates/modules/rustok-modules/src/authoring.rs');
const authoringCliPath = path.join(root, 'crates/modules/rustok-modules/cli/src/lib.rs');
const moduleTemplateManifestPath = path.join(
  root,
  'crates/utils/rustok-module-template/assets/Cargo.toml.template',
);
const serverRoot = path.join(root, 'apps/server');
const dispatcherRoot = path.join(root, 'crates/workers/rustok-module-build-dispatcher');
const transportServerPath = path.join(root, 'crates/workers/rustok-module-build-transport/src/server.rs');
const publicationRoot = path.join(root, 'crates/utils/rustok-build-publication');
const signingPath = path.join(publicationRoot, 'src/signing.rs');
const forbiddenDependencies = [
  'sea-orm',
  'sea-orm-migration',
  'sqlx',
  'tokio-postgres',
  'diesel',
  'postgres',
  'mysql',
  'mongodb',
  'rustok-secrets',
  'rustok-storage',
  'aws-sdk-s3',
];
const forbiddenServerDependencies = [
  'rustok-module-build-worker',
  'rustok-module-build-dispatcher',
  'rustok-module-build-transport',
];
const forbiddenServerSourcePatterns = [
  /\b(?:OciJobBuildWorker|CommandBuildWorker|GrpcModuleBuildWorker|ModuleBuildWorker)\b/,
  /\b(?:dispatch_queued|RUSTOK_MODULE_BUILD_(?:RUNNER|JOB_LAUNCHER))\b/,
];
const forbiddenDispatcherSourcePatterns = [
  /\b(?:OciJobBuildWorker|CommandBuildWorker|RUSTOK_MODULE_BUILD_(?:RUNNER|JOB_LAUNCHER))\b/,
];
const forbiddenSourcePatterns = [
  /\b(?:sea_orm|sqlx|tokio_postgres|diesel|DatabaseConnection|TransactionTrait|configure_tenant_scope)\b/,
  /\b(?:rustok_secrets|SecretResolver|SecretRef)\b/,
  /\b(?:DATABASE_URL|RUSTOK_DATABASE_)\b/,
];
const runnerSecretPatterns = [
  /RUSTOK_MODULE_BUILD_(?:SERVER_KEY|CLIENT_CA|REGISTRY_CREDENTIAL|COSIGN_KEY)/,
  /(?:DATABASE_URL|RUSTOK_DATABASE_|AWS_ACCESS_KEY_ID|AWS_SECRET_ACCESS_KEY|AWS_SESSION_TOKEN|GOOGLE_APPLICATION_CREDENTIALS|AZURE_CLIENT_SECRET)/,
];
const nativeDynamicLoaderPatterns = [
  /\blibloading\b/i,
  /\bLoadLibrary(?:A|W)?\b/,
  /\bGetProcAddress\b/,
  /\bdlopen\b/,
  /\bdlsym\b/,
  /\bLibrary::new\s*\(/,
];
const nativeDynamicBoundaryRoots = [
  'crates/modules/alloy/src',
  'crates/modules/rustok-modules/src',
  'crates/modules/rustok-modules/cli/src',
  'crates/workers/rustok-module-build-worker/src',
  'crates/workers/rustok-sandbox/src',
  'crates/utils/rustok-module-sdk/src',
  'crates/utils/rustok-module-template/src',
];

function fail(message) {
  throw new Error(`[verify-module-build-worker-isolation] ${message}`);
}

function rustFiles(directory) {
  return fs.readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const entryPath = path.join(directory, entry.name);
    if (entry.isDirectory()) return rustFiles(entryPath);
    return entry.isFile() && entry.name.endsWith('.rs') ? [entryPath] : [];
  });
}

function relative(filePath) {
  return path.relative(root, filePath).replaceAll(path.sep, '/');
}

try {
  const manifest = fs.readFileSync(workerManifest, 'utf8');
  const forbiddenManifestDependencies = forbiddenDependencies.filter((dependency) =>
    new RegExp(`^${dependency.replaceAll('-', '\\-')}\\s*=`, 'm').test(manifest),
  );
  if (forbiddenManifestDependencies.length > 0) {
    fail(
      `worker must not depend on tenant DB, platform storage, or general secret crates: ${forbiddenManifestDependencies.join(', ')}`,
    );
  }

  const sourceViolations = rustFiles(path.join(workerRoot, 'src'))
    .filter((filePath) => {
      const source = fs.readFileSync(filePath, 'utf8');
      return forbiddenSourcePatterns.some((pattern) => pattern.test(source));
    })
    .map(relative);
  if (sourceViolations.length > 0) {
    fail(`worker source accesses forbidden tenant or general-secret APIs: ${sourceViolations.join(', ')}`);
  }
  const publicationSourceViolations = rustFiles(path.join(publicationRoot, 'src'))
    .filter((filePath) => {
      const source = fs.readFileSync(filePath, 'utf8');
      return forbiddenSourcePatterns.some((pattern) => pattern.test(source));
    })
    .map(relative);
  if (publicationSourceViolations.length > 0) {
    fail(
      `shared build publication source accesses forbidden tenant or general-secret APIs: ${publicationSourceViolations.join(', ')}`,
    );
  }

  const serverManifest = fs.readFileSync(path.join(serverRoot, 'Cargo.toml'), 'utf8');
  // Test fixtures may exercise the dispatcher without linking it into the
  // server binary. Keep normal/build and target-scoped dependencies in scope.
  const productionServerManifest = serverManifest
    .split(/(?=^\s*\[)/m)
    .filter((section) => !/^\s*\[[^\n\]]*\bdev-dependencies(?:[.\]])/m.test(section))
    .join('');
  const forbiddenServerWorkerDependencies = forbiddenServerDependencies.filter((dependency) =>
    new RegExp(`^${dependency.replaceAll('-', '\\-')}\\s*=`, 'm').test(productionServerManifest),
  );
  if (forbiddenServerWorkerDependencies.length > 0) {
    fail(
      `apps/server must not depend on module build delivery or worker crates: ${forbiddenServerWorkerDependencies.join(', ')}`,
    );
  }
  const serverBuildViolations = rustFiles(path.join(serverRoot, 'src'))
    .filter((filePath) => {
      const source = fs.readFileSync(filePath, 'utf8');
      const testOnly = /^(?:\s*\/\/[^\n]*\n)*\s*#!\[cfg\(test\)\]/.test(source);
      return !testOnly && forbiddenServerSourcePatterns.some((pattern) => pattern.test(source));
    })
    .map(relative);
  if (serverBuildViolations.length > 0) {
    fail(`apps/server contains a prohibited module build worker path: ${serverBuildViolations.join(', ')}`);
  }

  const dispatcherManifest = fs.readFileSync(path.join(dispatcherRoot, 'Cargo.toml'), 'utf8');
  if (/^rustok-module-build-worker\s*=/m.test(dispatcherManifest)) {
    fail('module build dispatcher must not depend on the untrusted worker crate');
  }
  const dispatcherHost = fs.readFileSync(path.join(dispatcherRoot, 'src/host.rs'), 'utf8');
  if (
    !dispatcherHost.includes('GrpcModuleBuildWorker::connect_with_tls') ||
    !dispatcherHost.includes('.check_readiness()')
  ) {
    fail('module build dispatcher must use the mTLS remote worker with readiness verification');
  }
  const dispatcherDelivery = fs.readFileSync(path.join(dispatcherRoot, 'src/lib.rs'), 'utf8');
  if (
    !/into_root_envelope\(\)[\s\S]*parse_build_delivery\(&envelope\)\?[\s\S]*verify_published_delivery\(&consumed\)[\s\S]*\*pending = Some/.test(dispatcherDelivery) ||
    !/validate_delivery_envelope\(envelope\)\?[\s\S]*DomainEvent::ModuleBuildQueued[\s\S]*tenant_id != envelope\.tenant_id/.test(dispatcherDelivery)
  ) {
    fail('module build dispatcher must validate broker envelope and queued-event identity before owner delivery');
  }
  if (!dispatcherHost.includes('required_true("RUSTOK_MODULE_BUILD_DISPATCHER_IGGY_TLS_ENABLED")')) {
    fail('module build dispatcher must require TLS for its credential-bearing external broker connection');
  }
  const dispatcherBuildViolations = rustFiles(path.join(dispatcherRoot, 'src'))
    .filter((filePath) => {
      const source = fs.readFileSync(filePath, 'utf8');
      return forbiddenDispatcherSourcePatterns.some((pattern) => pattern.test(source));
    })
    .map(relative);
  if (dispatcherBuildViolations.length > 0) {
    fail(`dispatcher contains a prohibited in-process worker path: ${dispatcherBuildViolations.join(', ')}`);
  }

  const transportServer = fs.readFileSync(transportServerPath, 'utf8');
  if (
    !transportServer.includes('ModuleBuildWorkerReadiness') ||
    !transportServer.includes('ready: self.worker.is_ready()') ||
    transportServer.includes('ReadinessResponse { ready: true }')
  ) {
    fail('module build transport readiness must use the worker-owned OCI-job probe');
  }

  const jobLauncher = fs.readFileSync(jobLauncherPath, 'utf8');
  const readinessProbe = fs.readFileSync(readinessProbePath, 'utf8');
  const artifact = fs.readFileSync(artifactPath, 'utf8');
  const artifactContract = fs.readFileSync(artifactContractPath, 'utf8');
  const buildContract = fs.readFileSync(buildContractPath, 'utf8');
  const authoring = fs.readFileSync(authoringPath, 'utf8');
  const authoringCli = fs.readFileSync(authoringCliPath, 'utf8');
  const moduleTemplateManifest = fs.readFileSync(moduleTemplateManifestPath, 'utf8');
  const nativeDynamicLoaderViolations = nativeDynamicBoundaryRoots
    .flatMap((relativeRoot) => rustFiles(path.join(root, relativeRoot)))
    .filter((filePath) => {
      const source = fs.readFileSync(filePath, 'utf8');
      return nativeDynamicLoaderPatterns.some((pattern) => pattern.test(source));
    })
    .map(relative);
  if (nativeDynamicLoaderViolations.length > 0) {
    fail(
      `Rust Component paths must not load native dynamic libraries: ${nativeDynamicLoaderViolations.join(', ')}`,
    );
  }
  if (
    !moduleTemplateManifest.includes('crate-type = ["cdylib"]') ||
    !moduleTemplateManifest.includes('component_target = "{{component_target}}"') ||
    !authoring.includes('component_target: MODULE_BUILD_COMPONENT_TARGET.to_string()') ||
    !authoringCli.includes('MODULE_BUILD_COMPONENT_TARGET') ||
    !authoringCli.includes('"component_target", MODULE_BUILD_COMPONENT_TARGET') ||
    !authoringCli.includes('"--target",\n                MODULE_BUILD_COMPONENT_TARGET') ||
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_COMPONENT_TARGET') ||
    !jobLauncher.includes('self.component_target == request.toolchain.component_target')
  ) {
    fail(
      'Rust Component authoring and build execution must remain fixed to the WASI P2 component target',
    );
  }
  if (
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_JOB_LAUNCHER') ||
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_JOB_LAUNCHER_DIGEST') ||
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_JOB_RUNTIME') ||
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_JOB_IMAGE_DIGEST') ||
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_ISOLATION_ATTESTATION') ||
    !jobLauncher.includes('load_isolation_attestation') ||
    !jobLauncher.includes('validate_fixed_program') ||
    !jobLauncher.includes('MAX_ISOLATION_ATTESTATION_BYTES') ||
    !jobLauncher.includes('#[serde(deny_unknown_fields)]') ||
    !jobLauncher.includes('isolation_attestation') ||
    !jobLauncher.includes('network_mode') ||
    !jobLauncher.includes('pid_limit') ||
    !jobLauncher.includes('file_limit') ||
    !jobLauncher.includes('launcher_digest') ||
    !jobLauncher.includes('tenant_database_access') ||
    !jobLauncher.includes('general_platform_secret_access') ||
    !jobLauncher.includes('materialize_dependency_source(request, workspace, execution_deadline)') ||
    !jobLauncher.includes('validate_cache_root(cargo_metadata.default_cargo_home())') ||
    !jobLauncher.includes('stage_metadata_home(') ||
    !jobLauncher.includes('stage_cache_seed(') ||
    !jobLauncher.includes('validate_materialized_cache(') ||
    !jobLauncher.includes('reject_cargo_config(source.source_dir())') ||
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_REQUEST_DIGEST') ||
    !jobLauncher.includes('OciJobRuntime') ||
    !jobLauncher.includes('verify_oci_job_receipt') ||
    !jobLauncher.includes('oci-job-receipt.json') ||
    !jobLauncher.includes('OCI_JOB_RECEIPT_PROTOCOL_VERSION: u32 = 8;') ||
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_CARGO_DIGEST') ||
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_RUSTC_DIGEST') ||
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_CARGO_CACHE_DIGEST') ||
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_CARGO_CACHE_SEED') ||
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_OCI_RECEIPT_DIR') ||
    !jobLauncher.includes('verify_cache_seed(cache_snapshot, seed, execution_deadline)') ||
    !jobLauncher.includes('oci_job_result_digest(&output.stdout)') ||
    !jobLauncher.includes('private_supervisor_receipt') ||
    !jobLauncher.includes('private_writable_cargo_home') ||
    !jobLauncher.includes('read_only_cargo_seed') ||
    !jobLauncher.includes('guest_output_cannot_substitute_supervisor_receipt_or_result_bytes') ||
    !jobLauncher.includes('worker_launcher_boundary_rejects_mutated_seed_and_guest_receipt') ||
    !jobLauncher.includes('"cargo_cache_digest"') ||
    !jobLauncher.includes('"rustc_digest"') ||
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_EXECUTION_FENCE_DIGEST') ||
    !jobLauncher.includes('"execution_fence_digest"') ||
    !jobLauncher.includes('async fn recover_completed(') ||
    !jobLauncher.includes('"cargo_digest"') ||
    !jobLauncher.includes('struct OciJobReceipt') ||
    !jobLauncher.includes('oci_job_receipt_requires_the_complete_current_schema') ||
    !jobLauncher.includes('oci_job_receipt_rejects_a_different_component_target') ||
    !jobLauncher.includes('oci_job_request_digest') ||
    !jobLauncher.includes('"attempt"') ||
    !jobLauncher.includes('"scenario_digest"') ||
    !jobLauncher.includes('"dependency_lock_digest"') ||
    !jobLauncher.includes('"toolchain_digest"') ||
    !jobLauncher.includes('"wit_digest"') ||
    !jobLauncher.includes('"component_target"') ||
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_COMPONENT_TARGET') ||
    !jobLauncher.includes('"request_digest"')
  ) {
    fail('worker must require fixed hardened OCI job launcher, image, runtime, and immutable receipt evidence');
  }
  if (
    !jobLauncher.includes('workspace.root.join("metadata")') ||
    !jobLauncher.includes('workspace.root.join("cargo-cache-seed")') ||
    !jobLauncher.includes('workspace.root.join("supervisor-receipt")') ||
    !jobLauncher.includes('.env("RUSTOK_MODULE_BUILD_CARGO_CACHE_SEED", &seed_dir)') ||
    !jobLauncher.includes('.env("CARGO_HOME", &build_home)') ||
    !jobLauncher.includes('.env("RUSTOK_MODULE_BUILD_OCI_RECEIPT_DIR", &receipt_dir)') ||
    !/source\s*\.verify_tree\(execution_deadline\)[\s\S]*?let metadata_result = self[\s\S]*?source\s*\.verify_tree\(execution_deadline\)[\s\S]*?match metadata_result/.test(jobLauncher) ||
    !/source\s*\.verify_tree\(execution_deadline\)[\s\S]*?let output = run_process\([\s\S]*?source\s*\.verify_tree\(execution_deadline\)[\s\S]*?verify_oci_job_receipt/.test(jobLauncher) ||
    !/verify_cache_seed\(cache_snapshot, seed, execution_deadline\)[\s\S]*?let output = run_process\([\s\S]*?verify_cache_seed\(cache_snapshot, seed, execution_deadline\)[\s\S]*?verify_oci_job_receipt\(\s*&receipt_files,[\s\S]*?serde_json::from_slice\(&output.stdout\)/.test(jobLauncher)
  ) {
    fail('OCI launcher must use separate seed/scratch and supervisor receipt paths, with exact seed/result verification before acceptance');
  }
  if (
    jobLauncher.includes('Option<OciJobIsolationAttestation>') ||
    /pub\s+fn\s+new\s*\(/.test(jobLauncher) ||
    !jobLauncher.includes('if !self.is_ready()') ||
    !jobLauncher.includes('&self.isolation_attestation_path')
  ) {
    fail('worker execution must not expose an attestation-free constructor or bypass readiness revalidation');
  }
  const offlineCache = fs.readFileSync(path.join(workerRoot, 'src/offline_cache.rs'), 'utf8');
  const dependencyPolicy = fs.readFileSync(path.join(workerRoot, 'src/policy.rs'), 'utf8');
  const sourceVerifier = fs.readFileSync(path.join(workerRoot, 'src/source.rs'), 'utf8');
  const inputTree = fs.readFileSync(path.join(workerRoot, 'src/output.rs'), 'utf8');
  if (!sourceVerifier.includes('materialize_with_tree(')
      || !sourceVerifier.includes('verify_exact_tree(')
      || !sourceVerifier.includes('observed != self.versions')
      || !inputTree.includes('stream_with_version(')
      || !inputTree.includes('versions.len() != expected.len() + 1')) {
    fail('source and seed must share the exact retained input tree verification');
  }

  for (const marker of [
    'CRATES_IO_LOCK_SOURCE',
    'file.digest != format!("sha256:{checksum}")',
    'inspect_crate(',
    'inspect_cached_manifest',
    'stage_cache_seed(',
    'self.verify_home(&seed.directory, deadline)',
    'real_cargo_metadata_uses_only_checked_cold_cache',
    'IndexRecord::from_manifest(&manifest, package, checksum)',
    'SparseCacheBuilder::new()',
    'real_cargo_resolves_authenticated_renamed_and_weak_features',
    'rustok.module.build.offline-cache.v1',
    'cache_seed_rejects_replacements_and_restored_bytes',
    'seed_budget_accounts_for_the_distinct_writable_copy',
    'verify_exact_tree(',
  ]) {
    if (!offlineCache.includes(marker)) fail('offline cache proof missing ' + marker);
  }
  for (const marker of [
    'read_verified_lock(source_dir, request)',
    'locked.packages.contains_key(&identity)',
    '!expected.contains(target)',
    '.env("RUSTC", self.rustc.path())',
  ]) {
    if (!dependencyPolicy.includes(marker)) fail('metadata or lock proof missing ' + marker);
  }
  const sparseIndex = fs.readFileSync(path.join(workerRoot, 'src/sparse_index.rs'), 'utf8');
  for (const marker of [
    'struct IndexRecord',
    'features2',
    'collect_dependencies(',
    'default_features',
    'yanked: true',
    'generated_records_match_real_registry_manifest_semantics',
  ]) {
    if (!sparseIndex.includes(marker)) fail('derived sparse index proof missing ' + marker);
  }
  if (offlineCache.includes('provider.child("registry")?.child("index")')
      || !jobLauncher.includes('rustok.module.build.local-receipt-scope.v8')) {
    fail('provider index cannot authorize dependency resolution or old unverified receipt recovery');
  }
  for (const marker of [
    'workspace.verify_root()',
    'publish_private_receipt(',
    'read_private_receipt(',
    'terminal_receipt_rejects_aliases_permissions_and_attempt_root_replacement',
  ]) {
    if (!jobLauncher.includes(marker)) fail('terminal receipt boundary missing ' + marker);
  }
  const terminalOutput = fs.readFileSync(path.join(workerRoot, 'src/output.rs'), 'utf8');
  for (const marker of ['libc::O_TMPFILE', 'libc::linkat(', 'libc::AT_SYMLINK_FOLLOW', 'owned_mode(']) {
    if (!terminalOutput.includes(marker)) fail('private receipt inode boundary missing ' + marker);
  }
  if (jobLauncher.includes('std::fs::hard_link(&temporary, &final_path)')) {
    fail('terminal receipt must not publish a mutable staging pathname');
  }
  const processOwner = fs.readFileSync(processOwnerPath, 'utf8');
  if (
    !jobLauncher.includes('.env_clear()') ||
    !jobLauncher.includes('run_process(') ||
    !processOwner.includes('OwnedNativeChild::spawn_with_stderr(command)') ||
    !processOwner.includes('.observe_exit()') ||
    !processOwner.includes('child.terminate().await')
  ) {
    fail('untrusted OCI job launcher must clear its environment and use the exact owned process lifecycle');
  }
  if (
    !readinessProbe.includes('GrpcModuleBuildWorker::connect_with_tls') ||
    !readinessProbe.includes('MutualTlsClientConfig::from_env_prefix("RUSTOK_MODULE_BUILD_PROBE")') ||
    !readinessProbe.includes('.check_readiness()') ||
    /(?:TcpStream|tokio::net|std::net)/.test(readinessProbe)
  ) {
    fail('module build worker deployment probe must use the authenticated readiness RPC, not a socket check');
  }
  const outputOwner = fs.readFileSync(outputOwnerPath, 'utf8');
  const toolOwner = fs.readFileSync(toolOwnerPath, 'utf8');
  if (
    !artifactContract.includes('MODULE_ARTIFACT_SOURCE_MANIFEST_FILE: &str = "module-artifact.json"') ||
    !artifactContract.includes('if !descriptor.artifact_digest.is_empty()') ||
    !artifactContract.includes('ModuleArtifactSourceManifestError::BuildDerivedDigest') ||
    !artifact.includes('ModuleArtifactSourceManifest::parse(&bytes)') ||
    !artifact.includes('.validate_build_identity(') ||
    !artifact.includes('&request.expected_module_slug') ||
    !artifact.includes('&request.expected_version') ||
    !artifact.includes('&request.runtime_abi') ||
    !artifact.includes('.write_new(DESCRIPTOR_OUTPUT_FILE, &bytes)') ||
    !artifact.includes('FinalizedDescriptor(descriptor)') ||
    !artifact.includes('descriptor.0') ||
    !outputOwner.includes('libc::openat(') ||
    !outputOwner.includes('libc::O_EXCL') ||
    !outputOwner.includes('libc::O_NOFOLLOW') ||
    !outputOwner.includes('libc::O_PATH') ||
    !outputOwner.includes('maximum_bytes.saturating_add(1)') ||
    !artifact.includes('.finalize(component_digest)') ||
    !jobLauncher.includes('ArtifactDescriptorFinalizer::load(source.source_dir(), request)') ||
    !jobLauncher.includes('artifact_descriptor.finalize(&output_files, &result)') ||
    !jobLauncher.includes('ModuleBuildFailureCode::SourceManifestInvalid') ||
    !jobLauncher.includes('ModuleBuildFailureCode::ArtifactDescriptorInvalid')
  ) {
    fail('worker must own source-manifest validation and one-time final descriptor creation');
  }
  if (
    !toolOwner.includes('validate_fixed_program(&self.path, &self.digest, self.label)') ||
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_WASM_TOOLS_DIGEST') ||
    !jobLauncher.includes('RUSTOK_MODULE_BUILD_DEPENDENCY_MATERIALIZER_DIGEST') ||
    !jobLauncher.includes('self.cargo_metadata.is_ready()') ||
    !jobLauncher.includes('self.wit_contract.is_ready()') ||
    !jobLauncher.includes('.is_none_or(OciScopedDependencyMaterializer::is_ready)') ||
    !jobLauncher.includes('OutputDirectory::open(&output_dir)') ||
    !jobLauncher.includes('.ensure_current_path(&output_dir)') ||
    !artifact.includes('.args(["component", "wit"])') ||
    artifact.includes('.args(["component", "wit", "-"])') ||
    !artifact.includes('run_process(&mut command, Some(component), deadline, output_limit)') ||
    !artifact.includes('include_str!("../../../utils/rustok-module-sdk/wit/module-runtime.wit")') ||
    !artifact.includes('imports != expected_imports') ||
    !artifact.includes('exports != expected_exports') ||
    !artifact.includes('expected_world != rustok_modules::MODULE_BUILD_WIT_WORLD') ||
    !artifact.includes('expected_version != rustok_modules::MODULE_BUILD_WIT_VERSION') ||
    !artifact.includes('Sha256::digest(&bytes)')
  ) {
    fail('worker must pin fixed tools and bind artifact/WIT verification to descriptor-relative verified bytes');
  }
  const manifestLoad = jobLauncher.indexOf('ArtifactDescriptorFinalizer::load(');
  const launcherExecution = jobLauncher.indexOf('let mut command = Command::new(&self.job_launcher_path)');
  const witInspection = jobLauncher.indexOf('.wit_contract');
  const descriptorFinalization = jobLauncher.indexOf('artifact_descriptor.finalize(');
  const evidenceInspection = jobLauncher.indexOf('BuildEvidenceInspector::inspect(');
  if (
    manifestLoad < 0 ||
    launcherExecution < 0 ||
    manifestLoad > launcherExecution ||
    witInspection < 0 ||
    descriptorFinalization < witInspection ||
    evidenceInspection < descriptorFinalization
  ) {
    fail('source manifest and worker-owned descriptor stages are ordered incorrectly');
  }
  if (
    !buildContract.includes('pub const MODULE_BUILD_PROTOCOL_VERSION: u32 = 9;') ||
    !buildContract.includes('pub const MODULE_BUILD_COMPONENT_TARGET: &str = "wasm32-wasip2";') ||
    !buildContract.includes('pub const MODULE_BUILD_RUNTIME_ABI: &str = "rustok:module/runtime@1";') ||
    !buildContract.includes('Version::parse(&self.toolchain.rust_toolchain).is_err()')
  ) {
    fail('current build request must pin protocol, runtime ABI, Rust toolchain, and WASI P2 target');
  }
  if (
    !fs.readFileSync(buildSubmissionContractPath, 'utf8').includes('pub struct ModuleBuildScenario') ||
    !buildContract.includes('pub scenario: ModuleBuildScenario') ||
    !buildContract.includes('scenario_comparison: Option<LocalSandboxScenarioComparison>') ||
    !buildContract.includes('ScenarioContractInvalid,') ||
    !jobLauncher.includes('validate_source_scenario(') ||
    !jobLauncher.includes('artifact_descriptor.capabilities()') ||
    !jobLauncher.includes('source_scenario_must_be_digest_bound_and_subset_of_manifest_capabilities')
  ) {
    fail('worker must bind the source-local scenario and its grants to the immutable request and manifest');
  }
  // Publication-target and credential-lease validation is centralized in the
  // shared rustok-build-publication crate; the worker delegates to it.
  const sharedPublication = fs.readFileSync(
    path.join(root, 'crates/utils/rustok-build-publication/src/publication.rs'),
    'utf8',
  );
  if (
    !jobLauncher.includes('publication_target\n            .validate()') ||
    !jobLauncher.includes('publish_signed_oci_artifact(') ||
    !sharedPublication.includes('target\n        .validate()') ||
    !sharedPublication.includes('.registry_auth_for(target)') ||
    !sharedPublication.includes('.ensure_valid_for(remaining(deadline)?)')
  ) {
    fail('worker must validate its fixed publication target and credential lease before OCI publication');
  }
  const spawnStart = jobLauncher.indexOf('let mut command = Command::new(&self.job_launcher_path)');
  const spawnEnd = jobLauncher.indexOf('run_process(', spawnStart);
  if (spawnStart < 0 || spawnEnd < 0) {
    fail('fixed OCI job-launcher spawn contract is missing');
  }
  const jobLauncherEnvironment = jobLauncher.slice(spawnStart, spawnEnd);
  if (!jobLauncherEnvironment.includes('"RUSTOK_MODULE_BUILD_OCI_RUNTIME"')) {
    fail('fixed OCI job launcher does not receive its configured hardened runtime');
  }
  if (!jobLauncherEnvironment.includes('"RUSTOK_MODULE_BUILD_REQUEST_DIGEST"')) {
    fail('fixed OCI job launcher does not receive the canonical build-request digest');
  }
  if (runnerSecretPatterns.some((pattern) => pattern.test(jobLauncherEnvironment))) {
    fail('untrusted OCI job launcher receives a tenant, credential, or signing environment value');
  }

  const signing = fs.readFileSync(signingPath, 'utf8');
  const signingInputs = fs.readFileSync(path.join(publicationRoot, 'src/signing_environment.rs'), 'utf8').split('#[cfg(test)]')[0];
  const publication = fs.readFileSync(path.join(publicationRoot, 'src/publication.rs'), 'utf8');
  const commandStart = signing.indexOf('fn command(&self, docker_config: &Path, trust_home: &Path)');
  const commandEnd = signing.indexOf('async fn run_command(', commandStart);
  const signerEnvironment = commandStart >= 0 && commandEnd > commandStart
    ? signing.slice(commandStart, commandEnd)
    : '';
  const cacheTake = signing.indexOf('let trust_home = match cache.take()');
  const ownedRun = signing.indexOf('run_cosign(&mut command, deadline).await?', cacheTake);
  const cacheReturn = signing.indexOf('*cache = Some(trust_home)', ownedRun);
  if (
    !signing.includes('CosignArtifactSigner') ||
    !signerEnvironment.includes('self.environment.configure(&mut command)') ||
    !signingInputs.includes('command.env_clear().envs(&self.values)') ||
    !signingInputs.includes('if !allowed(&name)') ||
    ['"DOCKER_CONFIG"', '"COSIGN_REPOSITORY"', '"HOME"', '"PATH"', '"TUF_ROOT"', '"VAULT_SKIP_VERIFY"'].some((name) => signingInputs.includes(name)) ||
    !signing.includes('write_cosign_docker_config(&artifact.registry, &artifact.repository)') ||
    !signerEnvironment.includes('.env("DOCKER_CONFIG", docker_config)') ||
    !signerEnvironment.includes('.env(COSIGN_HOME_ENV, trust_home)') ||
    !signerEnvironment.includes('.env("TUF_ROOT", trust_home.join(".sigstore/root"))') ||
    !signerEnvironment.includes('.env("TMPDIR", trust_home)') ||
    signerEnvironment.split('.env(').length !== 5 ||
    !signing.includes('self.authorize_reference(artifact)?') ||
    !signing.includes('Self::TransparencyRequired => "--tlog-upload=true"') ||
    !signing.includes('Self::PrivateKeyOnly => "--tlog-upload=false"') ||
    publication.indexOf('if !signer.authorizes_target(target)') < 0 ||
    publication.indexOf('if !signer.authorizes_target(target)') > publication.indexOf('credentials.acquire(target, minimum_ttl)') ||
    signerEnvironment.includes('.envs(') ||
    !signing.includes('self.command(docker_config.path(), trust_home.path())') ||
    !signing.includes('OwnedNativeChild::spawn(command)') ||
    cacheTake < 0 || ownedRun <= cacheTake || cacheReturn <= ownedRun
  ) {
    fail('Cosign signing must fence the exact repository before acquiring credentials, select explicit trust mode and mounted inputs, own its process and return the private cache only after settlement');
  }

  console.log('[verify-module-build-worker-isolation] worker isolation boundaries verified');
} catch (error) {
  if (
    error instanceof Error &&
    error.message.startsWith('[verify-module-build-worker-isolation]')
  ) {
    console.error(error.message);
    process.exit(1);
  }
  throw error;
}
