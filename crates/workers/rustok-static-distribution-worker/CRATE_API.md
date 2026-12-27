# `rustok-static-distribution-worker` API & Architecture Contract

## Role
Trusted CI executor and evidence publisher boundary for reviewed native module promotions. Compiles native static distributions, generates CycloneDX SBOMs and in-toto SLSA provenance attestations, signs native artifacts via KMS-backed Cosign, and publishes release bundles to the OCI registry.

## Public surface
- `StaticDistributionWorker`: Core gRPC-backed worker orchestrating job staging, launcher execution, and terminal receipt validation.
- `StaticDistributionJobRequest`, `StaticDistributionJobReceipt`: Canonical schemas for launcher invocation and terminal completion reporting.
- `StaticDistributionJobConfig`, `StaticDistributionJobError`, `StaticDistributionJobPaths`: Job execution configuration, error types, and argument paths for `rustok-static-distribution-job`.
- `StaticDistributionPublisherConfig`, `StaticDistributionPublisherError`, `StaticDistributionPublisherPaths`: Publisher configuration, error types, and argument paths for `rustok-static-distribution-publisher`.
- `StaticDistributionTestEvidence`, `StaticDistributionPublisherRequest`, `StaticDistributionPublicationReceipt`: Schemas for test results, publication requests, and final cryptographic publication receipts.
- `materialize_static_distribution_workspace`, `run_static_distribution_job`, `run_static_distribution_publisher`: Promotion entrypoints for workspace materialization, Cargo pipelines, and evidence publication.
- `materialize_native_candidate_workspace`, `compile_native_candidate_server`: Native preparation and unpublished Linux server compilation. Requires the owner claim and reviewed manifest/lock bytes. Embedded Admin is built offline from that same snapshot using a separately pinned `NativeAdminToolchain`.
- The private, lease-fenced native server publisher: Signs one OCI artifact containing the reviewed native server and optional pinned broker. The canonical inventory binds candidate source/overlay, worker lease, Cargo lock, toolchain, publisher configuration, target and optional embedded Admin output. The canonical native subject is signed with Cosign/KMS and the Sigstore bundle is published as a digest-pinned OCI referrer. Requires a sealed worker observation from the exact startup challenge and selected release library tests; publishes/signs the separate build-input SBOM/provenance and release-test evidence referrers. The independent Modules publication owner verifies the server referrer, digests and current authorization before a server receipt exists; separate evidence verification checks build documents and selected test output without admitting a complete release or deploying it.
- `NativeCandidateServerArtifact`: In-process result binding the binary and digest (plus an optional verified Iggy companion) to the candidate, claim, source lock, target, toolchain and (when embedded) Admin asset digest. Not a test record, signer request, deployable role bundle or release admission.

## Operational Framing & Execution Lifecycle
1. **Admission & Identity Verification**: Verifies that work item toolchain, build target, launcher digest, job config digest, and active deployment identities match.
2. **Deterministic Workspace Materialization**: Extracts CAS source archives with strict size and entry bounds; applies generated dependency fragments, registry sources, and composition manifests within an isolated attempt directory.
3. **Offline Fixed Cargo Pipeline**:
   - `cargo generate-lockfile --offline`
   - `cargo test --locked --offline --workspace --all-targets --target <target>`
   - `cargo build --locked --offline --workspace --release --target <target>`
4. **Evidence Generation & OCI Publication**:
   - Generates CycloneDX 1.6 SBOM from the resolved `Cargo.lock` with sorted component `bom-ref`s.
   - Generates SLSA Provenance v1 in-toto statement binding the builder, buildType, and parameter digests.
   - Publishes native binary and evidence referrers to the configured OCI registry with short-lived repository credentials.
   - Signs the published artifact digest using KMS-only Cosign without local raw keys.
5. **Terminal Receipt & Settlement**: A create-only launcher admission marker precedes spawn. The worker accepts an immutable, digest-bound receipt only after timely clean exit and persists its exact digest for replay. Unsettled attempts retain their workspace; automatic cleanup after verified settlement remains pending.

## Minimum Contract Set

### Input DTOs/Commands
- `StaticDistributionJobRequest`: Inputs passed from worker to launcher.
- `StaticDistributionJobConfig`: Strict JSON configuration pinning CAS root, toolchains, and timeouts.
- `StaticDistributionPublisherConfig`: Strict JSON configuration pinning canonical OCI target, KMS key reference, explicit signing mode and optional protected provider/CA input mount.

