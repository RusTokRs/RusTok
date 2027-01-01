# Implementation Plan for `rustok-modules`

## Installed-parent policy public contract (2026-12-31)

The selected installed-parent policy lookup is defined in
`rustok-modules-ports` together with `InstalledParentPolicy`. Modules owns
the read: a single tenant-scoped snapshot resolves the effective immutable
installation and its admitted sandbox policy, using the same selection and
policy validation as native execution. The result carries the exact tenant,
release, installation identity, installation/policy scopes, admission revision
and matching positive capability-grant revisions. The production host selects
the existing owner resolver directly, not an Alloy-specific native facade.

Alloy rejects mismatched or unavailable evidence, including a missing provider,
and bounds the selected lookup at five seconds. Imported drafts cannot execute
under a different or absent execution tenant. The normal execution outcome and
audit evidence now originate from one prepared sandbox request: policy digest
is calculated from the exact submitted policy, not from a second provider read.
Tests and publication smoke still use the selected policy; publication smoke
retains zero capability grants. This is coherent read evidence, not a durable
execution lease or a claim of live deployed revocation fencing.

Verification: 143 Alloy library cases, 36 portable Modules contract cases,
and 21 native installation-resolution cases passed (**200 total**, two
ignored). Native tests exercise both tenant and platform effective selection,
exact release evidence, revocation/disable and scope; Alloy tests cover
foreign receipt fields, unavailable and stalled providers, context mismatch,
and one actual executor read per logged execution. Strict Modules FBA,
locked architecture table, Alloy runtime and Module control-plane source
guards, and the server production `mod-alloy` library check passed. No live
PostgreSQL or deployed sandbox qualification is claimed. Counts remain
**71 owners / 45 ports / 98 portable imports / 7 owner-root pairs**.
Next native runtime boundary: AI → Alloy.

## Portable completed build protocol and OCI identity (2026-12-31)

The existing worker protocol, immutable completed request/result and reader,
publication receipt and worker-facing execution fence have one definition in
`rustok-modules-ports`. The canonical digest-pinned OCI reference and its
validation are also portable; native installation converts the narrow
reference error into its existing owner error. Private execution claims,
CAS persistence, queue transitions, settlement and outbox remain native.
Alloy and the standalone template no longer import the native Modules root;
the locked normal/build graph confirms the root is absent. Selected completed
evidence is checked against the original deterministic authoring identity,
including actor and idempotency key; foreign terms cannot be persisted by
Alloy. Counts are 71 owners, 45 ports, 98 portable pairs, seven root pairs.

206 scoped Rust cases passed (five ignored): 183 Alloy/ports/template and
23 native Modules build cases including SQLite claim, queue, settlement and
replay; production mod-alloy, CLI, build-worker, registry/verification
adapters and registry-pull-worker compiled. The installed-parent policy proof is covered by the checkpoint above; no deployed worker or PostgreSQL acceptance is claimed.


## Selected authoring build submission contract (2026-12-31)

The existing `ModuleAuthoringBuildControl`, command, typed submission,
prepared source archive and fixed archive profile now live in
`rustok-modules-ports`. Scenario identity, canonical digest/parent lineage
validation, build protocol errors and deterministic request identity have
one definition shared by the native owner and Alloy. The archive handle
remains a trusted local, non-serialized input. The native owner still
revalidates bytes, publishes source CAS and submits the immutable build
request with its original transactional outbox. No worker or queue moved.

Both Alloy and the owner CLI verify the returned deterministic request ID,
exact source reference/digest and bounded archive metadata before recording
or reporting success. Replays remain scoped to the immutable command and
idempotency key, not delivery trace. Foreign request substitution leaves
no Alloy candidate-build receipt and cleans the temporary workspace.
Completed-result reader, publication receipt and build protocol vocabulary
remain the next portable cut, followed by installed-parent policy.

174 scoped Rust tests passed (138 Alloy and 36 portable; one ignored).
The locked ports graph excludes Modules runtime, SeaORM and SQLx; strict
FBA, locked table and authoring/worker/Alloy/control-plane guards passed.
Seven native authoring owner tests also passed (181 scoped Rust cases total).
The actual Modules CLI and build-worker libraries compiled against the same
contract. No deployed worker or registry operation is claimed.


## Selected Alloy staging public contract (2026-12-31)

The existing control-plane command context, typed governance errors,
Alloy stage command/result, fixed smoke-scenario identity, and staging
trait/handle now have one definition in `rustok-modules-ports`.
Shared command validation keeps the same strict digest, principal, approved
source/review and zero-grant smoke checks. The native Modules service
implements the port on its existing transaction path: OAuth actor context,
locked request/attachment/parent lineage, dual revisions and durable
idempotency remain owner-owned. The receipt carries exact request, tenant,
script, source revision/digest, review and idempotency identity; Alloy checks
these and the immutable stage revision before emitting success. A current
request revision may advance on replay; the stage revision may not.

The canonical host-selected handle remains the single REST/GraphQL seam.
There is no concrete Modules writer implementation or fallback in Alloy.
Build-control and installed-parent policy evidence remain distinct next cuts;
the owner-root declaration still exists. Scoped Alloy/ports verification:
138 Alloy plus 35 portable tests passed (one ignored); strict Modules FBA,
locked table, Alloy runtime and control-plane source guards passed. Nine
selected native Modules owner tests also passed, including the real SQLite
staging receipt and exact replay. Total: 182 Rust cases. The production
server `mod-alloy` library check passed with the existing host binding.


## Portable artifact declaration boundary (2026-12-30)

`rustok-modules-ports` defines the existing immutable artifact descriptor,
release identity, source lineage, schedule and source-manifest vocabulary,
including the same bundled UI contribution schema. Alloy reads the defining
types directly rather than importing them from the native control plane.
The Modules runtime and build worker continue to use the one descriptor
validator; build identity is checked against the selected slug, version and
runtime ABI. No persistence or grant decisions moved into the public package.
Native staging/build control and installed-parent resolution remain distinct
owner authorities; the Alloy owner-root dependency is not yet removed.

Verification: 30 portable contract tests and 138 Alloy library tests passed
(one ignored). The build-worker library compiled against the exact manifest
identity check; strict Modules FBA lint, locked dependency table, Alloy
runtime static contract and build-worker isolation guards passed. The ports
normal/build graph has no Modules runtime, SeaORM or SQLx, and the isolated
ports library check passed. No live registry,
deployed acceptance or PostgreSQL validation is claimed.


## Tenant assignment and native settings

