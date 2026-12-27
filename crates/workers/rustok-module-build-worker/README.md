# rustok-module-build-worker

This executable is the isolated deployment boundary for untrusted module Rust
builds. It exposes the owner-owned module build protocol only over mTLS gRPC,
then delegates each build to a fixed deployment-owned OCI job launcher using a
required gVisor or Kata runtime. Startup and readiness also require a bounded,
deployment-owned isolation attestation matching that runtime and the pinned
image. The launcher, Cargo, rustc, wasm-tools and configured dependency materializer
are pinned by SHA-256 and rehashed at construction, readiness, and immediately
before invocation. The OCI terminal receipt binds Cargo, rustc, the exact cold seed digest, and exact launcher result bytes; deployment evidence must
still demonstrate that it enforces the attested job controls. The server and
module runtime never invoke Cargo through this package.

Build RPCs use the shared process-wide bounded admission policy; readiness stays
available while saturated. SIGTERM/Ctrl+C initiates tonic graceful shutdown,
and the Linux exact child owner bounds joined stdin/stdout/stderr and group
settlement. Cancellation requests forced cleanup; it does not certify that
a remote OCI job has stopped.

The isolation attestation is a strict, unknown-field-rejecting contract. It
includes positive PID and open-file ceilings, read-only seed, independent
writable Cargo home and private supervisor receipt controls in addition to its
resource and isolation facts. The
worker has no attestation-free constructor and reloads the deployment-owned file
through its readiness gate before every build, so a caller cannot bypass or
outlive revoked configuration evidence. It binds the exact launcher digest and
explicitly denies tenant database and general platform secret access.

The worker has no database or CAS service client. It receives immutable request
facts, materializes only the exact archive from a deployment-mounted read-only
CAS root through shared `rustok-build-source` into a create-only request/attempt
workspace, and returns a typed terminal
result; `rustok-modules` validates and persists that result against the queued
request. A scoped network materializer receives only its separate dependency source
copy; the final job source is freshly extracted from the exact CAS after
preparation. Two source copies and scoped cache share the local input byte
budget. Cargo metadata and the launcher use private HOME and target paths,
with project configuration and cache structure rechecked before launch. Only
lock-checksummed crates.io archives enter a fresh metadata home. Sparse-index
records are derived only from the verified published manifests for locked
versions; provider index data is not used. Unpacked provider sources and git data
are never copied. A cold immutable seed is reconstructed from the exact verified inputs after
metadata. The launcher initializes a separate writable Cargo home from that
seed; the worker retains its directory and checks the exact input tree and
local file versions before and after launch. OCI receipt v8 binds the initial
cache and pinned compiler plus exact stdout digest, and is read only from
a separate supervisor directory that must not be mounted into the guest. CAS,
writable workspace and default Cargo home must be disjoint.
The private attempt root stores a bounded, create-only terminal
result receipt; exact completed retries replay it rather than relaunching.
An unresolved existing attempt cannot be silently deleted or reused. The
worker opens the output directory before external tools, reads only bounded
regular single-link files by retained Linux descriptor, and passes digest-
verified component bytes to wasm-tools through stdin. Publication consumes
the exact worker-finalized descriptor object rather than reopening a
mutable diagnostic file.

Registry credential acquisition and KMS-backed Cosign execution use the shared
current-only `rustok-build-publication` boundary. The worker pins and re-hashes
both deployment executables, exact canonical repository and mandatory signing
mode. Provider inputs use a separate protected mount, not the untrusted job
environment. It does not own a second broker or signer path.

## Known Limitations / Pending Implementation

The local attempt fence and terminal receipt are not a distributed execution
ledger. The two-replica deployment, pod/volume loss, external OCI jobs,
KMS/registry effects and escaped process groups still require provider-side
idempotency, quiescence and reconciliation evidence. The worker retains
externally started workspaces even after a terminal result; deployment must
reconcile and reclaim bounded ephemeral storage without discarding an
unsettled attempt or permitting duplicate work. Linux is required; stop old
workers and reconcile their bare request-ID directories before adopting the
new attempt layout. Configure the new Cargo/rustc/wasm-tools/materializer digests,
update the launcher to OCI receipt v8, isolation attestation v2 and optional
materializer to receipt v3 coordinately; old local result scopes must be reconciled, not replayed with
new tool pins. The deployment must protect tool paths and ancestors; digest
checks are not an atomic exec-by-descriptor guarantee. Linux procfs is
required for exact file-handle reopening. The dependency materializer must mount only its own source/cache subtree,
never the final build job or attempt root. Read-only source/cache mounting,
actual immutable OCI copy/mount of the verified cold seed, independent registry publication/yank status evidence, whole-job filesystem quotas, actual remote cache freeze, process containment, gVisor/Kata/provider
execution and physical settlement remain separate deployment evidence.
Both rendered packaged-SDK components pass actual pinned WIT extraction,
canonical signature checks and the complete four-registry-archive cold cache
stage and seed verification under unchanged strict policy. Independently
packaged SDK archives match exactly and pass the actual bounded archive parser;
actual guests compile from their verified extraction, not the checkout.
Published SDK lock, full isolated worker admission and hardened deployment
remain unverified. The mounted
[platform publication fixture](../rustok-registry-validation-worker/README.md)
now executes the real worker over mTLS with a **local test-only** supervisor,
a verified unpublished SDK archive, exact worker-reconstructed cold seed,
pinned Rust/WASI tools, actual Wasmtime brokered scenario and RustSec advisory
snapshot, followed by real HTTPS OCI and Vault-backed Cosign publication.
The durable PostgreSQL owner observes a denied KMS build, then recovers a
different completed build after an intentionally lost reply without relaunching
or re-signing it. The independent registry verifier rejects a denied builder
policy and admits only after an explicit retry. This extends local full-path
evidence without proving a published SDK lock, physical gVisor/Kata isolation,
remote job quiescence, Iggy broker delivery, production IAM or transparency.

See [local documentation](./docs/README.md) and the
[control-plane plan](../../../docs/modules/module-control-plane-consolidation-plan.md).


The dispatcher and worker must be stopped/drained before this coordinated
protocol change and migration 000352. The current methods are
`ExecuteClaimedBuild` and read-only `RecoverCompleted`. The request and
response carry the same owner-issued execution fence. Recovery never reserves a
workspace or invokes any external program. An exact local terminal receipt
may settle the original claim after expiry; absence, corruption or a legacy
unbound receipt requires reconciliation, never automatic redispatch.


The current executable offline-cache profile is crates.io sparse registry only,
matching the source-authoring owner. Git and alternate registry sources may be
represented by policy, but cannot be imported without an independently
verified provider; the worker returns infrastructure uncertainty rather than
pretending they are verified. The offline materializer's receipt remains v3.


The local sparse cache is derived for already locked versions, not a substitute
for the live crates.io registry. Generated records conservatively mark every
version yanked (Cargo permits locked yanked versions) and do not assert actual
registry publication status. Unsupported dependency declaration semantics
fail closed. The local receipt scope additionally binds the signer executable digest, KMS key reference, exact target and signing mode. Prior scopes without this authority require reconciliation, never replay or automatic relaunch. A protected Linux attempt volume with O_TMPFILE, descriptor-relative linkat and file/directory sync support is required.


The exact archive-derived source tree is checked at local validation and
execution boundaries through retained directory handles, including all paths,
file bytes, empty files, directory entries and local inode/version evidence.
Persistent drift or an uncertain check refuses settlement. Both dependency
and final source copies are independently verified. Local checks cannot
certify a remote mount or a privileged writer's quiescence.
