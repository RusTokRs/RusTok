# Static distribution worker

The worker is a trusted native-distribution CI boundary. It is intentionally a
different process from `rustok-module-build-worker`, which compiles untrusted
module source into sandbox artifacts.

The accepted release-safety target makes this worker the sole executor and
publisher of the complete static role bundle. It consumes the canonical role
plan, emits one digest-bound role-bundle receipt, and owns no release or rollout
decision. `rustok-build` must not provide a parallel static publisher; see the
[release safety ADR](../../../../DECISIONS/2026-08-06-module-release-rollback-safety.md).

The runtime contract below records the currently implemented single-executable
publisher so its security boundary remains auditable during the cutover. Its
one-artifact config, request, and receipt are incomplete target behavior. They
must be replaced atomically by the canonical role plan, per-role outputs and
asset manifests, one OCI role-bundle root, and one fully bound role-bundle
receipt; the singular path must not remain as a fallback publisher.

## Runtime contract

Startup requires the following fixed deployment configuration:

- `RUSTOK_INSTANCE_ROOT`;
- instance-relative `RUSTOK_STATIC_DISTRIBUTION_JOB_LAUNCHER` and its
  `RUSTOK_STATIC_DISTRIBUTION_JOB_LAUNCHER_DIGEST`;
- instance-relative `RUSTOK_STATIC_DISTRIBUTION_JOB_CONFIG` and its
  `RUSTOK_STATIC_DISTRIBUTION_JOB_CONFIG_DIGEST`;
- `RUSTOK_STATIC_DISTRIBUTION_TOOLCHAIN_DIGEST`;
- `RUSTOK_STATIC_DISTRIBUTION_BUILD_TARGET`;
- the `RUSTOK_STATIC_DISTRIBUTION_*` mTLS listener settings owned by
  `rustok-worker-transport`.

The launcher and configuration are resolved through the canonical
`rustok-runtime::InstanceLayout` beneath the selected instance root
and must be non-symlink regular files
must match their lowercase SHA-256 digests at startup, readiness, and execution.
The work root is always `<instance-root>/work/static-distribution` and must be
a non-symlink directory. Readiness fails closed
when any of these identities changes.
For the default local installation, the trusted installer derives the work
root from `<instance-root>/work/static-distribution`; a dedicated build host may
choose a different worker-local path. Neither location is release identity or
a runtime module path.

The strict job-config JSON also pins the CAS root, Cargo and Rustc executables,
Cargo home, evidence publisher and its configuration, toolchain identity,
build target, archive/extraction/entry bounds, aggregate extracted-byte cap,
and command timeout. The worker parses that config and re-hashes every fixed
file during readiness; unknown JSON fields fail closed. The per-command
deadline may not exceed the worker's aggregate execution deadline.

For each immutable owner claim, the worker creates one stable attempt directory
and writes bounded create-only inputs. An exact retry verifies and reuses those
bytes; conflicting content fails closed. The fixed launcher receives only fixed
argument names and paths, runs with a cleared environment, has no standard
input/output channels, and shares the `rustok-runtime` exact native child
owner with the fixed Cargo, embedded Admin and publisher commands. Trusted
command execution requires a Linux host and readiness fails on other hosts.
One monotonic deadline covers OS launch and final observation; a late zero
exit is not success. Linux retains the original leader while checking its
cooperative process group, rejects surviving members, and attempts bounded
forced settlement on deadline or observation failure. Cancellation requests
forced cleanup and transfers the child to the independent reaper. Signal
termination or unconfirmed settlement is not a semantic build failure.

A fixed `rustok-static-distribution-job` launcher is included in this crate. It
materializes only the exact CAS identities from the job request through
`rustok-build-source`, applies the generated dependency fragment and registry
source inside that materialized platform workspace, and executes only these
Cargo operations with the digest-pinned executable and Rustc:

1. `cargo generate-lockfile --offline`;
2. `cargo test --locked --offline --workspace --all-targets --target <target>`;
3. `cargo build --locked --offline --workspace --release --target <target>`.

