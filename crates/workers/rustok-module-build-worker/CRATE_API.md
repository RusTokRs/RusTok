# rustok-module-build-worker / CRATE_API

## Role

`rustok-module-build-worker` is the dedicated isolated execution daemon for untrusted module Rust builds in the RusToK platform.
It terminates the mTLS gRPC worker transport contract (`ModuleBuildService`), performs comprehensive source policy preflight, validates offline Cargo metadata, and executes builds inside a hardened OCI container runtime (gVisor or Kata) with pinned immutable digests and strict resource ceilings.

The build worker process has **no database client**, **no CAS storage mutation capabilities**, and **no Cargo network egress permissions**.
It materializes source from read-only CAS tarballs, verifies dependency graphs against an immutable `Cargo.lock` SHA-256 digest, validates WebAssembly component interfaces against declared WIT contracts, verifies CycloneDX SBOM and SLSA in-toto provenance evidence, and coordinates with `rustok-build-publication` for KMS-backed Cosign signing.

## Public surface

### Public modules

- `artifact`: Component output verification, SBOM/SLSA provenance inspection, WIT contract validation, and publication bundle collection.
- `materializer`: Out-of-process OCI dependency materialization adapter for offline Cargo caching.
- `policy`: Bounded `Cargo.lock` dependency graph inspection, offline `cargo metadata` validation, and build-script / native-link policy preflight.
- `runner`: `OciJobBuildWorker` daemon runtime implementing `ModuleBuildWorker` and `ModuleBuildWorkerReadiness`.
- `source`: Read-only CAS archive materialization into ephemeral, job-scoped workspaces.

### Primary public types and traits

- `OciJobBuildWorker`: Main build execution daemon binding gRPC transport, OCI launcher, signer, and readiness gates.
- `OciJobRuntime`: Hardened execution runtime enum (`Gvisor`, `Kata`).
- `SourceMaterializer`: Read-only CAS archive materializer; the worker reserves a create-only private request/attempt workspace before extraction. Existing attempts cannot be removed/recreated by another delivery.
- `OutputDirectory`: Retained output directory handle opened before external tools, with bounded descriptor-relative leaf access.
- `FinalizedDescriptor`: Sealed in-memory descriptor returned from the source manifest finalizer and consumed by publication.
- `CargoMetadataInspector`: Offline `cargo metadata` inspector enforcing locked dependency graphs.
- `SourcePolicyPreflight`: Static preflight analyzer inspecting `Cargo.lock` digests and manifests.
- `OciScopedDependencyMaterializer`: Isolated external dependency materializer enforcing network policies.
- `ComponentArtifactInspector`: WebAssembly component parser and interface extractor.
- `BuildEvidenceInspector`: CycloneDX SBOM and SLSA provenance schema and predicate validator.
- `WitContractInspector`: `wasm-tools` wrapper verifying compiled WebAssembly component exports/imports against WIT.
- `PublicationBundleCollector`: Assembler of signed OCI artifact publication bundles.
- `ArtifactDescriptorFinalizer`: Source manifest loader and descriptor finalizer binding component digest.

## Configuration & Environment

