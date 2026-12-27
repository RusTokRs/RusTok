# Module Build Worker Transport

- Date: 2026-07-16
- Amended: 2026-12-26
- Status: Accepted

## Context

`rustok-modules` already owns immutable module build requests and results, a
tenant-RLS durable queue, and transactional outbox facts. It must dispatch an
untrusted Rust source build without allowing `apps/server` or the runtime
sandbox to invoke Cargo. The worker needs a deployment-ready protocol with
authenticated readiness and no accidental in-process fallback.

## Decision

Use a dedicated `rustok-module-build-transport` support crate. It maps the
owner-owned `ModuleBuildWorker` port onto the single current tonic gRPC service
whose
bodies are canonical JSON serializations of `ModuleBuildRequest`,
`ModuleBuildExecutionFence` and `ModuleBuildResult`. `rustok-worker-transport` owns the shared mTLS listener
baseline used by both verification and build workers. Production callers use
mTLS and the same authenticated listener exposes readiness. The transport
contains no build policy, source/CAS access, database access, result
persistence, or Cargo execution.

`rustok-module-build-worker` is the separate process/OCI-job boundary. It
accepts only the immutable request and exact owner-issued fence, invokes a fixed image-owned job runner with
a cleared environment, enforces the request deadline/output cap, and returns a
validated terminal result. Before becoming ready, the worker must load a
bounded deployment-owned isolation attestation that matches the selected
runtime and digest-pinned image and records the required unprivileged,
host-isolated, resource-limited, ephemeral-job controls. This attestation is
configuration-review evidence; deployment still has to demonstrate that the
launcher enforces the corresponding OCI controls. `rustok-modules` validates
and persists that result against the queued request. Transport or worker
failure has no server-local fallback.

The shared worker transport owns one process-wide bounded admission semaphore,
not merely tonic's per-connection limit. Expensive verification and build RPCs
must acquire it with a bounded wait; readiness remains permit-free so saturation
is observable. Worker hosts use the shared SIGTERM/Ctrl+C future with tonic
graceful shutdown, and external subprocesses use bounded owned termination/exit observation.
Dropping an RPC or expiring its lease is not proof that an external job stopped.

The build worker has no attestation-free construction path. Its bounded
isolation-attestation schema rejects unknown fields, and the worker reloads the
deployment-owned file through the readiness gate before each execution. This
prevents a transport caller from bypassing startup evidence or continuing after
the mounted evidence is revoked; it still does not replace runtime deployment
proof from the gVisor/Kata job supervisor.

The source archive carries `module-artifact.json`, an author-owned descriptor
declaration without the build-derived component digest. The worker validates
and binds this declaration to the immutable request before launching author
code. After independently inspecting the fixed Component and its extracted WIT
surface, the worker inserts the verified component digest and creates the final
`module-artifact-descriptor.json` exactly once. Runner-provided final
descriptors are rejected, so untrusted build output cannot select the payload
identity that publication admits.

The control plane is the sole writer of the current deployment-mounted source
CAS. `CasArchivePublisher` strictly parses, hashes and mirrors the same opened bounded archive stream, and uses an atomic no-replace commit before the
digest-addressed object becomes visible. Existing objects are rehashed and
rescanned. The authoring owner then constructs the complete immutable build
request with owner-selected limits, dependency egress, validation profiles,
WIT, ABI, and target policy and commits it through the durable queue. The
worker receives the same CAS root as a read-only deployment mount and remains
unable to publish or mutate source objects.

The accepted release-safety target narrows and replaces that current writer
boundary atomically. `rustok-modules` preparation owns the single unversioned
`SourceObjectStore` port, authenticated owner-domain publication, globally
deduplicated create-only `source_digest` blob, separate RLS-scoped
`source_receipt_id` over owner/preparation/media-type/length/manifest,
same-request idempotency, and all-reference retention/collection authority for
platform, native, WASM, and reviewed-Rhai source
objects. `CasArchivePublisher` becomes an archive-specialized client/codec path
and loses direct CAS layout/writer authority; reviewed Rhai bounded-workspace
objects use the same owner without tar wrapping. Every repository caller and
worker mount is cut over together, with no dual writer or old-layout fallback.

