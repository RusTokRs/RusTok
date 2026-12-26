# Module build worker

The worker requires a mutually authenticated listener configured with the
`RUSTOK_MODULE_BUILD` prefix:

## Kubernetes deployment renderer

`scripts/generate/render-module-build-worker-deployment.mjs` renders the
canonical hardened Kubernetes boundary. It requires an explicit namespace,
repository, independently digest-pinned worker and OCI-job images, `gvisor` or `kata` runtime, mTLS secret,
isolation-attestation ConfigMap, non-secret worker configuration ConfigMap, and
read-only source-archive PVC. The renderer selects `runsc` or `kata`, creates a
two-replica rolling deployment, disables service-account tokens and all host
namespaces, applies a non-root read-only security context and bounded
ephemeral volumes, gives only the non-root worker group write access to its
ephemeral work volumes, limits ingress to the build dispatcher, and denies
egress.

The configuration ConfigMap must provide the remaining non-secret fixed paths
and publication settings, including the absolute job launcher, Cargo,
Cargo-home, wasm-tools, credential-broker, and Cosign executable paths and
their digests. It must set `RUSTOK_MODULE_BUILD_WORKDIR` to
`/var/lib/rustok/work` and `RUSTOK_MODULE_BUILD_CARGO_HOME` to
`/var/lib/rustok/cargo`; request data cannot select any of those values. Set the
required signing mode in the non-secret configuration; if a protected provider
mount is needed, provision it separately for the signer host and exclude it
from the OCI job. The renderer does not supply production provider identity,
CA trust or KMS/registry egress.

The renderer invokes the image-owned
`/app/rustok-module-build-worker-probe` for startup, readiness, and liveness.
The probe establishes mTLS and calls the generated readiness RPC; it does not
treat an open TCP listener as evidence that the OCI launcher, pinned image, or
isolation attestation remain valid. The mounted `attestation.json` includes
positive PID and open-file ceilings (at most 1,024 processes and 65,536 open
files) alongside its runtime and image facts. It is
configuration evidence only. Production still needs retained cluster evidence
that the selected RuntimeClass and launcher actually enforce the declared OCI
job controls.

- `RUSTOK_MODULE_BUILD_LISTEN_ADDR`;
- `RUSTOK_MODULE_BUILD_SERVER_CERT_PEM`;
- `RUSTOK_MODULE_BUILD_SERVER_KEY_PEM`;
- `RUSTOK_MODULE_BUILD_CLIENT_CA_PEM`;
- `RUSTOK_MODULE_BUILD_JOB_LAUNCHER` (an absolute non-symlink,
  deployment-owned executable that launches exactly one OCI build job).
- `RUSTOK_MODULE_BUILD_JOB_LAUNCHER_DIGEST` (the exact lowercase SHA-256
  identity of the deployment-owned launcher executable).
- `RUSTOK_MODULE_BUILD_JOB_RUNTIME` (`gvisor` or `kata`; no permissive
  runtime is accepted).
- `RUSTOK_MODULE_BUILD_JOB_IMAGE_DIGEST` (the exact `sha256:<hex>` OCI image
  identity permitted for every launched build job).
- `RUSTOK_MODULE_BUILD_ISOLATION_ATTESTATION` (an absolute regular deployment
  configuration evidence file (schema v2) declaring no host mounts,
  container socket, host PID/network, tenant database access, general platform
  secret access, or privileged mode, binding the exact launcher digest, and
  declaring bounded PID/open-file ceilings and read-only seed, private writable
  Cargo home and supervisor receipt directory).
- `RUSTOK_MODULE_BUILD_WORKDIR` (an existing absolute image-owned directory).
- `RUSTOK_MODULE_BUILD_SOURCE_ROOT` (an existing absolute read-only CAS archive mount).
- `RUSTOK_MODULE_BUILD_CARGO` (an absolute non-symlink, image-owned Cargo
  executable, not a mutable rustup selector or source-provided wrapper).