The final workspace `Cargo.lock` is required to be a bounded regular file. Its
raw digest is bound into the test evidence, publisher request, and publisher
receipt so the merged composition graph remains an auditable release input.
Cargo receives a cleared environment, a fixed configuration-free Cargo home,
a job-local home and target directory, closed standard streams, and the
job-config deadline.

After successful tests and build, the launcher invokes only the digest-pinned
evidence publisher with fixed request, workspace, test-evidence, config, and
receipt arguments. The publisher owns artifact, SBOM, provenance, signature,
and test-evidence publication. Its create-only receipt must bind the exact
publisher-request digest, job request, generated output, composition, resolved
lock, and test evidence. Publication must be idempotent by publisher-request
digest because an owner reclaim can repeat the call after an infrastructure
interruption. The publisher receipt must originate after the admitted publication command and
its settled success; a pre-existing receipt in a new launch is rejected.

The crate includes the fixed `rustok-static-distribution-publisher` binary. Its
strict `rustok.static_distribution.publisher_config` document pins the OCI
registry/repository, one artifact filename, credential-broker path and digest,
Cosign path and digest, KMS key reference, required `cosign_signing_mode`
(`transparency_required` or `private_key_only`), optional absolute
`cosign_signing_env_file` (protected allow-listed provider/CA input file),
artifact/evidence bounds, and the publication deadline. Signer and verifier
must share the exact canonical repository and deployment trust class. Use the
[shared signer contract](../../../utils/rustok-build-publication/docs/README.md);
the isolated publisher reads its configured mount directly, without passing
secret values through launcher arguments or Cargo environment. The nested publisher config is loaded during worker
readiness, so a missing, mutated, symlinked, or invalid broker or signer keeps
the worker not ready.

The publisher reads the executable only from
`.rustok/target/<build-target>/release/<artifact-file-name>` in the new
job-local workspace. It publishes that native artifact and then publishes a
CycloneDX 1.6 SBOM, in-toto SLSA provenance, and the exact launcher-produced
test evidence as subject-bound OCI referrers. The publisher checks the exact
generated-manifest bytes used by the launcher before compilation and compares
the manifest CAS source to the claimed source. The signed OCI configuration
and SLSA provenance both record the platform CAS source, the generated-manifest
byte digest, and the raw test-evidence digest. Provenance also records the job,
composition, generated output, toolchain, target, and resolved workspace lock.
The launcher and publisher must be upgraded together because the request's
source and manifest digests are required.
All OCI references in the receipt must use the single configured repository
and exact manifest digests. The build publication adapter verifies the registry
copy of each manifest by its locally computed digest before returning its
identity; the signing input is never obtained by rereading a tag.

Registry authentication is a short-lived repository lease acquired through
the shared `rustok-build-publication` credential boundary. The publication
entry points retain one absolute deadline; the broker minimum uses only its
remaining budget plus the configured safety margin. Before each artifact,
referrer, signature and signature-lookup operation, the actual lease must
cover that remaining deadline. Cosign uses the same absolute deadline rather
than resetting its timeout after artifact publication. The publisher signs
only the exact digest-pinned native artifact with the shared KMS-only Cosign
adapter and resolves the resulting signature manifest to a digest-pinned
identity. Broker and Cosign programs are re-hashed before each invocation,
receive cleared environments (only the fixed Cosign publisher may read its
configured provider mount), and have no request-selected or raw-key path.
The receipt stores the raw test JSON digest separately from the OCI test
referrer manifest digest; conflating those identities is rejected by the
launcher.

