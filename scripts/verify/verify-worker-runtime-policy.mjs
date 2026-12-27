#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "../..");
const failures = [];
let rootDir = repoRoot;
const argv = process.argv.slice(2);
let runtimeOnly = false;
for (let index = 0; index < argv.length; index += 1) {
  const argument = argv[index];
  if (argument === "--runtime-only") {
    runtimeOnly = true;
  } else if (argument === "--root") {
    const value = argv[index + 1];
    if (!value) {
      failures.push("--root requires a value");
    } else {
      rootDir = path.resolve(value);
      runtimeOnly = true;
    }
    index += 1;
  } else {
    failures.push(`unknown argument ${argument}`);
  }
}

function read(relativePath) {
  const file = path.join(rootDir, relativePath);
  if (!fs.existsSync(file)) {
    failures.push(`${relativePath}: required file is missing`);
    return "";
  }
  const stats = fs.lstatSync(file);
  if (!stats.isFile() || stats.isSymbolicLink()) {
    failures.push(`${relativePath}: must be a regular non-symlink file`);
    return "";
  }
  return fs.readFileSync(file, "utf8");
}

function requireMarkers(relativePath, markers) {
  const source = read(relativePath);
  for (const marker of markers) {
    if (!source.includes(marker)) failures.push(`${relativePath}: missing marker ${marker}`);
  }
}

function forbidMarkers(relativePath, markers) {
  const source = read(relativePath);
  for (const marker of markers) {
    if (source.includes(marker)) failures.push(`${relativePath}: forbidden marker ${marker}`);
  }
}

function countMarker(source, marker) {
  return source.split(marker).length - 1;
}

function requireCount(relativePath, marker, expected) {
  const actual = countMarker(read(relativePath), marker);
  if (actual !== expected) {
    failures.push(`${relativePath}: expected ${expected} occurrence(s) of ${marker}, found ${actual}`);
  }
}

function requireMatchedCount(relativePath, constructorMarker, cancellationMarker) {
  const source = read(relativePath);
  const constructors = countMarker(source, constructorMarker);
  const cancellations = countMarker(source, cancellationMarker);
  if (constructors === 0) {
    failures.push(`${relativePath}: expected at least one subprocess constructor`);
  }
  if (constructors !== cancellations) {
    failures.push(
      `${relativePath}: expected one ${cancellationMarker} per ${constructorMarker}; found ${constructors} constructor(s) and ${cancellations} cancellation marker(s)`,
    );
  }
}

requireMarkers("crates/workers/rustok-worker-transport/Cargo.toml", ["tokio.workspace = true"]);
requireMarkers("crates/workers/rustok-worker-transport/src/lib.rs", [
  "pub admission_timeout: Duration",
  'parse_duration_ms(prefix, "ADMISSION_TIMEOUT_MS", 250)',
  "must not exceed REQUEST_TIMEOUT_MS",
  "pub struct WorkerAdmission",
  "Arc<Semaphore>",
  "pub async fn acquire(&self) -> Result<WorkerPermit, Status>",
  "Status::resource_exhausted",
  "Status::unavailable",
  "pub async fn shutdown_signal()",
  "SignalKind::terminate()",
  "tokio::signal::ctrl_c()",
  "failed to install SIGTERM handler; stopping worker",
  "admission_sheds_after_bounded_wait",
]);
forbidMarkers("crates/workers/rustok-worker-transport/src/lib.rs", [
  "Semaphore::new(usize::MAX)",
  "Duration::ZERO",
  "unwrap()",
]);

requireMarkers("crates/workers/rustok-verification-transport/src/server.rs", [
  "admission: WorkerAdmission",
  "pub fn new(verifier: Arc<V>, admission: WorkerAdmission)",
  "let _permit = self.admission.acquire().await?;",
]);
requireCount(
  "crates/workers/rustok-verification-transport/src/server.rs",
  "self.admission.acquire().await?",
  1,
);
requireMarkers("crates/workers/rustok-verification-worker/src/main.rs", [
  "CosignExecutionEnvironment::from_deployment()?",
  "WorkerAdmission::from_listener(&listener)",
  "VerificationGrpcService::new(worker, admission)",
  ".serve_with_shutdown(listener.address, shutdown_signal())",
]);
forbidMarkers("crates/workers/rustok-verification-worker/src/main.rs", [
  ".serve(listener.address)",
]);
requireMarkers("crates/workers/rustok-verification-worker/src/cosign_environment.rs", [
  ".env_clear()",
  ".envs(&self.values)",
  '.env("HOME", home)',
  '.env("TUF_ROOT", home.join(".sigstore/root"))',
  ".current_dir(home)",
  'std::env::var("RUSTOK_COSIGN_ENV_NAMES_JSON")',
]);