- `RUSTOK_MODULE_BUILD_CARGO_DIGEST` (the exact lowercase SHA-256 digest of
  that executable, also required of the launched job's Cargo).
- `RUSTOK_MODULE_BUILD_RUSTC` (absolute pinned compiler executable used by metadata and the job).
- `RUSTOK_MODULE_BUILD_RUSTC_DIGEST` (exact lowercase SHA-256 of rustc).
- `RUSTOK_MODULE_BUILD_CARGO_HOME` (an absolute non-symlink deployment-owned
  Cargo cache directory).
- `RUSTOK_MODULE_BUILD_WASM_TOOLS` (an absolute non-symlink image-owned
  `wasm-tools` executable).
- `RUSTOK_MODULE_BUILD_WASM_TOOLS_DIGEST` (the exact lowercase SHA-256 digest
  of that executable).
- `RUSTOK_MODULE_BUILD_PUBLICATION_REGISTRY` and
  `RUSTOK_MODULE_BUILD_PUBLICATION_REPOSITORY` (the deployment-owned scoped OCI
  publication destination).
- `RUSTOK_MODULE_BUILD_COSIGN_PROGRAM` (an absolute non-symlink image-owned
  Cosign executable).
- `RUSTOK_MODULE_BUILD_COSIGN_PROGRAM_DIGEST` (the exact lowercase SHA-256
  identity of that executable).
- `RUSTOK_MODULE_BUILD_COSIGN_KEY_REFERENCE` (an approved KMS provider URI;
  never a file path or raw private key).
- `RUSTOK_MODULE_BUILD_COSIGN_SIGNING_MODE` (required, `transparency_required`
  or `private_key_only`; the latter requires a separate first-party verifier route).
- `RUSTOK_MODULE_BUILD_COSIGN_SIGNING_ENV_FILE` (optional absolute protected
  provider/CA input file; see the [shared signer contract](../../../utils/rustok-build-publication/docs/README.md)).
- `RUSTOK_MODULE_BUILD_REGISTRY_CREDENTIAL_BROKER` (an absolute non-symlink
  deployment-owned executable that returns a short-lived scoped registry lease).
- `RUSTOK_MODULE_BUILD_REGISTRY_CREDENTIAL_BROKER_DIGEST` (the exact lowercase
  SHA-256 identity of that executable).

The worker never reads registry usernames or passwords from environment. Before
publication it invokes the fixed credential broker with exactly one bounded JSON
request containing contract `rustok.registry_credential.request`, configured
`registry`, `repository`, and `minimum_ttl_seconds`. The broker returns one
bounded `rustok.registry_credential.response` lease for that same repository
with username, password, and expiry. Publication/signing uses a
14-minute maximum window and requests a further 30-second lease margin, while
the lease itself remains capped at 15 minutes and is kept only in worker memory.
Broker stdout is limited to 16 KiB; stderr is discarded. The broker runs with a
cleared environment and must use its own deployment-managed workload identity
or local provider channel.

Credential and signing process handling is owned by the shared current-only
`rustok-build-publication` crate. Both executable digests are checked at
construction, readiness, and every invocation. The former worker-local broker
and signer modules were removed atomically; there is no alternate framing or
fallback execution path. Shared publication command execution requires Linux to observe the original cooperative process group. Broker output is accepted only after joined bounded I/O and confirmed settlement; the original monotonic credential ceiling cannot be extended by a clock step.

The local terminal-receipt scope also binds the non-secret signer authority
digest; changes in executable, KMS reference, repository or mode require
reconciliation of earlier attempts. The worker validates the configured
publication target and exact signer binding at construction even
when it is instantiated without environment loading. It rechecks the acquired
lease immediately before creating the OCI publisher; an expired lease is a
terminal publication failure and is never passed to the registry client.

`scripts/verify/verify-module-build-worker-isolation.mjs` guards this boundary
in source: the worker cannot add tenant-database, platform-storage, or general
secret dependencies, and the untrusted OCI job launcher must remain
environment-cleared without database or credential forwarding. It also prevents `apps/server` from
adding a module-build worker or delivery path and requires the separate
dispatcher to use the mTLS remote worker after readiness verification. The
transport readiness response must use the worker-owned hardened OCI-job probe,
not an unconditional success. The same verifier requires the fixed Cosign
command to clear its environment, accept only bounded explicitly mounted provider inputs, use a private Docker configuration and private Sigstore cache home, and retain a cache generation only after timely successful signer settlement.

Cosign receives the verified, digest-pinned artifact reference only after OCI
publication. Its KMS-provider identity is deployment-owned and must be scoped
to the configured publication repository; neither a private key nor a signing
credential enters a build request, runner environment, descriptor, or log.
The worker clears the Cosign process environment, uses only the allow-listed
deployment mount, private Sigstore cache home and per-command Docker configuration.
The signer is pinned to exactly this repository and cannot use ambient credentials
or `COSIGN_REPOSITORY` to redirect a signature. No signing environment reaches the untrusted job launcher. It then resolves Cosign's
standard `sha256-<subject>.sig` OCI manifest tag to a digest-pinned receipt. The
tag is only a registry lookup mechanism, never an identity exposed to the
control plane. The same in-memory lease is written only to a private temporary
Docker configuration for the fixed Cosign process and removed best-effort on return or cancellation. A cancelled or failed signer cannot share its old cache with a successor. Local process settlement does not prove registry/KMS quiescence.

`RUSTOK_MODULE_BUILD_DEPENDENCY_MATERIALIZER` and
`RUSTOK_MODULE_BUILD_DEPENDENCY_MATERIALIZER_DIGEST` are an optional **pair**
for deployments that accept only `network_policy: denied`. A missing or
invalid half fails startup. When configured, the executable is absolute,
regular, SHA-256-pinned and image-owned that submits or runs a separate OCI network
sandbox for scoped dependency materialization. The worker never grants that
sandbox's egress to Cargo, the fixed build runner, or publication.

The materializer receives canonical `ModuleBuildRequest` JSON on standard input
and the separate dependency source directory, fresh Cargo-home output directory, and approved
endpoint array through the `RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_*`
environment. `RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_REQUEST_DIGEST` is the
SHA-256 of the exact stdin bytes, domain-separated by
`rustok.module.build.materializer-request.v1`, NUL, and the big-endian u64
byte length. The materializer must write exactly one strict JSON receipt:
`protocol_version: 3`, `request_digest`, `execution_fence_digest`, `request_id`, `attempt`,
`source_digest`, `dependency_lock_digest`, the exact ordered `endpoints`,
and `outcome` (`materialized` or `endpoint_denied`). A legacy, unknown-field,
mismatched or incomplete receipt is infrastructure failure, not endpoint
denial. It
must not create `config` or `config.toml` in Cargo home, links anywhere in that
tree, or files above the build disk limit. Its OCI sandbox and allowlist proxy
are deployment-owned enforcement points, not source-controlled configuration.

Optional listener limits are `RUSTOK_MODULE_BUILD_REQUEST_TIMEOUT_MS`,
`RUSTOK_MODULE_BUILD_ADMISSION_TIMEOUT_MS`,
`RUSTOK_MODULE_BUILD_CONCURRENCY_LIMIT`, and
`RUSTOK_MODULE_BUILD_MAX_MESSAGE_SIZE` (at most 1 MiB). Startup fails if the
mounted OCI job launcher, Cargo executable/cache, or `wasm-tools` executable is
absent or invalid, if any fixed tool's bytes do not match its configured digest,
if the hardened OCI runtime is not explicitly selected, or if the isolation
attestation is missing, malformed, or does not match the configured runtime and
image, or if the mTLS configuration is incomplete. The
worker remains not ready until deployment-owned isolation evidence is loaded
and still matches the fixed hardened-job contract. The bounded attestation
rejects unknown fields, the worker exposes no attestation-free constructor, and
the readiness gate reloads the deployment-owned file, rehashes all configured
fixed tools, and verifies the offline Cargo home before every execution.
Before each command the worker checks its executable identity again (Cargo
also immediately before launching the OCI job). The deployment must protect
tool paths, interpreters, linked libraries and ancestors from jobs. This is
not an atomic exec-by-file-descriptor or a proof of the remote toolchain.
There is no plaintext,
permissive-runtime, or server-local fallback.

Build admission is process-wide across all authenticated connections and waits
only for the bounded admission timeout; saturation returns
`RESOURCE_EXHAUSTED` without consuming a build slot. Readiness does not require
a permit. SIGTERM or Ctrl+C starts tonic graceful shutdown, while every Cargo,
materializer, launcher, registry-broker, signer, and inspection subprocess
uses the shared Linux native process owner. Cancellation requests forced
cleanup, not proof of remote job or escaped-descendant termination.

The fixed OCI job launcher receives canonical request JSON on standard input
and must launch one job with the supplied `RUSTOK_MODULE_BUILD_OCI_RUNTIME` and
digest-pinned `RUSTOK_MODULE_BUILD_JOB_IMAGE_DIGEST`. It also receives
`RUSTOK_MODULE_BUILD_REQUEST_DIGEST`: a domain-separated SHA-256 digest of the
exact request JSON bytes on standard input, and the exact
`RUSTOK_MODULE_BUILD_COMPONENT_TARGET`. The launcher must invoke its fixed
Cargo executable with that target and must not select a host, native, or
caller-provided alternative.
The job returns exactly one canonical `ModuleBuildResult` JSON value on the
launcher standard output. The launcher is an image-owned entrypoint, not
request-selected input. The worker rehashes the launcher immediately before
spawning it, clears its environment, and supplies only
request-scoped source/output/target/home paths, the fixed
`RUSTOK_MODULE_BUILD_CARGO` executable and `RUSTOK_MODULE_BUILD_CARGO_DIGEST`,
a verified `RUSTOK_MODULE_BUILD_CARGO_CACHE_SEED`, private initially empty
`CARGO_HOME`, supervisor-only receipt directory, and `CARGO_NET_OFFLINE=true`. The launcher must independently verify the exact Cargo digest in the pinned
OCI job image before use and invoke that fixed executable. The exposed
`RUSTOK_MODULE_BUILD_OCI_JOB_RECEIPT_PROTOCOL_VERSION` is 8. The job must
not clear or override offline mode. Cargo homes containing config or
credential files are rejected. The worker uses a fixed image-owned workdir,
caps aggregate stdout/stderr by the request output limit while reading it,
uses one original absolute monotonic deadline derived from deployment and
request limits across extraction, tool execution, inspection, publication
and terminal-result admission, and validates the terminal result against
the immutable request before it crosses gRPC. The launcher path cannot be a
symlink. The attestation is refreshed immediately before launch and both
attestation and OCI receipt reads recheck their byte bounds while reading.

All four fixed local tools and launchers share a single process helper. It
joins optional stdin/EOF, bounded stdout, stderr accounting (not retained or
returned), and non-reaping exit observation before final reap. No detached
pipe-reading task survives cancellation. Oversized output or timeout requests
forced cleanup; unconfirmed local settlement is transport failure. An
interrupted remote launcher/materializer is likewise infrastructure
unavailability, not a definitive source or endpoint-policy denial. A nonzero
Cargo or wasm-tools exit does not prove semantic dependency/WIT rejection;
only actual returned policy evidence can establish that.

### Local attempt ownership and terminal replay

The worker reserves `<request-id>-attempt-<attempt>/job` under the fixed
workspace root by create-only directory creation, syncing the parent before
launch. The private attempt root (0700, with job permissions provisioned for
the worker/launcher identity) is not an OCI job output mount. Do not mount it
into an untrusted build. A duplicate delivery cannot remove or recreate an
existing attempt. A different attempt receives a separate directory; legacy
bare request-ID directories are never adopted or removed. Stop old workers
and reconcile legacy paths before rolling out this layout.

A returned, fully settled **preflight** error before invoking any external
tool can release its own attempt directory for retry. Cancellation does not
take this cleanup path. A validated terminal result writes a bounded local
versioned receipt with the exact canonical request and execution fence, launcher/runtime/
image, Cargo/wasm-tools/optional materializer pins and publication-target
scope, and result. Before execution the worker retains the private attempt root
and reserves an unnamed receipt inode. It syncs that exact inode, publishes it
under the create-only final name using descriptor-relative linkat, and syncs
the directory. Recovery uses retained handles, checks current root/name,
effective UID, private mode, single link, exact bytes and bounded time,
and syncs the existing file/directory before accepting the match. Successful
results also require their publication receipt. An existing attempt without
a complete matching terminal receipt rejects replay rather than launching
again. Terminal preflight results may remove just their unused job directory
while preserving the fence/receipt. Externally started workspaces remain
until deployment reconciliation, including on failure/cancellation; do not
delete them merely because a gRPC call returned or a lease expired.

The owner never replaces a running claim, even after expiry. The read-only
recovery RPC requires a matching local receipt and does not start tools or
create a workspace. The local scope v8 rejects earlier pathname-based receipts as well as older cache/tool/index contracts. Linux procfs, O_TMPFILE, linkat and file/directory sync support are required on the attempt volume.
OCI receipt v8 and materializer receipt v3 require the fence digest through
`RUSTOK_MODULE_BUILD_EXECUTION_FENCE_DIGEST` and
`RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_EXECUTION_FENCE_DIGEST` respectively.
The digest uses SHA-256 over NUL-delimited domain
`rustok.module.build.execution-fence.v1`, tenant UUID, request UUID, decimal
attempt, claim UUID and decimal revision (NUL separates fields, without a trailing NUL).

This is a local replay cache, not a second owner ledger. Across replicas,
volume loss or deployment reconfiguration, the owner claim and external OCI
job/provider idempotency and quiescence still need independent proof.
The bounded ephemeral work volume needs explicit operational reconciliation
and safe cleanup after external settlement; this worker has no automatic
sweeper for started attempts.

Before the worker accepts any terminal result, the trusted launcher supervisor
must write the regular, single-link `oci-job-receipt.json` file in the private
`RUSTOK_MODULE_BUILD_OCI_RECEIPT_DIR`, never the guest output directory. Its
bounded JSON object contains `protocol_version: 8`, `request_id`,
`source_digest`, `scenario_digest`, `attempt`, `dependency_lock_digest`,
`toolchain_digest`, `wit_digest`, `component_target`, `cargo_digest`, `request_digest`,
`execution_fence_digest`, `cargo_cache_digest`, `rustc_digest`, `result_digest`,
`runtime`, `image_digest`, and a bounded opaque `job_id`. The worker requires
those values to equal the immutable request, its exact canonical request JSON,
the exact execution fence, the exact stdout result bytes, and its fixed
gVisor/Kata, image, Cargo, rustc and exact verified cold cache digest configuration; a missing, oversized, symlinked,
malformed, unknown-field-bearing, or mismatched receipt is a transport failure
and is never accepted as build evidence. The launcher must be updated to v8
coordinately with this worker, attestation v2 and optional v3 materializer. No legacy
receipt is accepted. Local terminal replay also binds the configured Cargo, rustc,
wasm-tools and materializer digests; reconcile stored older attempt scopes
rather than running their external commands again.

Every source archive must contain one bounded regular non-symlink
`module-artifact.json` source manifest. It declares the optional WASM module,
runtime ABI, entrypoint, schemas, capabilities, bindings, permissions, and
other author-owned descriptor fields, but it must not contain
`artifact_digest`. The worker parses and validates this manifest before the
runner starts and binds its slug, version, runtime ABI, payload kind, module
kind, and `run` entrypoint to the immutable build request.

The current build protocol also binds one source-tree-local
`LocalSandboxScenario` through its safe relative JSON path and canonical
digest. Before starting the OCI job, the worker reopens that bounded regular
non-symlink file, parses the neutral scenario contract, requires its canonical
digest to equal the request, and rejects every scenario grant absent from the
validated source manifest. A runner must execute that exact scenario inside
the hardened job and report only its redacted comparison (`success` or
`expected_error`) in a successful result. The worker accepts success only when
that comparison repeats the request-bound digest; inputs, fixtures, expected
output, and execution metrics never cross the build-result boundary.

For a successful result, the runner must write its only executable payload to
`RUSTOK_MODULE_BUILD_OUTPUT_DIR/component.wasm`. Before invoking the first external tool the worker opens the output directory
and retains its descriptor for the entire attempt. It checks that the visible
path still denotes that exact directory before launch, after launcher exit and
before publication. All artifact, evidence and receipt reads use descriptor-
relative single-leaf opens, do not follow symbolic links and reject hard
links, directories, special files, empty files, and oversized or changing
observed content. On Linux, O_PATH inspects the exact inode without opening a
device/FIFO for I/O; the regular file is reopened through its retained
procfs handle and all reads are capped at the limit plus one byte. The worker
rejects an invalid or digest-mismatched component.
It validates the Component Model bytes with `wasmparser` and requires the
reported imports/exports to equal the root component's inspected interface.
The opt-in rendered WASI workflow additionally diagnoses the actual
`wasm-tools 1.263.0` release extraction: its upstream archive and
executable SHA-256 are independently pinned, and the exact binary is
passed through the same `PinnedTool` and bounded subprocess. It records
the decoded package/world, root names, source, extracted WIT and component
digests, and requires the canonical signature comparator to accept both
actual binaries. Local fixture evidence is not full worker admission.
[Run 51903936673](https://github.com/RusTokRs/RusTok/actions/runs/51903936673)
on `8dbb62c` passed component root validation and verified the pinned
executable but both helper invocations returned
`Internal("wasm-tools WIT inspection exited unsuccessfully")`.
Inspection of the checksum-verified upstream `wasm-tools 1.263.0`
crate (SHA-256
`14b8ed798ec13f0e0939dcc403836ba5fd7fb29ff9772e6438a9bcc227bfdc96`)
showed that `WitOpts::decode_input` reads every present positional path
using `std::fs::read`, including an explicit dash; it reads stdin only
when the argument is absent. The worker now omits that argument entirely,
with an exact two-argument/stdin regression and unchanged failure
classification. [Run 51905888829](https://github.com/RusTokRs/RusTok/actions/runs/51905888829)
on `fe27bdf` passed real extraction for both unchanged binaries; the former
comparator still returned `wit_contract_mismatch` on the decoder's root label.

The pinned `wasm-tools component wit` executable receives the exact
digest-verified bytes via stdin, not a mutable payload path. The immutable
request must select the exact canonical SDK WIT package, world and version.
The checksum-verified `wit-parser 0.263.0` concrete-component decoder
source (SHA-256
`874d6ce9db4261cb66980ab14f3da066b24292497b6f46f988c0d1b9b27913f3`)
explicitly synthesizes the unversioned `root:component/root` label because
the original package/world label is not encoded in the concrete binary.
The worker recognizes precisely that label (or the exact canonical world),
then compares the actual Component Model root names and decoded WIT shape
to the sole SDK WIT source. The versioned host identity, complete function
set, function kind, ordered parameter names/types and result types must
match; unsupported shapes, extra resources/types or extra roots are refused.
The focused CI covers identity, signature and root-drift refusals and
requires acceptance of both actual extracted guests.
[Run 51907985233](https://github.com/RusTokRs/RusTok/actions/runs/51907985233)
on `f7d4a160d865e22670788b83e5bcb0e343398d92` passed all 28 exact test
invocations (12 template, 16 Alloy), including the four WIT regressions in
each job and actual acceptance after bounded extraction. Both components
exposed the same 290-byte extracted WIT SHA-256
`354f1cd66902875f2bfcd2af0ce38df9a8d621c2dc236da24ad9990b7e71f3a6`,
canonical WIT SHA-256
`ccbf131a80302368355a92525463a1d6ed5f98b4a04bb7bf7192a3bcd3b89438`,
and pinned executable SHA-256
`694cb37dcda84a5d557334c1db882b986e43061abdb0af976b41b1614ee4530b`.
The template component SHA-256 was
`9227412e7f8d73be69bebdf4bc35ebcd18656ae6d055e3d501c47cddb7b2d290`;
Alloy's was `e942487430c338e99bd734c3b2b8dbaf0ae099c1a22d40b65667610444c65043`.
Both decoded `root:component/root`, imported only
`rustok:module/host@1.0.0`, exported only `run`, and returned
`accepted_by_current_wit_comparator`. The Wasmtime execution, exact denial
controls and scoped formatting also passed. The same diagnostic again
recorded 12 build-script denials across 38 registry archives per fixture;
that historical cache stage was refused. The later script-free closure
passes the [current cold cache gate](#verified-cold-cargo-cache-current-worker-contract),
which is still distinct from full production worker admission.
This rejects undeclared capability imports; the runner cannot supply WIT text
or choose the inspection executable. The JSON result is therefore evidence
about a fixed output, not an unverified substitute for the payload. Publication
and Cosign signing use only that verified output; admission remains a later
stage.

After component and WIT inspection, the worker inserts the independently
rehash-verified component digest into the validated source declaration and
creates `RUSTOK_MODULE_BUILD_OUTPUT_DIR/module-artifact-descriptor.json`
exactly once. An existing output path is a terminal `artifact_descriptor_invalid` result.
The file is diagnostic output, not an authority: publication accepts only the
sealed worker-derived descriptor value returned from finalization, never a
reread runner-controlled descriptor. The worker rehashes payload and bounded
SBOM/provenance bytes again through the owner publication constructor before
publishing the fixed descriptor/component package through the
configured scoped OCI destination. The shared fixed Cosign/KMS boundary signs
the digest-pinned OCI manifest and emits the verified SBOM and provenance as
current CycloneDX and SLSA v1 signed attestations. It validates the original
payload-bound SLSA statement, then supplies only its predicate to Cosign; the
Cosign-created in-toto envelope is manifest-bound.
The returned result carries only digest-pinned artifact/signature-manifest
references and marks that signature as `build_service`; the independent
verifier later records typed digests for its actual verified evidence output.
The owner rejects any successful result that lacks those publication facts. An
author signature and marketplace approval are separate governance evidence and
cannot be claimed by the build worker.

Successful builds must also emit `sbom.cdx.json` and `provenance.intoto.json`
in the same output directory. The worker rehashes both regular non-symlink
files against the result digests and parses them before accepting success. The
SBOM must be bounded CycloneDX JSON with a metadata component. Provenance must
be a bounded SLSA in-toto Statement whose subject carries the component SHA-256
and whose `predicate.buildDefinition.externalParameters.rustok` object binds
the immutable source, scenario, dependency-lock, toolchain, and WIT digests
plus the redacted scenario result, exact independently versioned author SDK
and template inputs, expected module
slug/version, runtime ABI, build attempt, and exact ordered validation-profile
identities and outcomes. A successful JSON result must report every requested
profile as `passed`; `validation_failed` must identify an ordered requested
profile with outcome `failed`. This checks production evidence before the
worker creates signed Cosign attestations; admission trust policy remains a
separate stage.

The current source reference must exactly be `cas://sha256:<hex>` and its matching
`<hex>.tar` file must exist in `RUSTOK_MODULE_BUILD_SOURCE_ROOT`. The worker
uses the shared `rustok-build-source` parser: it rehashes the archive before
use, accepts only checksummed bounded USTAR regular files/directories, rejects
links, devices, escaping/current-directory paths, duplicate entries,
overwrites, malformed terminators, and non-zero trailing content, and enforces
archive-byte, extracted-byte, and entry-count limits while extracting.
Started attempt workspaces remain until independently reconciled.
The runner receives the materialized paths through
`RUSTOK_MODULE_BUILD_SOURCE_DIR` and `RUSTOK_MODULE_BUILD_OUTPUT_DIR`.
Digest mismatch, unsafe archive, and extraction-limit violations return a
validated terminal build result (`source_digest_mismatch`, `unsafe_archive`, or
`resource_limit_exceeded`) with `revise_source`; they are not retried as broker
transport failures. Worker I/O faults remain unacknowledged for retry.

Before starting the runner, the worker also requires a `Cargo.lock` and binds
its raw bytes to `dependency_policy.lock_digest` (`sha256:<hex>`). It rejects
Cargo config files from the source tree and every parent work directory,
patches/replacements, path dependencies, non-allowlisted registry sources, Git
dependencies when forbidden, and manifests that request build scripts or native
`links` while those permissions are denied. It parses
the resolved lock graph without executing Cargo, bounds package/dependency
counts, requires checksums for registry packages, requires a pinned revision
for allowed Git packages, and rejects credentials in source URLs. The allowlist
accepts a canonical crates.io index when the request specifies
`https://crates.io`. These are terminal policy facts (`dependency_policy_denied`,
`build_script_denied`, or `native_link_denied`), not broker retries. The runner
must still run `cargo metadata --locked` after controlled dependency
materialization to produce resolved-graph evidence; this preflight does not
replace that pipeline stage.

The worker now performs that metadata step itself before the fixed OCI job. It
clears Cargo's environment, uses only the pinned image-owned Cargo and rustc
executables and verified cold metadata cache, forces `--locked --offline`, caps combined metadata
stdout/stderr with the request output limit, applies the request deadline, and
checks every resolved package, dependency source, custom build target, native
link declaration, workspace path, and resolve-node identity. For scoped
dependency policy, the worker first invokes only the fixed materializer adapter
with the exact endpoint list and a fresh job-local Cargo home. The materializer
must return an exact v3 request/attempt/fence receipt. The worker rejects links,
special files, Cargo config and credential files in that cache before again
forcing Cargo offline. Missing materializer configuration or an explicitly
denied, matching receipt becomes `network_policy_denied`; a stale receipt,
invalid cache or unavailable adapter is an infrastructure error, not a
proven denial. The OCI materializer deployment must enforce egress with its
own network namespace and allowlist proxy; this worker never broadens its
own egress. Cache tree validation is not an immutable snapshot: enforce
read-only source mounting, prevent post-settlement cache mutation, and prove
remote container quiescence independently before treating those paths as
physically isolated.

Production deployment supplies the OCI job launcher and `wasm-tools` in an
unprivileged OCI image through the absolute, regular, non-symlink
`RUSTOK_MODULE_BUILD_JOB_LAUNCHER` and `RUSTOK_MODULE_BUILD_WASM_TOOLS` paths.
The launcher must create an ephemeral OCI job with the selected gVisor or Kata
runtime, no host mounts or container socket, request-scoped source/target/cache
volumes, and the resource/network controls specified in the module
control-plane plan. It also provides the deployment-owned
`RUSTOK_MODULE_BUILD_CARGO` and `RUSTOK_MODULE_BUILD_CARGO_HOME` paths. The
job pipeline still needs deployment evidence for hardened-job isolation and the
later admission trust stage. The bounded isolation attestation is
configuration-review evidence for the selected runtime/image contract; it does
not replace deployment evidence that the launcher actually creates the
corresponding unprivileged, ephemeral job with those controls.


### Source and dependency preparation isolation

CAS, default Cargo home and writable workspace roots must be canonical and
disjoint. Archive inspection, extraction and publishing bind the exact one-pass
stream and its actual byte counts, not a second pathname open. For scoped
materialization the worker extracts and preflights dependency/source first.
The fixed materializer's working directory is dependency; it receives only
that source and its fresh cache. Its deployment must not give it access to the
attempt root or final job. After a matching materializer receipt, the worker
extracts immutable CAS into fresh job/source and checks its source policy
again. The first copy is not accepted as build input, even if altered by the
network-scoped job. Both copies are charged against the request disk budget;
the residual bounds actual scoped-cache files at receipt admission and again
before launch. Target and output quota enforcement still belongs to the
external supervisor.

Metadata and build use job-private HOME and CARGO_TARGET_DIR paths
separate from source and cache. The worker checks source-tree Cargo configuration
through ancestors immediately before metadata and launcher invocation, reads
policy manifests/lockfile through bounded retained file handles, and rechecks
Cargo home structure after metadata. A fresh metadata home and a distinct cold
seed are imported from lock-verified archive inputs, not the materializer
unpacked tree. The launcher initializes separate writable build scratch. This is not
proof that a remote materializer has stopped or the OCI launcher mounted the
exact checked input; provider/cache-freeze proofs remain open.


### Verified cold Cargo cache (current worker contract)

The prewarmed default Cargo home and scoped materializer output are input
providers, not execution caches. The worker accepts the crates.io compressed archive cache layout (one
unambiguous index.crates.io-<16 lowercase hex> directory under registry/cache).
The current authoring owner selects crates.io with Git disabled. Git checkouts,
alternate registries and unsupported/ambiguous layouts require a separate
verified importer; the current worker fails closed as infrastructure uncertainty.

For each registry package in the verified Cargo.lock, the worker streams its
exact name/version archive through a retained regular-file handle into a fresh
metadata-cargo-home, hashing actual bytes and comparing the lock checksum. It
rejects symlinks, linked files, missing archives and unbounded gzip/tar
expansion. It checks package paths and identity, manifest dependency policy,
build scripts and native links before host Cargo sees them. The worker derives only the required locked-version sparse-index records from
the verified published manifests and writes a fixed crates.io config.json.
Provider index files are not opened or copied; provider
registry/src, git databases, Cargo configuration, credentials, executables and
lock/scratch state never enter the metadata home. Derived index records are bounded, deterministic data, not assertions about
the live registry publication or yank state.

The opt-in [Rendered WASI Component Evidence workflow](../../../../.github/workflows/rendered-wasi-component.yml)
diagnoses the exact template and Alloy prepublication locks. The focused
test copies only their fetched registry archives into a new cold provider,
matches every compressed checksum against the actual lock, independently
reports per-package parser denials, and calls the full cache-staging gate
with the rendered fail-closed policy. The checkout SDK remains a local
package in that fixture lock; it is excluded from the registry archive
inventory and cannot certify publication or full worker admission.
Previous build-script refusal was evidence of the unresolved dependency
contract, not permission to execute or allow arbitrary build scripts.
[Run 51902013907](https://github.com/RusTokRs/RusTok/actions/runs/51902013907)
on `58608be` checked 38 registry archives and 6,141,646 compressed
bytes independently in both jobs, using the exact lock digest
`sha256:835c216471eff76354843afd70c00699c43a0aa3abceb162b970b9daff8c8fc8`.
Both observed the same twelve `build_script_denied` package identities:
`anyhow 1.0.105`, `libc 0.2.192`, `prettyplease 0.3.1`,
`proc-macro2 1.0.109`, `quote 1.0.47`, `serde 1.0.230`,
`serde_core 1.0.230`, `serde_json 1.0.157`, `wit-bindgen 0.63.0`,
`wit-bindgen-rust 0.63.0`, `wit-bindgen-rust-macro 0.63.0` and
`zmij 1.0.23`. Package checksums are retained in the per-fixture
evidence artifacts. The other 26 passed the individual archive parser,
not the full build gate. The complete stage refused with
`build_script_denied`, before any worker Cargo execution; no script was
granted and the two prepublication guest executions remained green.

The SDK now ships maintainer-generated bindings instead of a guest build
macro/runtime dependency and a target-local `talc` allocator instead of
`dlmalloc`. The new dependency-only lock preflight has four registry
archives, not 38; it still excludes the unpublished local SDK. The
unchanged production parser and complete cache staging are required to
accept every exact archive, reconstruct the immutable seed and verify its
tree/digest. [Run 51942456814](https://github.com/RusTokRs/RusTok/actions/runs/51942456814)
on `298648d653d4878d0595f27ac2ec57d699aa0d41` passed both actual
cache stages and immutable seed reconstruction/verification with zero
denials. Both separately checked the same four registry archives:

| Package | Version | Archive SHA-256 |
| --- | --- | --- |
| `allocator-api2` | `0.4.0` | `c880a97d28a3681c0267bd29cff89621202715b065127cd445fa0f0fe0aa2880` |
| `lock_api` | `0.4.14` | `224399e74b87b5f3557511d98dff8b14089b3dadafcab6bb93eab67d3aace965` |
| `scopeguard` | `1.2.0` | `94143f37725109f92c262ed2cf5e59bce7498c01bcc1502d7b9afe439a4e9f49` |
| `talc` | `5.1.1` | `53f8ad14fa1c1b8635114abf9721076fe1e869572a5f26a52690f407292c80dc` |

Each lock SHA-256 was
`f08338e93f22e101e9fa0596d17c1caacf814da74f2649327b02c09f4eaef7d3`,
with 184,439 compressed bytes; snapshot and verified seed digest both
`sha256:37c380589e20465239455b2bbb1b5685bb1c7e325d67eb0b3980a190da9c54e3`.
The exact-checksum synthetic build-script and native-link refusals passed
in each job; no policy permission, target exemption, archive substitution
or alternate source was introduced. All 30 exact invocations (13 Template,
17 Alloy) and scoped formatting passed, including regeneration, real WIT
acceptance and Wasmtime memory growth; the exact new component digests and
runtime measurements are in the [SDK owner evidence](../../../utils/rustok-module-sdk/docs/implementation-plan.md#script-free-guest-dependency-closure).
SDK registry publication, the complete registry-backed initial build, remote
OCI seed-mount and physical deployment evidence remain open.

The next prepublication gate packages the actual SDK with Cargo, validates
its source inventory, normalized standalone manifest, lock and clean revision
outside the worker, and uses its verified unpacked source for guest compilation.
The worker separately hashes the real local compressed archive and passes it
through the same bounded archive parser and strict manifest admission, using
the SDK identity from the actual fixture lock. It remains a local package in
that lock; its locally computed digest is not a registry checksum and it is
not added to the registry cache. All four registry archives go through the
same complete stage and seed checks.
[Run 51947404738](https://github.com/RusTokRs/RusTok/actions/runs/51947404738)
on `43d3e7089811147d360ceb0331522b0a77362c6f` passed both independent
actual package inspections: SDK `0.1.0`, 18,815 compressed bytes, SHA-256
`d87a30804d92031dc305bed30713f26fd98d6355f4285c227305bbc0b97515cc`,
70,656 expanded bytes including tar framing. Both clean packages contained
16 files, matched all original source/license/manifest bytes as appropriate,
passed the exact native author API test and retained the same four registry
archives and cold seed digest as the preceding CI. All 34 exact invocations
(15 Template, 19 Alloy), component and WIT hashes, real Wasmtime outcomes
and scoped formatting passed. The exact qualified local archive and evidence
are available through the [SDK owner evidence](../../../utils/rustok-module-sdk/docs/implementation-plan.md#exact-release-candidate-package).
This is not the published SDK archive or isolated OCI build admission.

The explicit registry verification mode of the same workflow independently
requires the official crates.io sparse-index entry to match the qualified
SDK checksum and be non-yanked, then checks the corresponding actual
registry archive against the release revision. Only this mode requires the
SDK itself to appear as a registry package in the actual fixture lock.
The unchanged production cold-cache stage and seed verification then cover
all five registry archives, not four plus a fabricated SDK entry. Local mode
keeps the SDK as an explicitly patched local package and inspects the local
archive separately. [Run 51949970457](https://github.com/RusTokRs/RusTok/actions/runs/51949970457)
on `beb66bb` passed both prepublication paths, 35 exact Rust invocations
and four exact Python index controls. The new local archive's SHA-256 was
`9717cd3248075058d54b14bbf9c07d7aba4b4105c4ac6a9df5c889b4933dd0c0`,
20,245 bytes, accepted independently by the strict parser; four registry
archives, unchanged seed and actual component checks remained green.
Registry-positive execution is pending publication; the manual workflow
neither publishes nor executes a remote OCI worker.

The resolved metadata package identities and edges must be a subset of the
exact verified lock graph; ambiguous short dependency identities, unknown
packages/edges, malformed source and target/manifest paths outside the package
root are rejected. The pinned Cargo invocation receives the pinned absolute
rustc through RUSTC, not a PATH lookup; rustc --version must match the requested
toolchain. Cargo and rustc digests are checked before execution.

After metadata, the worker reconstructs cargo-cache-seed from only the original
verified input manifest, rehashes every copied byte, and refuses additions or
changes. In particular, even metadata's unpacked registry/src is discarded as
input to the build. Source copies, retained scoped materializer output,
metadata home, metadata HOME/target, the seed and reserved compressed/expanded
writable build inputs share the request's local input budget; per-archive expansion and entry ceilings also
apply. Whole-job disk quotas and physical provider settlement are separate
deployment requirements.

OCI receipt v8 requires cargo_cache_digest and rustc_digest. The input cache
digest is lowercase SHA-256 over the byte concatenation of:
- ASCII domain rustok.module.build.offline-cache.v1, followed by one NUL;
- the textual dependency_lock_digest, followed by one NUL;
- for each admitted file in lexicographic relative POSIX path order: big-endian
  u64 UTF-8 path length, path bytes, big-endian u64 byte length, then the ASCII
  sha256:<lowercase hex> file digest.

The launcher receives RUSTOK_MODULE_BUILD_CARGO_CACHE_DIGEST and
RUSTOK_MODULE_BUILD_RUSTC_DIGEST (and the pinned RUSTC path). It must independently
verify the complete initial cold-home tree and tool digests before executing
Cargo with offline/locked constraints, reject extra files and links, and report
the independently checked digest in the receipt. It must physically isolate the
verified inputs from materializer and other jobs, using private writable scratch
as required by Cargo. A receipt alone is not provider mount or quiescence proof.
Stop/drain the previous worker and launcher before the v8/v6 cutover; reconcile
older unresolved local receipts rather than replaying their execution.


### Derived sparse-cache records (2026-12-24)

A valid archive checksum does not authenticate a provider's sparse index.
The worker derives the index directly from the normalized Cargo.toml inside
each verified compressed archive. The index JSON schema follows the
[Cargo Book registry index specification](https://doc.rust-lang.org/cargo/reference/registry-index.html).
Dependency version requirements are normalized through semver. Declared aliases,
dependency kinds, target predicates, optional/default features, links, MSRV,
and explicit feature expressions (including dep: and weak ?/ syntax) are
preserved. Legacy dependency table/default-feature spellings are checked,
and conflicting or unsupported declarations fail closed instead of dropping
semantics. Only locked versions are emitted; case aliases and semver build
metadata duplicates cannot become competing records. The sparse cache framing
uses cache format 3, index format 2, a synthetic local revision, NUL-terminated
version and JSON pairs. The pinned Cargo must support this encoding. Every
synthetic record is marked yanked to permit only an existing locked choice,
not a new resolution. The worker neither imports provider index bytes nor
asserts registry publication/yank status or publication time.

The initial cold-home digest is verified for OCI receipt v8; the worker
local scope is now v6 so an unresolved receipt created with untrusted provider
index inputs is not accepted by the current worker. Stop/drain older worker
processes and reconcile older unresolved attempts; the launcher protocol requires coordinated replacement. Provider cache provenance, compile-job mount isolation, complete
resource quota and remote effect settlement still require deployment evidence.


### Immutable seed and supervisor evidence (2026-12-24)

The worker retains an opened `cargo-cache-seed` directory and the exact
expected file/dir versions. It passes
`RUSTOK_MODULE_BUILD_CARGO_CACHE_SEED` and a different, initially empty
`CARGO_HOME` to the trusted launcher. Metadata's HOME, target and Cargo home
are not used by the build. The metadata, seed and supervisor receipt directories
are siblings outside the final job root. The launcher must mount the seed read-only,
initialize the private writable Cargo home from only those checked files (no
hard-link alias), and independently verify the actual initial private copy
and tool digests before executing Cargo. Reserve three compressed copies and
two potential archive expansions (metadata and writable build home), and
charge actual retained metadata scratch before staging the seed. The worker
rehashes the retained seed and compares inode, mode, link count, size, mtime
and ctime of each entry before and after the launcher; changes, replacement
or a deadline during verification are infrastructure uncertainty. Verification
reads naturally change atime, which is not compared. A check before and after
is not a continuous kernel immutability proof.

The launcher receives `RUSTOK_MODULE_BUILD_OCI_RECEIPT_DIR`, distinct from
`RUSTOK_MODULE_BUILD_OUTPUT_DIR`. Only the trusted supervisor may write
`oci-job-receipt.json` there, and the directory must never be exposed to the
build guest. The worker retains its directory descriptor and rejects guest
output as supervisor evidence. Receipt v8 adds `result_digest`: lowercase
SHA-256 over ASCII `rustok.module.build.oci-result.v1`, a single NUL and the
exact raw stdout bytes, including whitespace/newlines. A matching request
receipt without the exact result cannot settle a build. The worker checks the
seed and supervisor receipt before result parsing, terminal receipt and
publication. Isolation attestation schema v2 requires three new true fields:
`read_only_cargo_seed`, `private_writable_cargo_home` and
`private_supervisor_receipt`. Old attestations and receipts fail closed.
The deployment-owned launcher is not implemented here. Test fixtures
demonstrate local observations, including the real-Cargo worker entry point
with a local launcher and mutated seed/guest receipt fixtures; independently
verify the actual OCI mount,
job confinement/termination and whole-job disk quotas in deployment.


The exact archive-derived source tree is checked at local validation and
execution boundaries through retained directory handles, including all paths,
file bytes, empty files, directory entries and local inode/version evidence.
Persistent drift or an uncertain check refuses settlement. Both dependency
and final source copies are independently verified. Local checks cannot
certify a remote mount or a privileged writer's quiescence.