`rustok-cli module build` is an owner client for this path. It requires explicit
tenant, actor, project, trace, correlation, and idempotency identity, but it
cannot select worker policy or invoke the worker, registry, or signing service.
Its local source path is packaged into a private deterministic archive and
deleted after the owner accepts or rejects the submission.

`rustok-cli module publish` is the matching owner client for release staging,
not a final publication authority. It constructs a bounded metadata bundle from
the current source descriptor plus `Cargo.toml`. The owner reloads the exact
tenant-scoped completed build, validates and stores that bundle by its own
SHA-256, creates an immutable deterministic publish request, binds the build's
source, Component, and OCI receipt identities, and queues registry validation.
The metadata-bundle digest is never compared with or substituted for the
Component payload digest or OCI manifest digest. Build-service attestation,
platform admission, marketplace approval, and final release creation remain
reserved owner operations outside the author CLI.

Production publication evidence is composed by the independent
`rustok-registry-validation-worker`, not by `apps/server`. The worker reloads the
exact completed build and current publication stage through the owner, obtains a
short-lived registry credential lease from a deployment-owned broker, fetches
and revalidates the digest-pinned OCI package, and calls the isolated trust
verifier through readiness-gated mTLS. It records the build-service attestation
and platform-admission facts only through owner operations. This keeps registry
credentials and trust roots outside the server, Alloy, MCP, AI, and module
runtime while preserving one canonical publication authority.

The verifier may serve multiple independently approved trust classes on one
authenticated listener. Deployment configuration supplies a bounded routing
table of exact canonical OCI repositories, with one complete verification
policy and independent trust cache for each disjoint route. Repository
identity selects the route before revision, signer, evidence or subprocess
checks; request revisions only confirm the selected policy. Neither rejection
nor infrastructure loss permits a different route. Active and retiring roots
share the selected repository scope and cannot mix private key-only trust with
transparency verification. This fulfills the explicit routing requirement of
the consolidation plan without a new server-side trust authority or a
caller-selected policy. The selected credential environment is deployment
owned; use separate deployed identities when provider IAM isolation is
needed.