The launcher writes a terminal job receipt only for immutable source-policy,
lock-resolution, test, or build outcomes, or after a valid publication receipt.
A missing, malformed, mismatched, oversized, symlink, or unsettled receipt
is a transport failure and remains reclaimable by the owner lease; it is
never converted into a successful or terminal build fact. The worker writes
a create-only `launcher-started` marker containing the immutable request
digest before starting the launcher. After timely zero exit with observed
cooperative group settlement, it validates the exact receipt and records its
raw digest in create-only `launcher-settled`. An exact retry checks both
markers and the current receipt digest. A receipt written before a deadline,
cancellation or nonzero launcher exit does not permit replay. The launcher
also writes `job-execution-started` before materialization; direct invocation
cannot repeat an unsettled attempt. Markers are synced before admission and
never removed by Drop.

The launcher regenerates every input byte from the immutable work item,
materializes the platform and reviewed sources into a new job-local workspace,
enforces per-source and aggregate limits, verifies each promoted
`Cargo.toml` package/version and raw `Cargo.lock` digest, rejects dependency
alias collisions, and writes the generated Cargo graph, registry source, and
composition manifest only in that isolated workspace. A reclaim obtains a new owner claim and attempt directory; immutable inputs
are never overwritten. The existing attempt is not regenerated after an
uncertain launch, even if its process-local lock was released. CAS extraction
cleans only the directory it successfully created; materialization rejection
must not remove a foreign or existing workspace.

Automatic cleanup after verified terminal settlement remains outstanding.
An uncertain attempt and its derived outputs must be retained until operator
reconciliation of processes, shared resources and external publication effects
authorizes cleanup. In particular, a killed launcher may have started a
nested separately owned process group, and parent-death signaling reaches only
the direct child. Escaped descendants, unrelated tooling, filesystem/host
loss, and the independent lifecycle of registry/KMS effects are not covered by
the cooperative group proof or attempt markers. Existing workers must be
stopped before adopting the new launcher/receipt-marker contract; an older
receipt without settlement evidence is not automatically reusable.

## Native candidate preparation and server stage

`materialize_native_candidate_workspace` takes checked Modules owner input
and the pinned job configuration. It materializes only the exact reviewed
platform CAS archive and stages the admitted manifest without replacing the
archive's ordinary `modules.toml`. The worker rejects drift in the reviewed
server Cargo roots, feature edges, profile or target, and records the digest
of the archive's existing `Cargo.lock`. It does not regenerate that lock.

Before feature validation, the worker independently reads the selected package
metadata from the materialized CAS tree using bounded regular files and safe
relative paths. It passes the actual package facts to the shared Manifest
deployment validator; missing or redirected packages, altered crate identity,
ordinary edges, incompatible pins and deployment co-requisites are refusals.
The same gate is rechecked before the unpublished server compile. This is
source admission, not proof of a running deployment.

`compile_native_candidate_server` requires the owner claim for that prepared
input. For embedded Admin, it first verifies the typed Trunk hydration plan
against the staged manifest, then invokes the reviewed
`scripts/build/build-embedded-admin.sh --offline` in a fresh attempt. It never
takes the command from the candidate or consumes a prebuilt directory in place
of executing the recipe. A headless plan does not invoke Admin tools.

The embedded build needs `NativeAdminToolchain::load(path, expected_digest)`
from deployment-owned configuration. The JSON contains absolute `tool_root`
and `npm_cache` paths and `executable_digests` for exactly `node`, `npm`,
`trunk`, `wasm-bindgen`, and `wasm-opt`, using `sha256:<lowercase hex>`.
Provision regular executable files in `tool_root/bin` (including any npm
wrapper within the pinned image), the wasm standard library, and both caches.
Use a disk-backed attempt volume with adequate memory; compiling and binding
a large Admin Wasm on the same RAM-backed target can exhaust worker memory.
The stage clears the environment and uses only the independently pinned
executables plus the fixed OS tools in the job image. Do not hand it user
directories, unverified helper scripts or registry credentials.

The worker hashes a bounded, sorted file inventory of the new Admin output,
including nested browser files. It verifies this digest, the manifest and lock
before and after the fixed offline Cargo server command, and records the digest
with the unpublished server artifact. These checks reject substitutions; they
are not a signature, browser run, or role-bundle attestation. The server stage
never renews the lease or writes serving state.

