# Translation module contract

## Purpose

Translation is a required Core module and the tenant translation control plane.
It is always available to the tenant lifecycle; RBAC and owner locale policies
still govern access. Manual workflows do not require AI. It coordinates
work while each domain owner remains authoritative for localized business data.

## Responsibility Zone

The module owns inventory projections, provider checkpoints, translation jobs,
proposals, review and approval state, assignments, quality evidence, translation
memory, glossaries, bounded direct interchange and private artifact lifecycle,
and owner-application receipts.
It also owns the provider-neutral `MachineTranslationPort` SPI and bounded
request/result evidence. AI routing and inference remain outside this module.
Machine requests carry glossary or Translation Memory context only as an exact
digest-bound non-empty projection; empty subsets carry no binding, so replay
and recovery cannot substitute context.
Every machine-translation packet is at least `tenant_private`, including a
batch of public units, because the packet contains tenant-scoped resource
identity and may carry glossary, memory, style, or evidence context. Personal
and sensitive units raise its classification. The AI-owned provider policy
enforces that classification before routing, reservation, and external egress.

The implemented persistence foundation owns:

- `translation_inventory_resources`;
- `translation_provider_checkpoints`;
- `translation_policies`;
- `translation_policy_receipts`;
- `translation_glossaries`;
- `translation_glossary_terms`;
- `translation_glossary_receipts`;
- `translation_memory_entries`;
- `translation_jobs`;
- `translation_job_items`;
- `translation_proposals`;
- `translation_item_assignments`;
- `translation_job_cancellations`;
- `translation_job_progress`;
- `translation_item_retries`;
- `translation_apply_operations`;
- `translation_apply_recoveries`;
- `translation_apply_receipts`;
- `translation_machine_operations`;
- `translation_machine_memory_bindings`;
- `translation_machine_cancellations`;
- `translation_machine_recoveries`;
- `translation_exchange_jobs`;
- bounded provider change-cursor synchronization with optimistic checkpoint
  revision protection, provider-identity isolation, and cursor-progress
  validation;
- bounded full-rescan recovery that atomically replaces one provider's
  inventory only while the exact drained checkpoint remains unchanged. Sparse
  advancing change pages do not terminate the drain; change-page overflow,
  baseline cursor cycles, conflicting duplicate observations and excessive
  baseline pages fail closed. Initial checkpoint creation and projection writes
  share one transaction; SQLite acquires its writer lock before reading the
  checkpoint in both mutation paths;
- file-backed inventory concurrency where independent database pools read one
  checkpoint revision and converge on one update plus one typed conflict, and
  separate-process outage recovery that resumes cursor sync before an atomic
  full-rescan;
- actor-bound idempotent job creation, item admission, proposal save, submission,
  and approval. Completed job creation replays before mutable locale/glossary
  admission; an item insert that loses the idempotency reservation returns the
  winning record without changing job revision or progress. Item and submission
  request digests bind actor kind and identity; previously stored actor-unbound
  digests cannot be safely replayed and fail closed. The audited internal machine
  recovery path retains its explicit cross-actor save recovery semantics;
- job-aggregate mutation order: acquire the tenant-scoped job row before item,
  proposal, assignment, cancellation, retry, apply settlement, or progress
  writes. The lock preserves the public job revision; item CAS remains the
  mutation precondition. Cancellation reads its item set under the job lock;
  terminal detection and progress rebuilding share the same serialization
  boundary. Machine admission also locks the job before inserting its operation
  and pins, rechecking job state, item revision, source digest and assignment.
  Provider calls remain outside the transaction;
- owner-provider-backed immutable item snapshots
  with request hashes and job revision CAS. Admission rejects mismatched owner
  locale pairs; content-bearing reads verify the stored digest, full resource
  identity (including subresource), immutable source revision, and job locale pair
  before QA, machine export, interchange, or memory ingestion. Current resource
  and target revisions may advance on successful apply without changing the
  immutable source snapshot;
- tenant-scoped glossary metadata and lifecycle CAS, durable actor-bound
  idempotency receipts, bounded concept/variant validation, and append-only term
  rows whose revision windows preserve every job-readable terminology snapshot;
- immutable optional job bindings to an active, current glossary revision with
  the same source/target locale pair;