The [coordination plan](../../../../docs/architecture/settings.md#settings-implementation-plan)
tracks settings rollout. The [settings ADR](../../../../DECISIONS/2026-09-22-platform-module-settings-architecture.md)
and [lifecycle ADR](../../../../DECISIONS/2026-08-20-static-module-lifecycle-revision.md)
keep native settings and lifecycle transitions in the Modules aggregate.

### Registration and grants

- [ ] Reuse the composition, registry and tenant policy contracts. Join
  `StaticInstalledModuleView`, `StaticModuleRegistryView` and
  `ModuleEffectivePolicyView` by canonical identity for the authorized scope.
  Demonstrate a newly registered module appears in the Root inventory without
  a second registration or a pre-created assignment per tenant. Preserve
  pagination and consistent revisions. Return only permitted entries to
  customer administration.
  The Root optional native assignment reader now takes a bounded snapshot of
  grant, retained enablement intent and lifecycle revision. It returns the
  owner-resolved effective decision and reasons from those inputs. The Admin
  clients consume this view. The combined installed-module view and mounted
  verification remain open.
- [x] Add the optional native-module assignment command on the existing
  tenant/slug association. `allowed` is independent of nullable `enabled`.
  The [accepted decision](../../../../DECISIONS/2026-12-25-root-tenant-module-grants.md)
  establishes inherited allowance, current Root authority and immutable Core.
  The command uses the same lifecycle CAS as tenant toggles and durable receipts.
  The shared SQLite and PostgreSQL owner scenario verified grant withdrawal,
  CAS, exact replay, preserved intent and independent policy for the second
  tenant. It also exercised the transaction-held static policy reader and
  rejected new enable and settings commands after withdrawal.
- [ ] Include grant changes in [effective policy](../../../../DECISIONS/2026-07-22-effective-module-policy-decision.md)
  decisions, reasons, revisions and transactional invalidations. Test grant
  removal during a toggle, pending job and warm read. Reject stale work across
  APIs and workers. A restored grant must recheck dependencies, readiness,
  current settings and actor permissions before serving.
- [ ] Apply tenant extension policy in addition to artifact admission, exact
  installation identity, capability grants and sandbox checks. Exercise two
  tenant-scoped installations of the same release and revoke only one.
  Separate installation permission from continued execution. Keep native
  build admission outside customer uploads.

### Native settings compatibility and isolation

- [x] Run the [library extraction](../../../libs/rustok-settings/docs/implementation-plan.md#extraction-verification)
  against the existing normalized writer, reviewed edits, installer, localized
  values, recovery and translation paths. Preserve replay before fresh command
  validation and the [numeric boundary](#numeric-setting-boundary-follow-up).
- [x] Establish a passing localization source baseline. At `45f14bc330` the
  [Translation prerequisite check](../../../../scripts/verify/verify-translation-settings-localization-prerequisite.mjs)
  expects the revision increment on one line. The [adapter](../src/translation.rs)
  splits the expression before `.checked_add(1)`. Make the check insensitive
  to whitespace while retaining overflow rejection and deterministic ordering.
- [ ] In the [host integration scenario](../../../../docs/architecture/settings.md#delivery-order-and-acceptance-gates),
  verify that the [Modules lifecycle writer](../src/lifecycle_writer.rs)
  retains settings and nullable intent across grant withdrawal and restoration.
  Check each tenant's revision through Modules. Observe Blog behavior through
  its existing reader after the change.
- [ ] Verify the shared admission boundary for settings edits, grant changes,
  enablement and hooks. Cover first use, dormant edit, disable, compensation,
  stale review, exact replay, post-hook retry and process loss between
  validation and activation. Keep the active release tied to compatible
  settings and prove N/N+1 and rollback under rollout races.
- [ ] Verify generated consumers and the
  [PostgreSQL discovery reader](../src/static_settings_reader.rs) against the
  existing aggregate. Retain localized values, source locale, exact schema
  identity and historical receipts. Block unresolved commands from
  re-execution. Keep dynamic settings recovery and purge independent.

**Evidence.** Run scoped `rustok-modules` settings, lifecycle and policy tests.
Exercise SQLite and PostgreSQL races, mounted GraphQL and native Admin reads,
cross-tenant withdrawal and missing owner bindings. Update the
[write path guard](../../../../scripts/verify/verify-module-control-plane-write-path.mjs)
and the [Blog](../../../../scripts/verify/verify-blog-comments-port-boundary.mjs)
and [Forum](../../../../scripts/verify/verify-forum-edit-policy.mjs) guards
alongside the operations they verify.

## Operation diagnostics

- [ ] For [Digital Case](../../../../docs/roadmaps/platform-delivery.md#functional-mvp),
  explain whether the current operator can post an issue cost. Reuse
  `StaticInstalledModuleView`, `StaticModuleRegistryView` and
  `ModuleEffectivePolicyView`. Separate reviewed selection, installed
  release, observed running build, registration, database readiness,
  tenant policy, settings, provider availability and actor authorization.
  Obtain operation-specific facts from their owners. Mark unobserved
  or stale facts unknown. Keep private policy inputs out of the result.
- [ ] Compare the [CLI](../../../utils/rustok-cli/docs/implementation-plan.md#operator-diagnostics)
  and both authorized Admin views against the real operation. Withdraw
  Accounting for one tenant, revoke an operator grant and restore each
  independently. The second tenant and unrelated stock operations must
  remain usable. An explanation grants no authority to execute.

## Composition changes

- [ ] In [host admission](../../../../apps/server/src/services/platform_composition.rs),
  direct and additive preset confirmation now share exact membership-delta
  validation over the expanded target, including dependencies and co-requisites.
  Unsupported additions/removals cannot enter the active-snapshot replacement
  path. Direct mutation reads an existing owner composition instead of
  bootstrapping one when no active composition exists. The generic replacement
  adapter rejects any changed module entry even if the registry describes the
  target. Exact native version upgrades now use the same candidate
  revision/hash fence, without changing the serving version on queue or build
  completion. Both Admin hosts distinguish candidate preparation from a
  serving upgrade. This is not arbitrary version resolution or deployment
  admission; the local package must already declare each exact target pin,
  including pins of modules retained by the change.
  Upgrade follow-up (2026-12-25, base `03defa84`): 14 selected SQLite-backed
  server tests passed (exact candidate export, success/failure settlement,
  serving version projection, revision conflicts, replay, retained pin drift
  and raw replacement denial, plus existing membership and build CAS paths).
  Next Admin 30 tests and Leptos eight source-contract tests passed. The
  remediation gate passed on `03defa84` and again on `fcd866ca` for
  rustok-admin, rustok-modules and rustok-server (strict all-target Clippy).
  These checks do not establish production release admission or mounted rollout.
  Eight selected SQLite-backed server composition tests passed, including
  individual Blog from Core against the equivalent additive selection,
  unsupported Media installation/removal, raw replacement, missing active
  composition, replay, positive Blog/Forum candidates and unchanged
  manifest/defaults/build queue on denial. The remediation gate and strict
  all-target Clippy passed for the ten affected packages after independent
  baseline lint/test-fixture corrections. Full runtime acceptance of the
  [Blog and Community presets](../../../../docs/modules/module-presets-plan.md#interaction-cases-in-delivery-order)
  and deployment remains open.
- [ ] Check removal against ordinary dependents and co-requisites. Verify
  tenant-only withdrawal separately. Recheck the exact composition revision
  at confirmation and test concurrent requests, retry and failed rollout
  against the last observed release.

## Core lifecycle follow-up: native composition mutation atomicity (2026-12-08)

Native install, uninstall and version-pin changes now validate a complete
candidate manifest before replacing the caller's manifest. A rejected
operation leaves module membership, version pins and default enablement
unchanged. Forum regression source covers late validation failure for all
three operations; compilation and tests are pending.

Core work remaining: native install preview expands the complete missing
dependency/co-requisite closure. Live candidate admission rejects any
unsupported membership delta rather than silently admitting a partially
supported installation. Forum/Blog membership candidate activation, dependency
handling, disabled-module API/routes/events/jobs, both admin/storefront UI
hosts, uninstall build exclusion and update/rollback still need end-to-end
verification. No separate subsystem or new confirmation contract is introduced.

## Artifact HTTP SSRF and deadline hardening (2026-11-27)

The `platform.http` broker now disables process/system proxies for shared and
DNS-pinned clients, bounds DNS resolution, and shares one remaining deadline
across DNS and the complete HTTP exchange. It rejects zero timeout/response
limits and uses checked response-size arithmetic. Focused source regressions
were added; compilation, formatting and tests remain pending.

## Artifact object capability effect fencing (2026-11-27)

The server-composed `platform.data.objects` resolver now receives the same
SQL effect authorizer as structured data and events. Object metadata reads and
writes, idempotency receipts, upload-session/chunk transitions, completion
claims and replay paths lock the exact execution authority in their owner
transactions and reject active namespace migration holds. Chunk bytes are
staged before opening the owner transaction; session, quota and migration
state are revalidated before the chunk row is committed. The server also revalidates installation, policy, direct
authority, security and lease state after object-store reads before releasing
bytes. Upload completion replay resolves the object receipt by the session's
stored idempotency key, and begin replay returns the completed object result.

Physical object-store bytes remain outside SQL transactions. Known denied
commits compensate private staged bytes; ambiguous outcomes retain them for
safe reconciliation. Orphan collection and production fleet/write/retention
cutover remain open. Source regressions were added; compilation, formatting
and tests remain pending.

## Scope

Own the mandatory Core module control plane: identity, releases, marketplace,
installation, composition, lifecycle, effective policy, build/publication
orchestration, rollback, and static promotion. Optional module implementations
must not become server Cargo dependencies through this crate.

The cross-component sequence and completion rules are defined by the
[canonical module-platform plan](../../../../docs/modules/module-control-plane-consolidation-plan.md).

## Release and Data Rollback Readiness

- Runtime kind: `Core`
- Rollback unit: `Platform`
- Data boundary owner: `module_transition_checkpoints`, `module_retention_holds`, `module_artifact_admission_commands`, `module_executor_readiness_receipts`, `module_source_object_receipts`, `module_source_object_retention_holds`, `module_operations_tool_releases`, `module_operations_tool_maintenance_operations`, `module_operations_tool_assignments`
- Native migrations: `m20260903_000047_artifact_data_copy_operations`, `m20260903_000048_artifact_data_object_copy_operations`, `m20260904_000051_static_localized_settings`, `m20260904_000052_static_settings_change_cursor`, `m20260904_000053_static_settings_source_locale`, `m20261022_000057_admitted_oci_releases`, `m20261022_000058_module_source_objects`, `m20261022_000059_module_operations_tool`, `m20261029_000088_scoped_admission`, `m20261030_000089_lifecycle_hook_settings`, `m20261102_000090_journal_uuid_uniqueness`, `m20261103_000091_tenant_identity_indexes`, `m20261117_000092_delivery_claim_tokens`, `m20261117_000093_settings_claim_fences`
- Supported migration policy: `AdditiveOnly`
- Predecessor standby strategy: `Standby DB + CAS Holds`
- Rollback eligibility: `AutomaticSingleAttempt`
- N/N+1 compatibility: Durable intent journal before CAS mutations; CAS-protected receipts; inert release definitions keyed by `(release_digest, module_slug, permission_key)`; scoped install projects under `(scope, installation_id)`. Bounded migration plan digest verification. **Compatibility gap:** claim-fencing migrations `000092`/`000093` do not support mixed old/new workers or writers; all legacy static aggregate claims must be reconciled before `000093`. Neither migration permits automatic downgrade. The cross-owner aggregate guard and its tests are source-wired but unverified; an approved compatible rollout strategy and Rust/PostgreSQL/RLS/concurrency verification remain release blockers.
- External side effects & fences: Monotonic release-security epoch checks and owner operation locks (`derive_canonical_conflict_keys`, `fleet_operations_tool`) exist; terminal production traffic/job/write fences and fleet convergence evidence remain incomplete. Queue-drain contracts and retired-generation rejection do not by themselves prove production fencing.
- Uncertain-outcome recovery: `DataBackfillCoordinator` remains a memory-store prototype without production persistence or verified uncertain-outcome reconciliation; `ReleaseAdmissionIntentJournal` recovery scan and single-attempt predecessor recovery for operations tools have separate owner evidence. Durable backfill integration remains required.
- Responsible module owner: Platform Foundation Team

## Shared migration assessment (2026-11-05)

The [shared assessment ADR](../../../../DECISIONS/2026-11-05-migration-safety-assessment.md)
replaces the independent preflight safety boolean/reasons with the same
foundation assessment used by schema summaries. Maintenance and unknown remain
rejections with empty diagnostics; missing settings protection also rejects.
Governed transitions, coordinator admission and data-upgrade evaluation use one
receipt predicate. The coordinator binds operation/module identity before any
checkpoint. Incomplete wire bodies have no safe default; checkpoints retain
their existing persistence schema.

This is the bounded migration-fact cutover. Native observed-schema and exact
authorized phase execution, release sealing, consolidation replacement admission,
full conflict exclusion and DB-aware scaffold generation remain in their existing
plans. Source-summary receipts do not authorize those capabilities.

Scoped verification on the task branch:

- `cargo test --locked -p rustok-modules --no-default-features --lib`: the
  library run passed 428 tests with two PostgreSQL tests ignored. It included
  the actual dynamic preflight producer's unchanged-contract and changed
  settings/data/persistence/lifecycle cases.
- The selected integration targets `migration_and_settings_safety_tests`,
  `transition_coordinator_tests`, `point_of_no_return_and_irreversibility_tests`,
  `data_copier_tests` and `transition_service_tests` passed 27 tests. The settings
  fixture was corrected to reject candidate-only defaults instead of expecting
  a predecessor-incompatible normalized value.
- After reconciliation with `origin/main@1ab9b8a234c15fe91d07d43f19461a32f82564d2`,
  the same module library and selected integration targets passed again.
  `rustok-core` migration tests passed 2/2; the independent migration library
  passed 16 tests with one PostgreSQL test ignored (including ten schema
  classifier tests and the existing observer/bootstrap assertions).
- `cargo clippy --locked -p rustok-core --lib -- -D warnings` and
  `cargo clippy --locked -p rustok-migrations --no-default-features --lib -- -D warnings`
  passed. Two existing observer nested conditionals were collapsed without
  changing redaction or dump-guard behavior to satisfy the latter check.
- `cargo check --locked -p rustok-migrations --lib` passed with the normal
  composed module set. Existing Commerce warnings about the deprecated Brand
  API remain outside this change.
- Architecture dependency/import validation and diff whitespace checks passed.
- The remediation gate passed, including `cargo clippy --package rustok-modules
  --all-targets -- -D warnings`. After reconciliation, it passed again with
  `--crate rustok-core` and all-target Clippy. Foundation migration-assessment
  tests passed 2/2, including incomplete and unknown serialized-state rejection.
- Production native phase execution, PostgreSQL schema equivalence, fleet
  exclusion and full client/deployment recovery were not exercised by this
  change. The global ADR check reports pre-existing registry/template errors
  in the Pricing, Product Relations and Region decisions; the new ADR is not
  among its reported failures.

## Current state

Storage Generation Authority remains incomplete. The published CAS staging
boundary now uses create-only writes, validates canonical stage identity
and exact buffered file content, and rejects noncanonical inventory paths.
Source regression coverage is added; execution remains pending.

Direct uploads and chunks, snapshot copies, and restore copies now allocate
permanent owner-scoped physical keys before external writes. Copy intents bind
the exact source namespace as well as the destination namespace; source keys
must match the snapshot manifest and be published/non-retired while a copy is
in progress. Publication commits with live metadata. Snapshot collection and
object GC retire keys before external deletion, and NotFound is accepted only
for an exact registered retired identity. Migration 000230 backfills surviving
historical object, operation, chunk, candidate, snapshot and intent evidence,
retires snapshots already in collection, and aborts on conflicting or reused
physical keys. Unreferenced historical orphans cannot be reconstructed and
still require offline recovery. Object migration and published CAS generation
cutover remain open. See the accepted
[physical object identity ADR](../../../../DECISIONS/2026-12-08-module-physical-object-identity.md).

Published CAS now has permanent physical allocation and exact-generation
GC in the explicit owner composition (000233–000235). Migration 000236 and
`prepare_legacy_blob_generation` implement per-digest non-serving legacy
byte preparation: a committed one-shot allocation, create-only copy,
source/target digest and size verification, and immutable selected receipt.
A retry never writes an allocated key; replay checks both actual objects.
No copy allocation is published or collectible by this path. Migration
000237 introduces the permanent `legacy` -> `draining` ->
`database_drained` phase row and owner maintenance API. Admission triggers
close new reservation/GC/node claim births at the drain transition, and
database confirmation requires the actual durable admission sets to be empty.
Existing claims can settle; no expiry-driven completion is introduced.
Operation identity and phase cannot reset or skip. The migration remains
legacy until explicitly invoked; this is not a complete fleet-drain proof.
Migration 000238 binds owner-composed published legacy PUT/DELETE to a
committed per-attempt receipt under the phase fence; terminal responses
settle the exact receipt, unknown effects remain unresolved, and the drain
cannot confirm while any such receipt remains. The node agent now has a
read-only CAS adapter. Staging/generation keys are separate, and unbound
constructors or old/direct provider clients do not share the journal.
Migration 000239 binds new published-key effects to a permanent worker UUID
and pinned legacy revision; owner clones share the lazy registration, and
new registrations/effects fail closed once the epoch advances. Historical
unattributed effects remain intact. This is not full process registration or
shutdown evidence; staging/generation and external clients remain outside.
Migration 000240 implements the trusted offline reconciliation receipt and
bounded unresolved-effect inventory. Exact effect and drain identity,
unique evidence UUID/digest, exclusive settlement and immutable replay
are enforced. External proof acquisition, authentication and retention
remain the responsibility of the trusted maintenance authority; no
production verifier/caller is wired.
Migration 000241 delivers local worker shutdown acknowledgement with a
clone-shared admission gate, durable effect settlement check, exact
drain-bound receipt and unacknowledged worker inventory. The server
maintenance loop attempts the receipt after its graceful exit from work.
Other compositions, crashed/previously stopped workers and whole-process
shutdown evidence still require independent proof. The separate trusted
offline attestation command binds that proof to the exact registration and
drain, but does not authenticate it; no production verifier or automatic
recovery acknowledgement is wired. No timeout substitutes.
Migration 000242 delivers the durable credential-fence manifest commitment,
exact offline attestation receipt and independent status fields. The
existing shared runtime is not a per-worker credential issuer. Complete
deployment target/principal inventory, actual provider/OS denial,
credential reissuance control and independent live verification remain
open; no production credential fencing is enabled.
The AWS S3 offline policy tool now implements reviewed prefix denies and
bucket configuration guards, preconditions, exact replay and readback.
The generation owner supports separate clients without fallback. Complete
deployment inventory, role assumption/reissuance prevention, non-AWS
provider enforcement and independent verification remain open.
The remaining cutover must establish complete worker shutdown evidence
and provider/credential fencing, externally verify unresolved effects and settle outstanding
claims without timeout takeover, freeze and
re-verify complete retained/referenced bytes and copy evidence, switch
production readers/writers/claims/GC under durable monotonic authority, and
only then permit separately authorized legacy cleanup. Reserved orphan
reconciliation and replacement of a lost selected receipt require explicit
fresh-allocation authority. Production storage, migration, PostgreSQL
concurrency and interruption verification remain open; tests are unrun.

The static N/N+1 settings guard is not complete. The static distribution build
and admitted release do not retain the predecessor and candidate settings
schemas, and the in-memory guard is not tied to an owner-held rollout fence.
The host now rejects unknown modules and missing or unavailable package
manifests during settings-schema resolution, rather than treating them as empty
schemas. Both server release Docker images omit those source package manifests,
and the schema resolver also reloads `modules.toml` from the filesystem rather
than resolving it from the active distribution. Fresh settings and enablement
commands therefore remain unavailable when that evidence is missing. Settings receipt
fingerprints contain the normalized value,
not the original input or exact schema, so simply rejecting a now-missing
schema before receipt admission can prevent a previously completed command
from replaying. The rollout must retain release-bound schema evidence
and preserve or explicitly reconcile existing receipt identities; neither an
empty-schema fallback nor guessing historical normalization is safe.
The owner rejects both ordinary and reviewed settings writes when an unresolved
tenant or platform checkpoint with a predecessor is detected, without treating
an artifact descriptor as static-release schema evidence. That check is not
atomic and static distribution rollout state is not covered. The server now
supplies the active schema for ordinary enables and enable-direction compensation;
the owner validates under its lifecycle claim and commits the normalized value.
When that host schema lookup fails, the lifecycle owner checks the journal first:
an exact completed command can replay, while a new enable fails before journal
admission or claiming the aggregate. This ordering does not establish that a
successfully loaded filesystem schema belongs to the serving release, nor does
it resolve historical settings-receipt normalization. The server and writer
still assemble composition and effective-policy context before the journal
lookup, so failures in that earlier work can still prevent a lifecycle replay.
The host co-requisite loader also substitutes an empty set when a package
manifest is missing; release-owned policy evidence is needed before that
effective-policy projection can be considered safe in those images.
Both [server](../../../../apps/server/src/installer_execution.rs) and
[CLI](../../../utils/rustok-installer-cli/src/lib.rs) installers supply
[compiled schemas](../../rustok-distribution/src/static_settings.rs) for the
selected composition. A fresh seed enable fails before journal admission on
missing evidence. Disable and exact
completed-command replay do not need a new schema. Deterministic replay
recovers the original command revision from the owner journal, handles a
concurrent same-key admission, and checks that the persisted enablement intent
still matches after replay. A missing historic revision or changed intent fails
closed. This post-replay read is not a fence against subsequent writes.
Dated claims below that describe the schema guard as delivered do not
establish those guarantees. Completion requires immutable schema evidence in
the build and release, a rollout-owned transactional fence shared by all static
settings and lifecycle writers, installer upgrade and replay evidence, and
PostgreSQL race and recovery tests. Post-hook retry binds the source operation
and compares the current settings with the digest recorded with the original
state commit; absent historical evidence blocks retry, and the original failure
and retry completion resolve atomically. Artifact settings writers still lack a
shared lifecycle fence. The reviewed enabled comparison also needs
the complete effective policy rather than defaulted tenant intent.

Static normalized, localized settings and source-locale commands retain
processing receipts on uncertain claim or cleanup, and do not release claims or
finalize receipts after rollback failure. Static normalized settings explicitly
roll back before cleanup on tenant-scope setup failure, and retain the request
fingerprint after retryable errors; locale writes retain it for database errors.
The shared receipt lease still reclaims processing after five minutes, but
settings now lock the receipt before aggregate acquisition, mutation and cleanup.
A durable fence relates a receipt to its aggregate lease token, so exact reclaim
can transfer only its own claim and cannot accept a journal or another settings
namespace merely because the caller UUID matches. Unknown or expired journal
claims are not stolen by settings. A predecessor with an old receipt token
cannot acquire, mutate or clean up after reclaim. Legacy active claims are not
identifiable this way: migration `000093` requires all old writers stopped and
active claims reconciled before it proceeds. Mixed-version rollout and automatic
downgrade are not supported, leaving a release-compatibility gap. The new Rust
regressions are unrun; PostgreSQL/RLS, crash and concurrent-reclaim/rollback
verification is still needed. External side effects and static rollout/schema
fences are separate concerns.

The server lifecycle tests using real SQLite migrations exposed a UUID storage
mismatch: SeaORM/SQLx writes tenant IDs as blobs while parts of the module
control plane bind hyphenated text. Lifecycle aggregate and `tenant_modules`
foreign keys require the exact stored parent key. Journal admission, aggregate
claims and override/settings writes now resolve that key in each SQLite mutation
statement, reject ambiguous parents and orphaned rows, and support both stored
representations. Aggregate claim comparisons also recognize native and text
claim keys. Override updates constrain the previously read row and enablement
intent, so a concurrent replacement or toggle cannot silently overwrite it.
The selected static settings seam also exposes exact grant independently from
nullable/effective enablement, for Pages builder feature admission. The same
owner read implementation supplies ordinary and caller-transaction reads;
absence cannot be inferred from denial. Host ordinary and native transaction
selection are independent and honor explicit withdrawal. On base `918ce55e27`,
689 Modules tests passed (67 ignored), including SQLite disabled-intent vs grant
denial/absence in both read modes. The real `mod-pages` host selection test
passed. The PostgreSQL missing-row gate regression now also asserts exact grant
contention; it remains ignored locally for lack of a disposable PostgreSQL URL.

The shared static settings reader, lifecycle policy reader, transaction-bound
policy consumer, and bounded operator override snapshots now recognize either
SQLite UUID representation only when it matches the unique key published by
the tenant-owned `tenant_identity_keys` SQLite projection. They
reject duplicate parent identities, mixed representations, and orphaned rows
instead of merging them. Static lifecycle snapshots now apply the same identity
check, including orphaned aggregates outside the requested page. The watchdog
checks claims in its transaction using both valid representations before it
classifies an operation as abandoned, and releases an expired matching claim in
that same snapshot. It also validates each candidate tenant's journal identity
before changing statuses; a corrupted tenant aborts the batch and requires
operator reconciliation. Recovery and legacy replay derive recorded override intent
through the same identity-checked tenant-state reader. SQLite journal
idempotency lookup now checks both native and canonical hyphenated text forms
for tenant and request keys, validating the tenant-owned identity projection
in the same statement. The journal inserts using the unique stored parent key
and rejects conflicting or orphaned journal rows in the insertion statement.
Existing rows with a valid text tenant key and native operation and idempotency
keys can replay; text-encoded operation or idempotency keys and multiple matching
rows fail closed and require reconciliation. The new normalized unique index
prevents mixed-encoding journal duplicates after migration; existing collisions
block migration and require operator reconciliation. SQLite static lifecycle
owner reads and writes recognize simple, hyphenated, URN and braced UUID text
case-insensitively, retain exact physical
foreign-key matching, and reject orphaned rows even outside a requested module.
Journal lookup by ID applies the same parent and orphan checks; unsupported
text operation and idempotency keys are rejected. The tenant and module owner
indexes in `m20261103_000003_tenant_identity_index` and
`m20261103_000091_tenant_identity_indexes` support those comparisons. This is
not a complete UUID cutover: other SQLite control-plane readers remain
unresolved. Legacy
text-encoded journal operation and idempotency keys
still require explicit reconciliation. Host-level execution using the full
production migration chain, concurrent processes, and crash/restart recovery
remains unverified; fixture evidence below does not establish those guarantees.

On 2026-11-03, in-memory SQLite execution identified that simple, URN and
braced text UUIDs could make an explicit disabled setting appear absent. The
static lifecycle owner now includes all formats accepted by the Rust UUID
parser in its indexed lookups and checks each child against the exact physical
parent key. The module-owned migration adds a normalized unique journal index
covering all supported UUID forms: existing collisions fail the migration and
require reconciliation rather than automatic data rewriting.
The policy revision cursor also recognizes those tenant UUID forms on reads,
insertion and sequence-checked updates. A normalized unique index prevents
distinct physical keys from creating separate cursors for the same logical
tenant and consumer. Existing conflicting cursors stop migration and require
operator reconciliation; they are never merged automatically.

The owner boundary has a standalone dependency profile: `rustok-modules` does
not directly import or depend on AI, product, commerce, MCP, Alloy, Leptos,
Axum, or Async-GraphQL. Its runtime foundation uses only the neutral
`rustok-api/runtime` feature, keeping HTTP and GraphQL frameworks out of the
module control plane. The repository verifier checks both this dependency
boundary and the module-owned admin transport for backend write/build logic.

As of the 2026-10-25 R3-11 remediation, durable replay identity is semantic:
the durable scope and idempotency key are combined with an explicit semantic
fingerprint. Stored trace, correlation, and free-text reason values remain
audit evidence, but they no longer decide whether a retry replays or
conflicts. Actor remains part of identity only where an owner explicitly
defines a replay-principal or authorization partition. Dated slices below
that describe a changed trace, correlation, or free-text reason as an
idempotency conflict record the contract at that time and are superseded by
this rule. This paragraph records implementation state, not a new compile or
test claim.

Interactive artifact-binding receipts are not an exactly-once side-effect
fence. Their advisory 60-second pending lease can expire at the declared maximum
binding execution timeout. Expiry and ambiguous execution failures park the
receipt for reconciliation; neither deletes it nor permits a second execution.
The original operation may still commit its proven result after expiry, matched
by exact operation and request identity. A future reconciliation workflow must
fence late completion before acting. No fenced executor or guest-visible
reconciliation contract yet establishes whether side effects occurred after
process loss. Crash-safe replay and effect-owner reconciliation remain open.

## Numeric setting boundary follow-up

The source compares integer JSON values exactly against represented finite `f64`
bounds and rejects an out-of-range `2^64` floating integer. Integer schemas
reject `f64` bounds with absolute value at least 2^53, where the declared value
may already have rounded before owner validation. This is deliberately
conservative and also rejects exactly representable large bounds. Schema bounds
remain `f64`, so an exact schema-boundary contract and migration across manifest
and UI projections remain open. The [Settings library](../../../libs/rustok-settings/docs/README.md)
checks integer literals before decoding and preserves integral floats in
the existing receipt representation. The SQLite replay fixture writes the
original representation and resubmits through the shared parser using the
same key, actor and expected revision.

## Current verification evidence

On 2026-11-03, the scoped `rustok-modules` library suite passed 423 tests
with two ignored before the cursor change, and the `rustok-tenant` SQLite index migration test passed.
After the cursor change, the `policy_commit_guard_sqlite` target passed 10 SQLite tests with one ignored,
and the transition/retention target passed 7 tests. The ignored PostgreSQL
policy-read test and the PostgreSQL post-hook recovery test passed separately
against the configured test database. These include UUID representations,
duplicate and orphan rejection, index use, settings and journal replay, and
claim fencing with real SQLite foreign keys in scoped fixtures. They do not
establish full server migration, multi-process or production recovery evidence.
Existing conflicting cursor identities were also exercised with the migration
SQL in an in-memory SQLite transaction: index creation failed, retained both
rows and rolled back the created indexes. The full library suite must be rerun
after the cursor change.

On 2026-11-02, `cargo test -p rustok-modules --lib -j 2` passed 417
tests with 2 ignored. The scoped `policy_commit_guard_sqlite` integration
target passed 7 SQLite tests; its separately selected ignored PostgreSQL test
also passed against the configured database. These verify bounded policy and
operator reads, mixed UUID rejection, and SQLite foreign-key isolation in the
fixture, and cover native/text revision reads, native claim reaping, legacy
journal rejection, native journal replay on both backends, and the normalized
SQLite index's collision and rollback behavior. Owner-level fixtures with
SQLite foreign keys also execute native-parent toggle, exact replay and disable,
plus settings writes/replay with native and text parents. These use scoped
fixture schemas, not the complete server migration chain. A PostgreSQL
post-hook recovery test passed separately. The tenant owner's SQLite projection migration test passed,
as did `verify:tenant:fba` and the architecture dependency guard. Applying the
tenant migration before the new SQLite reads is required.
The owner transition/retention integration target passed 7 tests after the
journal fixture was aligned with the tenant identity contract. SQLite journal
admission and replay were also exercised with real foreign keys, including a
text parent, missing and duplicate parents, and an orphaned journal row. A
focused reaper regression additionally verifies that a later invalid tenant
rolls back the status change of an earlier valid operation in the same batch.

On 2026-09-14, the canonical structured-copy API and consolidated pending schema
were replaced together with durable frozen-page admission, shared source/target
holds between pages, and current-policy reconciliation. File-backed SQLite copy
tests pass 11/11, including reservation without writes, receipt-commit rollback,
reopen/reconciliation with current policy/quota, immutable frozen evidence, and
between-page write/reference rejection through the actual hold guards.
Owner library tests pass 308/308, object-migration tests 3/3, purge/recovery
integration 1/1, and snapshot/post-purge recovery integration 1/1. Locked offline
owner library check, scoped owner clippy with `-D warnings`, and server check all
exit 0. The write-path verifier, locked no-dependency metadata, and
`git diff --check` also pass. These checks cover the stated owner/adapter
boundaries and bounded fixture behavior, not production traffic/job/write or
complete-operation retention fences, PostgreSQL crash/race recovery, host recovery
composition, or durable additive backfill. FFA remains `not_started`; FBA remains
`boundary_ready`.

On 2026-09-06, dynamic transition persistence was consolidated behind
`SeaOrmModuleTransitionService`. Activation now aborts unless its checkpoint
and predecessor retention hold are persisted. Explicit convergence requires
authenticated `modules:manage` evidence, exact tenant scope, revision CAS, and
idempotency; its operation receipt, checkpoint, hold release, and outbox event
commit atomically. `rollbackTenantArtifact` is the sole dynamic serving
recovery command and now verifies the activation-recorded direct predecessor
before atomically updating both admissions, the transition checkpoint, and its
hold. The former `triggerModuleRecovery` transport was deleted because it
claimed recovery without changing serving state. Watchdog convergence uses the
owner transaction; stale security epochs fail closed and retain evidence when
no fresh capability grant exists. Leptos and Next admin clients consume the
same revision/idempotency finalization contract.

The same closeout made transition queries an explicit owner API. Server
lifecycle and settings guards no longer read `TransitionCheckpointStore`
directly or ignore storage failures; they use exact-tenant owner queries and
fail closed. SQLite UUID parent/foreign-key storage is consistently BLOB-backed,
numeric persistence uses checked conversions, and the write-path verifier now
rejects host transition-table writes, direct transition-service construction,
and reintroduction of the deleted status-only recovery transport.

The transition-control slice now uses one browser-safe contract in
`rustok-api`: `ModuleTransitionCheckpointView`,
`ModuleTransitionStateView`, and `ModuleRetentionHoldView`. The owner produces
those projections; GraphQL adapts them to its schema and the Leptos transport
selects either its native server functions or the same GraphQL operations.
Neither Admin adapter owns a duplicate transition DTO or a status-only recovery
command. This closes the transition slice of the remaining Phase 7 DTO and
dual-path parity work; the broader Phase 7 aggregate remains open for its other
control-plane families and complete scenario matrix.

The static lifecycle recovery slice likewise uses the owner-issued
`rustok-api::ModuleOperationRecoveryPlanView`. It deliberately redacts override
and trace evidence while retaining the action and retry facts operators need.
The GraphQL adapter consumes this projection directly, and the Admin entity is
only a re-export of the canonical contract rather than a local recovery DTO.

Explicit static lifecycle rows now use the same contract discipline through
`rustok-api::StaticTenantModuleView`. `ModuleLifecycleDbWriter` joins the
override and its lifecycle revision before a transport receives it; GraphQL and
native Leptos therefore cannot produce divergent synthetic revision defaults.
The server composes `SharedStaticModuleLifecycleReader` from the same active
manifest normalization and co-requisites used by GraphQL; native Admin reads
owner-issued tenant views and checked browser-safe revisions through that port,
fails closed on a missing revision, and never decodes manifest defaults.
The Admin `TenantModule` and mutation result are aliases of that shared type. Tenant
override list reads constrain the owner query to native members of the serving
composition before applying the row limit. Rows and lifecycle revisions for
absent modules are retained and can be projected again after reinstall;
GraphQL and the native Admin cannot read the absent module's settings directly.

The complete static module registry now uses the browser-safe
`rustok_api::StaticModuleRegistryView`. The server composes
`SharedStaticModuleRegistryReader` once per host runtime; its adapter resolves
one active composition and applies catalog metadata, effective policy, checked
lifecycle revisions, and preferred/fallback locale before GraphQL or native
Admin maps the result. Admin aliases the DTO, and no transport retains
build-time manifest metadata, direct registry/lifecycle reconstruction, or
synthetic UI defaults.

The immutable static-composition concurrency token likewise uses
`rustok-api::ModuleCompositionSnapshotView`. The owner projects only the
revision needed for optimistic concurrency; GraphQL adapts it and Admin
re-exports it, keeping the manifest and digest private.

Installed static modules now share the browser-safe
`rustok-api::StaticInstalledModuleView`. The server alone adapts its active
manifest, supplies `SharedStaticInstalledModuleReader` to native Admin, and
maps the same projection in GraphQL. Admin aliases the canonical DTO; neither
transport can expose source-control or filesystem locators from the manifest.

Effective availability now uses `rustok-api::ModuleEffectivePolicyView` with
per-module owner decisions, one policy revision, and a stable redacted denial
taxonomy. The complete `ModuleEffectivePolicy` facts remain owner-private. The
server composes `SharedModuleEffectivePolicyReader` with the active manifest's
normalized co-requisites, so GraphQL `moduleEffectivePolicy` and the native
Admin function resolve the exact same decision. `EnabledModulesProvider`
and the module registry re-resolve that owner decision after lifecycle commands
instead of locally changing a boolean set. Core identity is not reintroduced
when the exact owner policy marks it unavailable.

Verified on the current tree by:

- `cargo clippy --locked -p rustok-modules --tests -- -D warnings`.
- `cargo test --locked -p rustok-modules --lib` (295 passed) and the targeted
  transition, rollback, data, executor, policy-cache, operations-tool, Rhai,
  and source-object integration suites (43 passed).
- `cargo check --locked -p rustok-server -p rustok-admin` and the server
  GraphQL transition lifecycle/parity suites.
- Effective-policy, static installed-module, and static lifecycle projection
  cutovers passed the focused owner-policy test, `cargo test --locked -p
  rustok-api --lib module_composition` (2 passed), the focused server mapping
  test, `cargo test --locked -p rustok-server --lib
  services::platform_composition::tests::installed_module_view_redacts_private_manifest_locators`
  (1 passed), `cargo test --locked -p rustok-modules --lib
  lifecycle_writer::tests` (2 passed), `cargo test --locked -p rustok-server
  --lib services::effective_module_policy::tests` (2 passed), and `cargo test
  --locked -p rustok-server --test module_graphql_native_parity` (4 passed).
  `cargo check --locked -p rustok-admin --features ssr`, `cargo xtask module
  validate modules`, `cargo xtask module test modules`,
  `scripts/verify/verify-module-control-plane-write-path.mjs`, the Tenant Admin
  boundary verifiers, and the architecture/host-FFA guards also passed. The
  linker stdout notices were compiler-generated; Rust's future-incompatibility
  notice names `proc-macro-error2`.
- `cargo test --locked -p rustok-events`, including canonical committed event
  digest verification.
- The architecture, module control-plane write-path, event digest admission,
  index refresh event-family, and Fly internal-link repository verifiers.
- `npm run lint -- --quiet` and `npm run typecheck` in `apps/next-admin`.

On 2026-09-04, Separately Signed Operations-Tool Release and Maintenance Operation Ledger were delivered per Section 1 (Item 1782) of the Rollback Plan:
- `crates/modules/rustok-modules/src/migrations/m20261022_000059_module_operations_tool.rs` created persistent tables:
  - `module_operations_tool_releases`: Ed25519-signed release metadata (`package_digest`, `controller_digest`, `reconciler_digest`, `agent_digest`, `protocol_revision`, `signer_key_digest`).
  - `module_operations_tool_maintenance_operations`: canonical operation ledger with bounded predecessor recovery (`recovery_attempts <= 1`), a canonical digest plus complete platform command context for both mutable commands, and a durable one-active-operation fleet fence.
  - `module_operations_tool_assignments`: per-host desired/observed component assignments with typed, idempotent supervisor outcomes.
- `crates/modules/rustok-modules/src/operations_tool.rs` implemented `OperationsToolService`, `OperationsToolRelease`, `OperationsToolProtocolMatrix`, `VerifiedOperationsToolRelease`:
  - Strict Ed25519 signature verification over canonical JSON bytes.
  - Signer public key digest pinning and expiration interval checks.
  - Protocol matrix compatibility verification against control-plane protocol.
  - `start_maintenance` accepts only a platform-scoped `ModuleCommandContext`, rejects changed idempotency evidence, reserves the fleet fence, and atomically writes the ledger plus all host component assignments (`controller`, `reconciler`, `agent`).
  - Every supervisor report echoes the exact current desired digest and has a typed `converged` or `failed` outcome. Divergent convergence, stale desired generations, and changes after a terminal assignment are rejected; exact repeats are idempotent. A failed observation moves the operation to `recovery_required` and preserves the fleet fence.
  - `authorize_predecessor_recovery` accepts its own platform-scoped `ModuleCommandContext`, exactly replays its durable authorization evidence, verifies predecessor release preflight, is admitted only from `recovery_required`, atomically re-points desired digests while clearing prior observed evidence, and retains the fleet fence until target or predecessor assignments converge.
- Verified by:
  - `cargo test --locked -p rustok-modules --test operations_tool_tests` (5 passed).

On 2026-09-04, Media-Neutral `SourceObjectStore` and CAS Cutover were delivered per Section 1 (Item 1804–1811) of the Rollback Plan:
- `crates/modules/rustok-modules/src/migrations/m20261022_000058_module_source_objects.rs` created tables `module_source_object_receipts` (with RLS tenant isolation) and `module_source_object_retention_holds`.
- `crates/modules/rustok-modules/src/source_object.rs` implemented `SourceObjectStore` with media-neutral digest-addressed blob layout (`<cas_root>/<digest_hex>`), idempotent preparation receipts, and retention holds.
- `crates/utils/rustok-build-source` updated to read and inspect media-neutral archives directly.
- Verified by:
  - `cargo test --locked -p rustok-modules --test source_object_store_tests` (4 passed, 0 warnings).
  - `cargo test --locked -p rustok-build-source` (7 passed, 0 warnings).
  - `node scripts/verify/verify-module-source-archive.mjs` (passed).

The disconnected Rhai authoring package service and its unused persistence table
were removed. It had no production caller and formed a second source-CAS and
package-receipt authority beside the active Alloy release path. Alloy now selects
the exact reviewed immutable source revision and delegates only
`stage_alloy_authored` to the module owner; the owner remains the sole registry
writer and later artifact attachment and validation use the same canonical
publish-request aggregate. Completing canonical authoring and packaging remains
tracked in the cross-component Phase 6 work rather than retaining an
unreachable parallel implementation. The owner-side Phase 6 publication path
now reloads the immutable Alloy stage, revalidates its exact descriptor against
canonical workspace bytes, and lets the registry-validation worker publish and
Cosign-sign and attest deterministic OCI evidence before isolated verification
records only platform admission. It never creates a build-service attestation for an
Alloy-authored workspace.

Snapshot-copy and restore reservations now run through the actual owner pipeline.
Each reservation binds tenant, stable owner, opaque target instance, operation,
full request digest, source key/digest, and manifest entry. Exact replay retains
one owner-selected target key. Conditional publication is followed by a re-read
of actual bytes; copy completion commits with exact metadata in one transaction.
Reconciliation retains missing or mismatched parents as unresolved. Age does
not authorize orphan deletion. The host must provide the real StorageRuntime
to ModuleControlPlane::artifact_data_snapshot_intents.

Restore holds the source snapshot before copying. Collection admission and
resume recheck active holds under the snapshot lock. Restore commits only after
re-reading target records, objects, indexes, and index-contract metadata,
comparing the complete normalized logical manifest, and re-hashing target object
bytes. It seals the non-serving instance as verified with a fingerprint binding
source manifest, target scope, and private object keys. Schema guards reject
writes, deletes, rollback to staging, and changes to retained verification
evidence. This is isolated restore evidence, not authorized recovery cutover.

The post-purge ledger has been replaced with real owner-derived recovery.
Prepare binds one retired installation, exact purge receipt, reference/tombstone
revisions, complete context, and source snapshot. It allocates a fresh instance
and source recovery hold, invokes actual restore, and records observed restored
counts and the sealed fingerprint. A separate cutover command authorizes on
the transaction, re-verifies target content/bytes, and CASes the owner reference
while preserving the permanent source tombstone. Full prepare/cutover digests
govern replay before mutable lifecycle checks. Schema guards protect command
identity, verified evidence, and terminal receipts. The focused purge/recovery
integration passes 1/1 including actual objects, corrupt target bytes rejecting
CAS, denied actors/revisions, and terminal replay after later lifecycle changes.
Fixture policies are bounded test evidence. Production host ports/transports,
fences, retention/hold policy, and recovery outbox facts remain open.

On 2026-09-03, Bounded Artifact-Data Snapshot Readiness and Platform PostgreSQL Recovery Evidence were delivered per Section 4 of the Rollback Plan:
- `crates/modules/rustok-modules/src/data_snapshot_readiness.rs` implemented `ArtifactDataRecoveryReadinessService`:
  - `evaluate_snapshot_readiness`: evaluates whether a valid, ready snapshot with a SHA-256 manifest exists within operational SLA (`max_age`) and unexpired retention (`retain_until > now()`). Staging or unready snapshots are rejected.
  - `evaluate_platform_recovery_evidence`: evaluates and attests database platform recovery capabilities (PostgreSQL WAL LSN checkpoint and replication mode, or SQLite page state) with cryptographic SHA-256 evidence digests.
  - `attest_recovery_readiness`: generates combined `ArtifactDataRecoveryReadinessAttestation`. Enforces the platform architectural invariant `automatic_restore_authorized = false`, proving readiness without granting automatic restore authority.
- `crates/modules/rustok-modules/src/control_plane.rs` exposed `artifact_data_recovery_readiness()` on `ModuleControlPlane`.
- Verified by:
  - `cargo test --locked -p rustok-modules --test snapshot_readiness_and_recovery_evidence_tests` (2 passed, 0 warnings).
  - `node scripts/verify/verify-module-control-plane-write-path.mjs` (passed).
  - `node scripts/verify/verify-module-build-worker-isolation.mjs` (passed).

On 2026-09-03, Data-Upgrade Phase, Irreversibility, and Point-of-No-Return Fences were delivered per Section 4 of the Rollback Plan:
- `crates/modules/rustok-modules/src/data_upgrade.rs` implemented `evaluate_data_upgrade_decision`, deriving `DataUpgradePhase` (`Compatible`, `MaintenancePreCutover`, `PointOfNoReturn`, `Completed`) and irreversibility from owner evidence: `MigrationPreflightReceipt` (additive safety, cross-revision copy requirements), live settings schema intersection validity (`settings_intersection_valid`), unmigrated live object counts, and committed point-of-no-return state.
- `crates/modules/rustok-modules/src/conflict_fences.rs` added `Traffic` and `JobQueue` conflict key scopes and implemented `derive_point_of_no_return_fences`, combining ReleaseUnit, DataMigrationOwner (write), Traffic, JobQueue, Namespace, and Topology fences.
- `crates/modules/rustok-modules/src/transition_coordinator.rs` added `ModuleTransitionState::PointOfNoReturn`, `TransitionCoordinatorError::PastPointOfNoReturn`, and `commit_point_of_no_return`, enforcing point-of-no-return commitment with traffic/job/write fences before any irreversible, destructive, or compensating effects, and strictly forbidding subsequent rollback/recovery attempts.
- Server (`apps/server/src/graphql/transition_lifecycle.rs`) and Admin UI (`apps/admin/src/features/modules/components/transition_control_card.rs`) updated with `PointOfNoReturn` parity, warning banners, and rollback button lock.
- Verified by:
  - `cargo test --locked -p rustok-modules --test point_of_no_return_and_irreversibility_tests` (2 passed, 0 warnings).
  - `cargo test --locked -p rustok-modules --test transition_coordinator_tests` (4 passed, 0 warnings).
  - `cargo test --locked -p rustok-modules --test conflict_fences_and_security_epoch_tests` (3 passed, 0 warnings).
  - `cargo check -p rustok-admin` (passed, 0 errors).
  - `cargo check -p rustok-server --test module_graphql_native_parity` (passed, 0 errors).
  - `node scripts/verify/verify-module-control-plane-write-path.mjs` (passed).
  - `node scripts/verify/verify-module-build-worker-isolation.mjs` (passed).

Maintenance object migration uses one canonical owner service and consolidated
pending schema. The physical-copy replacement requires storage and an explicit
transaction-backed authorizer at construction and through `ModuleControlPlane`.
The complete frozen request/inventory and all per-object reservations commit before
publication. Actual create-only copies verify SHA-256/size; atomic references and
terminal checkpoints retain exact replay. Pending holds protect both namespaces;
file-backed fixtures cover corruption, current policy denial, and reconstitution
without allocating replacement keys. Runtime execution passes 3/3 against
file-backed SQLite and actual local storage.
Object coverage comparison belongs to
`ArtifactDataObjectMigrationService::count_unmigrated_live_objects`, including
digest, size, content type, and checked counts. A structured page receipt cannot
prove object migration. These source changes do not prove production fences,
PostgreSQL kill/recovery, full-snapshot serving CAS, or safe GC.

Maintenance namespace facts now have one canonical `ArtifactDataNamespace`
contract in the data owner. Object migration uses the shared root-lock reader,
including the PostgreSQL row-version fence and checked persisted metadata,
instead of defining its own namespace DTO and SQL parser. This is the common
input for structured-copy policy; it grants no authority.
The object-migration runtime checks pass 3/3 after this extraction, including
close/reopen, current policy rejection, byte corruption, and pending holds.

On 2026-09-03, Bounded Item-Specific Queue Drain and Claim Security Revalidation were delivered per Section 4 of the Rollback Plan:
- `crates/modules/rustok-modules/src/event_delivery.rs` added pre-claim security revalidation: uses the same exact tenant-scoped descriptor, active admission, tenant lifecycle, retired work generation, uninstall and release security gate as enqueue and schedule claims. Quarantined or revoked items are immediately dead-lettered with `revoked_or_quarantined` error code without claiming or executing work.
- `crates/modules/rustok-modules/src/schedule_delivery.rs` updated `load_admitted_descriptor` to exclude releases marked as `quarantined` or `revoked` in `module_artifact_security_states`, automatically cancelling schedule deliveries with `schedule_unavailable`.
- `crates/modules/rustok-modules/src/queue_drain.rs` implemented `ArtifactQueueDrainService`, providing bounded item-specific draining (`drain_incompatible_work`) for pending event and schedule deliveries when predecessor incompatibility is declared, setting `cancelled`/`dead_letter` status with code `predecessor_incompatible_drain` with zero synthetic traffic and zero work generation.
- Schedule materialization preserves bounded Skip pages and misfire accounting,
  checks the exact admitted winner before cursor writes, and admits at most one
  Forbid slot per page. The worker may claim existing durable slots after a
  materializer error. Migration 000341 stores the exact claim's retry authority;
  None/unknown expired claims become uncertain dead letters, not automatic
  retries. Dispatch checks the live claim. Lifecycle heartbeat loss preserves
  the pending post-hook outcome. Queue/Forbid now share an exact durable
  binding claim fence across replicas, while Allow permits simultaneous slots.
  Busy groups are skipped without changing attempts; migration 000342 indexes
  the running sibling probe. Remaining work: establish physical
  quiescence/effect fences and integrate the artifact-aware host policy. The migration registration guard preserves the
  three existing full dated identities with ordinal 000001 while rejecting
  any new ordinal collision. UTC-ordered 10,000-minute pages replace the
  ambiguous local-time iterator; repeated-hour and nonexistent-hour cases
  are covered by focused fixtures. The server maintenance loop already isolates
  its three owner legs; the verifier client now uses bounded independent RPCs
  rather than a mutex held across verification. Distribution build renew/reclaim
  and completion use exact build-then-attempt locks and the database wall clock.
  Deployment-scale scheduling and shutdown evidence, durable newest-policy
  authority, and physical recovery fencing remain separate from these owner tests.
- `ModuleControlPlane::queue_drain(authorizer)` requires a transaction-bound host authorization port. Migration 000340 persists the exact bounded result and actor-bound replay identity atomically with the event/schedule cancellation. An unmounted service does not establish production authorization or worker quiescence.
- Verified by:
  - `cargo test --locked -p rustok-modules --test queue_drain_and_security_revalidation_tests` (2 passed, 0 warnings).
  - `cargo check -p rustok-server --test module_graphql_native_parity` (passed, 0 errors).
  - `node scripts/verify/verify-module-control-plane-write-path.mjs` (passed).
  - `node scripts/verify/verify-module-build-worker-isolation.mjs` (passed).

Structured migration preflight denies automatic mode when a data-contract
change requires copying. `ArtifactDataCopier` now requires a transaction-backed
authorizer, actual admitted target descriptor/quota, and exact source/target
namespace revisions. Sorted owner root locks precede source reads, schema
validation, create-only record writes, index projections, quota checks, and
target revision CAS. A sealed non-serving source and staging non-serving target
are required. Continuations must match the latest immutable committed page;
the initial page requires an empty structured target. Skipping pages or
restarting a terminal copy is rejected.

The consolidated pending schema commits full request JSON/digest and frozen page
JSON/digest in `preparing` before any target record write. A separate owner
transaction rechecks current policy, descriptor, schema, and quota, then commits
create-only records, indexes, revision CAS, and immutable receipt JSON/digest
through its transaction-local `committing` phase. A failed commit leaves the
original preparing page and its holds intact. `reconcile_pending_pages` loads
the original request and frozen evidence; it never resets unknown status or
invents command context. The receipt records the actual commit policy revision.
Exact terminal replay precedes mutable lifecycle and policy facts.

Shared database guards retain source and target during preparing and between
non-terminal pages. Only authorized continuation supersedes the preceding page
hold; terminal structured-page completion releases that page chain. These holds
also protect record/object/index metadata, roots, purge, and active references.
They are not whole-operation retention across object copying, full snapshot
verification, and serving cutover. Revised file-backed SQLite tests pass 11/11,
including reopen/reconciliation, current policy/quota rejection, immutable frozen
evidence, receipt-commit rollback, and between-page write/reference rejection.
Host maintenance/revocation, complete-operation source retention, production
fleet fences, PostgreSQL crash/race evidence, and recovery outbox composition remain open.
Full-snapshot verification and a separate authorized serving CAS are still required.

The adjacent additive-backfill gate remains open. `DataBackfillCoordinator` has
only an in-memory store and integration-test callers, processes pages outside
checkpoint persistence, and resets uncertain status without observing target
effects. Its four tests do not prove durable recovery. Replace it through real
owner transaction/composition with exact replay identity and observed recovery;
the central release-safety checklist records this as incomplete.

On 2026-09-03, settings recovery ports and separate preview/apply transports were added. Production protection and terminal fencing remain incomplete under Section 4 of the Rollback Plan:
- Audit found plaintext with an unkeyed SHA-256 context tag and a permissive host policy with fabricated secret-handle evidence. Both adapters were deleted. Settings recovery mutations now require an owner service supplied through host `GraphqlRuntimeInputs`; missing policy/encryption composition returns unavailable, and previews cannot authorize apply without it. The owner service accepts shared policy/cipher ports without copying or defaulting their implementations. The explicit [Vault Transit adapter](README.md#vault-transit-settings-recovery) supplies real authenticated crypto and key rotation through this port. Current owner transactions require credential and independent typed operation policy authority before receipt lookup and at commit, and exact policy reauthorization after external KMS work. The server's explicit authorizer shares current direct-session/RBAC guards with data purge but accepts no default settings policy. Host composition, production KMS credential/key provisioning, retention, secret-handle, hold, and terminal physical-fence authorization remain required before this surface is operational. Both purge paths share a durable database retirement prerequisite: an explicit retired work generation, absence of remaining tenant intent, terminal exact-tenant queue rows, and no unresolved overlapping transition or journal claim. Exact queue admission retains its shared installation/admission fence through commit. Data purge also rechecks unresolved physical allocations scoped to the exact namespace under its lock; direct object/chunk allocation now commits with current execution, session and namespace authority, while exact replay and known quota/revision conflicts dispatch no new PUT. Migration 000363 indexes unresolved allocations. Ambiguous direct writes remain blocked until the new host-only direct-write absence reconciliation accepts exact immutable terminal evidence and the common HEAD observation, then rechecks current owner authority and atomically commits a receipt/abandonment (migration 000364). No provider deletion or default verifier is supplied; historical/provider effects and physical traffic/job/write termination and independent legal/retention/secret continuity policy remain separate requirements.
- `apps/server/src/graphql/types.rs` added `ArtifactSettingsPurgePreview`, `ArtifactSettingsPurgeReceipt`, `ArtifactDataPurgePreview`, `ArtifactDataPurgeReceipt`, `ArtifactSettingsRecoveryPointReceipt`, and `ArtifactSettingsRestoreReceipt`.
- `apps/server/src/graphql/queries.rs` added `preview_tenant_artifact_settings_purge` and `preview_tenant_artifact_data_purge` with retired-state gating and recovery point presence checks.
- `apps/server/src/graphql/mutations.rs` added `create_tenant_artifact_settings_recovery_point`, `purge_tenant_artifact_settings`, `restore_tenant_artifact_settings`, and `purge_tenant_artifact_data` strictly separated into distinct mutations that reject combined application and deny purge while active/serving ("reset-while-installed" protection).
- `crates/modules/rustok-modules/tests/artifact_purge_and_recovery_tests.rs` added comprehensive integration tests verifying:
  - Active installations reject recovery point creation and purge with `RecoveryPrecondition`.
  - Retiring the installation (inactive admission + uninstall evidence) allows recovery point creation.
  - Purge generates monotonic tombstone revisions.
  - Restore creates fresh non-serving settings instances.
  - Data purge executes in its own scope and monotonic namespace revision without touching settings.
- Verified by:
  - `cargo test --locked -p rustok-modules --test artifact_purge_and_recovery_tests` (1 passed, 0 warnings).
  - `cargo test --locked -p rustok-modules --lib artifact_settings_recovery` (3 passed, 0 warnings).
  - `cargo check -p rustok-server --test module_graphql_native_parity` (passed, 0 errors).
  - `node scripts/verify/verify-module-control-plane-write-path.mjs` (passed).
  - `node scripts/verify/verify-module-build-worker-isolation.mjs` (passed).

On 2026-09-03, N/N+1 Settings Compatibility Guard and Transition-Gated Enable/Disable Coordination were delivered per Section 3 and Section 4 of the Rollback Plan:
- `crates/modules/rustok-modules/src/transition_store.rs` added `find_active_checkpoint_for_module` and `find_active_observing_checkpoint` to `TransitionCheckpointStore` to detect in-flight transitions and active observation windows.
- `crates/modules/rustok-modules/src/settings_guard.rs` added `from_observing_checkpoint` to construct an active `SettingsCompatibilityGuard` from an observing transition checkpoint.
- `apps/server/src/services/module_lifecycle.rs` wired `SettingsCompatibilityGuard` into `update_module_settings`, enforcing that concurrent settings writes during an active observation window validate against both predecessor (N) and candidate (N+1) schemas, and wired `TransitionCheckpointStore::find_active_checkpoint_for_module` into `toggle_module`, locking enable/disable mutations while an active transition is in flight.
- `crates/modules/rustok-modules/src/installation.rs` wired active checkpoint checks into `set_artifact_tenant_enabled`, preventing concurrent tenant enable/disable changes during an executing release transition.
- Verified by:
  - `cargo test --locked -p rustok-modules --test migration_and_settings_safety_tests` (3 passed, 0 warnings).
  - `cargo check -p rustok-server --test module_graphql_native_parity` (passed, 0 errors).
  - `node scripts/verify/verify-module-control-plane-write-path.mjs` (passed).
  - `node scripts/verify/verify-module-build-worker-isolation.mjs` (passed).

On 2026-09-03, Precondition Revalidation, Predecessor Retention Verification, Release-Admission Intent Journal, and Activation Checkpoint Integration were delivered per Section 3 and Section 5 of the Rollback Plan:
- `crates/modules/rustok-modules/src/transition_coordinator.rs` added `revalidate_mutation_preconditions` enforcing security epoch freshness and active predecessor retention holds (`RetentionHoldLedger`) before entering observation windows (`advance_to_activating_with_ledger`, `advance_to_activating_with_db`), preventing premature GC of predecessor bytes.
- `crates/modules/rustok-modules/src/release_admission_journal.rs` added `ReleaseAdmissionIntentJournal` to record immutable intent reservations before CAS mutation, commit installations, and scan stale/unfinished staging attempts (`scan_stale_unfinished_intents`).
- `crates/modules/rustok-modules/src/installation.rs` implemented real `unfinished_admissions` querying `module_artifact_admission_commands WHERE installation_id IS NULL`, closing the empty unfinished-admission recovery scan gap, and wired `activate_artifact` to derive conflict fences, place an `ActiveRolloutWindow` retention hold, and persist a `ModuleTransitionCheckpoint` in `ModuleTransitionState::Observing`.
- Verified by:
  - `cargo test --locked -p rustok-modules --test transition_coordinator_tests` (4 passed, 0 warnings).
  - `cargo test --locked -p rustok-modules --test transition_and_retention_store_sqlite_tests` (3 passed, 0 warnings).
  - `cargo test --locked -p rustok-modules --test transition_watchdog_tests` (3 passed, 0 warnings).
  - `node scripts/verify/verify-module-control-plane-write-path.mjs` (passed).
  - `node scripts/verify/verify-module-build-worker-isolation.mjs` (passed).
  - `cargo check -p rustok-server --test module_graphql_native_parity` (passed, 0 errors).

On 2026-09-02, Release Preparation domain, `preparation_id`, tenant RLS isolation, and
sanitized evidence projections were delivered per Section 3 of the Rollback Plan.
`crates/modules/rustok-modules` implemented `ReleasePreparation`, `ReleasePreparationState`, and
`SanitizedPreparationEvidence` in `crates/modules/rustok-modules/src/release_preparation.rs`.
Enforced `can_share_metadata_with` (sharing metadata only for public platform catalog releases)
and `derive_transition_operation_id` for isolated transition execution. Verified by
`crates/modules/rustok-modules/tests/release_preparation_tests.rs` (4 passed) and full server compilation.

On 2026-09-02, the Capability-Route Gap was closed per Section 5 of the Rollback Plan.
`crates/modules/rustok-modules` implemented `ArtifactHttpCapabilityBroker` and
`SeaOrmArtifactHttpCapabilityBrokerResolver` for `platform.http` and `ArtifactEventCapabilityBroker`
and `SeaOrmArtifactEventCapabilityBrokerResolver` for `platform.events` with canonical
`DomainEvent::ModuleGuestEventEmitted` published to the platform outbox. `apps/server` mounted both
routes in `artifact_runtime.rs` on `ArtifactCapabilityBrokerResolverRouter`. Verified by
`crates/modules/rustok-modules/tests/capability_routing_tests.rs` (3 passed) and full server compilation.

On 2026-09-02, the fail-closed `ModuleEffectivePolicyCache` and revision-dependent
caching were delivered. `crates/modules/rustok-modules` implements `ModuleEffectivePolicyCache`
with revision-matching lookups and separate unchecked `get_latest` lookups, plus
explicit invalidation APIs (`invalidate_tenant`, `invalidate_if_stale`, `apply_transition_event`).
`apps/server` integrated the cache into `ServerRuntimeContext` and `EffectiveModulePolicyService`
via the then-current cached snapshot and policy paths. All 5 tests in
`crates/modules/rustok-modules/tests/policy_cache_tests.rs` passed with 0 warnings. Server checks,
Next Admin typecheck/lint, the write-path verifier, and UI i18n parity all passed.

The later local cache audit adds a process-wide invalidation generation to fence
in-flight server fills and revalidate hits, with three attempts before returning
an error. A simultaneous fresh fill wins over later completions; unrelated tenant
events can also force a retry. TTL uses monotonic time. The server cache now
returns only policy; consumers needing defaults use uncached resolution, passing
the same manifest defaults to policy construction. This is not a current-revision
check, a distributed invalidation guarantee, or a database transaction. The
legacy unconditional `insert` is not safe for asynchronous owner reads.
Deterministic cache and server retry tests are added but require Rust compilation
and execution.

Artifact admission and non-lifecycle runtime revalidation now require matching
artifact definition and installation facts instead of accepting a static
same-slug decision. This deliberately denies server artifact bindings until
its policy resolver is composed with the artifact-aware catalog and runtime
inputs; lifecycle hook admission is separate. Tests cover same-slug denial,
release and installation mismatch, tenant scope, and runtime revalidation, but
need Rust execution and end-to-end server coverage.

Artifact installation resolution now selects the enabled tenant/platform winner
by slug before testing the requested release; this closes the case where a
platform version was selectable despite a different tenant version shadowing it.
Single, exact, and batched callers share the same selector; duplicate winning
scope entries are errors. The bounded per-slug SQL selection was exercised with
SQLite fixtures, while the new Rust integration tests and PostgreSQL/RLS checks
remain unrun. Lifecycle-hook dispatch also uses this selector, so hooks for a
shadowed release fail closed; rollout/transition effects require integration
verification. Static lifecycle hooks now check and renew an unexpired exact
claim before dispatch and after a successful return; heartbeat no longer revives
an already expired or missing timestamp. Revision advance now rejects expired
claims. The existing post-hook retry completion path resolves both journal entries
and releases the exact live claim in one transaction, but new retry/compensation
is now disabled until original executor identity and external quiescence can be
proved; old committed retry receipts remain replayable. Lifecycle completion
checks its live claim inside the success transaction. The live predicate is
checked at statement time, not commit time. Added SQLite claim, rollback, hook,
and recovery tests are not yet run. This is not external-effect fencing: a hook can continue after
lease expiry, and cancelling its future cannot prove remote side effects stopped.
The watchdog and new journal claimants retain expired claims instead of releasing
or reclaiming them. Uncertain hook and commit paths retain their claims too.
This is fail-closed, not an automated recovery mechanism: quiescence evidence,
reconciliation and node-action fencing remain open. The raw toggle executor and
journal mutations are now owner-private (fixture-only mutation wrappers require
`test-support`); this closes an in-process API bypass, not the legacy uncertainty
hole. The following pieces are still required before recovery can be enabled:

1. Persist immutable execution identity and the no-dispatch/dispatch boundary
   with the journal and aggregate claim, atomically under the platform slug lock.
   An absent marker, `failed` status, or an expired lease is not evidence that
   no hook ran. Existing `record_idempotent` precedes claim admission, so a scan
   of journal rows alone cannot safely distinguish a concurrent new record from
   an uncertain legacy operation. Migrate legacy rows conservatively and define
   the transaction/lock order and SQLite UUID and PostgreSQL RLS behavior before
   using the new evidence for admission. Preserve read-only idempotent replay.
2. All toggle, settings, serving/staging and rollout admissions must consult the
   same complete evidence under a compatible fence. Fail closed when evidence or
   cross-tenant visibility is incomplete; do not silently backfill a legacy
   uncertain operation as never dispatched. Snapshot and validate the complete
   relevant dependency and policy closure, not just the target artifact.
3. Establish a trusted execution boundary whose durable receipts bind the exact
   attempt, executor incarnation, payload and external effects. Reconciliation
   must prove every delegated effect has terminated or is fenced and must commit
   the resulting journal/claim transition atomically. A future cancellation,
   operator flag, missing heartbeat or manual claim deletion is not such proof.
   Rollout/node actions need an equivalent execution fence, not merely lease CAS.
4. Test crash and commit-ambiguity windows, concurrent admission and old writers,
   identity/RLS variants, external execution and reconciliation end to end on
   both supported backends. Deployment must first quiesce incompatible binaries.

Equivalent SQL was run on
an isolated PostgreSQL 18.6 server with separate sessions: heartbeat and both
journal/settings advances rejected claims that expired during a row-lock wait,
and the settings write rolled back; platform slug-lock waiters saw the preceding
claim or checkpoint after commit. A separate RLS experiment demonstrated a
hidden platform checkpoint and confirmed that the new visibility query takes a
table lock that prevents concurrent RLS DDL until commit. Artifact selection
visibility acquired locks on all four guarded tables. These experiments do not
run the Rust/SeaORM paths; their regressions and full PostgreSQL concurrency
coverage remain unrun. A SQLite SQL model reproduced starvation in the old
fixed-order bounded reaper. The server now retains an ID-ordered cursor across
bounded pages and wraps at the end, even when pages have no changes. Cursors
advance only on commit and restart on process restart; a failed page is retried
and an indefinitely locked row, a persistent data error or an indefinitely
growing tail can still impede coverage. The one-shot reaper does not retain a
cursor. ID ordering gives up oldest/active-first priority, and a page limit does
not bound scan or sort cost. SQLite identity checks and PostgreSQL
operation-before-claim locking remain in the page transaction. The SQLite
reaper rechecks each operation's exact ID and tenant through `find` before
mutating or releasing; direct status/discard/recovery/result statements check
ID uniqueness, supported key encodings and tenant consistency in the same
SQLite statement. A SQLite SQL model reproduced a cross-tenant wrong-row update
without the prior fence. The exact new SQL was exercised against supported and
corrupt identities and in a two-connection stale-read/WAL model; these do not
exercise the Rust implementation or prove caller authorization. The new Rust
tests and real PostgreSQL concurrent-worker coverage are still unrun. Artifact tenant lifecycle and admission reverification no longer discard
`InterventionRequired` checkpoints just because automatic progression is
terminal; isolated helper and lifecycle regressions were added but not run.
The checkpoint-creation read/write race remains open because not every creator
shares the activation locks. SQLite tenant-scoped checkpoint lookups also bind
native UUIDs and can silently omit legacy TEXT tenant IDs; a SQLite model
reproduced this, and the fail-closed owner fix and ignored regression remain
open. Event and schedule projections now use the same order-independent
scope and ambiguity selector before decoding descriptors. A corrupt tenant
winner cannot resurrect a platform fallback. Selected descriptors now must match
the installation slug, version and payload digest and the admission payload
digest; this is checked before binding filtering. New event and schedule
identity-mismatch regression tests are unrun. An invalid or ambiguous winner
causes event projection to fail before publishing or enqueueing, rather than
marking a potentially subscribed source dispatched; unrelated events can be
blocked, and the finite-retry relay eventually moves failures to the DLQ for
operator recovery. The schedule materializer warns and omits only the affected
slug; an unseen schedule initializes its cursor at first materialization, so
omitted slots are not guaranteed to be replayed. New selector permutation,
SQLite projection, transport, and 10,000/10,001 candidate-boundary tests are
not yet run. Event enqueue now requires the conflicting delivery to match the
requesting tenant before replay; a cross-tenant collision in the globally unique
source/binding identity fails rather than acknowledging another tenant's row,
including under an RLS-bypassing role. Its SQLite regression test is also unrun;
PostgreSQL conflict behavior under RLS still needs verification. Both queries now apply a 10,001-row SQL sentinel limit and reject
overflow before event publication or schedule cursor writes; this bounds row
transfer but not descriptor bytes or database scan work. Event overflows can
exhaust relay retries and need DLQ recovery. This is not complete cross-path
parity: runtime checks the full installed artifact, whereas projections and
delivery queues now validate only the descriptor and selected identity columns.
Event and schedule enqueue and schedule claim use the shared identity check;
event claim repeats it when decoding the work item. Corrupt descriptor/identity
is treated as a storage error, so claim rollback retains pending work rather
than cancelling it; a poison row can stall the tenant queue until repair.
The new SQLite enqueue/claim recovery test is unrun. Projection, queue and
dispatch do not share a fenced snapshot. Direct cross-path, PostgreSQL/RLS and
concurrency tests remain needed. Catalog enumeration, artifact-aware server composition, worker
health inputs, and a transactionally consistent multi-owner snapshot remain open.

On 2026-09-02, caller-selected migration rollback mode was removed from
`ArtifactRollbackRequest` and `apps/server` GraphQL mutation `rollbackTenantArtifact`,
fulfilling Gap #3 and Section 3 of the Rollback Plan. The owner
(`SeaOrmArtifactInstallationStore::rollback_artifact`) now derives the effective
migration mode directly from recorded database ledger records (`has_irreversible_migration`)
and fails closed when rollback is prohibited. Focused test
`rollback_replays_an_exact_command_after_the_source_state_changes` passed with 0 warnings.
TypeScript typecheck (`npm --prefix apps/next-admin run typecheck`), ESLint
(`npm --prefix apps/next-admin run lint`), the write-path verifier, UI i18n parity, and
server tests all passed.

On 2026-09-01, the command-context sweep preserved the authenticated context
through isolated build queued/completed events, admission reverification,
artifact-node reconciliation, static-release-revocation-derived rollout events,
effective-policy transition events, and post-hook retry recovery evidence. The
focused owner tests, `cargo test --locked -p rustok-modules --lib` (272 passed),
the module control-plane write-path verifier, `cargo metadata --locked --no-deps`,
and `git diff --check` passed. This is scoped repository evidence; it does not
claim a workspace-wide test run or retained deployment-supervisor evidence.

On 2026-09-01, the validation-job enqueue owner path gained a durable exact-replay
receipt. The platform-scoped command context, expected request revision, actor
principal, and rejected-retry policy are bound to one idempotency key; an exact
retry returns the stored queue result, while changed context fails closed. The
focused governance test, scoped owner check, formatting, and control-plane
write-path verifier provide the current evidence for this slice.

On 2026-08-22, the scoped owner test command
`cargo test --locked -p rustok-modules --lib` passed 243 tests. This includes
the durable build execution-claim/recovery cases, artifact lifecycle and
rollback invariants, CAS/trust/runtime contracts, command-context tenant
identity guards, durable lifecycle/data-purge/settings-recovery outbox evidence
assertions, and static-distribution release receipt/replay evidence assertions.
The UUID-only CLI command-context test and `cargo check --locked -p rustok-server`
also passed. `rustfmt --edition 2024` for touched owner files, `git diff
--check`, `cargo metadata --locked --no-deps`, and the module-control-plane
ownership verifier also passed. This is scoped evidence; it is not a claim
that the workspace-wide compile or test suite passed.

On 2026-08-24, the focused external-prebuilt receipt/replay owner test and its
SQLite migration-schema test passed. The matching `rustok-server` check also
passed after the GraphQL composition-error mapper was aligned to the canonical
platform-scope error. `rustfmt --edition 2024`, `git diff --check`, the
module-control-plane write-path verifier, and the build-worker isolation
verifier passed. This remains scoped evidence; no workspace-wide compile or
test suite was run.

## FFA/FBA status

- FFA status: `not_started`
- FBA status: `boundary_ready`
- Structural shape: `no_ui_boundary`

Purge and recovery readiness remains bounded: the structured-data owner derives
the scope from an exact inactive, uninstalled installation, repeats lifecycle
checks under its write lock, and rejects exact serving-instance collisions. GraphQL
previews use owner projections; apply and preview errors are sanitized, and
receipt integers use checked conversions. The server data-purge authorizer
binds the owner context and requires the shared RBAC mutation authority on the
owner transaction, before receipt lookup and installation/namespace locks.
Direct-session credentials, active actor, live module policy, ordered role
fences and the admitted/current `modules:manage` intersection precede destructive
work. All three commit paths require a final deadline and request-scope check.
Exact terminal replay remains independent of mutable lifecycle preconditions,
including the recheck after waiting for the installation lock, but never bypasses
authorization. Tests now exercise denied replay and rollback on final authority
failure; these changes are uncompiled and unrun. Recovery prepare, finalization
and cutover are separate paths. Prior purge integration passed 1/1 before this
authority change; it does not verify the new contract. The owner
library passes 308/308, object-migration fixtures 3/3, and canonical structured-
copy fixtures 11/11. Scoped owner check/clippy and server check exit 0.
These results do not prove production maintenance/revocation/fleet fences or the
complete recovery/retention contract.

The canonical pending storage, broker, copy, snapshot, restore, and install
paths use stable `data_owner_id` and opaque namespace-instance identity.
Snapshot/restore copy intents now bind source and target physical namespaces
and immutable source/target keys, reserve target keys before writes, and
publish those keys with the metadata commit. Their status can only progress
from intent to staging to committed; the database forbids identity edits and
deletion. Collection retires snapshot keys before deletion and resumes only
from the retired identity ledger. Remaining cutover evidence must cover every
host/runtime caller and the complete production recovery path. A purged
instance stays tombstoned; restore verifies the full snapshot in a fresh empty
non-serving instance before a separately authorized active-reference CAS.
Production fences, host-composed recovery-point encryption/policy, retention
holds, and fleet evidence remain open. Ledger or source-marker tests do not
promote these statuses.

The canonical object-migration service now requires real storage and an explicit
transaction-backed policy port. It persists the complete request, frozen namespace
metadata/inventory, and all opaque copy keys before publishing actual digest/size-
verified bytes with create-only writes. Target references, per-copy checkpoints,
and the terminal parent receipt commit atomically; targets remain non-serving.
Exact terminal replay precedes mutable lifecycle/policy facts. Pending operations
hold both instances against purge, writes, and serving-reference changes, with
owner-command checks and schema guards. Reconciliation resumes stored requests
with current policy and reuses reserved keys; it never age-deletes uncertain bytes.
The rewritten file-backed fixtures pass 3/3, covering real bytes, corruption,
policy revocation, reopen/replay, and pending holds.
Host maintenance/fleet fences, PostgreSQL race/kill evidence, separate full-manifest
serving CAS, and safe orphan collection remain open; the object-migration gate is
not closed. Policy receives actual persisted fields without a fabricated data scope
or policy revision. FFA/FBA statuses are unchanged.

Implemented:

- mandatory `ModulesModule` Core entrypoint;
- immutable artifact descriptors, semantic versions, source lineage, payload
  kinds, entrypoints, runtime ABI, digests, and capability declarations;
- Core/Optional effective-policy calculation and dependency-aware toggle
  validation;
- browser-safe owner-issued effective-policy views with a stable denial
  taxonomy; GraphQL and native Admin resolve the same active-composition,
  co-requisite-aware reader and the client refreshes that decision after a
  lifecycle command;
- tenant state/settings persistence, lifecycle hooks, journal transitions,
  recovery plans, and post-hook retry;
- digest-pinned OCI manifest/config/layer resolution through
  `OciDistributionArtifactRegistry`;
- package identity, media-type, and payload-digest verification;
- scoped installation persistence with PostgreSQL RLS;
- installed artifact request construction and execution through
  `rustok-sandbox`;
- artifact-only durable execution audit persistence through
  `SeaOrmArtifactExecutionObserver`; it stores redacted start/terminal records
  with the exact installation ID and PostgreSQL tenant RLS and must be attached by artifact runtime
  composition; additive audit metrics persist queue time and policy-admitted
  capability-call count alongside executor duration, instruction/fuel,
  memory-when-observed, and output size;
- rejection of static promotion as a runtime installation path.
- tenant-scoped durable artifact binding idempotency with exact request replay,
  PostgreSQL RLS, transaction-local tenant scope, and tenant predicates on
  claim, completion, abandonment, and expired-lease recovery.

Still outside the owner boundary:

- legacy build persistence remains a host adapter. The owner now reads,
  bootstraps, and revision-CAS replaces the canonical active snapshot, owns its
  active-release projection, and owns the CAS-plus-build transaction through
  `ModuleCompositionBuildEnqueuer`; the server retains typed-manifest decoding,
  bootstrap-file loading, build-record adaptation, and post-commit notification;
- registry governance, publication, release approval/yanking, and related
  persistence in the server. Release yanking, ownership binding, owner
  transfer, publish-request rejection, request-changes, hold, resume, and
  final publication are owner slices: after host authorization, typed commands
  atomically persist state plus audit facts. Publication includes the release
  projection, localized metadata, owner binding or authorized rebind, optional
  approval-override evidence, and publish-request finalization in one
  transaction. Initial binding and authorized rebind therefore exist only in
  that final-publication transaction; a subsequent ownership change uses the
  separate context-bound owner-transfer command, with no uncomposed direct
  owner-bind write path. The owner also records append-only, subject-digest-bound
  publication evidence with a distinct author-signature, build-service,
  marketplace-approval, or platform-admission authority; recording one fact
  never implies another. A domain-separated evidence digest and database
  uniqueness constraint make duplicate concurrent delivery idempotent. A
  new evidence fact carries the observed positive request revision and advances
  that aggregate through the same transaction; an exact evidence replay returns
  the currently locked revision without another transition. Author signatures
  use the separate platform-context-bound `ModuleAuthorSignatureEvidenceCommand`:
  the owner locks the request and current owner binding, rechecks the
  authenticated `modules:manage` fact or the current requester/publisher/owner
  principal before any idempotent replay or write, derives its current attached-artifact SHA-256
  instead of accepting a transport-selected subject, persists the signature
  digest in the same immutable publication-evidence row used by the final
  publication gate (whose schema rejects an author-signature row without that
  digest), and records a durable receipt containing the actor, trace,
  correlation, signature digest, signer, policy revision, and resulting
  evidence. Migration 000346 binds the signature fingerprint to the current
  attachment receipt revision; exact replay reauthorizes and requires the same
  generation. Legacy unbound facts are historical only. Fresh commands must
  carry the reviewed request revision even for duplicate facts. The platform
  evidence producer carries the source revision and exact committed stage into
  the build-service fact and then carries the result revision and original
  stage into platform admission. Migration 000347 adds an exact stage witness
  to the immutable ledger; admission history is keyed by request and evidence
  digest with one contract per committed stage. Published release reads bind
  to the admission evidence digest recorded in the immutable artifact contract.
  The final approval and owner-owned follow-up pass events bind the exact
  current attachment and committed stage revision; a historical pass without
  this witness projects as blocked. Migration 000348 guards staging and
  approval receipts against replacement. A replay of final publication must
  reauthorize and prove the original approval against the release contract.
  marketplace approval cannot enter through a transport evidence command: the
  owner emits it only in the atomic final-publication transaction for the
  canonical staged artifact SHA-256. A build-service attestation also bypasses
  generic author-signature path: `ModuleBuildServiceAttestationCommand` verifies the
  complete build receipt, its declared `build_service` authority, and all
  digest-pinned OCI identities before it records the signature-manifest fact.
  Platform admission is likewise typed: `ModulePlatformAdmissionCommand`
  accepts only an admitted verification decision for the exact OCI manifest,
  binds its signature/SLSA/SBOM outcomes, signer, policy revisions, and
  immutable evidence-reference fingerprint, then records the platform fact.
  Publication now fails closed unless an author signature and its immutable
  signature digest are bound to the staged artifact SHA-256 and a build-service attestation plus platform
  admission share the exact OCI manifest recorded by the current build stage;
  marketplace approval is then
  created atomically with the final release transition. PostgreSQL locks the
  publish request during finalization. A repeated final-publication command
  must carry the same non-nil external idempotency UUID and immutable command
  fingerprint recorded with the durable release, otherwise it fails closed.
  The exact replay returns without another release, evidence, or audit event.
  Publish requests now carry one durable positive aggregate revision. The
  owner exposes it through status snapshots and advances it in the same
  transaction as every current request-state transition. Reject,
  request-changes, hold, resume, final-publication, artifact-attach, and
  validation-enqueue commands carry an expected revision; their SQL updates
  compare it before mutating state and return a typed current-versus-expected
  conflict on staleness. For reject, request-changes, hold, resume, validation enqueue and final publication, the
  REST caller supplies its reviewed revision and the host forwards it unchanged.
  The owner rechecks the current owner binding or authenticated platform
  capability under the request lock before replay and CAS. Validation enqueue also binds explicit retry intent to its receipt and checks durable failure/no manual rejection facts. Final approval requires an independent platform manager, and derives the effective publisher and stage override evidence under the request and owner-binding locks; marketplace approval and the release commit together. Other host adapters
  still derive their revisions from an authorized host snapshot. A validation-worker
  lease carries that same revision, so its result cannot overwrite a later
  request transition, while an exact terminal redelivery remains idempotent.
  Platform-build, external-prebuilt, and Alloy-authored staging use the same
  request CAS and return the resulting owner revision for the next command.
  A passed stage now requires the exact immutable owner pass event, including
  origin-specific reason, stage ID and attempt. The same proof predicate governs
  projections, approval override and reconciliation, not historical event-only
  fallback. Generic remote claim/heartbeat/terminal admission verifies origin
  policy, and the reaper retires obsolete work without duplicating a newer
  attempt. Historical unproven passes remain audit history; current evidence
  can create a new attempt. Exact duplicate evidence is read-only. The remaining
  freshness boundary is now defined by the unique latest exact attachment
  receipt: its expected revision plus one identifies a generation. Migration
  000345 protects the immutable witness; the upload endpoint requires a
  caller-reviewed revision, rechecks live ownership under lock, and returns
  exact byte/generation settlement. Status and CLI carry the witness.
  All stage writers and readers now select the unique latest committed
  origin stage of the exact attachment generation, not a digest-matched older
  receipt or wall-clock timestamp. The stage command expected revision and
  its successor are reused as immutable stage identity; the REST stage paths
  require the reviewed revision without substitution. Source loading,
  validation, release admission and static promotion share the owner predicate.
  Publication evidence/platform-admission receipts still need the same
  generation and stage binding, including same-digest resubmissions.
  All current origin-selected stages project `owner_evidence` rather than
  runnable manual/remote work. The manual report boundary rejects new reports
  for these stages, and the host does not replace the caller-reviewed revision.
  Live review authority is checked before historical receipt replay.
  Manual validation-stage reports and requeues use the same CAS and one
  platform-scoped `ModuleCommandContext`; an immutable receipt rejects an
  idempotency reuse with changed actor, reviewed revision, stage, status,
  reason, or requeue evidence; original trace and correlation remain audit facts. Remote claim and expired-lease requeue advance
  the request revision inside their owner
  transactions; the claim returns that revision and a terminal runner result
  must present it before its stage transition can commit. Lease heartbeat only
  extends the already-issued operational lease and does not change stage
  lifecycle state. Every current request-state and validation-stage transition
  is therefore revisioned.
  A yank changes only the release lifecycle and records its reason;
  immutable release storage identity remains unchanged while new resolution
  excludes the yanked release. Reupload advances the staged-artifact timestamp,
  so every required evidence fact must have been recorded after the current
  immutable staging operation. `stage_platform_build` reloads a completed build
  pair under tenant RLS, verifies its request slug/version and payload digest
  against the submitted artifact, and appends its immutable source/component/
  OCI receipt identities. The component/payload digest and OCI manifest digest
  are intentionally distinct: staging validates both SHA-256 identities,
  matches only the component digest to the uploaded bytes, and reserves the
  manifest digest for signature/admission joins. Its tenant-scoped
  `ModuleCommandContext` is derived only from the authenticated actor/session
  plus request trace and idempotency evidence; the owner requires its actor UUID
  to match the canonical user principal. The immutable staging receipt persists
  and replays expected revision, tenant, actor, trace, correlation, privilege,
  build, source, component, and authenticated principal together. Final
  publication now requires that current stage.
  Artifact origin is explicit and `unclassified` records fail closed. External
  prebuilts use a separate current stage with an approved provenance policy,
  independent quarantine review, and either a reproducible source identity or
  an explicit source-absence reason; they require author signature and platform
  admission bound to the staged payload digest but cannot use a build-worker
  attestation. The server external staging adapter derives a platform-scoped
  `ModuleCommandContext` (`tenant_id: None`) because the registry aggregate is
  global; the session tenant remains authorization evidence and is not a
  registry command scope. The owner binds the actor and quarantine-approver
  user UUIDs to the context actor, requires the authenticated `modules.manage`
  fact, and persists/replays expected revision, actor, trace, correlation,
  privilege, source/provenance/quarantine facts, and both principals as one
  immutable receipt. The platform build-stage adapter derives its
  tenant only from the authenticated session and forwards only the completed
  build ID, idempotency key, and authenticated privilege fact. The owner then
  authorizes the durable request manager: `modules.manage`, the current owner
  binding, or the original requester before a binding exists;
- publisher-controlled marketplace names and descriptions now pass through the
  owner-owned bounded plain-text projection. It rejects control, invisible,
  and bidirectional override characters; category and tags are bounded
  canonical identifier tokens. The projection exposes AI context only as tagged
  structured data without an instruction field, and gives the server canonical
  `plain_text` / `untrusted_publisher_content` catalog labels. README, source,
  comments, and artifact text have no catalog or prompt projection. Manual and
  remote validation detail plus delivery retry errors are treated as untrusted
  observations: the owner discards them and persists only stable content-free
  stage and retry diagnostics;
- manual validation-stage reports and requeues now use the owner transaction
  for request-state gating, stage transition rules, attempt creation, stage
  plus follow-up audit facts, and the observed request revision. Remote lease
  claim, terminal completion, and expired-lease requeue advance that same
  aggregate; a claim returns its post-transition revision and the runner must
  return it with the terminal result. Heartbeat only renews the operational
  lease. Validation-job enqueue, job claim,
  stale-job recovery, and worker retry telemetry and result materialization now
  use owner transactions. A later authorized enqueue marks a validation job
  still running after 15 minutes as failed with the stable
  `validation_worker_lease_expired` reason and creates the next durable attempt
  atomically. An external-prebuilt stage with a committed admission cannot be
  used for such a replacement claim. After expiry the owner requires fresh
  operator staging (same pinned artifact, no upload/signing), then a fresh
  enqueue and independent verification. The request and lifecycle projections
  distinguish live polling, required restage and fresh enqueue. A successful
  claim now also returns an immutable delivery work
  item containing the exact storage key, SHA-256, size, and content type; if
  those immutable delivery facts cannot be assembled, the owner atomically
  rejects the request and fails the job with content-free audit evidence rather
  than leaving it queued. The independent worker verifies claimed bytes before
  parsing. Artifact contract validation now runs through the pure owner
  `validate_module_publish_artifact` function against the immutable origin and
  metadata snapshot carried by that work item; it no longer needs a server
  request model in the production claimed-job path.
  `rustok-registry-validation-worker` now
  independently polls and conditionally claims that durable owner queue,
  verifies the claimed object bytes, and records the typed result. The server
  endpoint only queues work and has no background-spawn execution path.
  The worker executes origin-specific artifact checks only, then submits immutable evidence
  to one owner transaction that finalizes the request and job, creates follow-up
  stages, and persists their audit facts. The thin local-workspace remote runner
  now reconstructs the canonical publish bundle and requires its SHA-256 and
  crate identity to match the owner-issued claim before any command runs. Its
  client DTO now matches the server's canonical camelCase claim wire fields,
  and it keeps claim artifact URLs out of durable stage detail. Executable
  follow-up stages still require origin-aware exact source/build binding before
  they can be treated as publication-grade automated evidence. The owner now
  creates only origin-selected stages: platform-built requests get
  `compile_smoke` and `targeted_tests` as non-manual `owner_evidence` gates,
  external-prebuilt requests get an `owner_evidence` security/policy gate, and
  Alloy-authored requests get an `owner_evidence` security/policy gate. A
  platform build stage is accepted only when
  its durable successful result includes passed `check`, `test`, dependency
  policy, and vulnerability profiles; that same owner transaction passes the
  compile/test stages, including idempotent replay reconciliation. Generic
  remote claims are restricted to explicitly `remote` stages, and the CLI no
  longer reports local Cargo commands as platform build evidence. The external
  security stage now passes only from current owner facts that bind exact
  external staging/provenance/quarantine, author signature, and admitted
  signature/SBOM/SLSA/license/vulnerability evidence to the submitted artifact. Its
  reconciliation is idempotent and independent of whether staging, evidence,
  or validation arrives first. Alloy release staging now requires the fixed
  capability-free `tests/publication_smoke.rhai` entrypoint to return `true`
  through the production neutral sandbox without entity mutations after the
  same request compiles the production entrypoint and reachable imports. Its
  immutable staging evidence binds the logical execution ID, canonical
  domain-separated zero-input/zero-grant scenario digest, executor, shared
  runtime ABI, and effective sandbox-policy digest to the reviewed source. The
  scenario digest is the first durable Rhai/WASM parity case, while candidate
  execution and full parity remain pending. The Alloy security gate reconciles
  that evidence with the current author
  signature and exact platform admission regardless of arrival order. Platform
  admission independently requires and fingerprints signature, provenance,
  SBOM, license-policy, and vulnerability-policy outcomes. Fixture coverage now
  includes canonical bundle/manifest substitutions, lock-graph source policy,
  SLSA/CycloneDX field substitution, malformed Cosign envelopes, independent
  license/vulnerability admission outcomes, and the capability-free Alloy smoke
  contract. On 2026-07-20 the permitted structural checks passed; compile and
  test suites were intentionally not run;
- draft publish-request creation now uses an owner transaction for the request,
  default-locale metadata translation, and audit fact. The host supplies only
  the authenticated principal and `modules.manage` fact; the owner authorizes
  the current binding, or a user principal while no binding exists, before any
  write or idempotent replay. Artifact object storage remains an adapter; the
  owner transaction attaches a
  stored artifact, resets validation attempts on reupload, submits the request,
  and persists audit facts;
- parts of effective-policy input assembly;
- server GraphQL/native transport mappings;
- admin-owned manifest scanning, SQL, hashing, and build planning;
- OCI publication, signature/SBOM/provenance verification;
- isolated Rust component build orchestration;
- explicit static-promotion orchestration.

Important intermediate limitations that must not be mistaken for the target:

- the default `ModuleLifecycleDbWriter` host adapter still materializes its
  catalog from the compile-time `rustok_core::ModuleRegistry`; host composition
  must supply durable catalog loading before artifact-only modules reach that
  adapter. A static toggle enters this writer only as a
  `ModuleLifecycleToggleCommand` carrying a tenant-matched
  `ModuleCommandContext`; it accepts neither caller-controlled display identity
  nor separate actor, trace, correlation, or idempotency fields. The journal
  persists the context actor, trace, correlation, and idempotency evidence and
  admits an exact replay before evaluating a no-op so explicit intent and its
  committed receipt remain durable.
  Post-hook retry and compensation enter only as a
  `ModuleLifecycleRecoveryCommand` carrying tenant, operation, and the same
  tenant-matched context. Normalized settings use that context in the shared
  owner-operation receipt, so a changed trace or correlation fails closed on
  replay.
  Server lifecycle transports otherwise supply only the active distribution
  defaults. Compensation returns the exact owner-issued module identity, so the
  server cannot preflight a recovery plan to reconstruct its response.
  For settings, the server supplies only the host-resolved schema and
  owner-normalized JSON; the writer derives active identity, Core status,
  effective enablement, persisted enablement, and settings facts. Lifecycle
  command responses map those owner-issued facts directly and never reload
  `tenant_modules` or `module_operations` server models after the command.
  The owner now applies one `module_static_tenant_lifecycle` aggregate to
static toggles and normalized settings, and was also designed for post-hook
retry and compensation, which are currently disabled without original identity
and quiescence evidence. Commands are tenant-matched-context/revision bound,
claim the aggregate before work, and advance its revision only in the durable
state transaction. Uncertain lifecycle claims remain fenced rather than being
released on every terminal status. Settings complete
an exact owner-operation receipt in that same transaction. A replay of a
terminal settings failure preserves its typed snapshot, disabled-module, or
revision conflict rather than collapsing into a generic host error, while
hook recovery retains its `module_operations` evidence with the retrying
command's actor, trace, correlation, and idempotency identities;
- artifact lifecycle dispatch requires a configured
  `ArtifactLifecycleExecutor`; production host wiring for that executor remains
  to be supplied;
- admission stages, verifies, and publishes payload bytes into CAS before the
  database admission commit; `SeaOrmArtifactInstallationStore` commits the
  installation, admission metadata, and shared outbox envelope atomically, and
  the owner reconciler enforces reference-plus-retention deletion. A
  `StorageArtifactBlobStore` supplies the durable object-storage CAS adapter;
  host infrastructure must wire it to the production object-storage driver;
- OCI admission streams the registry layer into temporary private storage while
  rejecting declared or received payloads above the owner bound and verifying
  SHA-256; the post-verification storage boundary still buffers an accepted
  payload, so streaming sink and multipart CAS publication remain the next
  slice;
- OCI release admission and external-prebuilt ingress validate a
  scope-matched `ModuleCommandContext` before registry, CAS, or database work.
  Their durable `module_admitted_oci_releases` receipt stores a canonical
  fingerprint of the complete command, so a reused idempotency key with changed
  trace, correlation, policy, evidence, scope, or target fails closed even when
  the immutable release digest already exists.
- the committed admission row now records the complete status vocabulary with
  initial `admitted` state and revision `1`. Every immutable admission begins
  with an owner-supplied actor and idempotency key: its canonical request digest
  is reserved in the same transaction as the installation, admission metadata,
  and outbox fact. A same-command retry returns the original installation ID;
  reuse of that key for a different immutable request fails closed. Guarded
  lifecycle transitions, rollback pointers, and policy evidence remain separate
  owner-service work;
- artifact descriptors carry dependency, permission, settings, runtime binding,
  persistence metadata, and declarative UI contribution contracts; brokered
  namespaced data, localization delivery, and dynamic host composition remain
  to be implemented.

## Local Work Phases

### M1 - Freeze Owner Contracts

- Define serializable catalog, release, installation, composition, lifecycle,
  effective-policy, governance, build, and promotion snapshots.
- Define canonical errors, structured details, revisions, idempotency, actor,
  tenant, trace, and correlation contexts.
- Add serialization and stale-revision tests.

Current implementation: the UUID-backed shared command context, revisioned
command envelope, optimistic revision/CAS primitive, stable error envelope, and
generic typed snapshot envelope are available from `rustok-modules`. Artifact
activation, deactivation, tenant lifecycle, uninstall, rollback, and migration
checkpoint commands now validate the context against their scope, persist the
same evidence in immutable receipts, and forward it to the outbox envelope.
Dynamic artifact-data purge and the settings-recovery lifecycle use the same
tenant-matched context. Their durable receipts retain actor, trace,
correlation, and idempotency facts; a settings-collection resume reloads the
context that authorized the original `collecting` transition before emitting
its terminal event.
Artifact-data snapshot create, restore, retention, and collection commands do
the same: a staging snapshot retains its create context until finalization,
and a resumed collection emits with the context that committed `collecting`.
Artifact secret binding also uses the tenant-matched context: its durable
operation receipt preserves all five evidence fields and a complete request
digest covering installation authority and secret-instance identity, rejects conflicting
idempotency reuse, and emits its outbox event with the same identity. Sandbox
handle acquisition and host-only secret use remain execution-scoped reads and
do not become management-command adapters.
Registry platform-build staging also uses the tenant-matched context. Its
append-only staging receipt binds the completed build and the authenticated
principal to the complete command evidence, so replay with a changed actor,
trace, correlation, expected revision, or privilege fact fails closed.
External-prebuilt staging is platform-scoped because it mutates the global
registry aggregate. Its immutable receipt has no tenant field, binds both
authenticated user principals to the context actor UUID, and rejects changed
expected revision, actor, trace, correlation, privilege, or evidence on replay.
Alloy-authored staging is tenant-scoped: its HTTP and GraphQL adapters derive
the context from authenticated tenant/user identity, request idempotency, and
telemetry trace, then pass only the authenticated `modules:manage` fact to the
registry owner. While holding the request and current owner-binding locks, the
owner rechecks that fact or the durable requester/publisher/owner principal
before an idempotent replay or write. Its immutable receipt binds the expected request revision,
Alloy tenant/script, reviewed source and sandbox evidence (including the fixed
publication-smoke scenario digest), and full context;
the staged user principal must equal the context actor UUID, and any changed
context evidence on replay fails closed.
Global artifact security transitions also use the context with no tenant scope.
Their receipt persists the complete platform command evidence and their
quarantine/revocation event preserves the same actor, trace, and correlation
identity.
Static promotion request and approval use the same platform-scoped command
context in their independent receipts and promotion outbox events.
Static distribution bootstrap import, admission, and revocation now use the
same platform-scoped context in their shared release idempotency ledger. That
ledger persists actor, trace, correlation, and idempotency facts, rejects any
replay with changed evidence, and the admission/revocation outbox events retain
the original command identity. Follow-up admission hardening requires
common and subtype receipts to agree atomically; expired signed bootstrap
material is rejected under the database clock, and exact concurrent import
replays the original receipt. Release authorization is checked in the owner
transaction and again at commit, with independent verification outside the
transaction. Migration 000343 protects native intake against SQLite rowid
replacement. Claim/renewal cannot commit after its lease deadline. Release
revocation clears terminal rollout head references without rewriting their
status history. Follow-up rollout requests, staging, recovery and agent
operations authorize within the owner transaction and recheck authority
at commit. Signed installer authority uses the database wall clock. The
direct predecessor is frozen from locked observed serving state; recovery
follows that exact rollout lineage rather than the admission-time hint.
Revocation settles invalidated in-flight rollout snapshots, including source
and unrelated release changes; rollout sequence allocation survives head
clearance. Recovery of health on the already-active release may reconverge
without a second activation; loss of the retained predecessor's health
settles the staged candidate. Claim/report/heartbeat settlement rechecks
lease expiry. Production
release-authorizer composition remains open. Physical process quiescence,
restart and sustained Recovery activation now have local compatible Core
fixture evidence described below; real deployment acceptance is separate.
The native drain/launch owner
now revalidates independent authority and deadlines before decision commit,
checks the exact trace and correlation on authorization/stop replay, and
does not redeliver expired or deadline-less stop authority. Dispatch and
boot settlement check live deadlines after storage. Late authenticated
exit remains recordable; neither the owner record nor the boot PID proves
physical process quiescence or application readiness. Native worker, traffic
and ingress authorization now rechecks independent authority, current owner
facts and exact persisted context/deadline before commit. One-use worker and
traffic consumption plus ingress dispatch and observation settlement verify the
persisted receipt and original deadline after the guarded write. Read-only
traffic/ingress checks cannot extend the decision or readiness freshness.
Native serving authorization, continuity and renewal now check the
exact persisted grant and original deadline; renewal cannot settle after the
previous generation expires. Update activation rechecks full command
context, authority and exact release/rollout/assignment/activation facts
after transactional outbox writes, with the original live lease and fresh
observation. Recovery cutover inspection validates the same original ingress
observation digest. The subsequent owner implementation adds separately
authorized Recovery serving and activation to the existing lease/activation
tables. It binds the exact reviewed healthy cutover plan, rejects cross-mode
authorization/read/renew/handoff, requires acknowledgement of the live
temporary traffic before renewal, and atomically reselects the retained
release after an observed new generation. Post-activation continuity binds
the Recovery domain, original authority and live migration journal. The
stock Recovery CLI, execution-only mTLS read/renew RPCs and private
Recovery host/agent handoff now compose this owner path. The optional
renewable bridge requires exact delivery, host acknowledgement and ongoing
owner validation; without the handoff the existing temporary window remains.
The local linked Core rehearsal on base `4543b095c8` with these
changes passed all three opt-in PostgreSQL 17.12 scenarios: ordinary
sustained Recovery, controller loss after activation, and temporary-only
Recovery. Two independently linked debug Core server images from the
same changed source used different bin optimization options (distinct
SHA-256), matched the CLI's exact 13-owner composition and passed
startup probes. Each scenario ran the exact predecessor drain and
successor paused subprocess checks, real PostgreSQL backup/restore,
actual installer CLI, dedicated mTLS controller and node agent, and
healthy loopback TLS SMTP readiness. The sustained scenarios refused
a wrong signed cutover plan and degraded activation, replayed the
exact immutable authorizations, acknowledged and renewed the same
Recovery process/listener beyond the original temporary expiry,
reselected the retained release and read/wrote persisted accounts
without modifying the migration journal. Losing the controller
withdraws ingress before the renewable deadline, ends the retained
process and preserves the durable release heads and local launch fence.
Temporary-only mode still withdraws by its original deadline without
activating. This is compatible-inventory local fixture evidence, not
production signing, registry, placement or different-inventory acceptance.
After rebasing onto `f7d4a160d8` (and the documentation-only
`d24e08eaef`), scoped checks passed four runtime frame tests, four
transport tests including actual mTLS principal/dispatch isolation,
12 installer persistence tests including a disposable PostgreSQL
migration-journal drift refusal, five installer CLI contract tests
and eight node-agent serving tests including the three live mTLS
Update bridge regressions. No workspace-wide test suite was run.

  Incompatible inventory / signed Recovery refusal verification (2026-12-26):
  built three separate debug Core executables from base `979ccf1925`.
  The predecessor uses the existing inventory; the second uses the same
  inventory with different bin optimization; the third is a disposable
  build variant registering exactly one fixture-only Channel migration
  `m20261226_000026_fixture_recovery_inventory` after the module binding
  archive migration. Its up creates the empty fixture table
  `fixture_recovery_inventory(id integer primary key)`. The temporary
  registration/source was removed before owner test compilation and was
  never integrated. All three actual server startup probes and the CLI
  matched the 13-owner composition; executable SHA-256 prefixes were
  `c5f9ed433ad0`, `9961e480d50a`, and `be588032483e`, respectively.
  On disposable PostgreSQL 17.12 with the real CLI, controller and mTLS
  drain agent, the negative Update fixture restored the predecessor backup
  to a separate database, ran the additional executable migration, verified
  every original journal row/timestamp plus exactly one new row, and confirmed
  the exact retained image exited with classified `schema_readiness` (27)
  without a listener. The original journal, active release and rollout state
  remained unchanged; the signed incompatible rehearsal was rejected before
  any stop authorization, and the original serving process read old accounts
  and created/read a fresh account after refusal. The previous fixture
  required an underlying database error string, which the managed host now
  deliberately redacts; it was corrected to check the canonical typed stage.
  The compatible physical scenario on the same build base then exercised real
  Update followed by Recovery. The CLI refused an independently signed
  negative Recovery decision and the live owner refused a positive signed
  decision bound to a different journal, without a drain authorization,
  owner-head/journal change or interruption of persisted account access.
  Only the subsequent exact compatible approval stopped the incumbent and
  completed the actual retained process's worker/traffic/ingress, renewed
  serving and release activation. Physical tests use fixture trust and local
  processes, not production signing, or a real incompatible release pair
  admitted to a live fleet. The isolated backup is not restored over the
  original database. Different-inventory return-to-service via data restore
  and domain reconciliation remains a separate acceptance boundary.
  Both physical scenarios passed; the negative scenario also passed the
  real predecessor drain subprocess, and the compatible scenario passed
  real predecessor and paused successor subprocess checks. On the refreshed
  `5de08c037f` main, all 16 scoped distribution-rollout owner tests passed
  (11 ordinary, five PostgreSQL). No full workspace suite was run.

  Recovery owner activation verification (2026-12-26, base `478e5ffd`):
  all 16 scoped distribution-rollout library cases passed (11 ordinary,
  five on disposable PostgreSQL 17.12). The new `workers-active-recovery`
  case runs separately from the existing staged-only Recovery and expired
  Update cases on SQLite and PostgreSQL. It uses exact phase-specific
  fixture approvals through actual owner launch, boot, workers, traffic and
  ingress methods; wrong reviewed plan and Update-channel authority are
  denied. A single Recovery lease persists with exact replay, requires
  acknowledgement of the consumed temporary grant, renews through its
  original expiry only on the acknowledged process, and rejects stale CAS,
  wrong executor and degraded readiness. Fresh Recovery activation advances
  the retained release, observed rollout and assignment once, emits three
  events including Recovery convergence, preserves the journal, and allows
  the same confirmed Recovery lease to renew afterward. Update activation
  and serving reads still reject it. An unavailable transactional event
  writer rolls the retained release, assignment, heads and activation marker
  back together; a changed replay actor conflicts. Revocation denies current serving;
  changing a synthetic journal row set in the disposable PostgreSQL owner
  fixture also invalidates the activated lease. These are owner transaction
  proofs with fixture signers and process observations, not the previous
  physical Core rehearsal extended to sustained Recovery. No production
  listener, CLI or execution transport was enabled by this change.
Platform composition now uses the same platform-scoped context. Its receipt is
isolated in the shared ledger's explicit `platform` namespace, keeps the full
context in the request fingerprint, and rejects a tenant-scoped command before
reading the global projection. The post-commit platform build notification
retains the same actor, correlation, and trace facts instead of generating a
new delivery identity. Build and authoring callers use the same typed evidence
without string parsing or compatibility adapters. Other owner services will
adopt these contracts as their write paths are moved. `ModuleControlPlane` is the
owner composition root for currently extracted database-backed services; it is
not a server/admin compatibility facade or a parallel execution path. Server
lifecycle, composition, artifact runtime/HTTP, and registry-governance adapters
obtain their corresponding owner services through this root. Artifact runtime
also receives its exact data/object capability resolvers and redacted execution
audit observer through the root; outbox projection receives the durable artifact
event projector, and routed artifact HTTP receives its binding-idempotency
store. RBAC permission evaluation remains an RBAC-owner adapter.
`EffectivePolicyService` now exposes the same owner-owned catalog/default/tenant
override resolution used by lifecycle commands as a serializable
`ModuleEffectivePolicy`. Its deterministic digest revision covers the exact
catalog, normalized defaults, tenant overrides, and exact artifact runtime
evidence. Selected artifacts now require the existing tenant-RLS installation
resolver, the matching durable sandbox-policy revision, an injected isolated
executor, and an enabled dependency closure. Every module result carries typed
contributing facts and stable denial reasons; no capability grant contents or
resolver error text enter the decision. Enabled-module sets are only
projections of that decision, so server guards, GraphQL, and installer adapters
do not query `tenant_modules` to reconstruct policy. The
installer verification adapter also obtains its static catalog through the
same facade rather than rebuilding it independently.

M2 has started with a transport-neutral definition catalog. It derives static
definitions from the compile-time registry while keeping registry handles
limited to native runtime concerns, and rejects ambiguous active definitions.
The generic static source was replaced atomically by distinct
`platform_native` and `promoted_native` identities. A verified distribution
catalog maps each compiled promotion to its exact promotion revision, registry
release, distribution release/revision, native artifact digest, and persisted
`static_native` executor mode. Effective-policy resolution and toggle
validation consume the same catalog, and the static-distribution lifecycle
constructor retains compiled handles without flattening promoted identity.

The first runtime-activation slice now adds a durable native rollout aggregate.
`ModuleControlPlane::static_distribution_rollout` pins a topology reference and
digest, the active verified release, policy revision, and executor mode in a
desired rollout. Node observations are exact-identity, agent-bound, and
revisioned. An authenticated agent claims exactly one node/role assignment
under a five-minute owner-clock lease; a lost claim response replays the same
unexpired claim to that agent, while another agent can reclaim it only after
expiry. Heartbeat and report verify the same lease, and an agent receives only
the minimum immutable rollout identity for its node/role. The owner enforces
`prepared -> healthy -> active`, emits an activation transition only after
every target is healthy, converges only after every target is active, and turns
post-convergence drift into a recoverable `degraded` state. Request/report
idempotency and all state transitions are transactional with outbox events;
authenticated outside-candidate deployment transport, process supervision, and
traffic wiring remain the uncomposed boundary.

Platform rollout and recovery commands carry one platform-scoped
`ModuleCommandContext`. Their idempotency receipt persists actor, trace,
correlation, and idempotency evidence, rejects a changed replay, and creates
the requested/recovery outbox envelope from that exact context. A release
revocation retains that same context when it derives rollout-status events in
the release-head transaction. Node-agent reports remain separately
authenticated deployment observations rather than operator commands.

The preceding static-distribution build-intent command uses the same
platform-scoped context. Its durable receipt persists actor, trace,
correlation, and idempotency evidence before the immutable build snapshot and
its transactional outbox event are committed.

Admission reverification is also an owner command: its scope-matched context,
evidence digest, expected revision, and resulting revision are retained in a
durable exact-replay receipt. The owner changes trust evidence and emits
`module.artifact.reverified` only once for that receipt; agent and worker
observations remain separate protocols.

Tenant-scoped isolated module-build requests retain the same context in their
immutable durable request and replay hash. Their `queued` and `completed`
outbox envelopes are derived from that original context, so remote worker
completion does not synthesize a second actor, trace, or correlation identity.

`ModuleDesiredObservedState`, `ModuleReconciliationPhase`,
`ModuleReconciliationEvidence`, and `ModuleReconciliationFailure` now form the
single reusable desired/observed vocabulary. The static rollout persists and
uses that shared contract without flattening its native release, topology, or
role identities. `ModuleControlPlane::artifact_node_reconciliation` now owns
the durable dynamic artifact/sandbox assignment aggregate. It resolves a
trusted sorted topology to current admitted installation identities inside the
owner transaction; stores release/payload digests, payload kind, admitted
payload media type, admission, dependency graph and capability revisions, ABI,
policy, reports, claims, desired/observed heads,
idempotency receipts, and transactional events; rejects stale lifecycle
identity; and alone activates a fully healthy set. Node agents can claim and
report only one exact assignment. Forward phase work now precedes healthy or
active observation claims on the same node. The owner binds exact DB-clock
claim and heartbeat deadlines and validates the persisted assignment and
payload locator, original lease deadline, complete report receipt and
aggregate observations/heads after storage/outbox work. The authorizer
receives the transaction and is rechecked before settlement; topology resolution
stays outside owner locks. Authorized replacement of a provably stale
in-flight desired reconciliation now fences the old/new union of installation
slugs before the singleton state, persists the old failure and fresh desired
set with separate state revisions/events in one transaction, and preserves
the observed predecessor and historical claims. Filtered absence or corrupt
identity does not justify replacement. Sequences advance from retained history;
a failed/diverged desired head may explicitly reselect the same observed
topology for reconvergence. Terminal owner settlement is not worker drain;
stock healthy/active observation now rotates by oldest report and uses an
owner-fenced Healthy refresh that preserves the phase and head, with bounded
monitor retry and failure reporting. Physical node convergence and loss-of-
lease local/external execution fencing remain open. `SeaOrmArtifactNodeReadiness` now gates the
server's non-lifecycle artifact executor against the observed head, comparing
the selected installation, current admission, current canonical policy
revision, and both desired/observed identities exactly, including payload kind
and media type. The neutral sandbox
receives no owner database or policy
access. `rustok-worker-transport` now exposes only the canonical SHA-256
fingerprint of a verified mTLS leaf certificate. The current
`rustok-artifact-node-transport` consumes it for mTLS claim/heartbeat/report
framing and requires an injected fingerprint-to-node/agent map; it never
accepts a principal from an RPC body. The independent
`rustok-artifact-node-controller` composes only that narrow
`ModuleControlPlane::artifact_node_agent()` port rather than reconciliation
authoring or topology access. The separate
`rustok-artifact-node-reconciler` now composes the authenticated topology
service: a verified operator certificate supplies the canonical actor and
limits every target node, while the request carries a platform-scoped
`ModuleCommandContext` (trace, correlation, and idempotency evidence), bounded
topology, expected durable-state revision, and canonical policy revision. The
owner validates the topology and reloads all admitted installation
identity in its transaction, so operator input cannot inject release, payload,
capability, readiness, or policy facts. Its canonical topology digest is also
part of the owner command's idempotency identity, preventing an otherwise
matching replay from substituting a target set. The durable reconciliation
operation ledger retains trace and correlation only for operator requests;
agent reports retain null values because their mTLS principal is their sole
command evidence. The serving runtime now places a bounded
digest-keyed `VerifiedArtifactNodeCache` in front of durable CAS and rehashes
every cache hit. Dynamic claims and heartbeat receipts now include the
final database issue sample and bounded remaining window. Protocol revision
2 agents account for the full RPC round trip and refuse new local work
after expiry; physical cancellation and sustained recovery remain separate
verification work. The separately deployed `rustok-artifact-node-agent` now
claims only those mTLS-authenticated assignments, retrieves the exact admitted
digest directly from CAS, atomically materializes and rehashes its canonical
node-local payload cache, and records a runtime-fingerprint-bound preparation
marker. It reports `prepared` only after non-executing local Rhai/Wasm
preparation, and `healthy` only after authenticated remote Rhai-worker
readiness or local Wasm Component compilation; it never executes guest code
for readiness. Static-promotion and sidecar assignments fail closed, while
CAS/filesystem/sandbox outages stay retryable. The process has no database,
topology, release-selection, policy, capability, tenant, AI, Alloy, or
application-server dependency. Authenticated target-topology input and the
effective-policy replacement of the older ephemeral node-readiness input are
complete. Deployment-supervisor evidence and traffic wiring remain open.

The lifecycle entrypoints now use `ModuleExecutionDispatcher`, which resolves
the active definition before invoking a static implementation. Artifact
lifecycle bindings execute only through the admitted sandbox adapter supplied
by host composition; no artifact path falls back to a compiled callback.

Tenant lifecycle toggles calculate the canonical before/after effective-policy
revision and use `ModuleEffectivePolicyTransitionCoordinator` to advance the
durable lifecycle cursor and publish the predecessor-bound transition event in
the same state transaction; a stale lifecycle cursor aborts the state mutation
rather than advancing a divergent projection. A previously unseen tenant first
initializes that cursor to the empty predecessor, so its first effective-policy
transition is durable rather than failing as if a cursor row had been lost.
The authenticated tenant command context remains intact through the lifecycle
journal and the derived transition outbox event, preserving its actor,
correlation, and trace identities rather than creating a second event root.

`ArtifactRuntimeLifecycleExecutor` now requires a host-owned
`ArtifactEffectivePolicyResolver` and re-resolves the canonical policy before
every non-lifecycle binding. Its resolved exact installation is part of that
resolver contract, allowing server composition to require the durable observed
node assignment before CAS/sandbox execution. HTTP, command, event, and
scheduled dispatches therefore fail closed after a policy or node-reconciliation
change even if their transport-level check observed an older revision;
lifecycle hooks remain governed by the owner toggle transaction. Durable event
and schedule adapters use the same shared executor rather than a parallel
runtime path.

The owner facade also exposes bounded `TenantModuleOverrideSnapshot` reads for
operator transports. This is intentionally distinct from effective
availability: it shows persisted tenant intent and settings, while
`ModuleEffectivePolicy` remains the only enabled/denied decision. GraphQL no
longer reads `tenant_modules` directly for this surface or after a lifecycle
mutation; inherited compensation availability is resolved by the same owner
policy service.

Recovery-plan reads now follow the same boundary: the lifecycle owner accepts
the authenticated tenant and returns no global operation view for a foreign
tenant. GraphQL invokes that owner facade for both a single plan and the
bounded failed-plan collection, rather than reading then filtering owner state.

The admin GraphQL adapter now fails closed when module-control-plane reads fail;
it no longer converts its generated navigation registry into synthetic module
registry, installation, tenant-intent, or marketplace success responses. The
native module catalog and registry lifecycle reads now consume the owner-backed
`SharedModuleMarketplaceCatalog`, whose public list and detail operations return
`rustok_api::MarketplaceModule`. The server adapter maps the owner-private
`ModuleMarketplaceEntry` once, converts registry-principal JSON into
browser-safe display labels, and gives GraphQL and native Admin the same
canonical facts. The Admin entity aliases the DTO family rather than parsing
principal JSON or defining local governance and setting models. The admin
workspace/Cargo scanner, local catalog synthesis, canonical hashing,
dependency/build planning, and direct registry SQL have been deleted. The
governance owner also projects durable release metadata onto the shared
marketplace DTO; GraphQL and the public registry adapter now map that DTO and
do not read release or translation tables. Broader transport parity evidence
remains Phase 7 work.

The public publish-status path now uses the owner-scoped
`ModuleGovernancePublishRequestStatusSnapshot` for the exact publish request
and approval previews. The status snapshot supplies request identity,
warnings/errors, accepted state,
approval-override guidance, and the semantic next action in addition to
persisted validation stages, follow-up gates, and actor-visible actions. The
server carries that status projection, its nested
`ModuleGovernanceRequestSnapshot`, and the host-only
`ModuleGovernancePublishArtifactDownloadSnapshot` directly. It supplies only
authenticated principal/permission context and maps the semantic action to its
HTTP route/text; it has no server-local publish-request/status/download shadow
DTOs or owner-to-server field-copy adapters. It cannot substitute lifecycle
facts from another request with the same slug or recreate lifecycle policy from
a SeaORM model. Once all required follow-up stages pass, an approved request
now resolves to final publication rather than repeatedly suggesting the
completed stage operation.
The browser contract is `rustok_api::RegistryPublishStatus`, paired with
`RegistryMutationResult` for generic governance mutations. Server adapters
retain owner gate/action snapshots and every validation-stage execution-policy
field through that strict contract: execution mode, runnable/manual-confirmation
state, terminal reason codes, and suggested outcomes. They do not recreate
server-local stage DTOs, default omitted fields, or emit a response-version
fallback for native Admin.
Automated validation outcomes use typed `ModuleGovernanceAutomatedCheck`
evidence from the worker through durable governance events. The owner rejects
blank or duplicate check identities, trims accepted values before persistence,
and maps the latest event evidence to the browser-safe
`RegistryAutomatedCheckLifecycle` contract. Detail is optional by design; the
server and Admin do not parse raw event JSON or create an empty local fallback.
Staging adapters invoke the external-prebuilt and platform-build owner commands
directly and use the same status snapshot for their response
identity/status in dry-run and committed paths. They no longer issue a
server-local publish-request existence preflight or post-command model read and
preserve the owner `not_found` contract at the HTTP edge.
Creation and upload now use that exact status projection for their committed
responses as well. Creation carries only authenticated principal/privilege
facts; the owner checks the current binding before writing or replaying it.
Before an upload, the owner authenticates the actor against
the durable request/binding facts and returns only a SHA-256-derived immutable
slot. The host uses conditional object creation, rehashes a collision before it
can become a replay, and attaches the same metadata through the owner. It never
constructs an artifact key from a server model or deletes a prior object inline;
retention-aware owner policy is the only cleanup authority. The platform
authoring producer uses the same slot, preventing a second artifact-storage
write path.
Release yanking now likewise dispatches directly to the owner. The command
carries platform-scoped context plus authenticated principal/privilege facts;
the owner locks the exact release, derives permission from `modules.manage`,
the durable owner binding, or the release publisher, and returns a minimal
owner-issued result instead of a server SeaORM release model or post-mutation
reread. Its immutable receipt binds actor, trace, correlation, principal,
privilege, reason, and reason code, so only the exact retry succeeds after the
release has been yanked.
Owner transfer follows the same rule: its command carries the authenticated
principal/privilege fact, and the owner locks the current binding, authorizes
`modules.manage` or the bound owner, and records the transition atomically.
Validation enqueue, manual validation-stage reporting, and all live decisions
also map their committed response from the exact owner status projection; the
server no longer rebuilds acceptance, errors, or next-step guidance from a
post-command request model.
Remote-runner heartbeat and terminal-completion adapters now receive the
owner-issued `ModuleRemoteValidationStageTransition` instead of loading a
server validation-stage model after the lease transition. The duplicate
registry-governance remote-runner mutation adapter has been removed, so the
owner-routed transition path is the only implementation. Both remote HTTP
adapters preserve the owner-issued governance error category/code rather than
maintaining a lease-specific error taxonomy; not-found detail stays
content-free.
Runtime guardrails likewise obtain their active and expired remote lease counts
from the owner-issued `ModuleRemoteValidationRunnerSnapshot`, not a server
`registry_validation_stages` model query. Only `running` remote stages count as
active or expired leases; a failed owner snapshot is reported as critical
instead of being hidden as zero work.
Manual validation-stage reports now carry stage/status/reason data directly to
the owner, which canonicalizes and validates the command before its state
transition. The obsolete server stage model and parser were deleted, and the
public request no longer accepts its formerly ignored `detail` field.
The owner status projection now also returns durable actor-specific
`can_manage` and `can_review` facts. Live validation, validation-stage report,
and moderation adapters authorize from those facts instead of server-local
publish-request or owner-binding reads; unauthenticated status projections
carry no governance actions. It also supplies rejected-request retry
eligibility, effective publisher identity, and latest validation-stage facts,
removing server publish-request model reads from every live operation on an
existing request.
The artifact-download adapter likewise receives only a host-only owner snapshot
of attached storage key and content type. It treats a missing or unattached
artifact as unavailable and does not expose storage topology through the public
publish-status contract.
Validation-queue and validation-stage dry-run previews likewise load only the
exact owner status snapshot after authenticated authority is established; they
do not preflight a server request model. Their live commands remain delegated
to owner-authorized mutation services.
Approve, reject, request-changes, hold, and resume previews use the same
snapshot; approval override warning text and pending-stage facts stay
owner-derived rather than reconstructed by the HTTP adapter.
The owner-transfer adapter now sends only authenticated host facts to its
owner command. The owner derives authorization from the locked durable binding,
and the adapter performs no preflight or post-command binding read.
The registry access middleware also consumes only the owner-issued request
authorization snapshot; it no longer reads publish-request or owner-binding
SeaORM models before forwarding a request to the controller.
The remaining server-local publish-request, translation, validation-job, and
governance-event SeaORM models, plus their unused status-label mapper, have
also been deleted: lifecycle status is now carried exclusively by the
`rustok-modules` owner projection.
`ModuleGovernanceError` likewise owns the stable error category and code used
by registry transports. The HTTP adapter maps only that owner contract to an
HTTP envelope, keeps not-found detail content-free, and no longer maintains a
parallel lifecycle-error taxonomy.

GraphQL platform-native install, uninstall, and upgrade mutations require a
direct SuperAdmin whose authenticated tenant matches the routed tenant and
whose effective permissions include `modules:manage`. The routed tenant is an
authorization anchor, not composition scope: the adapter constructs a
platform-scoped command context with no tenant identity, a non-nil idempotency
UUID, and a positive expected revision. The owner rejects any tenant-scoped
context before receipt admission, admits the canonical command in the platform
receipt namespace before the host reads the durable snapshot, then atomically
checks the serving composition revision/hash and atomically commits the
candidate build enqueue and terminal owner-operation receipt, without
replacing the serving snapshot. An exact retry replays the original immutable build after later
composition changes; at-least-once platform build notification is re-emitted
with the original actor, correlation, and trace evidence without another build
record. The admin obtains only the owner-issued composition revision and
forwards it with a UUID; it neither calculates a manifest hash nor parses the
build execution identity. No GraphQL resolver loads, mutates, validates,
serializes, or hashes a composition manifest directly.

The artifact tenant-lifecycle owner now exposes a bounded snapshot for one
admitted Optional installation and tenant. It returns inherited enabled intent
as revision `0` with next expected revision `1`, while an explicit state returns
its current revision as the next CAS precondition. GraphQL maps this owner
snapshot and a single `setArtifactTenantEnabled` mutation: authenticated tenant,
actor, and `modules:manage` permission are derived at the transport boundary;
the caller supplies only installation identity, enablement, positive expected
revision, reason, and UUID idempotency key. The mutation delegates to the
existing revision-CAS/exact-replay/audit/outbox owner transaction and returns no
admission, storage, or raw conflict internals. The same authenticated tenant
boundary now owns `activateTenantArtifact`, `deactivateTenantArtifact`,
`uninstallTenantArtifact`, and `rollbackTenantArtifact`. Each command derives
`ModuleInstallationScope::Tenant` from `TenantContext`; GraphQL has no client
scope or rollback-target selector. The rollback request carries only the
owner-required capability-grant revision and migration mode, so the owner can
choose only its retained direct predecessor. Platform-scoped lifecycle commands
are intentionally not exposed through GraphQL: `modules:manage` from a tenant
context is not platform authority, and the server fails closed pending an
explicit platform-operator authorization contract.

The server's shared GraphQL document authorization classifies the tenant
lifecycle snapshot as `modules:read` and all tenant lifecycle mutations,
including enablement, as `modules:manage` before resolver execution. The owner
facade remains the second authorization boundary. The same guard classifies the
composition snapshot as read and marketplace registry freshness as manage,
matching those resolver/owner boundaries. The document permission table also
includes purge previews, retention, governed transition reads/writes,
settings recovery operations, data purge, reviewed settings CAS, exact
settings reads and module deployment. Resolver admission independently
intersects the request's effective credential snapshot and live/scoped RBAC
for the exact active tenant; it does not substitute a new broader grant.
Stronger platform/direct-session and transactional owner checks remain in force.
Reviewed settings CAS follows the regular settings cache invalidation path.
The current `enabledModules` tenant
availability list, also consumed by storefronts, is not read-gated by that module
permission guard or its resolver; it is capped at 100 without completeness. Next
Admin can use the existing complete `moduleEffectivePolicy` read at the cap if
the actor has module-read authority; public storefronts and other actors still
need a complete appropriately authorized projection. Any future paginated
projection needs a fence over the actual enabled decisions, not just the durable
`policyRevision`: executor liveness is intentionally excluded from that digest
but can change the enabled result.

Focused server verification for this transport slice passed
`cargo check --locked -p rustok-server`, the six `module_security` library
tests (covering the lifecycle snapshot, all five lifecycle mutations,
composition snapshot and registry freshness; the enabled-module availability
classification assertion instead confirms that `enabledModules` is not guarded),
and the lifecycle conflict redaction unit test. These are package-scoped checks; no workspace-wide
compilation or test run is claimed.

Platform active-build/history reads are host-composed through the read-only
`rustok_build::SharedBuildControl`. The duplicate build-owned release table,
active head, rollback command/event, GraphQL/native surface, and admin controls
are removed. Static release admission, activation, desired/observed rollout,
recovery, and their events now have one owner in `rustok-modules`.

Lifecycle hooks never receive the transaction that commits tenant state or the
operation journal. Validation and durable intent happen first; the pre-hook
runs through a connection-only dispatcher, then the owner commits state and
journal in one short transaction. Post-hooks and retry attempts run only after
that commit, so their failure is retained as retry/compensation evidence rather
than producing an implicit state rollback. Artifact lifecycle bindings use the
same boundary and never receive a control-plane transaction handle.

Post-hook retry and compensation now require non-nil caller UUID idempotency
keys at the GraphQL boundary. The owner stores each key in the tenant-scoped
lifecycle journal, links the derived operation to its source operation through
the durable correlation field, and returns the existing journal operation
without redispatching a hook when the same request is replayed. Reusing a key
for another actor or operation is an explicit `IDEMPOTENCY_CONFLICT`; no server
generated recovery key exists.

Artifact descriptors now carry versioned declarative bindings with stable IDs,
schema digests, permission, idempotency, limit profile, and declared
capabilities. Descriptor v4 bundles bounded Draft 2020-12 schema documents by
canonical SHA-256 digest: every binding input/output selector and optional
settings/data/persistence selector must resolve to that immutable bundle. It
accepts only in-document `#` references and rejects a mismatched digest before
admission. `ArtifactRuntime` validates every admitted binding input before
sandbox execution and its decoded owner output afterward against those exact
schemas. It uses a bounded compiled-validator cache with Draft 2020-12, strict
formats, linear-time regex limits, and no HTTP/filesystem resolver features.
Artifact settings reuse that cache through a separate owner write entrypoint:
the definition catalog retains the selector digest and admitted schema bundle,
and `persist_artifact_settings` resolves and validates that exact object before
the tenant state write. Static host-manifest normalization has a distinct
entrypoint which rejects artifact definitions, and the lower-level tenant
settings store is no longer exported. Data-contract validation remains its
separate installation-scoped owner path but now shares the same bounded
compiled-validator implementation instead of maintaining a second JSON Schema
configuration. Every
artifact binding and UI contribution must reference an exact declared
module-owned RBAC permission; capability grants remain separate guest-to-host
authorization.

The v1 binding taxonomy now reserves explicit descriptor kinds for readiness,
activation smoke checks, and before/after/on-commit host hooks in addition to
lifecycle, command, HTTP, event, schedule, and health. A binding declaration
does not imply runtime support: an unavailable dispatcher path remains
fail-closed until its host contract is implemented.

`ArtifactRuntimeLifecycleExecutor` now provides the dispatcher-facing sandbox
adapter contract: installation resolution is tenant/scope-aware, effective
grants and limits come from a separate policy resolver, and only a binding
present in the immutable installed descriptor can replace the sandbox
entrypoint. Production host wiring selects the durable object-storage driver
for `StorageArtifactBlobStore`. Rhai artifact inputs are wrapped first in the
owner-owned strict `ArtifactBindingDispatchEnvelope` v1 and then in the neutral
strict `RhaiBindingInput` v1 envelope; results must decode as
`RhaiBindingOutput` v1 before the artifact owner receives its payload. Raw
Rhai input/output compatibility is not accepted. The binding's payload, not
either envelope, is then validated against the descriptor's input/output schema
selectors.

Artifact persistence is a strict descriptor contract: it contains only a
positive revision and an admitted schema digest for brokered namespaced values.
Unknown descriptor fields are rejected during decode, so marketplace artifacts
cannot smuggle SQL, native migrations, object-store paths, or host handles into
the control plane.

Dynamic artifact UI is strict and declarative. The bundled
`ports/contracts/ui-contribution.schema.json` plus typed descriptor contract admit
only host-rendered `admin_settings`, `admin_actions`, `admin_status`,
`admin_help`, `admin_navigation`, `admin_table`, `admin_form`, and
`storefront_slot` surfaces. Contributions have no executable component source,
HTML/markup, CSS, URL, iframe, query, authentication behavior, locale fallback,
or native frontend package. They use a digest-verified, bounded plain-text
localization catalog; every declared locale carries the same key set and lookup
is exact, leaving locale selection entirely to the host. Actions/forms must
reference the exact admitted `Command` binding, with the same module-owned RBAC
permission, bundled input/output schemas, required idempotency, explicit
confirmation/destructive parity, and a required audit policy.

`SeaOrmArtifactInstallationStore` resolves typed navigation-route (including
child-page) and storefront-slot collisions before it changes admission state.
It locks global resource identities in deterministic order, then compares a
tenant candidate against the platform baseline and its own overlay, or a
platform candidate against every active tenant overlay. PostgreSQL grants that
cross-overlay read only to the transaction-local module-control-plane platform
owner context; tenant transactions retain their normal RLS view. The same
guard is applied before a rollback reactivates its predecessor, and rejected
candidates remain admitted at their prior revision. The platform-owned
`POST /api/artifacts/{installation_id}/ui/contributions/{contribution_id}/execute`
transport accepts only an admitted Action or Form contribution, resolves its
exact required-idempotency Command binding, and delegates to the same RBAC,
schema-validation, durable idempotency, and audited sandbox path as generic
artifact commands. The runtime supplies the exact admitted binding ID as a
host-selected redacted neutral sandbox audit label. The companion
`GET /api/artifacts/{installation_id}/ui/contributions/{contribution_id}/audit`
transport resolves and authorizes the same contribution, then reads evidence
only for its exact tenant, installation, and binding. It returns no payload,
output, actor, trace, credential, capability, or grant data. Host renderers
receive effective-locale delivery through the server-owned
`GET /api/artifacts/{installation_id}/ui/contributions` projection. It takes
the effective locale only from server middleware, filters each contribution by
its admitted dynamic RBAC permission, and returns host-safe localized text plus
admitted schemas where rendering requires them. The client cannot select a
locale; an unavailable exact locale hides the contribution rather than falling
back. `rustok-api` owns the framework-neutral
`ArtifactUiContributionView` DTO consumed by host transports; the module owner
maps admitted descriptor data into it once. REST and the headless GraphQL
`artifactUiContributions(installationId)` read share one server adapter for
per-contribution dynamic RBAC and exact request locale; GraphQL has no locale
argument or fallback. The headless action mutation
`executeArtifactUiAction(installationId, contributionId, input,
idempotencyKey)` resolves only an admitted action/form contribution to its
exact Command binding, then shares REST's effective-policy, dynamic-RBAC,
durable-idempotency, sandbox-dispatch, and audit path. It exposes no raw
binding selector. The REST and GraphQL audit reads resolve that same
contribution and return the framework-neutral
`ArtifactBindingExecutionAuditEntry` DTO; they expose neither a raw binding
selector nor payload, output, actor, trace, credential, capability, or grant
data. Raw catalogs/keys, permissions, binding IDs, and executable UI material
are absent from the response.

Earlier focused verification on 2026-08-22 passed all 227 `rustok-modules`
library tests after aligning the Alloy-fork SQLite fixture with the
owner-required publish-request `updated_at` field. After adding the audit
reader, its binding-evidence and canonical SQLite-migration tests both passed,
as did the package-scoped `rustok-server` check. Exact-locale projection and
binding-identity redaction tests also passed. The canonical `rustok-api`
artifact-UI DTO tests and a dependent `rustok-server` check then passed after
the projection moved out of the module owner. The shared GraphQL contribution,
action, and audit adapters then passed the same `rustok-server` check plus
focused `rustok-api artifact_ui` (3 passed), server `artifact_ui` (1 passed),
and `module_security` (4 passed) library tests. `rustfmt --edition 2024`,
`git diff --check`, and `cargo metadata --locked --no-deps` are rerun before
handoff. No workspace-wide compile or test run is claimed.

`SeaOrmArtifactInstallationStore` now implements the production
`ArtifactInstallationResolver` port. It resolves only an active, non-uninstalled
installation for the exact descriptor payload digest, honors the per-installation
tenant disable state, and prefers tenant scope over platform scope. Before
returning, it revalidates the persisted descriptor and immutable dependency lock;
runtime dispatch therefore cannot reconstruct an artifact from registry tags or
mutable catalog state. A host still needs to compose this resolver with the
sandbox policy resolver and the durable event/schedule delivery workers.

`ArtifactBindingDispatch` now carries an explicit installation target. Interactive
dispatch selects the current effective release, while a durable worker must use
`ExactInstallation`. The resolver contract fails closed when that immutable
installation no longer matches the tenant's active selection, preventing a
queued event from silently executing a later artifact revision. The durable
queue, retry, and dead-letter workers are composed through the host's shared
sandbox executor and tenant enumerator.

The lifecycle adapter now implements the generic ArtifactBindingExecutor port.
Lifecycle is only a convenience call over that port; an artifact-only host can
dispatch another admitted binding with an explicit sandbox phase and JSON input
through the same installation resolver, CAS read, capability policy, and
sandbox. Static modules have no dynamic fallback. `SeaOrmArtifactEventDeliveryQueue`
and `SeaOrmArtifactScheduleDeliveryQueue` own artifact subscriptions and
schedules with exact installation identity, lease/retry/dead-letter state, and
shared-sandbox execution. The generic event dispatcher accepts only an exact
valid platform event type; wildcard syntax is reserved for admitted
subscriptions and cannot enter a delivered execution envelope.

**Superseded:** Channel now proves frontend identity only. Module availability is
platform/Tenant/maintenance policy, with no Channel input. Historical channel
decisions below describe the retired architecture, not a current contract.

`ModuleEffectivePolicyQuery` is the sole owner query for composing immutable
Core definitions, distribution defaults, and persisted tenant overrides. It
returns a typed, revisioned decision set with per-module facts and denial
reasons for a supplied catalog. The server effective-policy adapter, lifecycle
writer, and installer verification provide only infrastructure inputs instead
of reproducing enablement semantics. Artifact lifecycle policy now resolves the
exact active installation and matching grant revision through the same owner
ports used by runtime and denies missing executors or dependencies. The
channel boundary is now typed in the policy owner. A host or `rustok-channel`
adapter maps its resolved `ChannelDetailResponse` to
`ModuleEffectivePolicyChannelInput` (tenant, channel, surface, immutable
channel revision, and module bindings) and calls
`EffectivePolicyService::resolve_for_channel`. The modules crate does not
resolve channel tables or depend on `rustok-channel`; missing optional bindings,
disabled bindings, and inactive channels are explicit denial reasons and the
channel snapshot participates in the policy revision. The policy owner now
also accepts a revisioned maintenance snapshot with explicit global or
module-scoped impact and a bounded reason code. Active maintenance produces a
typed denial without rewriting tenant intent. Dynamic node readiness is not a
host-supplied effective-policy input: the stale snapshot family and its
policy-revision contribution were removed. Instead, the server resolves the
canonical base policy and then `SeaOrmArtifactNodeReadiness` requires the exact
admitted installation identity from the converged durable observed head before
any non-lifecycle artifact dispatch can read CAS or cross the sandbox boundary.
No host-provided readiness value can alter artifact availability, routing, or
the policy revision. Core process health remains a distinct host readiness
concern and cannot substitute for an artifact assignment.

The reusable `ModulePolicyRevisionTransition` and `ModulePolicyRevisionGate`
contract is the common consumer primitive for existing transactional module
events. It does not infer ordering from digest values: only a matching durable
predecessor applies, exact replays are idempotent, and divergent transitions
remain stale until an owner reconciliation supplies the correct predecessor.
`SeaOrmModulePolicyRevisionConsumer` is the durable adapter: it creates and
row-locks one `(tenant_id, consumer_key)` cursor under tenant RLS, applies the
gate, and commits only an `Applied` successor. Duplicate and stale deliveries
commit without advancing the cursor. Its `apply_in_transaction` entry point
also lets an owner append its state mutation, outbox event, and cursor advance
to one existing transaction; no consumer may acknowledge a transition before
the corresponding owner mutation is durable.
`ModuleEffectivePolicyTransitionPublisher` is the matching producer boundary:
it validates a real `sha256:` predecessor/successor pair and appends an
explicit `module.effective_policy_revision_changed` event to the owner
transaction. Existing security and distribution revisions remain separate
contracts and must not be routed through this publisher.

Resolved policy snapshots now also expose a tenant-scoped
`EffectivePolicyCacheIdentity`. It binds any future cache entry to both the
tenant and the exact content-addressed policy revision; a TTL or process-local
generation cannot make a stale decision current. The server carries this
identity with its effective-policy snapshot. Shared cache storage and durable
invalidation wiring remain open.

The current Phase 8 security slice adds `SeaOrmModuleArtifactSecurityService`.
It persists global `clear/quarantined/revoked` state keyed by immutable artifact
release identity, separates ordinary registry yanking from emergency
enforcement, and uses exact idempotency receipts plus revision CAS. Quarantine
can be cleared only through an authorized command; revocation is terminal. A
tenant's enablement row is never rewritten by these transitions. The read-only
security resolver contributes registry status and redacted security evidence to
`ModuleEffectivePolicy`. The host authorizer's time-bounded credential is
rechecked immediately before both transition and exact-replay commits, after
the platform slug lock and durable writes, so an expired credential rolls back
the complete transaction. Focused policy evidence now asserts the complete
execution distinction: quarantine and emergency revocation deny a still
tenant-enabled module, while ordinary registry yanking does not stop an
already-installed clear release.

The server constructs the compile-time `ModuleRegistry` exactly once during
runtime bootstrap and shares that static implementation registry with the
router, GraphQL, lifecycle, event-dispatch, and installer adapters. Marketplace
definitions and effective policy are resolved through owner services; no
request path rebuilds a registry from durable artifact state.

Phase 4 begins with the transport-neutral `ModuleBuildRequest` /
`ModuleBuildResult` protocol 8 in this owner crate. It carries immutable source,
dependency, toolchain, independently versioned SDK/template, WIT, resource-limit,
network-policy, validation, and
evidence facts, while `ModuleBuildWorker` is a remote-worker port that cannot
authorize in-process Cargo execution by `apps/server` or the sandbox runtime.
Terminal failures include bounded machine-readable diagnostic `(stage, code)`
facts with the owner-canonical stage for their failure code; they never inline runner output,
compiler paths, or human logs. Alloy, CLI, CI, and admin use those facts and
authorized evidence references instead of parsing worker output. Successful
results also carry one ordered `passed` outcome for every requested validation
profile; a `validation_failed` result must identify a requested profile with a
`failed` outcome.
`SeaOrmModuleBuildService` durably queues tenant/project-idempotent requests
under tenant RLS at revision `1` and emits `module.build.queued` through the
transactional outbox without invoking a worker inline. `claim_queued` performs
the one durable `queued -> running` revision-CAS transition, returns an opaque
owner claim, and replaces only an expired claim. The lease exceeds the maximum
admitted worker deadline, so a healthy worker cannot be replaced mid-build.
`record_result` accepts a terminal result only from that exact still-live claim,
clears it while advancing the revision, and replays only an identical terminal
result. `load_completed` exposes that same stored request/result pair only
under tenant RLS and revalidates it before a later owner staging operation may
consume it;
RLS, then emits `module.build.completed`; duplicate results must match their
stored digest. `rustok-module-build-transport` now maps the remote-worker port
onto the single current mTLS gRPC service with authenticated readiness, no
generation suffix, and no
in-process fallback. `claim_queued` and `dispatch_queued` provide the owner-side
outbox-consumer delivery path: they release tenant-scoped database state before
the RPC and accept the terminal result only through immutable owner validation
and its durable execution claim.
`rustok-module-build-worker` is now a separately deployable mTLS process. It
can invoke only a fixed image-owned non-symlink runner whose SHA-256 digest is
rehashed at construction, readiness, and immediately before spawning in a fixed
workdir with a cleared environment, request-derived timeout, and aggregate
streamed output cap. Production construction requires the bounded deployment-owned isolation
attestation; its schema rejects unknown fields, there is no public
attestation-free constructor, and execution reloads that file through the
readiness gate before accepting each request. Its current source is a
`cas://sha256:<hex>` archive from a
deployment-mounted read-only root. The worker uses the shared
`rustok-build-source` strict USTAR materializer; the former private parser was
removed rather than retained as a second path. It materializes under a
request-scoped directory without a CAS client. Digest, archive-safety, and
extraction-limit violations become terminal owner-validated build results;
only worker I/O faults remain retryable transport failures. The delivery host must consume
`module.build.queued` through an external broker
consumer group, call the worker through mTLS, and invoke only the owner delivery
method for queue/result state. `rustok-module-build-dispatcher` owns the
broker-neutral process-and-ack contract and an Iggy adapter for the dedicated
`module-build` topic. The adapter retains one real remote consumer-group cursor
and commits its offset only after owner-side result persistence. Broker topic
provisioning and deployment configuration remain operational prerequisites. The
separate dispatcher binary owns only the database owner adapter, Iggy client,
and mTLS build-worker client; it has no Cargo or CAS access and no server-local
polling or execution fallback. Worker evidence generation, scoped OCI
publication, and build-service signing are implemented; deployment supervisor
evidence and the independently authorized final governance decision remain
separate gates.
`rustok-modules-cli` now supplies the owner-local authoring entrypoints for
`module init`, `module validate`, `module test`, `module build`, `module
package`, `module publish`, and `module inspect`. Init
renders the independently versioned
canonical template, writes only create-new paths, uses pinned Cargo to generate
the lockfile under a bounded timeout, and removes only its newly created root
when initialization fails. Validate checks the source declaration, recorded
SDK/template/toolchain identities, native Component target, fail-closed policy,
and checksummed lock graph without accessing the server, database, worker,
sandbox, AI, Alloy, CAS, or publication credentials. Package uses the shared
deterministic bounded USTAR writer and returns the immutable source digest/CAS
identity; inspect uses the same project preflight or strict worker archive
parser without materialization. Test uses sanitized, bounded, offline Cargo to
produce the native WASI P2 Component, rehashes the regular output, then executes
it through the real neutral Wasmtime executor with a bounded scenario that binds
typed grants/limits, fixtures, input, and the expected output/error code. It is
local author feedback, not trusted build evidence. Validation and test
projections expose the scenario's domain-separated canonical digest; a completed
test additionally emits only a redacted `success` or `expected_error`
comparison result, without returning fixture payload. Build requires explicit
tenant, actor, project, trace, correlation, and idempotency identity and calls
only the shared owner control with a non-serializable
`PreparedModuleSourceArchive`, not a transport-supplied filesystem path.
The shared `ModuleAuthoringSourceArchiveBuilder` is the only host-materializer
path for a queued build: it writes the private deterministic archive with the
same fixed profile the owner uses for its later CAS scan, so the CLI and any
future Alloy materializer cannot diverge on archive limits.
Template initialization also delegates its data-only rendered files to the
shared `SourceTreeMaterializer`, eliminating CLI-local recursive filesystem
writes and giving reviewed host materializers the same path and resource policy
before source archive creation.
`SeaOrmModuleAuthoringBuildService` constructs
the immutable request with owner-selected build policy, while
`CasArchivePublisher` rehashes and strictly scans the private archive before an
atomic no-replace source-CAS commit. Queue persistence and its outbox fact remain
owned by `SeaOrmModuleBuildService`; remote dispatcher delivery remains outside
the CLI process. Publish constructs the current source-manifest metadata bundle
and calls only `ModuleAuthoringPublishControl`. The owner reloads the completed
tenant build, content-addresses the bundle, creates the deterministic governance
request, binds the build stage, and queues validation; approval, admission, and
final release creation remain outside the author CLI.
The shared source-archive crate passes its five focused deterministic
writer/strict reader/publisher unit tests. A filtered provider test for the expanded CLI
did not finish dependency compilation within either bounded 60-second attempt,
so the package/inspect adapter does not yet have Rust compile evidence. Its
static boundary guard, Rust 2024 formatting, metadata, and diff checks pass; no
full compile or test suite was run. The neutral local-scenario harness now
passes all three focused tests with the real `wasm-component` feature enabled.
The focused template scenario test and earlier five-command CLI provider test
did not finish compilation inside their bounded windows, so their direct Rust
compile evidence remains open. The first focused owner authoring-request attempt
also exceeded that window, but after the dependency cache completed both owner
request/policy tests passed. The expanded seven-command CLI provider test again
exceeded 60 seconds while compiling dependencies and was terminated without a
result.
The preflight now binds raw `Cargo.lock`
bytes to the immutable lock digest and rejects source-local Cargo config,
patch/replacement and path-dependency bypasses, non-allowlisted registries,
forbidden Git sources, and denied build-script/native-link declarations before
the fixed runner starts. It parses the resolved lock graph under bounded
package/dependency limits, requires registry checksums and pinned allowed-Git
revisions, and rejects credential-bearing sources. It is a boundary guard, not
a substitute for `cargo metadata --locked` evidence. The worker now executes
that command before the runner using a fixed image-owned Cargo binary and
deployment-owned pre-materialized cache with a cleared environment, forced
offline mode, a request-derived deadline, and aggregate output cap. It rejects
metadata that changes the resolved package/source graph, exposes a custom build
target or native link denied by policy, escapes the materialized workspace, or
does not close over the returned resolve nodes. Scoped dependency egress now
uses only a fixed image-owned materializer adapter that receives the exact
approved endpoints and fills a fresh job-local Cargo home in a separately
isolated OCI network sandbox. It must return a receipt bound to source, lock,
and endpoint list; the worker rejects cache symlinks and Cargo config before it
runs metadata offline. Missing configuration, receipt mismatch, or endpoint
denial remains fail-closed as `network_policy_denied`.

The source archive must contain a strict `module-artifact.json` declaration.
The worker validates it before any author code runs, rejects an author-supplied
component digest, and binds its module identity and executable contract to the
immutable request. The runner's successful result is now bound to the fixed
`output/component.wasm` artifact. The worker rehashes a regular non-symlink
file under a memory/disk-derived 64 MiB ceiling, validates that it is a
WebAssembly Component with the maintained parser, and compares its root
imports/exports with the result evidence before accepting the result. The
deployment-owned `wasm-tools` executable extracts WIT from that same payload;
the worker parses it and requires the request's package, world, version, and
complete import/export surface to match exactly, rejecting undeclared
capability imports. The worker now also rehashes and parses fixed CycloneDX SBOM and SLSA in-toto
provenance output files before accepting a successful result. Provenance must
bind the immutable source, lock, toolchain, WIT, and component digests plus
independently versioned SDK/template inputs through the RusToK
external-parameters envelope. `OciDistributionArtifactPublisher`
now accepts only a publication bundle bound to that successful immutable result,
publishes the descriptor-configured executable layer, and hands the exact SBOM
and provenance predicates to the shared Cosign publication boundary. That
boundary emits them as signed in-toto attestations for the exact subject. It
verifies every registry-returned manifest digest and returns only digest-pinned identities;
its deterministic write tags are never installation identity. The worker now
creates the final descriptor exactly once after Component/WIT inspection by
inserting the independently verified component digest into that source
declaration; runner-provided descriptor output is rejected. It collects only
fixed inspected output files, uses its
deployment-owned scoped registry destination, and attaches the receipt to the
terminal result. Owner persistence rejects a successful result without that
receipt. Signing and admission are enforced by the separate build-signature and
verification-worker policies described below.

The former server background `rustok-build` polling executor has been removed.
`rustok-build` remains only for reviewed static role-plan construction and
trusted build primitives. It cannot consume `module.build.queued`, implement
the module build-worker port, publish a role bundle, or own release state.

The current build result derives its toolchain and WIT digests from domain-separated
immutable request fields. The owner rejects a result that substitutes either
contract, in addition to checking its source, dependency lock, attempt, tenant,
resource bounds, and terminal outcome. `retryable` is true exactly when the
terminal result permits `retry_build`; no worker may label a retry as either
forbidden or required while reporting the opposite next action.

An optional reviewed Rhai predecessor is an immutable field of the canonical
platform build request. The owner copies that exact release reference into the
durable platform-build staging receipt, compares it on idempotent replay, and
projects it into final artifact lineage. Before staging and final publication,
the owner requires the predecessor to be the same module slug, semantically
older, active, published through the Alloy Rhai path, and admitted as a Rhai
runtime. The worker receives the immutable provenance fact but does not decide
marketplace ancestry.

OCI artifact media types are frozen in the owner crate for immutable descriptor
config, Rhai, WASM Component, sidecar, static-promotion payloads, and
test-evidence/release-lineage referrers, plus fixed CycloneDX/SLSA attestation
predicates. The distribution adapter rejects mismatched config media types, declared sizes, and raw config digests, then
accepts exactly one descriptor-selected executable layer. The scoped publication
adapter uploads a verified descriptor-configured payload. The isolated build
worker then signs the returned digest-pinned artifact and emits its verified
SBOM/provenance as fixed Cosign attestations through fixed Cosign/KMS
configuration, recording the resolved signature-manifest digest. The
independent verifier records the digest of actual verified evidence output.
Owner governance keeps the
component/payload digest distinct from that OCI manifest identity and requires
the matching author, build-service, platform-admission, and marketplace facts
before final publication.

The public OCI reader and publisher constructors now create the platform-owned
strict registry transport. It enforces HTTPS, verified TLS, no redirects, no
process/system proxy, connection/request deadlines, bounded retries, bounded
transfer and decompressed response size, identity-only response encoding, and
one request at a time. It holds that request permit through response streaming,
rejects cross-origin upload locations, and never forwards Basic credentials to
a different host. The transport owns only the digest/tag manifest and streaming
blob reads plus monolithic blob and manifest writes used by the control plane;
unsupported OCI workflows fail closed. `oci-distribution` remains only for its
OCI data model and registry-auth DTO. OCI identities are constrained to
registry host, repository, and digest rather than URLs; the build worker obtains
repository-bound credentials only after its credential-broker lease. The
registry adapter separately bounds complete descriptor/layer admission to five
minutes, streams the config only after its declared descriptor-size check, and
cancellation-safely deletes a partial staging file. Config and payload streams
reject received bytes beyond their OCI-declared size before extending memory or
disk staging, and reject a final size mismatch before descriptor parsing or
payload digest acceptance. The worker separately bounds its complete
publication window to 15 minutes, while the OCI adapter cancels a complete
artifact publication after ten minutes, leaving bounded time for
Cosign within that worker deadline.

Artifact Event bindings now declare up to 32 exact or terminal-wildcard topics
inside the admitted descriptor. The generic dispatcher matches only those
topics and requires the Event sandbox phase; a binding kind cannot be invoked
under another phase. `SeaOrmArtifactEventDeliveryQueue` now materializes one
tenant-scoped `(source event, installation, binding)` delivery state machine
without creating a second event journal: `sys_events` remains the source of
truth. It hashes the complete versioned source envelope, rejects conflicting
idempotency retries, leases one work item at a time, applies queue-owned
bounded exponential backoff, and retains terminal dead-letter evidence. Its
worker adapter reads the admitted descriptor and executes only the exact
immutable installation target through the shared sandbox port. A host still
decorates its durable `sys_events` outbox relay with the owner projector before
downstream publication, so an outbox record is not acknowledged until every
binding delivery has been materialized. Platform-global events have no tenant
artifact composition and are intentionally not projected. The same owner queue
now implements a `ModuleWorkScheduler` source/handler pair: it enumerates only
host-supplied tenants, claims one tenant-RLS delivery, and dispatches the
persisted binding against its exact immutable installation. Event and Schedule
adapters share explicit host handles for the sandbox-backed executor and tenant
enumerator; neither may construct a fallback runtime or issue an unscoped
tenant query. The neutral artifact subject now carries the exact owner-selected
installation ID, so a future dynamic capability router can resolve the correct
scope without treating release slug/version/digest as tenant identity. The
production server now supplies the active-tenant enumerator through the tenant
owner service. `ResolvingArtifactCapabilityBroker` now defines that dynamic
router contract: a host-owned resolver receives the exact subject/tenant
identity and must return only the eligible owner broker for the requested
capability. It has no default route. The host-owned admission command carries
the initial durable `SandboxPolicy`; the normal empty policy issues no grants.
It is tenant-bound for tenant installations and otherwise a platform default.
Admission rejects duplicate or undeclared grants. The owner resolver rechecks
the exact active installation, tenant lifecycle, policy revision, and descriptor
declarations before returning it; a missing row or revision mismatch denies
execution. The server composes the shared CAS-backed executor before worker
registration, with the Rhai `capability_call` bridge, Wasm component executor,
durable execution audit, and exact policy resolver. It registers structured
`platform.data` plus `platform.data.objects`: the latter accepts only logical
object names and explicit prefix/operation grants. Small reads and writes use
at most 44 KiB decoded base64; large writes use durable owner-owned upload
sessions with ordered 44 KiB chunks, final size/SHA-256 verification, expiry
reaping, and retention-GC hand-off before private-object publication. It never exposes
physical storage identity. The server registers `platform.secrets` through
`ModuleControlPlane::artifact_secret_handle_policy`; it repeats exact
installation, lifecycle, capability-revision, explicit-grant, and
derived-scope validation immediately before the logical binding read. MCP and
every other unregistered capability remain default-deny until their owner
deployment adapters are available.

`resolve_granted_artifact_capability` is the shared gate for every dynamic
owner route. It resolves the exact immutable installation, applies active
admission, tenant lifecycle, uninstall state, durable policy revision, and the
named explicit grant and current release security before a broker is constructed. The transaction-bound grant check likewise requires current release eligibility; a host execution lease separately proves continuity. The concrete
`SeaOrmArtifactDataCapabilityBrokerResolver`,
`SeaOrmArtifactDataObjectCapabilityBrokerResolver`,
`SeaOrmArtifactSecretCapabilityBrokerResolver`, and the facade-constructed
`ArtifactMcpCapabilityBrokerResolver` derive their scopes only from that exact
result. The sandbox host already enforces data operation/prefix, logical-secret,
object-data prefix/operation, logical-secret, and MCP server/tool grant
constraints before a route runs. The composed server executor registers
`platform.data`, `platform.data.objects`, `platform.secrets`, and
`platform.mcp`. The secret route returns only an owner-issued logical handle
and revision; it never resolves a value or discloses resolver identity. The MCP
route recognizes only the deployment-owned stable `rustok` alias, derives a
service identity from the exact admitted artifact subject, applies the MCP
owner access policy, and requires redacted durable audit before invoking the
owner-defined read-only registry tool surface. There is no endpoint,
credential, discovery, arbitrary network, or fallback broker. Artifact event
delivery is durable ingress into admitted bindings and is not modeled as an
outbound guest capability.

`ArtifactBindingExecutionContext` carries only bounded host-supplied actor and
trace identities through generic artifact dispatch, sandbox capability calls,
and durable execution audit. The descriptor and artifact payload cannot set
those values.

Schedule bindings now carry an immutable cron expression, timezone, misfire
policy, overlap policy, and deduplication policy. Admission accepts only a
bounded cron/timezone form and rejects schedule metadata on any other binding
kind. It now validates semantic six-field cron syntax and real IANA timezone
identities; a five-field minute expression is canonically evaluated with a
zero-second prefix. `module_artifact_schedule_deliveries` provides the
tenant-RLS durable slot projection with immutable schedule digest, per-slot
deduplication, lease, cancellation, retry, and dead-letter state, while
`module_artifact_schedule_cursors` preserves the materialized watermark across
restarts. `ArtifactScheduleMaterializer` is invoked by the shared
`ModuleWorkScheduler` adapter before it claims tenant work, so no artifact
timer loop or unscoped RLS query exists.

On first observation, or after an immutable schedule digest changes, the
materializer initializes its cursor at the host clock and does not replay an
old contract. `skip` ignores slots older than the configured grace interval;
`run_once` materializes one due slot and advances through the poll; `catch_up`
materializes at most the configured bounded batch and leaves its cursor at the
last selected slot for later polls. `forbid` advances the clock but drops new
slots while a pending/running slot exists for the same immutable binding;
`queue` and `allow` retain their distinct slots, with actual parallelism still
owned by scheduler deployment capacity. The durable uniqueness key always
prevents duplicate delivery of a physical slot; `none` means the descriptor
adds no guest/application idempotency condition beyond that transport safety.
The queue derives the digest from the admitted binding, cancels a slot whose
lifecycle or descriptor is no longer eligible, and executes only the exact
installation. The production server supplies the active-tenant source and the
shared CAS-backed sandbox executor before the registration starts.

HTTP bindings now carry a platform-owned literal relative path, method,
JSON-only request/response media types, bounded body/output sizes, a bounded
timeout, and an explicit no-streaming policy. Admission rejects HTTP metadata
on other binding kinds and duplicate `(method, path)` pairs. The generic
dispatcher matches only an admitted route and enforces JSON envelope sizes
before and after sandbox execution. `ArtifactRuntime` validates the declared
binding schemas and clamps the effective sandbox wall-clock limit to the
admitted HTTP timeout; an HTTP host must still own the external route prefix,
authenticate and authorize the binding permission, map transport responses, and
apply the binding's idempotency policy. `SeaOrmArtifactBindingIdempotencyStore`
owns durable request identity, replay output, and an expiring execution lease
for every externally routed binding. Its receipt binds one tenant-matched
`ModuleCommandContext`, so replay also requires the original actor, trace,
correlation, and UUID idempotency evidence. The server HTTP route is
`/api/artifacts/{installation_id}/{*path}`: it resolves only an exact active
installation, matches a literal admitted method/path pair, authorizes the
binding's declared dynamic RBAC key, accepts exactly JSON, and dispatches only
through the shared CAS sandbox executor. The platform command route is
`POST /api/artifacts/{installation_id}/commands/{binding_id}`: it selects only
an admitted Command binding by exact ID, applies the same installation, RBAC,
JSON, idempotency, and sandbox constraints, and does not create a dynamic
GraphQL field or artifact-owned router.

CAS admission is explicitly `stage -> durable CAS publish -> database
transaction plus outbox -> reconciler`. A publish preceding a failed database
commit is an orphan candidate, never a runtime installation; the reconciler
may remove it only after reference and retention-policy checks. The durable
snapshot policy fails closed when a digest has no rule: deletion requires an
explicit expired rule with no legal hold, rollback protection, or audit
retention. Runtime has no registry fallback; it reads and rehashes admitted CAS
bytes and returns `BlobNotFound` before sandbox execution when they are absent.

`SeaOrmArtifactInstallationStore` uses the existing `OutboxTransport` in the
same transaction as admission metadata, the selected dependency graph, and the
installation record. `EventEnvelope` carries an optional tenant identifier, so
platform-scoped admission emits without a synthetic tenant. No module-specific
second event journal is allowed.

Artifact admission accepts only an explicit `ArtifactAdmissionCommand`, never
an ambient timestamp or caller-owned installation identity. Its complete
scope-matched `ModuleCommandContext` is persisted with the actor, trace,
correlation, and idempotency evidence. The receipt partitions actor, scope
and idempotency key; its semantic request digest covers the immutable OCI
reference, scope, dependency lock, sandbox policy, and any exact dependency
review digest and platform version. Trace and correlation are audit evidence,
not semantic replay identity. The store reserves that identity before inserting installation
state and binds it before committing the outbox fact. Successful retries return
the same installation identity; a permission-registration retry reads the
stored immutable descriptor and durable registration state so it can replay
the owner request without consulting the registry. A reused
key with changed context or request evidence fails closed.

Permission registration and serving selection (source only): the installer
now sends empty declarations to the RBAC admission/projection port as well.
A successful zero-key registration is `registered`; legacy `not_required`
remains a no-grants serving baseline and is not a seal witness. Fresh
activation and direct-predecessor rollback re-read the target's durable
permission registration under the serving fence and compare the observed
status in the activation CAS. Pending or contradictory permission-bearing
targets are rejected. Migration `m20261201_000224_require_sealed_permission_registration` conservatively resets old
`registered` acknowledgements to `pending`; drain old writers and replay
the original immutable admission commands to re-register from their stored
descriptors. Existing active selections, grants, revisions and receipts are
not rewritten. The status is still an owner-port acknowledgement, not
independent proof of grant continuity. Actual stable grant carry and rollback
reconciliation remain unimplemented; no old grant rows are copied by this
change. Regression execution is pending.

Admitted artifact permissions are represented by immutable localized
label/description entries. The current installation path sends them through the
shared `ArtifactPermissionRegistrationPort` after its durable installation
commit and uses installation ID as idempotency identity. Its admission row
and result expose `not_required`, `pending`, or `registered` for that
projection; failure remains `pending` (or `not_required` for an empty
baseline) for a registry-free retry instead of turning the committed admission
into an error. The release-safety
cutover replaces that ambiguous admission/install coupling: release admission
atomically stores inert definitions keyed by exact
release/module/definition digest and creates no scope or grant; scoped install
projects the exact definitions idempotently under
`(scope, installation, release)`, and enablement resolves separate scope-owned
role/actor grants against the active serving generation. Rollback, disable,
remove, uninstall, retention, and collection preserve definition/grant/audit
references under their exact holds. This path can only register RBAC
vocabulary; role and actor grants are absent by contract.
The target permission preview compares predecessor/candidate stable identities,
exact canonical authorization fingerprints, and affected roles. A grant may
carry only when identity and every authorization-relevant
scope/key/resource/action/binding constraint has the same fingerprint and an
RBAC-owner continuity receipt authorizes it; localized display text is excluded
or governed separately. The receipt and every carry/rollback commit bind the
current monotonic scope grant/role-membership epoch under the RBAC owner fence.
Any fingerprint change requires explicit approval, removed grants become
dormant, and rollback selects predecessor definitions then evaluates current
grants without restoring a revoked grant or membership. Admission and install
never assign access implicitly.
The durable RBAC catalog adapter now has an explicit tenant-role assignment
service and exact installation-scoped authorizer. The server admin transport
requires `modules:manage` and derives tenant/actor identity from trusted
request context. Artifact HTTP route composition remains pending; installation
never creates an automatic role or actor grant.

Dependency resolution now uses `pubgrub` behind the transport-neutral
`ModuleResolutionProvider`. The adapter first collects a bounded immutable
candidate snapshot, requires the exact deployment platform version and
descriptor compatibility range, then filters by trust, active/yanked/revoked
status, scope, module/provider kind, and runtime ABI before PubGrub runs.
Malformed request or provider facts fail closed, while a malformed release
candidate is skipped with a stable diagnostic so one corrupt historical
release cannot make every otherwise-valid solve fail. Only selected exact
versions and payload/manifest digests enter the lock graph. Every
`InstalledModuleArtifact` now persists that graph with its revision and digest
in the same installation transaction, and runtime execution rejects a missing
or tampered declared dependency. Persisted solver input snapshots and stable
derivation explanations remain owner-service work.

The shared transactional outbox is the required event boundary for committed
admission. It records `module.artifact.admitted` in the same transaction as the
installation and admission metadata; platform-scoped events use the canonical
absence of a tenant identifier.

### M2 - Introduce the Facade

- Expose explicit catalog, release, publication, installation, lifecycle,
  composition, effective-policy, build, promotion, and static-distribution
  subservices.
- Define narrow infrastructure ports for database transactions, OCI, trust
  verification, build scheduling, events, audit, clock, and IDs.
- Keep atomic boundaries inside owner operations.
- Introduce the durable artifact-aware module definition catalog and generate
  static definitions from the compiled implementation registry.
- Move dependency/effective-policy/lifecycle decisions off Rust trait objects.
- Introduce the runtime binding registry/dispatcher for static and sandboxed
  implementations.

Current infrastructure slice: the owner now exposes
`ControlPlaneInfrastructure` with narrow clock and UUID ports.
`ModuleControlPlane` carries that context into its installation, build, release,
publication, binding-idempotency, event-projection, and schedule-delivery
services, while `ModuleInstaller` accepts the same context for deterministic
installation and verification identities. Admission persistence uses one
injected time for its command reservation, sandbox policy, and admission
evidence; installation lifecycle operations use injected operation/outbox
identities; build submission/completion uses injected outbox identities; and
governance uses the context for aggregate, evidence, stage, claim, event, and
validation-lease identities. Durable binding claims now derive operation and
lease identities from that context. Event and schedule queues derive delivery
and scheduler work-lease identities from it, and schedule materialization uses
the injected owner time. Object-data upload sessions, private object/chunk keys,
GC candidates, export aggregates, and export/purge outbox events now use the
same context; the facade exposes the object capability resolver, export, purge,
and retention-GC owner services. Transactional database-expression timestamps
intentionally remain storage-owned. Secret-binding mutation receipts and outbox
events, generated lifecycle correlations, durable/in-memory CAS stages, and OCI
temporary staging paths also use the context. The server obtains its runtime CAS from the same
operation-scoped facade as capability, installation, and policy services. A
crate-wide production-source audit now leaves direct system clock and random
UUID access only in the default infrastructure adapters; tests may create their
own fixtures. Registry, CAS, trust, OCI publication, composition-build enqueue,
and isolated-build worker ports already exist. The caller-supplied SeaORM
connection plus owner-opened transaction is the storage adapter;
`rustok-outbox::TransactionalEventWriter` is injected through the infrastructure
context; and redacted runtime `ExecutionObserver` plus transactional owner audit
rows/outbox facts are the audit boundaries. Domain operations no longer
construct `OutboxTransport`, publish outside their transaction, or write a
second audit journal. The M2 infrastructure-port slice is complete.
On 2026-07-20 the permitted `rustfmt --edition 2024`, `git diff --check`, and
`cargo metadata --no-deps` structural checks passed; compile and test suites
were intentionally not run.

### M3 - Complete Server Ownership Cutover

- The server no longer exposes its unused database-truncation helper. That
  helper directly deleted owner-owned tenant-module rows, so the target runtime
  boundary removes it instead of preserving a privileged reset backdoor.
  The static write-path guard now detects direct SeaORM `Entity` mutation
  methods in addition to raw SQL and protected `ActiveModel` construction.
- Transactional module events now use the facade infrastructure for their
  identity, correlation identity, timestamp, tenant scope, and available actor
  identity. The former direct constructor calls confused the event identity
  with the tenant field and the tenant identity with the actor field. A static
  guard now reserves root-envelope construction to the infrastructure adapter.
- `ModuleControlPlane::promotion` is the sole production composition root for
  the current static-promotion request and approval owner. It admits only an
  active platform-built release, revalidates the completed build request/result
  and publication receipt under tenant RLS, and pins the exact source and
  dependency-lock digests. Approval requires ownership, dependency-audit, test,
  and static-review evidence with revision CAS, durable exact-replay
  idempotency, and a distinct host authorization decision. Request and approval
  authorization are separate fail-closed port methods, and the owner rejects an
  approval from the persisted requester. `ModuleControlPlane::static_distribution`
  is now the sole production composition root for complete approved-promotion
  selections. It revalidates every pinned release/build pair, pins platform
  source, toolchain and target identities, creates an immutable
  build-lineage-linked build intent under a separate CAS head, and records exact-replay idempotency
  plus outbox evidence. `ModuleControlPlane::static_distribution_worker` is the
  separate worker composition root for atomic claim/reclaim, bounded leases,
  heartbeats, immutable attempts, and terminal completion evidence. Expired
  claims are closed before reuse and completion replay requires the identical
  command digest. None of these services can compile, mutate active composition,
  activate a release, or load native code.
- The owner now runs platform composition snapshot/bootstrap/revision-CAS,
  receipt admission/completion, and atomic build-request creation. The server
  performs full typed-manifest, deployment-selection, and registry validation,
  supplies the build-record adapter, and publishes the build notification only
  after the owner transaction commits. The platform-state digest is the
  canonical composition snapshot identity; the build record stores the distinct
  immutable execution-request identity that also binds that composition digest,
  deployment profile, and execution plan.
- Move registry governance, publication stages, releases, ownership, holds,
  approvals, rejection, yanking, and event taxonomy.
  `registry_publication_evidence` is the authority-separated immutable ledger
  for release evidence, and the final owner publication transaction enforces
  the required authority facts. Both platform-build and external-prebuilt
  staging are owner-owned, durable, and exposed through authenticated server
  adapters. Alloy-authored staging is also owner-owned and binds the exact
  uploaded workspace checksum to the reviewed Alloy source digest, fixed
  production-sandbox smoke execution and canonical scenario digest, shared runtime ABI, and effective
  capability-free policy digest. Its owner-evidence security stage also
  requires the current author signature and exact platform admission. The
  independent registry validation worker treats artifact contents as untrusted:
  it verifies the claimed storage facts, selects validation by immutable origin,
  bounds normal publish bundles at 2 MiB and Alloy workspaces at 1 MiB before
  parsing, and emits content-free diagnostics, so raw artifact/request strings
  do not enter governance events through this validation path. Rendering and AI
  prompt boundaries remain separate unfinished
  work alongside OCI policy enforcement.
- Move remaining effective-policy composition.
- Own static module-settings schema validation and normalization behind the
  neutral `ModuleSettingSpec` contract. The server resolves its typed manifest
  schema only, then passes that schema and the requested JSON object to the
  owner before lifecycle persistence. Static normalized persistence and dynamic
  artifact settings persistence are now explicit separate entrypoints; the
  latter locks and resolves one active admitted installation, uses its exact
  descriptor selector, and cannot accept a host-supplied schema. Dynamic
  values persist only under `(tenant_id, data_owner_id, settings_instance_id)`;
  compatible activation inherits those opaque identities from its direct
  predecessor only with matching registry/repository continuity and immutable
  settings schema. Static manifest settings remain in `tenant_modules`.
- Own static `rustok-module.toml` metadata validation through the neutral
  `StaticModulePackageContract`; the host parses files and maps stable errors,
  while the owner validates package identity, SemVer dependencies/conflicts,
  admin surfaces, settings schemas, and crate-local runtime binding
  normalization.
- Own static catalog metadata through `StaticModuleCatalogContract`, including
  ownership/trust, admin-surface conflicts, description length, and allowed
  HTTP(S) marketplace asset URLs. Resolve the canonical static UI
  classification from host-parsed surface flags and evaluate platform-version
  compatibility in the same owner boundary. Validate and normalize static UI
  i18n metadata and HTTP provider exclusivity there before host filesystem
  adapters inspect bundle paths or qualify crate-local symbols.
- Own resolved static catalog topology through `StaticModuleTopologyContract`.
  The host applies TOML/package overlays and supplies only neutral defaults,
  dependency/conflict/version facts, and its parsed platform version; the owner
  validates default enablement, direct dependencies, conflicts, dependency
  ranges, and platform compatibility. The owner validates host-decoded
  deployment build-surface semantics (standalone requirements, URL syntax, and
  storefront identity uniqueness); filesystem checks stay in the server host.
- The owner also invokes the canonical shared manifest-versus-registry
  comparison contract. The server supplies neutral facts extracted from its
  compile-time `ModuleRegistry`; it does not reimplement comparison semantics.
- Migrate server callers, then delete replaced services and duplicate errors.
- The marketplace registry adapter maps the complete stable
  `ModuleGovernanceError` contract at the HTTP boundary instead of translating
  owner failures into its server-local governance taxonomy. Its host-only
  authorization and storage-adapter failures remain transport concerns.
- `ModulePublishRequestCreateCommand` owns publish-request slug, semantic
  version, locale, metadata, and UI-package validation, then derives the
  durable warning set itself. The HTTP adapter supplies transport decoding and
  authenticated authority only; it cannot persist caller-selected warnings.
- Add a static guardrail preventing direct writes outside this crate. The
  repository verifier `verify-module-control-plane-write-path.mjs` rejects
  direct composition, lifecycle, artifact installation, build-request, and
  registry governance aggregate writes from server, installer persistence,
  worker, and transport production sources. It also covers artifact-data tables,
  requires matching owner write implementations, and rejects direct construction
  of extracted owner SeaORM services outside `rustok-modules`; production roots
  must use `ModuleControlPlane` with no worker or transport carve-outs.

### M4 - Complete Artifact Admission

- Extend descriptor compatibility, dependency, schema/migration, and UI surface
  references.
- Persist verification evidence, policy revision, capability grant revision,
  rollback pointers, status, and optimistic revision. The installation schema
  records both a nullable self-referencing predecessor pointer and an explicit
  capability-grant revision selected by the owner, independently of the
  artifact declaration and capability policy. Admission leaves the pointer
  unset. The owner activation operation serializes `(scope, slug)`, freezes the
  sole active non-uninstalled predecessor at its then-serving revision, makes
  it inactive, writes the candidate pointer, and makes the candidate active in
  one transaction. Its durable operation receipt makes exact retries replayable
  and its outbox fact is `module.artifact.activated`; ambiguous serving state is
  rejected. The later rollback command advances the predecessor atomically with
  its lifecycle transition. A separate rollback-operations record supplies
  durable actor/reason audit and a unique idempotency key; it does not duplicate
  mutable lifecycle state. Its immutable command fingerprint also records the
  selected capability-grant revision and migration rollback mode, together with
  the committed source/target revisions, so an exact retry replays after the
  source admission changes. Historical rows without that complete fingerprint
  fail closed rather than guessing a result.
- Enforce signature, signer, SBOM, provenance, compatibility, dependency, and
  capability admission before activation.
- Use Cosign/Sigstore for digest-bound OCI signature and transparency-bundle
  verification; require SLSA in-toto provenance and CycloneDX JSON SBOM for
  compiled artifact classes. The owner policy records exact trusted authority,
  issuer/root, builder/source, SBOM, trust-policy, and capability-policy
  decisions rather than exposing verifier-library types.
- Keep tool execution outside the server and module runtime: `rustok-modules`
  owns a typed fail-closed `TrustVerifier` port, while an isolated verification
  worker owns Cosign, trust-root access, SLSA parsing, and CycloneDX validation.
  `ModuleInstaller` requires that port and selected policy revisions at
  construction, verifies before CAS publication, and persists the redacted
  decision/evidence references in the atomic admission transaction. The
  `rustok-verification-transport` crate provides the tonic gRPC client/server
  adapter; worker or transport failures reject admission without a fallback.
- Resolve and persist exact dependency graphs with a maintained solver adapter.
  The pure PubGrub adapter and persistent graph validation are implemented.
  Creation, candidate filtering and persisted installation decoding now reject
  malformed release identities, non-persistable graph revisions, and root
  re-entry through transitive dependencies. Graph hash validity is not catalog
  authorization.
- The owner now provides the canonical dependency review and installer
  factory. Preview solves against a scoped database snapshot. The admission
  transaction locks the active composition and the root/selected slugs in
  deterministic order, rejects native collisions and non-current release
  eligibility, re-solves the reviewed graph and checks its digest against
  composition, installation, selection, tenant lifecycle, registry, security,
  policy and immutable graph witnesses. It checks the selected dependencies'
  own frozen transitive graphs rather than silently rewiring them. A missing
  review cannot authorize a new dependency-bearing write; old committed
  receipts without review can still replay exactly for permission repair.
  New verified admission rejects an incompatible platform version, blank
  signer or zero trust/policy/grant revision. The private byte-publication
  helper is no longer an external admission API.
- The published marketplace selection is now owner-derived. The host passes
  an exact slug/version, scope and its policy revisions; the owner resolves the
  active immutable published artifact contract and the corresponding
  platform-admission receipt (not a mutable tag, registry ID used as a host,
  client descriptor or a newer unrelated admission). The review includes the
  actual OCI location, exact descriptor, media type, catalog and security
  authority and the frozen dependency graph. Listed roots need a review even
  with an empty graph; new dependency selection also verifies the published
  contract of each listed dependency. A new write revalidates after acquiring
  the owner fences, while a terminal receipt still replays exactly.
  Registry execution and security projections distinguish the uploaded source
  checksum from the admitted runtime payload digest for platform builds.
  This does not authorize any caller-selected registry, automatic capability
  grants, native reserved slug, or unlisted marketplace fallback.
  Published admission follow-up (2026-12-25, base `9d20c40a`): 83
  targeted installation, dependency, solver, security, registry publication,
  governance action, marketplace projection and authority tests passed.
  Four PostgreSQL-only tests were ignored without a disposable database
  fixture. The new SQLite installation regression uses the real owner
  transaction with isolated already-published read-side facts and fixture
  verifier/CAS/RBAC ports; the publication regression separately executes the
  governance writer. Both prove source-versus-runtime checksum separation,
  exact persisted OCI selection, mandatory dependency-free review, stale
  review denial after yank/unyank and committed receipt replay. Three
  control-plane source guards and the strict rustok-modules all-target
  remediation gate passed. Manual caller/diff inspection was used because
  no usable codegraph index was available. No mounted server, real OCI fetch,
  live verifier or PostgreSQL execution was claimed.
- The authenticated tenant initial-admission REST entry now composes the
  published owner review, exact deployment tenant/release capability policy,
  registry ID/host allowlist, reserved first-party native root/dependency
  denial, strict HTTPS OCI reads, isolated mTLS verifier, durable CAS and
  real RBAC registrar. The confirmation digest is the semantic owner command
  fingerprint; users cannot supply network egress, scope, graph or grants.
  A request-bound authorizer runs inside the admission transaction: identity
  before composition/slug, role/policy afterward, deadline before commit.
  Exact scoped receipt lookup and permission repair can proceed without a
  live catalog, storage or verifier; no fresh admission can use receipt
  recovery to bypass review. Host-only platform preview/confirm now derives
  a platform command from deployment-owned host-manage authority, requires
  explicit platform release approval, and checks exact actor, scope and
  request authority at each owner transaction boundary. It shares the
  tenant pipeline, CAS, verifier, registrar and I/O limit; no browser receives
  a host credential and no activation follows admission. The host-only
  governed lifecycle now has scope-bound inventory, activation, rollback,
  finalization, deactivation and inactive uninstall; exact platform serving
  policy separately approves global selection. Cross-tenant reads fail closed
  under incomplete RLS and retained disable intents cannot be lost by a
  replacement. All applicable composed executor pools must provide current
  candidate/predecessor smoke; a runtime/ABI change requires maintenance.
  Private credential access and mounted platform-specific verification
  remain separate production milestones. Scoped verification passed 55
  installation-owner tests, 13 runtime cases, three transition preflight
  cases and four PostgreSQL 17.12 cases including dual-replica scope,
  withdrawal, incomplete RLS visibility and overlapping claim fencing.
  The multi-pool governed case uses an injected smoke probe and real owner
  checkpoints/receipts; it does not establish mounted executor/fleet behavior.
  See the
  [server README](../../../../apps/server/docs/README.md#tenant-initial-artifact-admission-2026-12-25)
  and [consolidation plan §3.2](../../../../docs/modules/module-control-plane-consolidation-plan.md#32-dependency-resolution-and-lock-graph).
  Tenant admission follow-up (2026-12-25, owner base `18cf560b`):
  84 targeted owner installation, dependency, solver, security, publication,
  governance and registry authority tests passed (four PostgreSQL-only tests
  ignored without a disposable database). The new SQLite authorizer regression
  proves a late authority denial rolls back installation, receipt and outbox;
  a fresh authorized confirmation and exact receipt recovery preserve the
  original installation identity, and a wrong actor-bound selection/digest
  or denied replay cannot recover it. On server base `495d7b8c`, 18 distinct
  focused no-default-feature tests passed: seven initial-admission tests,
  ten additional artifact-security tests and one Flex selected-donor
  regression. These cover the mounted REST and OpenAPI authorization
  boundaries, explicit deployment approval/confirmation and existing security
  behavior. Three focused source guards and the mandatory AGENTS remediation
  gate (strict all-target Clippy for Modules and Server) passed on
  `495d7b8c` and refreshed base `cc4c9b78`. No full workspace test suite was run.
  The host Admin Marketplace workspaces now use the same browser-safe
  admission DTOs from `rustok-api`. Both display exact root/dependency
  identities and policy revisions, explicit grant names and the owner
  confirmation digest. A scope-bound confirmation UUID survives manual
  retries within a mounted workspace; a lost response or pending permission
  registration does not prove rollback or activation. Native platform candidate
  controls remain separate. The Next gateway allows only the two fixed REST
  operations with bounded JSON and current direct session/tenant authority;
  Leptos uses the native SSR/hydrate adapter and explicit bearer CSR REST
  transport. No persistent browser replay journal or automatic retry is added.
  Focused Admin verification (base `c36f47bf`, refreshed `ca1738ce`):
  18 Next tests passed (gateway and existing module API, mounted JSDOM
  review/retry/session fence), Next typecheck and changed-file lint using the
  existing Next rules applied to host source, three source guards, i18n
  parity/contract and host FFA guard passed. Leptos no-default SSR, CSR and
  hydrate (the latter two on wasm32) compile checks passed. One
  `rustok-api` admission wire test and the three exact Leptos
  framework-neutral model unit tests passed (model tests executed directly
  against the repository-built API and dependency libraries to avoid
  code-generating the full Admin test binary). The mandatory AGENTS gate
  passed for `rustok-admin`, `rustok-api`, `rustok-modules` and
  `rustok-server` on refreshed base `2b4f691a`, using one Cargo job to
  avoid the runner's memory limit. Full workspace tests were not run. No
  live authenticated OCI admission was performed.
  Live OCI, verifier, storage, authenticated mounted operation and multi-replica
  PostgreSQL proof remain open.
  Do not mark M4 complete on the owner-only adapter. Activation and both
  rollback entrypoints now hold the active composition and the target's
  complete sorted slug fence set, then revalidate the immutable dependency
  graph before changing serving selection. The rollback predecessor pointer
  is rechecked after its graph fences are locked. Exact terminal replay stays
  independent of mutable facts. The owner checks current security and the
  persisted admission-policy revisions, manifest/payload/ABI/compatibility
  and exact transitive closure without selecting another version. It rejects
  replacement or tenant shadowing that would invalidate an active dependent's
  lock, including platform dependents and legacy tenant fallbacks; unaffected
  enabled tenant-local exact providers are retained. Ordinary yanking does
  not revoke an already-admitted serving release.
  Authenticated serving selection now composes the shared direct-session
  operator authority and the immutable deployment tenant/release policy.
  Root and locked dependencies must match the current exact deployment
  approval, both evidence policy revisions, grant revision, actual persisted
  sandbox grants and limits before new activation/rollback; lack of policy
  cannot authorize a new selection. Operator identity precedes graph locks,
  current RBAC follows them, deadline is checked before commit. Exact
  activation and rollback replay check current direct authority without
  consulting stale serving/current policy facts. Governed staging obtains
  the same operator authorization and preflights current policy before
  external readiness; final selection rechecks it through the owner fence.
  The governed replay path checks its recorded actor/install/revision/key
  and checkpoint before composing mutable readiness. The retained checkpoint
  owns the original observation window; later retry cannot alter that window.
  Durable original observation-duration request identity and terminal
  checkpoint receipt projection remain a separate refinement.
  A bounded tenant-visible installation inventory reports exact owner admission
  status, permission registration and revision; neither that projection nor
  an activation receipt is node-observed serving readiness. Both Admins
  review the exact candidate and audit reason/window, share the workspace
  write gate and keep the same activation command key after uncertain failure.
  Focused verification (2026-12-25, base `1c8f5889a1`): the two new
  SQLite owner scenarios passed (root/closure policy denial, tenant isolation,
  revoked operator and late deadline, exact receipt replay, retained rollback
  approval). Eight targeted predecessor, admission and governed-preflight
  regressions also passed. Both Marketplace workspaces compile; the Next.js
  transport and mounted-panel tests passed 21 cases and the Leptos review
  model passed its focused regression. CSR and hydration check succeeded.
  The complete scoped remediation gate passed on the FBA-updated base
  `c344602936` (with later independent Doctor/SDK documentation changes):
  strict all-target Clippy for Admin, API, Modules, Server and Settings.
  Two focused Settings JSON regressions also passed after mechanical
  lint compatibility corrections to the concurrent Settings change.
  These are local checks, not mounted runtime readiness or PostgreSQL proof.
  Tenant intent, deactivation and inactive uninstall now bind the same
  direct-session operator and current RBAC/deadline through the owner
  transaction, including exact receipt recovery. Tenant lifecycle replay
  additionally binds the original actor. Fresh first intent writes consume
  synthetic expected revision one by writing revision two; existing rows and
  receipts are preserved. All newly effective providers and fresh enables of
  effective providers require current exact root and closure approval, using
  the serving tenant's effective sandbox policy (including an override), not
  just the platform base policy. Withdrawal without a newly exposed provider
  and inactive uninstall need no deployment approval. The original server policy default-denies platform fallback; explicit exact
  tenant/release opt-in now permits it without granting platform-scope
  installation authority. Active inherited Optional rows are distinct
  tenant-intent-only projections. Both Admins share reviewed operations,
  exact intent/installation CAS and same-command retry. Native Leptos
  rollback/finalize paths that bypassed host admission were removed.
  Finalization now locks current operator authority through hold release,
  receipt and deadline checks. Cross-replica deployment policy agreement,
  mounted recovery, broader
  native/co-requisite policy and wider PostgreSQL races remain open.
  Focused verification (2026-12-25, base `73d5d26e2b`): the new
  SQLite owner regression passed root/closure approval denial, stale
  tenant sandbox override, current operator and late-deadline denial,
  exact receipt replay, foreign actor and stale first-CAS denial, safe
  withdrawal and inactive removal. Six existing SQLite installation,
  activation, rollback and fallback regressions passed on the same
  final test binary. The ignored
  `postgres_selection_generation_is_rechecked_after_lock_wait` scenario
  ran against an isolated PostgreSQL 17.12 instance and passed: the
  waiting transaction rejected stale selection generation after another
  connection committed. This is lock-wait evidence, not mounted-host
  or fleet-wide admission/rollout proof. The mandatory remediation gate
  passed for rustok-modules and rustok-server (strict all-target Clippy)
  after refreshing to base `aaa1e4c6cd`; subsequent unrelated manifest-test
  formatting was unchanged semantically. Manual caller/diff inspection
  was used because no usable CodeGraph/GitNexus index was available.
  No full workspace tests ran.
  Operator parity and replica verification (2026-12-25, base
  `75bea0796f`, later independent xtask/test metadata changes at
  `e93f395b02`): both Admin inventories expose scoped tenant intent,
  activation, withdrawal, inactive removal and exact predecessor rollback.
  The clients review current intent/installation CAS and never publish or
  confirm against an obsolete inventory/transition observation. Inherited
  platform rows expose tenant intent only. Finalization is an explicit
  operator decision to close the rollback window, not automatic node
  observation. The current authority regression and ten focused SQLite
  admission, selection, governance, native staging/lease and replay
  regressions passed, together with three targeted transition-service
  finalization integration cases (atomic hold release, replay, expiry and denial).
  Twenty-five focused Next.js transport and mounted
  tests and two framework-neutral Leptos review tests passed; CSR/hydration
  checks were green. PostgreSQL 17.12 (disposable UTF-8 fixture): the new
  `postgres_artifact_replica_review_confirmation_replay_and_rollback`
  scenario passed on separate owner connection pools, with real migrations:
  exact review on A, concurrent confirm on A/B, one admission/receipt/event
  without selection, same-key receipt replay, explicit selection/upgrade,
  rejected stale approval and exact predecessor rollback/replay. Ten
  additional targeted PostgreSQL owner scenarios passed: concurrent static
  distribution admission, bootstrap and rollout request replay, rollout
  heartbeat expiry, native drain maintenance-decision matrix, readiness
  fencing, post-hook recovery denial, RLS-filtered absence, scoped admission
  RLS and selection generation revalidation. These prove database/owner
  behavior with fixture registry/verifier/placement authority, not live
  production OCI, physical traffic cutover or mounted stock recovery. The Content server/CLI preparation-plan dependency boundaries also passed.
  Stock acceptance still needs the exact linked server/CLI/controller artifacts,
  test mTLS identities and disposable PostgreSQL rehearsal; no production
  host or cross-replica configuration was changed.
  The mandatory remediation gate passed strict all-target Clippy for Admin,
  API, Modules and Server on the FBA-updated base `75bea0796f` with reviewed
  independent upstream additions through `47405e71b3`. The subsequent
  `6e52a32dd2` runtime/installer layout hardening changes instance placement
  and interrupted markers, not the reviewed artifact operator/owner
  transport or tenant policy contract; no edited paths overlapped.
  Manual source/caller/diff inspection was used (no usable graph index).
  No full workspace test suite ran.

  Expanded scoped verification (2026-12-25, base `ccb5204c17`):
  all 755 owner library cases (688 ordinary and 67 PostgreSQL-only) and
  all 190 cases across the 31 Modules integration targets passed, including
  the normally ignored four PostgreSQL integration cases and the HTTPS OCI
  round-trip. The initial broad pass exposed stale test fixtures for the
  registry artifact relation, uninstall receipt exclusion, published physical
  object identity, SQLite platform-state dependency and runtime-fingerprint
  framing; these were corrected without weakening the production fences.
  The affected tests passed on targeted reruns. The PostgreSQL tests ran on
  a disposable UTF-8 PostgreSQL 17.12 cluster. The real OCI test used a
  disposable loopback Distribution 2.8.3 registry, a test CA, strict TLS
  verification, anonymous fixture-only publication, digest-pinned independent
  readback and exact executable bytes. This is not proof of an authenticated
  production registry, KMS/Cosign or initial artifact admission. Next Admin
  passed 88 module tests and type checking; nine Leptos framework-neutral
  tests and 38 source-contract guards passed, including refreshed preview
  revision and native settings projection guards. Fourteen architecture and
  worker source guards and the exact Content dependency preparation plan
  passed. The mandatory remediation gate passed strict all-target Clippy for
  `rustok-admin` and `rustok-modules`; subsequent independent installer
  status and browser-profile changes through `9a23b4d119` did not overlap
  the tested files or change their owner contracts. This verification was
  scoped to Modules and its operator surfaces; the full workspace and stock
  managed deployment were not run.

  Physical stock activation follow-up (2026-12-25 UTC, runtime source
  `81ed39c98581f55a7a48223fae49efc4b59b1676`): locally linked, unoptimized
  Content server and Content CLI passed the canonical independent composition
  probes against `modules.content.toml`, with all 30 exact modules and
  composition hash `7db62a5eb25c03432c32c2770c576fb6e6024f85b0539c198ddb2afb1c527b5d`.
  Both opt-in PostgreSQL 17.12 stock scenarios of
  `postgres_native_drain_requires_an_exact_maintenance_decision` passed on a
  disposable UTF-8 cluster, with the real CLI, mTLS controller and live
  successor. The first exposed a stale fixture comparison: renewal returns
  the later database-clock settlement sample, while activation inspection
  returns the durable issue time. The corrected test compares the exact
  persisted lease, executor and observation digest, requires bounded live
  windows and permits only the monotonic issue-sample difference. No runtime
  code or activation fence changed. The successful CLI test verifies stale
  generation denial, exact activation replay, converged rollout and active
  release, transactional events and preserved existing data. The second
  run used the actual agent subprocess supervisor and passed stock
  `update-launch`, `update-workers`, `update-traffic`, `update-ingress`,
  `update-serving` and `update-activate`, including denied pre-approval
  ingress and an observed new serving generation on the same PID/port.
  The nested `stock_paused_successor_subprocess` passed independently within
  that run. These are real locally mounted process/transport/owner proofs,
  not signed release-build, production placement or network evidence. They
  use fixture predecessor-stop, schema and Recovery evidence. Real predecessor
  exit, two-artifact version migration, actual backup/restore and Recovery
  cutover, production registry credentials and release signing remain open.

  Compatible two-artifact Core rehearsal (2026-12-26 UTC): independently
  built predecessor `3ce867fb48ed471cc633c4b98ac87b164121cdec` and successor
  `5041c7c8359f02ce1aa083731b3187aa75fecdb0` as local debug executables.
  The canonical 13-owner Core browser-smoke membership was retained with
  the fixture's Linux target and release manifest profile, without embedded
  clients. The real CLI and both server composition probes agreed on
  `169589906118369553dcd3aa877913d29cf2e943a2a697601ca3e64ca66f5865`;
  predecessor and successor executable SHA-256 values were
  `8ba2b2c1567b049f1889c015380a307d61e87352a0fcdb2890bfafe601c378a2`
  and `53c86aac29451c87215965be67df68b59418d253196d357e3f5152baa6751405`.
  On disposable PostgreSQL 17.12, distinct mTLS peers, real `pg_dump` and
  `pg_restore`, the compatible update rehearsed a backup on an isolated
  database, proved actual predecessor exit, and activated the successor
  with the same live data. The managed Recovery then rehearsed a fresh
  post-update backup on another isolated database, stopped the precise
  active PID, and recorded its authenticated exit. Separate signed
  Recovery launch, paused retained PID, one-use worker grant, real loopback
  TLS SMTP readiness, temporary traffic and ingress, and independent
  signed cutover preflight succeeded with the actual controller and agent
  executable. Wrong-artifact, cross-channel and stale/degraded decisions
  were refused. The retained process read real persisted accounts; the
  normal compatible restart also performed a new write with the original
  database journal and owner heads unchanged. The second full run severed
  the controller relay: ingress withdrew before expiry, the retained PID
  exited, and the local launch fence remained. The initial controller-loss
  fixture incorrectly expected that fence to disappear before its planned
  normal restart; corrected expectations now require retention and forbid
  bypassing it. Both full scenarios passed on the corrected test, including
  the real drain and paused-successor subprocess checks in each run. No
  runtime safety fence changed. This supersedes the earlier fixture-only
  predecessor/backup evidence for compatible Core. Different migration
  inventories, a permanent owner-authorized Recovery serving/activation
  transition, real multi-node placement, production signing and registry
  credentials were separate open acceptance boundaries at that point.
  The later Core evidence above covers compatible sustained Recovery and
  local negative incompatible-inventory refusal, not fleet deployment or
  data restoration/reconciliation across incompatible inventories.

  Tenant lifecycle and removal now share the exact lock graph reverse
  dependency check. Deactivation checks the prospective active selection
  transactionally, and uninstall retains the active rollback-predecessor
  fence without confusing inactive and current installations of a slug.
  Tenant enable/disable and deactivation acquire the union of the immutable
  tenant/platform candidate graph fences before the intent/status write;
  re-read the candidate identities after receipt replay and before mutation;
  validate an exposed or enabled candidate's exact effective dependency
  closure; and reject changed selections that invalidate any enabled
  dependent. Rejected provisional writes roll back with their receipt,
  generation and outbox; disabled or shadowed dependents do not constrain
  tenant-only changes. Existing exact effective fallback is not authorization
  for cross-scope new admission.
  Removal and tenant-intent follow-up (2026-12-25, initial base
  `7139c878`): 68 selected dependency, resolver, installation and registry
  authority tests passed, including the three new SQLite regressions.
  One PostgreSQL selection-generation test was ignored without a database
  fixture. After merging the non-overlapping Settings changes at
  `9a738486`, the selected installation, dependency, resolver and security
  filters passed 74 tests (four PostgreSQL-only tests ignored). The six
  selection regressions also passed separately on that base. The three
  control-plane source guards and the strict rustok-modules all-target
  remediation gate passed. Manual caller/diff inspection was used because
  no usable codegraph index was available. The regression boundary includes
  exact fallback preservation, unaffected tenant-local providers, blocked
  removal, denied reveal of a stale outgoing graph, rollback of provisional
  intent/receipt/outbox writes, and idempotent receipt replay.
  Selection fence follow-up (2026-12-25, base `98c9dee9`): 65 selected
  dependency, resolver, installation and registry authority tests passed,
  including three new SQLite regressions for activation, both rollback
  entrypoints, tenant shadowing, active dependents, quarantine, and receipt
  replay. The security/policy selection added six distinct passing tests,
  including the non-emergency yanking contract. Four PostgreSQL-only
  regressions remained ignored without a disposable database/schema fixture.
  The direct binary checks used the repository's configured stack size.
  The three new regressions passed again after the final replay-order change.
  The strict rustok-modules remediation gate passed on `98c9dee9`,
  `5fc97547` and `4544d14b`; the three control-plane source guards passed.
  Owner review follow-up (2026-12-25, base `ee8374c5`): 62 targeted
  installation, dependency-lock, resolver and registry authority tests passed;
  one PostgreSQL selection-generation test was ignored because the disposable
  PostgreSQL fixture was unavailable. The six new M4 regressions cover
  transitive resolution, stale serving/catalog review, real scoped
  admission/replay, quarantine, native collision, conflicting listed digest,
  signer/policy bounds and the historical request fingerprint. The strict
  remediation gate passed for rustok-modules on `ee8374c5` and again after
  integration with `9e04e993`. The targeted direct test-binary run used the
  repository's configured `RUST_MIN_STACK`. PostgreSQL race proof and live
  host entry/activation are not established.
  Focused local evidence on 2026-12-25 (base `4ce1d37f`, Rust 1.100.1):
  6 dependency-lock tests, 15 solver tests, 2 root re-entry admission/runtime
  regressions, and 2 SQLite scope/serving-closure resolution regressions passed.
  A separate 16-test selection passed across preset selection, policy,
  governance authorization/staging, composition CAS and SQLite rollout fences.
  The Next Admin module refresh, settings JSON, and module API unit suites
  passed 35 tests. Source guards for control-plane writes, lifecycle bypass,
  registry freshness, build-worker isolation/deployment, OCI transport, and
  artifact RBAC tenant integrity/outbox passed. The remediation gate passed
  strict all-target Clippy for `rustok-modules` and the architecture guard.
  Rustfmt and diff checks also passed. These checks do not establish
  production registry composition, PostgreSQL multi-replica behavior or live
  rollout readiness.
- Copy admitted payloads into platform content-addressed storage and execute
  from CAS rather than the external registry.
- Add brokered tenant/module namespaced data and JSON-Schema validation;
  prohibit arbitrary untrusted SQL/native migrations.

The Phase 3.6 entry contracts are `ArtifactDataBroker` and
`ArtifactDataObjectBroker`: every operation carries host-owned
tenant/stable-owner/opaque-namespace scope, admitted contract/policy facts, and
logical names only. They expose no
physical storage or secret clients. `SeaOrmArtifactDataBroker` supports bounded
structured JSON values (256-byte logical keys and 64 KiB payloads), while
`SeaOrmArtifactDataObjectBroker` accepts bounded private objects (32 MiB),
derives their digest from accepted bytes, stores an owner-generated private key,
and re-hashes bytes on every read. Both use a tenant-RLS namespace, optimistic
revisions, and immutable idempotency operation results. Both brokers require a
host-provided `ArtifactDataAuthorizer`; the structured broker also requires an
`ArtifactDataSchemaValidator`: the latter resolves the
admitted data-contract schema and must use the maintained `jsonschema`
validator with bounded regular expressions before a value becomes durable.
`SeaOrmArtifactDataSchemaValidator` is constructed with the exact immutable
installation ID selected by the host. It resolves only that RLS-scoped admitted
descriptor and persistence revision, never the latest release by module slug.
The exact installation ID now travels only as host-controlled sandbox subject
metadata so the dynamic capability router can select that scope; it is never
artifact input or an artifact-readable capability value.
The neutral `platform.data` grant limits the sandbox adapter to
injected installation authority and tenant/owner/namespace scope, declared logical-key prefixes, and
the `get`/`put`/bounded-`put_batch`/`delete`/bounded-`list` input shapes.
`SeaOrmArtifactDataCapabilityBroker` routes those operations to this owner
service after tenant/subject checks; batch entries must have distinct keys and
idempotency keys under declared prefixes, while list queries use an escaped
logical-prefix filter and continuation validation.
Structured `delete` requires an exact positive revision and UUID idempotency
key, obtains a distinct host authorization decision, removes all materialized
indexes for the logical key in the same transaction, and persists its replay
receipt under tenant/data-contract/policy scope.
Structured and direct-object put receipts now use that same policy revision in
their durable idempotency primary keys, so a UUID result from an older
capability policy cannot replay under a newer policy. Owner-only export evidence
and namespace-purge receipts also persist the exact policy revision used for
authorization.
An authorized namespace purge removes structured records and private-object
metadata in its transaction and queues every unreachable private key. The
tenant-scoped `SeaOrmArtifactDataObjectGcService` deletes a queued key only
after a supplied retention snapshot explicitly approves it; missing rules and
legal/audit/rollback holds fail closed rather than issuing a guest-driven
physical delete.
That purge does not delete artifact settings. The separate dynamic
artifact-settings owner service requires host ports to create a protected encrypted recovery point
bound to exact scope, stable data owner, installation-to-settings-instance
binding, settings instance/revision, admitted schema/descriptor, canonical
validated value, and unresolved secret handles. Host policy supplies the
retention snapshot; its purge/restore authorization receives immutable
recovery policy, retention revision, holds, KMS key version, and lineage.
Purge revalidates authenticated ciphertext and commits a monotonic settings
tombstone. Restore creates a fresh non-serving settings instance and may bind
it only to an explicit compatible inactive installation under the same owner;
after uninstall/retirement it stays unbound and never clears retirement.
Settings deletion is denied when matching restore-tested evidence is missing;
role/actor grants and external secret bytes are never implicit snapshot or
purge targets. The Vault Transit cipher implements the authenticated crypto
port, but production KMS/IAM, retention, holds, and fencing adapters are not
composed, so server protected recovery mutations remain unavailable. Recovery retention is revision-guarded and monotonic (it can
only extend expiry or add holds), KMS rewrap is host-owned, and collection
records a durable `collecting` intent before it terminally clears ciphertext
while preserving recovery evidence and the original typed command context. A
resumed collector reloads that context, so its terminal outbox event cannot
acquire a different actor, trace, or correlation identity. An
intentionally unbound restored instance has a separate one-time,
continuity-authorized bind command that requires exact data owner,
registry/repository lineage, slug, schema, and inactive successor checks.
The target settings owner installs a compatibility guard before dynamic or
native/static rollout, binding both N/N+1 schema digests and rollback-window
identity. Every concurrent write CAS-revalidates the intersection through
rollback closure. A one-sided value requires a separate confirmed maintenance
command that fences writers and atomically closes rollback eligibility.
Settings recovery points persist independent encrypted retention/hold/
collection state and exact KMS-key/schema/descriptor roots; purge/restore
  revalidate decryptability, target schema/admission revision, secret handles, and holds. Retention
mutation, KMS rewrap, terminal crash-resumable collection, and one-time
continuity binding are explicit owner-service lifecycle operations with their
own durable receipts and outbox facts.
The current artifact-settings owner already binds values to a stable opaque
data owner and exact settings instance rather than a tenant/slug row. The
structured-data `ArtifactDataScope` still derives its persistence identity from
tenant, module slug, data-contract revision, and policy revision; its separate
release-safety cutover must replace that attach authority with the same stable
owner model and verified publisher/module lineage. Reinstall and update require
an exact continuity receipt; a different publisher using the same slug/revision
is denied, while a legitimate owner change uses a separate privileged,
conflict-fenced governance-transfer receipt without copying or deleting data.
The target canonical mutable-state key is
`(scope_id, data_owner_id, namespace_or_settings_instance_id, revision)` for
platform- and tenant-scoped dynamic installations. First install creates only
declared mutable boundaries; stateless/no-settings releases persist
`not_applicable`. Active update inherits the exact owner and instances;
`start_empty` is limited to first install or reinstall, while changing an
active binding is a separate fenced maintenance migration/cutover.
The required artifact-data snapshot cutover must bind exact scope, stable data owner, namespace instance
and revision, and data-contract digest. Slug/version/installation are metadata,
not restore authority. The target post-purge restore assembles a new isolated namespace
under the same owner and CAS-cuts over the active reference; the old tombstone
is never cleared.
`CapabilityBrokerRouter` composes this data adapter with the durable secret
handle adapter and future owner-owned capability adapters using exact capability
names, rejecting duplicate or unregistered routes instead of adding a global
fallback. `ArtifactMcpCapabilityBroker` now verifies the same tenant/subject
scope, accepts only a logical server alias, tool name, and optional arguments,
and forwards scoped execution identity to `ArtifactMcpInvoker`. It has no MCP
endpoint, token, credential, or discovery input; deployment composition must
still bind the owner port to the existing MCP access-policy, audit, and
configured server-alias implementation.
The sandbox object capability limits each base64 call to 44 KiB. Larger objects
use durable owner-owned upload sessions with ordered bounded chunks, final
owner-side size/digest verification, expiry reaping, and retention-GC hand-off;
true streaming WIT object I/O remains future work. Object metadata and all
durable digest columns require canonical lowercase
`sha256:` values, and upload idempotency is isolated by immutable policy scope.
The owner enforces the 32 MiB object quota across the full durable chunk set,
not merely at completion.
Completion claims a durable `completing` state before publication; expiry reaping
atomically transitions only expired open/completing sessions before queuing
chunks, so completion and collection cannot race the same session.
The object broker also exposes an explicitly granted logical `delete`
operation. It requires an exact positive object revision and UUID idempotency
key, obtains a distinct `ObjectDelete` host authorization decision, removes
only matching metadata, persists the replay receipt under tenant RLS, and
queues the private storage key for retention-aware GC in the same transaction.
The guest receives only the logical name and deleted revision; it cannot
request or observe inline physical deletion.

The immutable persistence contract now reserves bounded logical scalar indexes:
each declaration has a host-validated name, a narrow logical JSON pointer, and
a scalar value type. It exposes no physical index identity or query expression.
The owner computes the canonical scalar projection in Rust and stores it in a
separate tenant-RLS table in the same write/purge transaction. The
first indexed write binds that namespace to the exact immutable index
declaration digest, while indexed reads only validate it. A changed declaration
requires a new data-contract revision and owner-mediated upgrade; a legacy
namespace with data but no binding fails closed rather than returning incomplete
index results. The
`platform.data.query_index` capability requires its own typed grant operation
and an exact granted logical-key prefix. It permits only equality against one
declared index plus keyset pagination; ranges, sorting, joins, offsets, and
query plans are unavailable.
`put_batch` accepts at most 32 distinct logical keys and
idempotency keys. It validates every schema and host authorization decision
before opening one tenant-RLS transaction, then commits all structured writes
and their idempotency facts together. `ArtifactDataQuota` is the host-selected
quota snapshot for the exact policy-scoped broker. Artifacts cannot set or
increase it, and custom deployment limits cannot exceed the platform ceilings:
10,000 structured records/64 MiB of canonical JSON, 1,024 live objects/256 MiB,
sixteen active upload sessions, and 64 MiB of staged chunks per namespace.
Projected structured/object count and byte usage is checked under the same
namespace lock and transaction as the revision write. Replacements subtract
the prior value, batches see earlier writes in their transaction and roll back
fully on rejection, logical deletion releases live capacity, and staging
limits aggregate every active session in the tenant/module/data-contract
namespace across policy revisions. Guarded restore receives its target quota
from `ArtifactDataSnapshotAuthorizer` and rejects an oversized canonical
manifest inside the restore transaction before publishing rows.
`ArtifactDataQuotaPolicy` is the standalone owner port for resolving stricter
deployment limits after exact installation/capability admission;
`ModuleControlPlane` composes the same policy into both structured and object
capability resolvers.
The durable secret-reference slice now stores a
tenant/owner/secret-instance-scoped logical name and a host-authorized
`SecretRef` in a separate revisioned/idempotent table with a redacted outbox
fact. The returned artifact handle contains logical name, opaque secret-instance
identity, and revision; it contains no resolver reference or value.
`RegistryArtifactSecretAuthorizer` validates a binding through the deployment
`SecretResolverRegistry` without resolving its value, then requires a host
`ArtifactSecretPolicy` for lifecycle, admitted-policy, and RBAC decisions.
`platform.secrets` admits only declared logical reference and operation names
at the sandbox boundary; resolver aliases, resolver keys, and secret values
remain host-only. Its owner-provided `acquire_handle` broker additionally
checks the injected artifact scope and host authorization before returning only
the logical reference, instance identity, and revision. `ModuleControlPlane` is the production
composition root for the binding service, dynamic secret-capability resolver,
and host-only value-use service; the control-plane verifier rejects direct
SeaORM construction outside the owner crate. Value consumption is now a
separate host-only service rather than a sandbox `get_value` operation.
`SeaOrmArtifactSecretUseService` requires an exact handle revision and stronger
`ArtifactSecretUseAuthorizer`, reloads the reference under tenant RLS, closes
that transaction, resolves a redacted `SecretString`, and lends it to one
host-composed fixed-purpose `ArtifactSecretValueConsumer`. The consumer returns
no payload; the service exposes only logical reference, instance identity, revision, and purpose
in its receipt, while resolver/consumer failures remain content-free.
`ModuleControlPlane::artifact_secret_use` is the composition entrypoint.
Concrete consumers retain responsibility for their operation-specific
idempotency and redacted audit evidence. The structured-value namespace now has a separate
SeaOrmArtifactDataPurgeService:
it serializes writes and purge through namespace state, marks the purged revision,
stores actor/reason/idempotency audit data, and emits an outbox fact. The current
post-purge coordinator retains the marker permanently and requires a fresh
verified instance plus separate authorized reference CAS. Production composition
and operational fence evidence remain incomplete. The service
requires a host-provided ArtifactDataPurgeAuthorizer with pre-transaction
preparation, locked operator authority, exact owner admission and final commit
validation, including receipt replay. The current host reuses RBAC's live
credential and effective grant fences; legal-hold, retention, traffic,
job, and write fences remain open. No guest capability can authorize itself.

`SeaOrmArtifactDataExportService` provides the first owner-only export slice.
Each bounded keyset page requires a host `ArtifactDataExportAuthorizer`, an
expected active namespace revision, a tenant-matched `ModuleCommandContext`,
and a reason. It holds the
namespace lifecycle lock while it reads the page and records a redacted durable
audit row plus `module.artifact.data_exported` outbox fact with the same actor,
trace, correlation, and idempotency evidence. Export is not a
sandbox capability and is deliberately not described as a full backup snapshot.

The current durable backup/restore implementation is a separate owner boundary
exposed only through
`ModuleControlPlane::artifact_data_snapshot`. Snapshot creation locks an exact
active namespace revision under tenant RLS and captures at most 1,000 structured
records, 64 private objects, 8,192 materialized index rows, and 256 MiB of object
bytes. Object metadata is staged transactionally, then each immutable source
key is copied to a snapshot-owned private key and re-hashed. The durable copy
intent records both source and destination namespace identities and reserves
the destination in the permanent physical-key ledger before any put. A source
key must still match the exact snapshot object/manifest and remain published
and non-retired. Retries resume the exact reserved key only while it remains
reserved; once published, missing bytes are an integrity failure and are never
recreated at that key. Only complete copies publish a `ready` canonical
logical manifest digest and outbox event. Object GC takes the same namespace
lock and retains a source key while a staging snapshot references it.

Restore requires separate host authorization, the same tenant/stable-owner/data
contract identity, a ready manifest with verified digest, and an empty staging
non-serving target at the expected namespace revision. It copies and re-hashes snapshot
objects before atomically restoring structured values, object metadata,
materialized indexes, the index contract, namespace revision CAS, durable
idempotency/audit data, and the restore outbox event. This snapshot restore path
rejects purged targets. The post-purge coordinator allocates a fresh non-serving
instance and invokes actual restore before separate authorized reference CAS.
It never clears the original tombstone. Production composition/fences remain open.

The canonical restore identity is exact
`(scope_id, stable data_owner_id, namespace_instance_id, namespace_revision,
data_contract_digest)`, with durable per-copy reservations.
Module slug and installation are metadata, never attach authority. Post-purge
restore builds a new isolated non-serving namespace under the same data owner
and performs a separately authorized active-reference CAS; it never clears the
old tombstone or reuses the purged namespace.

Snapshot retention has its own optimistic revision and owner authorization.
The idempotent retention command can only extend the deadline, while legal hold
can be explicitly applied or released; the state, redacted operation, and
outbox event commit together. `ModuleControlPlane::artifact_data_snapshot_collection`
composes a bounded collector over private storage. A pass scans at most 1,000
ready/collecting snapshots and completes at most 100. New collection requires
a distinct host authorizer, deadline expiry, no legal hold, and an explicit policy-snapshot rule with no
audit or rollback hold; missing rules fail closed. The owner records actor,
reason, and policy identity before switching to `collecting`. Blob deletion is
idempotent, so a crash resumes the durable decision, and final manifest deletion
preserves independent retention, restore, and collection audit rows while
publishing `module.artifact.data_snapshot_collected`. Full control-plane
disaster recovery remains Phase 11.

Structured values also expose an authorized keyset list operation. It accepts
only a validated logical-key continuation and a bounded page size of 100, never
a database offset, SQL fragment, or query plan.

`ArtifactDataUpgradePlanner` now produces a read/transform-only plan for one
bounded keyset page when advancing to a higher data-contract revision. It first
finishes the broker read, then invokes only a pre-bound admitted `data_upgrade`
sandbox binding per record and validates each transformed value against the
target contract. The owner bridge rejects another binding kind or ID and uses
the existing admitted artifact executor, so CAS, descriptor schema, and
sandbox-policy checks are retained without exposing this hook as a generic
command.
The plan contains source revisions for later optimistic writes but has no write
authority, checkpoint, lifecycle transition, or open database transaction. A
separate `ArtifactDataUpgradeApplier` rechecks those source revisions, writes
only create-if-absent target records with deterministic per-record idempotency
keys derived from the owner `plan_id`, and then records a redacted checkpoint
through the existing installation revision CAS/outbox path. Its owner command
supplies authenticated actor/reason/idempotency facts, and an immutable receipt
digest replays an uncertain successful checkpoint without a second revision or
outbox event. It holds no control-plane transaction across the page. A
checkpoint failure can retry the same plan safely; distributed rollout,
rollback, and quarantine policies remain pending.
- Implement upgrade, rollback, quarantine, revocation, and uninstall.

Artifact migration checkpoints are authenticated revision-CAS commands. Their
durable receipt binds installation/scope/revision, checkpoint digest,
irreversibility, actor, reason, and idempotency key before the installation and
outbox transition commit. An exact replay returns the stored revision without
another event; divergent reuse conflicts. The
`module.artifact.migration_checkpointed` event contains only installation
identity, revision, and the irreversibility fact; checkpoint contents remain
owner metadata, bounded to 16 KiB before a control-plane transaction begins.
Focused SQLite lifecycle receipt/replay, data-upgrade forwarding, and lifecycle
identity/revision validation tests passed after this command contract was
added; no workspace-wide test run is claimed.

Artifact uninstall replaces a scoped, inactive marketplace selection only after
checking active direct dependents and records actor, reason, revision,
idempotency, and outbox evidence in one transaction. An idempotency replay must
match the complete immutable command (installation, revision, actor, and
reason), not just its key; a new command against an already uninstalled
selection is rejected before it can reach persistence. It retains CAS bytes,
tenant data, evidence, and rollback history for the retention/reconciler path.
Artifact deactivation is a separate scoped lifecycle operation: it moves only
an active admission to `inactive`, checks active direct dependents, and writes
the audit/outbox fact while preserving the admitted release, data, CAS, and
rollback evidence. Deactivate, tenant disable/enable, and uninstall reject nil
installation, actor, idempotency, and tenant-scope identities before opening a
transaction. Artifact tenant intent is owned by the installation aggregate;
the generic compiled-module toggle is never reused for an artifact-only
module. The dispatcher retains an explicit artifact-only constructor for a
host-composed admitted lifecycle-binding workflow, with no static registry
fallback, but it is not a second tenant-intent persistence path. The paired
`disable_artifact_for_tenant` and `enable_artifact_for_tenant` commands share
one revision-CAS tenant-intent path with actor/reason/idempotency metadata and
the corresponding `module.artifact.tenant_disabled` or
`module.artifact.tenant_enabled` outbox fact. They do not change immutable
admission, CAS, data, or runtime-binding state and accept only an admitted
non-uninstalled Optional artifact visible in the requesting tenant scope. An
uninstall operation therefore rejects a later tenant lifecycle command before
it can write a new intent record. Destructive purge remains a separate
authorized data-owner operation.

The owned tenant lifecycle schema now separates `enabled` intent and its
revision from the immutable installation/admission record. Its immutable
tenant-scoped receipt ledger records installation, requested state, expected
and committed revisions, actor, reason, and idempotency key. Exact retries
therefore replay their original committed revision after later commands or
uninstall without another event; divergent key reuse fails closed. The mutable
intent row retains only its current state and most recent audit metadata. The
commands use expected-revision CAS and outbox. The
structured-value namespace now has an explicit destructive data-owner command.
Its host authorization adapter remains responsible for retention, legal hold,
and installation lifecycle preconditions before that command may delete data.

Focused SQLite lifecycle coverage verifies that an exact tenant-disable replay
after a later enable and after uninstall returns its original revision without
mutating current intent or emitting another outbox fact.

### M5 - Build and Publication Orchestration

- Define immutable build request/result contracts before adding another crate.
- Keep the owner-owned OCI config, executable-layer, evidence-referrer, and
  fixed signed-attestation predicate contracts frozen and enforce them when
  resolving distribution artifacts.
- Publish verified Component bundles only through the owner publication port;
  the distribution adapter uploads the descriptor-configured layer, then fixed
  Cosign/KMS signing emits the SBOM/provenance as signed attestations and
  contributes a digest-pinned signature-manifest receipt; the independent
  verifier owns persistent identities for its verified evidence output.
- Schedule an isolated worker that uses `cargo_metadata`, pinned native Cargo
  targeting `wasm32-wasip2`, `cargo-deny`, `cargo-vet`, `wasm-tools`, and
  `cargo-cyclonedx`. Do not retain the superseded `cargo-component` path.
- Accept only verified build outputs and provenance.
- Publish OCI artifacts and attestations by digest; sign through a
  Sigstore/cosign workflow rather than custom cryptography.
- [x] Stage completed author builds through the owner-local publication
  control. The current CLI builds a bounded metadata bundle from
  `module-artifact.json` and `Cargo.toml`; the owner reloads the exact
  tenant-scoped completed build, fixes platform-built/third-party/sandboxed
  policy, stores the bundle by SHA-256, creates an immutable idempotent request,
  binds the source/Component/OCI receipt stage, and queues registry validation.
  Metadata-bundle, Component payload, and OCI manifest digests are separate;
  the author path cannot approve, admit, sign, or finalize a release.
- [x] Persist platform admission as a complete immutable publication contract:
  logical registry identity, OCI repository and manifest, payload and canonical
  descriptor digests, descriptor, runtime/media type, and one typed
  digest-bound signature, provenance, and SBOM evidence identity. Conflicting
  admission replay fails closed.
- [x] Materialize the canonical federated artifact projection in the final
  owner publication transaction. It joins the admitted contract to exact
  origin-specific source lineage, author signature, build-service attestation
  when applicable, platform admission, and marketplace approval, validates the
  shared marketplace DTO, and persists it create-once beside the immutable
  release. Active catalog releases are exposed only through this owner query;
  a missing or corrupt contract is not downgraded to metadata-only output.
- [x] Compose the production caller for the reserved build-service-attestation
  and platform-admission owner operations. The independent registry-validation
  worker reloads exact stage/build facts through the owner, obtains a short-lived
  registry credential lease, fetches and revalidates the digest-pinned OCI
  package, calls the isolated verifier through readiness-gated mTLS, and records
  both immutable facts through owner operations. The server, Alloy, MCP, AI, and
  module runtime receive neither registry credentials nor trust roots.
- Private initial admission now composes the existing ArtifactRegistry port
  through a deployment-selected, separate mTLS pull worker. The worker owns
  exact peer/repository authorization, a distinct read-only broker exchange
  and bounded verified OCI transfer; the host retains the independent
  verifier and rechecks the streamed payload in private staging. Neither
  a registry secret nor a remote filesystem path crosses this boundary.
  The local staging owner survives cancellation through verification and CAS,
  including external prebuilt, release admission and publication evidence
  consumers. A disposable real Distribution 2.8.3 HTTPS registry and actual
  independently mounted mTLS pull-worker binary passed the multi-chunk
  digest readback and denied missing peer/repository/digest, expired or
  wrong-scope/publication-shaped broker replies, bad registry credentials,
  undersized bounds and worker loss. No staged worker files remained.
  Production credential issuer, signed artifact verification and end-to-end
  deployed owner/fleet acceptance remain separate evidence. Scoped owner
  verification passed 57 installation cases, 16 OCI/strict transport/
  publication cases, and both ignored owner scenarios on disposable UTF-8
  PostgreSQL 17.12 (75 total). The external prebuilt and OCI release-admission
  integration suites added 17 successful cases; the separate anonymous live
  fixture remained ignored in favor of the authenticated mounted pull fixture.
  Cancellation during pending verification removes the private staging file.
- [x] Project configured-registry freshness through the owner catalog port.
  The neutral `rustok-api::MarketplaceRegistryFreshness` contract carries only
  logical registry identity, typed status, last-success Unix milliseconds, and
  consecutive failures. It omits endpoint and remote error content. GraphQL
  and native operator transports require `modules.manage`, and the Leptos and
  Next module operator screens render and refresh the same projection. The
  local manifest provider is not misreported as a federated registry.
- The 2026-07-27 projection slice was checked only with touched-file
  `rustfmt --edition 2024`, `git diff --check`, and
  `cargo metadata --no-deps`; no compile or test suite was run in the shared
  worktree.

### M6 - Transports, Alloy, and Promotion

- Provide the owner operations used by GraphQL and native adapters.
- Accept Alloy stage/fork/publish commands without owning Alloy draft
  workspaces. For continued development it materializes a published Rhai
  workspace only from the exact active owner projection and verified CAS bytes,
  after media-type, lineage, and canonical-digest validation; Alloy, catalog
  DTOs, and mutable OCI references are not source authorities.
- Static-promotion request, review, approval, and idempotency records are now
  owner-owned. Approved-record distribution selection is now owner-owned as a
  full immutable snapshot and queued build intent. Worker claim, lease,
  heartbeat, attempt audit, and terminal completion are also owner-owned.
  Promotion and distribution items pin the registry-owned Cargo package and
  normalized native entry type in addition to exact CAS source and dependency
  digests. These fields participate in composition hashing and activation/
  rollback revalidation; promotion callers cannot supply them.
  Verified release activation now accepts only the current successful build,
  revalidates its immutable selection, persists inert admission and emits
  outbox evidence without deploying code. The rollout operation freezes the
  then-serving direct predecessor and exact `(node, role)` assignments;
  convergence activates the candidate. Recovery revalidates and redeploys
  retained predecessor bytes and never queues a build. Revocation serializes
  through owner release state and preserves immutable evidence.
  The current-only `ModuleStaticDistributionExecutor` port and owner
  `dispatch_next` orchestration now claim before invoking the external
  executor, heartbeat the durable lease while it runs, and persist its outcome
  only through the existing completion validation. Transport failure remains
  reclaimable and is not rewritten as a terminal build failure. The shared
  build-worker transport now maps the port to the separate current-only
  `rustok.static_distribution` mTLS service with authenticated readiness and
  no plaintext constructor. `rustok-distribution` now generates deterministic
  Cargo dependency, promoted registry source, and canonical manifest outputs
  only from a fully validated running claim; its output digest binds every
  immutable manifest field, output destination, and generated Cargo/Rust byte
  sequence. `rustok-static-distribution-worker` now independently hosts the
  current mTLS service, re-hashes its fixed launcher/config at
  startup/readiness/execution, stages idempotent bounded claim inputs, clears
  the launcher environment, bounds its lifetime, suppresses concurrent duplicate
  execution, and accepts only a terminal receipt bound to every immutable job
  identity. Its strict job config now pins and revalidates CAS, Cargo, Rustc,
  publisher, toolchain, target, and resource identities. The launcher library
  regenerates all inputs, materializes a new platform workspace through the
  shared strict archive parser, verifies promoted Cargo package/version/lock
  identity, rejects alias collisions, and applies generated files only there.
  The fixed launcher binary now resolves the final workspace lock offline,
  binds its digest to evidence, runs only locked tests and release compilation,
  invokes the digest-pinned publisher, validates its fully bound receipt, and
  writes the owner receipt. Infrastructure retries rebuild only the derived
  workspace and reuse a valid publisher receipt; immutable attempt inputs are
  never overwritten. The concrete publisher now uploads the fixed native
  executable, CycloneDX SBOM, SLSA provenance, and raw test evidence through
  generic current OCI publication primitives, signs the exact artifact digest
  through the shared digest-pinned KMS Cosign boundary, resolves the signature
  manifest, and writes a create-only fully bound receipt. Deployment-owned
  registry/KMS configuration and end-to-end integration evidence remain, along
  with independent worker deployment.
  Every immutable distribution item now persists `static_native` executor mode,
  which participates in composition and generated-output digests. Verified
  release reads reload and validate the complete build before exposing its
  items. Runtime catalog composition maps those items to exact promoted-native
  lifecycle definitions instead of treating them as anonymous platform-native
  modules. Runtime rollout and desired/observed convergence remain separate.
  Promotion reads the current release
  `checksum_sha256` identity directly and does not retain a legacy checksum
  alias or fallback query.
- The build-worker transport exposes only the current `rustok.module_build` and
  `rustok.static_distribution` services. The generation-suffixed module-build
  package was deleted instead of retaining a compatibility service, plaintext
  constructor, or fallback route.
- The 2026-07-22 Phase 10 slices were checked only with
  touched-file `rustfmt --edition 2024 --check`, `git diff --check`, and
  `cargo metadata --no-deps`; no compile or test suite was run in the shared
  worktree.
- The 2026-07-22 Phase 7 marketplace/lifecycle cutover and current-only catalog
  route update were checked with touched-file `rustfmt --edition 2024`,
  `git diff --check`, and `cargo metadata --no-deps`; no compile or test suite
  was run in the shared worktree.
- Keep static/native composition distinct from runtime installation.
- Publish declarative UI contributions and bind actions to admitted runtime
  bindings; custom untrusted UI and native UI follow the central isolation and
  static-promotion rules.

## Planned Cross-Module Release Safety Integration

`rustok-modules` is the canonical operator-level owner of module update intent,
the executable transition decision, direct-predecessor selection, the
durable operation and atomically acquired cross-scope conflict fence set,
rollback eligibility, incident outcome, and
desired-versus-observed rollout state. `rustok-build`, `rustok-migrations`,
sandbox, and deployment components remain narrow execution/evidence ports and
must not retain a second operator rollback lifecycle. The cross-module
adoption plan is documented in
[Module Release and Rollback Plan](../../../../docs/modules/module-release-rollback-plan.md).

Automatic mode is computed for one exact candidate/predecessor pair and live
scope from owner-validated evidence; caller migration modes, module prose, and
the central readiness board cannot authorize it. Every updateable module,
including a stateless module, records its readiness constraints locally.
Dynamic recovery selects one installation predecessor. Static recovery selects
the complete predecessor role composition, including embedded Leptos assets,
and deploys already retained and revalidated immutable bytes rather than
compiling during the incident.

`rustok-build` owns canonical role-plan/validation primitives, while
`rustok-static-distribution-worker` is the sole static role-bundle
executor/publisher and returns one canonical receipt. Release identity binds
the immutable bundle; live topology, controller authority, observations, and
deployment receipts bind the rollout operation. Outside-candidate recovery
uses atomically reserved single-operation authority whose exact replay resumes
idempotently and whose divergent replay is denied.

The controller and node agent come from one separately signed operations-tool
release outside the application bundle. Fresh bootstrap verifies and installs
that exact prerequisite before the owner ledger exists. After minimal owner
schema import, every upgrade uses `operations_tool_maintenance` as an operation
class in this same canonical operation/receipt ledger with the fleet/module-
transition conflict fence, exact host/component desired/observed assignments,
old/new protocol matrix, and one predecessor recovery. The host supervisor is a
narrow executor that retains predecessor tools and reports idempotent
observations; it owns no version selection or second authoritative
ledger/lifecycle.
It may keep the documented non-authoritative local restart journal for exact
assignment replay; PostgreSQL owner state remains the sole authoritative ledger
and convergence source.

The target supply boundary is explicit: this owner's single unversioned
`SourceObjectStore` authenticates preparation scope and owns globally
deduplicated `source_digest` blobs, distinct RLS-scoped `source_receipt_id`
records over owner/preparation/media-type/length/manifest, same-request
idempotency, and all-reference retention in the generic source CAS
(deterministic archives for
platform/native/WASM and canonical bounded-workspace objects for reviewed Rhai
releases), trusted build attempts use isolated job directories, complete static role
bundles and evidence publish to OCI, dynamic WASM/Rhai payloads publish into
the platform object-store CAS, PostgreSQL stores only owner control records,
and deployment nodes materialize digest-addressed static bytes into disposable
cache plus predecessor-preserving slots. A node path, symlink, tag, PID, or
build row is never production identity. Candidate and direct
predecessor role bytes must be pre-staged and rehashed on every node that can
lose predecessor capacity before automatic mode is admitted.

The first durable native-rollout slice now records each exact
`(node_id, role)` assignment, its candidate role digest, its operation-bound
predecessor role digest when one exists, and role-scoped observation/idempotency
receipts. Multiple roles may therefore converge on one portable instance
without sharing a mutable node-level observation. The remaining recovery work
must consume these retained predecessor digests through the same desired/
observed reconciler; it must not queue a compiler build during an incident.

For the default local/monolith installation, every physical plane is derived
from one trusted operator-selected `<instance-root>` using the canonical
relative layout in the cross-module plan. The path may be anywhere supported
by the operating system and is host placement/restart evidence only.
Distributed adapters may map subtrees to external providers; no fixed Linux
path, drive, container mount, or directory spelling becomes release, module,
migration, object, or operation identity.

Candidate preparation and a production transition are separate durable
operations. Preparation failure rejects the candidate without changing the
serving release. The transition vocabulary covers initial platform install,
platform update, operations-tool maintenance, native module add/update/remove,
dynamic admit/install/enable/
update/disable/remove/uninstall/reinstall, explicit predecessor recovery, and
separate guarded dynamic artifact-data/artifact-settings purges. Dynamic remove
retains the exact inactive installation as
the direct predecessor; terminal uninstall is allowed only after that
code-rollback eligibility closes. Uninstall from disabled-selected state first
commits absent selected/desired state and tenant intent plus a new binding/work
generation, then retires the identity; delayed enable/outbox delivery cannot
reactivate it. Uninstall after remove-to-absent only performs retirement.
First platform install has no invented
predecessor; a first dynamic
installation may recover only to an explicit absent/disabled baseline. Dynamic
selection, binding generation, durable work generation, outbox delivery, and
retention collection must converge together so stale work cannot reactivate a
removed release. Next deployments are external and manual and do not gate this
lifecycle; only generic public-client compatibility evidence can affect
automatic backend eligibility.

Dynamic release admission and scoped installation are also separate target
states. Admission publishes one immutable verified release/CAS identity and
creates no tenant selection or executable binding. A later install/update
operation creates the inactive scoped installation, predecessor/lock graph,
and non-routable binding/work intent before readiness and enablement. The
current combined installation/admission persistence path is replaced
atomically; it does not survive as an alternate command.

Dynamic cache identity uses a stable fingerprint over the exact
executor/engine binary, engine-config revision, isolated-worker image/target
where applicable, runtime ABI, and placement-relevant target. Pool generation
is a separate mandatory readiness identity: compatible prepared bytes may be
rehashed and reused, but smoke readiness repeats for every new generation.
Automatic mode is denied unless both candidate and predecessor have current
receipts on every fingerprint/generation that may serve or recover the
operation.

The target adds one crash-recoverable operation, canonical conflict-set
acquisition, one automatic attempt, trusted candidate-attributed health
evaluation, pre-traffic recovery after predecessor displacement, an
outside-candidate static control path, mixed N/N+1 data and bounded drain
evidence, and a point-of-no-return gate before irreversible effects. It never
automatically restores production data. The direct `rustok-build` operator
rollback and rebuild-on-rollback path are removed. Caller-selected artifact
migration mode remains a required atomic cutover item; no compatibility path is
retained.

Each preparation owns a `preparation_id` and an explicit platform-public or
tenant-private authorization/RLS domain. Immutable CAS bytes may deduplicate
without exposing private preparation/release metadata, evidence, or logs;
cross-tenant reference is allowed only for a platform-authorized public catalog
release. Each platform- or tenant-scoped transition creates a separate
RLS-isolated `operation_id`, correlation, idempotency, and diagnostic domain and
receives only authorized facts plus sanitized evidence references. Concurrent
tenant installs never share authority, raw logs, or replay identity.

Current production gaps include the uncomposed release-admission installer and
update coordinator, empty unfinished-admission recovery scan, absent executor
prefetch/readiness and admission/recovery reconcilers, the authenticated
outside-candidate deployment transport/process supervisor that composes the
owner-issued assignment lease with node-local materialization, singular static
publisher and rollout identity, missing `operations_tool_maintenance`
coordinator/fleet projection, and incomplete retention collection. The artifact
runtime lifecycle executor itself is already composed by the server and is not
this gap.
The cutover removes these authorities and gaps atomically; documentation or UI
projection cannot report the release-safety target as available before the
corresponding runtime verification gates pass.

## Verification

### 2026-09-12 purge boundary and protected recovery composition

The 2026-09-13 worktree starts the canonical physical cutover: pending data
migrations use `(tenant_id, data_owner_id, namespace_instance_id)` keys and
opaque source/target copy identities. Namespace roots precede data tables,
retain immutable slug/contract metadata, enforce permanent purge tombstones,
and have one revisioned tenant/owner reference. Data broker resolution binds
that reference to an exact active installation; ordinary writes cannot create
a namespace. Shared storage keys include the same owner/instance identities.
Restore admission requires a distinct empty staging instance, with no serving
reference. This is incomplete worktree state, not release-safety readiness:
all fixtures/callers, secret/MCP runtime evidence, migration-object copy
publication, production recovery composition and outbox facts, and real traffic/job/write/recovery/
retention fences still require closure. Snapshot/restore copy reservations now
publish and verify real bytes, and restore verifies the complete target manifest
before sealing its new non-serving instance. Source snapshot holds protect
assembly from collection; unresolved copies are retained for reconciliation.
Post-purge prepare now invokes this restore before separately authorized exact
reference CAS, with complete replay evidence and permanent source tombstones.

The owner library check passed after the initial SQL/identity changes. Direct
SQLite execution of the pending root/data DDL proved same-slug owner isolation,
immutable metadata, permanent tombstones, and foreign-namespace FK rejection.
This is DDL smoke evidence, not a Rust broker/recovery runtime or PostgreSQL
production claim. Shared storage tests passed 4/4, including physical namespace
isolation and nil identity rejection. The updated purge integration passed 1/1
with actual source deletion, preservation of an active foreign owner's same-slug
data, serving-successor collision rejection, terminal replay, and immutable
tombstones. The default server check passed. Cargo metadata and diff checks
passed. Full owner Clippy exposes unconverted unit-test scopes; the write-path
verifier checks canonical post-purge prepare/restore/verification/CAS boundaries.
This source gate does not prove production composition or operational safety.
Full caller/fixture and host recovery closure remain required. Earlier suites below precede this physical cutover
and must be repeated after its callers and fixtures are consistent.

- GraphQL purge errors hide storage details and receipt revisions/counts use
  checked integer conversions. Previews consume owner projections and do not
  claim traffic, job, or write-drain fences.
- Data purge binds exact owner context and consumes a current persisted RBAC
  policy decision. The single relation reader is owned by `rustok-rbac`.
  Current reads do not establish transaction-spanning revocation fencing.
- The plaintext-tag settings cipher and permissive policy were removed.
  Settings mutations require an explicitly host-composed owner service and
  fail closed without it. Real policy, KMS, encryption, and retention/hold
  adapters remain incomplete.
- `cargo check --locked -p rustok-modules --lib --offline`, the purge/recovery
  integration test (1/1), and scoped owner Clippy with `-D warnings` passed.
  The rebuilt owner library test binary passed 307/307, including shared-port
  settings recovery. These tests prove bounded owner contracts, not production
  protection. The write-path verifier, Cargo metadata, and diff checks passed.
- Final server and RBAC runtime verification after the membership-writer
  ownership correction remains pending. FFA stays `not_started`, FBA stays
  `boundary_ready`. The in-progress physical storage cutover, host recovery
  composition, and the atomic owner/instance cutover remain open.

### 2026-09-08 marketplace browser-contract slice

- Marketplace list and detail reads now use the single browser-safe
  `rustok_api::MarketplaceModule` family. `ModuleMarketplaceEntry` and raw
  `RegistryPrincipalRef` data remain owner/server-private; the marketplace
  catalog adapter maps an owner entry once and emits only display-label
  principal facts before GraphQL or native Admin consumes the result.
- The Admin entity aliases the canonical DTOs, native functions return them
  directly, and GraphQL adapts the same view to its schema. The transport no
  longer contains local marketplace/governance/setting DTOs, principal JSON
  parsers, or lifecycle/defaulting reconstruction paths.
- Focused verification passed: `cargo test --locked -p rustok-api --lib
  module_marketplace` (2 tests), `cargo test --locked -p rustok-admin --lib
  governance::tests` (8 tests), and `cargo test --locked -p rustok-server
  --test module_graphql_native_parity` (6 tests). `cargo xtask module validate
  modules`, `cargo xtask module test modules`,
  `node scripts/verify/verify-module-control-plane-write-path.mjs`,
  `npm run verify:frontend:host-ffa-contract`, and
  `scripts/verify/verify-architecture.ps1` also passed. Existing Windows
  linker messages and the `proc-macro-error2` future-incompatibility warning
  remain outside this slice; no workspace-wide compile or test run is claimed.

### 2026-09-08 static module-registry projection slice

- The browser-facing static registry is now one
  `rustok_api::StaticModuleRegistryView` projection. The modules owner exposes
  it through `SharedStaticModuleRegistryReader`; its server adapter resolves
  one active composition before applying catalog metadata, effective policy,
  checked lifecycle revisions, and the preferred/fallback locale. GraphQL maps
  that same view and native Admin returns it directly.
- Admin aliases the canonical DTO and its build generator retains navigation
  wiring only. Generated manifest registry metadata, direct registry/lifecycle
  reconstruction, and synthetic UI defaults were removed.
- Focused verification passed: `cargo test --locked -p rustok-api --lib
  module_registry_contract` (7 tests), `cargo test --locked -p rustok-server
  --lib services::static_module_registry::tests` (1 test), and
  `cargo test --locked -p rustok-server --test module_graphql_native_parity`
  (5 tests). `cargo check --locked -p rustok-server`, `cargo check --locked
  -p rustok-admin --features ssr`, `cargo xtask module validate modules`,
  `cargo xtask module test modules`,
  `node scripts/verify/verify-module-control-plane-write-path.mjs`,
  `npm run verify:frontend:host-ffa-contract`, and
  `scripts/verify/verify-architecture.ps1` also passed. Targeted
  `rustfmt --edition 2024 --check` and `git diff --check` passed. Existing
  Windows linker messages and the existing `proc-macro-error2`
  future-incompatibility warning remain outside this slice; no workspace-wide
  compile or test run is claimed.

### 2026-08-30 registry publication command-context slice

- Final registry publication now enters the owner only through
  `ModulePublishRequestPublicationCommand` with a validated platform-scoped
  `ModuleCommandContext`. The owner binds the structured user principal to the
  context actor UUID and stores actor, trace, correlation, idempotency, and
  approval facts in the immutable publication receipt. Exact replay succeeds;
  a changed trace, correlation, actor, or approval fact fails closed.
- The session-backed REST approval transport derives the context from verified
  authentication, the required idempotency header, and server telemetry; it
  does not accept actor or correlation evidence from the request payload.

### 2026-08-30 registry review command-context slice

- Reject, request-changes, hold, and resume now enter the owner with the same
  validated platform-scoped `ModuleCommandContext`. Each command binds the
  structured user principal to its context actor UUID.
- A single immutable review-receipt ledger records the operation kind, expected
  revision, actor, trace, correlation, idempotency, reason, reason code, and
  committed result. Exact replay returns successfully after the request has
  transitioned; reusing the key with a changed context or review fact fails
  closed.

### 2026-08-30 registry release-yank command-context slice

- A live release yank enters the owner with a validated platform-scoped
  `ModuleCommandContext`; its structured user principal must bind to the
  context actor UUID.
- The owner locks the release before checking the immutable receipt ledger and
  records the lifecycle transition, audit event, and receipt together. The
  receipt binds actor, trace, correlation, principal, privilege, reason, and
  reason code; exact replay returns the committed result, while changed input
  or a reused key fails closed.

### 2026-08-30 registry owner-transfer command-context slice

- Owner transfer uses the same validated platform-scoped context and immutable
  exact-replay contract. The owner locks the slug binding and records previous
  and new owners, actor, trace, correlation, privilege, reason, and reason
  code in the transition transaction.

### 2026-08-30 registry publish-request-create command-context slice

- Publish-request creation preserves its deterministic business-command request
  ID while storing command context separately in an immutable receipt. The
  receipt binds idempotency, actor, trace, correlation, principal, and
  privilege facts, preventing context-free success on a later retry.

### 2026-08-30 registry publish-artifact-attach command-context slice

- Artifact attach requires a validated context whose actor UUID matches the
  structured uploader principal. The owner locks the request before checking
  its immutable receipt ledger, then commits the status transition, audit
  event, and receipt atomically.
- The receipt records request revision, artifact metadata and storage result,
  prior storage key, reupload state, actor, trace, correlation, principal, and
  privilege facts. An exact retry returns that stored result; every changed
  immutable fact and any pre-receipt historical attachment fail closed.

### 2026-08-20 typed static lifecycle command slice

- Static tenant lifecycle toggle now requires the owner-only
  `ModuleLifecycleToggleCommand`; the authenticated transport supplies tenant
  and actor UUIDs plus an idempotency UUID, and no-op intent receives its own
  committed journal receipt. An exact key replay returns that receipt, while a
  divergent key reuse is non-retryable.
- Post-hook retry and compensation now require
  `ModuleLifecycleRecoveryCommand`. The owner rejects nil tenant, operation,
  actor, or idempotency identities, derives audit actor text from the actor UUID,
  and does not accept transport-controlled actor labels. Admin transport and UI
  send a fresh idempotency UUID for both recovery mutations.
- Focused verification passed: the owner no-op replay unit test; the complete
  19-test `rustok-server` lifecycle integration target; the 34-test
  `rustok-admin` module-composition GraphQL guard; and the 9-test server
  lifecycle-bypass guard. The checks emitted existing Windows linker messages,
  Cargo's admin output-name collision warning, and the existing
  `proc-macro-error2` future-incompatibility warning. No workspace-wide compile
  or test suite is claimed.

### 2026-08-09 lifecycle owner-result slice

- Lifecycle toggle, retry, compensation, and settings transports now map
  owner-issued operation/state facts and no longer reread `tenant_modules` or
  `module_operations` persistence models after a command. The owner settings
  result returns the module slug, persisted enablement, and normalized JSON;
  the lifecycle toggle result carries the exact settings fact used by its
  command and idempotent replay. The server lifecycle state snapshot preserves
  the owner-issued operation identity for lifecycle transitions rather than
  suggesting a persistence reread.
- Retry and compensation carry the authenticated tenant into the lifecycle
  writer, which treats a recovery operation from another tenant as not found
  before dispatch or state mutation. Retry returns the completed
  owner-issued recovery plan directly, so GraphQL no longer performs an
  authorization pre-read or a post-command recovery-plan reread.
- GraphQL `installedModules` now maps the installed projection returned by the
  platform-composition adapter instead of reading the manifest through
  `ManifestManager` at the transport boundary.
- Passed touched-file `rustfmt --edition 2024`, `git diff --check`,
  `cargo metadata --locked --no-deps`, the module control-plane write-path and
  lifecycle-bypass guardrails, the focused owner snapshot test, the 198-test
  `rustok-modules` library suite, and both default and
  `--no-default-features` `cargo check --locked -p rustok-server`. The server
  checks emit unrelated existing warnings; no workspace-wide compile or test
  suite is claimed.

### 2026-08-09 remote validation owner-observability slice

- The focused owner test proves that active and expired remote lease counts
  exclude terminal and non-remote stages. Touched-file `rustfmt --edition
  2024`, `git diff --check`, `cargo metadata --locked --no-deps`, and the
  module control-plane write-path and lifecycle-bypass guardrails passed. The
  current `cargo test --locked -p rustok-modules --lib` run passed all 198
  tests. `cargo check --locked -p rustok-server --no-default-features` also
  completed successfully, with pre-existing warnings outside this slice.
- The focused `remote_executor_guardrail_tests` server unit test passed with
  `--no-default-features`, as did the owner validation-stage normalization and
  server schema regression tests. The `module_lifecycle` integration target
  was attempted with both feature selections, but the host exhausted Windows
  virtual memory while compiling the default UI graph; the subsequent
  no-default attempt inherited an inconsistent target cache. Neither attempt
  reached the test runner, so no lifecycle integration success is claimed.
- The owner-category/code regression test passed. The follow-up server owner
  cleanup also passed `cargo check --locked -p rustok-server --no-default-features`,
  touched-file `rustfmt --edition 2024`, `git diff --check`, `cargo metadata
  --locked --no-deps`, and the module-control-plane write-path plus lifecycle
  bypass guards. Server warnings remain outside this slice; no workspace-wide
  compile or test suite is claimed.
- The focused remote-transition regression also passed after the owner
  classified a runner-mismatched remote lease as permission denial rather than
  a lifecycle conflict. Both remote HTTP adapters preserve that canonical
  category/code contract.

### 2026-08-02 federated-registry freshness slice

- Passed touched-file `rustfmt --edition 2024`, `git diff --check`, the module
  control-plane owner guard, and
  `verify-marketplace-registry-freshness.mjs`.
- The focused Rust test and final metadata result are recorded after the
  bounded verification step; no full compile or test suite was run.

### 2026-08-02 module-build isolation bypass closure

- Passed touched-file `rustfmt --edition 2024`, `git diff --check`,
  `cargo metadata --no-deps`, and
  `verify-module-build-worker-isolation.mjs`.
- The runtime portion of `verify-worker-runtime-policy.mjs` now passes: shared
  global admission, permit-free readiness, graceful shutdown, and
  cancellation-safe worker subprocesses are composed. Default gate mode remains
  red only because its CI workflow registration requires separate explicit
  authorization. Two focused `rustok-worker-transport` admission tests pass.
  The targeted `rustok-verification-transport` crate test exceeded its bounded
  60-second dependency-compilation window and was terminated without a result;
  no full compile or test suite was run.

### 2026-08-02 production publication-evidence slice

- Passed touched-file `rustfmt --edition 2024`, `git diff --check`,
  `cargo metadata --no-deps`, and the module control-plane, authoring, and source
  archive Node guardrails.
- Three focused Rust test invocations exceeded their bounded 60-second
  dependency-compilation windows and were terminated without a result. They do
  not establish compile or runtime test evidence. No full compile or test suite
  was run.

### 2026-08-02 source-manifest and authoring slice

- Passed touched-file `rustfmt --edition 2024` and `git diff --check`.
- Passed `cargo metadata --no-deps` and generated CLI registry freshness.
- Passed the module build-worker isolation, SDK WIT, canonical template, and
  module authoring CLI Node guardrails.
- Narrow Rust tests for source-manifest finalization and CLI provider/dry-run
  behavior each exceeded the 60-second dependency-compilation limit and were
  terminated without a result. They do not establish compile or runtime test
  evidence. No full compile or test suite was run.
- The owner-backed publish extension passed four focused authoring tests and
  five focused current-bundle validation tests. The CLI provider test again
  exceeded its bounded 60-second dependency-compilation window and was
  terminated without a result. `rustfmt --edition 2024`,
  `cargo metadata --no-deps`, and the authoring boundary guard passed; no full
  compile or test suite was run.

### 2026-07-26 artifact-data quota closure

The owner data broker now applies a host-selected `ArtifactDataQuotaPolicy`
after exact installation/capability resolution. Structured and object writes
enforce projected namespace-wide count/byte limits under the lifecycle lock;
batch rollback, replacement accounting, logical-delete capacity release,
active upload-session/staging aggregation, and guarded restore limits have
focused regression coverage. The targeted `data::tests` set passes 20 tests,
and the quota filter passes four tests including the hard-ceiling policy and restore-manifest unit
case. Touched Rust files pass edition-2024 `rustfmt --check`; no workspace-wide
compile or test claim is made.
The final Phase 3 composition slice registers the production logical-secret
route and adds a durable-state policy test covering successful authorization,
stale policy scope, foreign installation identity, inactive lifecycle, and
grant removal. Phase 3 is complete; MCP server-alias invocation remains a
separate owner-integration item.

### 2026-07-22 quality and isolation audit

The focused owner profile was rechecked after the marketplace and lifecycle
cutovers. `rustok-api/runtime`, `rustok-runtime`, and both standalone/default
`rustok-modules` library profiles compile; the API `server` feature also
compiles. Unit evidence is 25 `rustok-api` tests, 3 `rustok-runtime` tests, and
152 `rustok-modules` tests, all passing with incremental compilation disabled.
The owner dependency tree contains no AI, product, commerce, MCP, Alloy,
Leptos, Axum, or Async-GraphQL packages. The repository guard additionally
checks owner imports and concrete admin transport SQL/filesystem/hash/build
planning bypasses. Direct admin build reads and rollback are now routed through
the host-composed `rustok_build::SharedBuildControl`,
with the server retaining event-aware rollback composition. That port now
returns typed framework-neutral build/release snapshots from `rustok-api`;
`rustok-build` alone maps persistence models, while GraphQL and native admin
consume the same facts. Remaining Phase 7 work covers canonical transport
errors, parity fixtures, and the other resolver families.

### 2026-07-22 cross-boundary error audit

The edition-2024 workspace was rechecked after the owner-neutral product and
inventory projections, the SHA-256 helper migration required by `sha2` 0.11,
and the admin governance lifecycle mapper changes. Targeted `cargo check`
passed for `rustok-forum`, `rustok-pricing`, `rustok-commerce`,
`rustok-groups`, `rustok-server --no-default-features`, and
`rustok-admin --no-default-features --features ssr` (warnings only). The three
focused domain tests in `rustok-groups`, including the SHA-256 encoding
regression test, passed individually. The module
control-plane write-path guard, `git diff --check`, and `cargo metadata
--no-deps` also passed. No workspace-wide compile or test claim is made.

- Restore a crate-wide `cargo fmt -p rustok-modules -- --check` baseline; the
  current formatter reports pre-existing drift across owner source and migration
  files, so cycle fixes format only their touched Rust files until that mechanical
  cleanup is isolated.
- Artifact descriptor, executor selection, lineage, and immutable-release tests.
- OCI identity, media type, digest, signature, SBOM, and provenance tests.
- Tenant RLS, lifecycle, Core/Optional, dependency, revision, idempotency,
  recovery, and rollback tests.
- Composition CAS plus build enqueue atomicity tests.
- Governance state-machine/property tests.
- Add forward database constraints for registry translation ownership and
  default-locale integrity during the foundation migration wave; the owner
  publication boundary already fails closed on invalid or missing default rows.
- GraphQL/native parity integration evidence through host adapters.
- Repository guardrail proving that this crate owns production writes.
- Artifact-only definition/lifecycle/binding tests with no compile-time registry
  entry, CAS outage/cache tests, dependency-lock tests, namespaced data tests,
  and multi-node reconciliation/outbox replay tests.

## Completion Condition

This local plan is complete when every module control-plane operation is owned
here, all server/admin callers use the owner facade, artifact build/publication
and admission are verifiable, and no replaced server/admin backend path remains.

## Update Rules

Update this plan, the central plan, module registry, and affected consumer plans
in the same change whenever identity, lifecycle, marketplace, build, trust,
installation, sandbox admission, or promotion semantics change.

## Periodic release verification handoff

- Cycle: `cycle-001`
- Status: `completed`
- Last verified at (UTC): `2026-07-20`
- Scope inspected: `rustok-modules` Core ownership, manifests, control-plane contracts, migrations, RBAC, cache/index/event/outbox boundaries, and server composition consumers.
- Findings: `P0=0, P1=2, P2=5, P3=4` (all P1/P2 product defects found in this visit were fixed; formatter and test-fixture debt was recorded or repaired)
- Fixed in this pass: `added PostgreSQL RLS and transaction-local tenant scope for binding idempotency; rejected list continuations outside admitted data/object prefixes; made failed build results reject successful artifact identities; enforced canonical/default registry translations at final publication; made publication prerequisite ordering consistent; routed the Alloy governance handle through ModuleControlPlane; restored marketplace registry rows; repaired stale guards and deterministic fixtures`
- Remaining risks or blockers: `no open P0/P1; PostgreSQL execution of the forward RLS migration and registry translation FK/default-locale constraints remain closing/foundation migration evidence; crate-wide rustfmt still reports pre-existing drift in untouched source`
- Evidence: `target/debug/xtask.exe validate-manifest; target/debug/xtask.exe module test modules; rustok-modules test binary (121 passed); node scripts/verify/verify-runtime-context-invariants.mjs; node scripts/verify/verify-module-control-plane-write-path.mjs; node scripts/verify/verify-oci-registry-transport-policy.mjs; node scripts/verify/verify-module-build-worker-isolation.mjs; scripts/verify/verify-architecture.ps1`
- Next action: `resume the master queue at core/auth; revisit PostgreSQL migration execution and registry translation constraints in the foundation/closing waves`
- Resume command: `target\debug\xtask.exe module test auth`

Current isolated snapshot/restore runtime evidence: the focused
snapshot_intents_and_post_purge_recovery_tests target passed 1/1 using SQLite
and fsynced local object storage. It verifies corruption rejection, retained
holds after failure, exact key reuse on retry, actual restored record/object
content and revisions, index-contract restoration, terminal replay conflicts,
permanent source tombstones, verified target mutation/deletion rejection, and
retention of unresolved copy bytes. Actual collection holds an expired snapshot
while restore is pending, then deletes the source after release while preserving
target bytes. The target does not test post-purge recovery authorization/CAS or
production fences. Windows emitted its existing informational linker warning.

The shared `ArtifactCapabilityScope` now binds exact installed release, tenant,
stable owner, installation, and grant revision without a persistence contract.
MCP and its server invoker consume it and match the complete admitted subject.
Data scope resolution reuses this binding before adding namespace/contract
facts. Secrets now use `ArtifactSecretScope`: exact capability authority plus
the installation's independently persisted `secret_instance_id`. Catalog and
receipt keys use tenant/owner/secret-instance identity; no slug/revision reader
or writer remains. Value use accepts an instance-bound handle and rejects a
transplanted instance or invalid numeric revision. The stateless owner-isolation
fixture and complete-request replay checks pass in secrets 9/9, with the full
owner library passing 308/308. Stateless MCP
runtime verification, real management authorization/revocation fences, and
production secret-use composition remain open.

Current coordinator runtime evidence: artifact_purge_and_recovery_tests passes
1/1 with exact admitted/retired installation lineage, actual structured/object
restore, a sealed non-serving target, independent actor/revision authorization,
corrupted target bytes rejecting CAS without changing the reference, permanent
source tombstones, immutable terminal receipts, and full prepare/cutover replay
after later lifecycle changes. Tests use explicit fixture policies and fsynced
local object storage. Host/native/GraphQL composition, recovery lifecycle outbox
facts, production fences/retention/hold policy, and remaining callers/fixtures
are still open. The default server check passed before the coordinator API
replacement; the fresh default server check and its request permission-ceiling
test now pass. Updated secret/data fixtures pass in the full owner library.
FFA remains not_started; FBA remains boundary_ready.

## Sealed artifact subscription intake (2026-11-01; source only)

The canonical subscription projector/transport now validates registered sealed frames, shares
durable source projection, retains original identity and awaits queue insertion before forwarding.
Root payload representation and queue ownership remain unchanged. Two scoped definitions are
**uncompiled/unrun**. Remaining: compile, actual backend exact/wildcard admission/dedupe,
worker/restart and Outbox/Iggy failure recovery. See the [API](../CRATE_API.md#sealed-artifact-subscription-intake-2026-11-01-source-only).

## Mixed artifact serving policy — 2026-11-27

- Source-wired bounded active installation catalog under tenant RLS using the
  exact dispatch candidate query and common scope selection. Ambiguous or
  invalid selections and native slug collisions fail closed.
- Shared owner capability, security and dependency evidence for lifecycle and
  mixed serving policy; active tenant-enabled installations supply activation
  intent and explicit tenant overrides still deny. Static authorization remains
  independent of sandbox availability.
- HTTP/GraphQL UI, audit, replay and sandbox runtime share an uncached resolver
  using actual configured payload support plus exact observed node readiness.
  Reject effective-policy admissions after a policy revision change.
- Owner selection regression extended; compilation and all tests unrun.
  Reconciliation producer revision parity, request-specific channel/maintenance
  inputs, dependency/node liveness coverage and post-admission races remain
  open. No readiness promotion or atomic sandbox guarantee is claimed.

### Dependency-closure node readiness

- Source-wired the exact active assignment check for the entire effective
  dependency/co-requisite closure, with immutable artifact lock identity and
  policy installation/graph/capability evidence comparisons. Compare the
  durable observed state revision before and after all assignment reads.
- Deny stale/unavailable readiness at both host admission and runtime
  dispatch; distinguish storage errors from policy denials.
- Added pure closure regression for exact match, replaced manifest digest,
  changed capability revision and absent selection; tests unrun.
- The existing singleton platform observed head cannot represent differing
  tenant-specific serving policy revisions simultaneously. Producer parity
  needs an explicit contract change and migration (not a fallback comparison).
  Contextual channel/maintenance inputs, independent liveness/expiry and
  atomic post-admission enforcement remain open.

### Deployment readiness authority separation

- Source-wired owner-derived deployment revision from intent, topology and exact
  assignment identities. Reconstruct it from the converged desired/observed
  set before checking each required node assignment. Tenant policy is an
  independent mandatory authority; no equality between unrelated digests.
- Migration 000094 preserves old rows as legacy (NULL intent); require fresh
  reconciliation, coordinated writer/reader cutover, and new idempotency key.
- Extended owner test with distinct intent/derived digest, legacy marker,
  intent tamper and desired/observed mismatch. Tests and migration unrun;
  real cross-tenant integration, PostgreSQL/RLS and continuous liveness remain
  open. See [ADR](../../../../DECISIONS/2026-11-27-artifact-deployment-readiness-authority.md).

### Execution-bound capability admission

- Source-wired the server-only execution lease and capability broker guard;
  captured direct request evidence shares its invalidation flag across callback
  tasks, remains host-only, and reuses the locked Auth/RBAC permission read.
- Require exact execution/subject/context/binding capability, current tenant
  effective-policy revision and readiness, current installed grant identity;
  check membership after async work. Deadline bounded by wall-clock budget
  and original direct credential expiry. Lifecycle and data-upgrade owner
  dispatch remain distinct from HTTP/command user authority.
- Source tests exercise captured scope across tasks and invalidation, plus
  lease cancellation before launch and before releasing output. Tests unrun.
- No atomic effect commit fence, independent worker liveness guarantee,
  channel/maintenance wiring or forced cancellation of in-flight external
  effects. Standalone non-server executor compositions are not claimed covered.

### SQL capability credential and RBAC fences

- Reuse the original direct credential and binding permission check inside the
  structured-data and event-outbox transaction, with the current owner lock
  order and a deadline check before commit. Prepare the clock before opening
  the transaction. No nested pool checkout for credential authorization.
- Authorize every structured commit, including read results and delete replay;
  source regression exercises rollback and replay denial. Bind the events
  broker to the resolved exact installation and tenant.
- The host lease is still checked on all SQL effects; background work does not
  impersonate users. Full effective-policy/readiness fences, event-outbox
  integration evidence, independent compositions and non-SQL effects remain
  outstanding. Tests and compilation are unrun.
- Source-wired exact active installation and capability grant revalidation on
  the SQL effect transaction using the existing platform/tenant activation
  locks. The lease rejects changed installation facts or grant constraints.
  Selection/grant regression authored; PostgreSQL concurrent lifecycle and
  cross-owner lock-order verification remains outstanding. Full effective
  policy, dependency closure and deployment readiness remain open.
- Source-wired root release security revision in the execution lease and SQL
  fence. Security transitions share the existing platform slug lock, even
  for the implicit clear state. Quarantine/clear invalidates old leases,
  registry unknown denies, and lifecycle calls also check security. SQLite
  and opt-in PostgreSQL first-quarantine lock-wait regressions are authored,
  not run. Registry writers, dependency security and global ordering remain
  outstanding. Coordinate upgrade of security writers and effect consumers.

- Source-wired serving artifact dependency/co-requisite closure capture from the
  existing node readiness traversal. SQL effects acquire all artifact slug
  locks before root locks and compare exact active identities, durable policy
  availability and clear security revisions. Ordinary capability preflight
  compares the same complete artifact closure. Lifecycle retains root-only
  owner admission. Static lifecycle/composition, registry mutation, readiness,
  installation ABA and cross-owner ordering remain open. Source regressions
  authored; compilation and concurrent database verification remain pending.

- Source-wired selection continuity generation on permanent platform/tenant
  slug activation fences (migration 000095). Advance only successful serving
  lifecycle writes and their receipts; no generation renewal on lock-only
  checks, receipt replay or rollback of an uncommitted transaction. Capture
  exact selections and generations in one owner snapshot, compare under
  closure locks for SQL effects and compare fresh closure evidence for
  preflight. Lifecycle retains root-only generation. Tenant mutation does
  not invalidate unrelated tenants; platform mutation conservatively
  invalidates every affected slug lease. Source regressions include actual
  tenant disable/re-enable, receipt replay, rollback and an opt-in PostgreSQL
  lock-wait scenario. Tests, compilation and migration execution remain
  pending. Drain executions, stop old writers and coordinate migration and
  deployment. Static dependency lifecycle/overrides and composition remain
  separate outstanding authority.

- Source-wired tenant lifecycle/override continuity for every visited module
  in the serving closure, including native dependencies reached transitively.
  Capture the canonical aggregate revision and compare optional override
  intent against policy facts on the selection snapshot. Acquire all visited
  platform slug locks in sorted order before SQL checks; artifact tenant
  locks remain ordered per slug. Both override commit paths share the same
  platform fence; existing settings commit fence is reused. Preserve Core
  override semantics, inherited intent and separate lifecycle hook admission.
  Source regression extends mixed closure with first native override, stale
  policy denial and override-clear ABA. No new migration. Tests, compilation,
  concurrent PostgreSQL and cross-owner lock-order evidence remain pending;
  active composition, registry mutations and readiness are not fenced.

- Source-wired active composition identity through the host serving policy
  resolver from the same verified owner manifest (defaults/co-requisites).
  Recheck the revision/hash after closure and readiness derivation and on
  fresh capability preflight; SQL effects take the canonical shared active
  composition row lock after mixed-closure fences. SQLite already has its
  write reservation. Owner CAS replacement and effect admission serialize;
  composition ABA and missing/corrupt state fail closed. Existing lifecycle
  hook admission remains root-only. No additional migration. SQLite owner
  ABA and opt-in PostgreSQL lock-wait tests in both directions added, unrun.
  Cross-owner lock ordering, independent registry/readiness mutation fences,
  contextual channel/maintenance authority, compiled registry consistency
  and end-to-end runtime evidence remain open.

- Source-wired converged deployment head, state revision, owner readiness
  digest and exact node assignment observation revisions into the serving
  closure. One readiness read snapshot and final head comparison; fresh
  preflight compares full evidence. SQL effects take the shared reconciliation
  state row lock after selection fences and before composition, recompute
  digest and verify all required live/observed assignment identities and
  observations. Selection-only fixtures cannot authorize serving effects.
  Existing ledger writers take the exclusive state row lock. SQLite source
  regressions exercise missing dependency/node, changed observation and
  head restoration; opt-in PostgreSQL state-lock tests cover both directions.
  No new migration. Tests/compilation unrun; end-to-end contention, live node
  health, registry and contextual policy authority remain open.

- Registry release FK ordering: migration 000099 adds nonblocking PostgreSQL
  request-parent admission for release INSERT/repoint and request/release
  parent admission for publication, yank and unyank receipts. Existing
  canonical writers retain their parent locks; metadata-only SET NULL
  cascades do not advance release continuity. Missing/invisible parent or
  contention rejects the write. PostgreSQL regression covers both parent
  classes, direct receipt updates, canonical lock reuse, retry and cascade;
  compilation and runtime/migration checks remain pending. Other registry
  review/evidence/validation receipts and cross-owner FK edges remain open.

- Registry validation ordering: job claim (including invalid work-item
  terminalization), remote claim, completion and expired claim requeue now
  lock the request before the child, re-read the exact linked identity and
  use live SQL clock predicates for remote leases. Migration 000100 extends
  nonblocking parent guards to remaining inspected registry request children
  and owner transfer receipts. Metadata-only heartbeat does not add a parent
  lock. Source regressions are authored, unrun. Auth/OAuth/RBAC and other
  cross-owner FK edges, full service contention, runtime and rollout evidence
  remain open.

- Security operation receipt ordering: new quarantine/revoke commands acquire
  the platform slug and exclusive security epoch before receipt reservation,
  matching governed finalization. Before the epoch row, PostgreSQL reserves
  the eventual relation mode with NOWAIT (ROW EXCLUSIVE for writers, ROW SHARE
  for commit readers). A conflicting maintenance relation lock fails early;
  ordinary epoch row waits remain unchanged. Regression sources cover both
  admission orders and rollback, unrun. Completed exact receipts are read after the
  slug fence without taking the epoch; authorization is still checked at
  commit. Missing receipts after unique-key conflict deny admission. An opt-in
  PostgreSQL regression observes actual waits on both earlier fences and
  probes the same receipt key from a separate transaction. No migration;
  compilation and runtime verification are pending, as is the remaining
  cross-owner receipt/FK and global generation lock audit.

- Security receipt key admission: Migration 000106 adds a PostgreSQL nonwaiting transaction advisory gate for
  each global artifact-security receipt UUID, including ordinary INSERT,
  UPDATE and DELETE. New reservations take the receipt relation write mode
  with NOWAIT after the epoch (if needed); replay reads take ACCESS SHARE
  NOWAIT without taking the epoch. A busy key aborts the statement (55P03);
  roll back the entire owner transaction before retrying. SQLite keeps its
  serialized writer. This does not protect arbitrary explicit tuple locks,
  privileged DDL or other receipt tables. Drain old writers for cutover;
  source contention regressions are authored, not executed.

- Registry authority witness integrity: migration 000101 rejects direct witness
  removal, identity changes and non-successor revisions; SQLite additionally
  rejects non-integer storage and replacement of an existing witness even
  without recursive delete triggers. PostgreSQL release mutation checks
  nonblocking relation and witness row locks, and raw witness DML takes the
  same nonblocking slug gate. No destructive repair of existing corrupt
  SQLite state; drain writers for coordinated upgrade. SQLite and opt-in
  PostgreSQL regressions authored; compilation, migration execution and
  contention evidence remain pending. Privileged DDL/restore and remaining
  cross-owner lock ordering are not covered by this change.

- Registry witness effect integrity: migration `m20261201_000218_require_registry_witness_effect` verifies actual fence creation and witness advancement, rejects suppressed effects and incomplete PostgreSQL RLS visibility, and validates extant release witnesses at cutover without repair. SQLite and opt-in PostgreSQL regression sources cover suppressed insert/update/delete effects and successful replay of release lifecycle changes. Execution pending.

- Activation scope fence ordering: migration `m20261201_000220_fence_all_activation_scopes` extends the platform advisory gate to raw tenant fence births/updates. Canonical UPSERT reserves ROW EXCLUSIVE and any existing row with NOWAIT; active RLS denies. Normal advisory serialization remains, SQLite unchanged. PostgreSQL source regression covers late relation/tuple contention and raw tenant fence birth/update; execution pending.
- Durable security epoch integrity: migration 000102 validates the existing
  singleton under writer admission, rejects ordinary SQL reset/removal/reinsert,
  non-successor updates and metadata-only changes. Exact unchanged updates
  preserve SQLite writer reservation. No reseed or destructive downgrade.
  SQLite and opt-in PostgreSQL regressions cover rollback, stale epoch rejection,
  invalid baselines and concurrent commit admission; compilation and runtime
  checks remain unrun. Privileged restore and remaining global lock edges are
  not covered.

### Lifecycle cursor continuity integrity

The tenant `module.lifecycle` cursor is durable security authority, not
disposable consumer progress. The Modules migration prevents ordinary DML
from deleting, replacing, moving or resetting that cursor, including SQLite
implicit REPLACE deletes through rowid or alternate UUID representations.
New lifecycle cursors start at zero with no digest; existing legacy
sequence-zero digests are preserved. An advance requires the exact next
integer sequence and a different valid digest. Exact no-op writes remain
legal. PostgreSQL TRUNCATE is rejected for the cursor table because it would
bypass per-row history; other consumers retain normal row mutation semantics.
Install with old writers drained, validate existing rows and reject
inconsistent identity/sequence evidence rather than reconstruct history.
Lifecycle cursors persist even after tenant removal; do not reuse tenant IDs.
The owner cursor remains the source of truth. No new generation table.
This does not couple direct tenant_modules edits to the cursor or prove that
a manually supplied successor digest describes the current policy; the
existing content observation remains necessary. Privileged DDL, restores
and pre-cutover lost history are not covered. Source regressions unrun.

### Private object read bound

The direct sandbox object broker now reuses the existing snapshot/restore
verified-object reader. The sandbox metadata limit remains unchanged; the
provider's response metadata must match the committed size before allocation,
and streamed chunks cannot extend the accumulated body beyond that size.
The exact digest is verified before returning bytes. Integrity failures keep
the broker's ObjectIntegrity contract and never mutate owner metadata or
repair storage. Source regression covers oversized, truncated and same-size
changed provider objects, followed by a valid read; execution pending.

### CAS read size integrity

CAS publication and legacy-copy verification now use one streamed reader.
Where staging or copy metadata supplies an exact committed size, reject
provider size drift before buffering. Every read rejects excess/truncated
bodies, uses fallible incremental allocation, and verifies SHA-256 before
returning bytes. Ordinary digest-only and assignment reads still have no
independently committed size and rely on response metadata for this bound;
this is not an absolute memory cap. Admission limits remain configurable;
no new global limit or public API is introduced. Failed staging verification
preserves the staging object and never publishes a digest. Regression source
covers size and same-size digest drift, preservation and successful retry;
execution pending.

Registry consumer review: HTTP local/body delivery and independent validation
worker reuse the Modules owner's bounded publish-artifact reader. The existing
2 MiB bundle envelope and exact owner size constrain the response before
buffering; SHA-256 is checked before delivery. Alloy retains its separate 1 MiB
workspace validation. Signed delivery checks the envelope and HEAD size but
cannot attest the downloaded body. Upload replay retains streaming comparison
against existing input without allocating a second body. Source tests unrun.

CAS prefix admission now delegates to the canonical Storage digest-key
constructor rather than maintaining a separate namespace grammar. Existing
outer-slash normalization is preserved; invalid/reserved namespaces fail at
construction rather than on the first object operation. Regression unrun.

### Bounded lifecycle recovery diagnostics

Recovery detail and list reads no longer resolve the active composition.
Modules scopes the operation lookup to the tenant before reading evidence.
The owner applies the list limit in SQL and loads the selected override
evidence in one batch in the same snapshot. GraphQL and both admin clients
keep the same contract; recovery writes still require their existing fences
and evidence. No migration or new subsystem. Regression execution pending.