### Optional bundled Iggy payload

Core includes `iggy_connector`, but that alone does not ship a local broker.
To include a broker in a reviewed native candidate, the deployment-owned job config
explicitly supplies `native_iggy_broker` with absolute `executable`, `digest`
(`sha256:<lowercase hex>`), and the identical `target`. Provision the
reviewed Apache Iggy executable before starting the offline job; do not
download or execute a broker at candidate-build time. The connector's
evidence workflows identify the pinned upstream OCI artifact used to test
the journal. The job verifies the executable's size, digest and Linux ELF
target, writes it alongside this attempt's server output without replacing
any file, and reports its path and digest as a companion asset. Without this explicit input, a candidate does not emit a broker. No delivery-profile
setting, broker data directory, or worker startup is changed.

The native publication boundary puts the server and optional broker in
ordered OCI layers under one signed digest. Its canonical config binds the exact
candidate (build, serving base and target manifest hashes, request hash,
platform source and overlay digests), native worker and lease, reviewed Cargo
lock, toolchain and publisher policy digests, Linux target, optional embedded
Admin asset digest, fixed executable names, modes, lengths and digests.
The verified publication ledger accepts only this canonical contract. Publication rechecks each output's bytes and uses the publisher
config digest already pinned to the build. Outbox-only publication has no
broker layer. The native signer requires the independently pinned private-key-only
KMS signing mode (no transparency log or ambient OIDC); a conflicting mode
is refused before native compilation or credential acquisition. It signs the
canonical, domain-separated OCI reference (registry, repository and digest).
It publishes the resulting Sigstore bundle as a single digest-pinned OCI
referrer of that artifact, not a signature discovered through a mutable tag.
The native signer returns artifact, exact signature referrer and separately signed build-evidence references,
not a complete release admission or installation receipt. The Modules owner
now has a separate verified native-server publication receipt boundary.
It requires a separately authorized worker, independent signature verifier
and exact policy, rechecks the current candidate and lease at commit, and
requires the independently transferred and hashed exact ordered executable
layers (including the explicitly selected Iggy broker), and retains the
verified signed inventory immutably. The strict registry adapter streams each
layer under the signed size bound, rejecting short, missing or altered bytes.
The server publication receipt does not acknowledge release-test evidence or serving activation. The separate build-evidence verifier below checks signed SBOM/provenance identity without admitting a release.

The new owner qualification and admission service derives a separate canonical
complete-role manifest from the immutable owner receipt, verified SBOM/test
evidence, independent exact input policy and current role selection. It only
records a release after the fourth distinct signed referrer matches those
exact canonical bytes. The separate `NativeServerHandoff::run_release` now composes the actual
owner qualification/publication/admission services and concrete immutable
bundle publisher under the same live lease. The publisher requires the
sealed owner permit and rechecks the separate publication grant and exact
server/source/plan/policy before credentials and every registry/KMS side
effect (no paused owner lock during I/O). A distinct create-new fsynced
release-attempt marker binds the payload digest, exact command and lease;
the signed journal retains the full fourth artifact/signature and admission
intent. Exact replay never builds or signs again; an incomplete attempt
requires reconciliation. The server-only handoff is unchanged and never
adopts a full release. External transport/launcher and installer readiness
remain separate; no production rollout is done by this worker.

The rollout controller must still verify this inventory and materialize the
companion at the configured executable path. A successful native build or
signature alone does not prove installation or readiness.