- approved-and-applied translation-memory ingestion in the owner-apply
  transaction. The default policy admits only user-reviewed public or
  tenant-private owner fields, rejects `und`, and preserves proposal/reviewer/
  resource/apply-receipt provenance;
- bounded tenant-scoped exact and contextual-fuzzy memory lookup with Unicode
  normalization and explainable deterministic basis-point scoring. Indexed
  exact matches are selected independently of the recent fuzzy candidate
  window, preserving context and identity tie-breakers. Lookup admits only
  public or tenant-private entries; machine lookup and replay require the same
  field binding. Pin registration locks eligible memory rows in stable identity
  order and verifies the exported text, locale pair, field, and source hash
  before committing the operation and its pins;
- bounded owner-aware job interchange. Export carries immutable
  owner/resource/revision/hash evidence and only public or tenant-private
  non-excluded fields. Import is atomic per item, rejects stale source digests
  and ineligible fields, and creates an `import` proposal only through
  canonical owner validation and deterministic QA;
- tenant-scoped object-storage interchange artifacts. Bounded documents
  live at private object keys in a canonical camel-case wire format;
  lifecycle metadata records checksum, byte length, actor/idempotency binding,
  a short exclusive import-processing lease,
  expiry/deletion, and aggregate import outcomes. Read and list never run
  cleanup: they hide expired bytes immediately, and an inclusive list shows
  the effective expired status before the worker records cleanup. Reads
  require a published snapshot and verify size and checksum on the object
  actually returned. Export replays return the original
  published artifact even if the job changes; an unfinished export can
  publish only bytes matching the original length and checksum. Import
  documents must match the job's source and target locales and contain unique
  item IDs and field keys per item. A module-owned runtime worker clears
  expired artifact content independently of later tenant requests. Missing
  storage fails closed, and concurrent import retries fail retryably instead of
  running twice. A temporary owner failure does not complete the report:
  retry with the same processing key to resume without duplicating proposals
  already committed for earlier items. The writer reserves the artifact row
  before the bounded object PUT; expiry must commit its terminal row
  transition before clearing bytes. The writer rechecks expiry after
  acquiring the row and after the PUT. New keys additionally use the
  storage-side fence described below;
- revision-guarded memory retention, legal hold, tombstone, and purge with
  actor-bound durable idempotency receipts. Tombstoned entries are excluded
  from lookup, while purge preserves content-free operation evidence. Owner
  `Deleted` observations atomically add content-free lifecycle evidence during
  inventory synchronization, even when a later observation in the same page
  restores the resource to an active state. The first explicit deletion per
  identity is retained independently of the final inventory observation. The module-owned runtime worker automatically
  tombstones expired or owner-deleted entries and purges them after a 24-hour
  grace period, while excluding legal hold and machine-operation pins.
  File-backed evidence verifies concurrent independent replica pools converge
  on one revision and receipt, and separate processes reclaim post-claim work
  across tombstone and purge restarts;
- owner-validated proposal drafts, review submission, and approval transitions
  with operation-specific idempotency bindings, item revision CAS, persisted QA
  evidence, and translator/reviewer separation. The review queue reads item
  and current proposal in one tenant-scoped statement. Failed QA evidence can
  be persisted only while the same item revision and review stage are current;
  a late rejection cannot replace accepted evidence. Public direct proposal save
  accepts manual and user-selected memory origins only; AI and import provenance
  is assigned by the dedicated internal machine and validated interchange paths.
  GraphQL and native transport share this service-level guard;
- revisioned required-target-locale policy validated against the current
  Tenant-owned enabled-locale projection. Writes use expected-revision CAS,
  actor-bound durable idempotency receipts, and retain the exact Tenant locale
  policy revision used for validation;
- deterministic platform QA on save, submission, and approval, combined with
  typed owner warnings/errors. Blocking rules cover lifecycle, required fields,
  empty required values, maximum character counts, excluded fields,
  protected-token multiplicity, owner-declared whitespace shape, forbidden
  glossary terms, missing preferred terms, and changed do-not-translate terms.
  Allowed non-preferred terms produce warnings. Glossary admission and matching
  share NFC canonical equivalence and Unicode lowercase comparison; whole-word
  matching treats combining marks and underscores as word constituents. Original
  term spelling remains unchanged. QA binds the patch identity, locales, revisions,
  and field source hashes to the snapshot. Submit, approve, and apply reject a
  mismatched persisted proposal digest or source hash before an owner call.
  Every pass reads the immutable historical glossary revision captured by the job;