The worker initializes exclusively via `OciJobBuildWorker::from_env(request_timeout)` requiring:
- `RUSTOK_MODULE_BUILD_JOB_LAUNCHER`: Absolute path to the verified OCI launcher binary.
- `RUSTOK_MODULE_BUILD_JOB_LAUNCHER_DIGEST`: Expected SHA-256 digest of the launcher binary.
- `RUSTOK_MODULE_BUILD_JOB_RUNTIME`: Container runtime (`gvisor` or `kata`).
- `RUSTOK_MODULE_BUILD_JOB_IMAGE_DIGEST`: Pinned SHA-256 digest of the hardened build container image.
- `RUSTOK_MODULE_BUILD_WORKDIR`: Absolute path to ephemeral workspace root directory.
- `RUSTOK_MODULE_BUILD_SOURCE_ROOT`: Absolute path to read-only CAS storage mount.
- `RUSTOK_MODULE_BUILD_CARGO` & `RUSTOK_MODULE_BUILD_CARGO_DIGEST`: Absolute executable and expected SHA-256.
- `RUSTOK_MODULE_BUILD_CARGO_HOME`: Offline Cargo cache root directory.
- `RUSTOK_MODULE_BUILD_WASM_TOOLS` & `RUSTOK_MODULE_BUILD_WASM_TOOLS_DIGEST`: Absolute executable and expected SHA-256.
- Optional matched pair `RUSTOK_MODULE_BUILD_DEPENDENCY_MATERIALIZER` & `RUSTOK_MODULE_BUILD_DEPENDENCY_MATERIALIZER_DIGEST`: Scoped dependency adapter.
- `RUSTOK_MODULE_BUILD_ISOLATION_ATTESTATION`: Path to strict deployment-owned JSON attestation configuration (not cryptographic remote execution evidence).
- `RUSTOK_MODULE_BUILD_PUBLICATION_REGISTRY` & `RUSTOK_MODULE_BUILD_PUBLICATION_REPOSITORY`: OCI registry targets.
- `RUSTOK_MODULE_BUILD_REGISTRY_CREDENTIAL_BROKER` & `..._DIGEST`: Credential broker executable and pinned hash.
- `RUSTOK_MODULE_BUILD_COSIGN_PROGRAM`, `..._DIGEST`, `..._KEY_REFERENCE`, `..._SIGNING_MODE`: Cosign binary, pinned hash, KMS key URI, and explicit signing mode. Optional `..._SIGNING_ENV_FILE` selects protected provider/CA input mount.

## Minimum Contract Set

### Input DTOs/Commands
- `ModuleBuildRequest`: Complete build specification containing source CAS ref, lockfile digest, toolchain requirements, WIT contract, validation profiles, and resource limits.
- `ModuleBuildLimits`: Strict CPU, memory, disk, process, output, and wall-clock execution limits.
- `ModuleBuildNetworkPolicy`: `Denied` (strict offline) or `ScopedDependencyMaterialization` (controlled endpoint list).

### Domain Invariants

- **Local execution and retry:** Linux exact process-group ownership, one original deadline, joined stdin and combined bounded stdout/stderr, and no detached readers. The worker replays only a complete local terminal result bound to the exact request digest after owner validation; missing receipts are unavailable. Local replay is not a distributed ledger or remote job termination proof.
1. **Zero Attestation-Free Initialization**: Worker constructor and readiness gate reload and verify the isolation attestation before every build request.
2. **Immutable Digest Pinning**: Configured launcher, Cargo, rustc, wasm-tools, optional materializer, cosign, credential broker and container images must match their SHA-256 digests. OCI receipt v8 binds Cargo, rustc, the execution fence, exact cold-cache digest and exact stdout result digest; materializer receipt v3 binds the exact request/attempt and execution fence digests.
3. **No Direct Cargo Network Egress**: Cargo operates exclusively with `--offline` and `CARGO_NET_OFFLINE=true`.
4. **Strict Job Workspace Isolation**: Create-only request/attempt workspaces retain unresolved external work; there is no destructive RAII Drop. Output files are accessed through the original directory descriptor, reject links/special files, and are byte bounded. WIT receives verified bytes by stdin; publication receives the sealed finalized descriptor.
5. **No Secret or Database Leakage**: Worker attestation strictly validates `!tenant_database_access` and `!general_platform_secret_access`.
6. **Strict Output Budgeting**: Process output streams (stdout, stderr) are bounded by atomic token budgets to prevent memory exhaustion attacks.

### Events / Outbox Side Effects
- Emits no domain outbox events directly; worker returns typed terminal `ModuleBuildResult` over gRPC to `rustok-modules`, which owns transactional persistence and event emission.