### Domain Invariants
- **Digest Pinning & Anti-Tamper**: Launcher, job configuration, toolchain, cargo, rustc, and publisher binaries must match their lowercase SHA-256 digests (`verify_file_digest`).
- **Offline & Locked Pipeline**: Cargo commands must run with `--locked --offline` and closed standard streams (bounded captured JSON stdout for the native build observation) and a cleared environment with fixed, image-owned linker search paths.
- **Single Job Concurrency per Attempt**: `ActiveJobGuard` serializes in-process staging; a create-only marker prevents another launcher invocation for the same claim/attempt across cooperating processes and restarts. The launcher itself records single-use execution before materializing.
- **Fail-Closed Verification**: A mismatch, uncertain command settlement or launcher timeout is a reclaimable transport failure, not terminal evidence. A settled ordinary nonzero Cargo exit or confirmed Cargo deadline failure may produce a failed receipt.
- **Workspace Isolation**: Derived workspaces are create-only per claim and attempt; materialization may clean up only its own successful creation before tools run. Interrupted workspaces are never automatically deleted or reused. Linux group observation is not whole-tree, host-failure or remote-side-effect proof.

### Events / Outbox Side Effects
- Emits no direct database transactions; returns terminal receipts containing published OCI artifact and evidence digests to the orchestrator.

### Errors / Failure Codes
- `ModuleStaticDistributionExecutorError::Rejected`: Invalid work item, toolchain mismatch, or input size exceeding limits.
- `ModuleStaticDistributionExecutorError::Transport`: Process launch failure, timeout, or missing/corrupted receipt.
- `StaticDistributionJobError`: Config validation, source extraction, I/O, or command execution failures.
- `StaticDistributionPublisherError`: Registry publication, SBOM generation, or Cosign signing errors.

## Verification & Test Coverage
- Unit tests verify Cargo manifest standards, API contract completeness, job/publisher configuration validation invariants, debug formatting, and CycloneDX/SLSA generation logic.

The host-composed `NativeServerHandoff::run_release` consumes an exact
`NativeReleaseHandoffRequest` (original server request and independent
platform context). It requires the actual lease/publication owner and
qualification/publication/admission service, drives the fourth signed
manifest with the current sealed publication permit, and durably journals
the exact complete release admission command before attempting settlement.
Replay uses the exact immutable coordinates and current authority, never
another signature. Returns the immutable `NativeReleaseAdmissionReceipt`,
not installation or serving activation. The existing promoted-worker
transport remains separate; external native transport/launcher is not wired.


Native remote claim consumers can call `materialize_native_candidate_descriptor`,
`compile_native_candidate_descriptor`, and `qualify_native_release_descriptor_tests`.
The descriptor is a checked input rather than an owner authorization. The
worker verifies the exact CAS overlay and manifest, and uses the same fixed
compiler and selected release profile as the in-process owner handoff. The
external launcher now maintains the current owner lease and publication
fences and the private signing-attempt journal.

The server stage generates and durably journals one attempt UUID. It
reserves the canonical inventory with the owner before obtaining publisher
credentials, checks the same exact intent before every external OCI/KMS
stage, then independently settles the verified receipt. Neither another
journal/attempt nor a live lease alone grants signing authority. Signed
replay sends the original command without new signing; incomplete attempts
remain fail closed.

### External native release handoff

`NativeRemoteLauncherConfig::load` validates the deployment-pinned bounded
configuration. `run_native_remote_launcher` creates the mTLS-only owner
client using deployment TLS settings; `NativeServerHandoff::run_remote_release`
runs the shared server stage, complete bundle guarded by remote ticket, and
exact owner admission. `NativeRemoteReleaseHandoffRequest` supplies the stable
server and release UUIDs and locally expected worker identity; the owner
resolves the release context. No raw signature/publisher endpoint is exported
for an unfenced native server build. The launcher binary
`rustok-native-release-worker` returns the worker-facing admission receipt.
One canonical journal binds the assignment/payload digests, separate bundle
attempt UUID and exact signed refs. The owner reserves that exact attempt and
qualified payload before signing; a rival fresh directory cannot use a
previous reservation. Signed recovery retains the original attempt UUID
and never reconstructs a sealed permit or re-signs an incomplete attempt. Installation/activation is a different owner operation.