- durable owner-apply intents that preserve the exact approved patch before the
  external call, reconcile retryable unknown outcomes under the same actor and
  idempotency key, and transition to `applied` only with a validated stable
  owner receipt;
- lease-guarded operator recovery that requires Translation Manage and Publish,
  persists the recovery actor, reason, request binding, and observed attempt
  count before owner invocation, and cannot steal an unexpired apply lease;
- actor-bound, idempotent assignment commands with expected item revision CAS,
  append-only audit history, and assignee enforcement on draft and submit;
- job cancellation with a mandatory audited reason, expected job revision,
  per-item CAS, applied/excluded preservation, and a fail-closed guard while any
  owner apply outcome or registered/saving machine operation remains unresolved.
  Operators must explicitly cancel a registered machine operation or settle a
  saving operation through recovery before cancelling its job;
- automatic successful job completion only after every item reaches
  `applied`, `excluded`, or `cancelled`, with `conflict`, `stale`, and
  `blocked` remaining visibly incomplete;
- actor-bound explicit retry from `blocked` to the existing approved proposal,
  with an append-only private reason and no blind retry for stale owner
  revisions or conflicts;
- a content-free per-job progress projection covering workflow states,
  assignments, required/optional units, approved/applied units, completed
  resources, and character workload. Workflow mutations refresh it
  transactionally, and `TranslationProgressService::rebuild_job_progress`
  repairs it from source snapshots, current proposals, and owner receipts;
- provider-level exact-locale progress through the neutral owner SPI.
  `TranslationProgressService::read_provider_progress` validates owner facts
  and compares the owner cursor with the tenant/provider inventory checkpoint,
  exposing only truthful `current`, `behind`, or `unknown` freshness. Opaque
  cursors are never treated as numeric distances;
- required-target progress that reads the Translation policy, omits the current
  source locale, sums every required source/target provider fact with checked
  arithmetic, and reports the worst target freshness. It uses one inventory
  checkpoint for all targets and returns a retryable error instead of totals
  when owner cursors disagree between locales;
- typed content-free workflow events for job, assignment, proposal, apply, and
  recovery transitions, including job completion and explicit item retry,
  published through the selected Events writer in the same transaction as
  their state change;
- content-free machine-operation status and stable-key provider cancellation.
  Local cancellation, its receipt, and memory-pin release commit atomically
  before any remote cancellation. Pending provider evidence can be retried
  with the same receipt; concurrent observations cannot overwrite terminal
  evidence. Status and cancellation are routed only to the registered adapter;
  generation and recovery additionally require the original adapter policy.
  One actor/idempotency-bound recovery receipt is allowed per operation. Recovery is
  accepted only for the exact observed `saving` revision, revalidates the
  original generation command and reconstructed request digest, retrieves only
  an already completed provider result whose content-free execution binding
  matches that exact batch, and resumes canonical proposal save without another
  billable translation call. Retrying the original generation key while in
  `saving` also uses result recovery, not `translate_batch`; it retains normal
  assignment enforcement and does not create an operator recovery receipt.
  A missing completed result preserves the saving state and memory pins.
  Concurrent proposal saves resolve the idempotency winner under the job lock
  before attempting the unique proposal revision.

File-backed separate-process evidence closes the original runtime before
recovery and covers both durable `saving` states: no proposal persisted yet,
and the canonical proposal already persisted while operation completion was
interrupted. Both paths produce one proposal and one audit receipt, release
memory pins on completion, preserve an already persisted proposal identity, and
make terminal replay provider-free.

Inventory rows never copy source or translated field values. Source text is
stored only in workflow item snapshots with an explicit job/tenant boundary;
owner tables remain canonical.

### Interchange storage cutover and retention

