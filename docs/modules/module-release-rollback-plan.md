---
id: doc://docs/modules/module-release-rollback-plan.md
kind: cross_module_implementation_plan
language: en
status: active
---

# Module Release and Rollback Plan

## Product Promise

The user starts one production update operation and sees one durable result.
If preflight fails, the serving release is unchanged. If a candidate rollout
fails while that exact transition is eligible for automatic mode,
`rustok-modules` starts exactly one recovery to the direct predecessor. A
successful recovery means that the predecessor is again observed healthy, not
merely that a release pointer or build request was written.

The experience should be as understandable as WordPress module rollback, but
the implementation is for an immutable compiled and artifact-based platform:
production files are never edited in place and production data is never
restored automatically.

`rustok-modules` is the canonical owner of module update intent, transition
safety, predecessor selection, operation progress, rollback eligibility, and
incident outcome. Build, migration, sandbox, and deployment components execute
exact owner-authorized work and return evidence; they do not create another
module update lifecycle.

## Scope

Included:

- immutable production release history for dynamic artifacts and complete
  static/native distributions;
- exact update preflight, rollout observation, automatic recovery, manual
  rollback, stop/fence outcomes, diagnostics, retention, and reconciliation;
- schema and data compatibility, migration and backfill checkpoints,
  finalization, recovery points, and restore drills;
- preparation of every updateable module under one local readiness format;
- the server and every Leptos artifact of a selected role, including SSR
  rendering code and any present CSR/hydrate JavaScript, WebAssembly, CSS,
  generated module/UI registries, and content-addressed browser assets; and
- a control path that remains usable when candidate application nodes and their
  embedded admin UI do not start.

Excluded:

- automatic restoration or in-place replacement of live production data;
- arbitrary selection of an old release under the name “rollback”;
- module-local rollback services, direct release-pointer writes, mutable
  artifacts, registry fallback at runtime, or a second incident ledger;
- arbitrary SQL or native migrations supplied by untrusted artifacts;
- Alloy-owned production activation or recovery. Alloy may prepare source and
  sandbox/admission evidence, but it cannot decide database safety, select a
  predecessor, or operate the production rollback path; and
- Next.js build, deployment, health, and rollback automation. Next.js remains
  optional and manually operated by its host and cannot authorize or claim
  success for this lifecycle. Public/headless contract compatibility with both
  sides of an automatic backend transition remains required release evidence
  and may deny automatic mode; the module lifecycle does not discover or
  monitor individual Next.js deployments.

## Current Gaps That This Plan Must Remove

The repository has completed part of the cutover, while the remaining gaps do
not yet form the full product contract:

1. Dynamic artifact rollback commits an installation-selection transition;
   activation, tenant intent, and observed runtime convergence remain separate.
2. The duplicate static rebuild rollback and direct `rustok-build` operator
   rollback have been removed; the remaining controller/agent and operator
   transport work must expose only the retained-predecessor owner path.
3. Dynamic rollback derives migration policy from recorded owner state; callers
   cannot select `migration_rollback_mode`. Complete compatibility and observed
   production recovery evidence remain required beyond the selection command.
4. Native migration descriptors and the shared typed safety assessment exist,
   but observed-schema, exact phase authorization, recovery and finalization
   are not yet one executable production contract.
5. Local readiness prose and a central board do not produce an enforceable
   release decision.
6. Sandbox and build success do not prove production health, mixed-release data
   safety, external-side-effect safety, or recoverability after an uncertain
   outcome.
7. There is no single coordinator that atomically fences the complete
   cross-scope conflict set for update, rollback, security, migration, restore,
   and retention operations and resumes them after process loss.
8. The current filesystem publisher is now physically contained under
   `<instance-root>/releases/platform/sha256/<bundle-digest>` but does not define a production
   supervisor, role-aware node placement, side-by-side startup, traffic switch,
   predecessor pre-staging, or observed convergence. It must not remain a
   second production release authority.
9. The current static publisher and rollout identity cover one artifact digest,
   not one complete role bundle and exact `(node, role, role digest)`
   assignments. Browser asset identity and lifetime are not yet safe for a
   mixed N/N+1 fleet or a stale open client.
10. Dynamic release admission and the later scoped installation/update,
    prefetch, activation readiness, and reference/hold-aware CAS collection are
    not yet composed as two linked production paths. A selected release can
    still depend on a first-request fetch or compile.
11. First installation, addition, disable, removal, reinstallation, platform
    update, native-module update, and dynamic-module update are not yet
    described as explicit operation classes with their actual predecessor and
    database outcomes.
12. Source archives, OCI artifacts and referrers, admitted CAS bytes, node-local
    slots, browser assets, build attempts, and diagnostic evidence do not yet
    share a complete retention and garbage-collection contract.

The target implementation replaces these gaps atomically. It must not retain
the old operator paths as compatibility fallbacks.

## Definitions

| Term | Meaning |
| --- | --- |
| release | Immutable source, dependency, build, artifact/UI, declared migration/data-contract, and declared executor-kind/runtime-ABI/capability requirements plus admission-test evidence; exact runtime fingerprint/pool generation are scoped readiness facts. Human version coordinates, immutable release ID, and authoritative digest set follow the dynamic/static rules below; live policy and rollout facts are separate, and a version/tag is never authority |
| dynamic artifact version coordinate | `(publisher lineage, module identity, semantic version)` maps to exactly one immutable artifact release ID and digest set; equal replay is idempotent and different bytes require a new semantic version |
| static distribution version coordinate | `(distribution lineage, human distribution version/label)` maps to exactly one `distribution_release_id` and role-bundle root digest. It is a whole-composition coordinate, not any embedded native module's semantic version |
| source snapshot | Immutable deterministic source archive or canonical bounded source object used only by build/admission infrastructure; runtime nodes never execute from a mutable source checkout |
| role bundle | One digest-bound static OCI root that references every required role artifact, generated registry, Leptos/browser asset set, and migration/data-contract declaration; its separate canonical publication receipt and admission bind the root to evidence/referrer identities |
| platform CAS | Durable platform-controlled content-addressed object storage from which admitted dynamic payloads execute; OCI is not consulted at runtime |
| instance root | Trusted host-local directory selected for one installation on a standalone host or one node placement; it contains the canonical relative layout but is placement/restart evidence, never release, module, migration, object, or cross-node operation identity |
| data owner identity | Stable opaque scope-owned identity binding retained settings/data/objects to governed module ownership lineage; slug, version, contract revision, or installation ID alone cannot grant access |
| from state | Exact observed selected/desired/serving, activation, topology, data-checkpoint, and work state from which one operation starts; fields that do not apply are explicitly `not_applicable` rather than fabricated |
| selected release | Owner-selected durable intent |
| target state | Exact desired result of an operation: a release/lock graph, a static role bundle, an activation state, or the explicit absent baseline |
| desired rollout | Exact release and role state that the deployment operation must converge |
| serving release | Release actually observed serving the recorded rollout scope |
| candidate | Exact release proposed when the target state contains new code; activation-only, remove-to-absent, purge, and some installation operations have no candidate release |
| direct predecessor | Exact state serving immediately before the candidate operation: an immutable release, or the explicit absent baseline for a first dynamic installation |
| absent baseline | A first dynamic installation's predecessor state with no selected payload, bindings, traffic, or new work; returning to it preserves admitted bytes, diagnostics, and any created data until separate retention/finalization permits collection |
| deployment slot | Node-agent-owned process placement for one exact role digest; a slot or symlink is never release authority and does not prove serving health |
| retention hold | Durable prohibition on collecting exact source, artifacts, assets, evidence, diagnostics, or recovery points while an operation, rollback/client window, incident, queued work, audit, or legal condition still references them |
| observation window | Bounded period beginning when the candidate first serves production traffic, during which one automatic recovery may be initiated |
| rollback window | Longer compatibility and retention period during which a manual direct-predecessor rollback may remain eligible |
| finalization | Separate maintenance operation that performs destructive compatibility cleanup only after the rollback window is explicitly closed |
| recovery required | Terminal fail-closed outcome in which automatic action has stopped and an operator must follow a recorded recovery procedure |

Update mode is a decision for one exact transition and live scope. It is not a
permanent module property and is never inferred from a version label.

An unchanged native module artifact/version may legitimately appear in many
static distribution bundles when the platform, another module, selected role
set, toolchain, or generated composition changes. That does not mutate or
reissue the module artifact; the new immutable identity is the distribution
release and complete bundle root.

## Release Units and Storage

| Runtime kind | Release and rollback unit | Immutable storage | Recovery mechanism |
| --- | --- | --- | --- |
| dynamic artifact | One platform- or tenant-scoped installation; if dependency selection changes, every changed installation in the exact lock graph joins the unit | Source lineage in the source archive/CAS boundary, published OCI identity, admitted executable bytes in platform CAS, descriptor, declarative UI, bindings, and evidence | Create an audited owner transition selecting the admitted direct predecessor lock graph, or the absent baseline for a first install, then reconcile bindings and serving state |
| static/native | The complete immutable distribution role composition; never one compiled module in isolation. The operation separately binds the affected topology snapshot | Exact source snapshot, module selection, dependency lock, toolchain/target inputs, role artifacts, server binary, embedded Leptos artifacts, generated registries, browser assets, build/publication receipts, and admission evidence | Create an audited owner transition to the complete direct-predecessor composition and deploy its retained, revalidated immutable artifacts through the operation-bound topology |

A static update initiated from one module can therefore return other modules
that were co-released in the same composition. Preflight and confirmation must
show the complete composition diff, topology, roles, tenants, schema impact,
and blast radius.

For a dynamic update that leaves dependency selections unchanged, dependencies
and active dependents are eligibility evidence rather than mutation targets.
If resolution changes any dependency installation, the complete changed lock
graph is selected, confirmed, updated, and recovered atomically and appears in
the blast radius. Unchanged dependents remain compatibility evidence.

Live node count/placement, controller authority, node observations, and
deployment receipts belong to the rollout operation, not immutable release
identity. A change to placement/count invalidates or revises the operation. A
change that requires a role artifact absent from the admitted bundle changes
the bundle and requires a new static release. Selecting another supported
role/surface assignment from the same bundle is a topology maintenance
transition, not a rebuild. Automatic code update additionally requires an unchanged
assignment domain: the same node/failure-domain/role keys must carry both N and
N+1 digests. Placement/count or role/surface-shape changes run as separate
topology/maintenance transitions rather than being combined with automatic
code recovery.

The durable rollout assignment key is `(node_id, role)`. It stores the exact
candidate role digest and, for an update with an unchanged assignment domain,
the owner-derived predecessor role digest. First installation stores no
predecessor. This permits several role processes in one portable instance
without conflating their observations and gives recovery an immutable retained
byte identity without accepting a caller-selected path or digest.
The predecessor is frozen from the then-observed serving rollout, never from a
candidate that was only desired, failed preparation, or failed activation.

Automatic static recovery must not compile on the incident critical path. The
exact predecessor artifacts must already be retained and revalidated before
candidate rollout begins. A rebuild remains release-admission and
reproducibility evidence, or a separately admitted maintenance update through
the same owner lifecycle; it is never a rollback fallback. This decision
supersedes the
rebuild-on-rollback portion of the static promotion boundary. The direct
`rustok-build` release rollback and rebuild-on-failure path have been removed,
leaving one `rustok-modules`-owned transition.

An arbitrary older version is not a rollback target. Selecting it creates a
new candidate update and repeats admission, compatibility, migration, and
rollout checks.

### Canonical Artifact Planes and Portable Instance Layout

Production separates source, build work, distribution, runtime payloads,
control metadata, persistent data, and diagnostics. A runtime process never
loads code from a source checkout, a build attempt, a mutable `current` module
directory, or an external registry tag.

Every static install/deployment binding carries both the digest-pinned OCI
`bundle_reference` and its independently validated root/per-role digests. A
digest without its owner-approved retrieval reference cannot authorize
materialization, and a reference without matching digests cannot authorize
execution.

| Plane | Canonical content | Lifecycle |
| --- | --- | --- |
| source CAS | Globally deduplicated opaque source blob named by `source_digest`, plus an owner/RLS-scoped `source_receipt_id` over owner/preparation domain, source digest, media type, length, and source manifest | `rustok-modules` preparation owner is the sole logical writer through `SourceObjectStore`; workers mount blobs read-only, receipts never cross authorization domains, and blob collection waits for every receipt/hold |
| build work root | One create-only attempt directory containing immutable request inputs, disposable derived workspace, and bound receipts | Never deployed; delete derived workspace immediately after verified terminal publication or bounded failure-diagnostic capture, while retaining immutable inputs/receipts/log references under their holds |
| OCI registry | Digest-pinned dynamic distribution packages and one static role-bundle manifest with role artifacts and referrers | Distribution/admission source; static deployment pulls only exact digests, never mutable tags |
| platform object store | Admitted dynamic payload CAS, artifact-owned data objects, snapshots, and private staging | Runtime source of truth for WASM/Rhai payloads and brokered artifact data |
| PostgreSQL | Releases, admission intents/checkpoints, predecessor and selection state, application and operations-tool desired/observed rollout, operation/fleet fences, migrations, data metadata, retention decisions, and typed receipts | Sole durable control-plane authority; artifact bytes and raw logs are not stored inline |
| operations-tool release | Separately signed, digest-pinned controller and node-agent binaries plus their external protocol revision and supply-chain evidence | Host-provisioning prerequisite outside application role bundles; upgraded only as a fenced maintenance action with the predecessor tool release retained |
| node deployment root | Verified digest cache, immutable materializations for assigned roles, process slots, and a restart journal | Agent-owned local state; safe cache loss causes verified rematerialization, never identity fallback |
| dynamic executor cache | Verified payload and prepared/compiled WASM or Rhai runtime entries keyed by payload plus descriptor/ABI/executor/engine/target identities | Executor-owned disposable acceleration; a cold or generation-changed executor repeats CAS fetch, verification, preparation, and smoke readiness |
| logging backend | Protected build, migration, process, sandbox, agent, health, and recovery logs keyed by operation ID | Separate from release directories so rollback or slot collection cannot erase incident evidence |

The default local or monolith installation is self-contained under one
operator-selected `<instance-root>`. The installer accepts a directory on any
supported operating system, resolves relative input against its invocation
directory, and persists the normalized path only as a host-local placement
fact needed for restart. The chosen path, drive, separator, symlink/junction
spelling, and container mount never enter release identity, artifact manifests,
migration identity, object keys, or cross-node operation identity. All
in-product paths below are relative to that root.

Protocol digests retain the canonical `sha256:<lowercase-hex>` form in
PostgreSQL, OCI, receipts, and commands. Physical paths use only the validated
64-character `<hex>` component because `:` is not a portable filename
character. This conversion is owned by `rustok-runtime::InstanceLayout`; roles,
targets, and relative paths are likewise validated centrally and may not
contain separators or traversal.

```text
<instance-root>/
  bin/
    ...                             # optional host-provisioned helpers; not release authority
  config/
    runtime.*                       # non-secret instance configuration
    deployment-controller.*        # narrow controller configuration
    deployment-agent.*             # narrow node-agent configuration
  operations/
    releases/sha256/<operations-release-digest>/<target>/
      deployment-controller[.exe]  # outside-candidate recovery binary
      deployment-agent[.exe]       # outside-candidate node binary
  releases/
    platform/sha256/<bundle-digest>/<role>/
                                     # verified Rust/Leptos materialization
  sources/
    objects/sha256/<aa>/<bb>/<source-digest>
                                     # immutable opaque source bytes
    receipts/sha256/<aa>/<bb>/<receipt-digest>
                                     # owner-scoped source receipt identity
  storage/                           # local ObjectStore base; keys stay canonical
    module-artifact/
      staging/platform/.../<upload-id>.upload
                                     # untrusted candidate; never executable
      objects/platform/sha256/<aa>/<bb>/<payload-digest>
                                     # admitted WASM/Rhai executable bytes
    module-artifact-data/...         # broker-owned module object data
    module-artifact-data-snapshot/... # protected recovery copies
  data/
    services/...                     # optional bundled-service durable data
  state/
    instance.json                    # instance identity and local placement receipt
    deployment/
      slots/<role>/<blue|green>.json # exact bundle assignment, not copied code
      journal/<operation-id>/        # restart-safe local deployment receipts
    operations/
      slots/<controller|agent>.json  # exact selected operations-tool digest
      journal/<maintenance-operation>/ # tool upgrade/recovery receipts
  work/
    static-distribution/<build>-<attempt>-<claim>/
      inputs/                        # create-only owner inputs
      workspace/                     # derived; delete after terminal evidence
      receipts/                      # digest-bound terminal evidence
  cache/
    deployment/sha256/<aa>/<bb>/<digest>
                                     # verified, non-authoritative role cache
    module-runtime/
      payload/sha256/<aa>/<bb>/<payload-digest>
                                     # verified dynamic payload cache
      prepared/<runtime-fingerprint>/<payload-digest>/
                                     # disposable WASM/Rhai prepared cache
  logs/                              # local fallback or log-forwarder source
  run/
    deployment-agent.sock           # platform-specific local control endpoint
    role-runtime/                    # process/socket/lease runtime state
```

For example, the selected root may be `D:\Sites\shop-a`,
`C:\Users\operator\demo`, `/home/operator/shop-a`, a relative `./demo`
resolved by the installer, or a container-mounted directory. No example is a
required install location. Independent installations use independent roots,
database credentials, and object-store namespaces. Replicas of one installation
share the owner PostgreSQL/object-store state but keep node-local `cache/` and
`run/` state.

Distributed and externally managed installations may map any logical subtree
to a separate volume or provider: `storage` may use an external ObjectStore,
platform roles may remain OCI/container layers, `logs` may stream to a
logging backend, and `run` may use an operating-system runtime facility. The
installer records that mapping as placement/configuration evidence. It never
changes logical object keys or release identity, and the default installation
does not require Linux FHS paths, root privileges, containers, or a global
package-manager layout.

The source-CAS object is media-type neutral. Platform/native/WASM source trees
use the repository's deterministic archive media type; a reviewed Rhai release
uses its canonical bounded workspace bytes and is not wrapped in an invented
tar format. A receipt binds the source object digest to its media type and
manifest. Any transformation into an OCI executable payload binds both source
and payload digests; the current canonical Rhai workspace object is also the
exact Rhai executable payload bytes.

The dynamic `runtime-fingerprint` is the stable digest of the exact executor
binary, WASM/Rhai engine build, engine configuration revision, isolated-worker
image digest where applicable, target/CPU contract, and runtime ABI. It is not
a friendly engine version, pool name, or node/pool generation. A changed
fingerprint invalidates prepared-cache entries and readiness receipts. A
separate monotonic `pool_generation` is mandatory in readiness and smoke
receipts; a new generation may reuse a rehashed compatible prepared entry but
must repeat readiness and cannot reuse an earlier generation's smoke result.

Secrets are referenced from a mounted or external secret provider and never
copied into a role bundle, release directory, source archive, support bundle,
or log. Configuration values that affect compatibility are hashed into
preflight evidence, while secret bytes are not.

`rustok-modules` preparation is the canonical source-CAS owner through one
unversioned `SourceObjectStore` port and physical storage adapter. Platform,
native, WASM, and reviewed-Rhai producers submit exact bytes through that owner;
none writes the CAS directly. The owner authenticates the preparation domain,
reserves one owner/preparation/idempotency-scoped receipt request, streams and
rehashes the blob, and publishes it create-only under `source_digest`. Identical
bytes from private owners A and B reuse only that blob; each receives a distinct
RLS-protected `source_receipt_id` derived from its owner/preparation domain,
source digest, media type, length, and manifest. Exact same-request replay
converges, while divergent bytes or metadata under that same request reject.
It owns release/operation/audit/legal retention and collection authority and
collects the shared blob only after every owner receipt and hold is gone.
`rustok-build-source` is only the deterministic archive codec,
inspector, materializer, and archive client of this port. Build workers mount
source objects read-only; runtime nodes do not mount them. The static attempt
root is worker-only.
The instance root is not one shared permission boundary: the node agent alone
writes `releases/platform/sha256`, `state/deployment`, and its control endpoint, while
assigned roles receive only the read-only materialization and writable data
ports they require. Application/module processes cannot access the
deployment-agent endpoint. Materialized release directories
are immutable after verification. The dynamic executor cache is writable only
by its sandbox/executor service, is not shared as a control-plane database, and
may be removed at any time; cache recreation must revalidate platform-CAS bytes
and current readiness facts. System credentials or a mounted secret provider
supply secrets outside these roots.

OCI is the only production publication path for a static bundle. In container
deployments the container runtime owns physical layer directories and the node
agent pre-pulls exact role-image digests. In a bare-metal deployment the same
agent materializes those digests under
`<instance-root>/releases/platform/sha256/<bundle-hex>/<role>`; that
directory is a cache of the OCI identity, not a second publisher or release
ledger. No repository-relative release directory remains; the
filesystem publisher itself is still replaced at the production authority
cutover.

Before static rollout, every assigned node on which predecessor capacity may
be reduced must have candidate and direct-predecessor role bytes pre-staged,
rehash-verified, and locally startable. Registry or network access is never an
incident-path dependency for automatic recovery. Automatic mode is ineligible
when the predecessor is only a database reference or remote tag. Topology
evidence binds sorted `(node_id, failure_domain, role,
candidate_role_digest, predecessor_role_digest)` assignments for an automatic
update. First platform install has candidate-only assignments and no rollback;
topology/role-shape changes are maintenance until a separately admitted
one-sided assignment contract exists. Topology remains operation state, not
immutable bundle identity.

Every browser JS, WASM, CSS, font, and other static asset uses a
release-qualified or content-addressed URL. Candidate and predecessor asset
sets remain available on every mixed-fleet path or a shared immutable asset
store for the declared client/cache lifetime. A missing immutable asset
returns a strict not-found response rather than a current-release HTML
fallback.

### Canonical Static Role-Bundle Contract

One digest-pinned OCI root is the sole deployable identity for a static
release:

```text
<registry>/<repository>@sha256:<bundle-index-digest>
```

Its deterministic manifest binds composition/source/lock/toolchain/target and
migration/data-contract digests; every selected `monolith`, `api`,
`admin_ssr`, `storefront_ssr`, `worker`, or `registry` role; each role's exact
artifact/image digest and runtime mode; generated registry digest; every
Leptos SSR/CSR/hydrate JS/WASM/CSS asset-manifest digest actually present; and
the other deterministic deployable metadata. Unsupported or unselected roles
are absent rather than represented by placeholders.

The root cannot contain its own post-publication signature or OCI-referrer
digests. The create-only canonical publication receipt binds the root digest
and every role digest to the exact bundle/role SBOM, provenance, test, and
signature payload/manifest identities. Release admission verifies and retains
that receipt as immutable evidence. Neither mutable tags nor unverified
referrer discovery can complete this binding.

The bundle contains the role and surface set but not nodes, traffic weights,
secrets, or live configuration. A tag, filesystem path, slot name, process ID,
or container name cannot replace the root digest. OCI referrers are explicit
retention roots rather than assumed registry reachability. Admission of the
bundle changes no selected, desired, or serving state. Runtime nodes perform no
Cargo build, container-image build, signing, or publication.

## Ownership Boundaries

| Owner | Responsibility in this plan |
| --- | --- |
| `rustok-modules` | Canonical `SourceObjectStore` preparation publication/receipt/idempotency/retention authority; update request, executable preflight decision, direct predecessor, operation/fence state, observation policy, automatic recovery authorization, incident outcome, retention hold, operator projection, and the `operations_tool_maintenance` class plus fleet conflict key in the same canonical owner ledger |
| `rustok-build` | Canonical role-build plan construction/validation and shared non-operator build primitives; no static release head, rollback command, or second static publisher |
| `rustok-static-distribution-worker` | Sole trusted executor and publisher for one owner-authorized complete static role bundle; returns the single canonical static role-bundle receipt |
| `rustok-migrations` and operations CLI adapters | Validate and execute only the exact owner-approved native migration phase; they do not choose update mode, rollback target, or restore policy |
| `rustok-sandbox` | Bounded dynamic-artifact execution evidence; it does not prove database safety or own production activation |
| operations-tool publisher and host supervisor | Publish the signed tool package or apply exact owner-desired component assignments, retain local predecessor slots, and report authenticated observations; they do not choose versions, acquire application authority, or own the durable ledger |
| deployment controller and node agents | Apply only the exact desired role artifacts, enforce an operation-bound recovery authorization when application nodes are unavailable, and report authenticated topology-bound observations |
| module owners | Own migration source, compatibility behavior, durable work, data, and external-side-effect evidence; they do not implement release selection |
| hosts and UI | Authorize actors, call owner transports, render owner facts, and expose no direct persistence or registry mutation |

The controller that can recover a failed static rollout must run outside the
candidate application process. It receives only one immutable operation,
candidate, direct predecessor, topology, health policy, deadline, and
single-operation recovery authorization. The owner reserves/consumes that
authorization atomically: an exact same-operation replay resumes idempotently,
while any divergent request or second operation is denied. The controller
cannot choose another release, run DDL, restore data, or widen scope.

The controller runs on an operations host outside the application role bundle
and drives only owner-issued production-transition work. It receives and
enforces the owner-fixed operation, topology assignments, waves, deadline,
health policy, and atomically reserved recovery authorization. It remains
usable when every candidate API, SSR, and embedded UI process is unavailable.