// Private first-party trust is not a fallback for Marketplace transparency.
const verificationPolicy = read("crates/workers/rustok-verification-worker/src/policy.rs");
const verificationSource = read("crates/workers/rustok-verification-worker/src/cosign.rs").split("#[cfg(test)]")[0];
const privateRootStart = verificationSource.indexOf("VerificationTrustRoot::PrivateKmsKey {");
const privateRootEnd = verificationSource.indexOf("async fn find_verified_trust_root", privateRootStart);
const privateRoot = verificationSource.slice(privateRootStart, privateRootEnd);
if (privateRootStart < 0 || privateRootEnd < 0
    || !privateRoot.includes("self.policy.matches_repository(&request.reference)")
    || privateRoot.indexOf("self.policy.matches_repository(&request.reference)") > privateRoot.indexOf("--rekor-threshold=0")
    || countMarker(verificationSource, "--rekor-threshold=0") !== 1
    || !verificationPolicy.includes("private key-only and transparency trust roots cannot overlap")
    || !verificationPolicy.includes("duplicate trust repository")) {
  failures.push("verification worker: private key-only trust must be exact-repository scoped and isolated from transparency trust");
}
requireMarkers("crates/workers/rustok-verification-worker/src/policy.rs", [
  "OciArtifactReference::validate_canonical_repository"
]);
requireMarkers("crates/utils/rustok-build-publication/src/signing.rs", [
  "OciArtifactReference::validate_canonical_repository",
  "self.authorize_reference(artifact)?",
  "self.mode.configure(command)",
  "--tlog-upload=true", "--tlog-upload=false",
]);
requireMarkers("crates/utils/rustok-build-publication/src/publication.rs", [
  "if !signer.authorizes_target(target)"
]);
requireMarkers("crates/workers/rustok-verification-worker/src/main.rs", [
  "RUSTOK_VERIFICATION_POLICIES_JSON", "VerificationRouter::new(policies"
]);
requireMarkers("crates/workers/rustok-verification-worker/src/service.rs", [
  "verification repository belongs to multiple policies",
  "route.policy.matches_repository(&request.reference)",
  "route.verify(request).await",
  "!self.policy.matches_repository(&request.reference)",
]);
for (const marker of ["--allow-insecure-registry", "--insecure-ignore-tlog", "--insecure-ignore-sct"]) {
  if (verificationSource.includes(marker)) failures.push(`verification worker: forbidden implicit trust bypass ${marker}`);
}

requireMarkers("crates/workers/rustok-module-build-transport/src/server.rs", [
  "pub struct ModuleBuildGrpcService",
  "admission: WorkerAdmission",
  "pub fn new(worker: Arc<W>, admission: WorkerAdmission)",
  "let _permit = self.admission.acquire().await?;",
  "self.worker.is_ready()",
  ".execute_build(request, fence.clone())",
  ".recover_completed(request, fence.clone())",
  "fence.validate_against(&build)",
]);
requireCount(
  "crates/workers/rustok-module-build-transport/src/server.rs",
  "self.admission.acquire().await?",
  2,
);
requireMarkers("crates/workers/rustok-module-build-worker/src/main.rs", [
  "WorkerAdmission::from_listener(&listener)",
  "ModuleBuildGrpcService::new(worker, admission)",
  ".serve_with_shutdown(listener.address, shutdown_signal())",
]);
forbidMarkers("crates/workers/rustok-module-build-worker/src/main.rs", [
  ".serve(listener.address)",
]);
forbidMarkers("crates/workers/rustok-module-build-worker/src/lib.rs", ["mod admission;"]);

requireMarkers("crates/workers/rustok-module-build-worker/src/runner.rs", [
  "let mut command = Command::new(&self.job_launcher_path)",
  "timeout_at(",
  "run_process(",
  "persist_terminal_receipt(",
  "load_terminal_receipt(",
  "workspace.external_started = true",
]);