New artifacts use the private `translation-exchange/objects/` namespace.
The backend must implement atomic create-only PUT and atomic replacement.
Expiry replaces the content with a zero-byte marker at the same key; it does
not delete that key. `storage_deleted_at` is recorded only after HEAD observes
a zero-byte marker, or NotFound for a legacy delete, not merely a successful
mutation acknowledgement. A failed or inconclusive observation leaves cleanup
eligible for retry. Concurrent cleanup cannot overwrite an existing completion
timestamp. This is a point-in-time observation, not a provider durability
guarantee or a physical absence claim for a marker. Retrying an interrupted create verifies
the existing document against the registered length and checksum before
publishing it. Fresh PUT acknowledgements also require verified document
readback before the row becomes ready. GET metadata and range must match the
registered length; the body is collected incrementally, rejecting an excess
chunk before copying it and a short stream before parsing. The owner buffer
is bounded by the registered length and the 8 MiB artifact cap, independently
of GET headers; transport-level chunk allocation remains backend-owned.
Read, write and expiry validate the
exact canonical key derived from the recorded tenant, artifact ID, creation
date and supported namespace. Noncanonical legacy metadata fails closed and
needs operator repair; it is never rewritten automatically. Expiry also
binds the selected key to the database transition and completion. The bounded
cleanup scan orders due rows by their existing `updated_at`, expiry and ID;
failed attempts advance the timestamp, including invalid-key observations
that leave lifecycle state and bytes untouched. The worker reports pending
cleanup as retryable; an unrelated foreground command skips an invalid
expired row rather than failing, while database errors still propagate.
The foreign-key and queue-rotation regressions cover isolation (not executed).