The shared `rustok-build-publication` signer is also deployment-bound to one
exact canonical OCI repository (using Modules' same selector validation) and
one mandatory `transparency_required` or `private_key_only` mode. It rejects
foreign targets before credential acquisition or uploads, and rejects foreign
subjects before Cosign. Both signature and attestation commands use the same
explicit log-upload setting; signing failure never switches classes. A bounded
protected provider/CA mount can supply only allow-listed inputs to the fixed
signer, excluding registry credential routing, trust-policy overrides and
ambient environment. The static publisher reads its own configured mount;
Cargo and untrusted OCI jobs do not receive its contents. Provider IAM and
OS/mount isolation, and independent verifier acceptance, remain separate gates.

Rust components use the current native Rust Component Model path: pinned Cargo
builds the SDK-generated guest against `wasm32-wasip2`, and `wasm-tools`
performs post-build inspection. `cargo-component` is not a parallel or fallback
build path. This follows the current Bytecode Alliance guidance that native
Rust tooling emits WASI P2 components directly.

The SDK generator is a maintainer/release tool, not a guest dependency.
Its checked-in Rust output must be reproducibly generated from the sole WIT
source by the checksum-pinned Bytecode Alliance CLI and the pinned formatter.
This satisfies the existing deny-build-scripts policy without granting a
special case to the SDK or excluding inactive target packages from archive
verification. The guest allocator likewise uses only WASM linear memory.
Only actual cold-cache and component verification may establish the new
dependency closure; SDK release remains a separate provenance input.

The requested WIT package, version and world identify the single canonical
SDK contract and remain exact immutable request/provenance facts. A concrete
Component Model binary does not encode its original source package/world
label: the checksum-pinned `wit-parser 0.263.0` concrete-component decoder
assigns the unversioned `root:component/root` label. This derived label is
not a second supported source world. The worker accepts that one synthetic
root (or the exact canonical label when encoded), never an arbitrary alternate
identity. It parses the same canonical SDK WIT and compares the complete
decoded and binary root surfaces, including the versioned broker interface,
each function name/kind, ordered parameter names/types and result shape.
Unsupported types, resource/interface additions and ambient imports fail
closed; the request remains bound to the canonical identity. A nonzero
extractor exit remains infrastructure failure, not a semantic mismatch.
Actual decoded-component and negative-signature CI evidence are required
before claiming this local verification gate; registry/deployment admission
remains separate.

The delivery host is a separate broker consumer. It owns broker
acknowledgement and the database connection required to call the owner delivery
service; it does not execute Cargo or join the worker process. It invokes the
build worker only through a mutually authenticated client and leaves failed
deliveries unacknowledged for broker retry. The Iggy adapter consumes the
dedicated `module-build` topic through one persistent remote consumer-group
cursor and commits an offset only after the owner result persistence succeeds.
Broker topology provisioning and deployment of the delivery host remain
operational requirements.

## Consequences

- The owner protocol remains independent of tonic and worker runtime details.
- The protobuf package has no generation suffix or compatibility service; a
  contract change replaces callers and workers atomically in this initial
  implementation.
- A worker binary can be deployed and supervised independently of the server.
- Author source declares policy and bindings, while only the worker can bind
  the final descriptor to the verified executable digest.
- SDK and template releases remain independently versioned provenance inputs;
  neither duplicates the canonical WIT source.
- Verification and build workers share one mTLS listener implementation rather
  than drifting into separate TLS/limit defaults.
- The delivery host must not compete with the global outbox relay or
  acknowledge another consumer's event stream position.
- The `module-build` topic must be provisioned before the dispatcher starts;
  unexpected or malformed queue payloads remain unacknowledged and require
operator remediation rather than being silently skipped.

The same support crate also maps the owner-owned
`ModuleStaticDistributionExecutor` port onto a separate current-only
`rustok.static_distribution` service. Static-distribution queue ownership,
lease renewal, and terminal persistence remain in `rustok-modules`; the remote
service receives only an already claimed immutable work item and returns one
terminal outcome. Its client exposes only the mTLS connection constructor.
- The legacy server-local `rustok-build` executor cannot be retained as a
  fallback; its removal follows when remote dispatch and the worker deployment
  are wired.
- Build execution and OCI-job isolation remain worker-owned follow-up work;
  readiness attestation is required before deployment evidence can close that
  work.


## Execution authority and uncertain outcomes (2026-12-24)

The durable owner CAS grants a claim only from queued to running; a broker
event also matches the exact tenant, request, project and attempt. Live and
expired running claims preserve the same UUID/revision, cannot be reset or
replaced, and authorize only the current `RecoverCompleted` RPC. An exact
late receipt can settle the original claim and commit the result/event
atomically. Migration 000352 fences the old reclaim paths. Missing or invalid
evidence leaves the delivery outstanding; operator recovery requires separate
proof of provider quiescence and outcome, and is not implemented by expiry.

`ExecuteClaimedBuild` replaces the previous module-build RPC (no compatibility
fallback). Both methods validate and echo the exact execution fence. Local
receipt scope v3, OCI job receipt v6 and materializer receipt v3 bind that
fence; recovery cannot create a workspace or launch an external program.
Stop/drain old dispatchers, workers and launchers before migration and
coordinated rollout; reconcile pre-existing unbound claims separately.
This protects canonical dispatcher redelivery, not arbitrary direct RPC
replays across replicas or global provider exactly-once execution; the
deployment must independently prove external effect identity and quiescence.


## Source and scoped dependency isolation (2026-12-24)

The source archive owner verifies the exact stream used to inspect, extract
and publish, with actual byte bounds and shared path/tree rules. The worker
requires disjoint source CAS, writable workspace and default Cargo-home roots.
The network-scoped materializer receives a separate dependency source copy;
its result cannot authorize building from that copy. Only afterward does the
worker materialize the separate build source from the same verified CAS.
The duplicate source bytes are charged against the local input/cache budget.
Metadata uses a private home/target and the worker checks project configuration
and scoped cache structure again before launch. The materializer must not mount
the attempt root or final job. External mount/quiescence guarantees,
cryptographic cache-content verification and whole-job quota proof remain
deployment obligations.


## Verified offline dependency inputs (2026-12-24)

The scoped materializer and prewarmed cache are input providers, not execution
authority. The worker imports only crates.io sparse-index records and exact
lock-checksummed compressed archives into a fresh private metadata home. It
bounds archive expansion and checks each package manifest before invoking host
Cargo. Metadata identifies exact locked package versions, sources and edges.
A separate cold build home is reconstructed from the unchanged verified input
manifest, never from metadata's unpacked registry source or provider git data.
Git/custom registries need a separate independently verified importer; current
authoring already chooses crates.io and disables Git.

The pinned Cargo process receives the separately pinned absolute rustc with
an exact requested version. OCI receipt v7 binds the independently checked
rustc and initial cold-cache digests; local receipt scope v4 prevents older
unbound local-result replay. Materializer receipt v3 remains unchanged.
Drain previous deployments before coordinated worker/launcher cutover.
Real launcher/cache mount and package feature-metadata trust, remote
quiescence and complete filesystem quotas remain deployment obligations.


## Derive locked sparse index semantics (2026-12-24)

A SHA-256 checked archive does not authenticate the provider index's feature
graph. The worker now derives the required sparse-cache entries exclusively
from checksum-verified normalized crate manifests and the lock identities.
No provider index contents are imported. The local cache uses the current
Cargo encoding and index schema with normalized dependencies, features,
target/kind, alias, MSRV and links data. Unsupported or ambiguous declaration
semantics fail closed. Only the already locked versions are emitted, marked
yanked for new resolution; this does not attest the live registry state or
publication time. The existing v7 launcher digest binds the derived initial
cache tree. Local receipt scope v5 separates older provider-index results;
coordinate worker replacement and reconcile older unresolved attempts.


## Separate immutable launcher inputs and supervisor result evidence (2026-12-24)

The cold cache is an immutable seed, not a writable Cargo home. Metadata has
its own Cargo home, HOME and target; the final launcher receives a distinct
seed plus empty build HOME, CARGO_HOME and target paths. Metadata, seed and
supervisor receipts are siblings outside the final job root. It must verify the
seed and initialize a separate writable Cargo home inside the job, with no
shared writable alias. It must verify the initial writable copy against the
same digest before Cargo executes. Reserve three compressed copies and two
expanded homes; charge retained metadata scratch before staging. The worker
retains the seed directory identity and checks the complete exact tree,
including local inode/version facts, immediately before launch and after
successful launcher exit, before accepting any terminal result. A persistent
change, replacement, added file or unconfirmed check is infrastructure
uncertainty, not a source failure; the attempt remains fenced.

The supervisor receipt is distinct from guest-controlled output. The worker
creates and retains a private receipt directory; the deployment launcher may
write there, but must never expose it to the job. OCI receipt v8 also binds
the SHA-256 of the exact stdout result bytes (ASCII domain
`rustok.module.build.oci-result.v1` followed by one NUL and the raw bytes) so request-matching evidence cannot
authorize a different result. Isolation attestation v2 requires explicit
read-only seed, private writable Cargo home and private supervisor receipt
controls. These are deployment configuration facts, not remotely verified
mount or process termination. Local receipt scope v6 rejects older results;
drain previous workers and reconcile old attempts before coordinated cutover.
Materializer receipt v3 is unchanged. Actual OCI mount isolation, launcher
provider-side settlement and whole-job quotas remain deployment evidence.


## Recheck authenticated source tree at local execution boundaries (2026-12-25)

Archive SHA-256 authenticates the extracted input bytes, not subsequent
pathname reads. The shared parser must produce the precise logical tree from
that same verified archive stream, including implicit and explicit directories,
empty files, and each file's byte length and SHA-256. The worker retains an
opened source root and the local inode/version facts of the exact tree. It
checks the tree after source-dependent validation, after scoped dependency
preparation, before and after host Cargo metadata, immediately before and
after successful OCI launcher execution. A changed or unverifiable tree is
transport uncertainty and cannot produce a source denial or a replayable
terminal result. The dependency source remains separately materialized.
The local receipt scope v7 separates prior results without changing OCI v8,
attestation v2, or materializer v3 wire schemas. Drain existing workers and
reconcile older attempts before replacement. These checks do not prove
atomic snapshots or remote read-only mounts; deployment still owns protected
ancestors, read-only source mounts and physical settlement. Time and entry
limits apply to every check.


## Private terminal receipt persistence (2026-12-25)

The attempt root is retained as a worker-owned 0700 directory handle before
external execution. Reserve an unnamed 0600 inode on that filesystem before
starting a job, sync the serialized result in that inode, link that exact
inode under the fixed final name without replacement, and sync the directory.
Do not publish a mutable staging pathname. Recovery opens only the exact
single-link regular inode through the retained private root, validates
ownership, mode, byte bounds, deadline, stable inode/version and current
root/name, and syncs the existing file and directory before accepting a
matching result. Recovery does not create an attempt or run tools. A linked
receipt survived without a confirmed directory sync may be made durable by
that read-only recovery; a missing or unverifiable receipt remains unresolved.

The local scope v8 rejects earlier pathname-based receipts; OCI v8,
attestation v2 and materializer v3 are unchanged. Drain older workers and
reconcile preexisting unresolved receipts; do not rewrite them as v8.
Linux procfs plus an attempt filesystem supporting O_TMPFILE, linkat and
durable file/directory sync are deployment prerequisites. Protected ancestors,
host identity and provider-side settlement are still required; this local
record cannot establish distributed job absence.

## Retained owner settlement identity (2026-12-25)

Completion previously cleared the only execution claim identity, allowing
claim-bearing replay to compare just the result digest rather than its
original fence. Retain the exact original private claim UUID in the same
completed owner row, transfer it atomically from the running claim, and
require the exact original revision and claim on result replay. The owner
rechecks the persisted running claim before execution and the terminal outcome before publishing the completion fact.
There is no second receipt table or new execution authority.

Migration 000353 permits only exact running-to-completed claim transfer;
request identity/content and completed evidence cannot be rewritten.
PostgreSQL TRUNCATE cannot bypass the retained history. Older already
completed rows whose original UUID was lost keep their validated historical
result but cannot confirm a claim-bearing replay or claim digest. Do not
invent an identity during migration. Diagnostic inventory exposes only the
domain-separated fence digest when the owner has valid evidence, never the
claim UUID or payload. An unresolved running claim still permits read-only
recovery only. This is not proof that the physical provider job stopped;
missing remote outcomes still require independently verified reconciliation.
Drain old dispatcher writers before migrating.

## Bounded operator diagnostics (2026-12-25)

Immutable build history eventually exceeds the bounded global settlement
inventory. The diagnostic operator must still be able to inspect a known
tenant/request or traverse a bounded request-ID keyset page. Each diagnostic
query uses its own current, complete-visibility read snapshot; continuation
is not a cross-page snapshot or a settlement proof. Invalid evidence is not
presented as a completed claim. The separate transaction-bound settlement
check still rejects an inventory above its explicit budget.

The selected distribution exposes `rustok-cli module build-obligations`
through the module-local CLI adapter. It uses the typed owner read path with
a trusted maintenance database role; RLS-limited visibility is refused.
Only the request/tenant, revision, attempt and observed lifecycle timestamps,
classification and diagnostic execution fence digest are disclosed. No
request/result payload, raw claim UUID, worker credentials, execution,
broker acknowledgement or mutation is available from this command. Missing
receipt or provider quiescence still requires separate audited reconciliation;
neither an expired lease nor a diagnostic page grants replay authority.


## Fenced streaming settlement (2026-12-25)

An immutable completed ledger must not make ordinary offline rebind impossible
at the 4096-row diagnostic cap. The owner separates that diagnostic cap from
the explicit total settlement budget (1..=1,000,000 rows). Settlement scans
256-row request-ID keyset pages, including one lookahead row, under one
retained transaction-bound write fence and complete-visibility check. It
validates every request/result with the same owner decoder; incomplete,
invalid or nonterminal evidence and budget overflow still refuse settlement.
Neither independent diagnostic snapshots nor row counts suffice. The budget
is supplied in both offline operator manifests; no automatic expansion or
ledger deletion is authorized. This bounds memory independently of history
size; scanning time grows with history, so operators must reserve an offline
maintenance window. Histories above the explicit maximum still require a
future audited retention/settlement strategy.