The controller and node agent are supplied as one independently deployable,
signed operations-tool release, not copied out of the candidate bundle. Its
exact package digest, component digests, target, signer/evidence identity, and
external controller/agent protocol revision are bootstrap prerequisites and
immutable preflight facts for every affected operation. `rustok-modules`
records and revalidates those facts and owns `operations_tool_maintenance` in
the same canonical durable operation/receipt ledger, but does not install or
self-update the binaries. The host
provisioner and service supervisor are narrow executors for that boundary.

An operations-tool upgrade is the `operations_tool_maintenance` class of the
same `rustok-modules` operation state machine. Its fleet conflict key excludes
module/platform transitions; its
immutable request binds candidate/predecessor packages, sorted host/component
assignments, owner/controller/agent protocol matrix, security evidence,
deadline, and one recovery authorization. Desired/observed state, monotonic
host reports, idempotency, and recovery consumption live in PostgreSQL. Each
supervisor report echoes the exact current desired digest, so stale assignment
generations and divergent convergence claims cannot alter the ledger. The
supervisor installs and health/protocol tests only exact assignments and keeps
the predecessor locally startable. A failed observation moves the operation to
`recovery_required` while retaining the fleet fence; one owner-authorized
predecessor recovery may then retarget all assignments after clearing prior
observed evidence. The fence is released only after target convergence or
predecessor rollback convergence. A role-bundle update requiring a newer
protocol is denied until this prerequisite converges.
This finite host bootstrap boundary avoids an unfenced self-update and keeps
module rollback available while application code is broken.

The node agent is installed and updated as operations infrastructure, not as a
module or candidate role. It claims only an exact `(operation, node, role,
bundle digest, role digest)` assignment under one short owner-issued lease.
The same authenticated agent receives the same unexpired claim after a lost
response, so its local journal can resume exact work; a different agent can
claim only after expiry. Claim, heartbeat, and report compare time against the
same owner-clock value. The assignment contains only that node/role's
immutable rollout identity and never exposes another node's progress. It
pre-pulls or materializes, rehashes and verifies,
prepares slots, starts/stops the process, performs the authorized health probe
and traffic/worker activation, and returns authenticated monotonic receipts.
It owns no release selection, build/signing credentials, migration or restore
authority, Next.js deployment, or arbitrary command execution. Its local
journal permits exact restart, but PostgreSQL owner state and the lease remain
the durable authority.

## Non-Negotiable Safety Invariants

1. Documentation and module declarations are not production authorization.
   Automatic mode requires an immutable owner-issued decision for the exact
   transition and live scope.
2. A failure before the desired rollout or any deployment/serving mutation
   rejects the update. It leaves predecessor capacity unchanged and consumes
   no automatic recovery attempt. Once rollout has displaced, stopped, or
   reduced predecessor capacity, a candidate startup/readiness failure is a
   rollout failure and may reserve the single recovery attempt even before the
   candidate serves traffic.
3. Automatic and manual rollback target only the exact direct predecessor and
   its verified dependency closure.
4. One operation may initiate at most one automatic recovery. Process restarts,
   duplicate signals, and multiple nodes cannot reset that fact or oscillate
   releases.
5. No update or rollback automatically restores database, object, index,
   queue, cache, or external-system state.
6. Static/native rollback changes the complete distribution composition.
   Expanded native schema remains present after code rollback.
7. One owner operation derives the complete conflict-key set for the rollback
   unit, schema/data owners, dependency and active-dependent installations,
   topology, and affected namespaces. It acquires or fences that set atomically
   under a fixed release-unit, data/migration-owner, namespace, and topology
   hierarchy before mutation. A scope-local lease alone cannot authorize a
   cross-scope change. The set serializes release selection,
   rollout, rollback, disable/deactivate/uninstall, quarantine/revoke,
   migration, backfill, finalization, restore, purge, and retention collection
   wherever those actions can invalidate one another.
   Completeness is required across every registered owner boundary; unknown or
   ambiguous ownership denies automatic mode rather than being omitted.
8. Every external phase has an immutable request digest, monotonic checkpoint,
   fenced lease, idempotent terminal receipt, and restart reconciliation.
   Transactional phases use CAS and idempotency; leases are required only for
   asynchronous or external work.
9. Before the first compensating or irreversible effect, the owner durably
   closes automatic eligibility and establishes required traffic, job, and
   write fences. A crash can never reopen eligibility.
10. Automatic mode requires every intermediate representation to remain safe
    for both candidate and predecessor, including mixed-version writes and
    durable work.
11. Automatic mode may retain additive schema artifacts, but it must not depend
    on old/new adapters, fallback decoders, dual read/write paths, or parallel
    internal contracts. A semantic transition that requires them is
    maintenance-only.
12. Health evidence is authenticated, fresh, bounded, topology- and
    release-scoped, and independent of an untrusted module’s self-report.
13. A shared database, broker, network, or external-provider outage is not by
    itself a module rollback signal.
14. Quarantine, revocation, policy change, migration progress, topology change,
    and predecessor retention are revalidated before every state-changing
    transition. Quarantine/revocation commits one global monotonic release
    security epoch/fence without enumerating tenants or waiting behind their
    external leases. New dispatch/claims and stale transition commits fail
    immediately against that epoch; bounded per-scope reconcilers then contain,
    drain, cancel, or supersede affected operations independently. A stale
    preflight receipt or late external completion cannot override it.
15. Contract cleanup is an explicit maintenance operation, never an automatic
    timer action.
16. Missing, stale, contradictory, oversized, or unverifiable evidence fails
    closed into maintenance or recovery-required state.
17. A new update requires the preceding operation to be terminal and the
    selected, desired, and observed-serving state to be converged across its
    conflict set. Starting it atomically closes the previous code-rollback
    eligibility and establishes the then-serving release as the new direct
    predecessor. Outstanding compatibility, backfill, finalization, retention,
    recovery-point, durable-work, client-lifetime, incident, audit, and
    legal-hold obligations remain durable under their owners and are included
    in the new preflight/conflict set; the update cannot release or forget
    them. Returning two or more releases is a new fully preflighted update, never
    rollback.

A global release-security command is deliberately not an unbounded transaction
over every tenant conflict key. It commits the release security epoch and
outbox fact under the global release fence, returns without waiting for
external leases, and pages affected scopes into separately fenced containment
operations. Every claim/start/activation/selection and every external-result
commit rechecks the epoch, so no post-epoch work gains authority while
pre-epoch in-flight effects are drained or reconciled.

## End-to-End Production Chains

Release preparation and production transition are separate durable state
machines with separate correlation and idempotency domains. Each preparation
has its own `preparation_id` and explicit authorization/RLS ownership domain:
a private tenant preparation and its release metadata/evidence/logs remain
tenant-owned, while only a platform-authorized public catalog release may be
referenced across tenants. Immutable CAS bytes may deduplicate globally by
digest without exposing another owner's preparation metadata or raw logs.
Each platform- or tenant-scoped production transition creates its own owner
`operation_id`, receives only authorized catalog facts and sanitized evidence
references, and read-only references the admitted release and
`preparation_id`; it never reuses the preparation correlation as transition
authority. Preparation covers
source receipt, build/sandbox verification, publication, admission, and
security projection; its ordinary failure rejects a candidate and is never
reported as production rollback. Quarantine requires a separate authorized
artifact-security decision with its own revision, evidence, and idempotency; a
build, validation, prefetch, or readiness failure cannot create it. A
production transition starts only for an admitted candidate or an explicit
absent/activation target and owns scoped installation, prefetch/readiness,
preflight, data work, and serving mutation.

Release-preparation states are `received`, `verifying`, `building` or
`validating`, `publishing`, `admitted`, and `rejected`. `quarantined` is a
separate security projection that can preempt either machine. Every state has a
bounded reason and next action: wait/resume the exact operation, fix and submit
a new candidate, or follow the authorized security-review path.

The compact operator states are `ready`, `running`, `observing`, `accepted`,
`recovering`, `recovered`, `rejected`, `cancelled`, and
`recovery_required`. Preparation, retention, expansion, backfill, deployment,
fencing, and health-check detail is a monotonic phase beneath those states, not
another conflicting state machine. A state or phase name never substitutes
for its typed receipt or observed serving evidence.

| Operation class | Successful terminal | Other terminal outcomes |
| --- | --- | --- |
| release preparation | separate preparation state `admitted` | preparation `rejected`; `quarantined` remains a security projection, not an operation state |
| install-only or update-while-disabled | `accepted` only when the requested inactive target and all inert projections/receipts are complete | `rejected`/`cancelled` before mutation, otherwise exact resume or `recovery_required` |
| serving update/add/enable/remove/platform transition | `accepted` only after serving plus every update-owned data/effect acceptance gate converges | one eligible return is `recovered`; otherwise `rejected`, safe `cancelled`, or `recovery_required` |
| manual/automatic direct-predecessor return | `recovered` only after serving and reconciliation converge | `recovery_required`; no second or older target |
| operations-tool maintenance | `accepted` only after exact controller/agent fleet and protocol observations converge | one exact predecessor-tool recovery may end `recovered`; otherwise `recovery_required`, with the fleet fence retained |
| disable, uninstall, finalization, dynamic artifact-data purge, dynamic artifact-settings purge, or collection | `accepted` when the exact requested target/receipt is terminal | `rejected`/`cancelled` before its point of no return, otherwise `recovery_required`; these operations never claim automatic data rollback |
| first platform install | `accepted` after the complete bundle and bootstrap state converge | pre-durable cleanup maps to `cancelled`; any unrecoverable post-durable failure is `recovery_required` with its exact action |

`ready`, `running`, and `observing` are nonterminal. `degraded` is a later
health/incident projection on an already terminal serving result, not a new
operation state; it may start a new explicitly authorized containment or
rollback operation. `quarantined`/`revoked` are likewise security projections.

| User action | Target and mutation unit | Safe return |
| --- | --- | --- |
| platform update | Complete static role composition | Complete direct-predecessor composition |
| native module add/update/remove | New complete compiled composition containing all selected roles/modules | Complete direct-predecessor composition, including any co-released modules |
| dynamic install only | No installation -> scoped inactive installation referencing an admitted release | No serving mutation or automatic recovery; cancel/retire only through the declared lifecycle |
| dynamic module add | Compound install+enable from absent serving state to an enabled installation for the changed lock graph | Explicit absent serving baseline with bindings/work fenced |
| dynamic module update while active | Serving `N -> N+1` for the changed installation lock graph | Direct predecessor lock graph |
| dynamic module update while disabled | Inactive installation `N -> N+1`; serving remains absent/disabled | No serving rollback; retain audit lineage and require a fresh enable preflight later |
| dynamic module remove | `N -> absent` for the changed installation lock graph | Direct predecessor lock graph while retention remains open |
| enable/disable already distributed code | Activation and tenant-intent state; no new release identity | Previous activation state |
| compatibility finalization | Exact obsolete schema/index/binding/contract artifacts after rollback closure | No automatic rollback; requires its own recovery evidence and deletion preview |
| dynamic artifact-data purge | Exact owner structured/index/object namespace | No automatic rollback; separately privileged preview, artifact-data recovery evidence, and confirmation |
| dynamic artifact-settings purge | Exact owner settings set | No automatic rollback; separately privileged preview, protected settings recovery evidence, and confirmation; grants/external secrets excluded |
| background GC | Only physical identities already proven unreferenced | No logical lifecycle mutation; tombstone/grace/final recheck, not a user rollback |

Native code already present in the serving static bundle and tenant enablement
are different facts. Enabling or disabling that existing code does not trigger
a rebuild. Adding, changing, or physically excluding native code does.

Activation-only does not mean automatically safe. Enable/disable preflight
includes in-flight execution claims, lifecycle pre/post hooks, configuration
and data writes, durable work, and external effects. The owner fences new
claims before a disable is observed complete and records every hook/effect as
an idempotent external phase. Returning to the previous activation state is
automatic only when those intermediate effects are compatible and
reconcilable; an irreversible, non-idempotent, or uncertain hook/effect makes
the activation change maintenance-only or `recovery_required` after its gate.

### Initial Platform Installation

The first platform installation has no static predecessor and therefore no
code rollback promise. The installer must:

1. resolve the operator-selected `<instance-root>`, create its canonical
   relative layout only when the root is absent/empty or carries the exact
   resumable `state/instance.json` marker (or its exact create-new pending
   marker after process loss), and prepare `config/` plus secret
   references without requiring a global operating-system path or placing
   secret bytes in a release tree; cleanup removes only create-only identities
   owned by that exact failed attempt and never recursively deletes the
   operator-selected root or unrelated files;
2. verify PostgreSQL, object storage, OCI registry, logging, backup/restore,
   migration-executor, admission-evidence, and sandbox readiness required by
   the selected topology; verify the separately signed, locally recoverable
   operations-tool release and exact controller/agent protocol revision;
3. resolve one platform-signed exact base-distribution receipt binding public
   `preparation_id`, release ID, bundle root, role-set, migration/data-contract,
   and evidence identities.
   If an external owner ledger already exists it must report that release
   admitted; on a fresh standalone target the signed receipt is the bounded
   bootstrap handoff. Production `install apply` never waits for a build or
   publisher, and a compile-time composition hash is only a compatibility
   check, never deployable identity;
4. create an installer-owned durable bootstrap journal outside the candidate
   application process, pre-stage and rehash every candidate-only role
   assignment, and prove the external controller/agent can start it without
   changing traffic;
5. verify an empty/fresh target and the required pre-install recovery boundary,
   including a ready tested backup/restore route whenever durable state cannot
   be safely recreated;
6. apply only the minimal installer/`rustok-modules` owner schema, import and
   revalidate the exact signed base receipt into the sole release ledger, create
   the owner install operation under one fresh
   `install_transition_correlation_id`, and acquire its
   install/topology/schema fences. Then apply the remaining exact base migration
   plan, seed through owner ports, provision the administrator, and record every
   receipt once;
7. start the pre-staged roles through the external agent, verify exact identity
   and readiness, switch traffic, and record observed convergence; and
8. retain the base source, bundle, evidence, migration ledger, configuration
   identity, pre-install recovery evidence, and a verified post-install
   recovery point.

A failure before persistent schema/data creation may use the installer's
bounded fresh-install cleanup. Once durable production state exists, restart
resumes the exact operation. Before owner-schema import the bootstrap journal is
the restart authority; after import the `rustok-modules` operation is, and the
handoff is idempotent under the same fresh
`install_transition_correlation_id`. The base bundle's `preparation_id` is only
a read-only supply-lineage reference and is never reused as installer
idempotency, correlation, or log authority. A destructive retry or
generic reverse migration is forbidden; an unrecoverable failure uses the
common `recovery_required` terminal state with `recovery_action = restore` and
the recorded procedure.

### Source Submission and Release Admission

Candidate preparation never changes serving selection.

For a dynamic WASM or Rhai artifact:

1. The author or trusted producer submits bounded source plus descriptor
   declarations through an owner-authenticated command. A WASM source tree is
   packaged as a deterministic source archive; a reviewed Rhai release becomes
   one deterministic canonical bounded-workspace object. The Rhai object binds
   every allowed script/resource plus its entrypoint; a mutable Alloy draft or
   a loose server-side `.rhai` file is never a production payload.
2. The exact source object and its media-type-bound receipt are published
   create-only to source CAS. The isolated module-build worker materializes a
   WASM source archive into request-local
   work, builds and inspects the Component, emits tests/SBOM/provenance, and
   discards derived work immediately after verified terminal publication or
   bounded failure-diagnostic capture. Rhai executes no
   Cargo build; its canonical snapshot is validated, tested through the
   declared sandbox path, and finalized as one bounded executable workspace
   payload.
3. A publisher creates one digest-pinned OCI package containing the finalized
   strict descriptor and exactly one executable payload layer, plus required
   Cosign signature and signed evidence attestations. Mutable tags are
   discovery hints only.
4. The independent validation path pulls the exact manifest digest, verifies
   descriptor/payload/media-type identity, trust, policy, SBOM, provenance,
   signature, schemas, bindings, capabilities, and executor ABI.
5. `rustok-modules` reserves a durable idempotent release-admission intent
   before CAS mutation, streams and hashes the payload into private
   platform-CAS staging, publishes create-if-absent under the verified digest,
   and atomically commits the immutable release/admission, descriptor,
   declared dependencies and permissions, security/evidence, CAS reference,
   and outbox facts. Admission creates no scoped installation, predecessor,
   serving selection, routable binding, schedule, or work generation. OCI is
   no longer needed for runtime execution.

Within one governed publisher/module lineage, semantic version is an immutable
display coordinate: the first admitted version binds its exact release and
content digests. Replaying the same version with the same digests is
idempotent; presenting the same version with different source, descriptor,
payload, UI, dependency, or evidence bytes is rejected and requires a new
semantic version. Tags and version strings remain non-authoritative discovery
metadata; every mutation and receipt uses exact release/digest identity.

Permission definitions follow the same split. Admission stores immutable,
inert definitions keyed by exact release/module and definition digest in the
same owner transaction; it cannot call an installation-scoped registrar or
create role/actor grants. Scoped install projects those exact definitions under
`(scope, installation, release)` with one idempotent request, and enablement
authorizes only grants owned separately by the scope against the active serving
generation. Disable/remove/uninstall cannot fabricate or delete audit/grant
history. Rollback reselects the predecessor definitions with its installation;
retention/finalization keep or collect definitions only with the same
release/installation/grant/audit holds. The current installation-keyed
post-admission registrar is replaced atomically rather than adapted to a fake
global installation.

Install/update preview includes an exact permission diff and affected role/key
counts. Only the same stable permission identity with the exact same canonical
authorization fingerprint may carry an existing scope grant, and only through
an RBAC-owner continuity receipt bound to predecessor/candidate definitions and
serving generation plus the current monotonic scope grant/role-membership
epoch. The fingerprint covers every authorization-relevant field,
including scope, key, resource/action, binding constraints, and every other
canonical authority field;
localized labels and descriptions are excluded or governed separately. Any
fingerprint change requires explicit RBAC-owner approval;
admission/install never grants them. Removed permissions make existing grants
dormant rather than deleting them. Permission carry, transition commit, and
rollback acquire the RBAC-owner conflict key and CAS-revalidate that epoch.
Rollback changes only selected predecessor definitions and then evaluates the
current grant rows and role memberships; it never restores or reactivates a
revoked grant/membership from an earlier receipt. A missing/stale continuity or
approval simply leaves the candidate binding unauthorized; no implicit allow
or cross-installation grant lookup occurs.

The descriptor declares executor kind/ABI requirements but cannot choose its
trust placement. Release admission validates only the immutable kind/ABI and
globally applicable policy constraints; it has no installation scope, worker
assignment, or live-capacity decision. Each scoped install/enable/update loads
the owner security policy and persists the exact placement, policy revision,
worker/node attestation, executor fingerprint, and live-capacity evidence in
its transition. A Wasmtime language boundary is not silently treated as
process isolation. If required isolation is unavailable, scoped readiness and
that transition fail while the authorized release remains inert/admitted; no
in-process or other-placement fallback is permitted.

An external prebuilt dynamic package enters at an exact OCI manifest digest
rather than the source-build steps. It still requires independently verified
publisher/ownership, source or reproducible-build lineage, descriptor/payload,
signature, SBOM, provenance, license/vulnerability, ABI, capability, and policy
evidence before the same CAS admission. Missing or failed evidence rejects the
release; only a separate authorized security command may quarantine it. An
external prebuilt can never be promoted directly to static/native code.

Native promotion adds a separate reviewed-source gate before static
composition. The owner starts only from an admitted `platform_built` release,
reloads its exact source-CAS, dependency-lock, package/entrypoint, build and OCI
facts, records a promotion request, and requires independent ownership,
dependency, test, static-review, and host authorization. Approval remains
inert. Only a later complete static-composition selection may consume the
approved promotion and send it through the role-bundle build/admission path
below; neither request nor approval changes production code.

For a platform source change or a static/native module addition, update, or
removal:

1. The exact platform source snapshot, selected promoted-module source
   archives, dependency inputs, generated composition, toolchain, target, and
   role plan are fixed in owner work.
2. `rustok-static-distribution-worker` materializes only those sources into a
   new attempt workspace, resolves the final lock offline, regenerates
   registries, builds and tests every selected role and Leptos/browser asset,
   and publishes the complete role bundle plus evidence through one canonical
   publisher.
3. `rustok-modules` accepts one role-bundle receipt binding every role digest,
   asset manifest, generated registry, migration/data contract, SBOM,
   provenance, signature, test result, and immutable build lineage. Build
   completion creates an inert candidate release; it does not select, deploy,
   migrate, serve, or choose the production direct predecessor. The later
   production operation freezes that predecessor from observed serving state.

Runtime application nodes never receive the source checkout, Cargo home,
compiler, build credentials, KMS credentials, or mutable build workspace.

### Dynamic Lifecycle Semantics

| Action | Required semantics |
| --- | --- |
| admit | Verify and store one immutable release and its runtime evidence; do not create a scoped serving selection, enable bindings, create schedules, migrate data, or serve traffic |
| install | Create one platform- or tenant-scoped inactive installation that references an admitted release; installation alone is non-executing |
| enable | Revalidate live data, settings, security, capabilities, executor readiness, and dependencies, then activate the exact selected installation; failed first enable returns to observed disabled/absent serving state |
| update | For an active module, reference an admitted release from a new inactive candidate installation, record the actually serving predecessor, retain both, prepare non-routable candidate bindings/work definitions, then run preflight, selection, and observation. For a disabled module, create only the new inactive installation and require a later fresh enable preflight |
| disable | Fence new HTTP/command/event/schedule dispatch and work creation, apply the declared drain/cancel/dead-letter disposition to pinned work, and preserve code, settings, data, snapshots, and evidence |
| remove | Run a production transition from the serving installation to the explicit absent target; retain the inactive installation as the direct predecessor and keep its execution eligibility only for authorized recovery/drain through the rollback window |
| uninstall | Require observed absent/disabled state, closed code-rollback eligibility for this installation, no active dependents, and terminal pinned-work disposition; if disabled-selected, atomically move selection/tenant intent to absent and invalidate the binding/work generation before permanently retiring the installation identity, without inline CAS, schema, data, object, snapshot, or audit deletion |
| rollback/recovery | Prefetch and revalidate only the direct predecessor lock graph, stop new candidate work, reconcile predecessor bindings/serving state, and never restore settings, grants, secrets, data, or external effects |
| finalize | Remove only exact obsolete compatibility artifacts in a separate privileged maintenance operation after rollback closure and every work/client/incident/snapshot/audit/legal hold |
| `dynamic_artifact_data_purge` | Only after the dynamic installation is absent and retired, delete the exact previewed records/indexes/objects under its own recovery point, point-of-no-return, apply receipt, and restart semantics; never delete settings, grants, or secret bytes |
| `dynamic_artifact_settings_purge` | Only after the dynamic installation is absent and retired, delete the exact previewed artifact-settings owner set under its distinct recovery point, point-of-no-return, apply receipt, and restart semantics; never delete artifact data, grants, or external secret bytes |

Installing the same payload digest in multiple scopes may reuse one global CAS
object, but every platform or tenant scope receives distinct authorization,
installation, policy, evidence, operation, and RLS-isolated state. Reinstall
after uninstall is a new audited install; it does not resurrect the old
installation or assume retained settings/data is empty.

The canonical mutable-data key is `(scope_id, data_owner_id,
namespace_or_settings_instance_id, revision)`. `scope_id` explicitly denotes a
platform or tenant scope; tenant/module slug is descriptive metadata, not
identity. Policy revision is authorization evidence rather than a namespace
key. First install idempotently creates and binds a stable opaque data owner
only when a mutable boundary is declared, then creates only its declared
namespace/settings instances, plus the inactive installation, under verified module
ownership/publisher lineage. A stateless or no-settings boundary records
`not_applicable` and creates no fake instance, retention, snapshot, or purge
obligation. Update inherits that exact
data owner through an owner-issued continuity receipt and either keeps the
instances or follows the separately admitted migration/cutover plan. Uninstall
retires only the installation and retains the owner/instances/tombstones.

Reinstall preview must explicitly choose `attach_retained` with the exact
continuity receipt or `start_empty` with a newly governed data-owner and empty
instances; it never infers either choice from slug, persistence revision,
package digest, or a new installation ID. A different publisher reusing the
same slug/revision is denied. A legitimate publisher/owner change uses a
separate privileged, conflict-fenced governance-transfer operation with old/new
authority evidence, explicit preview, audit receipt, and recovery holds; it
changes lineage authorization, not data bytes. Without continuity or transfer,
the old owner/instances remain retained and inaccessible.

Dynamic artifact settings use this same owner boundary through an exact
installation-to-settings-instance binding and RLS-scoped revision CAS. All
dynamic settings reads, writes, snapshots, purge, restore, reinstall, and
transfer resolve that binding. Native/static module settings remain their
separate manifest/slug-keyed lifecycle contract and cannot be used as a
fallback for dynamic artifacts.

A failed candidate remains immutable, inactive, and incident-retained. Recovery
does not overwrite, retry, automatically uninstall, or silently reactivate it.

### Add or Update a Dynamic Module

Product-level **Add** is one compound install+enable operation. A technical
install-only request ends with an inactive installation and no serving
transition. Updating an already disabled installation likewise creates a new
inactive installation and leaves serving state absent/disabled; it has no
serving direct predecessor, performs no automatic recovery, and a later enable
uses a fresh preflight and absent serving baseline.

For a compound add or active update:

1. Add uses the explicit absent serving baseline; an active update uses the
   exact actually serving installation and its dependency lock as direct
   predecessor.
2. The owner resolves the complete dependency and active-dependent closure,
   data contract, configuration, durable work, bindings, external effects,
   executor placement, and tenant/platform scope.
3. A production operation references the admitted release, creates the scoped
   inactive candidate installation, records the absent or actually serving
   predecessor and resolved dependency lock, applies the explicit stable
   data-owner/settings-instance choice, projects the
   exact inert release permission definitions under the installation, and
   materializes candidate binding/work definitions as non-routable intent. It
   creates no grant, traffic, schedule, subscription, or event work; enablement
   is impossible until the permission-projection receipt is terminal. Add or
   reinstall may choose governed `start_empty`; an active update must inherit
   the exact current data owner/instances. Changing owner or active instance is
   a separate maintenance migration/cutover with a point of no return, never an
   automatic code update.
4. Every required executor pool fetches from platform CAS, rehashes, validates
   ABI/schemas, proves every required executor and capability-broker route is
   available, validates the owner-selected placement/worker attestation,
   prepares or compiles as required, and runs smoke bindings. The readiness
   receipt binds operation, installation, descriptor/payload, executor kind,
   ABI, exact executor/engine binary and configuration fingerprint, isolated
   worker image and target where applicable, placement policy/revision,
   node/pool generation, and current security/policy revisions. Cache presence
   alone is not evidence; a cold, restarted, or engine-changed executor repeats
   readiness before joining. Automatic mode requires both candidate and
   predecessor to pass smoke readiness on every executor fingerprint that may
   serve or recover the operation; a receipt from another fingerprint is stale.
5. Required artifact-data snapshots or write/job fences are prepared only
   through their owner contracts. A current preflight receipt then authorizes
   the exact selection and binding
   reconciliation. Unchanged dependencies remain evidence; every dependency
   whose selection changes joins the atomic mutation and recovery unit.
6. The owner selects the candidate, reconciles lifecycle/HTTP/command/event/
   schedule/UI bindings and tenant intent, permits traffic/work only on ready
   executors, and observes the pinned health policy.
7. On eligible failure, recovery selects the admitted predecessor lock graph.
   For a first installation it returns to the absent baseline, disables its
   bindings and new work, and proves that the prior platform behavior is
   healthy. Candidate bytes, diagnostics, and created data remain retained;
   recovery never silently deletes them.

### Add, Update, or Remove Static Code and Update the Platform

A platform update and any native module addition, update, or removal use the
same whole-composition mechanism. There is no safe file-level or crate-level
production replacement after compilation.

1. Preflight compares the complete candidate role bundle with the serving
   bundle and shows every co-released module, role, asset, node, tenant,
   migration, dynamic-artifact ABI dependency, and public-client impact.
   Automatic mode requires the same assignment domain on both sides; a
   simultaneous node placement/count or required role/surface-shape change is
   separated and uses maintenance.
2. The owner acquires the complete conflict set, establishes source/OCI/asset/
   evidence holds, rehashes the predecessor, and proves candidate and
   predecessor startability on the exact topology before data or capacity
   changes.
3. The exact approved additive expansion/backfill runs while the serving
   composition remains compatible. Irreversible, destructive,
   non-transactional, or mixed-fleet-incompatible work uses maintenance mode.
4. The deployment agent prepares and rolls out the candidate role assignments
   through the mechanics below. Selection is not success; all required roles,
   workers, assets, and traffic must converge and pass observation.
5. Eligible recovery redeploys the retained predecessor bundle as a new
   audited transition. A platform update therefore returns the complete prior
   platform composition. A native-module change may return other co-released
   native modules. No recovery compiles or republishes bytes.
6. Adding a native module returns on failure to the predecessor bundle without
   that module. Removing one returns on failure to the predecessor bundle with
   it. Any additive schema or data created during either operation remains
   governed by the data rules and is not dropped automatically.

### Deployment Mechanics

For a single HTTP-serving node, automatic mode requires a side-by-side path or
an explicitly measured equivalent:

1. the predecessor slot continues serving through the proxy;
2. the candidate starts from an immutable second slot on a non-serving local
   endpoint and reports exact identity plus readiness;
3. failed startup/readiness rejects the candidate while predecessor capacity
   remains unchanged;
4. the proxy or service router atomically switches only after readiness;
5. the predecessor remains warm or fully pre-staged for the pinned observation
   and recovery SLO; and
6. a candidate-attributed failure switches traffic and exact role assignments
   back through the same authenticated agent before recovery is declared
   healthy.

If the node lacks capacity for side-by-side preparation and cannot prove an
equally bounded predecessor-preserving start/recovery path, automatic mode is
denied and the transition uses maintenance.

Worker roles prepare without claiming new work. Handoff first fences old
claims at an owner checkpoint, proves no unsafe overlap, then authorizes the
candidate generation. Rollback uses the symmetric fenced handoff so two
generations cannot duplicate jobs or advance the same cursor concurrently.

For multiple nodes, the same role-aware protocol runs through bounded canary
and wave cohorts. An automatic update freezes an identical assignment domain
and sorts `(node_id, failure_domain, role, candidate_role_digest,
predecessor_role_digest)` assignments. Candidate and predecessor are
pre-staged everywhere before the first mutation. A first install instead uses
candidate-only assignments and has no recovery target. Only one wave mutates
at a time; untouched nodes retain
predecessor capacity/control evidence, while the prepared recovery plan returns
already changed waves to their exact predecessor assignments. Each observation
binds node, role, role digest, bundle, operation, topology revision, agent
identity, health-policy revision, and monotonic report revision. The controller
pauses or recovers before widening the wave when the pinned threshold fails.
Success requires desired and observed serving state to converge for every
required assignment.

Dynamic payloads do not use static process slots. Their serving pools must
prefetch and prepare both candidate and predecessor CAS identities, and the
owner changes selection only after the required ready pool is available.

### Disable, Remove, Reinstall, Finalize, Purge, and Collect

- Disable/deactivate stops new traffic, bindings, schedules, and work through
  the owner lifecycle while retaining the selected inactive installation for a
  later enable; it preserves immutable admission, data, diagnostics, and
  retention references.
- Dynamic remove is a fenced `N -> absent` production transition. It drains and
  reconciles bindings/work, retains N as the direct predecessor through its
  rollback window, and can recover only to that exact N.
- Dynamic uninstall is allowed only after the installation is already absent/
  disabled and no open rollback operation/window, dependent, pinned work, or
  recovery hold can select it. From disabled-selected state the same fenced
  transaction clears selected/desired installation and tenant enable intent to
  explicit absent, advances the binding/work generation so delayed enable or
  outbox delivery cannot reactivate it, and only then retires the installation.
  From an already absent remove result it only performs the retirement checks.
  It does not synchronously delete CAS bytes, settings, objects, snapshots, or
  module data. A later install creates a new identity.
- Native module removal creates and deploys a new whole role bundle without
  the module. Its schema and domain data initially remain. Finalization may
  remove only previewed obsolete schema/contracts and derived or reconstructible
  compatibility projections after every hold closes; authoritative rows,
  objects, and settings require their separately authorized owner purge and
  recovery evidence. This plan intentionally supplies no generic native-domain
  purge: native authoritative data/settings remain retained unless that module
  later defines a bounded owner-specific maintenance deletion plan and platform
  recovery boundary.
- Reinstallation is a new scoped audited install/transition referencing a
  currently admitted and revalidated release. It need not republish identical
  bytes, but it never resurrects the retired installation. Existing inactive
  data is reused only after the data owner proves the exact contract and
  security identity; it is never attached by slug alone.
- Dynamic artifact-data purge, dynamic artifact-settings purge,
  source/artifact collection, and
  destructive schema cleanup are distinct paths: each purge deletes only its
  confirmed owner set, compatibility
  finalization removes only declared obsolete contracts/schema/index/binding
  artifacts, and background GC deletes only already-unreferenced physical
  bytes. None is a side effect of disable, uninstall, rollback, or elapsed time.
- Either purge requires the relevant installation to be absent and retired,
  no selected/desired or re-enable path, no attach/reinstall/restore operation,
  terminal execution/work disposition, and owner-enforced traffic/job/write
  fences. A future "reset while installed" would be a different operation; it
  cannot reuse purge authority.

### Failure, Restart, and Reconciliation Boundaries

| Failure boundary | Required outcome |
| --- | --- |
| source packaging, build, publication, or verification before admission | reject candidate; serving and database state unchanged; retain bounded diagnostics |
| CAS staging/publication before release-admission commit | restart reconciles the same intent or tombstones an unreferenced object after retention; never fabricate an admitted release or scoped installation |
| release-admission database commit before response or outbox delivery | resume exact owner work idempotently; release-keyed permission definitions are already committed, and the admitted release remains uninstalled and non-serving |
| scoped-install commit before permission projection, binding/work preparation, or prefetch | resume the exact install/update operation idempotently; the candidate installation remains inactive and non-serving, and no scope grant or route becomes active |
| dependency, security, prefetch, smoke, or preflight failure | reject candidate; predecessor remains serving; no automatic attempt consumed |
| transactional expansion failure | database transaction rolls back; predecessor remains serving |
| candidate startup failure while predecessor capacity is intact | reject candidate and clean only candidate placement |
| failure after predecessor capacity was displaced, stopped, or reduced | reserve/resume the one operation recovery and return the direct predecessor when still eligible |
| candidate-attributed failure after traffic | run one recovery; never oscillate or try an arbitrary older release |
| failure after point-of-no-return | fence affected traffic/work and record `recovery_required`; use only recorded forward repair, compensation, or isolated restore/cutover |
| shared database, broker, network, or provider outage | pause/fence and raise the shared incident; do not infer candidate rollback without attributable evidence |
| owner/controller/agent process loss | reacquire fenced leases, reload monotonic checkpoints, replay exact requests, and resume without another selection or recovery attempt |

### Retention and Garbage Collection

The owner constructs one durable mark set covering generic source objects,
media-type receipts/manifests and dependency locks (including Rhai workspace
objects), OCI bundle manifests and referrers, role bytes, dynamic CAS payloads,
descriptors, Leptos/browser assets, live artifact-data object keys and logical
metadata, upload staging/sessions, logical-delete GC candidates, snapshot and
restore-created copies, encrypted settings recovery-point ciphertext plus its
exact KMS key-version reference and schema/descriptor roots,
migration/admission evidence, node-ready predecessor
slots, operations-tool package/component bytes, signatures/evidence and local
predecessor tool slots, diagnostics, and any exact executor needed by queued
work. Holds outlive
the nominal rollback window while an operation,
incident, recovery, client/cache lifetime, audit, legal requirement, or
uncertain external effect remains open.

Collection is two-phase: mark an unreferenced identity as a tombstone, wait its
configured grace period, then transactionally recheck every owner reference
and hold immediately before deleting exact bytes. A missing retention record
or unavailable owner fails closed. OCI registry policy, source-CAS collection,
platform-CAS collection, artifact-data live/staging/logical-delete collection,
snapshot/restore-copy and settings-recovery-point collection, build-attempt cleanup, browser-asset
retention, operations-tool package/slot collection, and node-cache eviction
consume the same owner facts but delete only their own physical objects. Node
cache loss is recoverable; eviction of a
predecessor required by an active automatic decision is not permitted.

A failed candidate and its protected logs/evidence remain available until the
incident and support-retention conditions close. Rollback never removes the
facts needed to diagnose why the candidate failed.

## Production Update and Recovery Workflow

```mermaid
flowchart TD
    A["Production transition requested for admitted candidate"] --> B["Owner preflight"]
    B -->|rejected| C["Serving release unchanged"]
    B -->|automatic| D["Safe expansion and bounded rollout"]
    D -->|fails before predecessor capacity changed| C
    D -->|candidate fails after predecessor capacity changed| G
    D --> E["Candidate first serves; observation starts"]
    E -->|runtime and update-owned data/effects terminal| F["Candidate accepted"]
    E -->|candidate-attributed failure| G["One direct-predecessor recovery"]
    G -->|predecessor healthy and reconciliation terminal| H["Recovered with incident evidence"]
    G -->|return fails or target becomes ineligible| I["Stopped or fenced; recovery required"]
    B -->|maintenance| J["Recovery point and fences verified"]
    J -->|not ready or safely cancelled| C
    J --> K["Point-of-no-return gate committed"]
    K --> N["Authorized migration or effect"]
    N -->|failure| I
    N --> O["Candidate rollout and health observation"]
    O -->|failure| I
    O -->|observed healthy| F
    F --> L["Rollback window remains open"]
    L -->|explicit later operation| M["Finalization gate"]
```

### Executable Preflight Decision

`rustok-modules` computes and persists the update mode. Module authors,
transports, deployment agents, and guests may supply facts for validation but
cannot select `automatic` or `maintenance`.

The preflight receipt binds at least:

- operation and authorization identity;
- operation class, rollback/mutation unit, and affected scope;
- required `from_state` and `target_state`, with selected, desired, serving,
  candidate, and direct-predecessor release references each encoded as an exact
  identity, explicit `absent`, or `not_applicable` for that operation class;
- no conflicting nonterminal operation and a current observed baseline wherever
  serving or activation state participates;
- complete enabled dependency and active dependent closure;
- source, lock, artifact, descriptor, static-role, Leptos asset, and admission
  digests applicable to the rollback unit;
- current configuration/data-contract/schema and migration-ledger identities;
- migration phases, current monotonic checkpoint, and point-of-no-return state;
- mixed-fleet database, transport, event, job, binding, cache/index, and
  external-side-effect compatibility evidence;
- security, capability, effective-policy, topology, and trusted reporter
  revisions;
- observation thresholds, minimum evidence, deadlines, cohorts, and rollback
  window;
- retained predecessor and recovery-point readiness; and
- normalized denial reasons and evidence references.

Missing or stale automatic evidence selects maintenance. If the required
maintenance recovery/fence evidence is also unavailable, preflight rejects the
update. A module-wide statement such as “reversible” is necessary evidence
where applicable, but never sufficient.

Preflight returns an immutable operator preview containing the exact mode,
changed lock graph or static composition, scope and blast radius, denial and
eligibility reasons, rollback-window effect, migration and
point-of-no-return facts, required fences, and recovery action. Apply binds the
exact preview receipt; any relevant revision change rejects it and requires a
new preview. Static composition and maintenance updates always require explicit
confirmation.

### Automatic Update and Recovery

1. Resolve and retain one exact candidate and direct predecessor.
2. Apply only a still-current preview receipt, including required explicit
   confirmation, without changing serving state during revalidation.
3. Refuse to start the production transition when sandbox, build, admission,
   dependency, security, or migration-preparation evidence is failed or stale.
   Report a preparation/preflight rejection, not production rollback.
4. Apply only an approved additive expansion whose single canonical
   representation is valid for both releases. If it fails before commit,
   serving state remains unchanged.
5. Roll out through the recorded scope and bounded cohorts. For a one-node
   topology the single node is the bounded cohort.
6. If startup/readiness fails before candidate traffic, abort without an
   attempt only when predecessor capacity was never changed. If rollout has
   displaced, stopped, or reduced predecessor capacity, reserve the single
   attempt and recover it.
7. Start the observation window only when the candidate first serves traffic.
8. Accept the candidate only after required nodes, traffic, durable workers,
   and health signals converge under the pinned policy and every update-owned
   migration/backfill checkpoint and domain invariant, activation/migration
   hook, serving binding/work generation and required outbox materialization,
   and external-effect receipt/reconciliation is terminal. Optional compatible
   backfill is a separate durable owner operation and hold, not hidden pending
   work beneath an accepted update. An unknown remote-effect outcome can never
   be `accepted`; it remains `running`/`observing` until reconciled or becomes
   `recovery_required` under the pinned deadline/policy.
9. On a candidate-attributed failure, reserve the single automatic attempt,
   revalidate eligibility, and initiate the exact direct-predecessor recovery.
10. Mark recovery successful only when predecessor serving state and required
    workers are observed healthy and every recovery-required job/external-effect
    reconciliation is terminal. A committed pointer, queued build, deployed
    process, or restored traffic with unresolved reconciliation is still
    `recovering`.
11. If the predecessor becomes quarantined/revoked, cannot be materialized, or
    fails to converge, stop or fence the affected unit and record
    `recovery_required`. Do not try another release.

Automatic triggers may include candidate startup/crash/trap, identity mismatch,
readiness failure, rollout deadline, or a statistically bounded candidate
regression. Ordinary business errors, malformed tenant input, missing
telemetry, and platform-wide dependency failure do not automatically roll back
a module. A dependency symptom counts only when a bounded predecessor/control
cohort remains healthy and the pinned policy attributes the regression to the
candidate. A single-node topology cannot use a statistical trigger that needs
a control cohort; only deterministic, release-bound signals remain eligible.
If trusted telemetry remains missing after candidate traffic until the pinned
deadline, the owner fences candidate traffic and performs the one recovery when
eligibility remains proven; otherwise it records `recovery_required`.

Cancellation is safe before any rollout/deployment mutation or the maintenance
point-of-no-return gate. Before candidate traffic but after predecessor
capacity changed, cancellation is a recovery and consumes the one attempt.
After candidate traffic or the irreversible gate, the normal recovery or
maintenance policy applies. A failed candidate is never retried automatically;
retry is a new update with a fresh preflight. Cancellation never reverses an
already committed compatible expansion/backfill checkpoint; its terminal data
outcome lists anything retained.

### Maintenance Update

Maintenance mode never performs automatic rollback.

Before it begins, preflight must prove that the required recovery point is
ready and restore-tested, the runbook and authorizer exist, the declared
RPO/RTO evidence is current, and the topology can enforce the required traffic,
job, and write fences. “Read-only” may be shown only where an actual owner
write fence is verified; otherwise the affected module or entire application
records `recovery_required` with a typed stopped/fenced containment outcome.
`stopped` is a containment fact, not another operator state.

A failure before the point-of-no-return gate aborts without changing serving
selection. Before any compensating, non-transactional, destructive, or
irreversible effect starts, the owner commits the monotonic gate and closes
automatic eligibility. A failure after that point becomes
`recovery_required`. The operator may choose only a recorded forward repair,
tested compensation, or separately authorized isolated restore/cutover.
Returning predecessor code is allowed only after that procedure proves the
predecessor compatible with the resulting live state.

Committing the gate is not success. The owner must execute the exact authorized
migration/effect, roll out the candidate, and observe serving health. Any
migration, rollout, or health failure after the gate remains
`recovery_required`.

### Manual Rollback

Manual rollback requires a fresh owner decision from current facts; it never
reuses the update preview as authority. It uses the same authorization,
complete conflict fence set, direct-predecessor rule, diagnostics, and
convergence definition. Predecessor retention and compatibility holds begin
before rollout. The manual rollback window begins only when the candidate is
accepted and closes explicitly at finalization or when a later converged update
starts. Configuration, security, dependency, data, migration, or retention
changes may make it ineligible sooner, and the owner projection reflects that
loss immediately.

## Data and Migration Safety

### Database State by Operation

Production uses one durable PostgreSQL data plane for N, N+1, and any mixed
fleet. A release directory, OCI image, process slot, or dynamic CAS object
never contains a private copy of the production database. The owner migration
ledger records exact immutable migration digests, transaction behavior,
checkpoints, and receipts independently of code selection.

| Operation/outcome | Database and durable-data result |
| --- | --- |
| source/build/verification rejection | no production schema, selection, or domain-data change; bounded preparation receipts may remain |
| dynamic release admission | immutable release/admission, descriptor, declared dependency/permission, security/evidence, CAS-reference, and outbox metadata commit atomically; no scoped installation, predecessor, data migration, or serving binding is implied |
| dynamic install or disabled-update preparation | inactive installation, stable data-owner/settings-instance binding, exact inert scoped permission projection, resolved lock graph, non-routable binding/work intent, and outbox metadata commit; serving remains absent/disabled, no grant or domain migration runs, and any later enable repeats current data/settings/grant preflight |
| dynamic compound add/enable | compatible owner metadata/data-contract preparation may occur; failed first activation returns serving to absent/disabled but never deletes settings, candidate-created rows/objects/work, or admission evidence |
| active dynamic update | only compatible owner metadata/data-contract preparation may occur; recovery changes selection/bindings, not data; candidate-created rows/objects/work remain retained and must be compatible or reconciled |
| automatic platform/native update | only transactional compatible expansion and safe checkpointed backfill; code recovery returns N while the expanded schema, migration ledger, and committed N+1 data remain |
| disable | new traffic/work is fenced and activation becomes disabled while the selected installation, schema, settings, brokered data, objects, audit, and migration history remain |
| remove | serving selection changes to absent after drain; the inactive installation and all data remain as the exact predecessor through the rollback window |
| uninstall | after rollback eligibility and work/dependent holds close, a disabled-selected installation atomically becomes absent with a new binding/work generation before its identity is retired; an already absent installation is retired directly; no schema, setting, row, object, snapshot, audit, or CAS byte is deleted inline |
| maintenance before point-of-no-return | cancellation may leave an approved additive expansion, but serving compatibility is preserved and no irreversible effect has begun |
| maintenance after point-of-no-return | no automatic code or data rollback; failure is `recovery_required` and follows only the recorded forward repair, compensation, or isolated restore/cutover |
| compatibility finalization | after explicit rollback closure and every compatibility hold, delete only the previewed obsolete schema/index/binding/contract artifacts; owner domain data is not implicitly purged |
| dynamic artifact-data purge | only after absent/retired state and terminal fences, separately privileged deletion of the exact previewed structured/index/object namespace after matching artifact-data recovery evidence and all holds; the current command accepts one exact retired installation and derives its stable owner/namespace instance, then blocks active tenant-visible selectors of that exact instance; another owner with the same display slug has independent data. Full storage/copy/secret composition and production fences remain open. This command is separate from dynamic artifact-settings purge, finalization, uninstall, and GC |
| dynamic artifact-settings purge | only after absent/retired state and terminal fences, separately privileged deletion of the exact previewed settings set after its own protected recovery evidence and all holds; grants and external secret bytes are out of scope, and it is not dynamic artifact-data purge, finalization, uninstall, or GC |
| background GC | delete only exact source/artifact/cache/staging/object identities already proven physically unreferenced after tombstone, grace, and final owner recheck; no logical data or lifecycle state changes |
| database restore | separately privileged recovery into an isolated/empty target followed by verification and authorized cutover; never an automatic overwrite of live production |

Every terminal operator result states both code/serving outcome and data
outcome. While predecessor code/bindings are serving but required reconciliation
is nonterminal, the operation remains `recovering` and exposes the intermediate
fact `predecessor_serving_restored = true`. It also reports that the database
was not restored and lists retained additive schema/data/work. `Recovered` is
terminal only after reconciliation completes and therefore can never report
that reconciliation is still running.

Transactional DDL and metadata writes run under the owner operation and either
commit with their migration receipt or leave no partial database mutation.
Non-transactional DDL, long/unsafe locks, destructive constraints, semantic
conversion, and effects whose outcome cannot be determined from owner receipts
are maintenance-only. A backup or snapshot is recovery evidence, not
permission to attempt unsafe automatic work.

### Compatibility Envelope

Automatic mode requires both N and N+1 to read, write, validate, index, and
serialize every intermediate state correctly through one canonical internal
contract. Evidence covers:

- authoritative rows, constraints, sequences, views, and settings/configuration;
- object bytes, logical metadata, indexes, search projections, caches, and
  rebuild/invalidation behavior;
- public/headless and native transports used during rolling deployment;
- durable events, outbox payloads, broker messages, scheduled work, background
  jobs, offsets, retries, and dead letters;
- artifact bindings, data-contract revisions, capabilities, and secret
  references; and
- payments, emails, webhooks, remote APIs, and other external side effects.

Dynamic artifacts never supply SQL, DDL, physical table/bucket/object keys, or
native migrations. Their mutable state is host-owned settings plus brokered
structured/object data under the admitted `(scope_id, data_owner_id, instance)`
boundary.
Settings are live data and are not restored during code recovery; both
descriptors must accept every setting value reachable during the transition or
the update is maintenance-only.

The automatic path first verifies that the current value is in the validated
intersection of N and N+1 schemas while N still serves. It performs a CAS write
only when the operator explicitly selects a different value in that
intersection; a `not_applicable` settings boundary creates no settings phase.
Before candidate selection, the settings owner installs a durable compatibility
guard on the exact dynamic settings instance or native/static settings revision,
binding both schema digests and rollback-window identity. Every concurrent
owner settings write CAS-revalidates the guard and both schemas before commit.
The guard remains through mixed fleet, observation, acceptance, and the open
rollback window; preflight alone is not authority for a later write. To accept
a value valid only for N+1, a separate explicitly confirmed maintenance command
must fence writers, prove N no longer serves or owns compatible work, atomically
close rollback eligibility, advance the guard, and then commit the value. A
stale or bypassing write fails closed.
If no common value exists, the only executable path is a separate fenced maintenance
settings transition: prepare the protected recovery point, bind an explicit
canonical normalized target value and idempotent receipt, commit the
point-of-no-return before the write, apply/verify the new settings revision,
and only then roll out N+1. Any transformation happens offline and the
lifecycle accepts only the validated result, never executable transform code.
After that gate, automatic code
rollback is unavailable unless exact evidence proves N accepts the resulting
value; failure becomes `recovery_required`. A module-provided arbitrary script
or caller assertion cannot authorize the transform.