Drain all older application instances and expiry workers before enabling
instances that issue new keys. Older workers do not recognize markers as
fences. Existing `translation/objects/` artifacts keep physical-delete
cleanup; the new fence does not retroactively protect their outstanding PUTs.
Run the [live S3 conformance probe](../../../utils/rustok-storage/docs/README.md#production-operations-and-recovery)
against the target endpoint and bucket before production. Do not apply a
current-object expiry policy to the new namespace
or remove markers while a write may still arrive. Where the bucket keeps
object versions, configure noncurrent-version expiration in accordance with
the artifact retention and recovery policy; replacing the current object does
not purge older versions.

## Observability

Translation owns a lazily registered `rustok_translation_*` collector in the
single process telemetry registry. It reports content-free provider operation
availability and latency, observed checkpoint freshness and age, workflow
apply attempts/replays/owner-error categories, Translation Memory strongest
match kind, QA warning/error family, and interchange artifact operation,
size, aggregate import outcome, rejection category, and expiry-cleanup result.
The observer creates matching `tracing` spans for provider, workflow, and
interchange boundaries.

Every label is selected from a fixed module enum. No metric or trace field
contains a tenant, actor, job, item, resource, object key, opaque cursor,
locale, source/translated value, glossary term, or arbitrary provider error
code. Checkpoint age is an elapsed-time observation only; opaque cursors are
never interpreted as numeric lag or distance.

System-health metrics intentionally do not provide a cross-tenant job-state
gauge. `TranslationProgressService` remains the canonical tenant-authorized
content-progress surface, while its aggregate counts are emitted only as
content-free trace fields. Broker-backed event-consumer lag remains owned by
the runtime consumer/outbox observer and must be derived from a durable
partition checkpoint, not event age or a Translation cursor.

## Integration

Owner modules register `TranslationTargetProvider` implementations through
`ModuleRuntimeExtensions`. The module consumes the resulting
`TranslationTargetRegistry`; missing providers and missing capabilities fail
explicitly.

Translation policy and job creation consume
`rustok_api::LocalePolicyPort`. The GraphQL and native admin
composition require the host-selected provider and fail explicitly when it is
missing; neither constructs a Tenant runtime fallback. Translation never reads
`tenant_locales`; disabled source/target job locales fail before persistence,
and a stored required-target policy becomes explicitly stale when its bound
Tenant locale-policy revision changes. Stale policy remains readable with its
CAS revision and disabled-locale evidence, while required-target progress fails
closed until an authorized replacement revalidates it.

Registered pilot aggregates are `media/asset`, `taxonomy/term`,
`navigation/menu`, `pages/page_metadata`, and `modules/static_settings`.
Canonical Blog Category copy is not a separate Translation aggregate: Blog
binds its categories to same-ID Taxonomy Category terms, so exact Category
`name`, review-only `slug`, optional `description`, revision, apply, and
change-cursor behavior are supplied only by `taxonomy/term`. The former
`blog/category` provider, Blog Category Translation change journal, and
Blog-local Category translation storage are retired and must not be recreated
as a control-plane apply path.

Translation never reads owner tables directly: each registered owner supplies
exact target facts and an opaque owner cursor. Media counts source-eligible
active assets in a stable change window; Taxonomy counts active terms including
Category terms consumed by Blog; Navigation counts only full exact menu
aggregates; Pages counts active Pages with an exact source metadata row;
Settings counts only owner-admitted localized static fields and exposes exact
source/target snapshots, progress, bounded changes, validation, and apply through
public Settings services. Navigation exposes a required menu name plus one
required exact title per menu item; Pages exposes title, review-only slug, and
optional SEO metadata. Runtime locale fallback does not contribute to any
aggregate. Production enablement continues to require the documented
provider-specific database evidence; Blog Category does not add a second
provider evidence gate beyond the canonical Taxonomy owner.

`rustok-translation-targets` remains a separate Cargo package even if its
physical directory is later moved under `crates/modules/rustok-translation/`. This
preserves the dependency direction: owners may depend on the neutral SPI but
must never depend on the Translation control-plane crate.

Owner providers authorize every apply caller. Their idempotency request hash is
actor-neutral and binds the tenant, operation kind, exact patch, and original
mutation key. This lets a separately authorized recovery operator reconcile an
unknown owner outcome without creating a second write identity; recovery audit
and authorization remain actor-specific in the Translation control plane.

`TranslationWorkflowService` requires `TransactionalEventBus`. A publication
failure rolls back the local workflow mutation. If the owner call already
completed, durable apply reconciliation retries the same owner mutation identity before recording the
Translation receipt and completion event. Blank provider error codes are
replaced with a bounded fallback before durable failure publication; invalid
metadata must not prevent lease release. Job completion telemetry is emitted
only after the enclosing transaction commits.

Every provider patch-validation response must carry typed warning/error
severity and have acceptance consistent with that severity. Template-aware
owners publish an explicit protected-token ledger in each field snapshot;
Translation compares exact token multiplicity without guessing placeholder
syntax.

The module manifest publishes `graphql::TranslationQuery` and
`graphql::TranslationMutation`. The GraphQL surface exposes target discovery,
policy, versioned glossary list/read/create/update/term replacement/lifecycle,
Translation Memory list/read/exact-or-contextual lookup and
retention/tombstone/purge lifecycle, job and provider progress, inventory
synchronization/rebuild, and the implemented workflow commands. Job creation
accepts an optional immutable glossary revision binding. Authentication,
tenant, locale, permission claims, deadlines, and caller-supplied idempotency
keys are converted into the same transport-neutral `PortContext` used by
native adapters. Runtime data is materialized by
`graphql_runtime::attach_schema_data`; owner modules remain visible only
through the neutral registry. The optional `StorageRuntime` is used only for
the private interchange artifact lifecycle; its absence fails that lifecycle
closed without creating an in-memory fallback.

The module-owned `rustok-translation-admin` package defines a single typed
operation/response boundary over that service contract. SSR/hydrate selects a
native `#[server]` adapter backed by `HostRuntimeContext`; CSR/headless selects
the `rustok-graphql` adapter. The native endpoint reuses host auth, tenant,
locale, permission, deadline, and idempotency evidence and never reads an owner
table. Both adapters share Translation's redacted public-error classification.
Its six-tab Leptos `core/transport/ui` workbench is manifest-mounted in
`apps/admin`; the matching `@rustok/translation-admin` package is mounted by
the Next host through a thin client wrapper and uses the same 49-operation
GraphQL contract. The Workflow surface includes a non-billable conservative
machine-translation estimate derived from AI-owned tenant routing and immutable
price snapshots before proposal generation, along with generation, status,
cancellation, and recovery controls. It also provides revision-guarded
assignment/unassignment, bounded reviewer queue and workload reads, private
append-only job/item workflow notes, blocked-item retry, job cancellation, and
owner-apply recovery. Notes are bounded and resolution-revision-guarded; their
bodies remain out of Translation Memory, machine requests, owner application,
and event bodies. The Jobs surface provides
bounded immutable snapshot export and atomic per-item import through canonical
QA, plus private object-storage artifact create/list/read/store/process with a
5-minute to 7-day lifetime, size/checksum validation, and aggregate conflict
reports. Both clients use `memory_entry_id` for explicit memory selection and
never auto-select the first entry.

## Verification

- `cargo check -p rustok-translation`
- `cargo test -p rustok-translation`
- `cargo test -p rustok-translation --features graphql`
- `cargo test -p rustok-translation-admin`
- `cargo check -p rustok-translation-admin --features ssr`
- `cargo xtask module validate translation`
- `cargo xtask validate-manifest`
- `npm run verify:translation:admin-boundary`

### Provider change-cursor coverage

The shared PostgreSQL replay assertion in `rustok_test_utils::translation`
covers the 26 target identities marked `registered` in the
[Translation surface registry](../../../../docs/modules/translation-surfaces.json).
It checks opaque checkpoint advancement and identical replay order across
page sizes. Producer-specific late-commit scenarios remain separate. A test
wired into this suite is not evidence that it passed or that a pilot is ready.

- Taxonomy `term`: `rustok-taxonomy` integration test `translation_target_postgres`.
- Product `category_seo` and `variant_attribute_value`: `rustok-product` integration
  test `postgres_migrations`, scenario
  `product_schema_translation_cursors_preserve_late_commits_in_every_stream`.
- Settings `static_settings`: server integration test
  `static_settings_translation_target_postgres` with `mod-translation`; runs
  the real provider against a localized package manifest isolated to a child process.
- The legacy Product `option` target was retired. Translate canonical option
  labels through `product/attribute` as `option:<id>` fields. The Product
  Attribute PostgreSQL test checks that the owner reads the translated labels.

## Related Documents

- [Implementation plan](implementation-plan.md)
- [Translation public error safety](./translation-public-error-safety.md)
- [Translation event consumer lag prerequisite](./translation-event-consumer-lag-prerequisite.md)
- [Translation settings localization prerequisite](./translation-settings-localization-prerequisite.md)
- [Central translation plan](../../../../docs/modules/translation-implementation-plan.md)
- [Translation surface registry](../../../../docs/modules/translation-surfaces.json)
- [Module authoring guide](../../../../docs/modules/module-authoring.md)


## Restored interchange reference verification

For an isolated restore, run the owner diagnostic on the explicitly selected
tenant with all database/Storage writes and mount changes fenced:

```sh
DATABASE_URL=<isolated-target-url> rustok-translation-verify-references \
  --writers-drained --tenant-id <uuid> --storage-root <verified-existing-local-root>
```

This owner executable uses the same typed
`verify_interchange_storage_references` implementation as an offline caller.
It reads the Translation owner's rows in bounded keyset pages inside a
read-only PostgreSQL snapshot, checks each job/tenant, exact canonical
object identity and the persisted length, checksum, schema and job locale
pair of the published document. This is not a Storage LIST: missing
referenced objects are detected. A confirmed expired fenced object must be
the original zero-byte marker; a confirmed legacy deletion must be absent.
Unconfirmed publication, processing or cleanup is reported as unresolved;
no expiry, import, provider call, deletion or repair is run. The report
contains bounded counts, tenant and Unix Local root device/inode; match the
placement to the archive's separate verified root. An empty scope does not
prove the tenant exists. The diagnostic fails nonzero on disagreement or
unknown state; it neither authenticates the selected target nor authorizes
serving. Current operation authority, all-owner/tenant coverage, external
effects and restoration of worker admission remain independent gates.
[Run 51999524233](https://github.com/RusTokRs/RusTok/actions/runs/51999524233) on `63b97123`
passed the exact PostgreSQL 16 owner test and actual offline binary:
two tenants, missing/corrupt published bytes, unresolved publication and
confirmed zero marker/missing marker, no repair. The previous nineteen
targeted tests and stock CLI checks also passed.
On an isolated PostgreSQL target the owner now also emits
`recovery_observation` with physical DB identity and exact journal digest
under the canonical transaction writer fence, tenant, root device/inode,
and verified outcome. SQLite fixtures do not emit recovery evidence.
The observation is diagnostic and unsigned; it must be joined to the
reviewed recovery target and current independently admitted authority.
[Run 52002944410](https://github.com/RusTokRs/RusTok/actions/runs/52002944410) verified the bound owner observation on actual PostgreSQL 16.