### Errors / Failure Codes
- `SourceMaterializationError`: `DigestMismatch`, `UnsafeArchive`, `ResourceLimit`, `Internal`.
- `DependencyMaterializationError`: `EndpointDenied`, `ResourceLimit`, `Internal`.
- `SourcePolicyError`: `DependencyPolicyDenied`, `BuildScriptDenied`, `NativeLinkDenied`, `Internal`.
- `CargoMetadataError`: `DependencyPolicyDenied`, `BuildScriptDenied`, `NativeLinkDenied`, `ResourceLimit`, `NetworkPolicyDenied`, `Internal`.
- `ComponentArtifactError`: `InspectionFailed`, `ResourceLimit`, `Internal`.
- `BuildEvidenceError`: `SbomInvalid`, `ProvenanceInvalid`, `ResourceLimit`, `Internal`.
- `WitContractError`: `Mismatch`, `ResourceLimit`, `Internal`.
- `PublicationBundleError`: `Invalid`, `ResourceLimit`, `Internal`.
- `ArtifactDescriptorError`: `Invalid`, `ResourceLimit`, `Internal`.
- `ModuleBuildFailureCode`: Strongly-typed diagnostic codes returned in `ModuleBuildResult`.

## Verification & Test Coverage

Verified via:
- Comprehensive unit tests across `policy`, `artifact`, `runner`, and `contract_tests`.
- `cargo check -p rustok-module-build-worker`.
- `cargo test -p rustok-module-build-worker`.
- `cargo clippy -p rustok-module-build-worker --all-targets`.
- Gatekeeper validation via `python scripts/verify/verify-remediation-gate.py`.


### Source and cache boundaries

Source CAS, attempt workspace and prewarmed default Cargo home must be
canonical and disjoint. With scoped materialization only dependency/source
is exposed to the network-scoped launcher; the build's job/source is
freshly extracted from the verified CAS afterward. Both source copies count
toward the local input/cache budget. Metadata and execution use private HOME
and target paths; project configuration and cache structure are rechecked
before launch. Deployment still owns actual mount isolation, whole-job
quotas, dependency-content verification and cache immutability.


### Verified offline dependency input

The worker imports only exact lock-checksummed crates.io archives and derives required
sparse-index records from verified manifests into a fresh metadata home, bounds archive expansion and
preflights package manifests before host Cargo. Metadata identifies only locked
packages and edges. Cargo receives a separately pinned absolute rustc with
an exact requested version. The worker constructs a fresh immutable seed
from the unchanged verified files; metadata's unpacked source is never copied.
The v8 OCI receipt must bind the independently verified complete initial
cache digest and rustc digest. The verified seed is distinct from the
writable Cargo home and metadata scratch. The current importer refuses Git/custom registry
inputs as unverified infrastructure, not terminal policy denial. Deployment
must independently prove actual mount immutability and remote settlement.


### Derived sparse-index semantics

Only locked registry archives are imported. The worker derives the current
Cargo sparse-cache records from the checksum-verified normalized Cargo.toml,
including dependency aliases, version requirements, optional and default
features, target/kind and extended feature expressions. It rejects ambiguous
or unsupported declaration semantics. The v2 index records expose only already
locked versions, marked yanked for new resolution; they do not attest registry
publication status. Provider index bytes are never accepted as execution
inputs. The cold seed digest is retained in the v8 OCI receipt; local receipt
scope v8 refuses prior pathname-based or provider-index receipts. A retained 0700 attempt root and unnamed 0600 inode reserved before execution bind create-only terminal publication; recovery checks the exact private file and syncs its existing name before accepting it.

### Launcher input and result contract (v8)

The launcher receives `RUSTOK_MODULE_BUILD_CARGO_CACHE_SEED` as the verified
read-only seed, an initially empty, independent `CARGO_HOME`, fresh HOME and
target, and `RUSTOK_MODULE_BUILD_OCI_RECEIPT_DIR` for supervisor-only evidence.
The launcher must not mount the receipt directory in the guest. The worker
rechecks the seed and requires `result_digest` binding the exact raw stdout
bytes before parsing or publishing the result. Attestation v2 requires
`read_only_cargo_seed`, `private_writable_cargo_home` and
`private_supervisor_receipt` to be true. These checks are not proof of actual
external mount isolation or job termination.


The exact archive-derived source tree is checked at local validation and
execution boundaries through retained directory handles, including all paths,
file bytes, empty files, directory entries and local inode/version evidence.
Persistent drift or an uncertain check refuses settlement. Both dependency
and final source copies are independently verified. Local checks cannot
certify a remote mount or a privileged writer's quiescence.