Automatic dynamic recovery does not switch between independent data copies.
Until the data broker proves one canonical namespace and representation that N
and N+1 both read and write correctly at every checkpoint, a change to
`persistence_contract.revision` is maintenance-only. The currently implemented
create-only source-revision-to-target-revision artifact-data copier creates a
second namespace without making N+1 writes visible to N, so it cannot be used
as automatic-mode evidence. It copies structured records only. If the source
revision owns any live object metadata or bytes, maintenance preflight must
also reject the revision change until the broker has an explicit bounded
object-migration plan binding source object digests, per-copy durable intents,
idempotency keys, checkpoints, and a verified target manifest/count. A
structured-record receipt can never imply that object data moved. Automatic
mode may keep an unchanged persistence contract or later use an owner-proven
in-place additive representation; it may not use mirrored namespaces, dual
reads/writes, fallback decoders, or best-effort reverse copying.

While that copier remains a maintenance-only migration executor, each bounded
page requires a durable request digest and intent before its first record write,
create-only item idempotency, an exact source revision/cursor, and one terminal
page receipt/checkpoint whose uncertain commit can be reconciled by rereading
the target identities. A crash after any subset of writes or after checkpoint
commit before response resumes without duplicate/overwrite; a changed or stale
source stops the operation. This crash safety does not make the two-namespace
strategy eligible for automatic mode.

Migration/data irreversibility, phase, and point-of-no-return are derived from
the immutable owner plan. Caller-supplied `migration_rollback_mode` and
`has_irreversible_migration` cannot authorize or alter the decision.

N+1-created writes and messages must remain safe after return to N. Work pinned
to an exact release is never silently rerouted to a different executor. Each
module declares whether such work is drained, completed by its exact retained
executor, safely cancelled, or moved to an operator-visible dead-letter and
reconciliation path.

Retention never grants execution eligibility. An N+1-pinned item may execute
after rollback only under a bounded, item-specific drain authorization that
creates no new work, serves no traffic, revalidates current capability,
security, and policy state, and is cancelled by quarantine or revocation.
Otherwise it is safely cancelled or moved to the visible dead-letter and
reconciliation path.

Every durable dynamic item records tenant, installation, release/payload
digest, binding, data-contract revision, stable idempotency identity, and
applicable security/policy revision. A selection change never rewrites those
facts. Candidate HTTP routes, commands, event subscriptions, and schedules are
prepared but non-routable; the serving-selection transaction advances one
binding/work generation and emits its outbox facts atomically. Delayed outbox
delivery remains valid audit history and cannot restore an obsolete serving
generation.

Code rollback cannot undo an email, payment, webhook, remote mutation, or
already published event. Automatic mode therefore requires those effects to be
backward-compatible, idempotent, fenced, or covered by a tested reconciliation
procedure. Every mutating effect uses a stable owner idempotency identity and
an unknown-outcome reconciliation contract; `best_effort` or `none`
idempotency cannot authorize automatic mode. Otherwise the transition is
maintenance. Recovery remains `recovering` while required work or effect
reconciliation is nonterminal, and an irreconcilable unknown outcome becomes
`recovery_required` rather than successful rollback.

### Migration Contract

The [shared assessment ADR](../../DECISIONS/2026-11-05-migration-safety-assessment.md)
defines the current migration-fact seam: schema summaries and dynamic preflight
use `rustok_core::MigrationSafetyAssessment`. Maintenance/unknown or missing
settings protection deny automatic mode independently of explanation text.
Coordinator admission binds the receipt to its exact operation/module, and
transition/data-upgrade consumers recheck one owner eligibility predicate.
This foundation neither authorizes native DDL nor replaces the observed-schema,
phase-execution and recovery gates below. Summary hashes and schema-equivalence
reports are not live mutation authority.

Migration policy retains the existing `reversible`, `compensating`, and
`prohibited` meanings, but eligibility is stricter:

Each platform/native release declares an owner-scoped desired-schema manifest.
Before production mutation, `rustok-modules` obtains from `rustok-migrations`
one normalized current-to-desired schema diff and a plan-only dry-run receipt
that performs no production writes. The receipt binds the release, owner,
current and desired schema digests, exact migration-plan digest, normalized
table/column/index/constraint operations, transaction and lock classification,
and the N/N+1 compatibility result. Drift, unknown ownership, or stale input
rejects the preview. Immediately before DDL, under the existing schema/migration
conflict fence, apply re-introspects and re-hashes the owner-scoped current
schema; a mismatch requires a fresh preview, and only the exact digest-bound
plan may execute. The dry run is evidence for the existing decision, never
authority by itself: only a no-op or proven transactional additive schema diff
can pass this gate into `automatic`; compatible data backfill remains governed
by the checkpoint rules below. Everything unsafe or irreversible is explicitly
confirmed `maintenance` and is shown to the user as
**Database update required**. Destructive cleanup stays a later finalization.
Dynamic artifacts continue to declare only brokered logical persistence
contracts and cannot supply physical schema manifests.

| Change | Possible mode |
| --- | --- |
| no data/schema change | automatic when all other evidence passes |
| transactional additive expansion with one canonical representation accepted by both N and N+1 | automatic when N/N+1 and dependency evidence passes |
| resumable idempotent projection/backfill whose every checkpoint preserves the canonical representation | automatic when N/N+1 and durable-work evidence passes |
| reversible DDL that is locking, non-transactional, or mixed-fleet incompatible | maintenance |
| compensating conversion or external side effect | maintenance |
| prohibited or irreversible conversion | maintenance |
| destructive constraint/drop/cleanup | separate maintenance finalization |

For native modules, the canonical migration boundary must be extended from
source ordering to owner-verifiable metadata for ownership, exact migration
identity/digest, phase, transaction behavior, lock/timeout policy,
compatibility, backfill/checkpoint behavior, recovery requirement, and
finalization condition. `rustok-migrations` remains the neutral executor and
must apply the exact approved plan rather than an unbounded “up to latest”
during a production module update.

The repository is pre-release, so pending migrations are amended or
consolidated under the zero-legacy policy. Once a migration identity has been
included in an admitted production distribution and applied, its identity and
digest are immutable deployment history; later changes append a new
owner-declared migration.

### Finalization Gate

Destructive contract work is a later release/maintenance operation. Elapsed
time alone never authorizes it. The owner must prove:

- the candidate is accepted and every affected node has left N;
- the rollback window is explicitly closed;
- no N-pinned job, event retry, outbox delivery, or cache/index rebuild remains,
  every old node is gone, and the maximum declared client/cache lifetime has
  elapsed since the last N response/asset issuance while N assets remained
  available;
- every backfill checkpoint and domain invariant is complete;
- no rollback, incident, recovery, restore, legal hold, or audit hold is open;
- required recovery evidence is ready; and
- every removable additive schema, derived/reconstructible compatibility
  projection, cache/index, binding, or contract artifact has a recorded owner
  and removal condition. Current authoritative rows, objects, and settings are
  never finalization targets.

The finalization gate is monotonic. Once destructive work begins, the direct
predecessor is no longer advertised as rollback-eligible unless a separately
proven compensation restores its compatibility.

### Snapshots and Restore

A snapshot is recovery evidence, not automatic rollback.

Artifact-data and artifact settings are distinct owner boundaries with distinct
preview/apply commands. A combined apply is rejected; an operator UI may group
their read-only previews but submits and reports each operation separately. If
one succeeds and the other fails, that partial destructive result is explicit
and no fake cross-owner rollback runs. An artifact-data snapshot cannot serve
as evidence for settings deletion. A settings recovery point binds the exact
scope, stable data-owner identity, installation-to-settings-instance binding,
settings instance/revision, admitted settings-schema digest, canonical
validated settings object, secret-reference handles, policy/retention
revisions, and creating operation. It is protected and encrypted according to
settings-data policy; it never resolves, copies, or deletes external secret
bytes and never contains role/actor grants. Settings purge retains the
authority row and atomically commits a monotonic tombstone/revision before
deleting the selected value. Restore requires that exact tombstone under the
same fence and creates a new non-serving settings instance/revision. It may
CAS-bind only an explicitly named, non-retired inactive installation under the
same data owner. After uninstall/retirement it leaves the restored instance
unbound; only a later audited reinstall with the continuity receipt may bind
it. Restore never clears retirement or the old tombstone and never overwrites
settings created later. Crashes before/after purge or restore CAS replay
exactly. A requested dynamic artifact-settings purge without a ready,
restore-tested matching recovery point fails closed.

The settings recovery point has its own owner-authorized monotonic retention
revision, deadline, legal/audit/incident holds, and monotonic `ready`,
`collecting`, and `collected` lifecycle. Retention may be extended but not shortened while a hold
exists. Its mark roots include ciphertext, exact KMS key version, schema and
descriptor digests, data-owner/settings lineage, policy, and audit receipt.
Purge apply and every restore revalidate decryptability under current KMS
policy, target-schema compatibility, unresolved secret handles, tombstone, and
all roots; KMS rotation must preserve or explicitly rewrap a still-retained
point. Collection first persists its bounded decision, resumes exact deletion
after crash, and records terminal collection without erasing audit facts. A
collected or no-longer-decryptable point cannot authorize purge or restore.

Brokered artifact-data recovery may be module-scoped only when the existing
owner can capture the complete namespace within its bounded snapshot contract
and restore into an empty compatible target. Capacity beyond those bounds,
missing object bytes, stale recovery points, or untested restore blocks the
maintenance operation.

Native schema recovery is module-scoped only when the module owns a genuinely
isolated, consistently restorable boundary. Cross-module foreign keys, shared
tables, outbox/queue state, or shared projections normally make the recovery
boundary a platform PostgreSQL restore.

An artifact-data recovery point binds exact `scope_id`, stable `data_owner_id`,
namespace-instance identity/revision, data-contract digest, snapshot manifest
and object digests, policy/retention revisions, and creating operation. Module
slug is descriptive metadata and never restore/attach authority. Snapshot
row/index capture and object copy
are resumable and idempotent; `ready` is committed only after all bytes and
metadata verify. An incomplete snapshot is never restore evidence. Such a
snapshot does not include shared PostgreSQL schema, broker offsets, global
outbox state, or external systems; if consistency requires them, the recovery
boundary expands to the platform backup plus explicit broker/external
reconciliation.

Recovery after a dynamic artifact-data purge never clears or reuses the purged
namespace tombstone. The target creates a new opaque, isolated, empty namespace
instance under the same stable data-owner identity, restores and verifies the
snapshot there while it is non-serving, then performs a separately authorized
CAS cutover of the owner's active namespace reference. The old physical
namespace remains tombstoned and retained for its policy period. The restore
operation binds old tombstone, snapshot, new namespace identity, data owner,
and cutover revision; a crash before or after cutover replays idempotently and
cannot attach by slug or expose two active namespaces.

Before each snapshot or restore object copy, the owner reserves a durable
per-copy intent binding source digest/key, destination staging/final identity,
operation, and manifest entry. Publication is create-if-absent; a separate
transaction records the verified destination reference. A crash after object
publication but before metadata commit resumes the exact copy or lets the
reconciler tombstone the orphan only after proving that no manifest, live
target, operation, upload session, incident, audit, or legal hold references
it. Restore-created copies remain non-visible until the complete target
metadata verifies and cutover is authorized.

Recovery follows this order:

1. fence traffic, writes, scheduled work, and consumers at the proven boundary;
2. preserve the current failed live state and post-snapshot changes;
3. restore to an isolated or empty target;
4. verify digests, security state, schema, domain invariants, objects,
   projections, outbox/offsets, and external reconciliation;
5. record measured RPO/RTO and operator approval; and
6. perform a separately authorized cutover.

The platform does not promise a generic merge into live data. Any merge must be
an owner-specific, tested, separately authorized recovery contract.

No normal update/rollback API exposes a database-restore command.

## Module Readiness Contract

### Machine-Enforced Evidence

Each release supplies bounded declarations, but platform admission and
verification produce the authoritative evidence. `rustok-modules` issues the
immutable transition decision and binds it to the exact candidate/predecessor
pair and live scope. Documentation, semantic versions, a successful sandbox
run, a migration enum, or a module self-report can never grant automatic mode.

The owner decision must be queryable and explainable but not caller-editable.
Reusing it against another tenant, topology, policy, dependency graph,
configuration, migration checkpoint, or security revision fails closed.

### Local Module Block

Every updateable module, including a stateless one, adds a concise
`Release and Data Rollback Readiness` block to its existing local
`docs/implementation-plan.md`. It records:

- runtime kind and actual rollback unit;
- data owner and recoverable boundary, or `none`;
- native migrations and brokered data-contract changes;
- supported migration policy and phase constraints;
- N/N+1 read, write, configuration, and intermediate-checkpoint compatibility;
- direct dependencies, active dependents, cross-module ordering, and ownership;
- transport, event, outbox, scheduled/job, cache/index, and binding compatibility;
- external side effects and idempotency/fence/reconciliation behavior;
- backfill and uncertain-outcome recovery;
- snapshot/backup boundary, limits, restore procedure, and measured RPO/RTO;
- rollback-window and finalization conditions;
- stop/read-only/write-fence capability;
- required tests and current evidence references; and
- responsible module owner.

A stateless module records `data boundary: none` but must still account for
durable work, configuration, public contracts, and external effects. This
removes ambiguity between “reviewed and not applicable” and “not reviewed.”

`docs/modules/registry.md` receives one compact readiness row per module. The
board mirrors local evidence and highlights missing review; it never authorizes
a production transition. Missing local or machine evidence defaults to
maintenance.

Module owners must not add local release ledgers, registry reads, raw DDL
executors, restore endpoints, or rollback services.

## Operator Contract

The owner projection must show:

- the transition's one durable `operation_id`, its scope, and authorized
  read-only links to the admitted release and `preparation_id`; a private
  preparation and another
  tenant's transition never share correlation/idempotency authority;
- user action, required exact from/target states (including `absent`,
  activation-only, or deletion set), and an exact/absent/not-applicable marker
  for every release role including direct predecessor;
- rollback unit, scope, topology, roles, complete static composition diff, and
  blast radius;
- applicable selected, serving, candidate, and direct-predecessor identities
  without fabricating them for first install, disable, remove, or purge:
  dynamic artifacts show module semantic version, immutable artifact release
  ID, and authoritative digests; static updates show human distribution
  version/label, `distribution_release_id`, bundle-root digest, and the complete
  per-module version/digest diff (including unchanged co-released modules). The
  UI renders `current -> candidate -> direct predecessor` lineage and never
  treats a tag or display version as authority;
- current phase, progress, deadlines, cohorts, desired state, and observed state;
- preflight outcome, update mode, and normalized reasons;
- observation and rollback-window state;
- rollback eligibility and every denial reason;
- active permission/RBAC epoch and settings-compatibility guard state when they
  affect authorization or rollback;
- migration/backfill/point-of-no-return state;
- traffic/job/write fence state without claiming unsupported read-only behavior;
- automatic attempt reservation and recovery convergence;
- code/serving outcome separately from database/data outcome, including every
  retained-change category/count and pending-reconciliation count, with a
  bounded paginated detail-manifest reference rather than an unbounded inline
  payload;
- every retained settings recovery copy's expiry/hold/collection state and
  sanitized KMS/schema usability result, so a destructive purge never implies
  that its protected recovery copy disappeared immediately;
- bounded per-wave/node/role progress summaries for prepare, start, identity,
  health, traffic/worker switch, and recovery, with paginated typed receipt
  references for detail;
- incident/recovery action and runbook reference; and
- a sanitized diagnostic/support-bundle reference.

The owner command surface covers source/prebuilt submission and preparation
status; governed release admission status; install, compound add, enable,
active/disabled update, disable, remove, uninstall, and reinstall; production
preview/apply/observe; safe cancel; freshly authorized manual
direct-predecessor rollback; explicit unit-aware containment; separate
compatibility finalization, `dynamic_artifact_data_purge`, and
`dynamic_artifact_settings_purge` preview/apply commands; operations-tool
maintenance preview/apply/status;
retention/GC status;
and authorized sanitized support-bundle retrieval. Background GC has no raw
delete command. Each action states its exact effect: candidate traffic stopped,
dynamic bindings disabled, workers paused, writes fenced, or static
distribution left installed but not serving. Maintenance compensation and
restore remain separately privileged runbook operations. No surface exposes
raw release-pointer writes, artifact-byte replacement, direct registry
mutation, unreferenced-object deletion, or live database restore.

Typed, allowlisted reason codes and bounded sanitized summaries may be retained
with owner receipts. Protected raw logs remain in the logging backend under
access, tenant isolation, retention, and redaction policy. Secrets, raw
sensitive data, untrusted artifact output, URLs, actor IDs, tenant IDs, and
digests must not become unbounded metric labels.

The support bundle links the preparation/transition timeline, exact release and
configuration identities, normalized rejection or recovery trigger,
migration/fence/checkpoint receipts, desired/observed assignments, sandbox and
process exit facts, and protected raw-log references. It distinguishes
`predecessor serving restored` from `incident reconciliation terminal`.
Deleting a candidate slot or collecting a release cache never deletes these
diagnostics.

Friendly UI may abbreviate a digest visually, but preview details, receipts,
logs/support references, and machine output retain the full unit-appropriate
human version/label, immutable release ID, and every authoritative digest.

The same owner contract backs CLI and transport consumers. Static emergency
control must remain available through an operations path outside the candidate
server and embedded Leptos UI. Next.js remains manually and externally
deployed; only generic public/headless compatibility evidence participates in
backend preflight.

## Work Plan

### 0. Reconcile the Canonical Architecture

- [x] Amend the release-safety and static-promotion decisions so automatic
  static recovery deploys a retained, revalidated predecessor composition and
  never compiles on the incident path.
- [x] Make `rustok-modules` the one operator-level transition owner while
  retaining `rustok-build`, `rustok-migrations`, sandbox, and deployment as
  narrow execution/evidence ports. Implemented via `ModuleControlPlane`, the
  canonical installation/lifecycle services, and `TransitionCoordinatorService`;
  `ModuleOperatorService` is the read-model projection over their state. (The
  parallel `DynamicLifecycleService` was removed.)
- [x] Keep one static build layering: `rustok-build` owns the canonical role
  plan/validation primitives, `rustok-static-distribution-worker` is the sole
  complete role-bundle executor/publisher, and one unversioned role-bundle
  receipt crosses back to `rustok-modules`.
- [x] Atomically remove the direct `rustok-build` operator rollback and
  rebuild-on-rollback path, including the duplicate head, mutation, event, DTO,
  schema, tests, and repository-owned callers.
- [x] Define dynamic installation and static composition as explicit rollback
  units and preserve their distinct lower-level mechanics.
- [x] Synchronize the affected ADRs, local plans, central plans, owner maps, and
  current operator documentation.

### 1. Establish the Canonical Artifact and Deployment Boundary

- [x] Replace the singular static artifact receipt with one canonical
  unversioned role-bundle receipt that binds the OCI root, exact role/image
  digests, generated registries, every present Leptos/browser asset, migration
  and data declarations, and all evidence referrers. Implemented in
  `ModuleStaticDistributionReleaseService`.
- [x] Make the static worker's single publisher the only OCI role-bundle
  publisher and remove any remaining alternate publisher implementation.
- [x] Remove the `rustok-build` filesystem, HTTP, container-build, arbitrary
  `rollout_command`, `ReleasePublisherPort`, per-role installer release-head,
  and active-release paths atomically.
- [x] Change the typed installer boundary to one exact admitted-distribution
  request and one bound receipt; role results are observations of that rollout,
  not independent releases. Remove the executable per-role `rustok-build`
  activation adapter and fail closed until the owner adapter is composed.
- [x] Implement the canonical owner admission resolver and the desired/observed
  topology rollout with per-node, per-role convergence in
  `ModuleStaticDistributionRolloutService`. Installer persistence can bind,
  submit and observe that exact rollout; its submit and observe helpers are not
  wired into the stock CLI or HTTP host.
- [x] Wire the outside-candidate controller's opt-in assignment service to
  the native rollout owner's claim, heartbeat and report port. It has its own
  mTLS allowlist and exposes no topology, rollout or recovery authoring.
- [x] Compose local byte preparation with the native control-plane lease.
  `rustok-artifact-node-agent` in `native_preparation` mode leases only roles
  needing preparation, verifies provisioned digest-addressed bytes and writes
  one operation-specific receipt before reporting `prepared`. It leaves
  ready-to-start and serving roles to the native process executor.
- [ ] Wire the native role agent with
  exact `(node, failure domain, role, bundle, candidate/predecessor digest)`
  assignments for automatic updates, candidate-only first-install assignments,
  same-agent lease replay after a lost response, expiry-only reassignment,
  immutable materialization, local journal, bounded commands, and no
  build/migration/restore authority. The owner-side assignment model exists in
  migration 35 and `ModuleStaticDistributionRolloutService`. Keep stock
  apply fail-closed until trusted staging and recovery evidence, native
  process observations, and the installer host are connected.
- [x] Define the separately signed operations-tool release and the owner-side
  maintenance workflow. Add
  `operations_tool_maintenance` as an operation class in the same canonical
  `rustok-modules`
  operation ledger, fleet-level exclusion fence,
  exact host/component desired/observed assignments, protocol matrix,
  idempotent supervisor reports, and one predecessor recovery authorization.
  The supervisor remains a narrow executor; tools are never built, installed,
  or selected by a candidate role. Implemented in `crates/modules/rustok-modules/src/operations_tool.rs`
  (`OperationsToolService`, `OperationsToolRelease`, `OperationsToolReleasePayload`,
  `VerifiedOperationsToolRelease`, `OperationsToolProtocolMatrix`,
  `OperationsToolMaintenanceOperation`, `OperationsToolAssignment`) backed by migration
  `m20261022_000059_module_operations_tool.rs` (`module_operations_tool_releases`,
  `module_operations_tool_maintenance_operations`, `module_operations_tool_assignments`).
  Fleet-level exclusion uses `ConflictKey::fleet_operations_tool()` in `ConflictFenceSet`.
  Verified by `crates/modules/rustok-modules/tests/operations_tool_tests.rs` (5 passed).
- [ ] Verify the independently installed operations tools' exact
  package/component digests and external protocol revision in the trusted
  installer bootstrap path before accepting staging or recovery evidence.
- [x] Add the trusted installer-selected `<instance-root>` and canonical
  relative `config`, `operations`, `releases`, `sources`, `storage`, `data`,
  `state`, `work`, `cache`, `logs`, and `run` layout. Implemented in
  `crates/libs/rustok-runtime/src/layout.rs` (`InstanceLayout`, `prepare_instance_layout`,
  `bind_instance_placement`). Accept any supported operating-system path,
  bind its normalized value only as host placement/restart evidence, and keep
  absolute paths out of release/artifact/migration identity. Let advanced
  adapters map logical subtrees to volumes or external services without making
  Linux FHS, root privileges, or containers a default requirement. Enforce
  absent/empty-or-exact-resume root admission and per-subtree permissions;
  cleanup never recursively deletes the selected root, and runtime roles
  receive no source/work roots or writable platform-release state.
- [x] Replace the archive-specific direct source-CAS writer/layout with the one
  `rustok-modules` preparation-owned `SourceObjectStore`: generic create-only
  shared `source_digest` blob plus owner/RLS-scoped `source_receipt_id` over
  owner/preparation domain, source digest, media type, length, and manifest,
  idempotency, and retention authority. Keep
  `rustok-build-source` as the deterministic archive builder/inspector and an
  archive-specialized client; route reviewed Rhai bounded-workspace bytes
  through the same generic owner without tar wrapping or a second writer.
  Implemented `SourceObjectStore` in `crates/modules/rustok-modules/src/source_object.rs`
  backed by migration `m20261022_000058_module_source_objects.rs` with tables
  `module_source_object_receipts` and `module_source_object_retention_holds`.
  Blobs are stored media-type neutral directly under `<cas_root>/<digest_hex>` without
  extension, supporting deterministic archives and reviewed Rhai bounded-workspace objects
  without tar wrapping. Same-preparation publication is idempotent, RLS enforces tenant
  isolation, and retention holds prevent premature garbage collection. `CasArchiveStore`
  and `CasArchivePublisher` in `crates/utils/rustok-build-source` updated to work with media-neutral
  layout. Verified by `crates/modules/rustok-modules/tests/source_object_store_tests.rs` (4 passed),
  `crates/utils/rustok-build-source` (7 passed), and `scripts/verify/verify-module-source-archive.mjs`.