The promotion launcher does not call this native stage. In-process host
composition can now run `NativeServerHandoff` with the actual Modules
native lease and publication services, a separately configured independent
verifier, pinned worker config and a dedicated mode-0700 attempt directory.
The handoff claims the exact native candidate, renews before expensive work
and signing and every 60 seconds during long stages, and bounds a renewal
to 30 seconds. Renewal refusal stops progression; a lease renewal cannot
pause an owner settlement holding the very fence it needs. The worker saves
the original publication UUID, immutable artifact/signature references and both build-evidence and release-test-evidence coordinate pairs to
a create-new, fsynced journal before submitting them to the owner. Retry the
same request in the same directory under the same live lease: it re-verifies
with the owner without rebuilding, republishing or resigning. A torn or
unsettled attempt before the signed record is durable must be reconciled,
not silently replaced. This is **server publication only**. The external
native worker transport/launcher, any required Storefront output, Core
dependency-policy qualification, authorized complete role bundle, release admission
and installer rollout remain separate tasks.

## Native selected build evidence

The actual fixed offline server Cargo invocation emits bounded JSON compiler
messages. The worker captures them through the owned process group under the
same deadline, rejects overflow or incomplete/failed completion, and retains
the private transcript by create-new, fsynced write. The observed executable
must match the selected output and the requested features must be present
without default features. Every observed package must resolve to the reviewed
lock identity (registry checksums required; unsupported git source identities
fail closed). Uncompiled workspace lock entries are not reported as built.
The CycloneDX document is a build-input SBOM, including actual build/proc-macro
inputs; it is not an assertion of exact runtime dynamic linkage. The SLSA
in-toto document binds the server OCI reference and executable digest, review
source/overlay/lock, toolchain, worker lease, exact fixed Cargo invocation and
private transcript digest.

The publisher attaches both documents in one unversioned build-evidence OCI
referrer of the exact server and signs that distinct manifest with the
deployment-owned native KMS key. The same exact immutable OCI signature
protocol is used for both subjects; signatures cannot be transferred between
server and evidence references. The handoff journals both evidence references
with the server command and returns the owner-verified server receipt plus
publisher evidence coordinates, never a release receipt. Replaying a journal
does not sign new evidence. The Modules adapter checks the precise evidence
signature, full referrer bytes, subject, reviewed server identity and approved
Cargo plan against a caller-supplied current policy and owner-read receipt.
This is build evidence integrity/binding; independent dependency policy,
complete required role-set admission and
deployment remain separate and must not be inferred from compilation.

## Native scoped release checks

The worker must run the compiled executable's existing offline
native-startup-probe with an exact non-nil challenge and no inherited
credentials, plus the fixed selected Core/UI libtest cases before signing the
candidate. The reviewed target, release profile, feature roots and Cargo.lock
are preserved; tests execute with unique exact filters and no workspace-wide
suite. The host must support executing the selected Linux target; neither
cross execution nor missing test artifacts receives a pass. Actual library
test output is bounded and must enumerate every expected passed case and one
exact successful summary. No zero-case, ignored, extra or duplicate results.
The actual executable, lock, manifest and embedded Admin assets are rechecked
around qualification. The evidence distinguishes tested code-contract role
coverage from authorized deployment topology and process-only startup from
serving readiness.

The publisher attaches a third native signed referrer with the selected
cases, command, successful bounded transcript/digest, the challenge response
and exact role digest set, bound to the published inventory and signed build
evidence. The worker journals the release-test referrer and its signature
with the other coordinates; a torn/no-evidence journal cannot silently
resign. The independent Modules adapter checks both evidence subjects,
signatures, current authority and exact plan/receipt. The checked evidence derives exact file digests only for an ordered, distinct, independently policy-selected subset of covered roles. Missing roles fail closed. The role bundle is not
admitted or deployed merely because these code-level checks pass; a separate
release owner, dependency policy and installer/runtime readiness remain
mandatory. Embedded UI tests cover exact router boundaries, not all UI
behavior or browser deployment.

## Verification

Target verification includes crate compilation and receipt/launcher integration
tests plus registry publication, referrer, credential-expiry, executable
mutation, and signing-failure cases. Deployment-owned registry/KMS
configuration and end-to-end integration evidence remain. Scoped checks include the real fixed-command deadline/group and attempt receipt replay regressions, plus compilation and linting. No live registry or KMS operation is required for those tests.