for (const subprocessFile of [
  "crates/workers/rustok-module-build-worker/src/artifact.rs",
  "crates/workers/rustok-module-build-worker/src/materializer.rs",
  "crates/workers/rustok-module-build-worker/src/policy.rs",
  "crates/workers/rustok-module-build-worker/src/runner.rs",
]) {
  requireMatchedCount(subprocessFile, "Command::new(", "run_process(");
  forbidMarkers(subprocessFile, [".kill_on_drop(", ".spawn()", "tokio::spawn("]);
}
requireMarkers("crates/workers/rustok-module-build-worker/src/process.rs", [
  "timeout_at(deadline, OwnedNativeChild::spawn_with_stderr(command))",
  ".observe_exit()",
  "timeout_at(deadline, child.wait())",
  "child.terminate().await",
  "tokio::try_join!(",
  "previous",
  ".checked_add(count as u64)",
]);
requireMarkers("crates/workers/rustok-module-build-worker/src/source.rs", [
  "create_private_directory(&root)",
  "ErrorKind::AlreadyExists",
  "self.external_started",
  "cleanup_unstarted",
]);
forbidMarkers("crates/workers/rustok-module-build-worker/src/source.rs", [
  "impl Drop for MaterializedSource",
  "remove_owned_job_directory",
]);

// Publication and verification helpers have migrated from the direct Tokio kill-on-drop
// pattern to the runtime's exact OS child owner. Keep the check specific
// to production code so subprocess fixtures do not count as launches.
for (const [file, markers] of [
  ["crates/utils/rustok-build-publication/src/credentials.rs", [
    "timeout_at(deadline, OwnedNativeChild::spawn(command))",
    ".observe_exit()",
    "timeout_at(deadline, child.wait())",
    "collect_broker_response(",
    "ensure_exchange_time(deadline)?",
  ]],
  ["crates/utils/rustok-build-publication/src/signing.rs", [
    "timeout_at(deadline, OwnedNativeChild::spawn(command))",
    "timeout_at(deadline, child.wait())",
    "cache.take()",
    "run_cosign(&mut command, deadline).await?",
    "*cache = Some(trust_home)",
    "ensure_signing_authority(credentials, deadline)?",
  ]],
  ["crates/workers/rustok-verification-worker/src/cosign.rs", [
    "timeout_at(window.deadline, OwnedNativeChild::spawn(command))",
    "timeout_at(window.deadline, child.wait())",
    "child.observe_exit().await",
    "window.ensure_live()?",
    "MAX_SIGNATURE_OUTPUT_BYTES",
    "MAX_ATTESTATION_OUTPUT_BYTES",
    "validate_signature(&signature, &request.reference.digest)",
    "tokio::time::timeout_at(window.deadline, self.trust_home.lock())",
    "cache.take()",
    "self.environment.configure(&mut command, trust_home.path())",
    "*cache = Some(trust_home)",
    "VerificationAttemptError::Unavailable",
  ]],
]) {
  const production = read(file).split("#[cfg(test)]")[0];
  const constructors = countMarker(production, "Command::new(");
  const ownedLaunches = countMarker(production, "OwnedNativeChild::spawn(command)");
  if (constructors !== 1 || ownedLaunches !== constructors) {
    failures.push(`${file}: each production command must use the shared exact child owner`);
  }
  for (const marker of [
    "child.terminate().await",
    ...markers,
  ]) {
    if (!production.includes(marker)) failures.push(`${file}: missing owner settlement marker ${marker}`);
  }
  for (const marker of [".kill_on_drop(", ".spawn()", "command.status()", "command.output()"]) {
    if (production.includes(marker)) failures.push(`${file}: raw subprocess path ${marker}`);
  }
}

if (!runtimeOnly) {
  requireMarkers(".github/workflows/worker-runtime-infrastructure.yml", [
    "verify-worker-runtime-policy.mjs",
  ]);
}
requireMarkers("scripts/verify/verify-all.sh", [
  "worker-runtime-policy  Verify bounded admission, graceful shutdown and subprocess cancellation",
  "verify-worker-runtime-policy.mjs:Worker Runtime Backpressure Policy",
]);

for (const temporaryWorkflow of [
  ".github/workflows/one-off-kill-cancelled-build-processes.yml",
  ".github/workflows/one-off-pin-release-actions.yml",
]) {
  if (fs.existsSync(path.join(rootDir, temporaryWorkflow))) {
    failures.push(`${temporaryWorkflow}: temporary privileged workflow must not remain`);
  }
}

if (failures.length > 0) {
  console.error("Worker runtime policy verification failed:");
  failures.forEach((failure) => console.error(`✗ ${failure}`));
  process.exit(Math.min(failures.length, 255));
}

console.log(
  "✔ worker admission, readiness, graceful shutdown, and subprocess cancellation paths verified",
);