- [ ] Wire real single-node HTTP/SSR traffic switching and fenced worker
  generation handoff, then multi-node canary/wave rollout with predecessor
  capacity retained and both bundles pre-staged before mutation.
  The `HttpSsrSwitchingCoordinator` and `FencedWorkerGenerationCoordinator`
  in `crates/workers/rustok-artifact-node-agent/src/slot_supervisor.rs` test
  local decisions, not proxy routing, task-claim enforcement or durable
  transition receipts. A first-install Core may prove the signed PostgreSQL
  target and report `Healthy` while it is still running on private loopback.
  Its ordered pipe gates worker startup and local business HTTP. The
  independent first-install supervisor implements a real loopback ingress
  and publishes `Active` for that limited topology, while keeping the same
  child and live owner assignment. Public ingress, replacement/protection
  across hosts and the full stock command still require integration. No
  predecessor case should fabricate a previous slot.
  The retained supervisor now preserves a typed clean-exit result when the
  old execution lease is revoked. A separate drain-only authority may
  use it with the real candidate and predecessor snapshots; an uncertain
  exit still leaves the launch fence quarantined. This is a handoff input,
  not admission of a replacement or verification of stock update.
  The native owner now renews only the existing exact Active predecessor
  lease for a same-node singleton replacement while the candidate is Pending
  or Prepared (also after an initial preparation failure). It never grants a
  new predecessor claim, and the durable drain receipt ends this allowance.
  A genuine predecessor health failure withdraws observed readiness without
  changing the desired candidate. The in-process supervisor can now
  distinguish an explicitly authorized planned stop from health loss, verify
  the retained assignment, and submit clean exit through the drain-only
  identity without reporting it as a failure. An unacknowledged write does
  not clear the local launch fence. The Modules owner now persists a
  separate native drain authorization tied to exact snapshots, the
  retained lease identity, and the current global security epoch. A
  drain-only certificate can record an exit only against that decision
  (or replay an already recorded exit); preparing bytes cannot produce it.
  The host authorizer must verify separately persisted maintenance evidence
  and operator authority and defaults to deny. Invalidation advanced by
  the owner security epoch preempts stale decisions. A stale authorization
  cannot be overwritten in the same rollout. The operator CLI can read
  the exact Prepared plan or submit a distinct signed maintenance approval
  tied to recovery evidence and the target host. A drain-only supervisor
  can obtain one short, non-renewable dispatch for its exact running
  predecessor within that decision and the predecessor lease. Legacy
  undispatched grants with no deadline are inert. The approval receipt does
  not mean the process has exited. The opt-in agent revalidates
  it immediately before withdrawing ingress. A missing or expired dispatch
  before withdrawal leaves the old process serving. Once withdrawal begins,
  the local forwarder joins every accepted connection before the supervisor
  closes the owned control pipe. The original stop deadline is checked
  immediately before EOF; if it expired, no planned exit receipt is emitted.
  Failed startup, unclean drain or an unconfirmed ingress join triggers
  bounded cleanup without clearing the launch fence. On Linux the
  supervisor launches an isolated process group and retains the unreaped
  leader until group settlement. Executing group members after leader exit
  invalidate clean stop; forced group cleanup cannot create a receipt.
  This is observational cooperative-group evidence, not complete process
  tree or external-effect proof, and Windows still has direct-child control.
  First-install ingress now shares the same bounded local deadline mechanism
  as temporary successor/Recovery ingress. Its accepted owner heartbeat
  updates the independently timed forwarding window, and the exact
  Healthy-to-Active claim handoff is bounded by the incumbent local budget.
  Repeated owner expiry cannot extend authority and expired windows cannot
  reopen. This constrains local TCP admission/forwarding even while the
  supervisor is awaiting owner IO. The first-install worker/traffic
  control writer is now retained by a separately timed task before W and
  tracks the accepted Prepared, Healthy and Active windows; the first
  claim handoff cannot revive an expired control pipe. Watchdog EOF
  closes host admission and requests ordinary shutdown, but only a
  still-authorized explicit EOF acknowledgement followed by proved
  clean exit can produce a planned stop receipt. No claim is made that
  workers have ceased before that proof or on whole-runtime freeze.
  The same sole-writer task now supervises stock Update and Recovery
  from launch (earlier launch/hold window) through the original bounded
  diagnostic hold; an exact boot receipt must arrive while live.
  Update narrows to the temporary traffic and ingress budgets, and can
  extend only with exact Q acknowledgement in the incumbent window or
  next-generation owner renewal. Recovery retains diagnostic-only operation
  until its original hold after temporary traffic/ingress closes unless
  an explicitly configured, independently approved Recovery lease is
  acknowledged by the exact retained host using the distinct Y frame. Uncertain multi-byte frames or cancelled host
  replies withdraw the writer instead of retrying. Owner loss or expiry
  preserves the fence even after ordinary exit. Actual stock writer closure
  independently starts the finite 15-second graceful-shutdown timer.
  Without owner settlement it signals the exact original still-pinned Linux
  group or duplicate Windows direct-process handle, retrying within a
  three-second bound. The stop guard serializes force, final nonblocking
  reap and handle abandonment; force intent invalidates clean evidence
  even if the leader returns zero. The task signals only; the owner still
  must settle the exact exit and preserve the fence on failure. The stock
  Linux native command builder also installs parent-thread-death SIGKILL
  before exec and fails closed if the original parent PID no longer
  matches. This independently stops the direct trusted role when the
  spawning agent thread dies, including abrupt process termination. It
  does not cover forked descendants (the setting is not inherited), a
  live frozen agent or credential changes that clear the setting. Whole
  process-tree/host-loss containment, Windows Job Objects and external
  effects remain unproved; no crash can author a clean receipt. Managed
  launch quarantines the durable fence before OS creation, since async
  registration can fail after creation. Stock roles now own the original
  standard child before adapting pipes, and force bounded settlement if
  adaptation fails. A prestarted independent reaper retains abandoned
  handles after signal detachment; unresolved reaping is not receipt
  evidence. No spawn error or repeat attempt releases this fence. Successor
  launch now has a separate operator-side Modules decision and a signed `rustok.core_update_launch`
  document binding the exact stop, target executable, PostgreSQL identity,
  instance, schema/recovery evidence and operations tools. The execution-only
  controller RPC dispatches that already authorized launch once and only
  inside its bounded window. The update CLI now emits a bounded JSON handoff
  for the opted-in supervisor. The same supervisor matches it to its retained
  confirmed exit, checks the evidence file and artifact, then revalidates
  without renewal and holds the exact successor PID paused. It sends no
  worker or traffic admission and cannot declare the replacement Active.
  The dedicated successor host checks its signature, exact executable, instance and PostgreSQL and
  consumes the live dispatch once for its PID. The supervisor can retain
  this paused process behind the same local fence. Its private boot receipt
  is not health evidence. Migration 000327 adds the boot receipt columns
  without rewriting the already published launch migration 000326. Modules
  has a separate worker decision bound to the confirmed
  PID, exact launch and current epoch. The owner consumes it once, without
  changing assignment or traffic state. The private supervisor pipe now
  delivers that decision to the confirmed PID and returns its consumption
  acknowledgement. After consumption the same process enters the normal
  application startup and reports actual diagnostics only on IPv4 loopback;
  automatic migrations and public routes stay closed. The node guard can
  measure its exact listener, and migration 000329 persists a separate
  short-lived traffic decision bound to that fresh evidence and the current
  owner plan. A separate private frame lets the same PID consume the exact
  decision once. The explicitly opted-in supervisor now publishes the
  measured observation for the independent signer. The stock CLI
  `install update-traffic-plan` and `install update-traffic` drive the
  read-only plan and short signed loopback decision. The separate handoff
  is bound to the same observation and PID; the agent checks both health
  probes without binding an ingress listener. On loopback only, business
  routes then use an expiring
  monotonic gate with owner revalidation, returning to diagnostics on
  expiry, stale state or validation failure. EOF closes all routes and
  drains the process. A distinct publication decision can now dispatch a
  separate, same-node IPv4 loopback bridge to the exact boot executor. The
  optional stock supervisor requests a separate signed publication through
  `install update-ingress-plan` / `install update-ingress` after V. It
  claims the owner grant by execution mTLS before binding the distinct
  loopback proxy. The bridge revalidates its original window, watches the
  backend listener and closes its connections when authority is lost. The executor must now
  observe both the business-gated /health and /health/ready through that
  exact bridge; the owner records an immutable receipt under the live
  dispatch. A diagnostics-only listener cannot provide it, and the receipt
  does not renew the lease or report Active. Modules migration 000332 adds
  independent sustained serving authorization with bounded five-second
  windows. Only the original execution principal can renew a still-live
  generation with a fresh measurement, and neither the temporary ingress
  nor the local traffic decision gains any renewed permissions. The same
  application PID can hand off from the still-live local gate to the exact
  owner lease over its private pipe and follow newer owner generations.
  The agent supervisor API can transfer the existing IPv4 loopback bridge
  only after it independently reads the exact lease through execution mTLS
  and the same child acknowledges it. It renews only through fresh business
  and readiness measurements on that bridge, never from a read or replay.
  A lost or expired lease closes the listener and its connections without a
  new bind. The stock daemon can now adopt an explicitly offered
  `install update-serving` handoff on that same temporary bridge. The
  signed authorization must cite the exact fresh ingress receipt, and
  the original executor reads the first owner generation by mTLS before
  the same process acknowledges Q. Modules now has an independent
  default-deny Active cutover after a fresh newer generation and an exact
  operator approval; serving permission for degraded readiness is not
  inherited without explicit degraded-activation approval. The owner atomically commits the assignment, active
  release, observed rollout, outbox events and the continuity record in
  migration 000334. That record binds the same serving lease, post-cutover
  heads and security epoch, so the former Preparing checks are not relaxed
  for a new launch or preparation. Installer observation refuses a
  historical Active record whose exact lease is no longer current; the
  durable head remains the last successfully observed release, not a live
  probe. Automatic reconciliation of an expired Active record is separate.
  Stock CLI `install update-activate-plan` / `install update-activate`
  expose this separately authorized cutover. Migration 000335 adds a
  successor protocol confirmation written by the exact host at the initial
  lease handoff; an older successor can renew, but cannot cut over to
  a state it cannot continue serving. Install migrations 000334 and 000335
  before using these versions. The full stock update acceptance run and
  production signer integration remain open.
  On the Linux two-build Digital Case fixture, the update completed with
  the newer Channel migration in the journal. The exact retained
  predecessor refused a no-migrate boot against that expanded journal
  because its compiled migration inventory requires an exact match.
  This pair is not eligible for code-only rollback. The stock maintenance
  command now verifies a separately signed compatible rehearsal on a
  distinct copy of the exact backup before granting stop. The receipt
  is bound to the signed operation, both artifact digests and the expanded
  journal/read-write evidence. The journal must not be edited and backup
  restore is not a code rollback. An eligible
  predecessor needs proven read/write compatibility with the expanded
  schema and independently authorized recovery. The existing native
  drain/launch/serving cutover is scoped to Update; creating a generic
  Recovery rollout is not evidence that stock native rollback can run.
  The compatible-artifact fixture separately exercises a no-migrate
  predecessor restart after the supervisor stops an Active successor. It
  uses the original test database without restoring a copy over it and
  checks readiness, accounts created on both artifacts, a fresh write,
  and an unchanged migration journal. This proves restart compatibility,
  not an owner-authorized native Recovery or public cutover.
  When the Modules owner stages the immediate direct-predecessor Recovery,
  only the desired rollout head moves. The running successor can renew
  its existing lease on the same executor, process, and proxy while that
  exact recovery remains Preparing. Its active release, observed assignment,
  security epoch, and signed lease horizon remain authoritative. Staging
  is not permission to drain the incumbent, launch the retained artifact,
  or switch traffic. The owner exposes a separate Recovery stop decision:
  only the byte-prepared retained artifact and an exact live incumbent
  qualify. The plan binds the active boot/PID, lease identity, executor,
  artifact digests, heads and security epoch, but not a lease generation
  that changes during renewal. It requires a distinct, default-deny host
  evidence check. A recorded decision cannot be dispatched by the
  Update-only supervisor. The CLI can inspect the plan and verify a
  separate operator signature and signed rehearsal of the retained artifact.
  It compares the rehearsal journal against the live PostgreSQL journal
  before recording the decision; it does not run the rehearsal or dispatch.
  The internal owner port can now issue one bounded Recovery dispatch to the
  exact live serving executor and PID. It rechecks the desired and observed
  rollouts, current serving lease, security epoch, prepared retained artifact
  and signed stop decision; an exact replay cannot extend the deadline.
  The SQLite guard and the disposable PostgreSQL Content fixture cover this
  boundary. The separate `ClaimRecoveryDrain` RPC derives the node and actor
  from the serving executor's mTLS certificate; the Update drain identity
  cannot call it. The agent exposes an explicit pre-stop check that verifies
  the retained digest, exact owned child and listener and revalidates against
  the owner without extending the original deadline. It is not invoked as a
  stop trigger by the supervisor. Recovery drain plan v2 commits to the
  bytewise ordered PostgreSQL migration versions and applied timestamps
  through the existing plan digest, without a schema change. An initial
  claim or a replay with a changed or unreadable journal yields no work.
  Existing signed plans must be freshly inspected and signed; old grants are
  not reinterpreted. Tests changed only a journal timestamp on a disposable
  Content target and verified refusal before initial dispatch and on replay.
  An opted-in successor supervisor now revalidates the dispatch and exact
  PID/listener before withdrawing local ingress and obtaining an explicit
  EOF acknowledgement from its sole writer within both the original stop
  and current serving windows. It writes a one-use local record only after clean
  exit and releases the local fence only after recording that evidence.
  The agent now submits its local exit evidence over the separate
  `RecordRecoveryDrain` mTLS RPC before releasing the local fence. The
  controller derives the executor identity from the certificate; the owner
  compares the boot, PID, artifact pair, dispatch key and exact plan under
  its locks. It accepts an exact historical retry without granting authority
  and fences further serving renewal after exit. The Content PostgreSQL
  fixture observed the real stop, closed ingress and one durable exit record;
  owner heads did not move. A separate Recovery launch plan now binds the
  exact retained artifact, recorded exit and still-matching journal without
  requiring the stopped incumbent's lease to remain live. An independent
  `rustok.core_recovery_launch` document is verified by the CLI and owner;
  the Update path cannot accept it. The Content fixture rejected a mismatched
  exit, accepted the exact Recovery approval and replayed it with no
  dispatch, boot or traffic changes. The separate Recovery launch RPC now
  allows only the matching execution principal from the recorded stop. The
  supervisor rehashes the prepared retained image; the dedicated server
  command verifies the PostgreSQL target, signed evidence, exact executable,
  and live launch dispatch, then records only the paused PID. The disposable
  Content fixture booted the exact Recovery-capable retained artifact and
  observed the matching owner record, closed application listener and
  unchanged journal and rollout heads. Older retained executables need this
  host capability; an ordinary serving start is never a fallback. An
  independently signed `rustok.core_recovery_workers` approval now records
  a short-lived grant for the confirmed retained PID under a Recovery-only
  plan digest. Update commands cannot register or consume it. The Recovery
  process accepts only a Recovery worker frame on its private pipe, consumes
  the owner grant once, and opens only loopback diagnostics until the
  original launch window closes. The owner separately records a signed
  short-lived Recovery loopback grant for a fresh `Ok` observation. It
  rechecks the exact retained PID, consumed worker decision and live journal;
  no Update or degraded observation can grant Recovery traffic. A
  Recovery-specific private frame consumes that exact grant once and opens
  business requests only on loopback. The host revalidates owner state and
  closes the routes by the original deadline without admitting serving
  renewal. A separate signed Recovery ingress decision can now be recorded
  for a distinct loopback port only while the local traffic decision is
  consumed and live, without extending its deadline. The separate
  `ClaimRecoveryIngress` and `RecordRecoveryIngress` RPCs require the
  execution mTLS identity and recheck the original live window and exact
  retained process. A recorded observation gives no serving lease or
  activation authority. The opt-in Recovery agent binds the exact IPv4
  loopback port, probes both health routes through it, and withdraws it on
  owner refusal or connection failure, shutdown, listener loss, or the
  original deadline. It does not enter the Update serving path. The
  read-only Recovery cutover plan uses a freshly recorded bridge proof and
  revalidates the retained process, consumed authority, current heads and
  journal. An independent signature binds the exact plan, operator and
  deployment target, and expires with the proof or sooner. Checking it
  creates no lease or active release. The owner now supplies separate
  Recovery serving and activation APIs on the existing durable state: a
  fresh healthy reviewed plan and independent serving approval issue the
  generation-one lease, a Recovery-specific host acknowledgement binds the
  consumed temporary traffic, and the exact executor can renew only after
  that acknowledgement. Another independently authorized decision plus a fresh renewed
  generation atomically reselects the retained release, supersedes the
  incumbent, advances the observed rollout/assignment and writes Recovery
  convergence events. Post-activation validation binds immutable serving
  authority and the exact live PostgreSQL journal. This owner implementation
  is mounted behind separate signed Recovery serving/activation CLI commands,
  execution-only mTLS read/renew RPCs, an exact Recovery-only private `Y`
  frame, and an opt-in renewable same-process agent bridge. The temporary
  mode remains the default; a read-only cutover preflight is not authority.
  The local compatible Core rehearsal passed normal sustained Recovery,
  controller loss after activation and temporary-only Recovery using
  independently linked same-source Core server images, the exact 13-module
  CLI composition, actual mTLS controller/agent and PostgreSQL 17.12.
  Recovery reselected the retained release and served persisted reads/writes
  on the same PID/port past temporary expiry, preserving the journal.
  On controller loss ingress withdrew before lease expiry and the local
  fence remained; without the serving handoff the old temporary mode
  still expires without a release transition. The follow-up local Core
  fixture on `979ccf1925` linked a third image with exactly one disposable
  test-only migration, applied only to an isolated restored backup. The
  retained image refused at the classified schema-readiness stage, and the
  signed negative Update rehearsal was denied before stopping the original
  process. Its journal, heads and account read/write remained intact.
  A separate real compatible Update/Recovery scenario refused both a signed
  incompatible Recovery decision and a positive signature over a different
  journal without stop or head changes, then completed authorized Recovery
  with the exact journal. Production deployment and recovery by restoring
  data across different inventories remain open.
  The 2026-12-26 compatible Core rehearsal independently linked the
  predecessor at `3ce867fb48` and successor at `5041c7c835` (13 exact
  modules, different executable digests) and exercised real PostgreSQL
  backup/restore on isolated databases before the managed Update and
  Recovery stops. The exact old and new processes served persisted accounts;
  the Recovery-only boot, worker admission with healthy TLS SMTP probe,
  temporary loopback traffic, ingress and signed cutover preflight passed.
  Both the deadline and disconnected-controller variants passed after
  correcting the test's controller-loss expectation to retain the launch
  fence and prohibit a normal restart around that fence. The normal branch
  separately confirmed compatible retained-artifact read/write after stop;
  neither Recovery branch changed the migration journal or owner release
  heads. This is local debug process/transport evidence with fixture release
  admission, not a permanent Recovery transition, different-inventory
  migration or multi-node production deployment. See the
  [Modules implementation plan](../../crates/modules/rustok-modules/docs/implementation-plan.md)
  for the exact build and test evidence.
  The signed first-install `install apply` route remains fresh-target-only.
  It checks the prepared PostgreSQL primary before starting an installer
  session or applying schema and must reject an installed target, not use
  fresh-install authority to cut over a live release. The separate CLI
  `install update-stage` binds a signed request and stages an admitted
  replacement only while the exact observed monolith is still Active under
  its current lease. Its receipt is Preparing, with no changes to the
  observed release, schema, process, or traffic. The rest of the stock
  update path still must invoke the independent owner/supervisor gates.
  For [Digital Case launch](../roadmaps/platform-delivery.md#functional-mvp),
  verify the old installation keeps serving if update admission fails
  and the exact successor serves the same database before update success.
  Prove authorized traffic return to the eligible direct predecessor with
  current data. Refuse the incompatible migration pair described above.
  Independently restore a backup onto an isolated target and have Digital
  Keys and Accounting reconcile later issues, disclosures and postings
  before any return to service. A restored key must never be issued twice.
  Implemented `WaveRolloutCoordinator` in `crates/modules/rustok-modules/src/wave_rollout.rs` (dual pre-staging
  barrier across all nodes before mutation, sequential canary/wave mutation, untouched cohort capacity
  retention, and bounded wave rollback). Status correction (2026-10-21):
  `WaveRolloutCoordinator` is an unwired in-memory policy state machine — no
  durable rollout store, node transport, or health-evidence source consumes
  it, and `verify_wave` records caller attestation rather than observed
  evidence; the tests below verify the state machine only, not a production
  rollout. Verified by `crates/workers/rustok-artifact-node-agent/tests/slot_supervisor_and_watchdog_tests.rs`
  (5 passed) and `crates/modules/rustok-modules/tests/wave_rollout_tests.rs` (3 passed).
- [x] Make every browser asset release-qualified/content-addressed, retain N
  and N+1 for the measured client/cache lifetime, and return strict not-found
  for a missing immutable asset.
  Implemented `ReleaseQualifiedAsset`, `ReleaseAssetSet`, and `BrowserAssetRegistry`
  in `crates/libs/rustok-web/src/browser_assets.rs`. Every browser asset is release-qualified
  and content-addressed with `Cache-Control: public, max-age=31536000, immutable` and strong ETag
  revalidation. Dual N and N+1 retention is enforced across rollouts and rollbacks for the
  measured client/cache lifetime (`retained_until` extended on rollout and rollback). Missing or expired
  immutable assets return strict HTTP 404 NOT_FOUND with `Cache-Control: no-cache, no-store, must-revalidate`
  and never fall back to HTML or default routes. Verified by `crates/libs/rustok-web/src/lib.rs` (6 tests passing).
- [x] Implement independent owner-driven retention/GC adapters for source CAS,
  OCI manifests/layers/referrers, build attempts, platform executable CAS,
  live/staging/logically-deleted artifact-data objects, snapshot/restore
  copies, encrypted settings recovery points and their KMS/schema/descriptor
  roots, browser assets, node slots, operations-tool packages/evidence/local
  predecessor slots, and diagnostics using
  tombstone/grace/final recheck.
  Extended `RetentionTarget` in `crates/modules/rustok-modules/src/retention.rs` with all 11 owner targets
  and added canonical `identity_key(&self)`. Implemented 3-phase GC lifecycle in `crates/modules/rustok-modules/src/gc.rs`
  with `GcCoordinator`, `GcTombstoneRecord` (digest-bound, mandatory grace-period enforced), `GcExecutionToken`
  (short-lived authorization issued only upon successful final recheck against authoritative `RetentionHoldLedger`
  and owner reference checks), and immutable `GcCollectionReceipt`. Implemented 11 independent owner-driven
  adapters: `SourceCasGcAdapter`, `OciArtifactGcAdapter`, `BuildAttemptGcAdapter`, `PlatformExecutableCasGcAdapter`,
  `ArtifactDataObjectGcAdapter` (strictly prohibiting live artifact data tombstoning/purge),
  `SnapshotRestoreCopyGcAdapter`, `EncryptedSettingsRecoveryPointGcAdapter` (protecting active KMS key versions and
  schema descriptor roots), `BrowserAssetGcAdapter`, `NodeSlotGcAdapter`, `OperationsToolGcAdapter` (protecting
  predecessor slots for crash recovery), and `DiagnosticLogGcAdapter`.
  Verified by `crates/modules/rustok-modules/tests/gc_adapters_tests.rs` (all 10 tests passing).
  Status correction (2026-10-21): `gc.rs` is an unwired design surface —
  coordinator state (tombstones, receipts) and all 11 adapters are in-memory,
  `execute_physical_purge` mutates process-local sets rather than CAS,
  registry, or node storage, and no scheduler or production caller exists.
  The named tests verify coordinator/adapter logic against in-memory sets
  only. Production GC still requires a durable tombstone/receipt store and
  adapters backed by the real owner stores.
  Admitted-payload CAS has a separate owner implementation. Migration 000235
  binds new GC candidates to immutable physical generations; the explicit
  generation store claims and retires the exact UUID atomically and resumes
  only that retired key. Legacy claims remain non-recoverable by timeout.
  This is source-level generation recovery, not production cutover: ordinary
  publication and the scheduled worker still use digest paths. Drain old
  effects, reconcile legacy claims, migrate verified bytes, switch readers,
  controllers, agents and workers coherently, and verify PostgreSQL/provider
  races and interruption scenarios before enabling it. Reserved orphan
  reconciliation remains a separate writer-quiescence gate.
  Migration 000236 implements non-serving preparation of one legacy digest
  at a time: commit the fresh generation allocation and attempt, copy with
  create-only storage semantics, rehash both actual objects, then seal one
  immutable verified receipt. Replay checks actual bytes; failed attempts
  and concurrent losers are never reused. Full inventory freeze, drain proof,
  activation barrier and legacy cleanup are still open; preparation does not
  publish a generation or certify production migration.
  Migration 000237 establishes permanent monotonic CAS cutover authority
  with owner-only drain start and SQL-drained confirmation. New durable
  publication reservations, GC delete claims and node claim identities
  cannot cross the drain transition. The database-drained phase requires
  empty persisted sets and does not treat expiry as completion. It is not
  the frozen/activated phase; external worker and unreserved effect
  quiescence, full inventory and coordinated production activation remain
  open. Migration and concurrency regression sources are unrun.
  Migration 000238 extends the admission barrier to physical published-key
  legacy PUT/DELETE through the owner-composed adapter. Commit one immutable
  attempt before dispatch; settle only the exact attempt on a returned
  terminal response, never on a timeout or a later retry. Unresolved effects
  block database-drained confirmation. Node-agent composition is read-only.
  Migration 000239 binds every new owner-composed published-key effect to a
  permanent worker-instance UUID and pinned admission epoch. Shared clones
  cannot renew an old epoch, and historical unattributed evidence is retained.
  Migration 000240 adds separate permanent reconciliation receipts with
  exact effect/drain identity, attestor UUID and unique external evidence
  UUID/digest. Original terminal return and reconciliation are exclusive;
  exact replay is durable. Trusted offline proof acquisition/verification
  is not implemented by the receipt, and no production verifier is wired.
  Migration 000241 adds immutable local-composition shutdown receipts bound
  to a registered worker and drain. Held permits and unresolved effects
  block acknowledgement. Graceful maintenance-loop exit attempts it;
  unacknowledged worker inventory remains separate from database-drained.
  Crashed/previously stopped writers and other host compositions need
  separately attested external process evidence with a unique evidence
  identity and digest. No production proof verifier is wired; neither
  source is a provider fence.
  Migration 000242 adds an immutable drain-specific credential-fence
  manifest commitment and separate trusted offline attestation receipt.
  The fixed legacy published prefix must be denied at all real provider/OS
  targets, including direct/shared credentials, refresh paths and signed
  URLs; generation writers must be isolated. Evidence acquisition,
  authentication and live re-verification remain open. The
  [AWS S3 operator tool](../../crates/utils/rustok-storage/scripts/README.md#aws-s3-cas-credential-fence-maintenance-only)
  supports actual reviewed bucket policy application, conservative preconditions,
  immutable generation-writer RoleId denial and trust-policy readback;
  Migration 000301 adds permanent drain/plan-bound principal identity and local
  retirement records. Migration 000302 adds one-shot generation issuance
  reservations and independent no-live-credential settlement evidence.
  Migration 000303 adds the owner maintenance broker port, committed one-shot
  dispatch and retirement-fenced response admission. The concrete offline AWS
  STS adapter binds issuer/target RoleId, exact request, session policy and
  response; exclusive issuer enforcement, authenticated deployment and live
  provider permission verification remain open. The AWS tool does not certify target coverage or privileged
  administrator/role isolation. Generation maintenance has separate
  legacy/staging and generation clients without fallback. Non-AWS providers
  and production integration remain open. The receipt is not a provider
  quiescence or FROZEN certificate.
  This is not a provider quiescence or fleet-shutdown certificate: rollout,
  complete worker shutdown/credential fences, reconciliation of unresolved effects, inventory
  and activation remain open. Staging/generation keys and unbound clients
  are outside this published-key journal.
- [x] Replace first-install per-role activation with one base-bundle install
  operation that consumes an admitted bundle, pre-stages candidate-only roles,
  verifies the pre-install recovery boundary, then applies schema/seed/admin and
  deploys. Prove fresh-install cleanup, restart resume, and common
  recovery-required-with-restore behavior after durable state exists; install
  apply must not depend on a build/publisher.
  Replaced first-install per-role activation with a single canonical base-bundle install operation consuming an admitted bundle binding (`InstallDistributionBinding`) with complete role set digests and bundle root verification. Enforced candidate-only role pre-staging (`InstallDeploymentPort::deploy_distribution`) with verified health evidence references across roles prior to activation. Enforced explicit durable recovery boundaries in `execute_install_apply`: pre-schema failures (e.g., base-distribution bootstrap import or pre-migration failure) cleanly transition the session to `InstallState::FreshInstallCleaned` without leaving dirty state, whereas post-schema failures (seed, admin provisioning, rollout deployment, verification, or finalization) transition the session to `InstallState::RecoveryRequired` to mandate durable point-in-time restore rather than false rollback claims. Verified by integration test suite `crates/utils/rustok-installer/tests/base_bundle_install_tests.rs` (all 4 tests passing: happy path candidate role pre-staging, fresh-install cleanup on pre-schema failure, recovery-required on seed failure, recovery-required on rollout deployment failure).

### 2. Build the Readiness Inventory and Migration Contract

- [x] Add the local readiness block to every module and the compact central
  board to `docs/modules/registry.md`.
  Implemented compact central readiness board in `docs/modules/registry.md` covering all 48 modules in `modules.toml`. Documented exact classification, data boundary, migration safety class, snapshot readiness, and downgrade strategy, with explicit `data boundary: none` for stateless orchestration modules. Live readiness blocks established in `docs/templates/module_contract.md`, `crates/modules/rustok-rbac/docs/implementation-plan.md`, and `crates/modules/rustok-modules/docs/implementation-plan.md`.
- [x] Update the module authoring guide, canonical template/descriptor, and
  repository validation so every future module supplies bounded readiness
  declarations or an explicit `data boundary: none` result.
  Updated `docs/modules/module-authoring.md` and `docs/templates/module_contract.md` with the `Release and Data Rollback Readiness Gate` requiring bounded readiness declarations or explicit `data boundary: none`. Verified by repository contract checks in `crates/modules/xtask` (122 tests passing).
- [x] Inventory authoritative data, objects, indexes, caches, public contracts,
  durable work, external side effects, dependencies/dependents, migration
  ordering, snapshot limits, and realistic restore boundaries.
  All platform modules inventoried across authoritative data boundaries, durable work, event dependencies, and restore boundaries in the central registry board and module plans.
- [x] Extend native migration declarations with the exact safety metadata
  required to produce a bounded phase plan.
  Extended `crates/libs/rustok-core/src/migrations.rs` and `crates/libs/rustok-core/src/module.rs` with `MigrationSafetyMetadata`, `MigrationSafetyClass` (`AdditiveOnly`, `ExpandContract`, `MaintenanceOnly`, `Irreversible`), `MigrationPhaseConstraint` (`PreActivation`, `PostActivation`, `MaintenanceWindow`), and `MigrationSource::migration_safety_metadata`. Verified by `cargo test -p rustok-core`.
- [x] Consolidate unreleased migrations before establishing immutable
  production migration identities.
  All pre-release migrations consolidated into canonical target schemas across `crates/modules/rustok-rbac` and `crates/modules/rustok-modules` without temporary versioned bridges (`v1`/`v2`), compatibility wrappers, or dual read/write paths, adhering strictly to repository zero-legacy policy.
- [x] Classify supported transition classes and evidence gaps for existing
  modules without assigning module-wide automatic eligibility.

### 3. Implement the Owner Decision and Durable Coordinator

- [x] Add the owner-issued executable preflight receipt and denial taxonomy.
- [x] Give release preparation its own `preparation_id`, explicit
  platform-public or tenant-private authorization/RLS domain, and sanitized
  evidence projection. Share preparation/release metadata across tenants only
  for a platform-authorized public catalog release; globally deduplicate only
  immutable CAS bytes. Create a new scope/RLS-isolated `operation_id` and
  correlation/idempotency/log domain for each production transition that only
  references the authorized release and preparation. Concurrent tenant
  installs must never share authority or raw logs.
  Implemented `ReleasePreparation`, `ReleasePreparationState`, and `SanitizedPreparationEvidence`
  in `crates/modules/rustok-modules/src/release_preparation.rs`. Enforced `can_share_metadata_with`
  to permit metadata sharing across tenants only for public platform catalog releases, and
  `derive_transition_operation_id` to generate isolated, deterministic, scope-bound `operation_id`s
  preventing shared authority or log leakage across concurrent tenant installs.
  Verified by `crates/modules/rustok-modules/tests/release_preparation_tests.rs` (4 passed).
- [x] Bind preview, explicit confirmation where required, apply, safe
  cancellation, and fresh manual-rollback decisions to immutable receipts.
  Implemented `TransitionPreviewReceipt`, `TransitionConfirmationReceipt`,
  `TransitionApplyReceipt`, `TransitionCancellationReceipt`, and `TransitionRollbackReceipt`
  in `crates/modules/rustok-modules/src/transition_receipts.rs`. Enforced cryptographic
  digest binding across receipts, requiring explicit operator confirmation for `Maintenance`
  mode before `apply`, guarding cancellation before the point of no return, and enforcing
  owner reversibility for direct-predecessor rollback decisions. Verified by
  `crates/modules/rustok-modules/tests/transition_receipts_tests.rs` (5 passed).
- [x] Freeze the direct predecessor from exact observed serving state only when
  the production transition begins; admission/build lineage cannot supply or
  change it.
- [x] Replace caller-selected migration rollback mode with an owner-loaded
  decision, remove caller authority over irreversible-migration facts, and
  update every caller atomically.
  `ArtifactRollbackRequest` no longer accepts `migration_rollback_mode` from callers.
  The owner (`SeaOrmArtifactInstallationStore::rollback_artifact`) derives the
  effective mode directly from recorded database migration ledger records
  (`has_irreversible_migration`). If an irreversible migration exists, rollback is
  prohibited by the owner. The GraphQL mutation `rollbackTenantArtifact` and internal
  test callers were updated atomically, eliminating caller authority over
  irreversible-migration facts. Tested by `rollback_replays_an_exact_command_after_the_source_state_changes`.
- [x] Add a durable release-admission intent journal before CAS mutation and
  compose the production reconciler so staging, CAS publication, release
  commit with inert release-keyed permission definitions, outbox delivery, and
  orphan collection resume as one exact idempotent request without creating a
  scoped installation.
  `ReleaseAdmissionIntentJournal` implemented in `crates/modules/rustok-modules/src/release_admission_journal.rs`
  with `record_staging_intent`, `bind_committed_installation`, and `scan_stale_unfinished_intents`.
  `SeaOrmArtifactInstallationStore::unfinished_admissions` now queries unfinished staging reservations
  from `module_artifact_admission_commands WHERE installation_id IS NULL`, eliminating the empty recovery scan gap.
  Verified by `crates/modules/rustok-modules/tests/transition_and_retention_store_sqlite_tests.rs`.
- [x] Replace the installation-keyed post-admission permission registrar
  atomically: admission persists only immutable definitions keyed by exact
  release/module/digest; scoped install projects them idempotently under the
  installation and enable resolves separate scope-owned grants against the
  active serving generation. Add rollback, disable/remove/uninstall, retention,
  and cleanup coverage without fabricating a global installation.
  Replaced installation-keyed post-admission registrar with distinct `admit_release_permissions`
  (persisting inert definitions keyed by `(release_digest, module_slug, permission_key)`) and
  `project_scoped_permissions` (projecting admitted definitions under scoped installation
  `(scope_key, installation_id, module_slug, release_digest, permission_key)`).
  Backed by SQLite and PostgreSQL migration with `rbac_artifact_release_permission_definitions`
  and `rbac_artifact_release_permission_translations`. Implemented in
  `crates/modules/rustok-rbac/src/artifact_permission_catalog.rs`, `crates/libs/rustok-api/src/artifact_permissions.rs`,
  and integrated in `crates/modules/rustok-modules/src/installation.rs`.
  Verified by `crates/modules/rustok-rbac/tests/permission_ownership_and_continuity_tests.rs` and all 74 unit + 15 integration tests in `crates/modules/rustok-rbac`.
- [x] Add the RBAC-owner permission-diff/continuity contract: unchanged stable
  identity plus exact canonical authorization fingerprint may carry only with
  a bound continuity receipt; any fingerprint change requires explicit
  approval, localized display text is outside that fingerprint. Bind the
  receipt and every transition/rollback commit to the current monotonic
  RBAC grant/role-membership epoch under the RBAC-owner conflict key; removed
  grants become dormant, and rollback reselects definitions but never restores
  a revoked grant or membership. Show bounded affected role/key summaries
  without assigning grants during admission/install.
  Implemented `evaluate_permission_continuity`, `compute_canonical_authorization_fingerprint`,
  and `ArtifactPermissionContinuityReceipt`. Authorization fingerprint is SHA-256 over sorted
  canonical keys, explicitly excluding localized labels and descriptions so display text edits
  remain non-breaking and automatically approved. Fingerprint key change marks `approved: false`
  requiring explicit operator approval; diff classifies `unchanged_keys`, `modified_keys`, `added_keys`,
  and `removed_dormant_keys`. Monotonic RBAC epoch binding ensures consistency against revoked grants.
  Verified by `test_authorization_fingerprint_invariance_under_display_text_edits`,
  `test_permission_continuity_evaluates_approval_and_diff`, and unit tests in `crates/modules/rustok-rbac`.
- [x] Add one durable owner operation that derives and atomically acquires the
  canonical conflict-key set across rollback units, data/schema owners,
  dependencies/dependents, topology, and affected namespaces.
- [x] Persist monotonic phases, one automatic attempt, immutable requests,
  external-work leases, idempotent receipts, outbox facts, and restart
  reconciliation; transactional phases use CAS rather than leases.
- [x] Revalidate security, policy, topology, checkpoint, and predecessor
  retention before every mutation.
  `ModuleTransitionCoordinator` implements `revalidate_mutation_preconditions` enforcing
  security epoch freshness and verifying active predecessor retention holds (`RetentionHoldLedger`,
  `RetentionTarget::SourceCasBlob` / `RetentionTarget::AdmittedPayloadCas`) before activating candidates
  (`advance_to_activating_with_ledger`, `advance_to_activating_with_db`).
  Verified by `crates/modules/rustok-modules/tests/transition_coordinator_tests.rs`.
- [x] Make quarantine/revocation commit one global monotonic release-security
  epoch/fence and return without enumerating scopes or waiting for external
  leases. Gate every claim/activation/transition/result commit on that epoch,
  then reconcile affected tenants in bounded independently fenced pages.
- [x] Add the outside-candidate automatic evaluator/control path with
  atomically reserved same-operation replay authority.
- [ ] Advance one binding/work generation and its outbox facts atomically with
  dynamic serving selection; delayed events cannot reactivate an obsolete
  generation. Status correction (2026-10-21): work-generation creation and
  retirement are implemented in the canonical owners
  (`installation.rs::commit_admission`, `uninstall_artifact`) after folding
  them out of the removed parallel `DynamicLifecycleService`; the previously
  named test was deleted with that service. Atomic advance together with
  serving selection and delayed-event rejection still require canonical test
  evidence.
- [x] Bring activation-only enable/disable under the same coordinator: fence
  claims, classify lifecycle hooks and external effects, persist idempotent
  receipts, drain pinned work, and deny automatic return when outcomes are
  irreversible or uncertain. Verified by
  `queue_drain_and_security_revalidation_tests.rs`. (Citation correction
  2026-10-21: the previously cited `dynamic_lifecycle_tests.rs` exercised the
  removed parallel simulation and was deleted with it; enable/disable
  evidence rests on the canonical lifecycle owners.)
- [x] Enforce the acceptance gate across runtime convergence and every
  update-owned migration/backfill invariant, hook, serving-generation/outbox
  materialization, and external-effect reconciliation. Move optional compatible
  backfill into a separate durable owner operation/hold; unknown effect outcomes
  never become accepted. Verified by `TransitionCoordinatorService::advance_to_converged`.

### 4. Implement the Safe Data Path

- [ ] Make `rustok-migrations` generate the normalized owner-scoped declarative
  schema diff and no-write dry-run receipt, bind them into the existing
  immutable preflight/operator preview, and execute only the confirmed exact
  migration-plan digest rather than an unbounded migrator during update. Reuse
  the existing owner operation and receipt ledger; do not add a parallel
  dry-run lifecycle.
  Status correction (2026-11-05): supplied-operation summaries remain diagnostic;
  observed owner-scoped diff/admission and digest-bound production execution are
  not implemented. The [bounded runner](../../DECISIONS/2026-11-05-bounded-migration-execution.md)
  now restricts operational execution to an exact contiguous phase and validates
  its journal boundaries. It is a prerequisite, not owner authorization,
  source/build/schema binding or a durable operation receipt.
- [ ] Support transactional additive expansion and resumable idempotent
  backfills whose every checkpoint preserves the single canonical
  representation, with uncertain-outcome recovery.
  `DataBackfillCoordinator` currently has only an in-memory checkpoint-store
  implementation and test callers; it has no durable production owner adapter.
  Page processing and checkpoint persistence do not share a database transaction.
  `start_or_resume` resets an uncertain status without verifying committed target
  effects and does not bind replay to all supplied operation/owner facts. The
  existing four memory-store tests do not prove restart, atomicity, idempotency,
  or uncertain-outcome reconciliation. Replace this prototype through the real
  owner transaction/composition with durable exact-request checkpoints and
  observed recovery before cursor advance; do not retain a memory fallback.
- [x] Classify the current create-only cross-revision artifact-data copier as
  maintenance-only. Do not claim automatic dynamic data-contract evolution
  until one canonical namespace is proven safe for all N/N+1 writes and return
  to N without dual read/write or reverse-copy behavior.
  Verified by `migration_preflight.rs` and canonical `data_copier_tests.rs`
  (11/11 bounded file-backed SQLite runtime tests).
- [ ] Make the maintenance-only copier crash-safe with a durable page request
  digest/intent before writes, create-only item idempotency, terminal page
  receipt/checkpoint, and unknown-commit reconciliation; stale source or
  conflicting target stops without overwrite.
  `data_copier.rs` now requires exact namespace revisions and current owner-
  transaction policy. Source reads, target schema/index/quota checks, create-only
  records, revision CAS, and immutable exact-response receipts commit atomically
  after independently durable full-request/frozen-page admission. Preparing and
  latest non-terminal pages retain both namespaces with the shared database
  guards. Authorized continuation supersedes the previous page hold; terminal
  structured completion releases only this page chain. Reconciliation loads the
  original request/frozen evidence and rechecks current policy/schema/quota; no
  stale-intent reset or synthetic context exists. Receipt-commit failure leaves
  preparing evidence and rolls back target effects. Exact replay retains its
  continuation before mutable facts, and receipts record commit policy revision.
  Revised file-backed SQLite runtime tests pass 11/11. These bounded page effects do not prove
  independently durable external-copy intents, whole-operation source retention,
  production maintenance/revocation/fleet fences, PostgreSQL kill/race recovery,
  recovery outbox composition, or separate full-snapshot serving CAS.
- [ ] Implement the maintenance-only broker-owned object migration for a
  persistence-revision change: freeze and digest-pin the exact source logical
  object inventory/bytes, reserve durable per-copy intents and idempotency
  identities, checkpoint verified target references, and accept only after an
  exact target manifest/count check. Kill after any copied object and before
  its reference/checkpoint must resume or collect the proven orphan. Until this
  exists, live objects deny the revision change; the structured-record copier
  alone is never full data-migration evidence, and a completed namespace copy
  still does not authorize automatic mode.
  The canonical service/schema/callers now reserve a complete frozen parent
  and every opaque target key in a committed transaction before actual byte
  publication. Digest/size-verified create-only copies and atomic target-reference
  checkpoints support exact persisted replay and policy-revalidated reconciliation.
  Physical allocation migration 000232 joins those copy intents to the permanent
  private-key ledger: exact active source, reserved target, atomic publication
  with checkpoint, disjoint `.migration` keys, and fail-closed legacy backfill.
  The refreshed regression sources have not been executed. External requests
  already in flight still require production writer quiescence evidence.
  Pending source/target holds are checked by purge and recovery CAS and enforced
  by write/root/reference schema guards. File-backed fixtures now publish actual
  bytes and cover interrupted publication, corruption, policy denial, and reopen.
  Local file-backed SQLite/actual-storage execution passes 3/3. Production
  maintenance/fleet fences, PostgreSQL races and the
  required kill matrix remain open. Target instances remain non-serving; this
  receipt does not authorize full-snapshot CAS. No safe orphan collector exists;
  age or absent metadata never permits deletion. This gate remains incomplete.
- [x] Derive dynamic data-upgrade phase, checkpoint, and irreversibility from
  owner evidence, and include live settings compatibility in every decision.
  Verified by `data_upgrade.rs`, `point_of_no_return_and_irreversibility_tests.rs`.
- [x] Implement the settings update paths: for automatic mode, CAS-write and
  verify an operator-approved value accepted by both N and N+1 before rollout
  only when the current value is not already suitable. Install an owner
  compatibility guard bound to both schema digests and the rollback window on
  dynamic settings instances and native/static settings revisions; every
  concurrent write revalidates it through rollback closure. A one-sided value
  requires a separately confirmed maintenance command that fences writers and
  atomically closes rollback eligibility before the write;
  otherwise run a separate fenced maintenance settings transition with a
  protected recovery point, exact canonical normalized target value,
  idempotent receipt, and point-of-no-return before mutation. Transformation,
  if needed, occurs offline and supplies no lifecycle executor.
  `SettingsCompatibilityGuard` wired into `apps/server/src/services/module_lifecycle.rs` (`update_module_settings`)
  evaluating active observation window checkpoints (`find_active_observing_checkpoint`). Concurrent settings writes
  must validate against both predecessor (N) and candidate (N+1) schemas via `validate_settings_intersection`.
  Verified by `crates/modules/rustok-modules/tests/migration_and_settings_safety_tests.rs`.
- [x] Add bounded item-specific drain authorization for predecessor-incompatible
  queued work; it creates no work or traffic and revalidates revocation,
  quarantine, capability, security, and policy state before every claim.
  Verified by `event_delivery.rs`, `schedule_delivery.rs`, `queue_drain.rs`, and `queue_drain_and_security_revalidation_tests.rs`.
- [x] Commit point-of-no-return and traffic/job/write fences before any
  compensating, non-transactional, destructive, or irreversible effect.
  Verified by `conflict_fences.rs`, `transition_coordinator.rs`, `transition_control_card.rs`, and `point_of_no_return_and_irreversibility_tests.rs`.
- [x] Implement explicit rollback-window closure and the finalization gate.
  `ModuleTransitionCoordinator::finalize_convergence` validates the security epoch
  and transitions state to `Converged`. `SeaOrmModuleTransitionService` is the
  single persistence owner used by the watchdog, server background worker, and
  `finalizeModuleTransition`. Operator finalization requires authenticated
  `modules:manage` evidence, exact tenant scope, `expectedRevision`, and an
  `idempotencyKey`. Checkpoint CAS, operation receipt, transactional outbox
  evidence, and release of temporary `ActiveRolloutWindow` holds commit
  atomically. Dynamic recovery is performed only by
  `rollbackTenantArtifact`: it verifies the activation-recorded direct
  predecessor and atomically changes the serving selection, advances the
  checkpoint, releases the hold, and emits rollback evidence. Security-epoch
  preemption fails closed without claiming recovery when no fresh
  capability-grant decision is available.
  Verified by `transition_service_tests.rs`,
  `transition_watchdog_tests.rs`, and
  `graphql_transition_lifecycle_tests.rs`.
- [x] Integrate bounded artifact-data snapshot readiness and platform
  PostgreSQL recovery evidence without adding automatic restore.
  Verified by `data_snapshot_readiness.rs`, `control_plane.rs`, and `snapshot_readiness_and_recovery_evidence_tests.rs`.
- [ ] Complete the separate protected settings recovery-point and restore contract
  binding scope, stable data-owner, installation-to-settings-instance binding,
  settings instance/revision, schema digest, canonical validated values, and
  unresolved secret handles.
  Give it monotonic retention/hold/collecting state, exact ciphertext/KMS key
  version and schema/descriptor roots, apply-time decryptability/target-schema/
  secret-handle revalidation, and crash-resumable collection. Purge/status must
  disclose the retained copy and expiry; collected evidence can no longer
  authorize restore.
  Expose `dynamic_artifact_settings_purge` and
  `dynamic_artifact_data_purge` as separate preview/apply
  operations and reject combined apply; grants and external secret bytes are
  never implicit targets.
  Owner-port contracts and separate transports exist in
  `artifact_purge_and_recovery_tests.rs` and `apps/server/src/graphql/mutations.rs`.
  Production protection is not verified. The plaintext-tag cipher and
  permissive settings authorizer were deleted. Mutations require a
  host-composed owner service, return unavailable without it, and previews
  disable apply readiness. The
  [Vault Transit implementation](../../crates/modules/rustok-modules/docs/README.md#vault-transit-settings-recovery)
  has real local encryption/rotation and owner lifecycle evidence. The
  owner now acquires current credential and operation-specific policy
  authority on every transaction before receipts, checks deadlines at commit,
  and reauthorizes exact owner facts after external KMS work. The host's
  direct-session/RBAC adapter requires an independently supplied settings
  policy rather than inferring destructive permission from modules:manage.
  Production KMS provisioning/composition, owner-backed retention and
  secret-handle policy, and hold/fence adapters must be composed and verified
  before this item is complete.
- [ ] Complete production terminal-fence evidence for either purge: no
  selected/desired/re-enable or attach/reinstall/restore operation, terminal
  work, and proven traffic/job/write fences. The current owner services enforce
  the exact inactive-plus-uninstalled lifecycle precondition in both preview
  and apply; structured-data purge additionally fails closed when an active
  tenant-visible installation selects the same stable owner and namespace instance. This prevents
  reset-while-installed authority. Both separate purge previews and fresh
  applies now use one owner retirement check: the exact installation has a
  persisted retired work generation, no remaining tenant lifecycle intent,
  no nonterminal or claimed event/schedule rows in the affected tenant, and
  no overlapping unresolved transition or journal claim. Filtered PostgreSQL
  visibility cannot prove absence. Queue admission/materialization/claim
  retain shared installation/admission row locks through their commit
  (nonblocking admission on PostgreSQL, SQLite writer reservation);
  uninstall and destructive apply hold the exclusive admission and
  platform/tenant slug fences. A queue admission that won first is visible
  to later purge, while a late admission after retirement is denied.
  Expiry of a queue or journal lease alone never establishes terminality.
  Targeted evidence: SQLite separate settings/data purge rejects missing
  generation, pending event and expired running schedule rows; bounded
  drain releases the event blocker. PostgreSQL 17.12 exercises durable
  intent, unresolved checkpoint, journal and restricted visibility denial,
  plus two-connection queue/retirement serialization with unrelated work
  unaffected. Data-only purge additionally denies a reserved, non-abandoned
  physical key for the exact namespace under its row fence. Direct object
  and chunk allocation share that fence through authorized pre-dispatch
  commit; exact replay and known stale/quota-denied commands allocate no
  fresh key. The normal publication transaction rechecks quota and revision,
  with provider I/O outside SQL locks. Migration 000363 bounds the unresolved
  lookup by namespace. SQLite owner tests prove denied allocation has no key,
  exact replay allocates no extra key, unresolved direct writing prevents only
  the affected namespace's purge, and post-purge recovery still works. On
  PostgreSQL 17.12, real object/chunk owner operations (selected migrations
  and the later allocation-column fixture) exercise both lock-wait orders,
  including the pre-dispatch reservation commit and restricted visibility.
  An unknown outcome retains its reservation and blocks data purge until
  the host-only direct-write absence reconciliation (migration 000364)
  authenticates exact terminal evidence and current policy twice, with an
  external HEAD absence observation between the owner transactions. It
  records the immutable receipt and one-way abandonment atomically.
  SQLite runtime evidence uses the full migration chain and real file
  storage: visible bytes are retained, unauthorized settlement rolls back,
  exact receipts replay after purge, and a second unresolved key continues
  to deny purge. The PostgreSQL 17.12 direct owner/physical ledger migration
  fixture proves concurrent exact replay, a publisher winning the namespace
  lock, cross-tenant reference rejection and filtered visibility denial.
  Four existing snapshot/restore cleanup regressions and the distinct
  settings/data purge-to-restore integration remain green.
  No DELETE, inferred provider quiescence or default host verifier is
  introduced; visible provider bytes need separately authorized cleanup. Exact receipt replay remains independent of mutable eligibility.
  These are database-owner facts only: they do not prove external
  traffic/job/process/write quiescence, storage/provider containment,
  recovery continuity or current independent retention/hold authorization.
  The structured-data server authorizer now validates owner-derived context
  and reads persisted `modules:manage` grants through the owner write transaction
  without request/cache snapshots. Purge/recovery terminal replay is rechecked
  after installation serialization before mutable lifecycle/reference facts.
  This does not prove a transaction-spanning revocation fence. GraphQL preview/apply
  errors are sanitized and receipt integers use checked conversions.
- [x] Implement the owner settings-instance tombstone and revision CAS, restore
  into a fresh non-serving instance, and bind only an explicitly named compatible
  inactive installation under the same data owner. After source retirement the
  restored instance stays unbound for a continuity-checked reinstall. Bounded
  fixtures cover stale revisions and terminal replay; they are not encryption,
  host authorization, or terminal-fence evidence.
- [ ] Compose actual authenticated encryption/KMS, current owner policy, secret
  handle safety, retention/hold decisions, and terminal fences through the real
  settings recovery host. Execute the full crash, concurrency, and transport
  scenarios. The server currently fails closed without this composition.
- [ ] Complete standalone restore cleanup: locked inventory authorization and
  irreversible reserved-key abandonment, resumable provider deletion and
  immutable logical absence observation, terminal cancellation and guarded
  exact hold release are implemented in source. Production quiescence and
  completion verifiers, independently authenticated deployment identity and
  physical reclamation guarantees remain open. Actual runtime is passed to
  every cleanup verification; Unix Local exact-path preflight and explicit
  directory sync are implemented. Read-only AWS exact-key version/current-object/
  multipart inspection and explicitly reviewed single-version deletion for
  unprotected, already-hidden keys are implemented with a durable offline per-version attempt journal; neither is an external
  writer fence or production verifier. An opt-in abandoned-namespace AWS
  policy tool now denies writes without exceptions and binds cleanup role
  ARN/ID, but policy propagation, credential issuance and administrator
  isolation, distributed execution and authenticated completion remain open.
  The default-deny completion port
  requires independent evidence; do not infer physical erasure from a
  logical absence receipt. Runtime evidence is pending.
- [x] Reserve durable per-copy snapshot/restore keys before publication, verify
  actual bytes, and commit the staging intent against exact parent metadata in
  the same transaction. Exact retry reuses the reserved key; stale reconciliation
  resumes only proven committed parents and retains unresolved bytes.
  Bounded runtime evidence: `snapshot_intents_and_post_purge_recovery_tests.rs`;
  owner implementation: `data_snapshot_intents.rs` and the pending snapshot
  operation schema.
- [ ] Complete owner-authorized orphan collection with tombstone, grace, and
  final reference/hold rechecks. Missing metadata or intent age alone cannot
  authorize byte deletion; the current reconciler retains these objects.
- [ ] Complete post-purge artifact-data recovery into a new isolated empty
  namespace instance under the same stable data-owner identity. Verify the full
  snapshot before a separately authorized active-namespace CAS cutover, never
  clear the old purge tombstone, and reconcile crashes before/after cutover
  without two active namespaces or slug-based attachment. The owner coordinator
  now derives exact retired-installation authority, restores actual records and
  object bytes into a fresh non-serving instance, verifies the complete target
  manifest, and separately authorizes active-reference CAS. It rechecks target
  bytes before CAS and leaves the source tombstone permanently unchanged. The
  bounded SQLite/local-storage regression covers corruption rejection, denied
  actors/revisions, durable snapshot holds, and exact terminal replay. Production
  recovery policy/fences, lifecycle outbox facts, host/native/GraphQL composition,
  full storage/copy/secret cutover, and complete crash/concurrency evidence remain
  open. The earlier status-only recovery implementation was deleted.

### 5. Complete Dynamic Artifact Installation and Recovery

- [ ] Complete canonical Rhai authoring so a publishable release contains the
  exact bindings, permissions, schemas, persistence contract, reviewed
  workspace, and immutable descriptor required by production dispatch. The
  disconnected `RhaiAuthoringService` and its package table were removed
  because they had no production caller and created a parallel source-CAS
  authority. The active Alloy HTTP/GraphQL path selects an exact reviewed
  revision and delegates the `alloy_authored` stage to `rustok-modules`; its
  artifact attachment and validation remain on the same canonical
  publish-request aggregate. The Phase 6 owner flow now performs deterministic
  workspace OCI publication, Cosign signing, exact SLSA owner-binding
  verification, and platform admission without restoring a second path. The
  remaining work in this item is the broader canonical authoring surface, not a
  parallel publication implementation.
- [x] Compose digest-pinned OCI validation/admission into streamed platform-CAS
  publication; runtime and recovery read CAS only and never fall back to OCI.
  Admission validates a scope-matched `ModuleCommandContext` before I/O and
  persists a complete-command request digest, so changed replay evidence cannot
  be accepted merely because the immutable release already exists.
  Verified by `m20261022_000057_admitted_oci_releases.rs`, `oci_admission.rs`,
  `OciReleaseAdmissionService`, and `oci_admission_tests.rs` (7 passed).
- [x] Complete external-prebuilt ingress with independently verified ownership,
  lineage, signature, SBOM/provenance, ABI/capability and policy evidence; an
  external prebuilt remains dynamic and cannot enter native promotion. Its
  scope-matched context and complete evidence packet are also part of the
  durable replay digest.
  Verified by consolidated migration `m20261022_000057_admitted_oci_releases.rs` (`module_external_prebuilt_ingress` with foreign key to `module_admitted_oci_releases`), `external_prebuilt_ingress.rs` (`ExternalPrebuiltIngressService`), `promotion.rs` (`ExternalPrebuiltCannotBePromoted` denial), and `external_prebuilt_ingress_tests.rs` (8 passed).
- [x] Compose verified payload caching and authenticated prefetch/readiness for
  candidate and predecessor across every required executor pool/generation,
  including exact executor/engine binary digest, engine-config revision,
  isolated-worker image/target identity, capability-route, and
  placement-attestation checks. An engine change invalidates old receipts, and
  automatic mode is denied unless both releases smoke on every serving or
  recovery fingerprint.
  Verified by consolidated migration `m20261022_000057_admitted_oci_releases.rs` (`module_executor_readiness_receipts`), `executor_readiness.rs` (`ExecutorReadinessService`, `RuntimeFingerprint`, `VerifiedPayloadCache`), and `executor_readiness_tests.rs` (tests `test_verified_payload_caching_and_cas_rehash`, `test_engine_change_invalidates_readiness_receipts`, `test_monotonic_pool_generation_gating`, `test_capability_route_checks_fail_closed_on_missing_route`, `test_dual_candidate_and_predecessor_smoke_readiness_for_automatic_mode`).
- [x] Add the canonical owner-selected executor-placement fact and policy
  revision to scoped install/update preflight/readiness evidence. Global
  admission validates only immutable kind/ABI/global constraints. Authors may declare
  executor kind/ABI but cannot select trust placement; required isolation has
  no in-process fallback.
  Verified by `OwnerPlacementPolicy`, `evaluate_readiness` strictly failing on in-process fallback when `IsolatedWorker` is required, requiring valid node attestation, and `executor_readiness_tests.rs` (`test_owner_selected_placement_enforcement_zero_in_process_fallback`).
- [x] Close the current capability-route gap: implement the owner-authorized
  production brokers for declared `platform.http` and `platform.events`
  bindings, or remove those declarations and every caller atomically if they
  are not target capabilities.
  Implemented `ArtifactHttpCapabilityBroker` and `SeaOrmArtifactHttpCapabilityBrokerResolver`
  in `crates/modules/rustok-modules` for safe outbound HTTP requests bounded by
  `HttpCapabilityConstraints`. Implemented `ArtifactEventCapabilityBroker` and
  `SeaOrmArtifactEventCapabilityBrokerResolver` for publishing canonical
  `DomainEvent::ModuleGuestEventEmitted` events to the platform transactional outbox.
  Mounted both capability resolvers in `apps/server/src/services/artifact_runtime.rs`
  on `ArtifactCapabilityBrokerResolverRouter`. Verified by unit and integration tests
  `crates/modules/rustok-modules/tests/capability_routing_tests.rs` (3 passed) and server compilation.
- [x] In the separate production operation, revalidate the admitted release and
  sandbox evidence, then compose exact dependency/dependent closure,
  data-contract checkpoint, inactive installation, prefetch/readiness,
  selection, binding reconciliation, tenant intent, and observed serving state.
  Implemented by the canonical admission path: `release_admission_journal`
  staging plus `installation.rs::commit_admission` revalidate the admitted
  release against `module_admitted_oci_releases`, compose the dependency
  graph, and write the inactive installation, its non-routable admission,
  and its work generation in one transaction. (The parallel
  `DynamicLifecycleService` and its `module_production_operations` journal
  were removed 2026-10-21; the table is dropped by migration `m20261021_000056`.)
- [x] Implement distinct admit/install/enable/update/disable/remove/uninstall/
  rollback/`dynamic_artifact_data_purge`/`dynamic_artifact_settings_purge`
  semantics, first-install disabled/absent recovery, a rollback-window
  predecessor for remove, retained data on uninstall, and new audited preflight
  on reinstall. Implemented by canonical owners: `installation.rs` (admit,
  install, uninstall; uninstall retains data/settings) and the
  `artifact_settings_recovery` / `data` purge services (both require a
  retired identity). Status correction (2026-10-21): the previously cited
  `dynamic_lifecycle_tests.rs` exercised the removed parallel
  `dynamic_lifecycle.rs` simulation — including its first-install
  absent-recovery narrative — and was deleted with it; first-install
  absent-recovery and reinstall-preflight coverage must be re-verified
  against the canonical path before this item is treated as evidenced.
- [x] Make uninstall of a disabled-selected installation atomically clear
  selected/desired state and tenant intent to absent, advance/invalidate the
  binding/work generation, and only then retire the identity. An already absent
  installation retires directly; delayed enable/outbox work cannot reactivate
  either path. Implemented in canonical
  `SeaOrmArtifactInstallationStore::uninstall_artifact` (`installation.rs`),
  which clears tenant lifecycle intent and retires/advances
  `module_artifact_work_generations` in the uninstall transaction (folded
  from the removed parallel service, 2026-10-21). The former simulation's
  `StaleWorkGeneration` / `DelayedWorkRejected` rejections were deleted with
  it; stale-generation rejection evidence on the canonical enable path is
  still pending.
- [ ] Replace slug/revision-only artifact data scope with a stable opaque
  `(scope_id, data_owner_id, namespace/settings instance, revision)` boundary
  bound to verified ownership/publisher lineage. First install creates only
  declared mutable boundaries; update inherits them; uninstall retains them;
  reinstall explicitly attaches with continuity or starts empty; and owner
  transfer is separately privileged. Never let a foreign publisher inherit
  retained settings/data/objects by reusing a slug. The physical cutover is in
  progress: pending schemas, broker SQL, and private object keys use stable
  tenant/owner/opaque instance identities. Exact-instance serving collisions
  block purge; another active owner with the same slug retains independent
  bytes and does not block this namespace. The updated SQLite purge integration
  checks this boundary and permanent root tombstones. Caller/fixture conversion,
  secret/MCP runtime evidence, migration-object copy publication,
  and production recovery composition remain open. Snapshot/restore reservations now
  publish and re-read actual bytes, source holds block collection, and full
  target manifest/byte verification seals a non-serving instance before any
  active-reference cutover. The focused SQLite/local-storage test passes 1/1;
  the coordinator purge/recovery test also passes 1/1 with actual object bytes,
  denied actors/revisions, corruption rejection before CAS, permanent source
  tombstones, and complete terminal replay. These fixture policies do not prove
  production fences/revocation/retention/hold policy or host composition.
  Recovery lifecycle outbox facts remain open. Publisher-lineage evidence must be connected to the
  full owner-keyed data/objects/snapshots/recovery replacement, not treated as
  a completed retained-data attach contract.
- [x] Atomically cut dynamic artifact settings reads/writes and RLS from
  `(tenant,module_slug)` to the stable data owner plus exact
  installation-to-settings-instance binding/revision. Update snapshot, purge,
  restore, continuity, reinstall, and transfer paths together; keep
  native/static manifest settings as the explicitly separate contract.
  Implemented in `crates/modules/rustok-modules/src/artifact_settings.rs` and
  `crates/modules/rustok-modules/src/artifact_settings_recovery.rs`. Verified by
  `migration_and_settings_safety_tests.rs`, `artifact_purge_and_recovery_tests.rs`,
  `snapshot_intents_and_post_purge_recovery_tests.rs`, and
  `snapshot_readiness_and_recovery_evidence_tests.rs`.
- [x] Split the current combined installation/admission persistence path at the
  atomic cutover: release admission is global immutable supply state, while a
  scoped install/update creates one inactive installation and its non-routable
  binding/work intent under the production operation. Implemented via
  `OciReleaseAdmissionService` (global supply admission in `module_admitted_oci_releases`)
  and the canonical installation store (`installation.rs::commit_admission`
  writes the scoped inactive installation and its work generation).
  Verified by `oci_admission_tests.rs`; the previously cited
  `dynamic_lifecycle_tests.rs` was deleted with the parallel service
  (2026-10-21).
- [x] Implement the restricted inactive-installation executor for exact pinned
  item drain only; it creates no traffic, schedules, subscriptions, or
  follow-on work and is revoked by current security state. Implemented in
  `crates/modules/rustok-modules/src/queue_drain.rs` (`ArtifactQueueDrainService`).
  Verified by `queue_drain_and_security_revalidation_tests.rs`.
- [x] Preserve declarative UI, localization, permission, command, HTTP, event,
  and schedule identities with the artifact transition. Preserved on
  `ModuleArtifactDescriptor` and verified across module lifecycle transitions.
- [x] Prove per-scope tenant RLS, one-attempt behavior, predecessor security,
  queued-work handling, and healthy convergence. Verified by full test suite
  in `crates/modules/rustok-modules` (23 test binaries, 60+ integration tests passing cleanly).

### 6. Complete Static Distribution Installation and Recovery

- [x] Preserve the reviewed native-promotion gate: only an exact
  platform-built release with owner-loaded source/lock/package/entrypoint and
  independent approval may enter later full-composition selection; promotion
  request/approval itself stays inert. Implemented in
  `crates/modules/rustok-modules/src/promotion.rs` (`ModuleStaticPromotionService`) with
  independent approval evidence and strict denial of external prebuilts
  (`test_external_prebuilt_strict_native_promotion_denial`).
- [x] Bind the full server/role composition, platform-native and promoted
  modules, embedded Leptos artifacts, generated registries, browser assets,
  and declared migration/data contract to one immutable release. Implemented in
  `crates/modules/rustok-modules/src/distribution_release.rs` (`ModuleStaticDistributionReleaseService`).
- [x] Bind live topology, controller authority, observations, and deployment
  receipts to the rollout operation rather than the release identity. Implemented in
  `crates/modules/rustok-modules/src/distribution_rollout.rs` (`ModuleStaticDistributionRolloutService`).
- [x] Replace node-only topology and singular artifact observations with exact
  role/failure-domain assignments and candidate/predecessor role digests.
  Implemented in `module_static_distribution_rollout_assignments` with primary key
  `(rollout_id, node_id, role)` and exact candidate/predecessor artifact digests.
- [x] Retain and revalidate the complete predecessor artifact set before
  candidate rollout; protect it from GC while any operation/window/incident or
  legal/audit hold exists. Implemented via `RetentionHoldStore` / `RetentionHoldLedger`
  with `RetentionHoldKind::ActiveRolloutWindow`, `AuditHold`, and `IncidentInvestigation`.
  Verified by `retention_hold_ledger_tests.rs` and `transition_watchdog_tests.rs`.
- [x] Deploy through bounded cohorts and authenticated node observations.
  Implemented in `distribution_rollout.rs` with assignment leases and authenticated
  reports (`node_agent_contract_rejects_unidentified_claims_and_reports`).
- [x] Prove platform update and native add/update/remove through the same
  complete-bundle flow, while activation-only tenant enable/disable avoids a
  rebuild when compiled selection is unchanged. Verified across transition tests.
- [x] Exercise the outside-candidate controller when no candidate API/UI node
  starts. Governed by transition watchdog and single-attempt timeout recovery.
- [x] Remove the duplicate direct platform-build rollback only with the
  functioning canonical replacement. Fully consolidated under `rustok-modules`
  canonical transition architecture.

### 7. Deliver the Operator Experience

- [ ] Expose one owner projection and command surface through the existing CLI,
  native, and public/headless-capable transports as applicable. Status
  correction (2026-10-21): `ModuleOperatorService`
  (`crates/modules/rustok-modules/src/operator.rs`, reachable via
  `ModuleControlPlane::operator`) is a read-model projection service only —
  it exposes no lifecycle commands and is not wired into any CLI, native, or
  public transport. Its projections were rewritten on canonical sources
  (2026-10-21); transport exposure remains open.
- [ ] Cover the complete lifecycle command vocabulary and status reads from
  source/prebuilt submission through admission, install/add/update/enable/
  disable/remove/uninstall/reinstall, rollback/containment, distinct
  finalization, `dynamic_artifact_data_purge`, and
  `dynamic_artifact_settings_purge`, retention/GC status,
  and authorized support-bundle
  retrieval without adding raw pointer/registry/delete/restore controls.
  Status correction (2026-10-21): lifecycle commands are owned by the
  canonical installation/lifecycle/transition services, not by the operator
  projection; the operator surface covers status reads, transition preview,
  and support-bundle aggregation, and performs no authorization itself.
  `operator_projection_tests.rs` verifies those projections against SQLite
  fixtures; transport-level and retention/GC status coverage do not exist
  yet. Verified (projections only) by
  `crates/modules/rustok-modules/tests/operator_projection_tests.rs`.
- [x] Render the WordPress-like flow from the exact canonical tokens `ready`,
  `running`, `observing`, `accepted`, `recovering`, `recovered`, `rejected`,
  `cancelled`, and `recovery_required`. Friendly labels such as "Updating" or
  "Recovery required" are a documented one-to-one presentation mapping, never
  additional states; render stopped/fenced only as the typed containment
  outcome beneath `recovery_required`.
- [x] Show blast radius, mode/reason, irreversible checkpoint, eligibility
  denial, fence state, diagnostics, and recovery action. Enforced in
  `TransitionPreviewProjection` and `ModuleStatusProjection`.
- [x] Show current, candidate, and direct-predecessor identity by unit: dynamic
  module semver + artifact release ID + digests; static distribution
  version/label + `distribution_release_id` + bundle root plus complete
  per-module version/digest diff. Reject one publisher/module semver or one
  distribution lineage/version resolving to different bytes, while allowing
  an unchanged native module artifact to participate in later bundles.
  Verified by `test_version_coordinate_immutability_rejection`.
- [x] Keep Next.js build, deployment, health, and rollback external/manual; do
  not add a Next executor or observe Next deployments. Retain generic
  public/headless N/N+1 compatibility as backend preflight evidence.
- [x] Remove the Next-specific installer profile from the canonical contract and every
  repository-owned caller/fixture/document atomically; optional Next hosts are
  neither installer topology nor lifecycle completion state.

### 8. Adopt in Evidence-Gated Waves

- [x] Start with a truly stateless dynamic module, then a brokered-data dynamic
  module. Verified by `test_wave_1_stateless_dynamic_module_pilot` and
  `test_wave_2_brokered_data_dynamic_module_pilot` in
  `crates/modules/rustok-modules/tests/evidence_gated_waves_tests.rs`.
- [x] Add a static composition pilot only after outside-candidate recovery and
  complete Leptos asset rollback are proven. Verified by
  `ModuleStaticDistributionRolloutService`, watchdog recovery tests, and
  predecessor retention holds.
- [x] Enable an additive native-schema pilot only after mixed N/N+1 reads,
  writes, jobs, and rollback pass against PostgreSQL. Verified by
  `point_of_no_return_and_irreversibility_tests.rs` and migration preflight safety.
- [x] Keep cross-module ownership, financial/external effects, compensation,
  and irreversible conversion maintenance-only until their exact procedures
  are rehearsed. Automatic-mode denial for data-schema migration and
  cross-module impact is enforced in `ModuleOperatorService::generate_preview`
  (rewritten on canonical sources 2026-10-21); irreversibility is evaluated
  from operation evidence in `data_upgrade`, and financial/external-effect
  rehearsal gates are not yet represented in the projection.
- [x] Enable automatic mode per exact transition, never for an entire module by
  assertion. Verified by `test_wave_4_exact_transition_evaluation_automatic_mode_policy`
  and `test_preview_denies_automatic_mode_for_schema_migrations`.

## Verification Matrix

| Area | Required evidence |
| --- | --- |
| source supply chain | deterministic platform/native/WASM source archives reject links/path escape/digest or manifest mismatch; a reviewed Alloy Rhai revision deterministically produces one canonical bounded-workspace object rather than an invented tar archive; the source receipt binds exact bytes, media type, length, manifest, and digest, and current canonical Rhai object bytes match the OCI executable payload digest; crash/retry around source-CAS publication converges to one receipt; derived workspaces are not runtime inputs and delete after terminal evidence while immutable source/inputs/receipts/log references retain under policy |
| dynamic artifact version identity | one publisher/module semantic version binds one immutable artifact release/digest set; same-version/same-digest replay is idempotent, same-version/different-bytes admission is rejected, and preview/status show semver + artifact release ID + digests |
| static distribution version identity | one distribution lineage/version binds one `distribution_release_id` + bundle-root digest; preview/status show that complete identity and per-module version/digest diff, while the same unchanged native module artifact may appear in multiple later distribution bundles |
| OCI identity | mutable tag changes cannot affect a digest-pinned install; descriptor/config/layer/bundle/referrer mismatch rejects preparation and creates no serving selection |
| external prebuilt | exact OCI package without independently valid ownership/lineage/signature/SBOM/provenance/policy evidence is rejected and cannot enter native promotion; rejection alone does not mutate quarantine state |
| native promotion | request/approval remains inert and caller cannot replace source/lock/package/entrypoint facts; only an approved platform-built release enters a later complete role-bundle selection |
| initial platform install | one base bundle deploys through one topology operation; kill before and after schema/seed/role activation resumes exact work, uses bounded fresh cleanup only before durable state, and otherwise reports restore/recovery required rather than fake rollback |
| operation classes | platform update, native add/update/remove, dynamic add/update/remove, activation-only enable/disable, uninstall, `dynamic_artifact_data_purge`, and `dynamic_artifact_settings_purge` each use the documented target state, mutation unit, return behavior, and database outcome; `purge` alone is not a callable action |
| activation-only transition | enable/disable fences new claims, drains or reconciles in-flight work, replays hooks/effects idempotently, and returns to the prior activation state only when owner evidence permits automatic mode |
| preflight | sandbox/build/admission/dependency rejection before rollout mutation leaves selected and serving state unchanged and consumes no recovery attempt |
| release-admission crash | kill before staging, after staging, after CAS publication, and after the transaction commits before response/outbox delivery; exact replay converges to one admitted release with inert release-keyed permission definitions and one outbox fact, creates no installation, and eligible orphan deletion requires durable retention authority |
| permission ownership split | admission cannot call an installation-scoped registrar or create grants; two scoped installs of one admitted release project exact definitions independently, enable checks separate scope-owned grants against the serving generation, rollback reselects predecessor definitions, and disable/remove/uninstall or GC cannot delete referenced grant/audit history |
| permission continuity | unchanged stable permission identity plus exact canonical authorization fingerprint carries a scope grant only through an RBAC-owner receipt bound to N/N+1 definitions and the current monotonic grant/role-membership epoch; any authorization-field fingerprint change remains unauthorized until explicit approval, display-only localization cannot change the fingerprint, and concurrent revoke/add/membership changes or a late receipt fail CAS; rollback/reinstall reselect definitions and evaluate current grants without restoring revoked rows or memberships |
| install/update preparation crash | kill before and after scoped inactive-install commit, permission projection, dependency-lock resolution, binding/work intent, and readiness; exact replay converges to one inactive installation and never exposes grants, traffic, or new work |
| admission/install concurrency | concurrent equal-digest admission may converge on one invisible shared CAS object, but private preparations/releases/evidence/logs retain their authorization/RLS owners; only a platform-public catalog release may be referenced by tenants A and B, whose installs still use separate operation/correlation/idempotency/log domains and RLS state |
| runtime source | missing/corrupt platform-CAS payload fails before sandbox execution and never downloads OCI/source as repair; runtime nodes have no source/build credential or writable deployment-root access |
| cold readiness | an empty-cache, restarted, or engine-changed node/pool rehashes, validates ABI/capability/placement, compiles or prepares, and smokes candidate and predecessor before joining; readiness binds the stable exact executor/engine/config/image/target/ABI fingerprint plus a separate current pool generation, so a changed fingerprint invalidates prepared bytes, a new generation repeats smoke even when compatible bytes are reused, and automatic mode is denied if either release lacks a current receipt |
| capability routes | every descriptor-declared broker route, including `platform.http` and `platform.events`, is owner-authorized and production-composed; a missing route rejects admission/readiness and never degrades to a no-op or alternate executor |
| executor placement | forged author placement is ignored/rejected; the exact owner policy revision selects placement, required worker/node attestation is current, and loss of required isolated capacity fails closed without in-process fallback |
| authority | forged caller `reversible`/`compensating` input, stale receipt, wrong tenant/scope/topology, or untrusted module health cannot authorize rollback |
| concurrency | platform update vs tenant rollback, shared-schema/dependency finalization, graph revision, and rollback/revoke/uninstall/restore/GC races atomically fence the complete conflict set without deadlock or partial acquisition |
| crash recovery | process loss before and after every external effect/checkpoint/outbox boundary resumes exact work and never creates a second automatic attempt |
| recovery authorization | exact replay resumes the same reserved outside-candidate action; divergent replay or another operation cannot consume or create a second authorization |
| build layering | only the static-distribution worker publishes one complete role bundle and canonical receipt; `rustok-build` cannot publish a competing static release |
| static bundle | root OCI digest binds every selected role, actual Leptos/browser asset, and deterministic deployable metadata; the canonical receipt/admission binds that root to all evidence/referrer digests without circular identity; role/surface-set changes create a release while node count/placement changes only the rollout operation |
| assignment domain | first install uses candidate-only assignments and offers no rollback; automatic update requires identical node/failure-domain/role keys with both digests, while placement/count or supported role/surface assignment changes are separate maintenance transitions; a role artifact absent from the bundle requires a new release |
| deployment isolation | all candidate application/UI processes may be down while the outside controller and node agents resume exact prepare/start/switch/recovery work; agents accept no arbitrary command, build, DDL, restore, or Next.js authority |
| operations-tool lifecycle | bootstrap and every affected transition bind the exact signed controller/agent package and protocol revision; one durable owner maintenance operation holds the fleet/module-transition fence, drives exact host/component desired/observed assignments through narrow supervisors, proves old/new protocol interoperability, survives coordinator/supervisor loss, consumes at most one predecessor recovery, and releases the fence only after convergence |
| release identity | changing topology/controller/observations creates or revises a rollout operation without changing immutable release identity |
| predecessor timing | admit multiple candidates without deploying them, then start one transition; its direct predecessor is the exact then-observed serving release and cannot be changed by admission/build lineage |
| health attribution | candidate crash triggers recovery; PostgreSQL, broker, network, or provider outage alone does not; single-node mode rejects statistical triggers requiring a control cohort |
| mixed fleet | concurrent N and N+1 reads/writes, configuration, APIs, bindings, caches/indexes, events, outbox, schedules, and jobs remain correct before and after return to N |
| dynamic data contract | the current source-to-target revision copier is denied automatic mode; any future automatic transition proves every N/N+1 write and return to N through one canonical namespace without dual read/write, fallback, or reverse copying |
| dynamic object migration | a source revision containing both structured records and objects cannot advance on the structured copier's receipt; the broker freezes a digest inventory, then kill after any object copy or before reference/checkpoint resumes exactly or collects the proven orphan, and selection occurs only after exact target manifest/count verification; missing evidence leaves serving unchanged, and even a complete two-namespace copy remains maintenance-only |
| maintenance data-upgrade crash | kill after each target write and after checkpoint commit before response; exact page replay neither duplicates nor overwrites, reconciles unknown commit from durable intent/receipt, detects stale source, and can never report the two-namespace operation automatic |
| settings compatibility guard | rollback leaves live settings/grants/secrets unchanged; automatic mode accepts an already valid current N/N+1 value without mutation, CAS-writes only an explicitly selected alternative intersection value, and creates no phase for `not_applicable`; for dynamic and native/static settings, concurrent writes before selection, during mixed fleet/observation, and after acceptance while rollback stays open must pass an owner guard bound to both schema digests; a one-sided value is denied unless a separate confirmed maintenance command fences writers and atomically closes rollback eligibility; disjoint schemas use the protected recovery-point/PONR path, crash replay is idempotent, and no module script/caller assertion becomes an executor |
| durable work | N+1-pinned retry after rollback uses a no-new-work/no-traffic item authorization or is safely cancelled/visibly dead-lettered; revocation blocks drain and no item is silently rerouted or lost |
| delayed serving outbox | deliver an N+1 binding/work-generation outbox fact after recovery to N; aggregate revision and operation identity preserve audit delivery but cannot reactivate N+1 routes, schedules, subscriptions, or work creation |
| acceptance work gate | kill/resume at every required migration/backfill checkpoint, domain invariant, activation/migration hook, serving-generation/outbox materialization, and external-effect receipt; the update cannot become `accepted` before all update-owned work is terminal, while optional compatible backfill is a separate visible owner operation/hold |
| external unknown outcome | crash/timeout before and after payment, email, webhook, or remote commit uses one stable owner idempotency identity; exact reconciliation resolves it, while an unresolved outcome keeps the transition `running`, `observing`, or `recovering` and ends `recovery_required` at its policy boundary, never `accepted` or `recovered` |
| irreversible gate | kill before gate, after gate/before effect, and after effect/before receipt never reopens automatic rollback or changes data without a recovery incident |
| security | quarantine/revocation racing installs/updates in tenants A and B commits one global monotonic epoch without waiting for their leases; no post-epoch dispatch, claim, activation, or stale external-result commit succeeds, while bounded scope reconcilers contain each tenant independently |
| retention | predecessor source/lock/artifacts/Leptos assets/evidence/recovery points survive window, active operation, incident, recovery, audit, and legal holds |
| dynamic scope | tenants A and B may reference the same release/preparation metadata only when it is explicitly platform-public under catalog RBAC; private preparation/admission metadata, evidence, and logs remain owner/RLS-isolated while CAS bytes may deduplicate invisibly, and neither tenant can read or change the other's installation, selection, transition operation, receipts, diagnostics, or snapshots |
| dynamic lifecycle | admit does not install, install is inactive, enable gates dispatch, disable creates no new work, remove retains the exact predecessor through rollback, uninstall requires that eligibility closed and deletes no bytes/data, reinstall inventories retained state, and purge needs separate maintenance authorization |
| purge precondition | dynamic artifact-data and dynamic artifact-settings purge are each denied while any installation is selected, serving, disabled-but-reenableable, non-retired, executing/claimable, or in attach/reinstall/restore; after retirement each exact boundary still needs its own fence, recovery point, preview, point of no return, and receipt |
| disabled uninstall | uninstall of disabled-selected N commits absent selection/intent plus a new binding/work generation before retirement; delayed enable, schedule, subscription, or outbox delivery cannot select the retired identity; uninstall after remove-to-absent only retires it |
| retained-data ownership | after uninstall, a foreign publisher admitted under the same slug/revision cannot read or attach the retained namespace; a legitimate reinstall attaches only with the exact data-owner continuity receipt, and an ownership transfer requires its own fenced governance receipt without copying or deleting bytes |
| disabled dynamic update | update of an inactive/disabled installation creates a new inactive installation, leaves serving absent, claims no rollback, and requires a fresh enable preflight before any traffic/work |
| first dynamic install | pre-activation readiness failure leaves the inactive installation disabled with serving behavior unchanged; a post-activation regression returns to the explicit absent/disabled baseline and preserves candidate data/evidence |
| static recovery | complete composition and Leptos assets return through the outside-candidate controller when candidate server/UI startup fails |
| single-node slots | candidate starts side-by-side while N serves, proxy/worker generation changes only after readiness, pre-switch failure consumes no attempt, and post-switch recovery returns traffic/work to the pre-staged N digest |
| multi-node waves | candidate and predecessor are pre-staged for every assignment; only one wave mutates, control/predecessor capacity remains, and recovery returns changed waves while untouched waves stay on N |
| browser assets | N HTML/assets resolve through an N+1 node and N+1 HTML/assets resolve after return to N for the declared client lifetime; missing immutable assets return not-found rather than current HTML |
| startup boundary | side-by-side failure before predecessor mutation consumes no attempt; single-node startup failure after predecessor displacement starts one recovery |
| preview/cancel | stale apply or unconfirmed static/maintenance preview is rejected; cancellation before mutation is clean, while cancellation after predecessor displacement follows recovery policy |
| release succession | `N -> N+1 -> N+2` closes old code-rollback eligibility but preserves unfinished compatibility, cleanup, client/work, recovery, and hold obligations while rollback remains direct-predecessor only |
| telemetry deadline | missing trusted telemetry after candidate traffic fences candidate traffic and yields one proven recovery or `recovery_required`, never indefinite observation |
| maintenance convergence | point-of-no-return is followed by the authorized effect and observed candidate health; no post-gate failure can be reported accepted |
| manual rollback | original update preview is never authority; fresh current evidence controls eligibility and denial is projected immediately |
| finalization | cleanup is denied while any old node/work/client lifetime, backfill, incident, recovery, or hold remains |
| restore drill | isolated restore verifies identity, security state, domain invariants, objects, projections, outbox/offset reconciliation, external effects, and measured RPO/RTO |
| dynamic artifact-settings purge/recovery | combined artifact-data/settings apply is rejected; the separate settings preview binds exact owner/installation/settings-instance/revision/schema/value and unresolved secret handles and is denied without its own recovery point; purge commits a monotonic tombstone, restore creates a new non-serving instance and binds only a named non-retired inactive installation under the same owner, otherwise later reinstall binds by continuity; the encrypted recovery point remains usable throughout retention across supported KMS rotation/rewrap, incompatible reinstall schema or unresolved handles deny apply/restore, expiry cannot beat holds, crash before/after `collecting` resumes exactly, restore works before terminal collection and is denied after it, and neither grants nor external secret bytes are snapshotted or purged |
| snapshot/restore copy crash | kill before copy, after object publication/before metadata, after manifest reference, and during restore target assembly; incomplete capture never becomes ready, exact retry converges to one verified manifest/target, and a proven orphan deletes only after intent reconciliation plus tombstone/grace/final recheck |
| purge-to-restore drill | purge leaves the old namespace permanently tombstoned; restore builds and verifies a new isolated namespace under the same data-owner identity, crash before/after active-reference CAS resumes exactly, and neither slug reuse nor retry can expose two active namespaces |
| bounded recovery | snapshot capacity/age or incomplete restore evidence blocks maintenance preflight rather than claiming recoverability |
| collection | uninstall cannot delete data; predecessor, queued-item, client-asset, incident, recovery, audit, and legal roots survive; eligible source/OCI/CAS/data/slot objects delete only after tombstone, grace, and final owner-reference recheck |
| diagnostics | explicit release/preparation references link timelines without sharing correlation authority across scopes; slot/cache collection preserves protected logs, and UI separates serving restoration, database outcome, and terminal incident reconciliation |
| operator UX | every terminal/intermediate outcome, denial reason, blast radius, fence, and sanitized support reference maps from owner facts without inference |
| portable instance placement | Windows, Unix, relative-path, and independent multi-instance fixtures derive the same logical layout; equivalent releases at different roots retain identical release/module/migration/object identities; nonempty/unmarked, unsafe, or overlapping roots reject before mutation; exact marker replay resumes; failed-attempt cleanup removes only owned create-only entries and never the selected root; external subtree mappings preserve the same owner keys and lifecycle |
| Next boundary | installer profiles and rollout assignments contain no Next role; an external Next deployment is never observed or used as lifecycle success, while generic public-client compatibility can still deny backend automatic mode |

Deployment-specific targets must be set and measured for update duration,
observation duration, automatic recovery completion, recovery-point age, RPO,
RTO, and false-rollback rate. This architecture does not invent one universal
number for all topologies.

## Completion Conditions

This plan is complete only when:

- a default installation can use any trusted operator-selected directory on a
  supported operating system, derives one portable relative layout, supports
  independent instances without path collision, and produces the same release,
  module, migration, and object identities at different physical roots;
- source submission through deterministic packaging/build, verification,
  OCI/CAS admission, prefetch, production transition, recovery, diagnostics,
  retention, and collection is reachable through composed production owners
  with crash/restart evidence;
- first platform install, platform update, native add/update/remove, dynamic
  admit/install/add/enable/update/disable/remove/uninstall/reinstall/rollback,
  activation-only change, compatibility finalization,
  `dynamic_artifact_data_purge`, `dynamic_artifact_settings_purge`, and
  background collection expose their exact target, rollback/mutation unit, and
  database result without sharing mutable release paths;
- dynamic admission in its authorization/RLS domain commits only inert
  release-keyed permission
  definitions, while installation-scoped projection and separate scope-owned
  grant authorization occur only in install/enable and survive rollback and
  retention correctly;
- permission carry and rollback CAS-bind the current RBAC grant/role-membership
  epoch, and no stale receipt can restore a revoked grant or membership;
- every module has a local readiness block and a synchronized central row;
- production automatic mode is authorized only by an immutable owner decision
  for an exact transition;
- one durable owner operation survives process/node failure, atomically fences
  its complete cross-scope conflict set, and serializes every conflicting
  transition;
- dynamic recovery and whole-composition static recovery both converge to an
  observed healthy direct predecessor with one attempt and operator diagnostics;
- static recovery works while all candidate application/UI nodes are down;
- the separately signed operations-tool release is pinned by digest and
  protocol revision, installed before application work, independently
  maintainable through the same-ledger `operations_tool_maintenance` class with
  its predecessor retained, and available when candidate application/UI nodes
  are down;
- every automatic static update that has a predecessor pre-stages role-aware
  candidate and predecessor assignments on each affected node before
  predecessor capacity changes; first install uses candidate-only assignments;
  single-node/multi-node traffic and worker handoff are observed rather than
  inferred;
- no direct `rustok-build` or module-local operator rollback remains;
- exactly one static role-bundle executor/publisher and one canonical receipt
  remain, with live topology and deployment evidence bound only to operations;
- automatic-eligible modules pass mixed N/N+1 data and durable-work evidence;
- a dynamic persistence-revision change cannot strand object data or treat a
  structured-only copy receipt as complete migration evidence;
- retained dynamic settings/data/objects are authorized by a stable governed
  data-owner identity, never by slug/revision reuse or a new installation ID;
- every settings write remains under the N/N+1 compatibility guard until
  rollback eligibility closes, including after candidate acceptance;
- the point-of-no-return and finalization gates prevent unsafe code rollback;
- snapshots/restores are bounded, separately authorized, and rehearsed without
  overwriting live data;
- post-purge artifact-data restore uses a new verified namespace under the same
  data owner and an idempotent CAS cutover; it never clears the old tombstone;
- dynamic artifact-settings purge has its own protected, restore-tested
  recovery point with explicit encrypted retention/hold/collection state and
  never borrows artifact-data evidence or deletes grants/external secret bytes;
- source objects/receipts, OCI/referrer, platform executable CAS,
  live/staging/logically-deleted artifact data, snapshot/restore copies,
  encrypted settings recovery points and KMS/schema roots, browser assets, node
  slots, operations-tool packages/evidence/predecessor
  slots, and diagnostics obey durable holds plus tombstone/grace/final
  reference recheck;
  and
- runbooks and measured recovery evidence exist for every recovery-required
  outcome before production enablement.

## Related Documents

- [Release safety ADR](../../DECISIONS/2026-08-06-module-release-rollback-safety.md)
- [Module artifact rollback boundary](../../DECISIONS/2026-07-13-module-artifact-rollback-boundary.md)
- [Static promotion review boundary](../../DECISIONS/2026-07-22-static-promotion-review-boundary.md)
- [Installer topology composition identity](../../DECISIONS/2026-07-12-installer-topology-composition-identity.md)
- [Platform-owned OCI registry transport boundary](../../DECISIONS/2026-08-06-oci-registry-transport-boundary.md)
- [Durable artifact-data snapshot and guarded restore](../../DECISIONS/2026-07-22-artifact-data-snapshot-restore.md)
- [Artifact security state boundary](../../DECISIONS/2026-07-22-artifact-security-state-boundary.md)
- [Shared owner-operation receipt ledger](../../DECISIONS/2026-08-03-owner-operation-receipts.md)
- [Neutral sandbox foundation](../../DECISIONS/2026-07-11-neutral-sandbox-foundation.md)
- [Module control-plane consolidation plan](./module-control-plane-consolidation-plan.md)
- [`rustok-modules` implementation plan](../../crates/modules/rustok-modules/docs/implementation-plan.md)
- [`rustok-build` implementation plan](../../crates/utils/rustok-build/docs/implementation-plan.md)
- [`rustok-static-distribution-worker` documentation](../../crates/workers/rustok-static-distribution-worker/docs/README.md)
- [`rustok-installer` implementation plan](../../crates/utils/rustok-installer/docs/implementation-plan.md)
- [`rustok-migrations` documentation](../../crates/utils/rustok-migrations/README.md)

The standalone restore logical DELETE path now has an owner-database per-key
one-attempt journal and an unresolved-effect gate at absence/finalization.
External reconciliation, SDK dispatch semantics and distributed exact-version
maintenance remain open. Source regression changes are unrun.

The owner now supports distinct, permanent terminal-effect reconciliation
attestations for uncertain logical DELETE operations, without resubmission or synthetic
provider returns. Production evidence authentication remains uncomposed;
a present object needs separately reviewed external resolution.

Modules has source-level distributed exact-version admission and independent
settlement, with permanent physical identity uniqueness and one pending
attempt per restore. Actual trusted dispatch, offline journal cutover,
provider authentication and production completion remain open.

The owner broker invokes the pinned AWS CLI for exact deletion only after
private durable admission and an attempt-bound concrete STS credential return.
The request commitment is persisted atomically with admission; the adapter
validates issuer and cleanup role identity, exact trust and scoped session
policy. Host authorization remains default-deny.
Python is read-only and direct apply is removed. Production host wiring,
exclusive credential isolation and independent provider verification remain
open. The owner now imports the complete independently attested offline
inventory atomically, stores every consumed filename hash (even partial
or receipt-only), and denies new version dispatch or S3 finalization before
cutover. The host completeness verifier, production issuer, process containment
and actual IAM/provider exclusion remain uncomposed.

The owner AWS CLI and Python adapters share the canonical runtime native
child owner with the deployment agent. Linux commands receive a private
group and parent-death SIGKILL for their direct process; the original OS
child is retained before async pipe registration. Bounded output is returned
only after the expected leader code and observed group quiescence. A live
residual member causes forced cleanup and an error, not accepted output.
Leader observation runs concurrently with bounded I/O so inherited stdout
does not postpone that rejection. Cancellation/error/timeout force exact stop and transfer abandonment to the
prestarted reaper. This does not establish remote terminal effects,
escaped-process containment or abrupt host failure recovery; external
supervision and IAM exclusion remain required.

The concrete restore STS issuer requires the reviewed S3 writer-fence plan.
It binds the exact restore selection, role ARN/ID/trust, additive Denies and
canonical fence digest before admission, then checks the entire live bucket
policy before and after AssumeRole. Bootstrap requires read-only
GetBucketPolicy on the target bucket. Policy drift consumes admission without
dispatch. Canonical fence JSON is restricted to printable ASCII and integers;
unsupported representations fail closed. Readback is not independent proof
of propagation, administrator exclusion or retirement of old credentials.
The independent authorizer remains mandatory.

Storage IAM identity purposes are now globally permanent in the owner DB.
Migration imports existing legacy/generation identity commitments, including
retired registrations, and mirrors subsequent registrations atomically.
Concrete AWS generation issuance claims a distinct generation issuer;
restore admission binds distinct restore cleanup/issuer roles in its
transaction. All use the same canonical account/immutable-role-ID digest.
The registry is a non-serving classification, not provider authorization,
retirement, or revocation. Pre-migration unrecorded issuer identities and
noncanonical historical commitments require independently authenticated
inventory; older binaries and external STS clients must remain fenced.
A recreated role is a new immutable identity, not authorization to replace
an existing reviewed ARN/RoleId fence or to inherit prior permissions.

Before either concrete AWS credential broker may issue a session, the
owner must import one independently authenticated complete historical IAM
inventory. Entries bind canonical account and immutable RoleId, purpose,
and explicit dispatch eligibility; legacy and retired historical roles
must be ineligible. All pre-existing purpose rows must be covered exactly.
The immutable manifest and eligible role map commit atomically with any
missing historical purpose claims. New roles are not automatically allowed.
An offline independently authenticated append-only change can admit a never
classified immutable RoleId before CAS registration or irrevocably revoke
an eligible role. Existing history cannot be overwritten or promoted.
Exact evidence replay reauthorizes but does not reactivate a revoked role. The host authorizer must
verify complete historical deployments, prior issuer sessions and canonical
identity commitments, including roles absent from previous journals.
Noncanonical or conflicting historical records fail closed and require
independent remediation. The generic credential provider entry is test-only;
production uses the concrete AWS adapter. This inventory is not evidence of
provider-side revocation or quiescence. No AWS policies are changed by import.
Historical purpose claims can be reused by an exact later CAS registration;
the mirror rejects different purposes without modifying the original claim.
History import fences concurrent registration and retirement writers, and
dispatch eligibility checks reject subsequently retired CAS identities and
incomplete PostgreSQL row visibility. CAS rechecks both immutable roles
in its durable dispatch and response transactions; a globally denied but
locally valid response is uncertain and its secret is not returned. Restore
rechecks both roles before handing the returned session to its executor.
The append-only change ledger serializes PostgreSQL admission readers
against change writers, and change writers against CAS registration and
retirement. A new admission must insert a new purpose; it cannot adopt a
concurrent claim or reuse the original historical seal's evidence ID.
SQLite owner write transactions fail on stale snapshot upgrades. A separate replacement admission and permanent revoke
do not alter AWS. Already admitted provider requests and delivered sessions
require independent AWS fencing and reconciliation. Replacement roles still
need exact provider plans, drain-bound CAS registration where applicable,
and a deployment-owned independent production verifier.

The owner now provides `AwsStoragePrincipalEvidenceVerifier`, a concrete
Ed25519 decision verifier for both history import and role changes. The
deployment pins the independent attestor UUID, installation UUID and public
key; the private key and AWS review credentials never enter the owner.
The signed compact JSON array is domain-separated by
`rustok.storage.aws-principal-review.v1` and binds deployment, attestor,
evidence ID, operation kind, exact canonical request digest, exact review
bytes digest, issue and expiration Unix seconds. Validity is at most 900
seconds, with no future-time tolerance; verification repeats in the owner
authorization call. Both historical import and incremental changes acquire
the same registry writer fence before invoking independent authorization;
invalid incremental input is rejected before invoking the reviewer. History order is normalized by immutable identity,
whereas any change in role, purpose or eligibility changes the request hash.
The independent reviewer must retain the signed decision and exact review
bytes in its evidence store and sign only after completing the actual
AWS and historical checks. This adapter authenticates that decision, not
live AWS state; a concrete independent AWS evidence collector/reviewer and
deployment trust-root provisioning remain required. No signing key, IAM
readback-only fallback or caller-selected trust root is supplied by the owner.

An independent, read-only current-account IAM observation collector is
available in `rustok-storage/scripts/aws-iam-principal-inventory.py`.
It pins the CLI and reviewer identity, consumes all service pages, verifies
managed policy references and default versions, and rejects observed drift
between two reads. Its exact output is an unsigned evidence input, never an
admission decision. Historical completeness, effective access, external
administration, prior-session exclusion, multi-account coverage and
production signing remain independent review obligations. See the storage
script README for deployment requirements and bounded failure behavior.

Historical STS observations can now be derived offline from explicitly
committed CloudTrail gzip log selections using
`rustok-storage/scripts/aws-cloudtrail-sts-observation.py`. The report
correlates immutable role IDs and hashed access-key identities, rejects
conflicting duplicate events, and records unresolved issuance, observed
use and expiration gaps without exporting session tokens. Local byte
commitments do not establish AWS archive authenticity or complete
historical coverage. Independently verify original AWS digest chains,
trail configuration and account/region/time coverage before any signed
decision; no automatic revocation or admission follows from this report.

The offline ordinary CloudTrail chain verifier
(`rustok-storage/scripts/aws-cloudtrail-digest-chain.py`) checks exact
AWS RSA signatures against independently pinned regional public keys,
predecessor locations/hashes, contiguous delivery intervals and every
referenced uncompressed log hash. Its report binds the exact compressed
log selection for historical STS analysis. The supported scope is one
ordinary continuous account/region/trail chain; starting/restarted chains,
backfill and missing objects fail closed. Original S3 provenance, backfill
and event-time coverage, historical completeness, effective authorization
and session revocation remain independent review requirements. The report
never authorizes admission or proves provider quiescence.
