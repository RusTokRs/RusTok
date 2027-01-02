---
id: doc://docs/standards/logic-hygiene-patterns.md
doc_type: standard
status: active
owner: platform-architecture
canonical_for:
  - domain-logic-patterns
  - anti-slop-remediation
language: markdown
---

# RusToK — Domain Logic, Invariant Integrity, and Anti-Slop Patterns

This standard catalogs patterns and anti-patterns for RusToK. The evidence
inventory below identifies confirmed cases. Other entries are review guidance
until an actual owner path and its behavior have been verified. Illustrative
snippets describe techniques and must be checked against the owner's contract.
Doctor findings are candidates whose impact and confidence are reported separately.
Run [Doctor coverage](#doctor-coverage) for the current detection mode of every
pattern ID in this file. The examples below apply whether the rule has an
automatic diagnostic or requires evidence from the owner.

### P-TRUST-ENVELOPE-PREDICATE — Separate signed carrier format from evidence policy

An authentic Cosign legacy OCI attestation can use in-toto Statement/v0.1
while carrying the exact SLSA Provenance v1 predicate. Conflating the carrier
version with the predicate rejects valid signed artifacts; accepting an
arbitrary carrier or older predicate weakens trust. Accept only known
carrier formats, then independently enforce canonical subject digest, exact
predicate URI, schema and all policy fields. Category: trust and immutable
identity; affected dimensions: correctness, admission policy, fail-closed
authorization.

```rust
recognized_cosign_statement(&statement)
    && statement["predicateType"] == "https://slsa.dev/provenance/v1"
    && subject_matches(&statement, expected_manifest_digest)
```

Do not recover from missing
transparency evidence by trying a weaker root: first-party key-only trust
must be separately selected and constrained to exact dedicated repositories.
See the [isolated verifier](../../crates/workers/rustok-verification-worker/src/cosign.rs).
Review boundaries with `rg -n 'Statement/v0.1|Statement/v1|predicateType|rekor-threshold' crates/workers/rustok-verification-worker/src/cosign.rs`.

### P-TRUST-REPOSITORY-ROUTING — Select the trust class before verification

A deployment that admits both first-party private releases and public
Marketplace releases cannot safely try all configured trust roots until one
succeeds. The previous single-policy verifier could not represent both trust
classes; combining root alternatives would make failed transparency checks
fall through to key-only trust. Category: authority routing and immutable
identity; affected dimensions: preconditions, branch completeness, isolation.

Select the exact canonical repository from a unique mounted route table
before checking policy revisions or executing evidence verification. Keep
rotation and retries inside that policy. A duplicate repository, unknown
route, rejected evidence or unavailable verifier cannot authorize another
route.

```rust
let route = routes.iter().find(|route| route.policy.matches_repository(&request.reference))
    .ok_or(TrustVerificationError::InvalidRequest("repository denied".into()))?;
route.verify(request).await
```

Review the [verification router](../../crates/workers/rustok-verification-worker/src/service.rs)
with `rg -n 'matches_repository|route.verify|multiple policies|rekor-threshold' crates/workers/rustok-verification-worker/src`.

### P-SIGNING-TARGET-AUTHORITY — Bind the key before remote effects

An OCI lease scoped to the requested repository does not itself authorize a
KMS key for that repository. The prior shared Cosign signer accepted any
artifact location presented with a valid lease and relied on ambient provider
identity despite clearing the environment. A private verifier policy alone
also cannot select a publication signing mode. Category: authority isolation;
dimensions: preconditions, branch completeness and side-effect order.

Construct the signer with one canonical exact repository and explicit mode,
using a shared selector validator with verification. Reject a foreign target
before acquiring a lease or uploading bytes; recheck the digest-pinned subject
before staging every signature or attestation. Mount only bounded allow-listed
provider inputs, never credential/routing or trust overrides from a request.
No transparency failure can authorize key-only signing.

```rust
if !signer.authorizes_target(target) {
    return Err(SignedOciArtifactPublicationError::Rejected);
}
```

Review with `rg -n 'authorizes_target|authorize_reference|tlog-upload|from_mount' crates/utils/rustok-build-publication/src crates/workers`.

### P-SCOPED-UPDATE — Preserve isolation on the write itself

Storage isolation affects preconditions and concurrency. A scoped read
followed by an ActiveModel update by primary key loses the partition
predicate. Deleting tag links by user alone has the same defect. In
[Profiles](../../crates/modules/rustok-profiles/src/services.rs), updates
repeat the partition and primary key under lock. Association deletes match
both the partition and parent. Prefer a bound operation in the command.

For multiple monotonic values, [Forum read tracking](../../crates/modules/rustok-forum/src/services/read_tracking.rs)
uses one scoped update. Each value advances independently. The timestamp
condition compares the command with both previous values in that statement.

Forum tag reconciliation previously issued one mutation per selected link.
Classify the bounded snapshot under the existing parent and relation locks.
Use one scoped mutation per outcome and verify each affected count before
writing the receipt. Detect per-row writes with `rg 'move_source_row_in_tx|delete_source_row_in_tx' crates/modules/rustok-forum/src/services`.
See [tag reconciliation](../../crates/modules/rustok-forum/src/services/topic_merge_tag_reconciliation.rs).

```rust
let write = write.update(changes).await?;
let event = profile_updated(write.root());
write.commit_with_event(event).await?;
```

Navigation slot replacement and translated item writes also repeat the
binding in the SQL update. A slot replacement compares the observed menu and
modification time so a competing replacement reports a conflict. Comments
includes the admitted scope, comment ID, live state and observed revision
in the mutation after taking the thread and comment locks. It checks the
affected-row count before completing a receipt or publishing an event.

```rust
.filter(storage.predicate::<comment::Entity>())
.filter(comment::Column::Id.eq(current.id))
.filter(comment::Column::Revision.eq(current.revision))
.filter(comment::Column::DeletedAt.is_null())
```

SeaORM's SQLite fallback for `UpdateOne::exec` reads the returned row by
primary key. [Newsletter](../../crates/modules/rustok-newsletter/src/services/subscriber.rs)
uses `exec_without_returning` for updates that do not need a response model.
When the driver lacks `RETURNING`, updates that return a model perform the
write and the bound lookup in the same transaction.

Forum votes use an atomic conditional upsert. A duplicate value must leave
the stored timestamp unchanged and skip invalidation. A separate comparison
before the write can race with a concurrent clear. Include the physical
partition and local key in the conflict target and use the affected row
count from the same statement.

```rust
let changed = storage.upsert_if_changed_on::<forum_topic_vote::Entity>(
    txn, row, &[Column::Value, Column::UpdatedAt], Column::Value,
).await?;
```

Review native writes with
`rg -n '\.update\(&?tx|::update_many\(|::delete_many\(|support_returning\(' crates/modules/rustok-{profiles,navigation,newsletter}/src`.

### P-RECEIPT-TIMESTAMP-PRECISION — Return the stored command receipt

**Category:** Persistence. **Dimensions:** Temporal correctness and idempotency.

The Forum reply-range move returned the in-memory `Utc::now()` on success
and decoded `moved_at` from PostgreSQL on replay. PostgreSQL timestamps have
microsecond precision, so these paths could return different receipts for the
same command. Return the persisted receipt from the original transaction using
the same bound query as replay when the insert API does not return a row.

```rust
storage.insert_on::<MoveReceipt>(txn, [operation]).await?;
let saved = receipt_query.one(txn).await?.ok_or(MissingReceipt)?;
```

Review first-response construction with `rg -n 'moved_at: now|split_at: now|forked_at: now' crates/modules/rustok-forum/src/services`.

### P-TEXT-STORAGE-BOUNDS — Match input bounds to the stored representation

**Category:** Storage portability. **Dimensions:** Input bounds and error behavior.

Newsletter accepted locale and preheader values longer than their PostgreSQL
columns. SQLite accepted those inputs, so its fixtures could miss the production
failure. Validate the persisted value against the column with the same unit on
both backends. For a byte-capped search, truncating at the raw byte limit can
panic when the limit falls inside a UTF-8 character.

```rust
let exceeds_locale_column = locale.chars().nth(16).is_some();
let search_prefix = &search[..search.floor_char_boundary(255)];
```

Review with `rg -n 'string_len|\.chars\(\)\.nth|\.len\(\)\.min' crates/modules/rustok-newsletter/src`.

### P-CACHE-SNAPSHOT-LIFECYCLE — Bind decoded snapshots to the runtime service

This cache-coherence pattern concerns state transitions and concurrency.
The fixed Tenant resolver and site-language cache created independent
storage. A warmed record could still be returned while the runtime had
closed value-cache admission. A profile switch also changed which cache
served the same tenant UUID.

Resolve the selector first. For snapshots that must follow runtime
quiescence, activation and retirement, create one handle per projection
from the host service. Include the owner generation in the key and recheck
it after the read. Keep the original hard deadline on decoded envelopes.

```rust
let snapshots = service.snapshot_cache(ttl, budget, weight, |v| v.hard_expires_at_unix_ms);
let result = snapshots.try_get_with((generation, selector), load).await;
```

Review constructors with `rg -n 'LocalCache::|snapshot_cache\(' apps/server/src/middleware/{tenant,locale}.rs`.
The [resolver tests](../../apps/server/tests/tenant_resolver_invariants_test.rs)
pause the same service after warmup in both profiles and check recovery.

### P-CACHE-STAMP-ENTRY-ATOMICITY — Keep the invalidation fence through entry access

- **Category / dimensions:** cache coherence, synchronization and TOCTOU.
- **Failure:** a stamped effective-policy fill checked a generation under a
  read lock and released it before acquiring the entries lock. An invalidation
  could finish in that gap, allowing a stale read to repopulate the cache.
- **Correction:** retain the generation read guard through entry validation
  and publication, in the same generation-before-entries order used by the
  invalidator. A copied generation or a boolean is not a held fence.
  E.g. `let Some(_generation) = self.lock_current_generation(stamp)? else {
  return Ok(false); };` before acquiring the entry lock. Do not hold this
  process-local guard across owner I/O or treat it as distributed authority.
- **Detection:** `rg -n 'insert_if_current|is_current_hit|lock_current_generation' crates/modules/rustok-modules/src/policy_cache.rs`.
- **Evidence:** [effective policy cache](../../crates/modules/rustok-modules/src/policy_cache.rs);
  nine cache unit tests passed locally on 2026-12-23.

### P-SEMVER-SNAPSHOT-EXACT-SETS — Match requirements with one canonical predicate

- **Category / dimensions:** dependency solving, calculation and boundary parity.
- **Failure:** eligibility used SemVer requirement matching, while PubGrub used
  manually reconstructed bounds over fully ordered versions. Build metadata
  could exclude an exact match or admit a version outside a strict requirement
  when another constraint loaded it; synthetic successor arithmetic could
  reject valid maximum-version bounds.
- **Correction:** project each requirement onto the finite admitted snapshot
  using `requirement.matches(version)`, then solve and persist the exact
  selected identities. Intersection of repeated constraints must use the
  same projected sets.
- **Detection:** `rg -n 'VersionReq|constraints_for|comparator_range|requirement.matches' crates/modules/rustok-modules/src/resolution.rs`.
- **Evidence:** [dependency solver](../../crates/modules/rustok-modules/src/resolution.rs);
  13 resolver unit tests passed locally on 2026-12-23.

### P-CATALOG-WIRE-ADMISSION — Deserialize through the same invariant gate

- **Category / dimensions:** domain identity, input admission and branch parity.
- **Failure:** the derived catalog decoder populated its private definition map
  directly, bypassing checks for source identity, self-dependencies and cycles.
  A mismatched map key or duplicate key could also evade canonical insertion.
- **Correction:** visit original map entries, require the key to match the
  value's slug, then call the same validated `catalog.insert(definition)?`
  for every entry. Reject duplicate keys before a map can collapse them.
  Structural validity is not evidence of catalog provenance.
- **Detection:** `rg -n 'deserialize_validated_definitions|ensure_dependency_graph_acyclic' crates/modules/rustok-modules/src/definition.rs`.
- **Evidence:** [module definition catalog](../../crates/modules/rustok-modules/src/definition.rs);
  eight definition catalog unit tests passed locally on 2026-12-23.

### P-ARTIFACT-LIFECYCLE-IDENTITY — Validate persisted identity before selection

- **Category / dimensions:** durable identity, authorization and read/write parity.
- **Failure:** artifact projection and delivery compared descriptor identity to
  persisted scope-selected rows, but activation, rollback, tenant intent and
  dependent scans consumed separately decoded descriptor JSON. A valid JSON
  descriptor could disagree with a persisted release or admission digest, yet
  authorize a selection mutation, permission replay or dependent-absence
  assertion. A raced admission could also reuse the receipt with newly fetched
  descriptor metadata for a different release identity.
- **Correction:** select all immutable identity columns under the existing owner
  admission fence and use the same `descriptor_with_identity` predicate for
  new decisions. Treat an inconsistent dependent row as unavailable evidence,
  not as proof that no dependency exists. Compare a raced fetched descriptor
  with the exact committed descriptor before registration. Keep immutable
  exact lifecycle receipt replay distinct from current selection admission.
- **Detection:** `rg -n 'decode_installed_descriptor|descriptor_with_identity' crates/modules/rustok-modules/src`.
- **Evidence:** [installation helpers](../../crates/modules/rustok-modules/src/installation/helpers.rs)
  and [lifecycle regression](../../crates/modules/rustok-modules/src/installation/tests/rollback_and_reverification.rs);
  all three focused SQLite regressions passed locally on 2026-12-23.

### P-PLATFORM-MAINTENANCE-VISIBILITY — Absence requires complete owner visibility

- **Category / dimensions:** retention, authorization, read authority and concurrency.
- **Failure:** a platform artifact-maintenance transaction set the owner GUC,
  but PostgreSQL admission and uninstall RLS policies still filtered tenant
  rows. CAS reference checks treated hidden live references as absence;
  reverification also included permanently uninstalled inactive admissions.
  The same incomplete view could let a platform serving mutation miss an
  active tenant dependent, UI collision or explicit withdrawal.
- **Correction:** reject incomplete cross-tenant visibility on the same
  transaction as reference inventory, collection admission, reverification,
  or platform lifecycle dependency selection. The serving boundary additionally
  verifies tenant intent visibility before interpreting absence.
  Retain relation locks through commit. Exclude terminal uninstall receipts
  from both initial and cursor scans before the scan budget. Do not broaden
  tenant RLS permissions solely to make maintenance appear successful.
- **Detection:** `rg -n 'referenced_blob_digests|referenced_blob_exists|list_stale_admission_reverification_candidates' crates/modules/rustok-modules/src/installation`.
- **Evidence:** [owner visibility fence](../../crates/modules/rustok-modules/src/installation/store/mod.rs)
  and [maintenance scan](../../crates/modules/rustok-modules/src/installation/store/reverification.rs).
  PostgreSQL 17.12 reproduced hidden tenant references under the existing
  policies and confirmed the visibility predicate; both SQLite cursor queries
  excluded terminal uninstalls. The focused Rust lifecycle and PostgreSQL
  visibility regressions passed locally on 2026-12-23.

### P-GOVERNED-POOL-COVERAGE — Evaluate the entire applicable topology

- **Category:** readiness, deployment consistency and branch completeness.
- **Failure:** the governed transition evaluated the first supporting
  executor and then required receipts on every declared pool. A mixed
  runtime topology or two applicable pools could never meet that contract.
- **Correction:** bind each declared pool to exactly one composed service
  by its full runtime identity, select only registered payload support,
  enforce placement on every applicable pool, and smoke the exact candidate
  and retained predecessor on each. Missing/stale/duplicate services
  deny selection; a runtime-kind/ABI change requires maintenance. A
  mismatched placement is a failure rather than an unsupported payload.
- **Detection:** `rg -n 'select_governed_readiness_pools|check_automatic_mode_eligibility' crates/modules/rustok-modules/src`.
- **Evidence:** [governed owner](../../crates/modules/rustok-modules/src/transition_service.rs)
  and [platform lifecycle regression](../../crates/modules/rustok-modules/src/installation/tests/resolution.rs).

### P-LIFECYCLE-RECEIPT-ACTOR — Bind replay to the authenticated actor

- **Category / dimensions:** command identity, authorization and branch parity.
- **Failure:** the static lifecycle journal's fast replay and insert-conflict
  replay checked the semantic command but omitted its recorded actor, even
  though the transport's original-revision lookup checked actor identity.
- **Correction:** use one journal predicate for all replay paths, comparing
  authenticated actor and semantic command identity. Do not treat changed
  trace, correlation or transient effective state as a different command.
  Missing legacy actor evidence cannot authorize an authenticated replay.
- **Detection:** `rg -n 'replay_idempotent_command|replay_or_conflict|validate_replay_command' crates/modules/rustok-modules/src/operation_store.rs`.
- **Evidence:** [static lifecycle journal](../../crates/modules/rustok-modules/src/operation_store.rs)
  and [executor regression](../../crates/modules/rustok-modules/src/executor.rs);
  both focused SQLite owner regressions passed locally on 2026-12-23.

### P-REGISTRY-VALIDATION-ADMISSION — Select eligible work and renew only live leases

- **Category / dimensions:** worker lifecycle, concurrency, pagination and arithmetic.
- **Failure:** remote claim discovery limited stages before checking parent
  request eligibility, permanently starving later valid work. Local job
  admission likewise ignored the parent state. Heartbeats compared expiry
  against time captured before a PostgreSQL row-lock wait, admitting renewal
  after expiry. Unbounded TTL and at-maximum signed revisions could overflow.
- **Correction:** filter parent eligibility before discovery limits and
  recheck it under the owner locks. Sample database wall time after the exact
  child row is materialized `FOR UPDATE`, and renew only when expiry is still
  live. Use one SQL-clock expiry calculation, bounded positive TTL and an
  advancing revision in the signed range. Authorized fresh retries retire
  obsolete unstarted attempts without granting running-work takeover.
- **Detection:** `rg -n 'claim_remote_validation_stage|heartbeat_remote_validation_stage|claim_next_validation_job|expected_revision' crates/modules/rustok-modules/src/governance`.
- **Evidence:** [remote runner](../../crates/modules/rustok-modules/src/governance/remote_runners.rs)
  and [validation jobs](../../crates/modules/rustok-modules/src/governance/validation_jobs.rs).
  On 2026-12-23, the Rust PostgreSQL 17.12 lock-wait regression denied
  renewal of an expired unchanged row, and SQLite owner regressions passed
  for ineligible queue prefixes, rejected job claim/retry and TTL bounds.

### P-REGISTRY-PUBLISHED-IDENTITY — Bind installation projection to the admitted release

- **Category / dimensions:** identity, provenance, read/write parity and scope.
- **Failure:** published contract reads joined by release/request but did not
  verify the release slug/version, admission identity, runtime and media
  against the embedded descriptor. Workspace retrieval materialized every
  active contract instead of selecting the requested one. Admission also
  accepted a non-empty but incompatible media type.
- **Correction:** validate the complete canonical descriptor and compare
  the persisted release, request, admission digests, runtime and media type;
  absent/conflicting active facts fail closed. Select exact slug/version for
  an individual import before checking its payload digest and CAS bytes.
- **Detection:** `rg -n 'published_artifact_contracts|published_rhai_workspace|supports_media_type' crates/modules/rustok-modules/src/governance`.
- **Evidence:** [marketplace projection](../../crates/modules/rustok-modules/src/governance/market_projections.rs)
  and [owner admission](../../crates/modules/rustok-modules/src/governance/commands.rs).
  SQLite owner regressions passed locally on 2026-12-23 for contradictory
  release/admission identity, unrelated invalid release and incompatible media.

### P-PUBLICATION-REPLAY-REVISION — Preserve the reviewed CAS and do not repeat stage effects

- **Category / dimensions:** idempotency, ownership, transactional effects and state transitions.
- **Failure:** the publication receipt omitted its expected request revision,
  so another CAS value could replay the same key. Registry staging replay
  also reconciled later validation stages without the current revision CAS;
  the platform-build receipt did not compare stored OCI manifest identities.
- **Correction:** persist the reviewed revision at first commit, compare it
  on replay after matching owner authority, and fail closed for historical
  receipts without revision evidence. The old key returns the existing
  staging result without writing later stage effects. Recheck the immutable
  manifest and signature receipt; only an advancing command under current
  revision may change owner stage state.
- **Detection:** `rg -n 'registry_publication_operations|created: false|artifact_manifest_digest|signature_manifest_digest' crates/modules/rustok-modules/src/governance`.
- **Evidence:** [publication](../../crates/modules/rustok-modules/src/governance/publication.rs)
  and [platform staging](../../crates/modules/rustok-modules/src/governance/staging.rs).
  SQLite owner and migration regressions, and PostgreSQL 17.12 receipt
  migration regression, passed locally on 2026-12-23.

### P-PROMOTION-ADMITTED-BUILD-IDENTITY — Source checksum is not component identity

- **Category / dimensions:** provenance, immutable selection, tenant scope and read parity.
- **Failure:** static promotion treated the registry release's uploaded input
  checksum as the compiled component digest. It queried stored build JSON
  without the build owner's independent tenant/project/request/result hashes
  and did not compare the signature receipt or source reference/parent lineage.
- **Correction:** re-read the same validated published release/admission
  projection consumed by marketplace, select its exact staged component and
  manifest for the current submission, and validate the tenant-scoped build
  request/result via the owner readers inside the existing transaction. Compare
  source reference/digest, lineage and both OCI receipt identities before
  promotion or distribution selection.
- **Detection:** `rg -n 'load_platform_build_evidence|published_artifact_contracts_for|read_build_request|read_build_result' crates/modules/rustok-modules/src`.
- **Evidence:** [promotion](../../crates/modules/rustok-modules/src/promotion.rs)
  and [build staging regression](../../crates/modules/rustok-modules/src/governance/tests/staging_platform_tests.rs).
  SQLite regression passed for distinct input/component/manifest identities
  and invalid build-result hash on 2026-12-23.

### P-UI-RETIRED-JOURNAL-ACKNOWLEDGEMENT — Fence cleanup before storage mutation

- **Category / dimensions:** UI command recovery, asynchronous ordering and ABA.
- **Failure:** a late Blog moderation completion could clear session storage
  before checking the live screen identity. A reopened screen could already
  hold the exact same command and then fail its predecessor check on retry.
- **Correction:** check the current attempt epoch or journal instance before
  calling exact-predecessor cleanup (`if current_attempt != submitted_attempt {
  return; }`). Leave retired results for explicit owner replay of the same key.
  A command ID alone cannot distinguish two screen instances recovering it.
- **Detection:** `rg -n 'clear_moderation|acknowledgeIfCurrent|journal\.clear' crates/modules/rustok-blog/admin/src apps/next-admin/packages/blog/src`.
- **Evidence:** Blog Leptos and Next moderation lifecycle; regression sources
  authored, not executed.

### P-DOCUMENT-COMPLETE-ALLOCATION — Verify the whole document before an external effect

- **Category and dimensions** — Persistence, state transitions and side-effect completeness.
- **Failure** — A nonempty set of assigned units was sufficient to disclose
  an order or compute an issue cost. Removing a unit from a two-unit order
  left a plausible but incomplete result.
- **Correction** — Check each line and pool against the requested quantity
  before releasing the response or admitting the posting. Keep missing lines
  visible with a left join from the source. For a single invoice snapshot,
  compare `COUNT(u.id) OVER (PARTITION BY l.line_id)` to `l.quantity`.
  For a transactional response, check `if expected.values().any(|n| *n != 0)`
  and abort on any mismatch.
- **Detection** — `rg -n 'rows.is_empty|COUNT\(\*\)|allocated|remaining' crates/modules/rustok-digital-key/src/services`.
- **Evidence** — [Invoice delivery](../../crates/modules/rustok-digital-key/src/services/invoices.rs),
  [posting totals](../../crates/modules/rustok-digital-key/src/services/accounting.rs)
  and [incomplete stock regression](../../crates/modules/rustok-digital-key/src/tests/vault.rs).

### P-SQL-BACKEND-PARAMETER-DIALECT — Bind using the actual SQL backend

- **Category / dimensions:** persistence, branch completeness and query correctness.
- **Failure:** Forum's raw unread aggregate emitted SQLite `?` placeholders
  against PostgreSQL. The locked SeaORM `Statement::from_sql_and_values`
  constructor preserves SQL text, and SeaQuery custom expressions likewise
  consume builder-specific placeholders. The PostgreSQL read-state proof
  reproduced a persistence failure at the owner summary.
- **Correction:** select the actual backend's placeholder syntax before
  constructing raw SQL or custom bound predicates. Keep all values bound,
  including tenant, actor and variable-sized ID lists; never interpolate
  request values into SQL. Verify PostgreSQL numbering after preceding
  conditions and SQLite's positional binding order.
- **Detection:** inspect `Statement::from_sql_and_values` and
  `Expr::cust_with_values` call sites used on more than one database backend.
- **Evidence:** [Forum unread owner](../../crates/modules/rustok-forum/src/services/read_model_owner.rs)
  and [disposable PostgreSQL proof](../../crates/modules/rustok-forum/tests/topic_read_state_postgres.rs).
  The original owner summary failed in [CI](https://github.com/RusTokRs/RusTok/actions/runs/51742987968);
  corrected execution is tracked in the test-utils evidence plan.

### P-SQL-LOCKED-BATCH-MATERIALIZATION — Freeze selected candidates

- **Category / dimensions:** persistence, bounded mutations and concurrency.
- **Failure:** PostgreSQL can execute a locking SELECT under an UPDATE's
  membership predicate more than once. A one-row limit inside that SELECT
  can allocate more than one row as earlier writes change its matches.
- **Correction:** select and lock the bounded candidates once in a
  materialized CTE. Update only those IDs with the current state predicate.
  Verify the affected count inside the same transaction. Use stable lock
  ordering across multiple groups.
- **Example:** `WITH chosen AS MATERIALIZED (SELECT id FROM stock WHERE
  invoice_id IS NULL ORDER BY id LIMIT $1 FOR UPDATE) UPDATE stock SET
  invoice_id=$2 WHERE invoice_id IS NULL AND id IN (SELECT id FROM chosen)`.
- **Detection:** `rg -n -U 'UPDATE[^;]+IN \(\s*SELECT[^;]+LIMIT[^;]+FOR UPDATE' crates/modules`.
- **Evidence:** the PostgreSQL 18 competing-invoice regression reproduced
  over-allocation before the fix and passed afterward.
  [Digital Keys assignment](../../crates/modules/rustok-digital-key/src/services/invoices.rs)

### P-FORUM-RESTORE-IDENTITY-AND-TOMBSTONE-RELOCATION — Preserve recovery ownership

- **Failure:** restore used saved author metadata for counters without verifying
  the tombstone owner; relocation attempted to rewrite immutable deleted rows.
- **Correction:** validate restore identity and solution consistency before replay.
  Reject relocation of selected tombstones under the existing topic/tree locks,
  not by disabling a database guard or dropping rows.
- **Evidence:** Forum topic/reply restore owners, merge/range-move owners and
  `owner_lifecycle_sqlite`. Source regressions authored, unrun.

### P-FORUM-AUTHOR-EDIT-AUDIENCE — Ownership is not current audience admission

- **Failure:** `Update:Own` still edited content after revocation of the current
  topic audience; an empty reply update returned a body without the audience gate.
- **Correction:** enforce the parent/topic audience inside the writer transaction
  under the category-tree and topic locks. Bind caller context before lookups,
  and use selected-read admission for empty reply updates. Keep the explicit
  operator `Update:All` capability distinct.
- **Evidence:** Forum topic/reply edit owners and `topic_audience_exact_read_sqlite`.
  Source regressions authored, unrun.

### P-FORUM-EXACT-TOPIC-READ-ADMISSION — Bind content to the admitted owner identity

- **Category / dimensions:** authorization; identity, concurrent policy changes.
- **Failure:** a selected read resolved merge redirects again after checking audience,
  and a storefront could hydrate a topic closed during the external facts await.
- **Correction:** bind the returned canonical resolution and row identity to the
  admitted local policy, reject tombstones, and re-read local floor/channel and
  normalized audience inputs after hydration. Do not reuse the previous decision
  when any input changes. Reply reads and pagination reuse the parent admission;
  discard the entire page and cursor when it changes. External facts are not a distributed snapshot.
- **Evidence:** [selected owner read](../../crates/modules/rustok-forum/src/services/topic_audience_read.rs),
  [admission](../../crates/modules/rustok-forum/src/services/topic_audience_visibility.rs),
  [race regressions](../../crates/modules/rustok-forum/tests/topic_audience_exact_read_sqlite.rs).
  Source regressions authored, unrun.

### P-FORUM-CREATE-CONTEXT-BINDING — Authenticate supplied context independently of fact selection

- **Category / dimensions:** authorization; preconditions and branch completeness.
- **Failure:** topic and reply create validated the transport tenant and actor only
  while resolving external owner facts. An empty audience, matching role or explicit
  allow could skip that validation entirely.
- **Canonical correction:** bind every supplied transport context to the requested
  tenant and the authenticated user before policy or provider preparation, and
  repeat the invariant at preview/transactional owner admission. A contextless
  internal command remains distinct from a malformed supplied context.
  `validate_create_transport_context(tenant_id, &security, context.as_ref())?;`
- **Detection:** `rg -n 'validate_create_transport_context|owner_facts_still_required' crates/modules/rustok-forum/src`.
- **Evidence:** [shared validator](../../crates/modules/rustok-forum/src/audience.rs),
  [owner admission regression](../../crates/modules/rustok-forum/src/services/create_audience_authorization_tests.rs).
  Source regression authored, not executed.

### P-FORUM-ROUTE-CONTEXT-BINDING — Authenticate the route envelope before terminal decisions

- **Category / dimensions:** authorization; identity and branch completeness.
- **Failure:** topic and category route transports could resolve an anonymous or
  terminal gone decision before validating the trusted request tenant, actor or
  channel pair. Authenticated canonical content checks alone do not fence these
  earlier branches.
- **Canonical correction:** share the exact envelope validator with quote reads
  and run `validate_forum_read_context(tenant_id, auth, request)?` before
  route lookup and channel-policy admission in every transport. An absent GraphQL
  HTTP context is distinct from a contradictory supplied context.
- **Detection:** `rg -n 'validate_forum_read_context|can_disclose_public_gone' crates/modules/rustok-forum`.
- **Evidence:** [validator](../../crates/modules/rustok-forum/src/topic_read_transport.rs),
  [GraphQL](../../crates/modules/rustok-forum/src/graphql/topic_route_query.rs),
  [native](../../crates/modules/rustok-forum/storefront/src/transport/native_server_adapter.rs).
  Source regressions authored, not executed.

### P-FORUM-DELETION-GENERATION — Keep immutable history separate from current lifecycle authority

- **Category / dimensions:** lifecycle identity, authorization, branch completeness.
- **Failure:** a once-per-topic disclosure snapshot rejected a second deletion
  after audience changes, and could survive restoration as stale disclosure
  evidence. Immutable gone aliases also blocked subsequent same-owner rename
  or merge operations.
- **Canonical correction:** append a sealed disclosure generation within each
  locked delete transaction and authorize only the latest generation of a
  currently deleted topic. Preserve immutable alias claims; resolve current
  canonical identity rather than overwriting old history.
- **Detection:** `rg -n 'deletion_generation|preserves_source_history' crates/modules/rustok-forum`.
- **Evidence:** [snapshot owner](../../crates/modules/rustok-forum/src/services/topic_route_tombstone_visibility.rs),
  [route owner](../../crates/modules/rustok-forum/src/services/topic_route.rs),
  [ADR](../../DECISIONS/2026-12-09-forum-route-deletion-generations.md).
  Source regressions authored, not executed.

### P-FORUM-SUBSCRIPTION-ARCHIVE-CLEAR — Preserve explicit opt-out at the lifecycle boundary

- **Category / dimensions:** authorization, lifecycle and storage parity.
- **Failure:** a blind actor-scoped clear reset an existing subscription to
  Normal, but the archived-topic storage guard rejected every update. Deleting
  the row would also discard the explicit override needed after restoration.
- **Canonical correction:** retain the active-only ordinary writer and allow
  exactly the same-row Normal reset on archived targets in the storage guard.
  Preserve identity, creation and delivery history; advance revision once.
  No archived insert or other preference mutation is admitted.
- **Detection:** `rg -n 'clear_topic_subscription|forum_reject_archived_topic_subscription_write' crates/modules/rustok-forum`.
- **Evidence:** [migration](../../crates/modules/rustok-forum/src/migrations/m20261209_000050_allow_archived_subscription_clear.rs),
  [regression](../../crates/modules/rustok-forum/tests/subscription_levels_sqlite.rs).
  Source regression authored, not executed.

### P-READ-STATE-AUDIENCE-TOCTOU — Recheck visibility inside the read-state write transaction

- **Failure:** selected-topic and bulk storefront read-state paths evaluated the
  category/topic audience before opening the transaction that wrote the
  read-state high-water marks. A concurrent policy revocation could therefore
  commit between authorization and persistence. The old bulk path also used
  separate candidate and write transactions, so a stale visible candidate set
  could be persisted after access changed.
- **Canonical correction:** acquire the category-tree advisory scope first,
  lock the selected topic rows in stable ID order, re-evaluate the exact owner
  audience and (for storefront operations) open-status and route-channel
  predicate on that transaction, then acquire read-state scopes and upsert.
  Category-scoped bulk marking must recheck category visibility in the same
  transaction. Derive current reply/revision high-water marks from that same
  transaction rather than from a preflight read.
- **Detection:** `rg -n 'mark_topic_read_with_audience_context|mark_scope_read_with_audience_context|is_topic_owner_visible_in_tx' crates/modules/rustok-forum/src/services`.
- **Evidence:** [read-state owner](../../crates/modules/rustok-forum/src/services/read_tracking.rs),
  [storefront composition](../../crates/modules/rustok-forum/src/services/storefront_read_state.rs),
  [PostgreSQL revocation race](../../crates/modules/rustok-forum/tests/read_state_audience_concurrency_postgres.rs).
  Regression tests authored, not executed.

### P-FORUM-MERGE-RECOVERY-LOCK-ORDER — Serialize standalone recovery with its composing merge

- **Failure:** the merge held exclusive topic rows before taking each domain
  reconciliation lock, while standalone legacy-receipt recovery held that
  reconciliation lock before requesting shared topic rows. An overlapping
  retained target could create a PostgreSQL wait cycle.
- **Correction:** reuse the existing tenant merge lock at standalone entry
  before domain locks or topic rows. The composed owner already holds it.
  Audience recovery additionally takes the existing category-tree lock before
  changing audience policy. Do not acquire the merge lock after topic locks.
- **Evidence:** [merge owner](../../crates/modules/rustok-forum/src/services/topic_merge.rs),
  [PostgreSQL regression](../../crates/modules/rustok-forum/tests/topic_merge_recovery_lock_postgres.rs).
  Regression authored, not executed.

### P-UNREAD-AUDIENCE-PARITY — Apply the exact topic audience before unread pagination

- **Failure:** REST and GraphQL unread-topic queries used the raw read-model
  candidate query while ordinary topic lists used the audience-aware owner
  list. Category/topic audience restrictions could therefore be absent from
  unread results, and filtering after the read-model page would also produce
  sparse pages and incorrect cursors.
- **Canonical correction:** select the exact authorized owner-visible topic
  sequence first, attach canonical unread summaries only to those IDs, and
  scan bounded authorized batches until a dense unread page plus one authorized
  unread lookahead is found. The continuation cursor belongs to the last
  returned unread topic, not the last scanned topic.
- **Evidence:** [audience list owner](../../crates/modules/rustok-forum/src/services/topic_audience_list.rs),
  [read-model materializer](../../crates/modules/rustok-forum/src/services/read_model_owner.rs),
  [owner unread regression](../../crates/modules/rustok-forum/tests/topic_owner_audience_read_sqlite.rs).
  Tests authored, not executed.

### P-FORUM-BLIND-CLEAR-RECONCILIATION — Serialize clears without a target-existence probe

- **Failure:** a topic vote clear could delete a row selected by merge/recovery
  reconciliation, and a reply vote clear could publish a Search invalidation
  against its previous parent while a move was committing. Concurrent initial
  subscription policy saves could both observe the implicit revision zero and
  surface a raw unique-key failure instead of the owner revision conflict.
- **Correction:** use the existing PostgreSQL advisory topic vote scope for blind
  topic clears; use the category-tree scope for reply clears and subscription
  policy saves before reading or writing dependent state. Keep missing and
  inaccessible vote targets indistinguishable and never create a SQLite lock
  row with a foreign key to a missing target. Preserve transactional invalidation.
- **Evidence:** [vote owner](../../crates/modules/rustok-forum/src/services/vote.rs),
  [policy owner](../../crates/modules/rustok-forum/src/services/subscription/policy.rs),
  [PostgreSQL regressions](../../crates/modules/rustok-forum/tests/vote_subscription_audience_concurrency_postgres.rs).
  Regression tests authored, not executed.

### P-FORUM-SUBSCRIPTION-CLEAR-ADMISSION — Decide blind clear under the owner writer scopes

- **Failure:** a topic subscription clear checked for its row outside the
  transaction. It could acknowledge a no-op while auto-subscription was
  committing, or recreate a source subscription that merge reconciliation had
  removed while the clear waited for the topic scope.
- **Correction:** acquire the existing category-tree and topic-subscription
  writer scopes before the exact actor-row read, then reset an existing row to
  Normal or return the implicit state without insertion. SQLite's scope write
  must acquire the writer lock without materializing a foreign-key lock row for
  an absent topic. Preserve the blind transport acknowledgement.
- **Evidence:** [topic owner](../../crates/modules/rustok-forum/src/services/subscription/topic.rs),
  [scope lock](../../crates/modules/rustok-forum/src/services/topic_subscription_lock.rs),
  [PostgreSQL regressions](../../crates/modules/rustok-forum/tests/vote_subscription_audience_concurrency_postgres.rs),
  [SQLite regression](../../crates/modules/rustok-forum/tests/subscription_levels_sqlite.rs).
  Regression tests authored, not executed.

### P-FORUM-SOLUTION-REPLAY — Preserve accepted-answer provenance on a no-op

- **Failure:** a repeated mark deleted and reinserted the same solution,
  rewriting its moderator and timestamp and emitting misleading unmarked/marked
  journal entries plus a Search invalidation. An empty clear also invalidated
  Search. Switching between replies by one author issued fictitious counter
  decrement/increment writes even though their accepted-answer count was unchanged.
- **Correction:** after authorization, parent/subject validation and owner
  locking, return success for the already-selected reply or absent clear.
  Transfer statistics only between different authors and retain transactional
  journal and invalidation effects for real relation changes.
  On a competing merge, install the winning relation before adjusting the
  losing author's count. The database checks the count against the current
  owner rows, so adjustment while the winning relation is absent can reject
  a valid merge. Detect ordering drift with
  `rg -n 'insert_transferred_solution_in_tx|adjust_solution_count_in_tx' crates/modules/rustok-forum/src/services/topic_merge.rs`.
- **Evidence:** [moderation owner](../../crates/modules/rustok-forum/src/services/moderation_owner.rs),
  [SQLite and PostgreSQL regressions](../../crates/modules/rustok-forum/tests/logic_review_remediation_sqlite.rs).
  Regression tests authored, not executed.

### P-FORUM-EDIT-STATUS-EVENT-PARITY — Publish status transitions on every owner path

- **Failure:** content edits returned published topics and replies to Pending
  and recorded the local journal transition, but skipped the existing root
  status-changed event that explicit moderation publishes. Search invalidation
  alone is not a substitute for the lifecycle event.
- **Correction:** publish the same root event inside the edit transaction only
  when the status actually changes, with the editor as envelope actor and no
  moderator attribution. Preserve explicit projection invalidation and
  first-publication history; no duplicate event for unchanged or already-held
  content.
- **Evidence:** [topic owner](../../crates/modules/rustok-forum/src/services/topic.rs),
  [reply owner](../../crates/modules/rustok-forum/src/services/reply.rs),
  [SQLite and PostgreSQL regression](../../crates/modules/rustok-forum/tests/logic_review_remediation_sqlite.rs).
  Regression authored, not executed.

### P-FORUM-SEARCH-RESOURCE-READ-ADMISSION — Check resource authority before audience eligibility

- **Category / dimensions:** authorization; admission, transport parity and bounded work.
- **Failure:** Search candidate eligibility checked current publication and audience but not the
  resource `Read` permission required by the corresponding Forum selected read. An authenticated
  snapshot with narrower permissions could admit a result it could not read through the owner API.
- **Correction:** filter by the exact category/topic/reply `Read` scope before any candidate row or
  audience-facts lookup (`security.get_scope(resource, Action::Read) != PermissionScope::None`).
  Preserve the caller snapshot and existing audience gates; omit denied kinds from the result set
  before totals/facets/suggestions. Validate request bounds before filtering.
- **Detection:** `rg -n 'candidate_read_allowed|filter_visible|enforce_scope' crates/modules/rustok-forum/src/services`.
- **Evidence:** [Forum Search eligibility owner and regressions](../../crates/modules/rustok-forum/src/services/search_result_eligibility.rs).
  Regression tests authored, not executed.

### P-FORUM-REPLY-ADMITTED-BODY — Do not replace authorized content with an invalid placeholder

- **Category / dimensions:** authorization; branch completeness, response parity and mutation outcome.
- **Failure:** unconditional non-approved reply redaction erased the body even for admitted authors and
  moderators. The facade then rejected the empty localized document after a create/edit had committed;
  full owner lists also failed while preview lists retained the authorized text.
- **Correction:** enforce the existing non-public owner admission on the exact reply row before loading
  and projecting content. Return not-found for unauthorized selected reads; retain the real body for
  admitted readers. Reject a selected audience response when its parent, author or status differs
  from the row admitted before hydration.
- **Detection:** `rg -n 'ensure_reply_readable|reply_owner_read_condition|matches_authorized_reply' crates/modules/rustok-forum/src/services`.
- **Evidence:** [reply owner](../../crates/modules/rustok-forum/src/services/reply.rs),
  [premoderation regression](../../crates/modules/rustok-forum/tests/posting_limits_sqlite.rs).
  Regression extended, not executed.

### P-FORUM-HISTORY-AND-QUOTE-READ-AUTHORITY — Revision identity is not read authority

- **Failure:** ordinary resource Read admitted unrestricted historical body and relation snapshot
  reads; newly added quote references verified only a tenant/target/revision tuple.
- **Correction:** unmounted operator history requires Read plus Manage-All on the exact resource.
  New quote references require target Read/ownership, parent topic Read even for reply targets,
  and current non-public target/parent admission; preserve already-stored exact references when editing. New references also require the canonical
  transaction-local topic audience, including inherited category layers, topic-local policy and
  owner-supplied facts. All mounted quote-writing transports must pass the authenticated context;
  contextless owner commands cannot satisfy external-fact-only constraints. Historical reads
  require the exact immutable snapshot mapping and Forum-journal publication proof, followed by
  current target/parent Read and audience rechecks in one database snapshot. GraphQL, REST and
  Native Server are adapters over that owner; no current-body or locale fallback is allowed.
- **Evidence:** [revision service](../../crates/modules/rustok-forum/src/services/revision.rs),
  [relation persistence](../../crates/modules/rustok-forum/src/services/mention_relation.rs),
  [historical quote read owner](../../crates/modules/rustok-forum/src/services/quote_content_read.rs),
  [history regression](../../crates/modules/rustok-forum/tests/quote_revision_read_sqlite.rs).
  Regressions authored, not executed.

### P-NOTIFICATION-RESOURCE-READ-AUTHORITY — Audience membership is not resource Read

- **Category / dimensions:** authorization; branch completeness and revocation.
- **Failure:** Forum notification fanout and target-open resolved a current
  recipient with an unrelated surviving permission, then evaluated topic audience
  without checking the current Forum Read grant.
- **Correction:** before evaluating the target audience, apply the resource
  owner's canonical Read check (`enforce_scope(viewer.security(), Resource::ForumTopics, Action::Read)`).
  Reply targets additionally require reply Read; deny missing grants without
  returning target data. Reuse this check for fanout, mentions and open admission.
  Audience policies can restrict an existing grant, not create one.
- **Detection:** `rg -n 'load_topic_for_viewer|load_target_for_viewer|enforce_scope' crates/modules/rustok-forum/src/notification_source.rs`.
- **Evidence:** [Forum source provider](../../crates/modules/rustok-forum/src/notification_source.rs),
  [revocation regression](../../crates/modules/rustok-forum/tests/notification_recipient_target_open_sqlite.rs).
  Regressions authored, not executed.

### P-NOTIFICATION-VISIBLE-AGGREGATES — Stored owner state is not recipient-visible state

- **Failure:** a raw unread count and raw group count disclosed inaccessible
  notifications after current privacy or source access was revoked. A raw group
  cursor and lookahead also exposed hidden row identity and activity.
- **Correction:** separate the internal stored-state count from storefront totals.
  Reuse the canonical open-time privacy/source pipeline for every contributing
  row, keep raw scan positions internal, and derive group order and continuation
  from the latest visible member. Bound scans by the storefront deadline and
  reject partial results. The group-item and group-state metadata paths need
  separate review; the per-row checks are not a distributed policy snapshot.
- **Evidence:** [inbox owner](../../crates/modules/rustok-notifications/src/inbox.rs),
  [group summary owner](../../crates/modules/rustok-notifications/src/inbox_group_summary.rs),
  [group summary regression](../../crates/modules/rustok-notifications/tests/inbox_group_summary_sqlite.rs).
  Regressions authored, not executed.

## Confirmed cases in RusToK

These entries identify historical defects and their owner-side fixes. They do
not claim that every caller or deployment has been verified. A source change
without evidence of a failure is recorded separately below.

| Pattern | Observed defect and fix | Evidence |
| --- | --- | --- |
| `P-UNJUSTIFIED-DERIVED-INFRASTRUCTURE` | A live owner read can be made unnecessarily dependent on an event projection, while a redundant secondary index adds write cost without a distinct query. Keep live reads on the owner port; admit events only for named durable asynchronous consumers and indexes only for measured query plans. Reactions commits commands and repair through owner transactions and retains the inbound subject deletion event. Do not remove existing projection state until all consumers have crossed a coordinated cutover. Detect candidates with `rg -n 'publish_(in_tx|contract_in_tx)|create_index|Index::create|ProjectionRevision' crates/modules`. Category: architecture and persistence. Dimensions: ownership, source of truth, side-effect completeness and performance. | [Comments public read](../../crates/modules/rustok-comments/src/public_read.rs), [Blog projection](../../crates/modules/rustok-blog/src/services/comment_projection.rs), [Blog index migration](../../crates/modules/rustok-blog/src/migrations/m20261030_000002_add_blog_list_indexes.rs), [ADR](../../DECISIONS/2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md) |
| `P-TAG-SEARCH-REFRESH-SCOPE` | Creating a Blog tag with no links scheduled a full Blog Search rebuild. Other tag writes selected the whole tenant scope despite indexed owner attachments. Read the tenant-qualified attachment IDs using `list_tag_post_ids(txn, tenant_id, tag_id, after, BATCH_SIZE)` and record each post refresh with `target_id: Some(post_id)` in the owner transaction. Enumerate IDs before foreign-key cascade on delete. Detect broad requests with `rg -n 'target_id: None' crates/modules/rustok-blog/src/services/tag crates/modules/rustok-taxonomy/src/services.rs`. Category: derived state. Dimensions: side-effect completeness and scope. | [Blog tag writes](../../crates/modules/rustok-blog/src/services/tag.rs), [Taxonomy refresh](../../crates/modules/rustok-taxonomy/src/services.rs) |
| `P-EVENT-AGGREGATE-KEY-REUSE` | Messenger reused the conversation UUID as the source key for every message, so Notifications treated the next message as a conflicting revision. Derive a stable per-message source ID from immutable owner facts. Reuse an old intake record only on an exact tenant, source, type, and revision match. Detect with `rg -n 'MessengerMessageDispatched\|messenger_message_source_id\|with_previous_id' crates/modules/rustok-distribution/src crates/libs/rustok-events crates/modules/rustok-notifications`. Category: event processing. Dimensions: identity and replay integrity. | [Decoder](../../crates/modules/rustok-distribution/src/notification_intake.rs), [Identity regression](../../crates/modules/rustok-notifications/tests/outbox_intake_sqlite.rs) |
| `P-PG-TRIGGER-RECORD-SHAPE` | PostgreSQL evaluated a shared trigger condition against a column missing on the triggering table. Move each table's `NEW` field access inside its own PL/pgSQL `CASE TG_TABLE_NAME` branch. Detect with `rg -n 'TG_TABLE_NAME.*AND NEW\.' crates/modules`. Category: persistence. Dimensions: branch completeness and side-effect execution. | [Guard migration](../../crates/modules/rustok-notifications/src/migrations/m20261204_000017_fix_notification_tenant_guard.rs), [PostgreSQL regression](../../crates/modules/rustok-notifications/tests/persistence_postgres.rs) |
| `P-EVENT-WORKER-ADMISSION` | A running Outbox relay skipped Iggy consumer validation during repeated startup. A runtime without a relay skipped that consumer entirely. Check each worker required by the selected runtime, and open the required consumer cursors before spawning a new relay. Detect the coupled startup with `rg -n 'start_event_delivery_workers\|published_worker_running::<IggyModuleDeliveryWorkerHandle>' apps/server/src/services/app_lifecycle.rs`. Category: event delivery. Dimensions: startup ordering and branch completeness. | [Worker startup and regression](../../apps/server/src/services/app_lifecycle.rs) |
| `P-MIGRATION-ASYNC-TRAIT-IMPORT` | Calendar, Tasks and Docs migrations referred to `async_trait` alongside the SeaORM migration prelude, which also exports the module. Rust rejected the ambiguous name. With the prelude use `#[::async_trait::async_trait]` on the migration impl when the crate directly depends on `async-trait`, and remove any duplicate import. Detect with `rg -l '^use async_trait::async_trait;' --glob '*/migrations/*.rs' crates`. Category: Rust compilation. Dimension: build preconditions. | [Calendar migration](../../crates/modules/rustok-calendar/src/migrations/m20260101_000001_initial.rs), [Tasks migration](../../crates/modules/rustok-tasks/src/migrations/m20260101_000001_initial.rs) |
| `P-SQLITE-FIXTURE-UUID-NORMALIZATION` | Social Graph fixtures compared interpolated UUID text with SQLite consumer receipt UUIDs stored by SeaORM. The setup `DELETE` matched zero rows and a receipt readback yielded a false zero. Prefer creating the intended state through owner APIs, then use typed UUID bindings for identity lookups, for example `Column::OutboxEventId.eq(event_id)`. Detect with `rg -n "outbox_event_id = '\\{\\}'" crates`. Category: persistence verification. Dimensions: identity and result verification. | [Social Graph receipt tests](../../crates/modules/rustok-social-graph/src/index_consumer.rs) |
| `P-IGGY-WRITE-BEFORE-ROUTE-ADMISSION` | Initializing the WAL position allowed writes before any publisher verified the intended broker. Require `checkpoint.broker_route IS NOT NULL` in the same SQL statement that reserves and appends the first event. A retained WAL slot can still accept writes after an admitted publisher stops. Detect with `rg -n -e 'checkpoint.broker_route IS NOT NULL' -e 'pg_logical_emit_message' crates/modules/rustok-iggy/src/postgres_journal.rs`. Category: event delivery. Dimensions: admission ordering and recovery. | [Journal](../../crates/modules/rustok-iggy/src/postgres_journal.rs), [PostgreSQL regression](../../crates/modules/rustok-iggy/tests/postgres_journal.rs) |
| `P-IGGY-WAL-SLOT-RELEASE` | The replication client could close before PostgreSQL released its slot, causing an immediate restart to fail with an active-reader error. After client shutdown, verify that the departing backend PID no longer holds the slot and bound the wait. Preserve the original processing error if both processing and cleanup fail. Detect with `rg -n -e 'SLOT_RELEASE_TIMEOUT' -e 'active_pid' crates/modules/rustok-iggy/src/postgres_journal.rs`. Category: event delivery. Dimensions: shutdown ordering and recovery. | [Journal](../../crates/modules/rustok-iggy/src/postgres_journal.rs), [Iggy restart scenarios](../../crates/modules/rustok-iggy/tests/postgres_journal.rs) |
| `P-IGGY-WAL-READER-AUTHORITY` | The journal accepted a matching slot name from a separately configured endpoint. PostgreSQL clusters can reuse slot names. Read the slot from the writer database, validate the gated replication session with `identify_system()`, then verify that its backend PID holds that slot at the unchanged position. Detect with `rg -n -e connect_gated -e identify_system -e wait_started crates/modules/rustok-iggy/src/postgres_journal.rs`. Category: event delivery. Dimensions: identity and startup ordering. | [Journal](../../crates/modules/rustok-iggy/src/postgres_journal.rs), [PostgreSQL fixture](../../crates/modules/rustok-iggy/tests/postgres_journal.rs) |
| `P-OUTBOX-DRAIN-RELAY-RETIREMENT` | The relay route transition accepts fresh pending events because a relay still delivers them afterward. Stopping Outbox would strand those rows. For relay retirement call `rustok_outbox_storage::drain::verify_standalone_drain` with deployment-wide publisher quiescence. Check every pending or failed row, open attempt, unsettled cursor, and required acknowledgement. Reuse the retention consumer predicate so route and receipt-time checks agree. Detect with `rg -n -e verify_drained -e verify_standalone_drain crates/modules/rustok-outbox/src/iggy_cutover.rs`. Category: event delivery. Dimensions: state transitions and side-effect completeness. | [Drain check](../../crates/modules/rustok-outbox/src/iggy_cutover.rs), [Drain fixtures](../../crates/modules/rustok-outbox/src/iggy_cutover/tests.rs) |
| `P-OUTBOX-CAUSAL-EVIDENCE` | Product Index loaded the exact root event and actor from `sys_events`. Retention or selecting Iggy could leave its owner refresh ledger without causal proof. Persist the scope and actor with `record_refresh_cause_in_tx` in the transaction that publishes the root and captures the refresh targets. The refresh writer validates that record and calls `publish_contract_once_in_tx`. Detect source-store lookups with `rg -n 'SysEvents::find_by_id\|FROM sys_events' crates/modules/*/src/services`. Category: source of truth. Dimensions: side-effect completeness and recovery. | [Capture](../../crates/modules/rustok-product/src/services/write_transaction.rs), [Publication](../../crates/modules/rustok-product/src/services/index_refresh_publication.rs) |
| `P-EVENT-PUBLISHER-CAPTURE` | Host extension providers could capture the bootstrap Outbox writer before Events resolved the deployment profile. Select the runtime with `build_event_runtime(&runtime_ctx).await?` before constructing providers or provisioning the initial tenant and SuperAdmin, and resolve publishers from its transport. Bootstrap uses the Tenant owner to commit the first tenant, locale, and `tenant.created` together. Blog tag commands, translation and conversion bridges take that publisher explicitly; listener registration uses the host runtime extension. A transaction-only helper must take the publisher beside the transaction when it records events. Forum mention and moderation writers also receive the selected publisher at composition. The Blog Comments audit worker receives it before claiming rows, and independent build and installer writers resolve it with `database_publisher(&db).await?`. Marketplace Seller command receipts and translation apply receive the publisher at composition. Both admin transports call the composed ports. Detect a write-path bypass with `rg -n -e OutboxEventWriter -e OutboxTransport::new crates/modules/rustok-forum/src`. Detect `rg -n 'build_event_runtime\|build_shared_runtime_extensions_with_host_providers' apps/server/src/services/app_runtime.rs`. Category: ownership; dimensions: initialization order and persistence consistency. | [Host bootstrap](../../apps/server/src/services/app_runtime.rs) |
| `P-NATIVE-MODULE-ENABLEMENT` | Marketplace Seller native reads and commands checked tenant identity and permissions but skipped the module enablement gate enforced by GraphQL. Enforce the same policy before accessing the composed owner port. In the native adapter call `is_tenant_module_enabled(host.db(), tenant.id, slug).await?` and refuse a disabled module. Detect native routes that lack the shared gate with `rg -n 'is_tenant_module_enabled\|seller_runtime' crates/modules/rustok-marketplace-seller/admin/src/transport`. Category: authorization. Dimensions: admission and transport parity. | [Seller native admission](../../crates/modules/rustok-marketplace-seller/admin/src/transport/native_server_adapter.rs), [Shared policy](../../crates/libs/rustok-api/src/runtime.rs) |
| `P-MODULE-GRANT-ADMISSION` | Several native adapters used a shared explicit-enable check, and the host GraphQL and REST guards consumed a local TTL policy. An explicit enabled row or a warm cache could otherwise authorize a request after a tenant's grant was revoked. Include `allowed` in the exact-tenant SQL fallback, use the live Modules policy at request admission, and fence commit-time consumers with the tenant policy cursor. Detect older authorization readers with `rg -n 'is_enabled_cached|is_tenant_module_enabled' apps/server/src/guards crates/libs/rustok-api/src/runtime.rs`. Category: authorization. Dimensions: tenant scope and freshness. | [Runtime check](../../crates/libs/rustok-api/src/runtime.rs), [REST gate](../../apps/server/src/guards/module.rs), [Lifecycle policy owner](../../crates/modules/rustok-modules/src/policy_revision_consumer.rs) |
| `P-NATIVE-REQUEST-OWNER-SCOPE` | A Leptos Profiles server function used the ambient cookie-backed AuthContext for a delayed follow, avatar, locale or private-profile request without binding the request to the user and tenant captured by the initiating UI. A request dispatched after an account or tenant switch could execute under the new ambient identity. Include the expected actor ID and tenant slug in the server-function envelope and compare both with the current AuthContext and TenantContext before reading private state or writing; client auth-generation checks are supplemental, never authorization. Bind mutation receipts to the requested target, desired state and positive revision. Detect with `rg -n 'profiles_storefront_follow_native\|avatar_owner\|profiles_storefront_locale_native' crates/modules/rustok-profiles/storefront/src/transport/native_server_adapter.rs`. Category: native authorization and identity. Dimensions: TOCTOU, tenant isolation, and transport receipt integrity. | [Native owner checks](../../crates/modules/rustok-profiles/storefront/src/transport/native_server_adapter.rs), [Transport facade](../../crates/modules/rustok-profiles/storefront/src/transport.rs) |
| `P-OUTBOX-OWNER-TRANSACTION-ISOLATION` | The Forum moderation transaction used Serializable and the PostgreSQL Outbox clock rejected its event insert. Publish in a Read Committed owner transaction. Protect the decision with `SELECT ... FOR UPDATE` on the verified parent, subject and revision, then compare the reviewed revision before applying the effect. Detect with `rg -n -e 'IsolationLevel::Serializable' -e 'requires READ COMMITTED' crates/modules/rustok-forum crates/libs/rustok-outbox-storage`. Category: persistence. Dimensions: atomicity and concurrency. | [Forum moderation](../../crates/modules/rustok-forum/src/moderation_subject.rs), [Outbox SQL guards](../../crates/libs/rustok-outbox-storage/src/migration.rs) |
| `P-OUTBOX-REPORT-SOURCE` | Order dashboard SQL counted `order.placed` in `sys_events`. Retaining deliveries changed business totals, and the standalone Iggy profile could place orders with no corresponding Outbox row. Read the owner snapshot with `FROM orders WHERE tenant_id = $1` and derive period buckets from `created_at`. Detect `rg -n 'FROM sys_events' crates/modules/*/src/analytics.rs`. Category: source of truth; dimensions: retention and calculation integrity. | [Order analytics](../../crates/modules/rustok-order/src/analytics.rs) |
| `P-OWNER-RECEIPT-DELIVERY-LIFECYCLE` | Receipt pruning ran inside Outbox event pruning, so standalone Iggy stopped maintaining the shared command ledger. Use `idempotency::prune_terminal_receipts(&db, window, batch_size)` from the selected host's maintenance worker and keep the same durable receipt policy across profiles. Verify repeat initialization, replay, and pruning on a database without `sys_events`. Detect with `rg -n 'prune_terminal_receipts|owner_receipt_retention' apps/server/src crates/modules/rustok-outbox/src`. Category: persistence. Dimension: side-effect completeness. | [Server worker](../../apps/server/src/services/outbox_retention_worker.rs), [Receipt regression](../../crates/libs/rustok-outbox-storage/src/idempotency.rs) |
| `P-IGGY-WAL-TRANSACTION-CHECKPOINT` | A worker interrupted after Iggy accepted an event can replay the same event. Confirming WAL after the first send in a multi-event transaction would lose outstanding events. Persist the admitted position for matching commits after every event was accepted, then call `update_applied_lsn(end_lsn)`. On restart, reject slot positions ahead of that durable evidence. Before committing a broker cursor, preserve the completed event's route, position, and wire digest so replay can acknowledge it without repeating its effects. Detect with `rg -n -e update_applied_lsn -e iggy_journal_checkpoint -e iggy_module_completions crates/modules/rustok-iggy`. Category: delivery. Dimensions: atomicity, identity, retry and side-effect completeness. | [Journal and module delivery tests](../../crates/modules/rustok-iggy/tests/postgres_journal.rs) |
| `P-IGGY-REDELIVERY-AFTER-OUTBOX-RETENTION` | Real Iggy redelivered the same event at a later offset after Outbox retention removed both its source and receipts. Persist the canonical envelope digest and exact cursor scope with the handler receipt. Once the source is gone, use `verify_completed_event` before broker ACK and keep the offset pending when evidence disagrees. Detect with `rg -n 'verify_completed_event|outbox_consumer_completed_events' crates/libs/rustok-outbox-storage crates/modules/rustok-outbox`. Category: delivery. Dimensions: identity, retention and retry safety. | [Storage](../../crates/libs/rustok-outbox-storage/src/consumers/positions.rs), [Live broker regression](../../crates/modules/rustok-outbox/src/iggy_module_delivery.rs) |
| `P-IGGY-BUNDLED-ENDPOINT-SCOPE` | Switching to bundled Iggy with an external address still configured failed loopback validation before the child process could start. In bundled mode, build the SDK endpoint from the actual loopback bind and bundled TCP port. Validate external addressing and TLS on the external path. Detect with `rg -n 'ConnectorMode::Bundled|bundled_address' crates/modules/rustok-iggy/src/config.rs crates/modules/rustok-iggy-connector/src/lib.rs`. Category: configuration. Dimensions: mode isolation and admission. | [Connector configuration](../../crates/modules/rustok-iggy/src/config.rs), [Live cutover regression](../../crates/modules/rustok-outbox/src/iggy_cutover/tests.rs) |
| `P-BLOG-ROUTE-TARGET-TOCTOU` | Blog's polymorphic redirect table checked a `blog_post` target on insert while a separate post-delete guard checked for aliases; concurrent route creation and post deletion could both pass without row serialization. The PostgreSQL target trigger must take `FOR KEY SHARE` on the tenant-scoped post before accepting the route, canonical route writes must lock the post before touching route rows, and guard migrations must lock both tables in a fixed order while preflighting. SQLite's single-writer transaction supplies serialization. Detect with `rg -n 'FOR KEY SHARE|lock_exclusive|blog_posts_route_delete_guard' crates/modules/rustok-blog/src`. Category: referential integrity. Dimensions: TOCTOU, tenant isolation and concurrency. Regression source authored, not executed. | [Target-lock migration](../../crates/modules/rustok-blog/src/migrations/m20261204_000004_lock_blog_route_targets.rs), [Route owner](../../crates/modules/rustok-blog/src/services/post/routes.rs), [PostgreSQL regression](../../crates/modules/rustok-blog/tests/database_profiles.rs) |
| `P-BLOG-DEMOTION-DELETE-ORDER` | Content demotion deleted the Blog source before retiring Blog-owned aliases and relied on a later route cleanup; the database delete guard therefore rejected a valid demotion, and the path omitted the generic `TargetDeleted` fact needed by target-bound consumers such as Reactions. Make the Blog owner delete command purge aliases before row deletion and publish both `BlogPostDeleted` and `TargetDeleted` transactionally; orchestration may install the destination redirect only after owner cleanup. Detect with `rg -n 'delete_demoted_post_in_tx|remove_post_routes_in_tx|TargetDeleted' crates/modules/rustok-blog/src/services crates/modules/rustok-content-orchestration/src/bridge`. Category: lifecycle. Dimensions: ownership, event completeness and transaction ordering. Regression source authored, not executed. | [Blog owner command](../../crates/modules/rustok-blog/src/services/orchestration.rs), [Demotion bridge](../../crates/modules/rustok-content-orchestration/src/bridge/demote.rs), [Regression](../../crates/modules/rustok-content-orchestration/src/tests/demote_tests.rs) |
| `P-BLOG-LIFECYCLE-NOOP-TOCTOU` | Publish, unpublish, archive, restore and empty UpdatePost patches acknowledged no-ops from an unlocked post snapshot. A concurrent transition could invalidate the decision while the command still returned success. Load lifecycle rows in the owner transaction, retain author/version compare-and-set on mutations, and confirm no-ops with a tenant/id/author/status/version-guarded self-update before commit so SQLite also obtains a write fence. Detect with `rg -n 'confirm_post_snapshot_in_tx|lock_post_in_tx|lifecycle_command_should_apply' crates/modules/rustok-blog/src/services/post`. Category: lifecycle. Dimensions: concurrency, state transitions and idempotency. Regression source authored, not executed. | [Post commands](../../crates/modules/rustok-blog/src/services/post/commands.rs), [Repository](../../crates/modules/rustok-blog/src/services/post/repository.rs), [Regression](../../crates/modules/rustok-blog/src/services/post/tests/lifecycle.rs) |
| `P-BLOG-PIN-LOST-UPDATE` | Pin/unpin relied on `FOR UPDATE` and a version-only predicate, but SQLite has no row-level `FOR UPDATE` and pin writes intentionally do not advance post version. Concurrent pin changes could overwrite each other, and a no-op could acknowledge stale pin state. Compare the prior `is_pinned`/`pinned_at`/author snapshot for both no-op and mutation; require persisted Published status on a new pin, keep unpin available for every status, and reject inconsistent flag/timestamp pairs. Detect with `rg -n 'confirm_pin_state_in_tx|validate_persisted_pin_state|IsPinned' crates/modules/rustok-blog/src/services/post/pin.rs`. Category: presentation state. Dimensions: concurrency, state integrity and idempotency. Regression source authored, not executed. | [Pin command](../../crates/modules/rustok-blog/src/services/post/pin.rs), [Regression](../../crates/modules/rustok-blog/src/services/post/tests/lifecycle.rs) |
| `P-OUTBOX-CONSUMER-ROUTE-SCOPE` | A new Iggy group registered by event type alone would hold prior deliveries that its initialized cursor could never observe. Use `register_route_obligations(keys, types, target.delivery_route())` and match the same durable source route in retention, ACK and retirement queries and guards. Existing route-independent registrations still cover the full event type. Detect with `rg -n 'register_route_obligations|subscription_route_predicate' crates/libs/rustok-outbox-storage crates/modules/rustok-outbox`. Category: delivery. Dimensions: state transitions and side-effect completeness. | [Registry](../../crates/libs/rustok-outbox-storage/src/consumers.rs), [SQLite and PostgreSQL regression](../../crates/modules/rustok-outbox/src/iggy_module_delivery.rs) |
| `P-IGGY-DELIVERY-TOKEN-REUSE` | A group-name token matched a redelivered partition/offset after cursor restart. The new cursor could accept the previous delivery's token. Mint a fresh nonce for each receive and compare the returned token against the outstanding token before committing: `let (partition, offset) = pending.acknowledged_position(ack_token)?;`. Keep broker positions and event IDs stable for durable receipts. Detect with `rg -n 'acknowledged_position|ConnectorAckToken::iggy_sdk' crates/modules/rustok-iggy-connector/src/lib.rs`. Category: transport boundary. Dimensions: identity, lifecycle and retry safety. | [Connector](../../crates/modules/rustok-iggy-connector/src/lib.rs), [Restart scenario](../../apps/server/tests/forum_versioned_invalidation_ack_restart_iggy.rs) |
| `P-IGGY-CURSOR-RETENTION-GAP` | The broker could commit an offset before a crash prevented the worker from releasing its SQL retention hold. Keep the handler result and exact position in one SQL transaction, then commit the broker cursor. After restart, release with `reconcile_positions(&scope, &offsets, limit)` only where the same admitted group and partition have stored an offset at or beyond the saved position. Detect with `rg -n 'prepare_position|reconcile_positions|committed_group_offsets' crates/libs/rustok-outbox-storage crates/modules/rustok-outbox crates/modules/rustok-iggy-connector`. Category: delivery. Dimensions: retry, retention and side-effect completeness. | [Settlement](../../crates/libs/rustok-outbox-storage/src/consumers/positions.rs), [Restart regression](../../crates/modules/rustok-outbox/src/iggy_module_delivery.rs) |
| `P-IGGY-CUTOVER-CHECKPOINT-AUTHORITY` | Directly writing an offset for an idle group failed on Iggy 0.10 because the caller owned no partition. The coordinator generation also differed from the partition owner generation. Join with a dedicated client, wait for exclusive assignment, read the reviewed tail without auto-commit and pass its broker-issued checkpoint to `store_consumer_position`. Verify the exact offset and partition incarnation before every store. Detect with `rg -n 'seed_offsets|store_consumer_position' crates/modules/rustok-iggy-connector/src`. Category: delivery. Dimensions: identity, concurrency and restart recovery. | [Cutover](../../crates/modules/rustok-iggy-connector/src/cutover.rs), [Live regression](../../crates/modules/rustok-iggy/tests/integration.rs) |
| `P-OUTBOX-ROUTE-STARTUP-PREFLIGHT` | Embedded and standalone startup could select a new route while old-route retries still existed. The first pass then quarantined valid pending work as a route conflict. Put `relay.verify_startup_route().await?` before starting the managed worker and leave per-event validation in place. Under quiescence, the old route can drain its work and the new route can admit unbound events. Detect with `rg -n 'verify_startup_route|RouteConflict' apps/server/src/services crates/modules/rustok-outbox/src`. Category: delivery lifecycle. Dimensions: state transitions and temporal coordination. | [Relay](../../crates/modules/rustok-outbox/src/relay.rs), [Embedded startup](../../apps/server/src/services/event_transport_factory.rs), [Standalone startup](../../crates/modules/rustok-outbox/src/bin/service.rs) |
| `P-CATALOG-OPTIONAL-READ-FAILURE` | A missing FBA schema provider suppressed successful Next catalog reads, and a detail failure suppressed successful Leptos catalog reads. Retain each result independently, show a list failure on the catalog surface and a detail failure in the preview pane. Detect with `rg -n -e loadStorefrontCatalog -e fetch_product_detail apps/next-frontend/packages/rustok-product crates/modules/rustok-product/storefront/src`. Category: UI delivery. Dimensions: branch completeness and dependency isolation. | [Next catalog loader](../../apps/next-frontend/packages/rustok-product/src/api/products.ts), [Leptos transport](../../crates/modules/rustok-product/storefront/src/transport/mod.rs) |
| `P-SQLITE-MIGRATION-PLAN-DRIFT` | Six Product migrations rejected SQLite but entered the portable test plan, preventing the HTTP fixture from starting. Keep PostgreSQL-only steps in the production inventory and register them in the portable plan's exclusion list in the same change. Run the portable schema test on an empty database. Detect native guards with `rg -n 'require PostgreSQL' crates/modules/rustok-product/src/migrations`. Category: persistence verification. Dimensions: preconditions and branch completeness. | [Portable migration plan](../../crates/utils/rustok-migrations/src/lib.rs), [Migration contract](../../crates/utils/rustok-migrations/README.md#sqlite-unit-test-schema) |
| `P-MIGRATION-BOOTSTRAP-GENERATION` | The fresh PostgreSQL observer expected Channel and RBAC generations to equal their initial INSERT values. Later repairs advance them even on an empty database, through statement-level triggers or explicit updates. Derive the expected generation from retained migration identities in each verified journal, as in `6 * applied(CHANNEL_LIFECYCLE)`, and require equal generations before exempting an `updated_at` difference. Detect with `rg -n -e 'FOR EACH STATEMENT' -e 'generation = generation \+ 1' crates/modules/rustok-channel/src/migrations crates/modules/rustok-rbac/src`. Category: persistence verification. Dimensions: side-effect completeness and plan identity. | [Bootstrap verifier](../../crates/utils/rustok-migrations/src/verification/bootstrap.rs) |
| `P-SQLITE-REBUILT-TABLE-TRIGGER` | Forum's Taxonomy cutover rebuilt a SQLite table and removed its attached counter trigger. A later migration tried to drop the missing trigger before reinstalling it, halting a fresh schema. Drop the prior trigger if it exists, then create the canonical guard and reconcile the data in the same migration. Verify the ordered migration chain from an empty SQLite database. Detect with `rg -n -e 'DROP TABLE' -e 'DROP TRIGGER' crates/modules/rustok-forum/src/migrations`. Category: persistence. Dimensions: preconditions and side-effect completeness. | [Forum repair migration](../../crates/modules/rustok-forum/src/migrations/m20261126_000046_reconcile_reply_publication_counters.rs) |
| `P-PROJECTION-FIXTURE-OWNER-WIRING` | Blog projection tests asserted Taxonomy category and tag values while supplying `NoopBlogTaxonomyPort`. Compose the production adapter in the fixture and apply the owner migrations. Install shared PostgreSQL extensions outside isolated test schemas before running their migrations. Detect candidates with `rg -n 'NoopBlogTaxonomyPort\|taxonomy_terms' crates/modules/rustok-search/tests`. Category: verification. Dimensions: side-effect completeness and dependency admission. | [PostgreSQL fixture](../../crates/modules/rustok-search/tests/blog_projection_postgres_test.rs), [Production adapter](../../crates/modules/rustok-content-orchestration/src/blog_taxonomy.rs) |
| `P-IGGY-TOPOLOGY-FIXTURE-DEFAULTS` | Iggy fixtures with complete topology literals stopped compiling when the owner added message and cursor durability. Override the stream and partition fields the case needs and inherit the owner's defaults using `..TopologyConfig::default()`. Set a durability field explicitly when that choice is the behavior under test. Detect with `rg -n 'TopologyConfig' apps/server/tests crates/modules/rustok-iggy/tests crates/modules/rustok-social-graph/tests`. Category: verification. Dimensions: preconditions and branch completeness. | [Iggy topology defaults](../../crates/modules/rustok-iggy/src/config.rs), [Product redelivery fixture](../../apps/server/tests/product_index_refresh_redelivery_postgres_iggy.rs) |
| `P-IGGY-CONSUMER-CURSOR-SHUTDOWN` | Dropping a persistent Iggy consumer stops its local reader while the broker can still assign partitions to its session. A replacement may join the group and wait instead of receiving an unacknowledged event. Use `IggyModuleConsumer::run` with the host stop signal for standalone delivery. It races shutdown only against receiving, checks admission again before effects, and completes an admitted delivery before closing its manual-commit cursor. Await cursor shutdown before closing the transport. Review with `rg -n -e open_persistent_ -e 'group.shutdown' apps/server/src/services crates/modules/rustok-iggy/src`. Category: transport lifecycle. Dimensions: state transitions and order of operations. | [Iggy connector contract](../../crates/modules/rustok-iggy-connector/docs/README.md), [Graceful shutdown fixture](../../crates/modules/rustok-iggy/tests/postgres_journal.rs) |
| `P-IGGY-BROKER-SDK-COMPATIBILITY` | A stale Compose image and bundled startup environment can target a different broker release after an SDK upgrade. The 0.10 broker requires the matching Rust SDK, accepts `IGGY_PATH` for storage, and uses a fresh data directory when upgrading from 0.9. Verify the image, startup environment, healthcheck and legacy data path separately. Detect old image or path settings with `rg -n 'apache/iggy:0\.9|\.env\("IGGY_SYSTEM_PATH"' docker-compose.yml crates/modules/rustok-iggy-connector/src`. Category: runtime configuration. Dimensions: preconditions and state transitions. | [Iggy runtime versions and storage](../references/iggy/README.md), [Compose service](../../docker-compose.yml) |
| `P-REACT-EFFECT-EVENT-NETWORK-LOOP` | Next storefront Search effects depended on functions returned by `useEffectEvent`. Each network response rendered a new function identity and triggered the effect again. Use effect events only inside effects. Depend on stable scope values, use a normal callback for UI actions, and ignore completions superseded by new requests. Detect candidates with `rg -n 'useEffectEvent\|useEffect\(' apps/next-frontend/packages/search`. Category: effects. Dimensions: ordering and side-effect control. | [Search view](../../apps/next-frontend/packages/search/src/index.tsx), [Browser regression](../../apps/next-frontend/tests/e2e/smoke.spec.ts) |
| `P-SEARCH-FILTER-OPTION-PROJECTION` | Native storefront and GraphQL mapped the same Product schema rows separately. GraphQL suggested non-structural categories and attributes that only supported sorting or applied to variants. Use the owner record's `into_search_filter_option()` in each transport and map its result to the local response shape. Detect diverging rules with `rg -n 'into_search_filter_option\|is_filterable \|\| is_sortable' crates/modules/rustok-product crates/modules/rustok-commerce`. Category: projection. Dimensions: transport parity and preconditions. | [Owner projection](../../crates/modules/rustok-product/src/services/catalog_schema_service.rs), [Native transport](../../crates/modules/rustok-product/storefront/src/transport/native_server_adapter.rs), [GraphQL](../../crates/modules/rustok-commerce/src/graphql/query.rs) |
| `P-SSR-INPUT-INITIAL-VALUE` | The generated SSR editor and filters used reusable controls that bound only a browser property. The server HTML omitted the initial value, so a plain form could submit a blank title or lose a filter. Render the HTML `value` attribute alongside the reactive property, for example `value=move \|\| value.get()` next to `prop:value=move \|\| value.get()`. Detect affected inputs with `rg -n 'prop:value' crates/ui/rustok-ui/leptos/src/input.rs crates/ui/rustok-ui-forms/leptos/src/inputs.rs`. Category: UI delivery. Dimension: data preservation. | [Input](../../crates/ui/rustok-ui/leptos/src/input.rs), [Form input](../../crates/ui/rustok-ui-forms/leptos/src/inputs.rs) |
| `P-SSR-OWNER-POLICY-RESOURCE` | A server-rendered extension read a browser-only `LocalResource` as an availability decision and interpreted a pending value as disabled. It also read raw tenant settings instead of the owner policy. Resolve the current owner hint inside the selected SSR-capable resource, before its dependent revision/data read; skip unselected subjects, distinguish failure from disabled, and leave actual operation admission with the owner. Detect with `rg -n 'LocalResource|TenantService' apps/storefront/src/modules/forum_reactions_composition.rs`. Category: SSR composition; dimensions: branch completeness, ordering and ownership. Source guards updated, mounted verification pending. | [Host](../../apps/storefront/src/modules/forum_reactions_composition.rs), [Forum policy](../../crates/modules/rustok-forum/src/services/engagement_mode.rs) |
| `P-STATIC-GUARD-PRODUCTION-SCOPE` | A source guard scanned the whole server file and treated a test's direct relay call as a production bypass. It also pinned an obsolete timeout literal. Inspect the production entry point for its invocation and the context builder for required semantics, for example `workerContext.includes('.with_deadline(')`. Detect whole-file checks with `rg -n 'serverRelayWorker\.includes|with_deadline\(Duration::from_secs\(30\)\)' scripts/verify`. Category: verification. Dimension: branch completeness. | [Outbox FBA guard](../../scripts/verify/verify-outbox-fba.mjs) |
| `P-TENANT-CACHE-PAYLOAD-IDENTITY` | Positive cache decoding returned a context without checking its selector or active state, unlike the owner projection path. Validate nonnil identity, matching UUID/slug/host and active state before fill and before returning hits or coalesced results; retain generation freshness checks. Category: cache integrity; dimensions: identity and admission. Doctor opt-in contract review recognizes the two historical direct-conversion shapes in the canonical tenant cache loader: an immediately loaded context converted into its positive cache envelope without visible local validation, and a direct or immediately bound converted cache-result return without visible local validation in the suffix. It does not prove selector equality, activity or generation freshness and leaves other cache flows to owner review. [Historical fix](https://github.com/RusTokRs/RusTok/commit/30a89cb67454edeef7bb0cc48a868b8c886e4f2d). Typed-cache regression source unrun. | [Tenant loader](../../apps/server/src/middleware/tenant.rs), [Regression](../../apps/server/src/middleware/tenant_tests.rs) |
| `P-TENANT-SUBDOMAIN-PRECEDENCE` | First-match routing relied on a deserializer sort absent from directly constructed typed settings; an exact configured nested base could resolve as an enabled tenant under a broader base, while valid nested-base tenant hosts were rejected. Select the longest label-delimited matching base before validating one tenant label; reserve exact bases and never fall back after classification. Category: tenant routing; dimensions: precedence, identity and branch completeness. Detect with `rg -n subdomain_identifier apps/server/src/middleware/tenant_resolution.rs`. Unit and integration regression sources unrun. | [Resolver](../../apps/server/src/middleware/tenant_resolution.rs), [Middleware test](../../apps/server/tests/tenant_resolver_invariants_test.rs) |
| `P-AUTH-CREDENTIAL-QUEUE-DEADLINE` | Tokio timeout may return a ready semaphore acquisition when a queued request is polled after its deadline. Record one monotonic admission deadline, use timeout_at, then reject at or after that deadline even on successful acquisition; drop both permits without submitting blocking work. Preserve fail-fast synchronous admission and running-worker ownership. Detect with `rg -n 'CredentialWorkBudget|timeout_at' crates/modules/rustok-auth/src/credentials.rs`. Category: resource admission; dimensions: temporal bounds and failure behavior. Paused-clock owner regression authored, unrun. Doctor's advisory recognizes the historical timeout-only tail and the current deadline binding with omitted or late-only rejection; arbitrary clock/control flow remains owner review. | [Credential owner](../../crates/modules/rustok-auth/src/credentials.rs) |
| `P-AUTH-NATIVE-INGRESS-QUOTA-PARITY` | Native credential HTTP functions could reach the Auth relay under the general API quota rather than the original caller's Auth quota; REST session revocation paths also missed the dedicated namespace. The same omission affected native password-reset confirmation, email verification request and confirmation, and admin password changes. Derive the Auth selection from the REST credential declarations and registered native POST paths before the API fallback; match parameterized REST paths via Axum's route template, preserving the original trusted IP, separate upstream admission and native current-user API quota. Category: admission security; dimensions: transport parity and identity. Detect with `rg -n 'registered_auth_rate_limit_paths\|credential_route_paths' apps/server/src/services/app_runtime.rs`. Composed-policy regression unrun. | [Host composition](../../apps/server/src/services/app_runtime.rs), [Native Auth relay](../../crates/modules/rustok-auth/ui/src/transport/native_server_adapter.rs) |
| `P-AUTH-FINAL-HTTP-RECEIPT` | The Next Admin lifecycle proxy, Next Admin session adapter and Leptos REST clients accepted any successful HTTP class response with a matching payload. In these synchronous Auth contracts, an accepted-but-incomplete response must not confirm an operation or update the client's session projection. Require HTTP 200 and validate the owner payload. Preserve the separate unconfirmed password-reset outcome when its single-use write might have committed. Detect with `rg -n 'invalidAcknowledgement|StatusCode::OK' apps/next-admin/src/app/api/rustok/auth-lifecycle apps/next-admin/src/shared/api/auth-server.ts crates/modules/rustok-auth/ui/src/transport`. Category: transport acknowledgement; dimensions: state transitions and failure semantics. Regression sources authored, unrun. | [Next proxy](../../apps/next-admin/src/app/api/rustok/auth-lifecycle/route.ts), [Leptos transport](../../crates/modules/rustok-auth/ui/src/transport/cookie_adapter.rs) |
| `P-AUTH-CREDENTIAL-FAILURE-EVIDENCE` | Native sign-in treated receipt errors containing “invalid” as bad credentials; Next turned owner outages and browser-session publication failure into the same denial. Preserve trusted status at the native boundary and project fixed Auth.js error codes only. Distinguish rate limits from definitive refusals and unconfirmed writes; never replay credential establishment automatically. Detect with `rg -n 'map_server_auth_error|ADMIN_CREDENTIAL_UNCONFIRMED|credential_form_failure' apps/next-admin crates/modules/rustok-auth`. Category: authentication. Dimensions: outcome integrity, admission and privacy. | [Next credentials](../../apps/next-admin/src/shared/api/auth-credentials.ts), [Leptos transport](../../crates/modules/rustok-auth/ui/src/transport/mod.rs) |
| `P-AUTH-PROTECTED-ROUTE-RESTORE-EVIDENCE` | Leptos redirected every unconfirmed restore to sign-in; the no-script host instead left an empty snapshot spinning. Render protected content only for verified admission, distinguish in-progress, email verification, and generation-bound renewal refusal, and keep an uncertain attempt on its URL with recovery links. An empty SSR projection does not prove guest. Detect with `rg -n 'ProtectedRouteStatus|settle_failed_refresh' crates/modules/rustok-auth/ui apps/admin`. Category: authentication. Dimensions: outcome integrity, scope and recovery. | [Auth provider](../../crates/modules/rustok-auth/ui/src/ui/leptos/context.rs), [Admin host](../../apps/admin/src/app/router.rs) |
| `P-AUTH-UNCONFIRMED-LOGOUT-INTENT` | Leptos unmounted the menu holding logout feedback, and background renewal could reopen the protected screen after an unconfirmed exit. Keep the intent on the provider, hide protected content and suspend renewal; allow only an explicit retry of the same captured scope, tenant and session lineage. A conflict or abandoned operation must not retarget the logout. Detect with `rg -n 'SignOutUnconfirmed|logout_retry_target' crates/modules/rustok-auth/ui apps/admin`. Category: authentication. Dimensions: outcome integrity, intent retention and scope. | [Auth provider](../../crates/modules/rustok-auth/ui/src/ui/leptos/context.rs), [Admin host](../../apps/admin/src/app/router.rs) |
| `P-AUTH-REST-ERROR-BOUNDARY` | A native Auth relay copied arbitrary upstream error bodies into server-function errors and inferred status from their prose. Preserve the numeric upstream error status without reading the body, classify invalid acknowledgements as 502 and map login 401 separately from other unauthorized requests. Detect with `rg -n 'decode_auth_rest|map_server_auth_error' crates/modules/rustok-auth/ui/src/transport`. Category: transport diagnostics; dimensions: error classification and privacy. Regression sources authored, unrun. | [Native Auth relay](../../crates/modules/rustok-auth/ui/src/transport/native_server_adapter.rs) |
| `P-AUTH-GRAPHQL-ERROR-METADATA` | The Leptos Auth adapter discarded stable GraphQL error codes and inferred authentication failure from message text. It could also lose a numeric HTTP status when its string included a reason phrase. Use metadata-preserving execution and map the owner's closed codes and numeric transport status, never localized prose. Unknown errors stay unclassified as bad-gateway failures, without retry. Detect with `rg -n 'execute_with_metadata|map_graphql_auth_error' crates/modules/rustok-auth/ui/src/transport/graphql_adapter.rs`. Category: transport diagnostics; dimensions: error classification and localization. Regression sources authored, unrun. | [Leptos Auth GraphQL](../../crates/modules/rustok-auth/ui/src/transport/graphql_adapter.rs) |
| `P-RBAC-PUBLIC-ERROR-PROJECTION` | The RBAC GraphQL bridge returned host diagnostics as public error messages, and browser dialogs echoed arbitrary transport errors. Log internal diagnostics at the owner boundary, retain the public error code, and display details only for recognized owner refusals. An unavailable receipt is not evidence of rollback; check authoritative state before retrying. Detect with `rg -n -e map_role_write_error -e roleMutationFailureDetail -e public_owner_error crates/modules/rustok-rbac apps/next-admin/packages/rbac`. Category: transport diagnostics; dimensions: privacy and outcome integrity. | [Owner GraphQL](../../crates/modules/rustok-rbac/src/graphql/mutation.rs), [Leptos projection](../../crates/modules/rustok-rbac/admin/src/transport/mod.rs), [Next projection](../../apps/next-admin/packages/rbac/src/api/mutation-error.ts) |
| `P-AUTH-GRAPHQL-REDIRECT-BOUNDARY` | Sensitive Auth GraphQL operations inherited the generic client's redirect policy. Use the explicit no-redirect transport, with no ambient cookies or caching for browser Fetch and only an explicitly supplied bearer for authenticated reads. Reject before issuing a follow-up, not just after inspecting the final URL; do not silently fall back to the default client. Detect with `rg -n 'execute_without_redirects_metadata|RequestRedirect::Error' crates/ui/rustok-graphql/src crates/modules/rustok-auth/ui/src`. Category: transport security; dimensions: endpoint authority and credential handling. Regression source authored, unrun. | [Shared GraphQL client](../../crates/ui/rustok-graphql/src/lib.rs), [Auth GraphQL adapter](../../crates/modules/rustok-auth/ui/src/transport/graphql_adapter.rs) |
| `P-AUTH-CLIENT-ACCESS-DEADLINE` | Leptos derived the local access deadline from receipt time and the response TTL alone, so transport delay could extend the projection beyond the JWT's own expiry. Cap the deadline at the earlier of receipt TTL and the parsed JWT expiry, reject malformed or expired receipts, and choose cookie refresh rather than a current-user read when restoring a near-expiry projection. Next Admin also retains the earlier absolute access deadline and the separately issued refresh deadline from receipt time. It refuses publication if either no longer has a usable lifetime, without restarting either TTL when it writes cookies. The parsed claim is never authentication authority. Detect with `rg -n 'access_session_deadline|restore_needs_refresh|accessExpiresAtMs|refreshExpiresAtMs' crates/modules/rustok-auth/ui/src apps/next-admin/src/shared/api`. Category: credential lifecycle; dimensions: temporal bounds and restoration. Regression sources authored, unrun. | [Leptos session transport](../../crates/modules/rustok-auth/ui/src/transport/mod.rs), [Restore path](../../crates/modules/rustok-auth/ui/src/ui/leptos/context.rs) |
| `P-PROFILES-PREFERRED-LOCALE-WRITE` | Updating the preference could strand the only localized profile copy and return an error after the preference had already committed. Check that the new preferred/default locale order can still resolve a copy before writing. Both storefronts submit on behalf of the current owner, render only confirmed receipts, and keep the interface locale separate. Category: profile settings; dimensions: mutation preconditions, identity and transport receipts. | [Profiles locale write](../../crates/modules/rustok-profiles/src/locale_write.rs) |
| `P-PROFILES-BOUNDED-IMAGE-UPLOAD` | A profile uploader must not bypass Media creation grants, admit arbitrary multipart content, or report a saved avatar just because bytes were stored. Bind one bounded, validated image to the verified tenant and uploader through Media; accept the creation receipt and apply it only after a separate Profiles save. Category: profile media; dimensions: authority, size limits and confirmation. | [Media multipart route](../../crates/modules/rustok-media/src/controllers/mod.rs), [Avatar UI](../../crates/modules/rustok-profiles/storefront/src/ui/leptos.rs) |
| `P-PROFILES-OWN-MEDIA-CHOICES` | Reusing an administrative media library for an avatar risks tenant-wide disclosure and lets the choice go stale before save. Give self-service a capped Media owner query scoped to tenant and uploader, expose only selection metadata, and recheck the active ready image on write. Preserve unrelated profile slots. Category: profile media; dimensions: principal ownership, bounded reads and write admission. | [Media owner](../../crates/modules/rustok-media/src/service.rs), [Profiles write](../../crates/modules/rustok-profiles/src/graphql/mutation.rs) |
| `P-PROFILES-INDEPENDENT-MEDIA-SLOT` | Optional GraphQL image IDs conflate omission with removal, so editing one image clears the other. Decode missing/null/value into Keep/Clear/Set, validate new references through Media, update only supplied owner columns, reject empty patches, and publish the owner event atomically. Bind every self-service write to the authenticated tenant. Category: profile media; dimensions: patch presence, concurrency and tenant scope. | [Profiles GraphQL](../../crates/modules/rustok-profiles/src/graphql/mutation.rs), [Atomic owner write](../../crates/modules/rustok-profiles/src/media_write.rs) |
| `P-AUTH-PROFILE-NO-PHANTOM-CONTROLS` | An Auth name patch can return success while locally editable avatar, time-zone and notification-language fields are discarded, or an audit export button does nothing. Show only backed actions, keep the host locale toggle separate from account saves, and leave Profiles-owned fields and unsupported settings to their owner workflows. Category: UI contract; dimensions: mutation outcomes and module ownership. | [Leptos profile](../../crates/modules/rustok-auth/admin/src/ui/profile.rs), [Profiles owner](../../crates/modules/rustok-profiles/docs/README.md) |
| `P-AUTH-PROFILE-PATCH-PRESENCE` | Leptos and Next admin profile forms collapsed a deliberately cleared name to null or omission, which the Auth owner correctly treated as no change. Preserve the supplied empty string at both form-to-transport boundaries, and hydrate the field from the confirmed owner value, including null. Detect with `rg -n 'prepare_profile_name|UPDATE_PROFILE_MUTATION' crates/modules/rustok-auth/admin/src apps/next-admin/packages/auth/src/profile`. Category: command mapping; dimensions: input semantics and client parity. Regression sources authored, unrun. | [Leptos preparation](../../crates/modules/rustok-auth/admin/src/core.rs), [Next profile form](../../apps/next-admin/packages/auth/src/profile/components/profile-view-page.tsx) |
| `P-AUTH-GRAPHQL-WS-RATE-LIMIT-IDENTITY` | GraphQL WebSocket `connection_init` omitted the request header context consumed by the Auth GraphQL limiter, collapsing every WebSocket credential mutation into the shared `ip:unknown` bucket. Derive the key with the canonical trusted-proxy IP resolver and pass only the sanitized internal client-IP header into operation data; never copy raw handshake headers or credentials. Category: admission security; dimensions: transport parity and identity. Regression source authored, unrun. | [GraphQL WebSocket context](../../apps/server/src/controllers/graphql.rs), [Auth GraphQL limiter](../../crates/modules/rustok-auth/src/graphql/rate_limit.rs) |
| `P-AUTH-CONFIG-POLICY-MUTABILITY` | Public `AuthConfig` policy fields and infallible builders let consumers mutate issuer/audience, token lifetimes or the password floor after validation, and even after a live JWT generation is admitted. Keep policy fields private, expose read-only getters, make public builders validate and return `Result`, and reject policy mutation once the key source is live. Category: configuration boundary; dimensions: policy integrity and runtime authority. Regression source authored, unrun. | [Auth configuration](../../crates/modules/rustok-auth/src/config.rs), [Host policy consumers](../../apps/server/src/host.rs) |
| `P-HTTP-CREDENTIAL-CACHE-PARITY` | Path-based cache protection omitted the parallel native server-function transport; a Set-Cookie response outside protected paths was not independently guarded at the host edge. Apply one outer-edge no-store/no-cache policy to credential route families and any response carrying Set-Cookie, overriding conflicting cache fields and preserving cookie fields and unrelated public asset caching. Category: HTTP security; dimensions: transport parity, branch completeness and representation privacy. Detect with `rg -n 'is_credential_response_path\|credential_response\|SET_COOKIE' apps/server/src/middleware/security_headers.rs`. Source regressions unrun. | [HTTP edge](../../apps/server/src/middleware/security_headers.rs), [Router](../../apps/server/src/services/app_router.rs) |
| `P-OUTBOX-EXACT-PUBLICATION-IDENTITY` | The connector carried the event UUID only as request metadata while generating an unrelated broker header ID; simulated publication could return success, and transport errors could be misclassified after side effects. Bind canonical UUID to the actual broker message ID, use awaited direct send, reject unavailable SDK and retry ambiguous target failures with the same identity. Category: event delivery; dimensions: idempotency and outcome semantics. Detect with `rg -n 'broker_message_id|DirectConfig' crates/modules/rustok-iggy-connector/src/lib.rs`. Source regressions unrun. | [Connector](../../crates/modules/rustok-iggy-connector/src/lib.rs), [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-OUTBOX-SHARED-EXECUTION-ADMISSION` | Process-local dispatch limits could multiply across relay instances; different reclaim TTLs could steal live claims. Serialize claim/refresh under one durable policy row, share the TTL and count canonical live claims before admission. Replenish only free slots and drain existing work on claim errors. Category: concurrency; dimensions: admission, time and backpressure. Detect with `rg -n lock_execution_policy crates/modules/rustok-outbox/src/relay.rs`. Source regressions unrun. | [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-OUTBOX-DURABLE-RETRY-POLICY` | Independent relays could disagree on retry budget and backoff while sharing a TTL. Bind the complete millisecond retry tuple on the existing execution policy, read back exact binding, reject divergent startup/claim/refresh and fence reconfiguration until claims drain. Category: concurrency; dimensions: shared authority, retry determinism and state integrity. SQLite/PostgreSQL regressions unrun. | [Relay](../../crates/modules/rustok-outbox/src/relay.rs), [Storage](../../crates/libs/rustok-outbox-storage/src/migration.rs) |
| `P-OUTBOX-LIVE-CAPACITY-HORIZON` | Counting reservations against a pass's frozen reclaim horizon retains expired permits and delays unrelated work. Sample fresh SQL time under the policy fence for live capacity, preserve the fixed due/reclaim horizon and cursor, and use the SQL guard's parsed millisecond lease comparison on SQLite. This is work-conserving admission, not strict worker fairness. Detect with `rg -n 'claim_live_after|claim_reclaimable_at|live_cutoff' crates/modules/rustok-outbox/src/relay.rs`. Category: concurrency; dimensions: capacity, time and progress. SQLite source regression unrun. | [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-OUTBOX-COOPERATIVE-ADMISSION-PACING` | Immediate sliding-window refills and zero-delay successful background passes can favor a hot relay and synchronize competing pollers. Apply bounded positive independent jitter outside SQL ownership before repeated admissions and after background passes, preserving configured minimum poll intervals and shutdown behavior. This is mitigation, not FIFO or starvation freedom. Detect with `rg -n 'relay_poll_delay|admission_delay' crates/modules/rustok-outbox crates/modules/rustok-events-module/src/outbox_relay_worker.rs`. Category: concurrency; dimensions: scheduling and progress. Source regression unrun. | [Relay timing](../../crates/modules/rustok-outbox/ports/src/lib.rs), [Events supervisor](../../crates/modules/rustok-events-module/src/outbox_relay_worker.rs) |
| `P-OUTBOX-COOPERATIVE-FIFO-ADMISSION` | Jitter alone cannot order competing live waiters. Persist bounded tickets by relay incarnation; expire/withdraw inactive entries and consume the live head atomically with claims under policy-before-event locking. Limit contested turns to one claim, preserve uncontested batches, verify complete queue readback. FIFO applies to live registered canonical waiters, not arbitrary SQL or stopped pollers. Detect with `rg -n 'outbox_admission_waiters|admission_incarnation' crates/modules/rustok-outbox crates/libs/rustok-outbox-storage`. Category: concurrency; dimensions: scheduling, resource bounds and progress. Source regressions unrun. | [Relay](../../crates/modules/rustok-outbox/src/admission.rs), [Storage](../../crates/libs/rustok-outbox-storage/src/migration.rs) |
| `P-OUTBOX-ADMISSION-WAITER-SQL-INTEGRITY` | Direct queue DML could bypass canonical ticket order, expiry and capacity or replace an existing waiter. Fence PostgreSQL statements with earlier policy NOWAIT and queue relation ownership, require READ COMMITTED, reject TRUNCATE, enforce canonical identity and bounded append/renewal, reject SQLite REPLACE including rowid aliases. Do not equate structural DML guards with caller authentication; deletion remains an owner operation. Detect with `rg -n 'outbox_admission_waiter_(fence|guard|insert_guard)' crates/libs/rustok-outbox-storage/src/migration.rs`. Category: persistence; dimensions: ordering, capacity, time and concurrency. SQLite source regression unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/migration.rs) |
| `P-OUTBOX-LIVE-INTENT-CLAIM-FENCE` | A monotonic token rotation could detach a still-live exact open intent from its source claim. Reject rotation until expiry when the open token matches the old claim; preserve pre-intent refresh and successor refresh over older evidence. Check SQL temporal floor and use NOWAIT policy/relation preflight before later guards. Not caller authentication or proof an expired effect stopped. Detect with `rg -n 'outbox_guard_live_claim|outbox_live_claim_guard' crates/libs/rustok-outbox-storage/src/migration.rs`. Category: concurrency; dimensions: temporal authority, ownership and recovery. SQLite/PostgreSQL source regressions unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/migration.rs), [Tests](../../crates/modules/rustok-outbox/tests/integration.rs) |
| `P-OUTBOX-REPLAY-WITNESS-COVERAGE` | Delivery history grew new attempt settlement and primary attribution tables without extending replay's comparison witness. Include every source-owned delivery history in bounded, ordered full-row digests, including absence; recheck after requeue and receipt settlement, rolling back on mismatch. Reserve PostgreSQL read relations NOWAIT; do not claim cross-event or privileged-tampering protection. Detect with `rg -n 'ReplayHistorySnapshot|outbox_attempt_settlements|outbox_primary_attempts' crates/libs/rustok-outbox-storage/src/replay_audit.rs`. Category: persistence; dimensions: side-effect completeness and replay integrity. SQLite/PostgreSQL source regressions unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/replay_audit.rs) |
| `P-OUTBOX-RETENTION-ACK-EXACT-READBACK` | Locked retention candidates could be partially deleted or compared by lexical SQLite time; receipt insertion could rewrite the source before effect admission. Use parsed age predicates, require exact delete count and absence of selected sources/cascades with permanent identities intact; verify source and subscription after new ACK. Preserve UUID-lifetime receipts across replay. Detect with `rg -n 'verify_pruned_history|retention_age_predicate|acknowledgement authority changed' crates/modules/rustok-outbox crates/libs/rustok-outbox-storage`. Category: persistence; dimensions: temporal authority, atomicity and effect admission. SQLite source regressions unrun. | [Retention](../../crates/modules/rustok-outbox/src/retention.rs), [Consumer](../../crates/libs/rustok-outbox-storage/src/consumers.rs) |
| `P-OUTBOX-EXECUTION-POLICY-INTEGRITY` | Ordinary SQL could reset the durable singleton or reserve claims outside relay admission. Reject singleton replacement/reset and cap/TTL changes while any claim remains; use the same policy writer fence for direct claim DML, check live capacity and reject unbound policies. Category: persistence; dimensions: state integrity, concurrency and resource bounds. Detect with `rg -n 'outbox_guard_execution_claim|SQLITE_EXECUTION_CLAIM' crates/libs/rustok-outbox-storage/src/migration.rs`. PostgreSQL and SQLite regressions authored, unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/migration.rs), [ADR](../../DECISIONS/2026-03-11-queue-runtime-source-of-truth-outbox.md) |
| `P-OUTBOX-TEMPORAL-HIGH-WATER` | SQL time alone could regress across restart or jump forward beyond lease assumptions. Persist a monotonic floor at independent boundaries; validate bounded SQL/host observations and keep global writer locks out of owner transactions. Category: persistence; dimensions: time and lock order. Detect with `rg -n observe_database_clock crates/libs/rustok-outbox-storage crates/modules/rustok-outbox`. Source regressions unrun. | [Clock](../../crates/libs/rustok-outbox-storage/src/clock.rs) |
| `P-OUTBOX-TEMPORAL-FLOOR-INTEGRITY` | Ordinary DML could reset or forge a durable clock floor; initialization could resurrect a missing singleton at zero. Fence the baseline in a transaction, reject replacement, decreasing and future advances, and seed only newly created tables. Keep no-op reservations and fail closed on a preexisting future floor. Category: persistence; dimensions: continuity and time. Detect with `rg -n 'outbox_guard_temporal_clock|SQLITE_TEMPORAL_CLOCK_GUARD' crates/libs/rustok-outbox-storage/src/migration.rs`. SQLite/PostgreSQL source regressions unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/migration.rs) |
| `P-OUTBOX-EXACT-TEMPORAL-ADMISSION` | A clock advance could report one affected row without persisting the sampled floor; transport ACK sampled before source ownership and could backdate retention age. Reserve writer ownership without synthetic row updates, verify exact floor before commit, and acquire the event NOWAIT before ACK time sampling and full transition readback. Category: persistence; dimensions: temporal authority, lock order and exact write evidence. SQLite/PostgreSQL regression sources unrun. | [Clock](../../crates/libs/rustok-outbox-storage/src/clock.rs), [Transport](../../crates/libs/rustok-outbox-storage/src/transport.rs) |
| `P-OUTBOX-DISPATCH-ATTEMPT-LEDGER` | A relay crash after broker invocation but before SQL ACK could leave no attempt evidence and never consume retry budget. Persist one exact-claim intent before I/O; atomically close it with ACK/retry/DLQ; recover abandoned open attempts as uncertain through the same failure budget. Distinguish proven pre-call cancellation and preserve event UUID publication identity. Category: persistence; dimensions: crash recovery and effect uncertainty. Detect with `rg -n begin_dispatch_attempt crates/modules/rustok-outbox/src/relay.rs`. Regression sources unrun. | [Relay](../../crates/modules/rustok-outbox/src/relay.rs), [ADR](../../DECISIONS/2026-03-11-queue-runtime-source-of-truth-outbox.md) |
| `P-OUTBOX-DURABLE-FANOUT-CHECKPOINT` | A successful external publish followed by local projection failure caused repeated primary publication; topology drift could bypass required delivery. Pin the per-event route before I/O, persist primary acceptance under exact live claim/open intent, and skip only confirmed external directions on compatible retry. Keep local/process-scoped effects repeatable and preserve ambiguous broker outcomes. Category: persistence; dimensions: partial delivery and routing. Detect with `rg -n publish_primary_with_checkpoint crates/modules/rustok-outbox/src/relay.rs`. Regression sources unrun. | [Relay](../../crates/modules/rustok-outbox/src/relay.rs), [ADR](../../DECISIONS/2026-07-23-global-event-delivery-profiles.md) |
| `P-OUTBOX-STANDALONE-PRIMARY-CONTINUITY` | Standalone broker-only relay previously did not persist primary acceptance before final SQL ACK. Reuse canonical primary checkpoint with no local obligation, verify admitted route even on skip, and verify unchanged checkpoint across successful event/attempt settlement. Ambiguous pre-checkpoint effects remain at-least-once; offline deduplication assessment is not live authority. Source regressions unrun. | [Standalone](../../crates/modules/rustok-outbox/src/bin/service.rs), [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-OUTBOX-RECEIPT-POST-LOCK-EXPIRY` | Token-only mutation could revive or finalize an expired receipt. Acquire write ownership before sampling time, check the half-open lease interval, recheck reclaim age and preserve the expired fingerprint. Category: persistence; dimensions: temporal authority and idempotency. Detect with `rg -n live_processing_time crates/libs/rustok-outbox-storage/src/idempotency.rs`. Source regressions unrun. | [Receipts](../../crates/libs/rustok-outbox-storage/src/idempotency.rs) |
| `P-OUTBOX-RECEIPT-RELEASE-FINGERPRINT` | Deleting a receipt to release a transient failure also frees the key for a different request. Keep the original identity and fingerprint; transition to released under the live token, rotate the token, and permit only exact-request re-admission via a fenced CAS. Category: persistence; dimensions: identity, concurrency and state transitions. Detect with `rg -n 'release_retryable|STATUS_RELEASED' crates/libs/rustok-outbox-storage/src/idempotency.rs`. Source regression unrun. | [Receipts](../../crates/libs/rustok-outbox-storage/src/idempotency.rs) |
| `P-OUTBOX-SLOT-BOUND-RELAY-PASS` | Claiming a full batch before dispatch consumes leases while rows wait, and lifetime-counter deltas include other calls. Bound reservations to available execution slots, serialize clone passes through task teardown, advance an ordered cursor, and count joined durable outcomes. Category: concurrency; dimensions: admission, cancellation and metrics. Detect with `rg -n process_pending_once_report crates/modules/rustok-outbox/src/relay.rs`. Source regressions unrun. | [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-REGISTRY-ATTACHMENT-EVIDENCE-ABA` | A same-byte reupload can share a timestamp with an earlier signature; even a different timestamp can prevent recording identical facts again under an unscoped digest. Under the aggregate lock, derive the attachment occurrence from the unique exact upload receipt, include it in the author evidence fingerprint, and require that witness on validation, publication, contract assembly and exact replay. For build/admission facts bind the exact committed stage as well, compare manifest/payload/signature identities, and retain immutable admission history so a same-byte restage can record new facts without replacing prior decisions. Published reads select the originally recorded admission digest. Bind owner-pass events and atomic approval to the same current witness; make stage receipts immutable so a revision cannot be reused for different facts. Keep historical unbound evidence without treating it as current. Detect `rg -n 'author.created_at|current_author_signature_sql' crates/modules/rustok-modules/src/governance`. Category: persistence and authorization; dimensions: identity, temporal correctness, concurrency. | [Owner witness](../../crates/modules/rustok-modules/src/governance/receipts.rs), [Evidence writer](../../crates/modules/rustok-modules/src/governance/evidence.rs) |
| `P-OUTBOX-DATABASE-LEASE-CLOCK` | Process-local clocks could prematurely reclaim distributed leases. Timestamp-only receipt CAS could miss a same-tick token change. Use SQL wall time, monotonic dispatch budgets, fresh relay tokens and prior receipt-token predicates. Bound intervals and check temporal arithmetic. A raw queue fixture stamped with host time can also violate the SQLite millisecond creation-time fence (CI run 51676055364). For relay tests seed with `OutboxTransport::new(db).publish(envelope).await` to exercise the real database-clock and identity admission instead of an independent timestamp. Category: concurrency; dimensions: temporal authority and arithmetic. Detect with `rg -n database_now crates/libs/rustok-outbox-storage crates/modules/rustok-outbox`. Source regressions unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/lib.rs), [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-AUTH-TRANSACTION-RETRY-AUTHORITY` | Generic string-filtered retries cannot distinguish aborted transactions from uncertain commits; consent revocation also discarded driver failures. Preserve typed statement SQLSTATE, consume the transaction with explicit rollback and bounded backoff, then redo clock and live credential admission. Never replay commit errors or external effects. Detect with `rg -n 'rollback_for_transaction_retry|revoke_locked_user_consent' crates/libs/rustok-core apps/server/src/services`. Category: concurrency; dimensions: authorization and outcome semantics. Source regressions unrun. | [Core](../../crates/libs/rustok-core/src/resilience/retry.rs), [Host](../../apps/server/src/services/auth_admin_mutation_provider.rs) |
| `P-RBAC-DURABLE-CACHE-FILL` | A raw relation mutation could race a cache miss after the grant read without advancing the process token. Bind production cache fills to the original owner revision; after publication compare both grants and revision coherently and recheck the local token. Bound hits use the same check, rejecting ABA and equal counters with different grants after replacement. Final human credential admission and asynchronous scope revalidation must likewise require effective coverage of every admitted permission in the same typed revision/grant observation; revision equality alone is insufficient after restore. Preserve narrower OAuth/module ceilings without widening the snapshot. Detect with `rg -n 'static_actor_authority_covers_on|read_typed_grants_and_revision' crates/modules/rustok-rbac/src apps/server/src`. Raw spelling mismatches require one coherent typed grant/revision observation, using the canonical parser, never two independent reads. Two absent observations are not a revision: retry a nonempty revision-aware fill before publication when the subject has no revision. Category: authorization; dimensions: TOCTOU, ABA and cache coherence. Source regressions unrun. | [Owner](../../crates/modules/rustok-rbac/src/services/relation_permission_resolver.rs), [Adapter](../../apps/server/src/services/rbac_runtime.rs) |
| `P-RBAC-DURABLE-REQUEST-REVISION` | Initial admission compared static membership/role revisions but discarded them, allowing unchanged cached ceilings after raw-DML ABA. Retain the exact original owner revision, compare at asynchronous scope-aware service and GraphQL root admission, invalidate on drift or unavailable evidence and recheck the local epoch/deadline after the read. WS revalidation compares the revision. Category: authorization; dimensions: ABA, temporal authority, failure completeness. Source regressions unrun. | [Scope](../../apps/server/src/services/rbac_request_scope.rs), [Owner](../../crates/modules/rustok-rbac/src/role_grant_revision.rs) |
| `P-RBAC-CROSS-TASK-SNAPSHOT-EPOCH` | Task-local invalidation left other admitted requests unchanged after a cache epoch advance. Sample the existing tenant/actor epoch before authority reads, verify before publication, carry it into authenticated scopes and reject drift on later access. Reuse bounded stripes; collisions deny conservatively. Category: authorization; dimensions: concurrency, temporal admission and fail-closed fallback. Source regressions unrun. | [Host admission](../../apps/server/src/extractors/auth/mod.rs), [Scope](../../apps/server/src/services/rbac_request_scope.rs) |
| `P-RBAC-REQUEST-CREDENTIAL-DEADLINE` | Scope-aware permission, role and credential access checked only the task-local invalidation flag, so an expired credential could still authorize later operations. Use one guarded Auth UTC observation for the exclusive deadline and latch scope invalidation on expiry or clock failure; the matching fallback guard must consult the same state. Fallible scope lookups distinguish absence from invalidity; synchronous CurrentUser gates also validate deadline, epoch and matching ceiling. GraphQL executor markers require matching live task-local authority and bind immutable credential/permission evidence; nested query fields observe local invalidation without per-field SQL. Fresh protected nested reads use a host-composed live authority handle before and after IO; serialize owner-issued receipt fields without new reads. Async scope checks also observe live tenant/account/session or OAuth registration, consent and service grant ceiling; share the original registration predicate and latch failure. Category: authorization; dimensions: temporal bounds, fail-closed behavior. Source regression authored, unrun. | [Host scope](../../apps/server/src/services/rbac_request_scope.rs), [Clock](../../crates/modules/rustok-auth/src/application_clock.rs) |
| `P-RBAC-ROLE-IDENTITY-REVISION-SUCCESSOR` | Role identity changes could increment a caller-supplied NEW revision or leave a stale revision if a nested UPDATE was suppressed. Bind changes to OLD + 1, reject simultaneous explicit revision changes, verify the actual identity and persisted successor in the owner transaction, and reuse the SQLite exact-step command view. Preserve metadata-only and identity replays, fail on exhaustion. Category: authorization; dimensions: ABA, exact effect, atomicity. Source regressions unrun. | [Migration](../../crates/modules/rustok-rbac/src/m20261201_000242_verify_role_identity_revision_successor.rs), [ADR](../../DECISIONS/2026-11-27-rbac-role-grant-revision.md) |
| `P-RBAC-STATIC-RELATION-REVISION-SUCCESSOR` | Relation history could advance the global watermark while a suppressed or rewritten membership/grant revision UPDATE failed to preserve the exact local history. Compare each surviving owner's predecessor, returned and persisted successor (SQLite command view); preserve cascade absence, exact no-ops and distinct-owner transfer. PostgreSQL retains nonwaiting parent/table fences. Reject the entire relation statement on mismatch. Category: authorization; dimensions: ABA, atomicity and exact write evidence. Source regressions unrun. | [Migration](../../crates/modules/rustok-rbac/src/m20261201_000241_verify_static_relation_revision_successors.rs), [ADR](../../DECISIONS/2026-11-27-rbac-membership-revision.md) |
| `P-RBAC-ARTIFACT-DIRECT-GRANT-WATERMARK` | Raw artifact grant deletion bypassed the role fence and owner-only recovery reservation. Bind changes to the same watermark at the database boundary, defer PostgreSQL advancement to commit with NOWAIT, guard affected roles without waiting and remove the duplicate explicit reservation. Reject incomplete PostgreSQL watermark visibility and confirm the UPDATE affected the singleton; both SQLite grant trigger families require exactly one changed row. A suppressed write must abort the domain change rather than acknowledge a false watermark. Detect with `rg -n 'rbac_artifact_grant_generation|rbac_fence_artifact_grant_roles' crates/modules/rustok-rbac/src`. Category: authority; dimensions: atomicity and lock order. Source regressions authored, unrun. | [Migration](../../crates/modules/rustok-rbac/src/m20261127_000017_couple_artifact_grant_generation.rs) |
| `P-OUTBOX-CONSUMER-LIFECYCLE-FENCE` | Retirement could remove subscriptions it never drained and accept wrong-type receipts. Serialize registry writers, freeze event writes with a non-blocking later fence, match consumer and event type, and hold ACK authority through commit. Category: persistence; dimensions: concurrency and identity. Detect with `rg -n begin_registry_write crates/libs/rustok-outbox-storage/src/consumers.rs`. Source regressions unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/consumers.rs) |
| `P-OUTBOX-LATE-ACK-NOWAIT` | A late ACK could wait on a source row or the receipt unique key while holding domain locks; missing-event backfill skipped registration. Acquire `FOR UPDATE NOWAIT` on the source and `FOR SHARE NOWAIT` on the subscription, then insert the receipt; rollback and retry on contention. Require active registration even for absent-event backfill. Category: persistence; dimensions: lock order and identity. Detect with `rg -n 'lock_with_behavior|expected_event_type' crates/libs/rustok-outbox-storage/src/consumers.rs`. SQLite and PostgreSQL regression sources unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/consumers.rs) |
| `P-OUTBOX-CONSUMER-RECEIPT-DML-FENCE` | Mutable ACK/registry rows could release retention holds or erase deduplication; suppressed INSERT could falsely report registration or effect admission. Validate exact source and active registration; make ACK immutable until source retention, drain registry deletion, protect SQLite REPLACE, and distinguish exact prior receipt from fresh exact readback. Category: persistence; dimensions: identity, concurrency, side-effect completeness. Detect with `rg -n 'outbox_guard_consumer_receipt|new outbox consumer acknowledgement' crates/libs/rustok-outbox-storage/src`. SQL INSERT authority remains trusted. Source regressions unrun. | [Migration](../../crates/libs/rustok-outbox-storage/src/migration.rs), [Consumer](../../crates/libs/rustok-outbox-storage/src/consumers.rs), [ADR](../../DECISIONS/2026-11-18-outbox-consumer-retention-acknowledgements.md) |
| `P-OUTBOX-TRANSACTIONAL-CONSUMER-EFFECT` | Separate accepted and rejected owner receipts could both commit under concurrent intake; a late ACK alone does not prevent duplicate business effects. Lock the canonical source before selecting the terminal owner outcome, roll back partial acceptance before rejection, and expose exact receipt insertion as SQL-only effect admission in the same transaction. Category: persistence; dimensions: concurrency, idempotency and atomicity. Detect with `rg -n reserve_effect_in_transaction crates/libs/rustok-outbox-storage/src/consumers.rs`. Regression sources unrun. | [Intake](../../crates/modules/rustok-notifications/src/outbox_intake.rs), [Storage](../../crates/libs/rustok-outbox-storage/src/consumers.rs) |
| `P-OUTBOX-RETENTION-BOUNDARY-LIMIT` | Retention validated only nonzero batch size; direct receipt pruning bypassed the maximum interval. Validate `1..=MAX_RETENTION_BATCH_SIZE` and a positive bounded window at each public pruning boundary before SQL. Category: persistence; dimensions: bounds and resource safety. Detect with `rg -n MAX_RETENTION_BATCH_SIZE crates/libs/rustok-outbox-storage crates/modules/rustok-outbox`. Regression sources unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/idempotency.rs), [Retention](../../crates/modules/rustok-outbox/src/retention.rs) |
| `P-OUTBOX-RETENTION-POLICY-SETTLEMENT` | Synthetic singleton row UPDATEs fire triggers even for unchanged policy; destructive triggers may rewrite the policy under its own row lock. Reserve PostgreSQL ROW EXCLUSIVE then SELECT FOR UPDATE, or SQLite zero-row UPDATE; reserve receipt DELETE and clock relation modes before candidate locks and compare the full policy after deletion before commit. Detect with `rg -n 'lock_event_retention_policy|lock_receipt_retention_policy|policy changed during deletion' crates/modules/rustok-outbox crates/libs/rustok-outbox-storage`. Category: persistence; dimensions: authority, lock order and atomicity. SQLite fault-injection regression sources unrun. | [Retention](../../crates/modules/rustok-outbox/src/retention.rs), [Receipts](../../crates/libs/rustok-outbox-storage/src/idempotency.rs) |
| `P-OUTBOX-POLICY-RELATION-PREFLIGHT` | Claim admission could take row locks before reserving the eventual UPDATE relation mode; policy triggers and direct receipt DELETE could wait on late relation locks. Reserve the actual sys_events and clock modes with NOWAIT under policy admission and add schema-level preflights before raw policy changes and receipt deletion. The standalone receipt initializer also installs the PostgreSQL deletion preflight without requiring the Outbox execution-policy table. Preserve the raw claim MVCC fence. Detect with `rg -n 'outbox_guard_policy_relation_locks|lock_execution_policy' crates/libs/rustok-outbox-storage crates/modules/rustok-outbox`. Category: concurrency; dimensions: lock order and bounded admission. PostgreSQL source regressions unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/migration.rs), [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-OUTBOX-ATTEMPT-COMMIT-INVARIANT` | Immediate row triggers accept the intermediate parent transition before the attempt closes, so a standalone UPDATE may commit a terminal or unclaimed event with open evidence. Require a deferred PostgreSQL final-state check under READ COMMITTED and an exact runtime no-open-attempt check before commit on both backends; do not infer broker success. SQLite raw split settlement remains a limitation. Detect with `rg -n 'outbox_attempt_settlement_constraint|verify_no_open_attempt' crates/libs/rustok-outbox-storage crates/modules/rustok-outbox`. Category: persistence; dimensions: state transitions and atomicity. Regression sources unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/migration.rs), [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-OUTBOX-BROKER-ONLY-RECOVERY` | Recovery and current post-confirmation errors/timeouts charged an uncertain retry even when the standalone target had durably recorded its complete delivery obligation, potentially exhausting the final attempt. Only an explicit broker-only target may revalidate the route outside SQL, bounded by the remaining lease, then reacquire and compare the exact live claim, original attempt and time-bounded checkpoint before atomic confirmed settlement without another send. Failed revalidation preserves the open intent rather than charging a retry. Generic fanout must not infer whole-target success from primary acceptance. Detect with `rg -n 'BrokerOnlyRecoveryTransport|create_outbox_broker_recovery_integrity' crates/modules/rustok-outbox crates/libs/rustok-outbox-storage`. Category: persistence; dimensions: recovery, evidence and retry accounting. Regressions authored, unrun. | [Relay](../../crates/modules/rustok-outbox/src/relay.rs), [Storage](../../crates/libs/rustok-outbox-storage/src/migration.rs) |
| `P-OUTBOX-CHECKPOINT-OUTCOME-INTERVAL` | A valid checkpoint at admission can lose its only supporting interval when an open intent closes as not_started or finishes before confirmation. Require surviving non-cancelled interval coverage at closure and before reusing acceptance; allow older inherited confirmed/uncertain evidence. Do not repair unsupported history by guessing. Detect with `rg -n 'outbox_checkpoint_outcome_guard|settlement would invalidate primary confirmation' crates/libs/rustok-outbox-storage crates/modules/rustok-outbox`. Category: persistence; dimensions: temporal evidence and settlement. Regression sources unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/migration.rs), [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-OUTBOX-EXACT-ATTEMPT-ACCOUNTING` | Checking only the current pending status allows uncertain closure without a retry charge or not_started closure after a charge. Capture the expected outcome from the actual parent transition and exact attempt UUID; require the immutable record at closure and a deferred composite FK at commit (including SQLite with FK enforcement). Preserve historical closed attempts without fabricated accounting. Detect with `rg -n 'outbox_attempt_settlements|outbox_attempt_accounting_guard' crates/libs/rustok-outbox-storage crates/modules/rustok-outbox`. Category: persistence; dimensions: atomicity and accounting. Regression sources unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/migration.rs), [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-OUTBOX-PRE-TRANSITION-INTENT-WITNESS` | Loading the expected open attempt after parent mutation can bless a cross-trigger rewrite. Capture the full intent or its absence under source ownership before the first write; compare it before closure, and preserve live intent across topology/confirmation writes. Preserve existing primary attribution on intent admission. Detect with `rg -n 'capture_settlement_attempt|verify_attempt_snapshot' crates/modules/rustok-outbox/src/relay.rs`. Category: persistence; dimensions: atomicity, provenance and side-effect completeness. SQLite source regressions unrun. | [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-OUTBOX-DURABLE-RETRY-DEADLINE` | Replica configuration validation alone does not constrain direct SQL retry scheduling or new attempts. Require the persisted budget and capped equal-jitter window at the scheduling statement, forbid premature claims, and resolve older open evidence before quarantining an exhausted pending event. Read back the database-generated deadline against the chosen delay. Existing deadlines survive reconfiguration. Detect with `rg -n 'outbox_retry_deadline_guard|outbox_retry_intent_budget_guard|schedule_retry_locked' crates/libs/rustok-outbox-storage crates/modules/rustok-outbox`. Category: persistence; dimensions: retry policy, temporal authority and admission. Regression sources unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/migration.rs), [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-OUTBOX-EXACT-PRIMARY-ATTEMPT` | Temporal interval overlap is not an exact broker receipt identity. Capture the current attempt UUID atomically with confirmation, protect its lifetime and require non-inferred identity for reclaimed-token fast recovery. Backfill only unique historical matches explicitly marked inferred; refuse ambiguity. Detect with `rg -n 'outbox_primary_attempts|verify_primary_attempt_identity' crates/libs/rustok-outbox-storage crates/modules/rustok-outbox`. Category: persistence; dimensions: provenance, settlement and recovery. Regression sources unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/migration.rs), [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-OUTBOX-DELIVERY-TEMPORAL-EVIDENCE` | Structural attempt/checkpoint guards did not reject future timestamps or backdated confirmation after lease expiry. Validate actual SQL time against the durable floor and live claim TTL at evidence admission, bound timestamp ranges and require a recorded attempt interval before trusting saved primary confirmation. Old intent closure must remain possible after expiry. Detect with `rg -n 'outbox_guard_delivery_time|outbox_checkpoint_time_update_guard|outside recorded attempt history' crates/libs/rustok-outbox-storage crates/modules/rustok-outbox`. Category: persistence; dimensions: temporal authority, fencing and evidence. Regression sources unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/migration.rs), [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-OUTBOX-UNFENCED-TRANSPORT-ACK` | Generic ACK could clear a relay claim without ownership. Require both claim columns NULL for unfenced transitions; preserve idempotent dispatched replay. Category: concurrency; dimensions: state transition and authority. Detect with `rg -n 'async fn acknowledge' crates/libs/rustok-outbox-storage/src/transport.rs`. Source regression unrun. | [Transport](../../crates/libs/rustok-outbox-storage/src/transport.rs) |
| `P-RBAC-ARTIFACT-CATALOG-LOCK-ORDER` | Release permission admission visited unique keys in caller order and catalog FK checks could wait on an earlier installation/definition. Sort permission and normalized locale keys; order projection reads and guard late FK parent rows and relation locks with NOWAIT. Detect with `rg -n 'release_definition_insert_sql|rbac_fence_artifact_catalog_parent' crates/modules/rustok-rbac/src`. Category: concurrency; dimensions: lock order and parent integrity. PostgreSQL regression authored, unrun. | [Catalog](../../crates/modules/rustok-rbac/src/artifact_permission_catalog.rs), [Migration](../../crates/modules/rustok-rbac/src/m20261127_000016_fence_artifact_catalog_parents.rs) |
| `P-OUTBOX-RETENTION-CONSUMER-HOLD` | Optional DLQ pruning ignored durable consumer holds, and the delivered-event DELETE snapshot could miss a concurrent uncommitted registration. Apply the same acknowledgement predicate in every event scan and DELETE; serialize PostgreSQL registry writes with the final DELETE using a SHARE table lock and fresh READ COMMITTED snapshot. Category: persistence; dimensions: side-effect completeness, data retention and concurrency. Detect with `rg -n required_consumers_acknowledged_predicate crates/modules/rustok-outbox/src/retention.rs`. Source regression unrun. | [Retention](../../crates/modules/rustok-outbox/src/retention.rs), [ADR](../../DECISIONS/2026-11-18-outbox-consumer-retention-acknowledgements.md) |
| `P-OUTBOX-DISPATCH-LEASE-ADMISSION` | A batch claim can expire while rows wait for dispatch slots. Refresh the pending claim with its exact token and timestamp before publication and check the remaining timeout budget. Category: concurrency; dimensions: temporal admission and side-effect ordering. Detect with `rg -n refresh_claim crates/modules/rustok-outbox/src/relay.rs`. Source regressions unrun. | [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-OUTBOX-LAST-EFFECT-ADMISSION` | Transport setup may await after relay admission, and fanout may enter a later local leg under expired authority. Carry a task-scoped event fence and shared deadline; recheck exact source, live SQL lease and open intent at target entry, direct broker send and local dispatch boundaries. Close proven pre-target refusals as not_started; later failures remain uncertain. Never hold SQL locks across effect I/O. Not broker-native fencing. Category: concurrency; dimensions: temporal admission and remote effect uncertainty. Source regressions unrun. | [Relay](../../crates/modules/rustok-outbox/src/relay.rs), [Core](../../crates/libs/rustok-core/src/events/transport.rs), [Connector](../../crates/modules/rustok-iggy-connector/src/lib.rs) |
| `P-OUTBOX-OBSERVED-BROKER-INCARNATION` | Configuration-only route keys and implicit producer topic creation can reuse a checkpoint against a recreated topic. Bind the canonical route to observed topic and partition incarnations, require configured partition count, disable provisioning in ordinary sends, and revalidate before send and checkpoint skip. Reconcile incompatible persisted route bindings offline; observed metadata is not deduplication-history or cryptographic cluster evidence. Category: persistence; dimensions: routing identity and remote effect uncertainty. Source regressions unrun. | [Connector](../../crates/modules/rustok-iggy-connector/src/lib.rs), [Transport](../../crates/modules/rustok-iggy/src/transport.rs) |
| `P-OUTBOX-STABLE-PARTITION-ROUTING` | A standard-library DefaultHasher and duplicated partition math make wire routing dependent on Rust implementation details. Use one connector-owned, explicit SipHash-1-3 byte contract with fixed keys and UTF-8 framing, checked nonzero partition count, golden vectors and canonical route binding. Preserve separate numeric UUID DLQ routing and reconcile incompatible persisted routes before delivery. Source regressions unrun. | [Connector](../../crates/modules/rustok-iggy-connector/src/lib.rs), [Transport](../../crates/modules/rustok-iggy/src/transport.rs) |
| `P-OUTBOX-ROW-ENVELOPE-IDENTITY` | Type and schema validation alone misses a conflicting event ID or populated tenant projection. Compare both against the decoded envelope before publication or replay. Category: event integrity; dimensions: identity and tenant provenance. Detect with `rg -n matches_envelope_identity crates/libs/rustok-outbox-storage crates/modules/rustok-outbox`. Source regressions unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/entity.rs), [Relay](../../crates/modules/rustok-outbox/src/relay.rs) |
| `P-OUTBOX-PERMANENT-EVENT-IDENTITY` | Source retention released the only event UUID key, permitting resurrection and stale ACK aliasing. Reserve the normalized UUID in the source INSERT transaction, preserve it independently of payload retention, and reject every post-prune publication without inventing exact-replay evidence. Guard reservation DML and source deletion; previously pruned IDs and restored snapshots remain outside coverage. Category: persistence; dimensions: identity, retention and replay. SQLite/PostgreSQL regression sources unrun. | [Storage](../../crates/libs/rustok-outbox-storage/src/migration.rs), [ADR](../../DECISIONS/2026-03-11-queue-runtime-source-of-truth-outbox.md) |
| `P-MODULE-SECURITY-EPOCH-RESET` | The durable security singleton allowed direct SQL reset or replacement despite canonical successor-only writes, permitting a stale epoch to become current again. Validate the existing row under writer admission; reject insert, delete, truncate and non-successor updates, allowing exact unchanged rows for SQLite reservation. PostgreSQL reserves the eventual epoch relation mode with NOWAIT before row admission (ROW EXCLUSIVE for advancing writers, ROW SHARE for readers), avoiding a late table lock upgrade; ordinary row serialization remains. Detect with `rg -n 'module_security_epoch' crates/modules/rustok-modules/src`. Category: authority; dimensions: monotonic continuity and concurrency. Source regressions authored, unrun. | [Owner migration](../../crates/modules/rustok-modules/src/migrations/m20261127_000102_security_epoch_integrity.rs) |
| `P-RBAC-MODULE-WILDCARD-CLOSURE` | Exact-key availability let undeclared messages:manage survive disabling Messenger and cover dormant concrete actions. Inherit owner availability for undeclared actions on the exact resource; mark a manage wildcard dormant if any declared action has a disabled owner. Preserve explicit enabled concrete grants and persisted role rows. Do not treat nested resource prefixes as authority. Detect with `rg -n 'module_slug_for|partition_active' crates/modules/rustok-rbac/src/services/module_availability.rs`. Category: authorization; dimensions: wildcard implication, module policy and fail-closed admission. Regression sources unrun. | [Owner](../../crates/modules/rustok-rbac/src/services/module_availability.rs), [ADR](../../DECISIONS/2026-02-26-rbac-relation-source-of-truth-cutover.md) |
| `P-RBAC-ABSENT-OWNER-IS-NOT-CORE` | A reduced native composition filtered only declarations in the linked registry, so persisted optional-domain grants became core when their owner was absent. An orchestration consumer (Content) also made Blog/Forum wildcards appear active without either domain. Complete composed ownership in the RBAC owner against the legacy typed vocabulary, preserve registered generic resource declarations and reserve Blog/Forum domain authority; never infer a new grant from missing ownership. Keep role rows unchanged. Adapter: `PermissionAvailability::complete_composed_ownership(ownership)`. Detect with `rg -n 'complete_composed_ownership|build_permission_ownership' crates/modules/rustok-rbac/src apps/server/src`. Category: authorization; dimensions: absence, ownership and policy closure. Reduced PostgreSQL/Chromium active-projection regression passed. | [Owner](../../crates/modules/rustok-rbac/src/services/module_availability.rs), [Adapter](../../apps/server/src/services/rbac_module_availability.rs), [ADR](../../DECISIONS/2026-02-26-rbac-relation-source-of-truth-cutover.md) |
| `P-RBAC-LOCALIZED-COPY-CAS` | GraphQL role updates independently upserted localized copy, treated an existing NULL description as absence and unconditionally incremented revision. Share owner copy insert/CAS and exact readback primitives, distinguish omitted patch from explicit NULL, keep exact replay revision stable, reject exhausted or conflicting changed writes and roll back the role transaction. Detect with `rg -n 'sync_builtin_role_copy_on|verify_copy_on' crates/modules/rustok-rbac/src`. Category: persistence; dimensions: revision, partial update, atomicity. Source regressions unrun. | [Owner](../../crates/modules/rustok-rbac/src/presentation.rs), [GraphQL](../../crates/modules/rustok-rbac/src/graphql/mutation.rs) |
| `P-RBAC-STATIC-PARENT-REPLACE-AND-ROLE-DELETE` | Raw SQLite REPLACE could delete a role or permission with a different UUID on a natural-key conflict, and direct role DELETE could remove an assigned role or the break-glass role outside the GraphQL owner. Guard role/permission natural-key INSERT before REPLACE resolution, reject role UPDATE OR REPLACE collisions, require role deletion to be unassigned, protect `super_admin` deletion and identity, and freeze system-role identity. Keep the PostgreSQL role lifecycle trigger after the existing parent-cascade fence; keep exact same-ID protection in permanent witnesses. Detect with `rg -n 'rbac_(role|permission)_natural_identity|role_lifecycle_guard' crates/modules/rustok-rbac/src`. Category: persistence and authorization; dimensions: identity, cascade integrity and direct-DML effect completeness. SQLite and opt-in PostgreSQL regression sources unrun. | [Migration](../../crates/modules/rustok-rbac/src/m20261201_000243_guard_static_parent_identity.rs), [ADR](../../DECISIONS/2026-11-27-rbac-role-grant-revision.md) |
| `P-RBAC-ROLE-DEFINITION-GRANT-READBACK` | Role creation ignored a suppressed insert when the grant set was empty; successful grant DML counts could conceal a missing or rewritten effect. Require one role insert and compare the exact persisted tenant-scoped role definition and typed grant set, without deduplicating links, before commit (including explicit no-op replacements). Roll back metadata, grants and generation together on mismatch. Detect with `rg -n 'verify_role_definition_in_tx|verify_role_grants_in_tx' crates/modules/rustok-rbac/src/graphql/mutation.rs`. Category: persistence and authorization; dimensions: identity, atomicity and effect completeness. SQLite regression sources unrun. | [Owner](../../crates/modules/rustok-rbac/src/graphql/mutation.rs), [Tests](../../crates/modules/rustok-rbac/tests/role_crud_invariants.rs) |
| `P-RBAC-STALE-ROLE-SLUG` | GraphQL role update/delete checked break-glass protection against the unlocked slug but later locked only the UUID; a concurrent SQL rename could change the protected identity. Revalidate tenant, UUID and requested slug in the locked row query and reject drift before any effect. Category: authorization; dimensions: identity and TOCTOU. GraphQL SQLite regression authored, unrun. | [Owner](../../crates/modules/rustok-rbac/src/graphql/mutation.rs) |
| `P-RBAC-STATIC-GRANT-PROJECTION-DRIFT` | Runtime accepted typed permission aliases while role overview, catalog and dormant retention compared raw database strings. Decode the stored resource/action pair with the owner reader before projecting or comparing grant identity; deduplicate canonical keys, prefer canonical catalog metadata and reject malformed static rows. Detect with `rg -n 'decode_permission|current_grants' crates/modules/rustok-rbac/src`. Category: authorization projection; dimensions: identity, normalization and side-effect completeness. Regression sources authored, unrun. | [Owner reader](../../crates/modules/rustok-rbac/src/services/relation_permission_resolver.rs), [Control plane](../../crates/modules/rustok-rbac/src/control_plane.rs) |
| `P-RBAC-PUBLISHED-VOCABULARY-DRIFT` | A manually enumerated GraphQL catalog diverged from named permission constants, and a generic selection catalog was derived from bootstrap role grants rather than the static vocabulary. Generate `Permission::CATALOG` from the existing typed declarations, consume it in both projections, and keep persisted grants and parsing semantics separate. Detect with `rg -n 'Permission::CATALOG|platform_permission_catalog' crates/libs/rustok-api crates/modules/rustok-rbac`. Category: authorization metadata; dimensions: source-of-truth and projection completeness. Regression sources authored, unrun. | [Vocabulary](../../crates/libs/rustok-api/src/permissions.rs), [Catalog](../../crates/modules/rustok-rbac/src/catalog.rs) |
| `P-RBAC-ROLE-LABEL-NAVIGATION` | Admin navigation used inferred role labels instead of the admitted RBAC read policy, hid custom-role operators, and exposed stale labels after permission changes. Consume the owner read admission hint for Next.js and typed effective snapshot for native navigation; keep actual operation admission server-owned, bind BFF observations and commands to expected session lineage, and reject stale/failed observations. The same issue hid generated Next settings links from operators by role even though both settings adapters check `modules:manage`. The generated links now follow module availability in both clients. Detect role-only gates with `rg -n 'access:.*role' xtask/src/scaffold/next_admin apps/next-admin/packages`. Category: authorization UX; dimensions: authority, identity and cross-client parity. | [Owner](../../crates/modules/rustok-rbac/src/graphql/query.rs), [Next host](../../apps/next-admin/src/shared/lib/rbac-read-access.tsx), [Scaffold](../../xtask/src/scaffold/next_admin/register.ts.in) |
| `P-RBAC-STANDALONE-ROLE-LOCK-ORDER` | Standalone built-in and slug replacement acquired continuity and destination roles in different orders; bootstrap could touch shared permission vocabulary before fencing its role. Reuse the existing UUID-ordered role union after the user fence; explicitly fence the exact system role before reconciliation or linking, with NOWAIT for late contention. Detect `rg -n 'lock_existing_target_role_set_on\\|lock_assignment_role' crates/modules/rustok-rbac/src`. Category: concurrency; dimensions: lock order, parent authority. Regression authored, unrun. | [Owner](../../crates/modules/rustok-rbac/src/role_mutation.rs), [Bootstrap](../../crates/modules/rustok-rbac/src/bootstrap.rs) |
| `P-RBAC-CONTINUITY-SNAPSHOT-WRITE-FENCE` | A SELECT FOR UPDATE continuity lock serialized callers but did not invalidate an older PostgreSQL REPEATABLE READ snapshot of active administrators. Reserve the existing canonical role with an exact no-op UPDATE before counting, retain the write through the effect and retry the entire transaction on serialization failure. Reserve the UUID-ordered target role union before hierarchy reads. Category: authorization; dimensions: concurrency and state integrity. Detect with `rg -n count_remaining_active_super_admins_on crates/modules/rustok-rbac/src/role_mutation.rs`. PostgreSQL regression authored, unrun. | [Role owner](../../crates/modules/rustok-rbac/src/role_mutation.rs), [ADR](../../DECISIONS/2026-11-27-rbac-role-grant-revision.md) |
| `P-RBAC-PURGE-RECEIPT-AUTHORITY` | Structured artifact purge checked raw persisted grants after lifecycle locks, and terminal receipt replay bypassed the authorizer. Prepare the shared host credential authority before opening the owner transaction; acquire actor/module/role fences before receipt or activation locks, authorize exact owner facts for new effects, and validate the deadline and scope before every commit. Replay bypasses mutable target eligibility, not current authorization. Settings recovery had the same gap across creation, purge, restore, retention, rewrap, bind and collection: use one exact typed command to lock actor and independent operation policy on every owner transaction and recheck both before commit. Release locks for KMS, then reauthorize exact recovery/source facts and the same proposed retention under fresh fences. Detect `rg -n 'lock_purge_authority_on\\|ensure_purge_authority_on\\|begin_authorized\\|commit_authorized' crates/modules/rustok-modules/src/data apps/server/src/services/artifact_purge_recovery_host.rs`. Category: authorization; dimensions: ordering, replay, atomicity. Source regressions authored, unrun. | [Owner](../../crates/modules/rustok-modules/src/data/purge.rs), [Host](../../apps/server/src/services/artifact_purge_recovery_host.rs) |
| `P-RBAC-DISJOINT-MANAGEMENT-CEILING` | Checking a management OR gate separately against admitted and live grants accepted disjoint alternatives after a role change. Intersect effective grants using the canonical manage wildcard, recheck the valid request scope after lock waits and evaluate the gate on that intersection. The owner independently narrows adapter authority to its request ceiling. Detect `rg -n 'lock_rbac_control_plane\\|restrict_to' apps/server/src/services/auth_admin_mutation_provider.rs crates/modules/rustok-rbac/src/graphql`. Category: authorization; dimensions: temporal authority and branch completeness. Source regressions authored, unrun. | [Host](../../apps/server/src/services/auth_admin_mutation_provider.rs), [Owner](../../crates/modules/rustok-rbac/src/graphql/runtime.rs) |
| `P-RBAC-MIXED-RELATION-SNAPSHOT` | Reading membership IDs, tenant roles and grants in separate READ COMMITTED statements could combine a revoked membership with a subsequently added grant. Join the exact tenant/user membership and permission graph in one owner SQL statement; require a coherent store read, not a split loader. Detect `rg -n 'load_user_role_ids\\|load_tenant_role_ids\\|load_permissions_for_roles' crates/modules/rustok-rbac apps/server/src`. Category: authorization; dimensions: snapshot integrity and concurrency. Source regressions authored, unrun; cache freshness and commit-time fencing remain separate. | [Owner resolver](../../crates/modules/rustok-rbac/src/services/relation_permission_resolver.rs) |
| `P-AUTH-INVITE-REVOKE-STALE-AUTHORITY` | Revocation trusted only request-bound users:manage, including terminal retries. Lock the active revoker before the invite, then module policy and ordered actor roles; independently require current effective users:manage without requiring the original issuer or destination role. Keep acceptance/revocation on one ledger fence and publish the event transactionally. Detect with `rg -n 'revoke_user_invite|lock_actor_role_grants_on' apps/server/src crates/modules/rustok-rbac/src`. Category: authority and recovery concurrency. Source regression unrun. | [Admin provider](../../apps/server/src/services/auth_admin_mutation_provider/user_admin.rs), [RBAC fence](../../crates/modules/rustok-rbac/src/role_grant_revision.rs) |
| `P-AUTH-ADMIN-ACCOUNT-REGISTRATION-EVENT` | Administrative provisioning and first-run SuperAdmin bootstrap committed new accounts without publishing the canonical `UserAccountRegistered` event, unlike self-registration and invite acceptance. Publish the event through the transactional outbox before commit and assert exactly one tenant-scoped outbox record for both production creation paths. Detect with `rg -n 'UserAccountRegistered|create_user_runtime|async fn create_user' apps/server/src/services/auth_admin_mutation_provider/user_admin.rs apps/server/src/services/auth_lifecycle.rs apps/server/src/services/auth_invite.rs apps/server/src/initializers/superadmin.rs`. Category: lifecycle events; dimensions: event completeness and transaction atomicity. Source regressions authored, unrun. | [Admin user provider](../../apps/server/src/services/auth_admin_mutation_provider/user_admin.rs), [SuperAdmin bootstrap](../../apps/server/src/initializers/superadmin.rs), [Self-registration](../../apps/server/src/services/auth_lifecycle.rs), [Invite acceptance](../../apps/server/src/services/auth_invite.rs) |
| `P-AUTH-EMAIL-LIFECYCLE-DISPATCH-COMPLETENESS` | Invitation acceptance and public registration dispatched verification, but administrative creation and email replacement omitted the corresponding post-commit effects. Dispatch verification for every newly created unverified account after commit; on admin email change, reset verification, challenge the new mailbox and notify the previous mailbox only when it was verified. Never send before commit or treat dispatch as proof of verification. Detect with `rg -n 'spawn_email_verification|spawn_email_change_notification_send' apps/server/src/services/auth_admin_mutation_provider/user_admin.rs apps/server/src/services/auth_lifecycle.rs apps/server/src/services/auth_invite.rs`. Category: email lifecycle; dimensions: side-effect completeness and commit ordering. Regression sources authored, unrun. | [Admin user provider](../../apps/server/src/services/auth_admin_mutation_provider/user_admin.rs), [Email owner](../../apps/server/src/services/email.rs), [Invite acceptance](../../apps/server/src/services/auth_invite.rs) |
| `P-AUTH-SHARED-TENANT-ADMISSION-FENCE` | Bootstrap identity persistence had its own active-tenant lock while lifecycle, invite and admin writes used a separate auth fence. Keep one auth-owner `lock_active_auth_tenant` implementation and require every bootstrap/identity writer to reuse it after preflight and before persisted writes. Detect with `rg -n 'lock_active_auth_tenant|lock_active_tenant_on' crates/modules/rustok-auth/src apps/server/src/services`. Category: tenant admission; dimensions: source-of-truth and concurrency. Regression sources authored, unrun. | [Auth fence](../../crates/modules/rustok-auth/src/tenant_admission.rs), [Bootstrap writer](../../crates/modules/rustok-auth/src/bootstrap.rs), [Server lifecycle](../../apps/server/src/services/auth_lifecycle.rs) |
| `P-AUTH-ADMIN-CUSTOM-BASELINE-LOCK` | Admin custom provisioning created a temporary Customer and validated delegation after user insertion using only request authority. For a new account validate both request and persisted active-actor grants under actor/module/ordered role fences, then directly assign the locked final role using shared account creation. Preserve existing-user continuity checks separately. Detect with `rg -n 'create_user_with_custom_role_in_tx|validate_custom_role_grant_on' apps/server/src/services/auth_admin_mutation_provider`. Category: authority and concurrency; dimensions: admission and state transitions. Source regression authored, unrun. | [Admin user provider](../../apps/server/src/services/auth_admin_mutation_provider/user_admin.rs) |
| `P-AUTH-INVITE-CUSTOM-BASELINE-LOCK` | Custom-role acceptance first assigned Customer and then replaced it, introducing an unrelated role lock/bootstrap and artificial membership history. Reuse canonical validated user insertion and the RBAC persisted-role writer to assign only the already-authorized locked target within the receipt transaction. Detect with `rg -n 'create_user_with_custom_role_in_tx|replace_persisted_user_role_by_slug_on' apps/server/src/services`. Category: recovery concurrency; dimensions: lock footprint and state transitions. Source regression authored, unrun. | [Account creation](../../apps/server/src/services/auth_lifecycle.rs), [Invite acceptance](../../apps/server/src/services/auth_invite.rs) |
| `P-RBAC-ARTIFACT-PARENT-DELETE-RESTRICT` | Role deletion cleared grants and their operation receipts before the database could enforce RESTRICT; the PostgreSQL cascade fence referenced retired grant columns. Check live grant and receipt dependencies under the exact tenant-role lock before static cleanup, do not delete dependencies from the role command, and order database grant fences by canonical artifact permission ID. Detect with `rg -n 'DELETE FROM rbac_artifact_role_permission\|ORDER BY .*installation_id.*FOR UPDATE NOWAIT' crates/modules/rustok-rbac/src`. Category: persistence and authorization; dimensions: owner boundaries and side-effect completeness. | [Role owner](../../crates/modules/rustok-rbac/src/graphql/mutation.rs), [Cascade fence](../../crates/modules/rustok-rbac/src/m20261203_000006_fence_rbac_tenant_parent_cascades.rs) |
| `P-RBAC-STATIC-PARENT-CASCADE-NOWAIT` | A static parent DELETE could wait on membership/grant rows before their revision trigger. Fence surviving revision owners and exact relation children NOWAIT before the native cascade, fail closed on partial visibility and keep deferred watermark coupling. Category: concurrency; dimensions: lock order and atomicity. Source regression unrun. | [Migration](../../crates/modules/rustok-rbac/src/m20261128_000004_fence_rbac_static_parent_cascades.rs) |
| `P-RBAC-REVISION-TABLE-UPGRADE` | A BEFORE relation guard reserved ROW SHARE NOWAIT but its AFTER revision UPDATE implicitly upgraded to ROW EXCLUSIVE and could wait on a SHARE holder while owning the child row. Reserve the strongest downstream table mode NOWAIT on the revision owner; keep read-only FK parent modes weaker and retry the whole transaction on 55P03. Detect with `rg -n 'rbac_fence_(membership|grant)_parents|ROW EXCLUSIVE MODE NOWAIT' crates/modules/rustok-rbac/src`. Category: concurrency; dimensions: lock order and atomicity. PostgreSQL source regression unrun. | [Migration](../../crates/modules/rustok-rbac/src/m20261201_000216_fence_static_revision_write_modes.rs) |
| `P-REGISTRY-WITNESS-EFFECT` | A release trigger could commit a state change even when its required fence or revision write was suppressed. Check the actual INSERT/UPDATE effect, exact returned successor on PostgreSQL, row count/existence on SQLite, and complete owner visibility before accepting the mutation. Do not repair missing continuity by reseeding. Category: authority continuity; dimensions: atomicity, fail-closed storage. Source regressions unrun. | [Migration](../../crates/modules/rustok-modules/src/migrations/m20261201_000218_require_registry_witness_effect.rs) |
| `P-AUTH-PARENT-CASCADE-NOWAIT` | Child-to-parent fences alone cannot prevent the FK executor waiting on a child tuple during parent DELETE. Reserve Auth-child relation write modes and exact child rows with NOWAIT in the parent BEFORE DELETE guard; keep native FK actions and fail closed on incomplete RLS visibility. Category: concurrency; dimensions: lock order and atomicity. Source regression unrun. | [Migration](../../crates/modules/rustok-auth/src/migrations/m20261128_000003_fence_auth_parent_cascades.rs) |
| `P-AUTH-RETENTION-CASCADE-FENCE` | A NOWAIT parent deletion could still wait on an implicit FK cascade to a locked history row. Pin exact expired parent IDs, use a fresh READ COMMITTED snapshot to prelock their children with NOWAIT, reserve both relation write modes and delete only pinned parents. Category: concurrency; dimensions: lock order and atomicity. Detect with `rg -n delete_expired_sessions crates/modules/rustok-auth/src/retention.rs`. PostgreSQL source regression unrun. | [Owner](../../crates/modules/rustok-auth/src/retention.rs) |
| `P-AUTH-INVITE-TERMINAL-AUTHORITY` | Deleting receipt or rewriting the issuance binding could resurrect signed invitations. Preserve permanent issued/consumed digest claims, immutable issuance and receipt facts, first revocation, and reject SQLite replacement and PostgreSQL truncate. Retain metadata until its horizon and prune ledger before receipt. Category: authority; dimensions: replay, identity and persistence. Detect with `rg -n auth_invite_digest_witnesses crates/modules/rustok-auth/src`. Source regressions unrun. | [Migration](../../crates/modules/rustok-auth/src/migrations/m20261128_000002_preserve_invite_terminal_authority.rs) |
| `P-AUTH-INVITE-RECEIPT-UNIQUE-FENCE` | A receipt unique-key insert could wait under issuer, ledger and role locks. Reserve ROW EXCLUSIVE NOWAIT and a global digest advisory gate; fence both unique keys in ordinary SQL DML, prohibit identity changes and retry only after rollback. Reserve retention relation modes before row probes. Category: concurrency; dimensions: lock order and identity. Detect with `rg -n fence_invite_receipt apps/server/src`. Source regressions unrun. | [Host](../../apps/server/src/services/auth_invite.rs), [Migration](../../crates/modules/rustok-auth/src/migrations/m20261128_000001_fence_invite_consumption_keys.rs) |
| `P-AUTH-INVITE-ISSUER-FK-LOCK-ORDER` | Acceptance locked the invite then its issuer, opposite to deleting the issuer and the invite FK SET NULL update. Read an unlocked locator outside the transaction, acquire issuer then exact invite, and revalidate digest, issuer identity/epoch and revocation; never follow a changed issuer while holding the invite. Reject committed receipts before policy locks, retaining the unique insert. Detect with `rg -n 'lock_invite_for_acceptance|lock_invite_for_mutation' apps/server/src`. Category: recovery concurrency; dimensions: lock ordering and stale authority. Source regressions authored, unrun. | [Invite lifecycle](../../apps/server/src/services/auth_invite.rs) |
| `P-AUTH-RECOVERY-EMAIL-STATE-DRIFT` | Recovery email dispatch checked expiry/signature but not the current account or exact pending challenge. Reuse `matches_recovery_identity` and the email-change confirmation predicate, check reset MAC and skip verified mailboxes; query pending challenge and owner together by exact tenant/user/recipient/digest. Never hold business locks through SMTP; confirmation remains authoritative. Detect with `rg -n 'matches_recovery_identity|pending_email_change_window' apps/server/src`. Category: recovery lifecycle; dimensions: identity, state and concurrency. Source regressions authored, unrun. | [Email dispatch](../../apps/server/src/services/email.rs), [Email change](../../apps/server/src/services/auth_email_change.rs) |
| `P-AUTH-RECOVERY-EMAIL-DISPATCH-DEADLINE` | Background recovery email tasks carried only credential text and discarded the committed email-change expiry, allowing delayed tasks to invoke the sender with an expired credential. Admit application time after account/challenge reads at dispatch, revalidate JWTs against the current keyring after the final durable observation, carry the committed opaque challenge deadline, and reject `observed_at >= expires_at` or clock failure before sender invocation. Count rejected dispatch as skipped; do not gate security notifications without credentials. Detect with `rg -n 'recovery_email_admitted|spawn_email_change_confirmation_send' apps/server/src/services`. Category: recovery lifecycle; dimensions: temporal admission and outcome semantics. Source regressions authored, unrun. | [Email dispatch](../../apps/server/src/services/email.rs), [Email change](../../apps/server/src/services/auth_email_change.rs) |
| `P-AUTH-DIRECT-JWT-ISSUANCE-NONCE` | Direct access JWTs with the same session, key and second-resolution `iat`/`exp` could repeat the bearer after refresh; a client that correctly rejects an unchanged bearer then treated renewal as unconfirmed. Issue a fresh non-nil direct-only nonce on every signing, including proof-bound recovery; keep OAuth `jti` bound to its durable registration and do not use it for direct sessions. Detect with `rg -n 'direct_nonce|direct_access_issuances_differ' crates/modules/rustok-auth/src/jwt.rs`. Category: credential lifecycle; dimensions: identity and retry safety. Source regressions authored, unrun. | [JWT owner](../../crates/modules/rustok-auth/src/jwt.rs), [Claims ADR](../../DECISIONS/2026-11-25-jwt-canonical-claims.md), [Mobile refresh guard](../../rustok_mobile/packages/app_graphql/lib/src/auth_session_manager.dart) |
| `P-AUTH-SPECIAL-JWT-ISSUANCE-TIME` | Reset, verification and invite JWT issuance bypassed the live credential clock for claim construction and returned a signed token without checking its own expiry after signing. Use `config.credential_now()` at issuance and the common `encode_live_token` helper for all issuers; reject `observed_at < issued_at` or `observed_at.timestamp() >= expiration.timestamp()` using the signed NumericDate precision. Detect with `rg -n 'encode_live_token|credential_now|token_expiration' crates/modules/rustok-auth/src/jwt.rs`. Category: credential lifecycle; dimensions: time bounds and admission. Regression authored, unrun. | [JWT owner](../../crates/modules/rustok-auth/src/jwt.rs) |
| `P-AUTH-VERIFICATION-SIGNING-ENUMERATION` | Public verification requests propagated a token signing failure only for an existing unverified account, while an absent or verified account received the generic success response. Handle account-dependent preparation failures internally with a fixed diagnostic and preserve the generic public result; keep database and timing-mask errors visible. Detect `rg -n 'prepare_verification_token|encode_email_verification_token' apps/server/src/controllers/auth.rs`. Category: recovery privacy; dimensions: branch completeness and failure semantics. Regression authored, unrun. | [Auth controller](../../apps/server/src/controllers/auth.rs) |
| `P-AUTH-SESSION-LIFETIME-PREFLIGHT` | New direct sessions calculated cookie Max-Age from the configured TTL before asynchronous persistence, role resolution and event publication; rotation used its proposed rather than persisted deadline. Preserve the earliest durable sliding/absolute deadline through preparation, check whole remaining seconds immediately before commit and publication, and reject zero lifetime instead of returning a dead credential. Publish absolute cookie Expires on issuance, and relay it unchanged through Next Admin so network transit cannot restart the lifetime. Detect `rg -n 'refresh_expires_at|remaining_refresh_lifetime|PreparedSessionTokens' apps/server/src/services/auth_lifecycle.rs`. Category: session lifecycle; dimensions: time and failure semantics. Regressions authored, unrun. | [Auth lifecycle](../../apps/server/src/services/auth_lifecycle.rs) |
| `P-OAUTH-SIGNED-EXPIRY-DRIFT` | OAuth registration computed expiry separately from JWT signing, retaining fractional seconds lost in NumericDate and allowing signing delay to shift the signed family cap. Return the exact signed whole-second expiry and precise issuance sample from the owner signer; apply the absolute cap before signing, persist that expiry, and calculate remaining response lifetime after asynchronous telemetry. Reject future prepared creation times. Detect with `rg -n 'issue_oauth_access_token|prepared_access_lifetime' crates/modules/rustok-auth/src apps/server/src`. Category: authentication; dimensions: temporal bounds and projection consistency. Regressions authored, unrun. | [Signer](../../crates/modules/rustok-auth/src/jwt.rs), [Exchange](../../apps/server/src/services/oauth_token_service.rs) |
| `P-OAUTH-CONFIRMATION-DEADLINE-LOSS` | Browser confirmation verified a short-lived MAC but discarded its authenticated expiry before the app/user/session lock wait. Carry the verified exclusive deadline into code issuance, use the live Auth credential clock before consent/code writes and commit, and suppress code publication on post-commit clock fault or code expiry. Source regressions authored, unrun. | [OAuth controller](../../apps/server/src/controllers/oauth.rs), [OAuth app service](../../apps/server/src/services/oauth_app.rs) |
| `P-LOGOUT-REVOKED-LINEAGE-EVIDENCE` | Expected-lineage logout used an unrevoked-only lookup, so retry after a committed revocation lost the evidence required to distinguish a proven inactive session from a mismatched credential. Lock the retained tenant/session record, verify current/previous/history digest first, then return the existing inactive-session result; preserve the active-only lookup for other callers and SQLite write-before-read fencing. Category: session lifecycle; dimensions: idempotency and authority. Regression extended, unrun. | [Auth lifecycle](../../apps/server/src/services/auth_lifecycle.rs), [Recovery ADR](../../DECISIONS/2026-11-26-session-refresh-retry-proof.md) |
| `P-OAUTH-REGISTRATION-SCOPE-DRIFT` | OAuth access registration validated token hash, subject and expiry but ignored its persisted scopes, and service permission decoding could report corrupt JSON as an empty successful policy. Require exact correspondence between the signed scope array and the durable registration, distinguish invalid policy JSON from valid empty permissions, and avoid including decoding payloads in warnings. Category: authorization integrity; dimensions: identity binding and failure semantics. Regressions authored, unrun. | [Auth extractor](../../apps/server/src/extractors/auth/mod.rs), [OAuth app model](../../apps/server/src/models/oauth_apps.rs) |
| `P-OAUTH-PARTIAL-SCOPE-DECODE` | Consent and authorization-code scope decoders used `filter_map` and silently discarded malformed entries, turning corrupt grants into valid subsets. Decode the complete JSON string array with `serde_json::from_value`, propagate decoding failure at every authorization boundary, and do not log the stored payload. Detect with `rg -n 'scopes_list|filter_map' apps/server/src/models/oauth_*.rs`. Category: OAuth authority integrity; dimensions: preconditions and branch completeness. Regressions authored, unrun. | [Consent model](../../apps/server/src/models/oauth_consents.rs), [Authorization code model](../../apps/server/src/models/oauth_authorization_codes.rs) |
| `P-OAUTH-EMPTY-GRANT-EXCHANGE` | Token issuance returned configured or stored scopes immediately on omission, while the subset predicate accepted an empty decoded authorization-code or refresh grant vacuously. Resolve omitted scope to its default before validation and require a nonempty requested grant (`!requested.is_empty() && requested.iter().all(...)`) before signing or consuming a one-shot credential. Detect with `rg -n 'validate_requested_scopes|scopes_for_refresh|validate_scope_subset' apps/server/src/services/oauth_token_service.rs`. Category: OAuth admission; dimensions: branch completeness and preconditions. Regressions authored, unrun. | [Token service](../../apps/server/src/services/oauth_token_service.rs) |
| `P-GRAPHQL-ALIAS-TELEMETRY` | Resolver debug events used the response path field name, which can contain arbitrary client aliases and create sensitive or high-cardinality log values. Use the schema identity (`let field_name = info.name;`) and keep response paths out of telemetry labels; retain only the fixed single/indexed classification. Auth rate-limit diagnostics likewise record operation-name presence rather than arbitrary client-selected operation text. Detect with `rg -n 'path_node.field_name\(\)' apps/server/src/graphql` and inspect logging call sites. Category: telemetry privacy; dimensions: input identity and redaction. Regression authored, unrun. | [Resolver telemetry](../../apps/server/src/graphql/observability.rs) |
| `P-WORKER-RETRY-TIMER-SHUTDOWN-RACE` | Separate retry waits treated timer readiness as permission to start again even if the shutdown watch had closed or the stop update had already been observed. Use the common retry wait with a precheck, biased stop branch and post-wake admission check; use the same closed-watch admission predicate at durable phase boundaries. Detect with `rg -n 'wait_for_worker_retry_or_stop|may_admit_next_worker_operation' apps/server/src/services`. Category: worker lifecycle; dimensions: concurrency and admission. Source regressions authored, unrun. | [Stop helper](../../apps/server/src/services/stop_handle.rs), [Product Index](../../apps/server/src/services/product_index_refresh_worker.rs), [Forum Search](../../apps/server/src/services/forum_search_contract_consumer.rs), [Social Graph](../../apps/server/src/services/social_graph_index_worker.rs) |
| `P-CSP-OPAQUE-SCHEME-TELEMETRY` | Opaque URL schemes were length-bounded but otherwise attacker-controlled, so their text could carry private identifiers into logs. Preserve known scheme labels and normalized origins; collapse unknown opaque schemes to a fixed marker. Detect with `rg -n sanitized_location apps/server/src/middleware/csp_reports.rs`. Category: telemetry privacy; dimensions: input normalization and redaction. Regression authored, unrun. | [Collector](../../apps/server/src/middleware/csp_reports.rs) |
| `P-ACCESS-TOKEN-POST-LOOKUP-EXPIRY` | The common credential extractor verified JWT expiry before asynchronous database/policy work but could return authority after that deadline; a JWT-only final recheck still missed the observed durable session and OAuth registration deadlines. Recheck the earliest signed/durable expiry at the final admission boundary for all principal kinds, including the session absolute cap; reject equality and later timestamps without cancelling already-admitted operations. Detect with `rg -n ensure_access_token_not_expired apps/server/src/extractors/auth`. Category: authentication; dimensions: temporal preconditions and admission. Regression authored, unrun. | [Extractor](../../apps/server/src/extractors/auth/mod.rs) |
| `P-AUTH-ACCOUNT-DISPLAY-PROJECTION` | Leptos Admin applied the returned name only to the form, so the shell still showed the old name and revisiting the form restored it. Overlapping saves or a stale scope could also apply late results locally. Derive the field from the owner projection plus a scope-tagged draft, serialize form saves, and use `auth.accept_account_name(started_scope, &receipt.id, receipt.name)` for the confirmed display field only. Do not copy credential or authorization fields from this partial receipt. Detect with `rg -n 'update_profile\(|accept_account_name' crates/modules/rustok-auth`. Category: client projection. Dimensions: identity binding, concurrency and side-effect completeness. | [Name form](../../crates/modules/rustok-auth/admin/src/ui/profile.rs), [Auth provider](../../crates/modules/rustok-auth/ui/src/ui/leptos/context.rs) |
| `P-AUTH-MAILBOX-SCOPE-RECONCILIATION` | Authenticated confirmation preserves the proving session, but Next logged it out and Leptos set a detached email field. Keep the proving lineage, clear an acknowledged one-time token, and read `me` / `reconcile_account_email(scope, actor, receipt_email)` through the same session before updating the display. Report a verification/read failure separately from the already acknowledged mutation; do not replay the token. Detect with `rg -n 'confirmEmailChange|reconcile_account_email' apps/next-admin crates/modules/rustok-auth`. Category: identity projection. Dimensions: scope, replay and partial success. | [Next profile](../../apps/next-admin/packages/auth/src/profile/components/profile-view-page.tsx), [Leptos profile](../../crates/modules/rustok-auth/admin/src/ui/profile.rs) |
| `P-AUTH-PASSWORD-PROVING-SESSION` | Authenticated password replacement preserves the proving session, but Next logged it out and Leptos left the session list stale. Require a positive owner receipt, clear password drafts, and refresh the scoped session list rather than issuing another mutation. Use one local gate for competing security writes. Do not copy this behavior into token-based recovery, which revokes all sessions. Detect with `rg -n 'passwordUpdated|changePassword|change_password' apps/next-admin/packages/auth crates/modules/rustok-auth/admin`. Category: identity lifecycle. Dimensions: scope, concurrency and side-effect completeness. | [Next profile](../../apps/next-admin/packages/auth/src/profile/components/profile-view-page.tsx), [Leptos security](../../crates/modules/rustok-auth/admin/src/ui/security.rs) |
| `P-AUTH-BULK-SESSION-INTENT` | Leptos chained a confirmed revoke-others mutation to a separate current-session sign-out. A failure at the second step hid a committed first result, and Next already kept the current session. Expose one explicit revoke-others action, distinguish zero from a positive count, and refresh the scoped list independently without replaying the write. Keep current-session sign-out separate. Detect with `rg -n 'revoke_other_sessions|sign_out\(' crates/modules/rustok-auth/admin/src/ui`. Category: identity lifecycle. Dimensions: scope, partial success and side-effect clarity. | [Leptos security](../../crates/modules/rustok-auth/admin/src/ui/security.rs), [Next sessions](../../apps/next-admin/packages/auth/src/profile/components/sessions-card.tsx) |
| `P-AUTH-BULK-SESSION-LIVE-COUNT` | Self-service bulk revocation reported the storage write count, including expired credentials. Count authority that was live at the transaction's checked transition time using the canonical effective expiry. Continue retiring every targeted unrevoked row and verify affected-row counts against the entire settlement, not the public count. Detect with `rg -n 'active_before_revocation|verify_session_revocation_settlement' apps/server/src/services/auth_lifecycle`. Category: authentication lifecycle. Dimensions: outcome integrity, temporal correctness, and settlement. | [Session owner](../../apps/server/src/services/auth_lifecycle/sessions.rs), [Auth port](../../crates/modules/rustok-auth/src/lifecycle.rs) |
| `P-AUTH-BOUNDED-ACTIVE-SESSION-OBSERVATION` | A newest-first limit could hide the session that proved the current request, and the admin lists presented a capped result without saying it could be incomplete. Reserve the first slot for the already admitted row in the same DB snapshot, exclude it from the sorted remainder before LIMIT, and request one extra row in admin projections. Validate current-session identity and uniqueness before enabling writes; a lookahead proves truncation, not an exact total. Detect with `rg -n 'list_active_sessions_at|SESSION_DISPLAY_LIMIT' apps/server apps/next-admin crates/modules/rustok-auth`. Category: identity projection. Dimensions: bounded reads, lineage, and result completeness. | [Owner list](../../apps/server/src/services/auth_lifecycle/sessions.rs), [Leptos transport](../../crates/modules/rustok-auth/admin/src/transport/mod.rs), [Next card](../../apps/next-admin/packages/auth/src/profile/components/sessions-card.tsx) |
| `P-AUTH-ACTIVE-SESSION-CURSOR-ORDER` | Both admins detected a truncated active-session list but could not display later rows. Seek after the last visible other session's owner-scoped ID, not after the lookahead row or the pinned current session. Resolve the retained anchor under the same tenant/account snapshot, and compare the normalized creation instant plus ID exactly as ordered. A purged anchor requires refresh; membership is not frozen between pages. Detect with `rg -n 'SessionView::Active|next_after|nextAfter' apps/server/src/services/auth_lifecycle crates/modules/rustok-auth/admin apps/next-admin/packages/auth`. Category: identity projection. Dimensions: scope, bounded reads, and ordering. | [Owner read](../../apps/server/src/services/auth_lifecycle/sessions.rs), [Leptos security](../../crates/modules/rustok-auth/admin/src/ui/security.rs), [Next card](../../apps/next-admin/packages/auth/src/profile/components/sessions-card.tsx) |
| `P-AUTH-SESSION-METADATA-EVIDENCE` | Next inferred a browser/device from a self-reported user-agent, showed only the time of day for the last refresh, and labeled the current session “Active now”. Display the reported client as evidence, label refresh according to the owner write, show full date and time in an explicit timezone, and distinguish missing or invalid observations from current presence. Detect with `rg -n 'parseUserAgent|lastUsedAt|session_instant_utc' apps/next-admin/packages/auth crates/modules/rustok-auth/admin`. Category: identity projection; dimensions: source provenance, temporal correctness, and failure semantics. | [Next session card](../../apps/next-admin/packages/auth/src/profile/components/sessions-card.tsx), [Leptos security](../../crates/modules/rustok-auth/admin/src/ui/security.rs) |
| `P-AUTH-RESET-DRAFT-TERMINAL-OUTCOME` | Leptos let users resubmit a password-reset confirmation after losing the owner receipt; Next treated an unusable token like an editable form error. Confirmed, unconfirmed, and unusable-token outcomes all retire the local secret draft, but the feedback and next actions differ. Reject duplicate submissions synchronously, do not replay, and scrub the matching browser URL without changing the session. Detect with `rg -n 'password_reset_failure|PasswordResetRejectedError' crates/modules/rustok-auth/admin apps/next-admin`. Category: credential lifecycle. Dimensions: outcome integrity, replay, and secret retention. | [Leptos recovery](../../crates/modules/rustok-auth/admin/src/ui/reset.rs), [Next recovery](../../apps/next-admin/packages/auth/src/auth/components/reset-password-view.tsx) |
| `P-AUTH-EMAIL-VERIFICATION-RECEIPT` | Verification had the same single-use owner write as reset, but timeout and malformed receipts could reopen the token form. Reuse typed confirmation outcomes, retire terminal token drafts and keep the separate resend action available. Never infer verified identity or refresh after an uncertain write; any optional refresh after success must be fenced to the unchanged same-tenant registration session. Detect with `rg -n 'confirmEmailVerification|confirm_email_verification|EMAIL_VERIFICATION_UNCONFIRMED' apps/next-admin crates/modules/rustok-auth/admin`. Category: identity lifecycle. Dimensions: outcome integrity, replay prevention, and scope. | [Next gateway](../../apps/next-admin/src/app/api/rustok/auth-lifecycle/route.ts), [Leptos verification](../../crates/modules/rustok-auth/admin/src/ui/verify_email.rs) |
| `P-AUTH-INVITE-ACCEPTANCE-RECEIPT` | Leptos chained acceptance to a browser sign-in and left the form open after a lost response; Next had no landing route for the link. Both hosts require the one-time Auth owner receipt, retire unusable or uncertain drafts without replay, and keep sign-in and email verification separate. Detect with `rg -n 'acceptInvite|accept_invite' apps/next-admin crates/modules/rustok-auth/admin`. Category: identity lifecycle. Dimensions: outcome integrity, session isolation, and secret retention. | [Next gateway](../../apps/next-admin/src/app/api/rustok/auth-lifecycle/route.ts), [Leptos invitation](../../crates/modules/rustok-auth/admin/src/ui/accept_invite.rs) |
| `P-AUTH-ADMIN-CREDENTIAL-SCOPE-LOSS` | An authenticated GraphQL handler rebuilt its request authority from only actor and grants, discarding the credential fence established by middleware; user administration also did not lock delegated access registrations. Construct all HTTP/WS authenticated scopes from the admitted credential (`RbacRequestScope::authenticated`), lock the OAuth app before users and the exact registered credential after them, validate consent under those fences, and use the earliest deadline at commit. Retain observed email verification across final admission and the transaction's locked actor read, even when optional for new requests; latch verification loss on the matching scope. Do not silently drop preconditions at a stricter transaction boundary. Detect with `rg -n 'RbacRequestScope::new|lock_admin_oauth_registration|ensure_admin_email_verification' apps/server/src`. Category: authentication/authorization; dimensions: authority provenance, preconditions, ordering. Source regression authored; runtime contention evidence pending. | [GraphQL](../../apps/server/src/controllers/graphql.rs), [User admin](../../apps/server/src/services/auth_admin_mutation_provider/user_admin.rs) |
| `P-OAUTH-ADMIN-SPLIT-TRANSACTION` | OAuth admin preflight authorized a snapshot but owner CRUD/consent opened an independent transaction, while a transport guard performed rotation and grant independently. Keep one host authority decision and OAuth owner write transaction; acquire issuer/target apps in UUID order before users and registered credentials, enforce current and admitted permission ceilings, keep Argon2 outside and check the earliest credential deadline before commit. Transport guards must not write. Detect with `rg -n 'lock_oauth_admin_authority|rotate_locked_secret|grant_locked_user_consent' apps/server/src/services`. Category: authorization; dimensions: ordering, authority provenance, atomicity. Regressions authored, runtime verification pending. | [Provider](../../apps/server/src/services/auth_admin_mutation_provider.rs), [OAuth owner](../../apps/server/src/services/oauth_app.rs) |
| `P-RBAC-ROLE-DEFINITION-STALE-AUTHORITY` | Role-definition and artifact grant routes authorized a preflight snapshot while a different owner transaction changed grants. Require a host credential authority port on the owner transaction: direct session, live module policy, actor and exact target role locks in UUID order, admitted/live permission ceilings, final deadline before commit including idempotent retries. Keep trusted owner-only calls distinct from authenticated transports. Detect with `rg -n 'RbacMutationAuthority|assign_in_transaction' crates/modules/rustok-rbac apps/server/src`. Category: authorization; dimensions: TOCTOU, authority provenance, atomicity. Source regressions authored; runtime verification pending. | [RBAC owner](../../crates/modules/rustok-rbac/src/graphql/mutation.rs), [Host](../../apps/server/src/services/auth_admin_mutation_provider.rs) |
| `P-RBAC-ARTIFACT-GRANT-EPOCH-DRIFT` | Artifact grants changed the authority used by continuity receipts without advancing the durable RBAC generation; FK acquisition could also follow role locks and definition resolution was unfenced. Lock the PostgreSQL actor identity before roles, lock the immutable permission parent before receipts, and reserve the existing generation only on actual state changes inside the grant/receipt/event transaction. Reject missing, exhausted or negative generation rather than repairing corrupt state. Detect with `rg -n 'reserve_permission_invalidation_generation|lock_assignment_actor|FOR KEY SHARE' crates/modules/rustok-rbac/src/artifact_permission_assignment.rs`. Category: authorization; dimensions: transactional side effects and lock order. Regressions authored, unrun. | [RBAC assignment](../../crates/modules/rustok-rbac/src/artifact_permission_assignment.rs), [Generation owner](../../crates/modules/rustok-rbac/src/invalidation_generation.rs) |
| `P-ARTIFACT-RUNTIME-ACTOR-ONLY-AUTHORITY` | Artifact runtime adapters resolved dynamic grants by actor UUID alone, ignoring OAuth credential scope; UI reads also skipped execution policy. Bind the exact direct-session request, revalidate active tenant/user/session and locked role grants in a short host transaction, select exact installation/scope/release keys, share policy admission with UI/audit and recheck after receipt waits. Deny delegated/service credentials until an explicit dynamic scope contract exists. Do not hold DB locks across sandbox calls. Detect with `rg -n 'authorize_artifact_surface|artifact_runtime_permission_keys|authorized_keys_on' apps/server crates/modules/rustok-rbac`. Category: authorization; dimensions: principal provenance, policy parity, temporal admission. Source checks authored, runtime verification pending. | [Host](../../apps/server/src/services/artifact_binding.rs), [RBAC](../../crates/modules/rustok-rbac/src/artifact_permission_assignment.rs) |
| `P-ARTIFACT-SERVING-STATIC-CATALOG` | Artifact routes asked a static-only resolver for dynamic execution admission; the sandbox recheck also accepted a different durable policy revision. Build a bounded mixed catalog from the Modules owner's RLS-scoped active installation selection, refuse ambiguous/native collisions, reuse capability/security/dependency decisions and actual executor support, require exact node readiness, and reject changed admission revisions. Keep static Auth/RBAC policy independent; never substitute a static slug or fabricate readiness. Detect with `rg -n 'artifact_serving_policy|resolve_serving_artifact_policy|policy_revision\(\)' apps/server/src/services/artifact_runtime.rs crates/modules/rustok-modules/src/runtime.rs crates/modules/rustok-modules/src/lifecycle_writer.rs`. Category: authorization; dimensions: composition, provenance, temporal policy. Source regressions unrun; reconciliation and contextual policy parity remain open. | [Modules owner](../../crates/modules/rustok-modules/src/lifecycle_writer.rs), [Host resolver](../../apps/server/src/services/artifact_runtime.rs) |
| `P-ARTIFACT-ROOT-ONLY-READINESS` | A ready root installation and version-compatible policy dependencies did not prove that the exact locked dependency artifacts were selected and ready on the same node. Traverse the enabled dependency/co-requisite closure, verify exact lock release/manifest/edges and policy installation/graph/capability facts, require the active observed assignment for each artifact, and reject reconciliation revision drift across the read. Never treat static metadata as an immutable artifact lock proof. Detect with `rg -n 'require_active_policy_closure|serving_artifact_closure' crates/modules/rustok-modules apps/server`. Category: authorization; dimensions: dependency closure, provenance, temporal consistency. Source regression unrun; singleton ledger revision scope and post-admission lease remain open. | [Modules owner](../../crates/modules/rustok-modules/src/artifact_node_reconciliation.rs), [Host](../../apps/server/src/services/artifact_runtime.rs) |
| `P-ARTIFACT-DEPLOYMENT-TENANT-REVISION-CONFLATION` | A singleton deployment head was compared with tenant-specific effective-policy digests, so distinct tenants could not serve simultaneously. Derive a deployment revision from owner-frozen topology, exact identities and deployment intent; reconstruct it from the current converged ledger, deny legacy and desired/observed divergence, and retain independent tenant admission and closure checks. Detect with `rg -n 'deployment_readiness_revision|deployment_intent_revision' crates/modules/rustok-modules`. Category: authorization; dimensions: provenance, scope, consistency. Source regression unrun. | [ADR](../../DECISIONS/2026-11-27-artifact-deployment-readiness-authority.md), [Owner](../../crates/modules/rustok-modules/src/artifact_node_reconciliation.rs) |
| `P-ARTIFACT-CAPABILITY-STALE-EXECUTION-AUTHORITY` | A sandbox invocation could retain its original authority across credential or policy changes, and binding-level capability declarations were not checked at the host broker. Register an execution-ID-bound, non-renewable host lease; capture only the admitted direct scope, recheck durable session/role and exact policy/readiness/grant evidence before capability calls, require the binding capability, recheck lease membership after async reads, and drop authority on exit. Do not claim an atomic lock over external effects. Detect with `rg -n 'ExecutionAuthority|CapturedDirectRequestScope|begin_execution' apps/server crates/modules/rustok-modules/src/runtime.rs`. Category: authorization; dimensions: temporal admission, provenance, cancellation. Regressions authored, unrun. | [Host](../../apps/server/src/services/artifact_runtime/execution_authority.rs), [ADR](../../DECISIONS/2026-11-27-artifact-execution-capability-lease.md) |
| `P-ARTIFACT-SQL-EFFECT-PREFLIGHT-ONLY` | A capability authorization completed in a different transaction cannot fence a later SQL effect against credential and RBAC revocation. Prepare clock before the owner transaction, acquire direct tenant/user/session/role fences on it, check the lease and credential deadline before every commit (including receipt replay), and roll back on denial. For exact module selection and capability grants, take the existing platform-then-tenant activation locks and re-resolve on the effect transaction; compare the installation and grant constraints to the lease. Preserve owner work authority; do not hold locks across guest execution or external effects. Artifact security transitions must also call the host authority recheck after the platform slug-lock wait and immediately before both new-state and exact-replay commits; a deadline failure rolls back state, receipt and outbox. Detect with `rg -n 'ArtifactSqlEffect|lock_artifact_runtime_permission_keys_on|commit_effect|ModuleArtifactSecurityAuthorizer|ensure_authority_at_commit' apps/server crates/modules/rustok-modules`. Category: authorization; dimensions: concurrency, provenance, branch completeness. Root security revision uses the shared platform slug fence for both the effect and security writer; missing state is implicit clear revision zero, not an unlocked gap. For serving artifact closure, lock all artifact slugs in ascending order (platform then tenant per slug) before root-specific locks; compare every exact installation and clear security revision. Bind scoped selection generations and every visited module's lifecycle revision and policy-relevant tenant override; serialize both override commit paths on the existing platform slug fence, including absent intent. Bind the verified composition revision/hash from the same owner manifest used to evaluate policy; check the existing shared composition lock after mixed-closure locks and deny missing/corrupt/stale snapshots, including composition ABA. Bind converged readiness head/state revision, digest and exact node observation revisions; hold the shared reconciliation state lock after selection fences and before composition, recompute digest and verify required live/observed assignments. Full effective-policy, contextual channel/maintenance, registry, continuous node liveness, cross-owner lock ordering and non-SQL effects remain open. Source regression unrun. | [Owner port](../../crates/modules/rustok-modules/src/artifact_capability_router.rs), [Host](../../apps/server/src/services/artifact_runtime/execution_authority.rs) |
| `P-MODULE-AUTH-CURSOR-SLUG-INVERSION` | Static lifecycle state commit took the platform slug fence before the tenant lifecycle cursor, while security administration held the cursor before the slug. Acquire and validate the cursor predecessor first; take composition after credential locks and before roles/slug fences in serving SQL. SQLite composition reserves the writer before reading. Never take a new earlier-ranked lock during a late authority check. Detect with `rg -n 'lock_lifecycle_commit_authority|lock_invite_module_policy|require_current_in_transaction' apps/server/src crates/modules/rustok-modules/src`. Category: authorization; dimensions: cross-owner lock ordering and transactional continuity. Source PostgreSQL regression unrun. | [Lifecycle](../../crates/modules/rustok-modules/src/executor.rs), [Host](../../apps/server/src/services/artifact_runtime/execution_authority.rs), [ADR](../../DECISIONS/2026-11-27-artifact-execution-capability-lease.md) |
| `P-MODULE-LIFECYCLE-CURSOR-CONTINUITY` | Lifecycle sequence is retained as Auth/RBAC authority, but ordinary SQL could reset, delete, move or replace a cursor and revive its old identity. Protect the existing lifecycle namespace with immutable identity and exact integer successor guards, reject SQLite REPLACE including alternate UUID/rowid aliases, and reject table TRUNCATE. Category: persistence; dimensions: temporal authority and identity. Detect with `rg -n module_lifecycle_cursor_guard crates/modules/rustok-modules/src/migrations`. Source regressions unrun. | [Policy ADR](../../DECISIONS/2026-07-22-effective-module-policy-decision.md), [Invite ADR](../../DECISIONS/2026-11-27-auth-invite-module-policy-binding.md) |
| `P-RECONCILIATION-SLUG-STATE-FK-ORDER` | Deployment reconciliation acquired state before installation/admission row locks while serving acquired module slugs before state; joined FOR UPDATE also conflicted with FK KEY SHARE unnecessarily. Discover exact installation locators without locks, acquire distinct platform slug fences in lexical order, re-read locators, then lock and revalidate the desired head and target ID set. Use FOR SHARE OF installation, admission for read-only evidence and revalidate every target before convergence. Migration checkpoints acquire platform/tenant slug fences before receipt and identity writes. Detect with `rg -n 'lock_desired_state_after_slugs|lock_installation_slugs|FOR SHARE OF installation|record_migration_checkpoint' crates/modules/rustok-modules/src`. Category: transactional authority; dimensions: implicit FK lock order, stale closure, admission. Source regressions authored, unrun. | [Reconciliation](../../crates/modules/rustok-modules/src/artifact_node_reconciliation.rs), [Installation](../../crates/modules/rustok-modules/src/installation/mod.rs) |
| `P-AUTH-ADMIN-IMPLICIT-CREDENTIAL` | Admin command context carried principal classification only and recovered credential evidence from ambient grants, allowing a grant-only compatibility path. Require typed CredentialAuthority, bind it through host admission, corroborate exact equality with the valid scope, reject production internal/grant-only commands, and mask outer authority in explicit unauthenticated nested scopes. Never infer principal from transport fields again or log registration digest. Detect with `rg -n 'credential_for_admin|AuthAdminCredentialResolver|bind_admin_context' apps/server crates/modules/rustok-auth`. Category: authorization; dimensions: provenance, branch completeness, scope isolation. Source regression authored; compilation and runtime evidence pending. | [Auth contract](../../crates/modules/rustok-auth/src/admin_mutations.rs), [Host scope](../../apps/server/src/services/rbac_request_scope.rs) |
| `P-AUTH-SESSION-RETENTION-EFFECTIVE-DEADLINE` | Retention based only on sliding expiry leaked absolutely expired sessions and SQLite text comparisons could delete before a real UTC deadline. Use the original birth cap and explicit absolute deadline, retain recent revocation/predecessor/history evidence, normalize SQLite dates and preserve malformed evidence, re-evaluate the fixed cutoff after PostgreSQL parent/child fences with complete visibility. Permanent witnesses are not deleted. Direct SQL deletion and batch sizing remain separate. Detect with `rg -n 'postgres_session_retention_predicate' crates/modules/rustok-auth`. Category: authentication; dimensions: destructive retention, time and replay evidence. Source regressions authored, unrun. | [Retention](../../crates/modules/rustok-auth/src/retention.rs) |
| `P-AUTH-SESSION-HISTORY-BIRTH` | Separate history INSERT could manufacture replay evidence without a digest transition. Generate outgoing history as an atomic effect of the digest UPDATE; deny fabricated predecessor projections on birth, require exact new projection for history insertion and reject duplicate evidence. Validate retained projection, current/history disjointness, parent existence and permanent digest witnesses at cutover; do not silently repair or claim missing witnesses from untrusted history. PostgreSQL late relation/parent locks use NOWAIT; SQLite verifies effect despite outer conflict policy. Stop older writers before migration. Historical provenance and trusted-time admission remain distinct. Category: authentication; dimensions: persisted evidence, transaction integrity and replay authority. Source regressions authored, unrun. | [Migration](../../crates/modules/rustok-auth/src/migrations/m20261201_000003_own_session_history_birth.rs), [ADR](../../DECISIONS/2026-11-26-session-refresh-retry-proof.md) |
| `P-AUTH-SESSION-ROTATION-EFFECT` | Permanent digest witnesses alone do not ensure that a changed session digest has matching outgoing history or that an unchanged digest cannot gain a later expiry. Add portable update-side integrity guards: exact predecessor/history/time, unrevoked predecessor, bounded successor deadline, no independent predecessor rewrites except first replay revocation, no same-digest extension or terminal rotation. PostgreSQL late history relation check uses NOWAIT; SQLite normalizes dates. Keep application-clock/owner admission mandatory; arbitrary history insertion and backdated SQL are not solved by structural guards. Detect with `rg -n 'auth_session_rotation_effect_guard' crates/modules/rustok-auth`. Category: authentication; dimensions: persisted state, replay evidence and terminal authority. Source regressions authored, unrun. | [Migration](../../crates/modules/rustok-auth/src/migrations/m20261201_000002_guard_session_rotation_effect.rs), [ADR](../../DECISIONS/2026-11-26-session-refresh-retry-proof.md) |
| `P-AUTH-REFRESH-ROTATION-SETTLEMENT` | Direct refresh derived its lifetime from UPDATE RETURNING, which can predate AFTER-trigger effects. Build the expected complete successor from the locked predecessor and intended database-precision changes, then re-read the exact session and outgoing history after RBAC resolution/signing before the final time and commit checks. Recovery compares unchanged session and admitted rotation evidence. Mismatch aborts without consuming a digest or history. Detect with `rg -n 'verify_refresh_settlement' apps/server/src/services/auth_lifecycle.rs`. Category: authentication; dimensions: mutation settlement, replay integrity and temporal bounds. SQLite fault regression authored, unrun. | [Lifecycle](../../apps/server/src/services/auth_lifecycle.rs) |
| `P-AUTH-SESSION-BIRTH-SETTLEMENT` | Login/registration trusted INSERT/UPDATE RETURNING and lacked final session/account checks after outbox publication. Build the expected session independently at database precision, verify the full scoped row before signing and after event persistence; bind verified login identity/revision/hash and check expected account credential state and login bookkeeping, including rehash revision. Reuse validated creation and physical Customer membership checks for registration. Mismatch aborts the owner transaction. Detect with `rg -n 'verify_new_session_settlement|verify_login_settlement' apps/server/src/services/auth_lifecycle.rs`. Category: authentication; dimensions: credential issuance, mutation settlement and event atomicity. SQLite fault regression authored, unrun. | [Lifecycle](../../apps/server/src/services/auth_lifecycle.rs) |
| `P-AUTH-REFRESH-RELATION-ADMISSION` | Exact session row locking formerly relied on an implicit PostgreSQL UPDATE relation-mode upgrade, and locked history reads/inserts could wait behind conflicting maintenance. Reserve sessions ROW EXCLUSIVE NOWAIT before session row acquisition; reserve history ACCESS SHARE NOWAIT for reads and ROW EXCLUSIVE NOWAIT only for rotation, then sample transition time again. Keep recovery and replay independent of history write admission. Record rotation/revocation updated_at with the checked transition timestamp. Detect with `rg -n 'reserve_refresh_history_relation' apps/server`. Category: authentication; dimensions: relation contention, transaction integrity and temporal metadata. PostgreSQL and SQLite source regressions authored, unrun. | [Lifecycle](../../apps/server/src/services/auth_lifecycle.rs), [ADR](../../DECISIONS/2026-11-26-session-refresh-retry-proof.md) |
| `P-AUTH-LOGOUT-ACTOR-BINDING` | GraphQL logout passed tenant/session IDs without binding the actor to admitted direct-session evidence. Bind exact host scope before calling the owner; never choose the mutation-lock actor from a supplied session ID; reject foreign ownership before and after locking. Preserve protective logout after admission and share its transactional timestamp/event transition with digest-based logout. Detect with `rg -n 'logout_runtime|persist_logout_in_tx' apps/server`. Category: authentication; dimensions: principal provenance, ownership, idempotency and transactional effects. Source regressions authored, unrun. | [Lifecycle](../../apps/server/src/services/auth_lifecycle.rs), [Provider](../../apps/server/src/services/auth_lifecycle_provider.rs) |
| `P-AUTH-SESSION-REVOCATION-AUTHORITY-FENCE` | Single-session revocation checked target ownership but not the proving credential; bulk revocation checked only refresh lifetime. Bind the original direct authority at both transports, lock user then proving session, compare recovery revision, reserve UPDATE relation mode before session locks, use nonwaiting target probes, and check original access deadline before commit. Explicit self-revocation uses the locked pre-write proof; do not require active tenant admission or alter independent protective cleanup. Detect with `rg -n 'revoke_admitted_sessions_db' apps/server`. Category: authentication; dimensions: temporal authority, concurrency and transport parity. Source regressions authored, unrun. | [Lifecycle](../../apps/server/src/services/auth_lifecycle.rs), [Provider](../../apps/server/src/services/auth_lifecycle_provider.rs) |
| `P-AUTH-SINGLE-SESSION-UI-RECEIPT` | Returning only the GraphQL success flag discards whether a session was newly revoked or already ended, and an unconfirmed response can disappear from the UI. Decode both owner fields into distinct outcomes, display unconfirmed actions explicitly, refresh the list on either confirmed outcome, and fence single and bulk actions against overlapping local requests and stale auth scopes. Category: authentication; dimensions: transport receipts, concurrency and user-visible outcomes. | [Leptos transport](../../crates/modules/rustok-auth/admin/src/transport/mod.rs), [Security page](../../crates/modules/rustok-auth/admin/src/ui/security.rs) |
| `P-AUTH-SINGLE-SESSION-SETTLEMENT` | Single-session revocation conflated suppressed updates of known live targets with absent targets and accepted changed persisted rows. Read exact live target under existing fences, preserve absent/foreign/revoked no-ops, require one affected row and verify complete expected revoked row at database timestamp precision before commit. Mismatch aborts. Detect with `rg -n 'revoke_admitted_sessions_db|single session revocation did not settle' apps/server/src/services/auth_lifecycle.rs`. Category: authentication; dimensions: mutation settlement, failure semantics and scope. SQLite trigger regressions authored, unrun. | [Lifecycle](../../apps/server/src/services/auth_lifecycle.rs) |
| `P-AUTH-PROTECTIVE-REVOCATION-SETTLEMENT` | Logout returned after event persistence without confirming the terminal session, while refresh replay trusted UPDATE success without checking the final row. Share the exact tenant/user/session revocation write and full-row settlement check with single-session revocation; verify logout after the transactional event write, preserve replay-only predecessor removal, and reject suppressed or altered writes. Existing protective authority and clock semantics remain unchanged. Detect with `rg -n 'write_exact_session_revocation|verify_exact_session_revocation' apps/server/src/services/auth_lifecycle.rs`. Category: authentication; dimensions: mutation settlement, event atomicity and replay integrity. SQLite fault regressions authored, unrun. | [Lifecycle](../../apps/server/src/services/auth_lifecycle.rs) |
| `P-AUTH-SQLITE-LOCK-OBSERVATION` | Auth previously treated any non-single-row writer-probe result as absence. A contradictory probe could therefore bypass revocation or misstate the workspace/account status. Treat absence as a matching zero-row write and empty scoped read in the same transaction, require one row for positive admission, and propagate any disagreement as a storage error. Detect with `rg -n 'verify_sqlite_lock_observation' crates/modules/rustok-auth apps/server/src/services/auth_lifecycle`. Category: authentication lifecycle. Dimensions: outcome integrity, ordering, and settlement. | [Auth admission](../../crates/modules/rustok-auth/src/tenant_admission.rs), [Session fences](../../apps/server/src/services/auth_lifecycle/refresh.rs) |
| `P-AUTH-BULK-SESSION-SETTLEMENT` | Bulk session revocation checked only absence of live targets, so deletion or altered fields could masquerade as revocation and excluded-session changes went undetected. Capture exact unrevoked targets and optional excluded row under existing owner fences; require affected count and full-row settlement in bounded ID batches, plus no remaining unrevoked targets. Carry the receipt through password/reset/email/admin writes and event persistence; compare the original proving row for password/email self-service. No additional row locks during final checks. Does not certify unrelated or already-revoked history or deferred commit effects. Detect with `rg -n 'BulkSessionRevocation|revoke_user_sessions_db_with_connection' apps/server`. Category: authentication; dimensions: mutation completeness, preserved authority, transaction settlement. SQLite regressions authored, unrun. | [Lifecycle](../../apps/server/src/services/auth_lifecycle.rs) |
| `P-AUTH-PHC-REHASH-DIMENSIONS` | Checking only Argon2 algorithm, version and work costs leaves admitted legacy hashes with short salts or digests permanently classified as current. Compare decoded salt length against `Salt::RECOMMENDED_LENGTH` and digest length against `Params::DEFAULT_OUTPUT_LEN` in the existing rehash classifier; preserve legacy verification and upgrade only after successful password proof through the existing fenced login path. Detect with `rg -n password_hash_needs_rehash crates/modules/rustok-auth apps/server`. Doctor recognizes the canonical bounded parse, early algorithm/version rejection and exact OR-chain of work-cost and optional salt/digest predicates; unknown alternative guards or control shapes remain owner review. Category: authentication; dimensions: credential strength and lifecycle completeness. Source regression authored, unrun. | [Credentials](../../crates/modules/rustok-auth/src/credentials.rs) |
| `P-AUTH-REFRESH-RNG-FAILURE` | The canonical Auth refresh-token owner previously used the panic-capable `rand_core::OsRng.fill_bytes` API on its 32-byte buffer. An OS entropy-source failure could panic instead of propagating a typed generation failure. Preserve the fallible RNG operation, error propagation before encoding/issuance, and nonzero canonical 256-bit token contract. Doctor's narrow advisory source rule recognizes the historical direct fill in the owner generator; it is not a randomness test or general proof. Historical correction `f148fa6f62e4c82e94822c4d3b68d9a5877d5c09`. Category: cryptographic credential generation and failure handling. | [Credentials](../../crates/modules/rustok-auth/src/credentials.rs) |
| `P-AUTH-PASSWORD-CHANGE-AUTHORITY-FENCE` | Password change previously rechecked the locked password hash and refresh-session validity but lost the original access deadline and recovery revision, and skipped active tenant admission. Share direct-session transport binding and session deadline checks with profile updates; keep expensive hashing outside locks, persist clock admission before tenant -> user -> session, compare the locked hash and admitted recovery revision, and recheck the original deadline after transactional credential revocation and event persistence. The password write advances the recovery revision itself. Detect with `rg -n 'change_password_runtime\|lock_admitted_direct_session_in_tx' apps/server`. Category: authentication; dimensions: temporal authority, concurrency, transaction integrity and transport parity. Source regressions authored, unrun. | [Lifecycle](../../apps/server/src/services/auth_lifecycle.rs), [Provider](../../apps/server/src/services/auth_lifecycle_provider.rs) |
| `P-AUTH-SELF-PROFILE-AUTHORITY-FENCE` | Self-service profile updates previously locked the user but did not carry the proving session, admitted access deadline or recovery revision into the transaction. Bind exact direct-session evidence at both transports; admit the clock before the transaction, fence active tenant -> user -> session, recheck current account revision and session validity, and recheck the original deadline after event persistence. Skip unchanged profile updates. Detect with `rg -n 'update_profile_runtime\|update_profile_db' apps/server`. Category: authentication; dimensions: temporal authority, concurrency and transport parity. Source regressions authored, unrun. | [Lifecycle](../../apps/server/src/services/auth_lifecycle.rs), [Provider](../../apps/server/src/services/auth_lifecycle_provider.rs) |
| `P-AUTH-ADMIN-TENANT-AND-CLOCK-FENCE` | Direct user-admin writes skipped the active tenant fence and four paths omitted independently committed clock admission; OAuth/RBAC used PostgreSQL KEY SHARE, which does not prevent non-key is_active updates. Admit the application clock before opening the owner transaction, lock the active tenant with FOR SHARE (SQLite conditional write-before-read) before app/user/credential locks, and reject absent/inactive tenants. Detect with `rg -n 'prepare_admin_transaction|lock_admin_oauth_apps|FOR KEY SHARE' apps/server/src/services/auth_admin_mutation_provider*`. Category: authorization; dimensions: concurrency, temporal admission and branch completeness. Source regression authored, unrun. | [Host](../../apps/server/src/services/auth_admin_mutation_provider.rs), [User admin](../../apps/server/src/services/auth_admin_mutation_provider/user_admin.rs) |
| `P-CLOSED-STOP-WATCH-ADMISSION` | A shutdown receiver can retain `false` after its last sender disappears; checking only the borrowed value could admit new durable work even though the wait branch treats closure as shutdown. Use the shared admission helper to reject channel closure and explicit stop before new operations; do not cancel already-admitted work. Source regressions authored, unrun. | [Stop helper](../../apps/server/src/services/stop_handle.rs), [Marketplace recovery](../../apps/server/src/services/marketplace_financial_worker.rs), [Outbox supervisor](../../apps/server/src/services/event_transport_factory.rs) |
| `P-DUAL-TRANSPORT-REPORTING-AUTHORITY-DRIFT` | Native dashboard server functions extracted a session but did not check field permissions, while GraphQL required analytics or user-directory authority. An authenticated caller could reach tenant reporting SQL through the weaker native path. Check the same effective permission and tenant binding before native reads; redact database errors and keep GraphQL and native ordering consistent. Detect with `rg -n 'dashboard_stats_native|recent_activity_native|require_dashboard_permission' apps/admin/src/features/dashboard`. Category: authorization boundary; dimensions: preconditions, transport parity and failure behavior. Regressions authored, unrun. | [Native dashboard adapter](../../apps/admin/src/features/dashboard/transport/native_server_adapter.rs) |
| `P-GRAPHQL-DUPLICATE-PREFLIGHT-PERMISSION-DRIFT` | A second dashboard-only GraphQL extension required `analytics:read` for `recentActivity`, even though the canonical sensitive-field policy and resolver require `users:list`. Remove the duplicate extension and keep field-specific admission in `SensitiveGraphqlField::allows`; documents containing both fields require both permissions. Test isolated grants, implied manage permission, combined documents and fragments. Detect with `rg -n 'DashboardStats|RecentActivity|GraphqlDashboardSecurityPolicy' apps/server/src/graphql`. Category: authorization boundary; dimensions: policy parity and branch completeness. Regressions authored, unrun. | [GraphQL security policy](../../apps/server/src/graphql/security.rs) |
| [`P-UI-DRAFT-COMPOSITION`](#p-ui-draft-composition--honor-draft-classification-in-host-code-generation) | Both Leptos host build scripts rejected generated `future_ui` packages. Respect the draft classification when there is no surface or support declaration. | [Admin build script](../../apps/admin/build.rs), [Storefront build script](../../apps/storefront/build.rs) |
| `P-CARGO-FIXTURE-TARGET` | Cargo registered shared fixture files as individual, empty integration test targets in Region, Cart, Customer, Fulfillment, Order, Outbox, Payment, and Profiles. Put shared fixtures in the canonical support module and verify the target inventory. | [Region fixture](../../crates/modules/rustok-region/tests/support/mod.rs), [layout contract](../backend/module-backend-implementation.md#file-placement-for-reference-capabilities) |
| `P-FLY-QUEUE-ADMISSION-TAIL-STRAND` | Browser queue replay assumed the dequeued request would reach transport finally. Admission rejection (for example a lowered pending limit) left the unsent tail unresolved. Discard and settle the tail when replay cannot acquire the authoritative guard; recheck disposal after synchronous response/network events before rebasing. Browser regressions must distinguish serialized writes from concurrent reads and suppress post-stop events. Detect with `rg -n queuedAuthoritativeIntents crates/ui/fly/browser/assets/fly-browser.js`. Category: browser lifecycle; dimensions: queue completeness and reentrancy. Regressions authored, unrun. | [Browser adapter](../../crates/ui/fly/browser/assets/fly-browser.js) |
| `P-FLY-RECOVERY-LINEAGE-CYCLE-MASK` | Selecting only the latest record per writer before validating supersession links hid cycles in older records whenever another writer still had a usable record. Validate the complete persisted graph before projection, including disconnected components and superseded history; fail closed and preserve all records on any cycle. Detect with `rg -n recovery_lineage_has_cycle crates/modules/rustok-page-builder/admin/src/ui/dioxus_recovery.rs`. Category: draft recovery integrity; dimensions: graph cycle detection, corruption handling and data preservation. Regression authored, unrun. | [Dioxus recovery](../../crates/modules/rustok-page-builder/admin/src/ui/dioxus_recovery.rs) |
| `P-FLY-RECOVERY-SNAPSHOT-ACCUMULATION` | A successful new immutable recovery snapshot superseded all records consumed during bootstrap but left peer-writer snapshots in local storage; enough historical tabs could exceed the per-scope record limit and make the next reload refuse recovery. After the replacement snapshot is durable, retire only the exact consumed keys whose bytes still match, preserving concurrent peer writes; test compaction at the full scope limit. Detect with `rg -n 'consumed_records|clear_if_unchanged|MAX_RECOVERY_RECORDS_PER_SCOPE' crates/modules/rustok-page-builder/admin/src/ui/dioxus_recovery.rs`. Category: draft recovery integrity; dimensions: bounded storage, lineage and concurrent writer preservation. Regression authored, unrun. | [Dioxus recovery](../../crates/modules/rustok-page-builder/admin/src/ui/dioxus_recovery.rs) |
| `P-FLY-SAVE-LIFECYCLE-PROJECTION-DRIFT` | Generic Page Builder dispatch accepted save lifecycle events that only mutated the UI projection, leaving the revision owner and request identity inconsistent. SaveStarted also bypassed the document diagnostic admission of RequestSave, and blank revision acknowledgements could clear dirty state. Route lifecycle transitions through correlated controller APIs, share UI admission, reject blank acknowledgements before mutation and retain dirty state when the working hash differs. Detect with `rg -n require_save_admission crates/ui/fly/ui/src/machine.rs` and inspect the controller dispatch. Category: save state integrity; dimensions: admission, state transitions and projection parity. Regressions authored, unrun. | [Controller](../../crates/modules/rustok-page-builder/admin/src/model.rs), [Fly UI](../../crates/ui/fly/ui/src/machine.rs) |
| `P-FLY-INEXACT-HISTORY-INVERSE` | An asset removal inverse appended a non-tail asset at the wrong position, and a reverse theme rename could rewrite references that predated the original rename. A decoded token inverse also lost raw theme representation. Use exact snapshot history whenever the local inverse cannot restore the original document; test the full document, not only selected fields. Detect with `rg -n invert_command crates/ui/fly/src/command`. Category: history integrity; dimensions: side effects and reversibility. Regressions authored, unrun. | [Fly editor](../../crates/ui/fly/src/command/editor.rs) |
| `P-LOCALE-POLICY-CONSUMER-DRIFT` | Pages rejected conflicting default markers while Translation checked only the declared default. Each application also repeated project identity checks. The host adapter verifies identity once per read and returns language data only. Validate complete snapshots with `policy.validate()?` before filtering enabled entries. Keep default-only legacy handling explicit. Detect owner coupling with `rg 'TenantLocalePolicyPort' crates/modules/rustok-{pages,translation,channel}/src`. Category: localization. Dimensions: projection integrity, isolation, input validation. | [Snapshot validation](../../crates/libs/rustok-api/src/locale.rs), [Owner adapter](../../crates/modules/rustok-tenant/src/ports.rs) |
| `P-PROJECTION-LOCALE-ROW-ORDER` | Product translation and image-alt projections cannot use the first row of an unordered result as their last fallback. Choose requested locale, then configured fallback, then the minimum canonical locale; select the row before reading its value so an explicit null is not replaced. Detect with `git grep -n 'translations.first()' -- crates/modules/*/src`. Category: localization; dimensions: ordering and parity. | [Product projection](../../crates/modules/rustok-product/src/services/catalog/projection.rs) |
| `P-FLY-CANONICAL-LOCALE-COLLISION` | Distinct JSON keys could normalize to the same Fly locale, selecting a value by map order and falsely satisfying required coverage. Reject duplicate canonical identities at authoring and validation, preserve unresolved imported maps, and prevent ambiguous routes from producing inbound or outbound destinations. Share `duplicate_locale_key(values)` and `has_unambiguous_locale(values, locale)` across runtime, coverage and routing. Detect with `rg -n duplicate_locale_key crates/ui/fly/src`. Category: localization integrity; dimensions: identity, branch completeness and projection parity. Regressions authored, unrun. | [Fly locale runtime](../../crates/ui/fly/src/runtime_locale.rs) |
| `P-FLY-TRANSLATION-IDENTITY-SHAPE-DRIFT` | Fly validated trimmed translation IDs but wrote raw IDs and trimmed removal targets, making imported identities unaddressable and potentially deleting a different entry. It also interpreted a non-array catalog as empty on mutation. Validate the stored identity exactly (`valid_translation_id(entry.id.as_str())`), remove by exact identity, and reject malformed catalog shape before writing while preserving opaque array entries. Detect `rg -n 'invalid_catalog_shape\|validate_translation_identity\|retain\(' crates/ui/fly/src/translation.rs`. Category: document integrity; dimensions: identity, preconditions and side effects. Regressions authored, unrun. | [Fly catalog](../../crates/ui/fly/src/translation.rs) |
| `P-REGISTRY-SESSION-SENTINEL-DRIFT` | Registry request paths inferred session-backed identity by excluding only OAuth clients with nil sessions. Reuse the canonical direct grant classifier and reject nil actor/tenant identities before producing authority; share admission across controller and publication/artifact/owner-transfer middleware. Detect `rg -n 'is_registry_session|from_session' apps/server/src/services/registry_principal.rs apps/server/src/middleware/registry_* apps/server/src/controllers/marketplace_registry.rs`. Category: authorization boundary; dimension: principal classification. Source regressions unrun. | [Registry principal](../../apps/server/src/services/registry_principal.rs), [Registry V2 ADR](../../DECISIONS/2026-04-19-registry-v2-clean-contract-without-runtime-compat.md) |
| `P-REGISTRY-PRINCIPAL-SHAPE-DRIFT` | Registry owner transfer accepted `Uuid::nil()` because `is_user()` checked only the principal kind and presence of an optional UUID; persisted principal projection also converted malformed/legacy values to `legacy:unknown`, contrary to the V2 no-runtime-compatibility ADR, while public authority constructors/fields bypassed direct-session admission. Reject nil target IDs, validate canonical principal fields on construction/deserialization, propagate malformed projections as invalid contracts, and seal authority construction behind the direct-session gate. Detect `rg -n 'RegistryPrincipalRef::user|from_json_value|from_auth_context|pub struct RegistryAuthority' apps/server/src`. Category: principal integrity; dimensions: preconditions, authorization and anti-swallowing. Source regressions unrun. | [Registry principal](../../apps/server/src/services/registry_principal.rs), [Marketplace adapter](../../apps/server/src/services/marketplace_catalog_adapter.rs), [Registry V2 ADR](../../DECISIONS/2026-04-19-registry-v2-clean-contract-without-runtime-compat.md) |
| `P-BOOTSTRAP-IDENTITY-CONFLICT-DRIFT` | Default SuperAdmin bootstrap looked up an email before canonical normalization and treated a typed duplicate-email creation result as startup failure. Normalize before side effects; reconcile only the duplicate result against the exact tenant/email outside the failed transaction, with no mutation of the existing identity. Detect `rg -n 'normalize_email|EmailAlreadyExists' apps/server/src/initializers/superadmin.rs`. Category: identity bootstrap; dimensions: normalization and conflict recovery. Source regressions unrun. | [SuperAdmin initializer](../../apps/server/src/initializers/superadmin.rs), [Auth lifecycle](../../apps/server/src/services/auth_lifecycle.rs) |
| `P-CONNECTOR-PREFLIGHT-DRIFT` | Host external Iggy configuration validation accepted values the SDK connection builder rejected and returned unnormalized deployment endpoints. Reuse connector-owned structural validation after resolving secrets; share stored resolution between startup and readiness and return normalized endpoints without reordering failover priority. Detect `rg -n 'validate_connection_settings|resolved_deployment_config' apps/server/src/services/iggy_connector_settings_service.rs crates/modules/rustok-iggy-connector/src/lib.rs`. Category: configuration boundary; dimensions: authority and validation parity. Source regressions unrun. | [Server settings](../../apps/server/src/services/iggy_connector_settings_service.rs), [Connector](../../crates/modules/rustok-iggy-connector/src/lib.rs) |
| `P-IGGY-SDK-SESSION-DRIFT` | DLQ publication, duplicate scans, and position observers each constructed SDK connection strings. They could diverge from the admitted broker's mode, TLS validation, or failover order. Open a dedicated connection with `BrokerSession::connect(&ConnectorConfig::from(config)).await?` and keep offset or partition policy in the requesting transport. Detect SDK construction outside the connector with `rg -n 'IggyClient::from_connection_string' crates/modules/rustok-iggy/src apps/server/src`. Category: connection ownership. Dimensions: configuration admission and failure propagation. | [Connector session](../../crates/modules/rustok-iggy-connector/src/session.rs), [DLQ publication](../../crates/modules/rustok-iggy/src/dlq_publisher.rs) |
| `P-IGGY-INITIAL-ADDRESS-TIMEOUT` | An SDK client retried the first unavailable TCP endpoint indefinitely, preventing the connector from trying healthy addresses later in the same configuration. Bound initial admission with `timeout(ADDRESS_CONNECT_TIMEOUT, client.connect()).await` for each candidate in the configured order. Keep the SDK reconnect policy on the admitted client. Detect with `rg -n 'client\.connect\(\)|ADDRESS_CONNECT_TIMEOUT' crates/modules/rustok-iggy-connector/src`. Category: connection lifecycle. Dimensions: bounded failure and branch completeness. | [Connector](../../crates/modules/rustok-iggy-connector/src/lib.rs), [Broker regression](../../crates/modules/rustok-iggy/tests/integration.rs) |
| `P-QUEUED-STARTUP-SHUTDOWN` | Server context, application router, direct worker, module-work and Workflow cron startup could remain blocked behind a startup mutex after the terminal stop signal; Workflow cron also awaited read-only schema validation without listening for stop. Race unpublished mutex acquisition and read-only preparation against the runtime-owned stop watch using `await_worker_startup_or_stop`; preserve the existing result contract and shutdown drain for published handles. Recheck stop after cancellable child starters before beginning durable provisioning or returning a ready router. Detect `initialization.lock().await` and `initialization.0.lock().await` in startup entrypoints and inspect stop-check ordering. Category: background-worker lifecycle; dimensions: cancellation and admission. Source regressions unrun. | [Bootstrap](../../apps/server/src/services/server_bootstrap.rs), [Worker startup](../../apps/server/src/services/app_lifecycle.rs), [Scheduler](../../apps/server/src/services/app_runtime.rs), [Stop helper](../../apps/server/src/services/stop_handle.rs) |
| `P-MANAGED-OWNER-CONFIG-ALLOWLIST-DRIFT` | A mandatory serving owner remained degraded because its complete independently pinned control-database configuration could not cross the managed native launch allowlist. Share one serving-only validation of the entire explicit credential/identity tuple for initial and successor execution; reject partial tuples and unrelated authority, retain the narrower non-serving candidate allowlist, and let the owner verify its own physical pin and schema. Prove the real stock install with independently provisioned control infrastructure, never preseed its artifact cache or treat degraded as Healthy. Detect with `rg -n 'validate_managed_environment\|RUSTOK_BACKUP_CONTROL_DATABASE_URL' crates/workers/rustok-artifact-node-agent crates/modules/rustok-backup/src`. Category: deployment configuration; dimensions: completeness, authority, readiness. | [Managed launch boundary](../../crates/workers/rustok-artifact-node-agent/src/native_readiness/candidate.rs), [Backup owner](../../crates/modules/rustok-backup/src/module.rs) |
| `P-WORKER-OBSERVABILITY-INVENTORY-DRIFT` | Readiness and metrics independently derived Outbox and remote-executor worker requirements, while lifecycle tests referred to a missing complete inventory or searched the additional-only list. Compose one runtime snapshot with host-mode-aware requirements and consume it from both surfaces; keep cache reconciliation requirements independent of general background-worker admission. Detect `rg -n 'runtime_worker_snapshots\|relay_required\|retention_required' apps/server/src`. Category: runtime observability; dimensions: branch completeness and projection parity. Source regressions unrun. | [Lifecycle](../../apps/server/src/services/app_lifecycle.rs), [Readiness](../../apps/server/src/controllers/health.rs), [Metrics](../../apps/server/src/controllers/metrics.rs) |
| `P-CACHE-INVALIDATION-RESUBSCRIBE-GAP` | Flex's broadcast invalidation supervisor restarted with a fresh receiver but retained cached schemas and fill tokens from the disconnected interval. Clear on consumer/factory failure, then subscribe before clearing again on retry or retained task replacement. Keep the durable generation reconciler and TTL for recovery during the gap. Detect `rg -n -e supervise_field_definition_cache_invalidation -e bus.subscribe apps/server/src/services/field_definition_cache_base.rs`. Regressions authored, unrun. | [Flex cache listener](../../apps/server/src/services/field_definition_cache_base.rs) |
| `P-CACHE-RECONCILIATION-RESTART-WATERMARK` | Flex generation polling rejected a lower durable generation but its supervisor immediately accepted that same lower value when reseeding. Preserve the last applied runtime watermark across retries and retained task replacement; withdraw health and clear cache before backoff on any unexpected exit or panic. Generation zero remains valid at initial startup. Category: worker lifecycle and cache consistency; dimensions: monotonicity, readiness and recovery. Regressions authored, unrun. | [Reconciler](../../apps/server/src/services/field_definition_cache_reconciliation.rs), [Regression](../../apps/server/src/services/field_definition_cache_reconciliation_tests.rs) |
| `P-WORKER-GROUP-SERIAL-ABORT` | On a group drain timeout, the host aborted and joined the first pending task before aborting its peers, allowing dependent cleanup to stall cancellation of the rest of the group. Broadcast abort to all remaining handles before joining any of them; preserve cancellation guards and ordered producer stages. Detect `rg -n 'await_runtime_worker_shutdown_tasks_with_timeout' apps/server/src/services/app_lifecycle.rs`. Category: worker lifecycle; dimension: cancellation ordering. Source regression unrun. | [Worker drain](../../apps/server/src/services/app_lifecycle.rs) |
| `P-SUPERVISOR-SHUTDOWN-PANIC-MASKING` | The Outbox relay supervisor swallowed a child JoinError when shutdown was visible, making a failed admitted pass look like a successful drain. Keep the pass in the supervising task, catch its unwind only for restart, and propagate the original unwind when shutdown prevents recovery. Use the same terminal watch helper at admission and retry waits. Detect `rg -n 'join_next\|catch_unwind\|resume_unwind' apps/server/src/services/event_transport_factory.rs` and inspect stop branches. Category: worker lifecycle; dimensions: ownership and failure propagation. Source regressions unrun. | [Outbox supervisor](../../apps/server/src/services/event_transport_factory.rs) |
| `P-PRIMARY-SUBSCRIPTION-ADMISSION-GAP` | The outbound broadcast bridge accepted sends when only observers remained and subscribed separately from claiming release authority; a later primary could not see historical reservations, and teardown could race a late send. Require a primary subscription on the outbound bus, serialize subscription/open and send/close, refuse replacement until old slot guards drop, and release unread tail after closure with sticky loss evidence. Generic listener buses retain their existing best-effort contract; no replay of discarded events. Detect `rg -n 'subscribe_primary\|close_admission\|with_required_primary' crates/libs/rustok-core/src/events/bus.rs apps/server/src/services/event_bus.rs`. Category: event lifecycle; dimensions: authority, capacity and ordering. Source regressions unrun. | [Bus](../../crates/libs/rustok-core/src/events/bus.rs), [Forwarder](../../apps/server/src/services/event_bus.rs) |
| `P-BACKPRESSURE-OWNER-RELEASE-TOCTOU` | Owner release checked an atomic owner ID before separately decrementing depth, allowing primary preemption between the two; the packed counter also overlapped level bits after exhaustion. Serialize claims, drop and checked decrement under one short synchronous ownership mutex, use allocation-identity tokens retained by stale guards, and release a batch with one saturating depth CAS. Keep tracing outside the fence. This does not transfer historical envelope reservations across subscriptions. Detect `rg -n 'lock_ownership\|release_count\|claim_primary_ownership' crates/libs/rustok-core/src/events/backpressure.rs`. Category: event capacity; dimensions: authority, concurrency and resource accounting. Source regressions unrun. | [Core backpressure](../../crates/libs/rustok-core/src/events/backpressure.rs) |
| `P-CANONICAL-REDIRECT-REPLAY-MUTATION` | SEO's canonical rename listener ignored its source UUID and minted fresh outgoing transitions on each replay, which could undo a later rename. Reserve a tenant/source UUID receipt before redirect mutation in the same transaction as effects and outgoing events, with SQL uniqueness arbitrating duplicates; invalidate cache on committed replay. Do not fabricate receipts for historical delivery or promise ordering of distinct source events. Detect `rg -n 'claim_canonical_redirect_receipt\|auto_redirect_on_canonical_url_changed' crates/modules/rustok-seo`. Category: event durability; dimensions: idempotency and transaction atomicity. Source regressions unrun. | [SEO redirect service](../../crates/modules/rustok-seo/src/services/redirects.rs) |
| `P-ACKNOWLEDGED-CALLBACK-PANIC-ESCAPE` | Concurrent root delivery converted JoinErrors but fail-fast root, sealed invocation, predicates and error hooks could unwind the relay pass instead of settling its failure. Catch module callback unwinds at the acknowledged boundary, return a redacted external refusal, inspect all sealed predicates before effects and await admitted concurrent peers. Do not retry panic inline or mark partial effects successful; durable retry retains identity. Detect `rg -n 'checked_match\|handle_root_handler\|handle_sealed_handler' crates/libs/rustok-core/src/events/contract_delivery.rs`. Category: event durability; dimensions: failure propagation and effect ordering. Source regressions unrun. | [Core delivery](../../crates/libs/rustok-core/src/events/contract_delivery.rs) |
| `P-DISPATCHER-PANIC-SLOT-LEAK` | Broadcast dispatch released backpressure only in normal branches; a predicate panic, fail-fast handler unwind or pre-poll abort stranded the admitted slot, and nested JoinErrors were logged then forgotten. Create one RAII slot guard before spawn, share it with concurrent children, and retain the original panic until all admitted peers and direct deliveries drain. Count exhausted root retries at the common handler boundary. Detect `rg -n 'DispatchSlot\|retain_dispatch_panic\|handle_with_retry' crates/libs/rustok-core/src/events/handler.rs`. Category: event lifecycle; dimensions: cancellation, resource accounting and failure propagation. Source regressions unrun. | [Core dispatcher](../../crates/libs/rustok-core/src/events/handler.rs) |
| `P-DISPATCHER-DIRECT-DELIVERY-DRAIN` | Acknowledged root/sealed delivery ran in the publisher future outside the dispatcher JoinSet, so dispatcher join and registry replacement could precede admitted handler completion. Take a nonblocking shared drain guard before active admission, clone it and the delivery permit into spawned root children, close admission and await the exclusive guard during dispatcher drain, and refuse replacement while old guards remain. Detect `rg -n 'deliver_root\|deliver\(\|request_stop\|delivery_drain' crates/libs/rustok-core/src/events` (inspect direct vs broadcast ownership). Category: event lifecycle; dimensions: admission, cancellation and ordering. Source regressions unrun. | [Core delivery](../../crates/libs/rustok-core/src/events/contract_delivery.rs), [Dispatcher](../../crates/libs/rustok-core/src/events/handler.rs) |
| `P-FORWARDER-LOSS-EVIDENCE` | Broadcast lag and unexpected forwarder unwind could discard an accepted envelope but later tail delivery and an empty queue reported a clean host drain. Record monotonic runtime failure evidence at the loss boundary before releasing slots; preserve it across replacement and repeated drains. Retry ordinary publish failures with the exact envelope, without marking loss. Detect `rg -n 'observe_lag\|catch_unwind\|record_runtime_shutdown_failure' apps/server/src/services/event_bus.rs`. Category: event durability; dimensions: failure propagation and side-effect completeness. Source regressions unrun. | [Forwarder](../../apps/server/src/services/event_bus.rs), [Host drain](../../apps/server/src/services/app_lifecycle.rs) |
| `P-SHUTDOWN-WAITER-OWNS-DRAIN` | Dropping a host shutdown waiter also dropped the ordered drain future and aborted accepted upstream producers; a later waiter could then stop the dispatcher before aborted producers finished. Store a runtime-owned drain JoinHandle under an async mutex, await by mutable reference (`slot.get_or_insert_with(spawn).await`), and clear it only after observing completion. Preserve bounded worker deadlines and monotonic failure evidence for actual task termination. Detect `rg -n 'RuntimeShutdownDrain|shutdown_runtime_workers' apps/server/src/services/app_lifecycle.rs` and check who owns in-flight producer joins. Category: worker lifecycle; dimensions: cancellation, ownership and ordering. Source regressions unrun. | [Worker drain](../../apps/server/src/services/app_lifecycle.rs) |
| `P-UNBOUNDED-POST-ABORT-JOIN` | Runtime workers, Comments TCP connections and the GraphQL WebSocket inbound forwarder could await task reaping indefinitely after requesting abort. Tokio abort is cooperative and an unresponsive task can keep the host shutdown future pending forever. Abort every group member first, then join under a separate bounded grace; release handles still pending after the grace and report that cleanup is not guaranteed. Detect `rg -n 'task\.abort\(\);|handle_mut\(\)\.await' apps/server/src/services/app_lifecycle.rs`. Category: async liveness; dimensions: cancellation and bounded waiting. Fly had the same cooperative cancellation failure: a Fetch implementation or body decoder could ignore abort, keeping the writer or receipt lookup locked until settlement. Race the full transport against request-scoped abort, release logical ownership on cancellation, and permit only read-only reconciliation or an explicit retry of the exact durable envelope. Do not assume a cancelled write did not commit. Regressions authored, unrun. | [Worker lifecycle](../../apps/server/src/services/app_lifecycle.rs), [Server lifecycle contract](../../apps/server/docs/README.md), [Fly browser transport](../../crates/ui/fly/browser/assets/fly-browser.js) |
| `P-FORWARDED-AMBIGUOUS-PARAMETER` | RFC Forwarded selected the first matching parameter and split quoted extension values at delimiters, allowing malformed or ambiguous authority facts. Split the trusted suffix with quote awareness, reject duplicate names and distinguish absent from malformed selectors; reject duplicate direct Host fields in the common resolver. Detect `rg -n 'parse_forwarded_pair|extract_effective_host' apps/server/src/common/request_trust.rs`. Category: HTTP trust boundary; dimensions: authority and branch completeness. Source regressions unrun. | [Request trust](../../apps/server/src/common/request_trust.rs), [Host contract](../../apps/server/README.md) |
| `P-REDIS-REPLY-DIAGNOSTIC-BOUNDARY` | Rate-limit Redis errors included arbitrary backend reply text in the reason propagated to module GraphQL logs. Keep only fixed operation labels and timeout duration; reject unexpected PING without interpolating its response. Detect `rg -n 'redis_with_timeout|unexpected redis rate-limit ping' apps/server/src/middleware/rate_limit_base.rs`. Category: diagnostic safety; dimension: failure branch completeness. Source regression authored, unrun. | [Rate limiter](../../apps/server/src/middleware/rate_limit_base.rs) |
| `P-REDIS-INITIALIZER-QUEUE-DEADLINE` | Rate-limit Redis initialization timed only the initializer closure, leaving queued callers outside their deadline. Apply the deadline to the entire shared OnceCell acquisition; leave failed initialization retryable. Detect `rg -n 'get_or_try_init|redis_with_timeout' apps/server/src/middleware/rate_limit_base.rs` and inspect timeout nesting. Category: async liveness; dimension: order of operations. Source regression unrun. | [Rate limiter](../../apps/server/src/middleware/rate_limit_base.rs) |
| `P-REDIS-EXPIRY-AFTER-FALLIBLE-COMMAND` | Persistent restored rate-limit counters could fail GET or INCR before their TTL was repaired. Repair missing expiry before fallible access, keep existing expiry, and fail closed for corrupt counters. Redis script errors do not roll back prior writes. Detect `rg -n 'PTTL|PEXPIRE|INCR' apps/server/src/middleware/rate_limit_base.rs` and check command order. Category: failure recovery; dimensions: branch completeness and side effects. Real Redis regression unrun. | [Rate limiter](../../apps/server/src/middleware/rate_limit_base.rs) |
| `P-READINESS-RESPONSE-CONTRADICTION` | HTTP readiness normalization could promote a failed HTTP response to success from its JSON status, and public redaction retained metadata for a privileged body. Reject contradictory/unknown readiness states, construct a new aggregate representation and enforce no-store at the shared outer edge. Detect with `rg -n 'normalize_readiness_response|is_observability_auth_path' apps/server/src/middleware`. Category: HTTP security and operational correctness; dimensions: branch completeness and preconditions. Source regressions unrun. | [Readiness gate](../../apps/server/src/middleware/metrics_auth.rs), [HTTP edge](../../apps/server/src/middleware/security_headers.rs) |
| `P-GLOBAL-SETTINGS-FIRST-WRITE-RACE` | Global event profile and Iggy settings selected a singleton before deciding between insert and update; concurrent first saves could hit a duplicate primary key. Use a database upsert on the singleton key, replacing mutable configuration and actor together and preserving creation time. Detect read-before-insert branches on singleton settings. Category: concurrency; dimensions: order of operations and side effects. Source regression unrun. | [Event settings](../../apps/server/src/services/event_delivery_settings_service.rs), [Iggy settings](../../apps/server/src/services/iggy_connector_settings_service.rs) |
| `P-BARE-ENDPOINT-URL-DRIFT` | Iggy endpoint admission parsed a synthetic URL without excluding query/fragment components or zero ports; errors echoed rejected input that might include credentials. Enforce bare host:port, validate nonzero ports and redact invalid input. Detect URL-based host:port validators that omit component checks. Category: input validation and diagnostic safety; dimensions: preconditions and branch completeness. Source regressions unrun. | [Iggy settings](../../apps/server/src/services/iggy_connector_settings_service.rs) |
| `P-PRICE-CALCULATE-BEFORE-LOCK` | Pricing discount apply calculated an unlocked preview, then opened a separate write transaction; intervening Product/Pricing changes could be overwritten. Calculate from the canonical row under the Variant and selected price-list locks and commit the result, event and Product predecessor together. Detect by inspecting `apply_percentage_discount` and `apply_price_list_percentage_discount` for preview calls preceding transaction admission. Category: concurrency and monetary integrity; dimensions: preconditions, calculation, side effects. Regressions authored, unrun. | [Pricing commands](../../crates/modules/rustok-pricing/src/services/pricing/commands.rs), [Pricing queries](../../crates/modules/rustok-pricing/src/services/pricing/queries.rs) |
| `P-CROSS-OWNER-PREDECESSOR-DRIFT` | Direct Pricing base-price writes locked Product Variant without advancing its optimistic predecessor. A stale catalog replacement could overwrite the newer price. Advance the owner clock and exact Index refresh ledger in the same transaction as the dependent write and its existing event. Detect by comparing `rg 'load_variant_for_update_in_tx' crates/modules/rustok-pricing/src/services` against Product predecessor checks and response fields. Category: cross-owner concurrency; dimensions: state, preconditions, atomic side effects. Source regression unrun. | [Pricing](../../crates/modules/rustok-pricing/src/services/pricing/commands.rs), [Product owner](../../crates/modules/rustok-product/src/services/catalog_references.rs) |
| `P-INVENTORY-QUANTITY-PRODUCT-REVISION-DRIFT` | An Inventory-only quantity patch reused the ProductVariant CAS/Index counters and emitted `VariantUpdated`, causing unrelated catalog conflicts and refreshes. Split Product-owned catalog changes from Inventory quantity changes: require the ProductVariant predecessor, schema fence, row write and `VariantUpdated` only for catalog mutations; quantity-only writes use `expected_inventory_quantity` and the Inventory event in the same transaction. Detect by tracing `UpdateVariantInput::has_changes` through `CatalogService::update_variant` and checking whether a quantity-only patch writes `product_variants` or publishes `VariantUpdated`. Category: cross-owner state ownership and concurrency; dimensions: preconditions, state transitions, side-effect completeness and concurrency. DTO regression authored, unrun. | [Variant DTO](../../crates/modules/rustok-product/ports/src/dto/variant.rs), [Catalog command](../../crates/modules/rustok-product/src/services/catalog/commands.rs), [Write boundary](../../crates/modules/rustok-product/docs/write-boundary.md) |
| `P-PRODUCT-PRICING-LIFECYCLE-EVENT-GAP` | Product lifecycle adapter persisted Pricing-owned initial/replacement rows without emitting `PriceUpdated`, leaving price-dependent projections stale. Pass the initiating actor and shared transactional outbox through `ProductPricingPort`; emit validated `PriceUpdated` from persisted exact successor/predecessor amounts in the same transaction. Product/Variant aggregate events cover complete clears and price-row deletion where `PriceUpdated` has no deletion payload. Detect by comparing ProductPricingPort row writes with PricingService event publishing and inspecting the outbox transaction. Category: cross-owner atomic side effects; dimensions: event completeness, actor provenance, projection consistency. Adapter regression authored, unrun. | [Pricing adapter](../../crates/modules/rustok-pricing/src/integrations/product_pricing_port.rs), [Product port](../../crates/modules/rustok-product/src/ports/pricing.rs), [Pricing commands](../../crates/modules/rustok-pricing/src/services/pricing/commands.rs) |
| `P-AUTHORED-MONEY-QUOTE-PARITY` | Product initial/replacement price admission and Pricing single/batch writes accepted excess currency precision while quote resolution refused it. Validate authored base and compare-at amounts using `rustok_core::money::to_minor_units_exact(amount, currency)` before mutation; only computed discounts round. Detect missing admission with `rg 'validate_price_precision\|to_minor_units_exact' crates/modules/rustok-{product,pricing}/src/services` and compare write paths against the resolver. Category: monetary integrity; dimensions: preconditions, calculation and transactional side effects. Source regressions unrun. | [Product admission](../../crates/modules/rustok-product/src/services/catalog/commands.rs), [Pricing bootstrap](../../crates/modules/rustok-pricing/src/services/bootstrap.rs), [Pricing commands](../../crates/modules/rustok-pricing/src/services/pricing/commands.rs) |
| `P-WORKER-OFFSET-DRIFT` | Artifact delivery tenant discovery used offset pagination with a separately sampled total; deleting earlier rows could skip a later active tenant. Use the owner's bounded active-ID query ordered by unique immutable ID with an exclusive cursor and stop on an empty page. Recheck eligibility at effect boundaries; live enumeration is not snapshot isolation. Detect `list_tenants(page` in durable worker enumeration and inspect offset/count dependence. Category: durable worker enumeration; dimensions: concurrency and branch completeness. Owner and host regressions authored, unrun. | [Server adapter](../../apps/server/src/services/artifact_delivery_tenants.rs), [Tenant owner](../../crates/modules/rustok-tenant/src/services/tenant_service.rs) |
| `P-ARTIFACT-GC-TENANT-STARVATION` | A bounded tenant-GC inventory repeatedly selected the first 256 UUIDs. A tenant with a persistent retention hold or more than one per-tenant batch of candidates remained in every page, starving tenants with later IDs. Use an owner-side exclusive UUID keyset cursor retained across passes; preserve it on discovery/snapshot failure, advance after a completed page even if an individual tenant fails, and wrap after a short/empty page. The cursor is process-local; durable candidate rows recover after restart. Owner and host regressions authored, unrun. | [Owner inventory](../../crates/modules/rustok-modules/src/data/gc.rs), [Maintenance worker](../../apps/server/src/services/module_artifact_maintenance.rs) |
| `P-ADMISSION-REVERIFICATION-STARVATION` | Admission reverification scanned at most 8,192 installation rows and returned the first 32 stale candidates on every pass. Persistent verifier errors left those rows stale, while a fresh prefix beyond the scan cap could never be reached. Return the last installation ID examined (not just the last stale candidate), retain that exclusive cursor across passes, advance after a successful scan even when a candidate fails, preserve it on scan error, and wrap when exhausted. The cursor is process-local; durable admission evidence remains authoritative after restart. Owner and host regressions authored, unrun. | [Admission owner](../../crates/modules/rustok-modules/src/installation/mod.rs), [Maintenance worker](../../apps/server/src/services/module_artifact_maintenance.rs) |
| `P-NOTIFICATION-INTAKE-RETRY-PREFIX` | Notifications intake repeatedly selected the oldest bounded page; a full page of retryable errors left all later committed events unreachable. Advance an exclusive chronological owner-provided keyset cursor on successful selection, retain it on query failure, wrap at exhaustion, and leave retryable rows unacknowledged. Store the exact SQLite ordering value rather than reformatting it. Detect with `rg -n pending_outbox_page_after apps/server/src/services/notification_outbox_intake_worker.rs`. Category: queue liveness; dimensions: fairness and retry completeness. Source regression authored, unrun. | [Host worker](../../apps/server/src/services/notification_outbox_intake_worker.rs), [Notifications owner](../../crates/modules/rustok-notifications/src/outbox_intake.rs) |
| `P-REMOTE-REAPER-STOP-ADMISSION` | The remote validation reaper performed an unbounded sequence of independent per-claim transactions but only observed stop between whole sweeps, so a large expired-lease backlog could keep shutdown waiting until forced abort. Race the DB-only pass against the stop watch; committed per-claim transactions remain durable and the current uncommitted transaction is dropped, leaving remaining expired leases for rediscovery. Add a test proving stop cancels an in-flight pass and completed passes still return their result. Category: background-worker lifecycle; dimension: shutdown admission. Host regression authored, unrun. | [Server reaper](../../apps/server/src/services/app_lifecycle.rs), [Remote lease owner](../../crates/modules/rustok-modules/src/governance/remote_runners.rs) |
| `P-FORWARDED-SUFFIX-DECODE` | Host and scheme resolution decoded entire forwarding fields before choosing the authoritative proxy-appended suffix, so opaque bytes in an earlier caller-controlled value invalidated otherwise correct routing and HTTPS facts. Select the rightmost byte segment first, then require ASCII and decode only that segment; retain explicit-header precedence and peer trust. Detect with `rg 'last_forwarded_header_value' apps/server/src/common/request_trust.rs` and check that byte segmentation precedes decoding. Category: HTTP trust boundary; dimensions: preconditions and branch completeness. Source regressions authored, unrun. | [Request trust](../../apps/server/src/common/request_trust.rs), [Host contract](../../apps/server/README.md) |
| `P-CSP-ROUTE-FAMILY-DRIFT` | Prefix-only route classification assigned UI nonce policy to registry mutations and OAuth discovery while denying nonce-backed UI pages with similar names. A path-only `/api` classification also applied `form-action 'none'` to the HTML OAuth authorization/consent endpoints and blocked the GraphQL Playground HTML at `GET /api/graphql`. Match reserved roots at segment boundaries and classify exact document methods separately: OAuth browser methods get an isolated nonce-backed style policy with `form-action 'self'`; the development-only GraphQL Playground gets a nonce-backed bootstrap policy with fixed CDN/font/connect origins and is disabled in production; JSON/token/GraphQL POST methods remain API deny. Verify real nonce equality between rendered HTML and response header, no-store on nonce-bearing documents, and production gating. Detect with `rg -n 'is_api_surface|is_oauth_browser_document|is_graphql_playground_document|api_and_operator_paths_use_strict_csp' apps/server/src/middleware/security_headers.rs`. Category: HTTP security policy; dimensions: preconditions and branch completeness. Regressions authored, unrun. | [Security headers](../../apps/server/src/middleware/security_headers.rs), [OAuth pages](../../apps/server/src/controllers/oauth.rs), [CSP contract](../security/csp-report-only-inventory.md) |
| `P-HTTP-IDEMPOTENCY-HEADER-REPAIR` | Registry and artifact HTTP independently stripped arbitrary leading/trailing quotes before UUID parsing, accepting malformed wire keys as valid durable receipt identities. Use one parser for single optional non-nil UUID headers, allowing bare or exactly paired quotes; require presence only at the registry boundary. Reject duplicates even when equal. Detect with `rg -n 'optional_uuid_header|trim_matches' apps/server/src/controllers`. Category: transport admission; dimensions: identity and preconditions. Regressions authored, unrun. | [Shared parser](../../apps/server/src/common/idempotency.rs), [Registry](../../apps/server/src/controllers/marketplace_registry.rs), [Artifact HTTP](../../apps/server/src/controllers/artifact_http.rs) |
| `P-HTTP-SINGLETON-HEADER-AMBIGUITY` | The CSP collector selected the first Content-Type field, silently accepting conflicting or repeated singleton metadata. At a singleton header boundary, inspect all values and reject duplicates (even equal values) before decoding or performing effects; preserve the endpoint-specific policy for an absent field. Apply the same rule used by UUID idempotency and observability credential parsers, including the cookie-session refresh/logout marker. Detect with `rg -n 'CONTENT_TYPE|SESSION_REQUEST_HEADER' apps/server/src`. Category: transport admission; dimensions: input validation and branch completeness. Source regressions authored, unrun. | [CSP collector](../../apps/server/src/middleware/csp_reports.rs), [Idempotency parser](../../apps/server/src/common/idempotency.rs), [Observability auth](../../apps/server/src/middleware/metrics_auth.rs), [Session marker](../../apps/server/src/controllers/auth.rs) |
| `P-PROTOCOL-CREDENTIAL-ROUTE-DRIFT` | User JWT middleware attempted to decode opaque MCP runtime Bearer credentials before their owner could authenticate them; raw UUID parsing in the MCP management preflight also missed percent-encoded path parameters accepted by the router. Delegate only the exact remote protocol POST routes to owner credential resolution, preserving host authority and tenant routing; match dynamic route shape before typed extraction. Reject duplicate and mixed credential transports rather than choosing a hidden precedence. Detect with `rg -n is_remote_mcp_auth_request apps/server/src` and compare router/middleware path classifiers. Category: authentication and transport admission; dimensions: identity and branch completeness. Source regressions authored, unrun. | [Auth middleware](../../apps/server/src/middleware/auth_context.rs), [MCP preflight](../../apps/server/src/middleware/mcp_scaffold_workspace.rs), [MCP controller](../../apps/server/src/controllers/mcp.rs) |
| `P-HTTP-NOT-FOUND-DIAGNOSTIC-REFLECTION` | Host HTTP error conversion exposed the internal SeaORM RecordNotFound message on both direct and core-wrapped paths. Preserve the 404 category and stable machine code, but emit fixed public text instead of database diagnostics. Detect with `rg -n RecordNotFound apps/server/src/error.rs`. Category: transport confidentiality; dimensions: branch completeness and redaction. Regressions authored, unrun. | [Server error boundary](../../apps/server/src/error.rs) |
| `P-CSP-REPORT-SHAPE-ADMISSION` | Serde struct decoding alone accepted positional sequences and directive-free objects as CSP violations; prefix matching misclassified unrelated directive names. Require an object and a nonblank selected directive before recording telemetry; classify only exact known directive tokens (ignoring legacy source lists) while retaining unknown names as the fixed other label. Detect `rg -n 'parse_violation|selected_directive|normalized_directive' apps/server/src/middleware/csp_reports.rs`. Category: input validation and telemetry integrity; dimensions: preconditions and branch completeness. Source regressions authored, unrun. | [Collector](../../apps/server/src/middleware/csp_reports.rs), [Contract](../security/csp-report-only-inventory.md) |
| `P-JSON-KNOWN-FIELD-AMBIGUITY` | Parsing a transport envelope through `serde_json::Value` collapsed repeated object keys before typed validation. Retain raw JSON until decoding known fields directly; reject duplicate fields and alias collisions before telemetry or other effects, while ignoring unrelated fields. Detect with `rg -n 'from_value|RawValue' apps/server/src/middleware/csp_reports.rs`. Category: transport admission; dimensions: preconditions and branch completeness. Source regressions authored, unrun. | [Collector](../../apps/server/src/middleware/csp_reports.rs), [Contract](../security/csp-report-only-inventory.md) |
| `P-CSP-DISTINCT-WIRE-FIELDS` | Legacy CSP reports can contain both effective and violated directives; treating them as aliases of one Serde field rejected valid reports. Decode independently, prefer the nonblank effective value, and normalize the selected value. Bound the final logged location, including opaque URL schemes. Parser and HTTP regressions authored, unrun. | [Collector](../../apps/server/src/middleware/csp_reports.rs), [Contract](../security/csp-report-only-inventory.md) |
| `P-AUTH-JWT-ALGORITHM-PIN` | Resolve the exact kid in the trusted purpose, then pin verification to that key’s configured algorithm. Access permits RS256 and ES256; link token purposes remain RS256-only. Bind canonical identities, algorithms and cutoffs through durable generations; never fall back, rebind a kid, or resurrect a retired signer. Stage mixed verifier history before changing the access signer. Reject HS256. Source regressions authored, unrun. | [JWT](../../crates/modules/rustok-auth/src/jwt.rs), [Keyring](../../crates/modules/rustok-auth/src/jwt_keyring.rs), [Fence](../../crates/modules/rustok-auth/src/jwt_fence.rs) |
| `P-AUTH-WITNESS-CLOCK-ROLLBACK` | A valid witnessed ledger could be reused after a process restart with a lower authority DB clock. Authenticate the checked time floor in the independent witness, sample after both locks, persist before expiry decisions, preserve it during emergency revocation and recovery, and fence uncertain commits. Source regression authored, unrun. | [JWT witness](../../crates/modules/rustok-auth/src/jwt_fence/witness.rs) |
| `P-AUTH-JWT-AUTHORITY-CAS` | Bind independent JWT identity to every authority read and mutation, not only the pre-CAS read; verify caller root even for generation zero. Static grants cannot overlap different snapshots; observed expiry is terminal for that lease. Source regressions unrun. | [JWT fence](../../crates/modules/rustok-auth/src/jwt_fence.rs), [Authority](../../crates/modules/rustok-auth/src/jwt_fence/authority.rs), [Clock guard](../../crates/modules/rustok-auth/src/jwt_clock.rs) |
| `P-AUTH-HOST-MAC-KEY-SEPARATION` | Host CSRF used a local HMAC implementation with the root secret, and reset binding used an ad hoc secret-prefixed hash. Derive purpose-separated keys with HKDF-SHA256 and use library HMAC-SHA256; version formats and reject old proofs. Source regressions unrun. | [Auth MAC primitives](../../crates/modules/rustok-auth/src/crypto.rs) |
| `P-AUTH-JWT-CSRF-KEY-TIME-BOUNDARY` | Browser confirmation was not session-bound; JWT time conversion could panic on i64-representable oversized TTLs. Bind the MAC to the session, validate the independent host MAC root regardless of RSA JWT material, validate JWT time claims and use checked duration construction. Source regressions unrun. | [OAuth controller](../../apps/server/src/controllers/oauth.rs), [JWT primitives](../../crates/modules/rustok-auth/src/jwt.rs) |
| `P-AUTH-OAUTH-REVOCATION-CLIENT-FENCE` | RFC 7009 verified client credentials before acquiring the app lock but did not revalidate them after concurrent changes. Compare the authenticated snapshot against the locked client before touching token state. Source regression unrun. | [OAuth app service](../../apps/server/src/services/oauth_app.rs) |
| `P-AUTH-OAUTH-AUTHORIZATION-SESSION` | Browser approval persisted consent separately from code issuance, and issuance did not recheck the authorizing direct session. Lock app, subject and session, revalidate the principal, and commit approval with code persistence. Source regressions unrun. | [OAuth authorization service](../../apps/server/src/services/oauth_app.rs) |
| `P-OAUTH-CODE-ISSUANCE-SETTLEMENT` | Authorization-code issuance trusted INSERT RETURNING and cached authority after the final write. Build the expected complete code at database precision and re-read exact scoped code plus previously fenced app/user/session and captured active consent before final clock and commit. Mismatch rolls back browser approval and code issuance together. Detect with `rg -n 'Construct the exact intended code' apps/server/src/services/oauth_app.rs`. Category: authentication; dimensions: credential issuance, consent authority and transaction settlement. SQLite fault regression authored, unrun. | [OAuth app owner](../../apps/server/src/services/oauth_app.rs) |
| `P-OAUTH-CONSENT-TRANSITION-SETTLEMENT` | Consent re-grant/revoke accepted suppressed credential retirement and unverified consent insertion. Snapshot exact outstanding token/code/consent rows under existing owner fences, require affected counts and complete terminal rows, and assert only the intended replacement consent (or none) remains active. Retain the receipt across browser code insertion, allowing only the independently verified new code. Standalone grants also recheck locked app/user. Preserve typed lock failures, terminal evidence and idempotent revoke. Detect with `rg -n 'ConsentSettlement|retire_consent_scope' apps/server/src/services/oauth_app.rs`. Category: authentication; dimensions: credential retirement, consent integrity, transaction settlement. SQLite fault regressions authored, unrun. | [OAuth app owner](../../apps/server/src/services/oauth_app.rs) |
| `P-OAUTH-APP-POLICY-REVOCATION-SETTLEMENT` | OAuth app policy/deactivation changes invalidated credentials with unchecked bulk UPDATE results, allowing a suppressed or rewritten token/code/consent row to survive the policy transition. Under the existing app fence and credential prelocks, snapshot the exact tenant/app target rows, require affected counts, re-read full rows in bounded batches and assert no live token, pending code or active consent remains. Any mismatch rolls back the enclosing app mutation. Detect with `rg -n 'OAuthAppRevocationSettlement|revoke_oauth_app_credentials' apps/server/src/services/oauth_app.rs`. Category: authentication; dimensions: credential revocation, policy integrity and transaction settlement. SQLite trigger regressions authored, unrun. | [OAuth app owner](../../apps/server/src/services/oauth_app.rs) |
| `P-AUTH-OAUTH-REFRESH-ROOT-INTEGRITY` | A referenced refresh row was treated as a family root based on its client, tenant and subject alone, allowing a corrupted descendant or newer row to redefine the absolute lifetime cap. Require non-nil lineage identity, a true self/legacy root, the original authorization-code identity and nondecreasing lineage creation time; reject future root creation and the exact absolute deadline before consumption. Use the same resolver in preflight and locked rotation. Source regressions unrun. | [Token exchange](../../apps/server/src/services/oauth_token_service.rs) |
| `P-AUTH-OAUTH-ISSUANCE-FENCE` | Consent re-grant changed the epoch without invalidating pending authorization codes, and code exchange could persist a refresh token prepared before the app removed its refresh grant. Invalidate scoped pending codes on re-grant and recheck the code epoch and refresh grant under the issuance fence. Source regressions unrun. | [Consent service](../../apps/server/src/services/oauth_app.rs), [Token exchange](../../apps/server/src/services/oauth_token_service.rs) |
| `P-AUTH-LATE-BULK-RELATION-FENCE` | Bulk session UPDATE could wait under user/RBAC locks; OAuth row NOWAIT still allowed an implicit relation-lock wait. Require an owner transaction, reserve PostgreSQL ROW EXCLUSIVE NOWAIT before the exact UUID-ordered FOR UPDATE NOWAIT probe, and keep the scope/exclusion identical to UPDATE. Roll back on contention; SQLite retains its serialized writer. Detect with `rg -n 'lock_bulk_oauth_credentials\|revoke_user_sessions_db_with_connection\|revoke_oauth_token_scope_in_tx' apps/server/src/services`. Exact OAuth family/code replay also shares a single live scope for locking and mutation. Category: concurrency; dimensions: lock order and atomicity. PostgreSQL source regressions unrun. | [Session owner](../../apps/server/src/services/auth_lifecycle.rs), [OAuth owner](../../apps/server/src/services/oauth_token_service.rs) |
| `P-AUTH-SESSION-MUTATION-FENCE` | Direct refresh locked the session but read subject state without the shared mutation fence; bulk revocation did not serialize with login or recheck its authorizing session. Use user-before-session locking, revalidate the digest and current session, and reserve SQLite's writer before history-only reads. Source regressions unrun. | [Auth lifecycle](../../apps/server/src/services/auth_lifecycle.rs) |
| `P-AUTH-REFRESH-RETRY-PROOF` | A committed refresh response could be lost while digest-only history prevented recovery. Do not return a successor to a historical bearer alone; bind the deterministic opaque successor to an independent CSPRNG operation key and exact tenant/session, verify its current digest and history under user/session locks, and preserve the committed deadline on retry. Reject prior candidate digests and distinguish conflict from authentication failure. Detect with `rg -n 'RefreshAlreadyRotated|detect_refresh_reuse_in_tx' apps/server/src/services`. Category: authentication; dimensions: idempotency, state, concurrency. Client integration and runtime evidence pending. | [Auth lifecycle](../../apps/server/src/services/auth_lifecycle.rs), [ADR](../../DECISIONS/2026-11-26-session-refresh-retry-proof.md) |
| `P-AUTH-BFF-REFRESH-PROOF-LOSS` | A process-local refresh promise map could not recover after replica or response loss. Retain an independent CSPRNG seed alongside the refresh credential in one HttpOnly envelope, derive a purpose-separated generation-bound proof, and retry only ambiguous refresh outcomes with identical inputs. Refuse redirects and duplicate cookie names before forwarding; do not clear cookies on unrelated upstream rejection or automatically replay the domain operation. Detect with `rg -n 'refreshRustokSession|rustokRefreshRetryKey' apps/next-admin/src`. Category: authentication; dimensions: idempotency, concurrency, transport. Source regressions authored, mounted verification pending. Treat HTTP 408 as ambiguous alongside network/5xx results, not as a terminal 4xx denial. | [Next Admin BFF](../../apps/next-admin/src/shared/api/auth-server.ts), [Auth ADR](../../DECISIONS/2026-11-26-session-refresh-retry-proof.md) |
| `P-AUTH-BFF-OWNER-REFRESH-EXPIRY` | A fixed BFF cookie lifetime can outlive the persisted refresh credential and restart on delayed responses. Carry the Auth owner's absolute, revalidated refresh deadline in the bearer REST receipt and publish an absolute cookie Expires on every native session path. Missing or elapsed owner evidence cannot establish a new cookie. Category: authentication; dimensions: credential lifetime, response publication and transport parity. | [Auth REST contract](../../crates/modules/rustok-auth/src/rest.rs), [Leptos cookie adapter](../../crates/modules/rustok-auth/ui/src/core/mod.rs) |
| `P-AUTH-SSR-TENANT-AND-CACHE-ADMISSION` | SSR middleware could rotate cookies for assets or prefetch, while Storefront render Owners lacked the Auth provider. Share strict cookie admission and sensitive response propagation, require independently resolved tenant slug/UUID before Storefront exchange, scope rotation to document navigation and explicit native consumers, reject speculative preview GETs and ambiguous or non-navigation Fetch Metadata, and vary public document caching on the admission headers while suppressing conditional revalidation on credential-bearing documents. Mount Auth provider in both render branches; a snapshot is not a backend principal. Source regressions authored, standalone runtime/mounted evidence pending. Category: authentication; dimensions: tenant isolation, routing, cache, ordering. | [Shared SSR adapter](../../crates/modules/rustok-auth/ui/src/ui/leptos/ssr.rs), [Storefront host](../../apps/storefront/src/lib.rs) |
| `P-AUTH-TENANT-HEADER-IDENTITY` | The Auth clients sent the tenant slug only as `X-Tenant-ID`. A backend configured for slug resolution rejected a valid sign-in or refresh. Send `.header(TENANT_HEADER, tenant_slug)` for a slug and add `.header("X-Tenant-ID", tenant_id)` when SSR already resolved a UUID. Detect with `rg -n 'TENANT_HEADER\|X-Tenant-ID' crates/modules/rustok-auth/ui/src/transport`. Category: authentication transport; dimensions: tenant identity and request admission. | [Native adapter](../../crates/modules/rustok-auth/ui/src/transport/native_server_adapter.rs), [Browser cookie adapter](../../crates/modules/rustok-auth/ui/src/transport/cookie_adapter.rs) |
| `P-AUTH-SSR-DOUBLE-ROTATION` | Global SSR middleware could consume a refresh cookie before an explicit Auth server function and then append a stale Set-Cookie over login/logout. Exclude owner auth endpoints from the middleware exchange; preserve explicit handler cookie updates, use the same proof-bound native exchange and mark cookie-bearing responses noncacheable. Access JWT expiry schedules renewal rather than implicit revocation. Category: authentication; dimensions: transition ownership, ordering, expiry. Source regressions authored, runtime pending. | [Admin SSR](../../apps/admin/src/app/auth_ssr.rs), [Auth UI](../../crates/modules/rustok-auth/ui/README.md) |
| `P-AUTH-CONFIRMED-HOST-LOGOUT` | Auth.js signout events could not prevent framework session clearing when Rustok revocation failed. Admit explicit same-origin POST with frozen expected lineage at the host route, never forward generic signout, confirm owner revocation before framework and host cookie cleanup, and require explicit success in the browser. Separate committed credential mutations from logout failures; rejected login must not clear unrelated cookies. Source regressions authored; mounted and partial cleanup recovery remain open. Category: authentication; dimensions: operation ordering, failure semantics, transport admission. | [Host auth](../../apps/next-admin/src/auth.ts), [Logout contract](../../apps/next-admin/src/shared/api/auth-session.ts) |
| `P-AUTH-EXPECTED-SESSION-LINEAGE` | A stale cookie operation could resolve a different session before a client-side identity check, including a historical replay that revokes the wrong lineage. Pass a strict optional expected session ID, check credential ownership under tenant/user/session admission before rotation or reuse revocation, and verify current/previous/history digest ownership for expected logout under the row lock. Preserve cookies on mismatch; bind Next Auth.js and access projections to the same tenant/subject/session. Mobile queued session reads and 401 recovery also re-observe storage after an older in-flight operation rather than inheriting its stale result or failure; a replacement can read or refresh independently, and logout explicitly sends the selected bearer instead of a mutable host-client default. The ID is comparison metadata, not authority. Source regressions authored; mounted verification and noncooperating delivery remain open. Category: authentication; dimensions: identity, transaction admission, failure behavior. | [Lifecycle](../../apps/server/src/services/auth_lifecycle.rs), [Recovery ADR](../../DECISIONS/2026-11-26-session-refresh-retry-proof.md) |
| `P-AUTH-DOCUMENT-SESSION-PINNING` | Next could rebuild an old dashboard under another Auth.js session, while a pre-dispatch lineage rejection left stale tabs actionable. Pin the initial document scope and unmount the shell when observation proves a replacement. Gateway notifications carry only a response state for the original intent, never the replacement ID. Generic conflicts and owner failures are not replacement evidence; require explicit reload without replay. Detect with `rg -n 'DashboardDocumentScope|SESSION_REPLACED|subscribeAdminSessionState' apps/next-admin`. Category: authentication. Dimensions: scope, failure evidence, and recovery. | [Dashboard gate](../../apps/next-admin/src/app/providers/enabled-modules-loader.tsx), [Gateway](../../apps/next-admin/src/shared/api/gateway-server.ts) |
| `P-AUTH-BFF-STALE-SESSION-CONSUMER` | Next Admin Blog, Search and other pages still read a removed Auth.js bearer after the credential moved to path-scoped HttpOnly cookies. Keep route props limited to identity and tenant. Load authenticated data through the same-origin gateway using `graphqlRequest(query, variables, undefined, tenantSlug, { tenantId, expectedSessionId })`. Discard pending read responses when their request or session changes, and clear owner-scoped client state immediately when tenant/session identity changes so the previous tenant's data is never rendered while the next request is pending. Category: authentication. Dimensions: transport, identity and stale response handling. Detect with `rg -n rustokToken apps/next-admin/src`. | [Next session scope](../../apps/next-admin/src/shared/hooks/use-dashboard-session-scope.ts), [GraphQL gateway](../../apps/next-admin/src/app/api/rustok/graphql/route.ts), [Blog dashboard tenant reset](../../apps/next-admin/packages/blog/src/widgets/blog-dashboard-widgets.tsx) |
| `P-AUTH-STALE-BROWSER-PROJECTION` | Serializing only network calls allowed a queued intent or a stale memory projection to cross a cookie identity transition. Hold the shared browser lock through admission and publication, compare the captured start/end epoch before dispatch, invalidate foreign provider projections and publish one epoch-tagged verified memory pair. Require that pair for authenticated native calls; reject refresh subject/tenant/lineage replacement. Source regressions authored; mounted browser and noncooperating server-side admission remain open. Category: authentication; dimensions: identity, concurrency, projections. | [Auth provider](../../crates/modules/rustok-auth/ui/src/ui/leptos/context.rs), [Browser epoch](../../crates/modules/rustok-auth/ui/src/transport/browser_epoch.rs) |
| `P-AUTH-DIRECT-COOKIE-RETRY-COORDINATION` | A JS-inaccessible bearer could not retain a per-generation proof, and independent browser tabs could race login/logout/refresh. Let the cookie endpoint issue one token/seed envelope and derive the proof under its independent seed; relay the same envelope through the Next BFF, reject explicit cookie proof headers and malformed credentials, and use a secure-context origin-wide Web Lock through response parsing and bounded refresh retry. Refuse browser Fetch redirects. This coordinates cooperating network requests, not stale provider identities or noncooperating cookie delivery. Category: authentication; dimensions: retry, concurrency, transport admission. Source regressions authored, mounted verification pending. | [Auth cookie owner](../../crates/modules/rustok-auth/src/crypto.rs), [CSR lock](../../crates/modules/rustok-auth/ui/src/transport/browser_lock.rs) |
| `P-AUTH-ROTATION-HISTORY-LOSS` | Direct sessions overwrote the prior refresh digest at every rotation, losing theft evidence for older generations. Record each outgoing digest transactionally in session-owned history, backfill available evidence, and revoke under the session lock on post-grace replay. Source regressions unrun. | [Auth lifecycle](../../apps/server/src/services/auth_lifecycle.rs), [ADR](../../DECISIONS/2026-11-25-session-refresh-history.md) |
| `P-AUTH-SHARED-THROTTLE-KEY` | REST and GraphQL shared an Auth limiter but used incompatible counter keys, and GraphQL password changes and explicit session revocations were not charged. The Auth namespace uses the same IP-only key across transports, with password changes, logout, single-session and all-other-session revocation included; general API and OAuth dimensions are preserved. Detect `rg -n 'revokeSession|revokeAllSessions|AuthGraphqlSurface' crates/modules/rustok-auth/src/graphql` and compare every credential mutation with the REST admission policy. Source regressions unrun. | [Host middleware](../../apps/server/src/middleware/rate_limit_base.rs), [Auth GraphQL policy](../../crates/modules/rustok-auth/src/graphql/rate_limit.rs) |
| `P-AUTH-RECOVERY-STATE-ABA` | Comparing only an email or password hash permits a previously issued recovery link to become valid again after the account returns to an earlier state. Bind a canonical user ID and monotonic database-owned recovery revision to each signed link; advance on relevant identity or status transitions, recheck under the user lock and in the conditional write, and reject legacy subjects. Detect `rg -n recovery_revision apps/server/src crates/utils/rustok-migrations/src`. Category: authentication; dimensions: identity, time and durable authority. Source regressions unrun. | [Recovery revision ADR](../../DECISIONS/2026-11-26-auth-recovery-revision.md) |
| `P-AUTH-RECOVERY-MAILBOX-FENCE` | Password recovery REST and GraphQL independently prepared email and disagreed on account-dependent signing failures; the confirmation CAS omitted the observed email. One lifecycle request path preserves generic responses, and the confirmation write checks the exact mailbox alongside credential and active status. Regression authored, unrun. | [Recovery service](../../apps/server/src/services/auth_password_reset.rs) |
| `P-AUTH-RECOVERY-POST-LOCK-EXPIRY` | Password-reset and email-verification wrappers discarded authenticated expiry; hashing, database reads and user mutation lock waits could carry a formerly valid token beyond its deadline. Preserve the signed expiry, acquire the existing tenant-scoped mutation fence, and reject expiry at the admission instant before account changes. Email-change confirmation must check expiry after the final mailbox lookup, not before it. OAuth authorization similarly rechecks the locked session and access deadline after consent and code writes; one-shot code CAS uses one admission timestamp for creation/expiry predicates and consumed-at evidence. Recheck newly prepared token deadlines after persistence before commit. Detect with `rg -n lock_user_for_recovery apps/server/src/services`. Category: authentication; dimensions: temporal preconditions and admission. Source regression authored, unrun. | [Auth adapter](../../apps/server/src/auth.rs), [Lifecycle fence](../../apps/server/src/services/auth_lifecycle.rs), [Recovery](../../apps/server/src/services/auth_password_reset.rs), [Verification](../../apps/server/src/services/auth_email_verification.rs), [Email change](../../apps/server/src/services/auth_email_change.rs) |
| `P-AUTH-GRAPHQL-RESPONSE-KEY-ACCOUNTING` | Auth credential throttling counted mutation names once per document, undercharging distinct aliases, and recursively expanded unvalidated fragment graphs. Classify the selected operation by distinct response keys and traverse named fragments once with an explicit worklist. Focused regressions authored, unrun. | [Auth rate-limit policy](../../crates/modules/rustok-auth/src/graphql/rate_limit.rs) |
| `P-FLY-CROSS-DOCUMENT-INTENT` | Browser intents accepted an optional page ID without comparing it to the controller's owning document; a stale/wrong document could pass revision validation. The dispatcher now rejects explicit page scope mismatches before applying any selection or command, and Leptos checks response scope before facade execution. | [Browser dispatcher](../../crates/modules/rustok-page-builder/admin/src/browser_intent.rs), [Leptos runtime](../../crates/modules/rustok-page-builder/admin/src/editor/runtime.rs) |
| `P-FLY-PARTIAL-INTENT` | Page Builder's browser dispatcher applied `selected_component_id` to editor selection before resolving the requested operation. If a later step failed (unknown palette block, duplicate paste, page navigation), it returned an error while retaining the earlier state mutation. The browser-intent boundary now snapshots and rolls back the composed gesture on failure; focused tests authored, unrun. | [Browser dispatcher](../../crates/modules/rustok-page-builder/admin/src/browser_intent.rs) |
| `P-FLY-MIGRATION-PAYLOAD-VALIDATION` | Runtime-context migration reported acceptance for missing required values, mismatched types and failed computed producers; disabling materialization bypassed field validation entirely. Reuse strict preflight severity policy and validate actual fields even in no-materialization mode; compatibility tolerance must not waive payload validity. Owner and adapter regressions authored, unrun. | [Context migration](../../crates/ui/fly/src/context_migration.rs), [Page Builder adapter](../../crates/modules/rustok-page-builder/src/runtime_context_migration.rs) |
| `P-FLY-ACTION-RUNTIME-BOUNDARY` | Accordion target lookup could enter a nested accordion or hide the trigger's own ancestor; slider selection treated earlier visible slides as active and accepted malformed selector combinations; animation lookup accepted inherited object properties; swipe state was global and did not correlate touch identity. Enforce the nearest group, prefer the active marker, validate exactly one selector, check own animation keys, and scope gesture state to the document and touch identifier. A valid tab selection must also clear stale sibling selection even when that sibling's panel is missing. Preflight every exclusive accordion closure before changing any DOM state (reject a closing panel containing the clicked trigger or overlapping the opening panel); reject out-of-range slider indices and ambiguous same-priority slide identities rather than silently selecting a different slide. Detect with `rg -n -e switchTab -e toggleAccordion -e switchSlide crates/ui/fly/browser/assets/fly-actions.js`. Dimensions: bounds, state-transition integrity and side-effect completeness. Node and browser regressions authored, unrun. | [Published action runtime](../../crates/ui/fly/browser/assets/fly-actions.js) |
| `P-FLY-STRICT-DRAFT-GENERATION` | The strict SSR host commits draft context and advances generation even for view-state intents. Treat all strict draft transport requests as serialized receipt-bearing operations except pure receipt lookup, with identical admission before DOM dispatch and POST; never treat a successful HTTP response without the matching committed receipt as current or adopt its state/navigation, require an explicit matching page ID at the server boundary and in the receipt, and require operation IDs plus token/generation for every editable request even if the client omits the strict marker; never resolve across draft namespaces or lose parked conflict revision metadata. Also treat an explicit rendered-binding marker as authoritative even when no session exists, so a read-only Pages view cannot fall back to a stale browser-stored draft token. Source regressions authored, unrun. | [Browser adapter](../../crates/ui/fly/browser/assets/fly-browser.js), [Pages owner dispatch](../../crates/modules/rustok-pages/admin/src/browser_intent.rs) |
| `P-FLY-RECEIPT-RECOVERY-FENCE` | Classic SSR recovery allowed overlapping receipt lookups and retries, trusted a request receipt without checking the active pending envelope, and suppressed peer notifications for persisted writes requiring reload. Serialize recovery, correlate receipts with the exact pending envelope, draft namespace and advancing generation, reject competing writes to a shared recovery slot and clear it only if the original envelope still owns it; preserve peer fences and notify only for clean confirmed revision advances. Server replay must load the draft after observing the committed receipt, not reuse a snapshot taken before receipt lookup. Preflight receipt generation and capacity before external effects while retaining the final atomic CAS; preflight is not a cross-store reservation. Strict saves now persist the prepared working copy and reserve its generation before external I/O; only the matching operation can complete the receipt, and unknown outcomes retain preparation. Durable session reads must use the authoritative backend snapshot; stage candidates privately until CAS succeeds, and never evict unrelated cache entries on replacement. Capacity eviction must not discard a live prepared checkpoint; choose ordinary sessions or fail closed when none can be evicted. Explicit removal must also refuse a live prepared save, check ownership and preparation under the token lock or generation CAS, and never retry a failed delete against a newer generation. The durable cache is invalidated only after authoritative deletion. Detect with `rg -n -e delete_record -e ensure_no_prepared_save -e compare_and_delete crates/modules/rustok-page-builder/admin/src/draft_session.rs`. Preserve the explicit outer save error classification over nested conflict text; transport/decoding failure and failed post-commit observations must remain unknown outcomes, and verify the returned page identity before updating host state. Source regressions authored, unrun. | [Browser adapter](../../crates/ui/fly/browser/assets/fly-browser.js), [Pages SSR dispatch](../../crates/modules/rustok-pages/admin/src/browser_intent.rs) |
| `P-FLY-CAPABILITY-PROJECTION-FENCE` | The UI's public effective capability projection could contain enabled sub-capabilities with edit denied, or exceed the host-evaluated ceiling; direct intent admission trusted that projection. Normalize and intersect with the ceiling at admission, and require effective style permissions for resize handles. Source regressions authored, unrun. | [UI machine](../../crates/ui/fly/ui/src/machine.rs), [Command requirements](../../crates/ui/fly/ui/src/command_capability.rs) |
| `P-FLY-HISTORY-TRANSITION-FENCE` | Undo/redo trusted restored history endpoints and skipped current policy validation; failed contribution installers also mutated active registries before returning an error. Check history endpoint equality and validate the candidate before moving stacks, and stage registry installation until every installer succeeds. Successful document mutations also invalidate retained drag/drop insertion slots; rejected and idempotent commands preserve the interaction. Core and host regressions authored, unrun. | [Editor](../../crates/ui/fly/src/command/editor.rs), [Controller](../../crates/modules/rustok-page-builder/admin/src/model.rs), [Contribution host](../../crates/modules/rustok-page-builder/admin/src/contribution_host.rs) |
| `P-FLY-SNAPSHOT-ORDER-LOSS` | Snapshot diffs reduced ordered collections to single values per ID, hiding pure reordering and earlier duplicate occurrences. A warmed raw-project hash could also hide a reorder. Preserve occurrence positions and payloads using owner identities, and calculate fingerprints from actual documents. Regressions authored, unrun. | [Snapshot diff](../../crates/ui/fly/src/snapshot/diff.rs) |
| `P-FLY-PATCH-VALIDATION-PARITY` | The cached patch path validated only selected local properties and skipped global runtime, form, layout and registered parent/child invariants. A warmed cache could authorize a document rejected by full validation. Mutating commands and the patch-target API now use the canonical project validator; selection-only caching remains. Regressions authored, unrun. | [Command execution](../../crates/ui/fly/src/command/editor.rs), [Validation](../../crates/ui/fly/src/validation.rs) |
| `P-FLY-SPLIT-VALIDATION-BOUNDS` | Page IDs in `PageCommand::Add/Patch` and action/form IDs used narrower local checks instead of the canonical identifier grammar and 128-byte bound; strict authored action URLs also bypassed the 2048-byte rendered-attribute limit. All admission paths now reuse canonical identifier/URL limits, and page-command regressions verify invalid IDs are rejected without partial mutation. | [Page commands](../../crates/ui/fly/src/page.rs), [Action validation](../../crates/ui/fly/src/action/validation.rs), [URL policy](../../crates/ui/fly/src/safe_url.rs) |
| `P-FLY-BASE-PATH-PREFIX-ESCAPE` | Internal page-link `base_path` accepted literal or percent-encoded dot segments and encoded path separators, allowing a generated href to escape its configured prefix after browser URL normalization. Reject dot segments and encoded slash/backslash before materialization; preserve ordinary versioned and percent-encoded path segments. | [Internal page links](../../crates/ui/fly/src/internal_link.rs) |
| `P-FLY-GENERATED-ATTRIBUTE-CASE-DRIFT` | Link, action and form materializers cleared only lowercase keys, while SSR lowercases attribute names and HTML treats them case-insensitively. A stale uppercase HREF, ACTION or METHOD could survive an invalid interaction or compete with the generated contract. Retain only keys that do not match any owned attribute using ASCII case-insensitive equality before validation and regeneration; preserve the imported source. Detect with `rg -n 'GENERATED_INTERACTION_ATTRIBUTES|GENERATED_INTERNAL_LINK_ATTRIBUTES' crates/ui/fly/src`. Category: HTML ownership; dimensions: authority, validation and side-effect completeness. Regressions authored, unrun. | [Internal links](../../crates/ui/fly/src/internal_link.rs), [Action materialization](../../crates/ui/fly/src/action/materialize.rs) |
| `P-FLY-LOCALIZED-ROUTE-SHADOWING` | Outbound page navigation chose a slug by target page alone; a different page could own that slug at higher inbound locale precedence. SSR also rebuilt the catalog from localized metadata, losing authored locale identities. Select the slug through the canonical runtime locale resolver, verify it against the same inbound matcher, and preserve the authored route catalog through rendering. Reject ambiguous or shadowed routes instead of applying a fallback URL. Detect `rg -n 'match_route_entry|slug_for|InteractionRouteCatalog' crates/ui/fly/src`. Category: routing; dimensions: identity, fallback and projection parity. Regressions authored, unrun. | [Localized routes](../../crates/ui/fly/src/localized_route.rs), [Interaction routes](../../crates/ui/fly/src/interaction_route.rs), [Runtime pipeline](../../crates/ui/fly/src/runtime_pipeline.rs) |
| `P-FLY-RESIZE-BOUND-PARITY` | Dioxus pointer and keyboard resize used the unbounded generic policy while Leptos applied the Page Builder dimension cap. Fly also rounded already validated dimensions during CSS serialization, potentially violating fractional bounds or changing a locked aspect ratio. Both host adapters now call `page_builder_resize_policy()` from the shared admin core; the Fly patch serializes the validated finite dimension without a second rounding step. Detect split policies with `rg -n 'ResizePolicy::default\(\)\|page_builder_resize_policy' crates/modules/rustok-page-builder/admin/src`. Category: geometry admission; dimensions: bounds, calculation and cross-adapter parity. Regressions authored, unrun. | [Fly resize](../../crates/ui/fly/ui/src/resize.rs), [Admin core](../../crates/modules/rustok-page-builder/admin/src/core/mod.rs) |
| `P-FLY-RESIZE-ANCHOR-PERSISTENCE` | Both Leptos and Dioxus expose all eight resize handles. The resize preview moves `rect.x/y` for west/north handles to preserve the opposite edge, but `ResizeSession::component_patch` persists only width and height. On commit, flow-positioned elements keep their original top/left and visibly jump away from the preview. The host also uses generic resize bounds without intersecting authored CSS min/max-width/height constraints, so the browser can clamp the committed box independently of the preview. Add a layout-aware position/offset contract for positioned elements, incorporate supported computed min/max constraints, and suppress handles whose anchor cannot be persisted for the current layout; do not blindly write `left/top` or force `position:relative` on arbitrary content. Verify committed DOM geometry against the preview for all eight handles across flow, flex/grid and positioned elements. Detect with `rg -n 'moves_left_edge|moves_top_edge|component_patch|style.insert\("width"|style.insert\("height"' crates/ui/fly/ui/src/resize.rs crates/modules/rustok-page-builder/admin/src/editor/resize_handles.rs`. Category: resize persistence; dimensions: preview/commit parity, layout semantics and anchor preservation. **Open design/implementation item; no safe universal offset mapping yet.** | [Resize core](../../crates/ui/fly/ui/src/resize.rs), [Leptos resize handles](../../crates/modules/rustok-page-builder/admin/src/editor/resize_handles.rs), [Dioxus resize handles](../../crates/modules/rustok-page-builder/admin/src/ui/dioxus_canvas.rs) |
| `P-FLY-RESIZE-GESTURE-SNAPSHOT-FENCE` | Leptos retained a pointer resize session after the canvas page, document revision, project hash, command sequence, selection, measured rectangle or zoom changed; a later pointer-up could apply a stale patch to a different live editor state. Capture that context at pointer-down and revalidate before pointer-move/up, cancelling and releasing capture on drift. Resize handles also need `touch-action:none` so browser panning cannot steal touch gestures. Focused source regression authored, unrun. | [Leptos resize handles](../../crates/modules/rustok-page-builder/admin/src/editor/resize_handles.rs), [Leptos canvas identity](../../crates/modules/rustok-page-builder/admin/src/editor/isolated_canvas.rs), [Dioxus canvas identity](../../crates/modules/rustok-page-builder/admin/src/ui/dioxus.rs) |
| `P-FLY-RESIZE-KEYBOARD-CHORD-INTERFERENCE` | Leptos and Dioxus resize handles consumed modified arrow chords as resize steps, stealing browser/OS shortcuts such as Alt+Left and control/meta navigation. Admit only plain arrow keys (Shift may still increase the resize step); let modified chords continue to their owning shortcut handler. Focused regressions authored, unrun. | [Leptos resize handles](../../crates/modules/rustok-page-builder/admin/src/editor/resize_handles.rs), [Dioxus canvas](../../crates/modules/rustok-page-builder/admin/src/ui/dioxus_canvas.rs), [Keyboard shortcuts](../../crates/ui/fly/ui/src/keyboard.rs) |
| `P-FLY-DERIVED-OVERLAY-CAPABILITY-RESTORE` | Capability refresh hid resize handles when style editing was withdrawn but did not restore visibility when the same selection geometry became editable again. Recompute overlay visibility from the retained selected geometry and effective style capability on every policy/presentation transition. Focused regression authored, unrun. | [UI state machine](../../crates/ui/fly/ui/src/machine.rs), [UI state tests](../../crates/ui/fly/ui/src/tests.rs) |
| `P-FLY-STYLE-INPUT-ADMISSION` | Typed style input accepted non-finite numbers, separated length units, renderer-denied property writes and duplicate normalized names. Share the renderer name policy for writes, preserve legacy removal, require finite numbers and reject conflicting operations before patch construction. Detect with `rg -n -e style_patch -e css_property_allowed crates/ui/fly`. Dimensions: validation, cross-consumer parity and atomicity. Regression tests authored, unrun. | [Fly style input](../../crates/ui/fly/ui/src/style.rs) |
| `P-FLY-SRCSET-TOKENIZATION-PARITY` | Splitting srcset solely on commas admitted descriptor-less candidates whose comma was part of the actual browser URL token. Require a whitespace boundary around the comma after a bare URL, or an explicit descriptor before it; encode literal URL commas. Static publication shares Fly admission, bumps evidence format and checks both registry projections and review contract against the Rust format constants. Detect split grammars with `rg -n 'validate_srcset_candidates' crates/ui/fly crates/modules/rustok-page-builder`. Category: rendering and release evidence; dimensions: admission and validation parity. Source regressions unrun. | [URL policy](../../crates/ui/fly/src/safe_url.rs), [Static policy](../../crates/modules/rustok-page-builder/src/static_publish_policy.rs) |
| `P-FLY-CSS-RESOURCE-TOKEN-MASKING` | SSR and static publication duplicated a substring-based url() scanner and masked text inside quoted image URLs before checking the original resource, allowing URL length admission to differ. Share a quote-aware scanner, validate original resource strings before masking, collect disjoint original ranges in a single source-order scan before masking, reject malformed unquoted URL tokens and deny variable substitution in reflection masks. Bump static policy format and update both registry projections and review contract. Detect `rg -n 'strip_css_resource_references|css_property_may_load_resource' crates/ui/fly crates/modules/rustok-page-builder`. Source regressions authored, unrun. | [Fly renderer](../../crates/ui/fly/src/render.rs), [Static policy](../../crates/modules/rustok-page-builder/src/static_publish_policy.rs) |
| `P-FLY-UNVERSIONED-MUTATION` | The Page Builder browser dispatcher treated an absent revision as an acceptable mutation rather than a missing precondition; a request without a base revision bypassed its optimistic concurrency check. Mutating intents now require the page, revision and project hash captured by the workspace snapshot; a trusted callback must never upgrade an old event by re-reading the live controller. Focused regressions added, unrun. | [Browser intent admission](../../crates/modules/rustok-page-builder/admin/src/browser_intent.rs), [Leptos host adapter](../../crates/modules/rustok-page-builder/admin/src/editor/adapter_workspace.rs), [Dioxus host adapter](../../crates/modules/rustok-page-builder/admin/src/ui/dioxus.rs) |
| `P-FLY-LOCALE-SLUG-IDENTITY` | Locale inference treated a slug as unique when it mapped to one page even though the same slug existed for multiple locales on that page, selecting the first locale by map order. Resolve uniqueness by the `(page_index, locale)` identity and reject ambiguous locale inference; explicit locale precedence remains unchanged. Detect with `rg -n 'fn unique_match|entry.page_index' crates/ui/fly/src/localized_route.rs`. Category: routing; dimensions: identity, ambiguity and fallback. Regression authored, unrun. | [Localized routes](../../crates/ui/fly/src/localized_route.rs) |
| `P-FLY-BROWSER-INDEX-BOUNDS` | JSON u64 page indices were cast to `usize`, silently truncating on wasm32; drop-after used saturating addition and could return an unchanged maximum index. Parse payload page indices with `usize::try_from` and use checked insertion-slot addition, rejecting overflow before mutation. Detect with `rg -n 'as usize|saturating_add\(1\)' crates/modules/rustok-page-builder/admin/src/browser_intent.rs crates/ui/fly/web/src/foundation.rs`. Category: input bounds; dimensions: numeric range, portability and preconditions. Regressions authored, unrun. | [Browser intent](../../crates/modules/rustok-page-builder/admin/src/browser_intent.rs), [Geometry](../../crates/ui/fly/web/src/foundation.rs) |
| `P-FLY-GEOMETRY-HELPER-ADMISSION` | Public rectangle containment relied on callers to prevalidate bounds, so a non-finite rectangle could report a hit even though the drop resolver rejected it. Make public geometry helpers enforce finite points and valid bounds themselves. Detect with `rg -n 'fn contains|has_valid_bounds' crates/ui/fly/web/src/foundation.rs`. Category: geometry; dimensions: preconditions and fail-closed behavior. Regression authored, unrun. | [Geometry primitives](../../crates/ui/fly/web/src/foundation.rs) |
| `P-FLY-IFRAME-PORT-EXHAUSTION` | Iframe sender sequence advancement saturated at `u64::MAX`, allowing a successful post to reuse the same sequence; the real-DOM inline editor also saturated its request sequence and could reuse `u64::MAX` after exhaustion; blank instance IDs and zero-valued initial sequences also weakened bridge identity/monotonicity. Require nonblank normalized identities and nonzero sequences at every Rust decoder, include the document command sequence in canvas identity, revalidate captured page/revision/hash/command-sequence identity and resize snapshots against the live controller/session before handling queued callbacks or completing a resize, and fail before posting or dispatching when checked sequence advancement is exhausted, returning a typed `SequenceExhausted` error for inline editing. Carry the document command sequence in `BrowserIntentEnvelope`, compare it with the live controller before dispatch (required for operation-receipt requests), and refresh browser transport metadata only from confirmed server state so an undo/redo back to the same hash cannot admit an old write. Detect with `rg -n -e 'next_sequence|next_inline_edit_sequence|is_accepted|sequence == 0|current_instance|command_sequence|flyCommandSequence' -e 'saturating_add\(1\)' crates/ui/fly/web/src crates/ui/fly/browser crates/modules/rustok-page-builder/admin/src`. Category: transport protocol; dimensions: identity, monotonicity, stale-event admission and fail-closed behavior. Regressions authored, unrun. | [Iframe bridge](../../crates/ui/fly/web/src/browser_runtime.rs), [Protocol primitives](../../crates/ui/fly/web/src/foundation.rs), [Browser envelope](../../crates/ui/fly/browser/src/lib.rs), [Page Builder dispatch](../../crates/modules/rustok-page-builder/admin/src/browser_intent.rs), [Dioxus envelope](../../crates/ui/fly/dioxus/src/editor.rs), [Inline edit sequence](../../crates/ui/fly/web/src/real_dom_inline.rs) |
| `P-FLY-DOCUMENT-CACHE-INVALIDATION` | Public Fly document mutators updated pages and extension catalogs without invalidating the cached project hash/component index; later revision and lookup reads could observe stale state. Public command writers now invalidate after successful mutation, mutable page access invalidates before returning a borrow, and symbol/theme commands stage changes on a candidate document so validation failures cannot leak partial writes. Indexed mutable access also invalidates before returning a borrow; `ProjectDocument.project` is now private, read access goes through `project()`, and raw writes go through `project_mut()`, which invalidates both caches before exposing a mutable borrow. The former public-field bypass is closed; preserve this privacy boundary and its compile-fail guards. Direct-mutator regressions are authored but unrun. | [Page commands and mutable access](../../crates/ui/fly/src/page.rs), [Document cache boundary](../../crates/ui/fly/src/model.rs), [Catalog writers](../../crates/ui/fly/src/binding.rs), [Context schema](../../crates/ui/fly/src/context_schema.rs), [Dynamic catalogs](../../crates/ui/fly/src/dynamic.rs), [Translations and locales](../../crates/ui/fly/src/translation.rs), [Locale policy](../../crates/ui/fly/src/locale_policy.rs), [Styles](../../crates/ui/fly/src/style_rule.rs), [Theme](../../crates/ui/fly/src/theme.rs), [Symbols](../../crates/ui/fly/src/symbol.rs) |
| `P-FLY-OPAQUE-CHILD-TRAVERSAL` | `ComponentChildren` can be typed nodes or an opaque raw value; using `children()` or array-only traversal as a structural test silently skipped object-valued opaque descendants. This bypassed ID repair/remapping, fragment asset/provider/style collection, symbol child guards and symbol component budgets, and undercounted validation depth/nodes. Traverse the explicit typed/opaque variants, treat a non-null opaque object as one child, recurse through its own `components` value, and use `components.is_empty()` for child-free invariants. Detect with `rg -n 'children\\(\\)\\.is_empty|and_then\\(Value::as_array\\)|get\\("components"\\)' crates/ui/fly/src`. Category: tree integrity; dimensions: traversal completeness, resource bounds and side-effect preservation. Focused source regressions authored, unrun. | [Model](../../crates/ui/fly/src/model.rs), [Validation](../../crates/ui/fly/src/validation.rs), [Fragments](../../crates/ui/fly/src/fragment.rs), [Symbols](../../crates/ui/fly/src/symbol.rs) |
| `P-FLY-PEER-WIRE-ADMISSION-DRIFT` | Peer-write receivers accepted missing sender IDs and disagreed on UTF-8 metadata and envelope size limits, so malformed advisory messages could fence a valid editor. Require structured confirmed-write objects, all four bounded nonblank metadata fields and the same UTF-8 envelope limit before baseline mutation or broadcast; JavaScript must reject only unpaired UTF-16 surrogates, not valid surrogate pairs that encode non-BMP Unicode accepted by Rust; server CAS remains authoritative. Detect `rg -n 'MAX_PEER_WRITE|validPeerWriteMessage|PeerWriteMessage' crates/ui/fly`. Category: browser coordination; dimensions: input bounds and cross-adapter parity. Rust and browser regressions authored, unrun. | [Rust peer channel](../../crates/ui/fly/web/src/peer_write.rs), [Browser adapter](../../crates/ui/fly/browser/assets/fly-browser.js), [Browser regression](../../apps/next-admin/tests/e2e/fly-browser-peer-write.spec.ts) |
| `P-FLY-IFRAME-DRAG-RELEASE-LOSS` | A mouse drag owned by the host could remain armed when the pointer left the iframe because its pointer-up was delivered to the parent document, not the child canvas. Cancel the host drag on iframe `pointerleave`; touch/pen paths that retain pointer capture continue to deliver their normal terminal event. Detect with `rg -n 'pointerleave|drop_requested|cancelDrag' crates/ui/fly/browser/assets/fly-browser.js crates/modules/rustok-page-builder/admin/src/editor/canvas_runtime.js`. Category: drag lifecycle; dimensions: event ownership, cancellation and stale interaction state. Browser regression authored, unrun. | [Browser adapter](../../crates/ui/fly/browser/assets/fly-browser.js), [Runtime regression](../../apps/next-admin/tests/e2e/fly-browser-runtime.spec.ts) |
| `P-FLY-SSR-SELECTION-RESPONSE-DRIFT` | The Page Builder controller cleared selection on page activation, but the classic browser adapter retained its previous component ID and attached it to the next mutation. Reconcile `selected_component_id` from accepted current server responses, dispatch the normal host selection event (including `null`), suppress a redundant select POST for server-originated changes, omit hints for page activation/creation and receipt lookup, and ignore stale IDs on non-component-scoped intents while failing closed for component-targeting commands. Detect with `rg -n 'selected_component_id|this\.select\(' crates/ui/fly/browser/assets/fly-browser.js crates/modules/rustok-page-builder/admin/src/browser_intent.rs`. Category: editor state synchronization; dimensions: authority, stale identity and side-effect completeness. Browser regression authored, unrun. | [Browser adapter](../../crates/ui/fly/browser/assets/fly-browser.js), [SSR controls regression](../../apps/next-admin/tests/e2e/fly-browser-ssr-controls.spec.ts) |
| `P-FLY-SSR-DROP-AXIS-PARITY` | Classic SSR drag-and-drop always interpreted edge zones vertically, so horizontal flex/grid layouts sent `inside` where the Rust hit tester would choose before/after. Carry the computed layout axis and reverse flow in geometry snapshots, map edge positions back to DOM order, render the insertion marker on the matching axis, and use the same 25%/75% thresholds as the Rust resolver. Detect with `rg -n 'dropPosition|drop_axis|drop_reverse|flexDirection|gridAutoFlow' crates/ui/fly/browser/assets/fly-browser.js crates/modules/rustok-page-builder/admin/src/editor/canvas_runtime.js`. Category: geometry and cross-adapter parity; dimensions: layout semantics, identity ordering and visual feedback. Browser regressions authored, unrun. | [Canvas runtime](../../crates/modules/rustok-page-builder/admin/src/editor/canvas_runtime.js), [Browser adapter](../../crates/ui/fly/browser/assets/fly-browser.js), [Runtime regressions](../../apps/next-admin/tests/e2e/fly-browser-runtime.spec.ts) |
| `P-FLY-STALE-INTERACTION-GEOMETRY` | Selection or hover changes left rectangles and resize handles attached to the previous target; document mutations invalidated only insertion candidates. Centralize identity transitions and clear all measured geometry after committed mutations, retaining valid selection IDs and clearing removed or off-page hover IDs. Failed commands preserve the prior snapshot. Detect `rg -n 'set_selected_component|invalidate_document_geometry|SetSelectedOverlay' crates/ui/fly/ui crates/modules/rustok-page-builder/admin`. Category: editor interaction; dimensions: identity, rollback and state synchronization. Regressions authored, unrun. | [Fly state](../../crates/ui/fly/ui/src/state.rs), [Admin controller](../../crates/modules/rustok-page-builder/admin/src/model.rs) |
| `P-FLY-STALE-SAVE-ACK` | Fly UI cleared the dirty bit when a save for an earlier command sequence succeeded even though newer edits had been made in flight; the browser also cleared parked save failures on responses without a clean-state observation. The UI now compares the sequence captured at save start and the browser requires an explicit `dirty: false` before removing a standing failure. SSR and framework consumers must retain the emitted hash and sequence, validate the complete persistence effect (including page, CAS revision and payload) before I/O and complete the exact started attempt on every transport outcome. Inactive completions must not overwrite current session feedback. Focused regressions authored, unrun. | [Fly UI state machine](../../crates/ui/fly/ui/src/machine.rs), [Browser save state](../../crates/ui/fly/browser/assets/fly-browser.js), [Save warning regression](../../apps/next-admin/tests/e2e/fly-browser-save-failure.spec.ts) |
| `P-PRODUCT-PAGED-FILTER-PUSHDOWN` | The native admin grid filtered only the currently loaded server page while pagination totals and owner results still described the full catalog. Column filters now push supported title/status/vendor predicates through the URL into the Product owner before pagination; unsupported product-type/date filters are not exposed. Source regressions are authored but not run. | [Mounted grid](../../crates/modules/rustok-product/admin/src/ui/product_grid.rs), [column contract](../../crates/modules/rustok-product/admin/src/core.rs) |
| `P-PRODUCT-FACET-OPTION-PARITY` | Product's UUID-based option filter admitted archived or unrelated dictionary options while the code-based filter excluded archived options; facet bucket aggregation also emitted those options. Both filter forms and facet aggregation now require matching tenant, attribute, active option and value-assignment ownership. Rust source regressions were authored but not run. | [Product filter](../../crates/modules/rustok-product/src/services/catalog/attribute_filters.rs), [Product facets](../../crates/modules/rustok-product/src/services/catalog/facets.rs) |
| `P-GENERATION-ACK-BEFORE-CACHE-EFFECT` | Tenant cache-generation recovery updated its durable checkpoint without clearing the independent effective-policy cache after missed Pub/Sub generations; ordinary in-order events also acknowledged before applying the cache effect. Recovered gaps now clear all tenant policies before checkpoint, in-order events ack after effects, invalid keys fail conservatively and all listener paths serialize. Tests authored but not run. | [Tenant generation listener](../../apps/server/src/services/tenant_cache_generation.rs), [Effective-policy cache](../../crates/modules/rustok-modules/src/policy_cache.rs) |
| `P-LOCALE-GENERATION-TRANSITION-RACE` | Local, Redis and periodic tenant-locale listeners shared a bounded generation map and readiness flag but could concurrently read, invalidate, acknowledge and update readiness. They now share one async gate across the entire effect/ack/readiness transition. A Tokio contention regression is authored but unrun. | [Tenant locale listener](../../apps/server/src/services/tenant_locale_generation.rs), [Regression](../../apps/server/src/services/tenant_locale_generation_tests.rs) |
| `P-REGISTRY-PUBLISH-GUARD-PARITY` | The outer atomic registry route interceptor only delegated an exact publish path, although its classification/auth policy accepted trailing slash aliases. The outer boundary now uses the same owner path recognizer and the body rewrite drops stale HTTP framing headers; focused tests were authored but not executed. | [Registry route interception](../../apps/server/src/middleware/registry_remote_claim.rs), [Publish policy](../../apps/server/src/middleware/registry_publish_policy.rs) |
| `P-CORS-IMPLICIT-LOOPBACK` | Credentialed production CORS previously trusted a synthesized localhost origin with an empty/invalid allow-list, and mapped a wildcard bind host to the same trusted origin. Production now allows only explicit valid HTTP(S) browser origins; developer bind-host fallback remains local-only. A follow-up found explicit environment entries were still rewritten to loopback before validation; the raw entries now reach the common validator, which rejects non-origin syntax before URL canonicalization. Explicit environment/settings lists now precede development bind hints, and an empty or entirely invalid explicit list cannot activate defaults. Source/regressions are authored but unrun. | [CORS middleware](../../apps/server/src/middleware/cors.rs), [Router composition](../../apps/server/src/services/app_router.rs), [Server docs](../../apps/server/docs/README.md) |
| `P-OAUTH-ISSUER-NORMALIZATION-DRIFT` | Startup and discovery separately accepted issuer URLs whose original syntax was changed by URL normalization. Use the same discovery issuer validator at both boundaries and reject malformed literal authorities and non-root paths before parsing; keep the exact JWT issuer string and the separate JWT-only policy. Test discovery routes with GET, not POST. Category: configuration and protocol correctness; dimensions: authority and preconditions. Source regressions unrun. | [Host](../../apps/server/src/host.rs), [Discovery](../../apps/server/src/controllers/oauth_metadata.rs), [Routes](../../apps/server/src/routes.rs) |
| `P-FLY-IFRAME-ORIGIN-PARITY` | The JS adapter accepted raw origin strings that Rust canonicalized, and Rust parsed malformed authorities and paths normalized away by WHATWG URL parsing. Both now admit only explicit HTTP(S) origins or the opaque sandbox marker, reject non-origin syntax before parsing, and compare canonical origins. Detect split policies with `rg -n 'normalizeExpectedOrigin|normalize_expected_origin' crates/ui/fly`. Rust and mounted browser regressions authored, unrun. | [Rust origin policy](../../crates/ui/fly/web/src/origin.rs), [JS adapter](../../crates/ui/fly/browser/assets/fly-browser.js) |
| `P-RELEASE-SECURITY-MODE-DRIFT` | Host startup enforced production checks for release binaries, but downstream gates trusted only the `RUSTOK_ENV` label. An explicit `staging`/`development` label could therefore weaken HTTPS/JWT/database validation, tenant isolation, cookies, CORS/WebSocket policy, observability, or installer authentication. A later router-composition regression passed the label-only predicate to CORS; the edge stack now uses the shared release-aware production-security mode as well. Retain label-only checks only for non-security environment behavior. | [Host validation](../../apps/server/src/host.rs), [Router composition](../../apps/server/src/services/app_router.rs), [Security mode](../../apps/server/src/common/settings.rs), [Request trust](../../apps/server/src/common/request_trust.rs), [Installer](../../apps/server/src/controllers/installer.rs), [CORS](../../apps/server/src/middleware/cors.rs), [Metrics](../../apps/server/src/middleware/metrics_auth.rs) |
| `P-ACCESS-TOKEN-TENANT-ADMISSION-DRIFT` | Global routes bypass tenant middleware, but the common access-token resolver previously checked only token/subject tenant equality, not live tenant activation. Resolve current tenant existence and activation once in the common credential admission path for every principal; WebSocket revalidation reuses the check. Successful OAuth service tests must persist matching access-token registration rows. Category: authorization; dimensions: preconditions and transport parity. Source regressions unrun. | [Auth resolver](../../apps/server/src/extractors/auth/mod.rs), [Regressions](../../apps/server/src/extractors/auth/tests.rs) |
| `P-TENANT-AUTHORITY-TO-HOST-WRITE` | Tenant-scoped `mcp:manage` previously authorized scaffold apply even though the destination was one process-wide host workspace. Tenant/client binding cannot authorize a host filesystem mutation; require independent `HostAuthority::Manage` at the canonical service boundary and record the host operator separately in the audit event. | [Workspace guard](../../apps/server/src/services/mcp_scaffold_workspace.rs), [MCP management](../../crates/modules/rustok-mcp/src/persistence/service.rs), [Host authority](../../apps/server/src/host_authority.rs) |
| `P-LOCKOUT-PASSWORD-ORACLE` | Login verified the real password hash before checking an active lockout and returned `InvalidCredentials` for a wrong password but `AccountLocked` for a correct one. Because attempts are not incremented during lockout, this exposed an unlimited password-validity oracle. Locked accounts now use the same dummy-hash verification and generic failure as unknown users; the transactional recheck returns the same generic result if a concurrent attempt activates the lock. Regression authored, unrun. | [Auth lifecycle](../../apps/server/src/services/auth_lifecycle.rs), [Server audit record](../../apps/server/docs/README.md) |
| `P-DISPATCHER-SHUTDOWN-REGISTRATION-RACE` | Direct dispatcher and dependent workers, or the Events runtime after its bounded startup barrier expires, could publish after shutdown took the corresponding handle. Check stop and publish under the same runtime-local registration lock used to take that resource. Keep awaited work and unpublished-resource cleanup outside the lock. Product-media also uses a drop-safe reservation. Detect with `rg -n "publish_event_runtime|take_direct_worker_for_shutdown" apps/server/src/services`. Category: runtime lifecycle; dimensions: ordering and cancellation. Source regressions authored, unrun. | [Dispatcher](../../apps/server/src/services/module_event_dispatcher.rs), [Events runtime](../../apps/server/src/services/event_transport_factory.rs), [Shutdown](../../apps/server/src/services/app_lifecycle.rs) |
| `P-EVENT-TRANSPORT-LOSING-INSERT` | An early publisher could construct an Outbox transport before Events admitted the deployment profile. The transactional publisher and the forwarder now look up the registered writer and reject publications while it is unavailable. | [EventBus transport](../../apps/server/src/services/event_bus.rs), [Runtime singleton](../../apps/server/src/services/server_runtime_context.rs) |
| `P-TENANT-ERROR-INPUT-REFLECTION` | Tenant resolution mapped typed errors to public HTTP messages through Display, interpolating raw Host, slug, header names and validator details. Public messages now use fixed bounded text while keeping HTTP status and machine code; a response-level regression is authored but not run. | [Tenant error mapping](../../apps/server/src/middleware/tenant_resolution.rs), [Tenant middleware](../../apps/server/src/middleware/tenant.rs) |
| `P-HTTP-UNBOUNDED-TRACE-CONTEXT` | The outer HTTP span still logged raw client-supplied request/correlation IDs, traceparent and extension methods after URI path bounding. Root-span diagnostics now validate fixed-size UUID/trace IDs and W3C version-00 traceparent, redact other input and bucket nonstandard methods; headers are unchanged. Regression authored but unrun. | [HTTP edge](../../apps/server/src/middleware/http_stack.rs), [Server docs](../../apps/server/docs/README.md) |
| `P-HTTP-PER-ROUTE-CONCURRENCY-QUOTA` | Axum applies Router::layer to individual route services, so Tower ConcurrencyLimitLayer allocated a separate semaphore per route rather than enforcing the configured router-wide quota. Use GlobalConcurrencyLimitLayer, sharing one semaphore across route services; exact upload classification must not discard empty path segments or invent route aliases. Category: HTTP resource management; dimensions: admission and route parity. Cross-route and malformed-path regressions authored, unrun. | [HTTP edge](../../apps/server/src/middleware/http_stack.rs), [Server docs](../../apps/server/docs/README.md) |
| `P-HTTP-ROUTER-TIMEOUT-POLICY-DRIFT` | Composing an HTTP router overwrote process-global timeout atomics used by previously composed routers, allowing tests and co-hosted routers to change each other's request budgets. Capture an immutable pair of bounded request/upload durations in the router-local middleware state; preserve the standalone compatibility entry points separately. Category: HTTP runtime configuration; dimensions: state ownership and deadline consistency. Router-isolation and upload-budget regressions authored, unrun. | [HTTP edge](../../apps/server/src/middleware/http_stack.rs), [Server docs](../../apps/server/docs/README.md) |
| `P-HTTP-RAW-PATH-TRACE` | Edge tracing and metrics-auth/rate-limit debug diagnostics emitted user-controlled URI path segments even though HTTP metrics were already route-template bounded. The root HTTP trace, metrics-auth, rate-limit, tenant, auth-context, channel, locale, security-header and registry authorization middleware use one fixed `trace_path_family` vocabulary; the 404 fallback and embedded-admin rewrite failure diagnostics now follow the same rule. Request dispatch and policy matching retain the original URI. Registry method diagnostics also use a fixed method family. Regression is authored but unrun. | [HTTP edge](../../apps/server/src/middleware/http_stack.rs), [Route fallback](../../apps/server/src/routes.rs), [Application router](../../apps/server/src/services/app_router.rs), [Metrics auth](../../apps/server/src/middleware/metrics_auth.rs), [Rate limit](../../apps/server/src/middleware/rate_limit.rs) |
| `P-QUERYRESULT-DECODE-ORDER` | The poison receipt claim-failure fallback shadowed its raw SQL `QueryResult` with a decoded neutral receipt and then passed the decoded type to an expiry helper requiring the SQL row. Read the derived SQL-only expiry before decoding, retain a narrow source-order regression guard; compile verification remains maintainer-run. | [Receipt store](../../crates/modules/rustok-iggy-connector/src/consumer_poison_receipt.rs), [Source guard](../../scripts/verify/verify-iggy-consumer-poison-receipts.mjs) |
| `P-DLQ-OBSERVER-SINGLE-OWNER` | Physical Event DLQ duplicate-alert scanner and telemetry companion could overwrite each other's shutdown-visible lifecycle independently of stop. They now share a registration mutex acquired by shutdown before snapshot; exited tasks emit a stable diagnostic instead of silently returning and are retained for join accounting. No-task modes keep their existing semantics; source tests are authored but unrun. | [Scanner](../../apps/server/src/services/event_dlq_duplicate_alert_observer.rs), [Telemetry companion](../../apps/server/src/services/event_dlq_duplicate_alert_observability.rs), [Shutdown](../../apps/server/src/services/app_lifecycle.rs) |
| `P-DLQ-OBSERVER-INFLIGHT-STOP` | The physical DLQ observer checked stop between polls but awaited broker connection and read-only scans without cancellation, so a stalled broker could force host abort and leave the last alert evaluation visible. Supervise the cancellable read-only loop with the shared stop watch, retain the runtime publisher outside the cancelled future, and clear its evaluation on exit. No broker offset or acknowledgement is persisted. Host regression authored, unrun. | [Observer](../../apps/server/src/services/event_dlq_duplicate_alert_observer.rs), [Read-only owner contract](../../crates/modules/rustok-iggy/docs/dlq-duplicate-alert-server-observer.md) |
| `P-OBSERVER-LIFECYCLE-OWNERSHIP` | Social Graph position/poison observers used a check-then-spawn registry check, allowing duplicate tasks to overwrite a shutdown handle; retained finished handles also produced false idempotent success. Both observers now reserve startup atomically, reject exited handles and reject stop-time admission; shutdown also waits on their shared registration lock before taking handles. Regression tests are authored but unrun. | [Poison observer](../../apps/server/src/services/social_graph_index_poison_observer.rs), [position observer](../../apps/server/src/services/social_graph_index_position_observer.rs), [runtime reservation](../../apps/server/src/services/server_runtime_context.rs) |
| `P-DLQ-AMBIGUOUS-PUBLISH` | The neutral poison receipt allowed automatic takeover of expired `publishing` leases, while Forum Search and Social Graph retried external DLQ sends after ambiguous transport errors. The connector now retains ambiguous claims and reports `ReconciliationRequired` on expiry; server workers leave their offsets uncommitted for evidence-based reconciliation. Source/regression changes are authored but unrun. | [Poison receipt](../../crates/modules/rustok-iggy-connector/src/consumer_poison_receipt.rs), [Forum Search consumer](../../apps/server/src/services/forum_search_contract_consumer.rs), [Social Graph consumer](../../apps/server/src/services/social_graph_index_worker.rs), [Recovery decision](../../DECISIONS/2026-11-12-durable-side-effect-recovery.md) |
| `P-WORKER-SHUTDOWN-ADMISSION` | Comments source-retry handoff checked shutdown only outside a bounded multi-claim cycle; Notifications candidate/fanout could begin a new durable action after an async policy check; three broker consumers could process a delivery selected concurrently with shutdown. The host now rechecks stop between durable claims and after policy observation, without cancelling an already claimed operation. Source-level fix and regression authored, unrun. | [Comments handoff loop](../../apps/server/src/services/comments_provider_runtime_keyring_schedule_audit_handoff_worker_source_retry.rs), [stop admission](../../apps/server/src/services/stop_handle.rs), [broker consumer](../../apps/server/src/services/social_graph_index_worker.rs), [candidate worker](../../apps/server/src/services/notification_candidate_worker.rs), [fanout worker](../../apps/server/src/services/notification_fanout_worker.rs) |
| `P-COMMENTS-HANDOFF-RETRY-BYPASS` | The public no-budget Comments audit handoff claim/publish shortcuts selected source rows outside the retry-ready query, allowing deferred and dead-letter rows to be claimed despite the worker's recovery policy. The shortcuts now take a bounded attempt budget and share retry-ready selection; publication also fences dead-letter state. Focused SQL-source tests were authored but not run. | [Handoff](../../apps/server/src/services/comments_provider_runtime_keyring_schedule_audit_handoff_postgres.rs), [Retry-ready selection](../../apps/server/src/services/comments_provider_runtime_keyring_schedule_audit_handoff_retry_ready.rs), [Server runtime](../../apps/server/docs/README.md) |
| `P-WORKER-STOP-TIME-READY` | The common worker liveness helper accepted a retained live task as a successful repeated startup even after process shutdown had signaled its drain. The helper now rejects post-stop readiness while preserving the join handle; a Tokio regression was authored but not run. | [Runtime context](../../apps/server/src/services/server_runtime_context.rs), [Shutdown signal](../../apps/server/src/services/stop_handle.rs) |
| `P-INDEX-WORKER-MISSING-EXTENSIONS-PANIC` | Product Index refresh's public worker starter used the panic-on-missing runtime extension accessor, unlike its other explicitly fallible dependencies. The starter now returns a configuration error; a missing-context regression is authored but not run. | [Product Index worker](../../apps/server/src/services/product_index_refresh_worker.rs), [Runtime context](../../apps/server/src/services/server_runtime_context.rs) |
| `P-LEPTOS-MISSING-HOST-CONTROL` | Events and Iggy Connector native endpoints assumed every Leptos host supplied `HostRuntimeContext`. The standalone host can mount the same package without that context. After validating request authority, use `use_context::<HostRuntimeContext>().and_then(|host| host.shared_get::<Control>()).ok_or_else(unavailable)?`. Detect assumptions with `rg -n 'expect_context::<rustok_api::HostRuntimeContext>' crates/modules/*/admin/src/transport`. Category: host composition. Dimensions: preconditions and error propagation. | [Events adapter](../../crates/modules/rustok-events-module/admin/src/transport/native_server_adapter.rs), [Iggy adapter](../../crates/modules/rustok-iggy-connector/admin/src/transport/native_server_adapter.rs) |
| `P-UI-GRAPHQL-RELATIVE-ENDPOINT` | Events and Iggy Connector passed the raw `/api/graphql` path to a Reqwest client that requires an absolute URL, so CSR requests could fail before dispatch. Use `execute(&graphql_url(), request, token, tenant, locale)` to resolve the browser origin or configured API endpoint. Detect candidates with `rg -n 'GRAPHQL_ENDPOINT' crates/modules/*/admin/src/transport`. Category: UI transport. Dimensions: endpoint preconditions and downstream dispatch. | [Events adapter](../../crates/modules/rustok-events-module/admin/src/transport/graphql_adapter.rs), [Iggy adapter](../../crates/modules/rustok-iggy-connector/admin/src/transport/graphql_adapter.rs), [GraphQL client](../../crates/ui/rustok-graphql/src/lib.rs) |
| `P-LEPTOS-REUSABLE-SHOW-CHILDREN` | The RBAC role editor and delete dialog moved owned translations into nested children, so Leptos could call their render closures only once and the browser build failed with `E0525`. Hold stable translations in `StoredValue::new(label)` and use `label.get_value()` in nested children. Detect by compiling the affected CSR package and inspecting `E0525` on `Show` children. Category: UI composition. Dimensions: repeatable rendering and build preconditions. | [RBAC role dialogs](../../crates/modules/rustok-rbac/admin/src/ui/leptos.rs) |
| `P-AUTH-RETENTION-EMAIL-CHANGE-OMISSION` | Pending mailbox-change challenges were cleaned only when another request was issued in the same tenant, leaving expired address pairs and token hashes indefinitely in inactive tenants. Include expired challenges in the existing transactional auth retention sweep, using the same expiry predicate as issuance and reporting committed per-table counts. Preserve live requests. Source regressions authored, unrun. | [Auth retention](../../apps/server/src/services/auth_retention.rs), [Worker](../../apps/server/src/services/app_lifecycle.rs), [Email change](../../apps/server/src/services/auth_email_change.rs) |
| `P-AUTH-RETENTION-CLOCK-BYPASS` | Destructive Auth cleanup used unchecked wall time and the CLI bypassed the worker's session-history horizon. Share one owner transaction, corroborate bounded host/database time before deletes and commit, keep a fixed conservative cutoff, preserve recent replay evidence, and reject CLI dry-run. Process-local clock latch is not durable time authority. Source regressions unrun. | [Auth owner](../../crates/modules/rustok-auth/src/retention.rs), [CLI](../../crates/modules/rustok-auth/cli/src/lib.rs) |
| `P-AUTH-APPLICATION-CLOCK-BYPASS` | Credential paths relied on host time while retention corroborated application DB time independently. Share a bounded application-clock observer; check OAuth expiry and replay classification, locked grants/rotation/recovery and pre-commit, and common access admission. Retain host timestamp semantics and a local post-commit fence without new DB I/O. Independent JWT authority and explicit revocations stay separate. Source regressions unrun. | [Application clock](../../crates/modules/rustok-auth/src/application_clock.rs), [OAuth exchange](../../apps/server/src/services/oauth_token_service.rs) |
| `P-AUTH-DIRECT-ISSUANCE-CLOCK-DRIFT` | Direct session creation, lockout and refresh used uncorroborated time; future rotation evidence could classify as theft, and response access TTL ignored the signed deadline. Sample the shared application clock at locked mutation and commit boundaries, reject future rotation evidence without revoke, bound signed access by the session and recompute both response lifetimes after commit. Source regressions unrun. | [Lifecycle](../../apps/server/src/services/auth_lifecycle.rs), [JWT](../../crates/modules/rustok-auth/src/jwt.rs) |
| `P-AUTH-FAILED-LOGIN-SETTLEMENT` | Failed-login bookkeeping committed after UPDATE without re-reading the account, so a SQLite AFTER trigger or database rewrite could leave the failure counter or lockout deadline unchanged while the login path reported an ordinary credential rejection. Construct the exact expected recovery state, clear expired lockout markers, read it back under the same transaction and abort if the count, deadline or account identity differs. Detect with `rg -n 'register_failed_login_attempt|verify_recovery_user_settlement' apps/server/src/services/auth_lifecycle.rs`. Category: authentication lifecycle; dimensions: side-effect completeness, state transition integrity and concurrency. SQLite regression authored, unrun. | [Auth lifecycle](../../apps/server/src/services/auth_lifecycle.rs) |
| `P-RETENTION-FAILURE-DAILY-BACKOFF` | Auth retention reused its once-daily success interval after a transactional purge failed, delaying recovery from transient storage failures by 24 hours. Failed purges now retry in 15 minutes and log bounded failure facts; the success cadence is unchanged. A focused delay regression was authored but not run. | [Auth retention worker](../../apps/server/src/services/app_lifecycle.rs), [Transactional purge owner](../../apps/server/src/services/auth_retention.rs) |
| `P-OUTBOX-RETENTION-FAILURE-CADENCE` | Outbox retention treated a failed prune as an empty successful sweep and slept for its configured interval (up to 24 hours), so a transient PostgreSQL outage could stall cleanup for a day. The supervisor now chooses a bounded ≤60-second retry only on failure and retains successful/batch-exhausted cadence, with an unrun regression. | [Outbox retention worker](../../apps/server/src/services/outbox_retention_worker.rs), [Server runtime](../../apps/server/docs/README.md) |
| `P-PAGES-PROCESS-GLOBAL-EVENT-DEDUPE` | Pages invalidation shared one process-global success ledger across independent `CacheService` generation stores. A second host/runtime with the same event ID could skip its own required generation bumps and fail duplicate receipt validation. A generation-store-owner-scoped weak registry now prevents cross-context suppression without constructing a cache value backend; separate-owner, concurrent-port and zero-backend-construction regressions are authored but unrun. | [Pages cache adapter](../../apps/server/src/services/pages_cache_invalidation.rs), [CacheService backend](../../crates/modules/rustok-cache/src/service.rs) |
| `P-READINESS-EARLY-WORKER-SNAPSHOT` | Readiness captured required worker liveness before asynchronous dependency/module checks, so a worker terminating during slow I/O could leave a stale healthy result in the final response. Sample the canonical runtime worker and cache reconciliation inventories after awaited checks, then sample bootstrap, JWT and shutdown gates before aggregating. Category: runtime readiness; dimensions: temporal observation and state transitions. Detect `rg -n 'run_readiness_checks|check_runtime_workers|check_cache_reconciliation_workers' apps/server/src/controllers/health.rs`. Source regression authored, unrun. | [Readiness](../../apps/server/src/controllers/health.rs), [Health contract](../../apps/server/docs/health.md) |
| `P-READINESS-DEADLINE-CRITICALITY` | An outer timeout discarded completed dependency observations and returned 503 even when only optional checks were unfinished. Keep one deadline and bounded collector, admit checks that can gate readiness first, retain completed results, and classify each cancelled check using its declared criticality. Never report an unobserved required check as healthy. Detect `rg -n 'PendingReadinessCheck|run_readiness_checks' apps/server/src/controllers/health.rs`. Category: runtime readiness; dimensions: deadline, admission priority and failure semantics. Source regressions authored, unrun. | [Readiness](../../apps/server/src/controllers/health.rs), [Health contract](../../apps/server/docs/health.md) |
| `P-HOST-SHUTDOWN-READINESS-GAP` | Readiness treated shutdown as a worker lifecycle signal only; registry-only and worker-disabled surface hosts could continue reporting HTTP 200 after shutdown admission had closed. An unconditional critical shutdown check now samples the stop flag after dependency probes for all host modes; a registry-only source regression was authored but not run. | [Health readiness](../../apps/server/src/controllers/health.rs), [Stop handle](../../apps/server/src/services/stop_handle.rs) |
| `P-RUNTIME-SHUTDOWN-FALSE-SUCCESS` | Runtime shutdown helpers logged barrier and join failures, then returned unit; the executable could report clean shutdown after forced worker abort or an incomplete drain. Record failed stages monotonically in the runtime, distinguish deliberately cancelled read-only listeners from cooperative workers, continue all ordered drain stages, and propagate failure without replacing an earlier host error. Detect `rg -n 'shutdown_runtime_workers|await_runtime_worker_shutdown' apps/server/src`. Category: runtime lifecycle; dimensions: completion and failure propagation. Source regressions authored, unrun. | [Runtime lifecycle](../../apps/server/src/services/app_lifecycle.rs), [Host](../../apps/server/src/host.rs) |
| `P-HTTP-EXECUTOR-UNOBSERVED-FAILURE` | Hyper executor joins were sampled only at subsequent spawn or shutdown, task join errors were logged without failing transport, and residual executor work was unconditionally aborted after connection drain. Make the serving future the sole continuous join consumer, including during socket accept backoff. Delay only the accept branch, stop admission on unexpected join failure, preserve the first failure, and share one graceful deadline across connections and executor tasks before forced abort. Keep ordinary peer protocol/IO errors local. Detect `rg -n 'ScopedExecutor|next_finished|drain_transport' apps/server/src/host/transport.rs`. Category: transport lifecycle; dimensions: supervision and cancellation. Source regressions authored, unrun. | [Managed transport](../../apps/server/src/host/transport.rs) |
| `P-HTTP-FIRST-REQUEST-DEADLINE-ORDER` | A biased select polled Hyper ahead of the first-request deadline, allowing an expired connection to be driven when the socket and timer were both ready. Observe stop and an existing dispatch first, then compare the monotonic clock with the deadline before polling an undispatched connection. Keep a timer to wake idle connections. Detect with `rg -n 'wait_for_first_request|http_first_request_timeout' apps/server/src/host/transport.rs`. Category: transport lifecycle; dimensions: deadline and admission ordering. Source regressions authored, unrun. | [Managed transport](../../apps/server/src/host/transport.rs), [Transport ADR](../../DECISIONS/2026-12-01-managed-http-transport.md) |
| `P-REGISTRY-ONLY-GRAPHQL-COMPOSITION` | Catalog-only bootstrap built an unmounted GraphQL schema and started Flex cache tasks, while readiness skipped them and Prometheus required them. Worker mode also built an unserved schema solely to obtain provider side effects. Represent schema absence explicitly in both non-serving modes, reject direct schema initialization before side effects, and require a schema only for serving routers. Worker retains its host capability snapshot but does not start GraphQL-owned Flex/SEO cache services; readiness and Prometheus must use the same serving-profile predicate. Category: runtime composition; dimensions: mode isolation, side effects and observability parity. Detect `rg -n 'init_graphql_schema|field_definition_cache_generation' apps/server/src/services`. Source regressions authored, unrun. | [Bootstrap](../../apps/server/src/services/app_runtime.rs), [Schema](../../apps/server/src/services/graphql_schema.rs), [Inventory](../../apps/server/src/services/app_lifecycle.rs) |
| `P-BOOTSTRAP-PROVIDER-IDENTITY-DRIFT` | Standalone application bootstrap skipped deployment provider selection performed by router bootstrap, while GraphQL also created Commerce/Media/Storage/Alloy providers and started Flex/SEO reconciliation, and module-work independently attached Commerce providers. Consumers could therefore capture different provider snapshots and transport initialization owned worker side effects. Select deployment providers in the common manifest-validated runtime operation, finalize extensions, compose one `SharedHostRuntimeContext` once, and let GraphQL and module work consume clones; initialize serving-only cache services explicitly in host bootstrap. Detect `rg -n 'attach_commerce_provider_registries|attach_forum_media_asset_read_provider|init_graphql_schema' apps/server/src/services`. Category: bootstrap and composition; dimensions: entrypoint parity, provider identity and transport independence. Source regressions authored, unrun. | [Runtime bootstrap](../../apps/server/src/services/app_runtime.rs), [Extension builder](../../apps/server/src/services/module_event_dispatcher.rs), [GraphQL](../../apps/server/src/services/graphql_schema.rs) |
| `P-BOOTSTRAP-SETTINGS-AUTHORITY-SPLIT` | Router composition accepted separate effective settings and authentication context even though the runtime owns immutable settings and workers; later router calls could also substitute the raw host document. Treat explicit settings as a consistency assertion, consume the canonical settings Arc, reject foreign auth context and mismatched rate-limit trust policy, and bind the raw snapshot once without logging credential values. Detect `rg -n 'require_matching_settings|bind_router_settings_snapshot|same_runtime' apps/server/src/services`. Category: runtime composition; dimensions: authority and identity consistency. Source regressions authored, unrun. | [Runtime context](../../apps/server/src/services/server_runtime_context.rs), [Router](../../apps/server/src/services/app_router.rs) |
| `P-STATIC-SETTINGS-PACKAGE-AUTHORITY` | Ordinary settings edits, reviewed writes and enablement resolved schemas from workspace manifests even when serving from an immutable build. A modified checkout could supply different bounds or defaults, and a release image without package files could reject fresh edits. Resolve the exact package from the serving registry with `registered_module_settings_schema(registry, slug)` and validate it using the installer parser. Preserve the distinction between an empty schema and unavailable evidence. Detect runtime filesystem lookups with `rg -n "ManifestManager::module_settings_schema" apps/server/src/services`. Category: release authority. Dimensions: preconditions and identity consistency. | [Package resolver](../../crates/modules/rustok-distribution/src/static_settings.rs), [Lifecycle adapter](../../apps/server/src/services/module_lifecycle.rs) |
| `P-STATIC-SETTINGS-RECEIPT-SCHEMA` | Normalizing a retry with the new release can change defaults or reject a previously admitted value before receipt lookup. Bind immutable normalization evidence to the original owner operation and call `observe_receipt` with the command normalized under that evidence. A separate check of desired rollout state can also go stale before commit. Call `lock_and_check_at` in the write transaction with the admitted rollout revision. Detect the owner boundaries with `rg -n 'prepare_static_settings\(|lock_and_check_at\(' crates/modules/rustok-modules/src`. Category: command identity and rollout fence. Dimensions: preconditions, ordering and concurrency. | [Settings writer](../../crates/modules/rustok-modules/src/lifecycle_writer.rs), [Rollout state](../../crates/modules/rustok-modules/src/distribution_rollout.rs) |
| `P-STATIC-SETTINGS-MATERIALIZATION` | Enablement can silently add a new default to a retained document when the owner only checks that normalization succeeds. Persist `settings_schema_digest` with each validated document and require `normalized == settings` for tracked values before a hook. An explicit settings edit can materialize the new document. Detect with `rg -n 'settings_for_enablement|normalized != settings' crates/modules/rustok-modules/src/executor.rs`. Category: durable settings. Dimensions: preconditions, integrity and side effects. | [Enablement](../../crates/modules/rustok-modules/src/executor.rs), [Settings store](../../crates/modules/rustok-modules/src/operation_store.rs) |
| `P-DURABLE-WORKER-HANDLE-REPLACEMENT` | Artifact maintenance reconnect removed live handles during readiness sampling and replaced terminated handles after logging their join failure; SEO delayed target-registry validation until after spawn. Observe retained durable handles in place under the startup gate, reject terminal handles while preserving join evidence, and prepare the actual configured worker service before spawning the worker group. Detect `rg -n 'artifact_maintenance_running|prepare_seo_worker_service|published_worker_running' apps/server/src/services/app_lifecycle.rs`. Category: worker lifecycle; dimensions: startup, readiness and failure ownership. Source regressions authored, unrun. | [Runtime lifecycle](../../apps/server/src/services/app_lifecycle.rs) |
| `P-WORKER-REQUIREMENT-FROM-HANDLE` | Consumer readiness derived required status from handle existence, so failed or incomplete startup could appear disabled. The Comments TCP listener was also checked in the general background-worker set even though serving-only hosts can run it; SEO health and metrics duplicated the same leg inventory. Record monotonic typed composition requirements before publishing tasks, and consume one worker inventory in both observers. Do not equate finite repair completion with perpetual consumer failure. Detect `rg -n 'runtime_worker_required|require_runtime_worker|runtime_worker_snapshots' apps/server/src`. Category: worker lifecycle; dimensions: readiness and observability authority. Source regressions authored, unrun. | [Runtime lifecycle](../../apps/server/src/services/app_lifecycle.rs), [Runtime context](../../apps/server/src/services/server_runtime_context.rs) |
| `P-HOST-SIGNAL-FAILURE-AS-SUCCESS` | OS shutdown registration/receive errors were logged and then returned as a successful signal, allowing startup or serving to end with exit success despite failed lifecycle supervision. Register required handlers before startup, propagate signal failure as `Result`, finish admitted migration and HTTP drain, and preserve the first failure if cleanup also fails. Detect `rg -n 'wait_for_shutdown_signal|serve_with_supervisor' apps/server/src/host.rs`. Category: host lifecycle; dimensions: branch completeness and failure propagation. Source regressions authored, unrun. | [Host lifecycle](../../apps/server/src/host.rs) |
| `P-WEBSOCKET-SHUTDOWN-ADMISSION` | A build-stream upgrade bypassed the shared shutdown reservation and stop signal used by GraphQL; upgraded IO could outlive HTTP connection drain and worker teardown. Reserve `HttpShutdown::admit_websocket` before issuing the upgrade response, hold the guard through the connection and bounded close attempt, and race the read-only protocol loop against `HttpShutdown::wait` with stop priority. Reject late upgrades with HTTP 503. Detect all upgrade sites with `rg -n 'on_upgrade\(' apps/server/src` and verify their shutdown reservation and cancellation. Category: transport lifecycle; dimensions: admission and cancellation. Source regressions authored, unrun. | [Build stream](../../apps/server/src/channels/builds.rs), [GraphQL](../../apps/server/src/controllers/graphql.rs), [Shutdown owner](../../apps/server/src/services/stop_handle.rs) |
| `P-READINESS-PROCESS-GLOBAL-CIRCUITS` | Dependency checks used one static name-keyed circuit breaker across all server contexts. An outage in one host could open the same check in an independent healthy host for 30 seconds and falsely mark it unready. Circuit state now follows its `ServerRuntimeContext`, with clones sharing the state, and the failure counter saturates; a two-context regression is authored but unrun. | [Health checks](../../apps/server/src/controllers/health.rs), [Runtime context](../../apps/server/src/services/server_runtime_context.rs) |
| `P-READINESS-CIRCUIT-OBSERVATION-RACE` | Separate admission and completion let late successes clear an open breaker, concurrent failures extend its cooldown, and cooldown expiry reset the failure streak before recovery. Serialize checks and state changes per runtime/check name; identify newly completed observations by a sequence, not clock ticks that may compare equal. Reuse overlapping observations without incrementing twice; preserve half-open state on cancellation, reopen immediately on failed recovery, and clear only on actual success. Category: runtime readiness; dimensions: ordering, concurrency, cancellation and state transitions. Detect `rg -n 'run_guarded_check|record_observation|open_for' apps/server/src/controllers/health.rs`. Source regressions authored, unrun. | [Health checks](../../apps/server/src/controllers/health.rs), [Contract](../../apps/server/docs/health.md#dependency-circuit-recovery) |
| `P-WORKER-STARTUP-LIVENESS` | Thirteen server worker starters reported idempotent startup when only a terminated Tokio `JoinHandle` remained registered. Repeated bootstrap now distinguishes live/absent/exited handles at the relevant checks, rejecting terminated tasks without orphaning the shutdown handle. No runtime tests have been executed for this patch. | [Shared guard](../../apps/server/src/services/server_runtime_context.rs), [Host worker startup](../../apps/server/src/services/app_lifecycle.rs), [Notifications intake](../../apps/server/src/services/notification_outbox_intake_worker.rs), [Forum contract consumer](../../apps/server/src/services/forum_search_contract_consumer.rs), [Product Index refresh](../../apps/server/src/services/product_index_refresh_worker.rs) |
| `P-TRIGGER-ROW-CHANGE` | Product's earlier `AFTER UPDATE OF index_revision` trigger missed revisions changed by a `BEFORE` trigger on ordinary Product updates. Change `48e692c886` fixes the trigger and the freshness fixture exercises a scalar update. | [Trigger migration](../../crates/modules/rustok-product/src/migrations/m20261109_000040_fix_index_graph_update_trigger.rs), [PostgreSQL fixture](../../crates/modules/rustok-distribution/tests/product_materialized_query_freshness_postgres.rs) |
| `P-OWNER-READ-BOUNDARY` | Distribution queried private Product and Channel tables. Change `8cc68c8fa2` moved the read contracts to their owners while retaining one PostgreSQL snapshot for admission. | [Decision](../../DECISIONS/2026-11-08-distribution-index-owner-read-contracts.md), [Product projection](../../crates/modules/rustok-product/src/index_projection.rs), [Channel projection](../../crates/modules/rustok-channel/ports/src/postgres_projection.rs) |
| `P-FIXTURE-OWNERSHIP` | A migration verifier could attempt cleanup after creation failed because a fixture name already existed. Change `8b407a1bb3` tracks successful acquisition before cleanup. | [Verifier](../../crates/utils/rustok-migrations/src/bin/verify_migrations.rs), [bootstrap](../../crates/utils/rustok-migrations/src/verification/bootstrap.rs) |
| `P-MIGRATION-DIALECT-DRIFT` | Product's two commit-ordering migrations require PostgreSQL but entered the portable SQLite plan and stopped schema setup. The shared SQLite projection excludes both identities. | [Product migration declarations](../../crates/modules/rustok-product/src/migrations/mod.rs), [SQLite plan and schema test](../../crates/utils/rustok-migrations/src/lib.rs) |
| `P-DUPLICATE-LEDGER-INSERT` | Signed bootstrap duplicated the release ledger's idempotency insert and omitted the expression for `correlation_id`. PostgreSQL rejected every valid import before it wrote the release. Bootstrap, admission and revocation now use the same insert. | [Release ledger](../../crates/modules/rustok-modules/src/distribution_release.rs), [PostgreSQL test](../../crates/utils/rustok-installer-persistence/tests/postgres_base_distribution_import.rs) |
| `P-DLQ-MIXED-BIND-TYPES` | The server DLQ scope reused one string bind in both an indexed UUID comparison and a JSON text comparison, which PostgreSQL cannot type consistently. Compose the UUID predicate through the typed ORM column and bind legacy JSON text separately; keep the canonical-key precedence and apply the same condition to the atomic replay update. Detect `rg -n 'sys_event_tenant_condition|sys_event_tenant_sql' crates/modules/rustok-outbox/src/dlq.rs`. PostgreSQL fixture authored, unrun. | [DLQ owner](../../crates/modules/rustok-outbox/src/dlq.rs) |
| `P-DB-INTEGER-WIDTH` | The build lookup and worker claim decoded the attempt counter as `i64`. PostgreSQL returned `INT4` and rejected the decode. Both readers now use the same backend-aware counter decoder. | [Build and claim reads](../../crates/modules/rustok-modules/src/distribution.rs), [PostgreSQL test](../../crates/utils/rustok-installer-persistence/tests/postgres_base_distribution_import.rs) |
| `P-DB-CHECK` | Forum reconciliation counted approved replies without excluding archived or deleted parent topics. Change `d55c32c990` aligns the predicates and adds corrective migration. | [Reconciler](../../crates/modules/rustok-forum/src/services/solution_reconciliation.rs), [migration](../../crates/modules/rustok-forum/src/migrations/m20261110_000045_reconcile_archived_counters.rs) |
| `P-CANONICAL-STATE-BEFORE-AGGREGATES` | Forum edit re-pending adjusted counters before persisting Pending, so counter guards restored values from the still-public reply. Persist canonical state first, remove dependent solution relations, then update derived aggregates. When one guard recalculates several statistics, change those statistics in one guarded write: separate decrements can recalculate a sibling to zero before its decrement. Aggregate repair must also exclude immutable soft-deleted rows: no-op writes still fire lifecycle guards and can abort migration. Keep live archived projections repairable without weakening tombstone guards. Trusted moderation adapters must reuse those same effects, parent-first lock order and transactional topic invalidations, not just status writes. External lifecycle conversions must also map states explicitly and fail closed: never let a draft or unknown state fall through to a public state such as Open. Regression sources cover edit/moderation with and without an accepted solution on SQLite/PostgreSQL; Blog-to-Forum demotion now has explicit published/archived mappings and draft/unknown rejection tests. | [Shared reply effects](../../crates/modules/rustok-forum/src/services/reply_publication.rs), [Regressions](../../crates/modules/rustok-forum/tests/logic_review_remediation_sqlite.rs), [Blog demotion state mapping](../../crates/modules/rustok-content-orchestration/src/bridge/demote.rs) |
| `P-RESTORE-PARENT-ADMISSION` | Forum restored ordinary replies beneath archived topics but failed with an incidental solution-target SQL error for accepted replies. Re-admit the locked parent before snapshot replay, keep database guards, preserve the snapshot on rejection, and require explicit reopen before retry. SQLite SQL reproductions pass; shared SQLite/PostgreSQL owner regressions are authored, unrun. | [Reply restore owner](../../crates/modules/rustok-forum/src/services/reply_owner.rs), [Decision](../../DECISIONS/2026-11-26-forum-reply-restore-parent-admission.md) |
| `P-ANTI-SWALLOW` | Channel's SQLite migration discarded an `ALTER TABLE` error. Change `dfaab54060` handles the known duplicate-column case and propagates other errors. Its message-based compatibility branch remains a separate limitation. | [Channel migration](../../crates/modules/rustok-channel/src/migrations/m20260730_000010_add_channel_index_revision.rs) |
| `P-ANTI-SWALLOW` | A migration composition error could become an empty plan, and failed serialization could become an empty receipt value or the same digest for unrelated inputs. Database entrypoints now check the composed inventory, and receipt and digest builders propagate serialization errors. | [Migration entrypoints](../../crates/utils/rustok-migrations/src/lib.rs), [Schema digests](../../crates/utils/rustok-migrations/src/schema_diff.rs), [Receipt persistence](../../crates/utils/rustok-installer-persistence/src/persistence.rs) |
| `P-ZERO-INCLUDE` | Forum's `1c5a07dc8b` mechanically inlined source when removing `include!`. Follow-up `37bb36fd80` repaired the resulting module structure. | [Forum services](../../crates/modules/rustok-forum/src/services/mod.rs) |
| `P-COPY-DRIFT-MOUNT` | Commerce's mounted storefront checkout runtime carried a 611-line hand-inlined copy of `storefront_checkout_runtime.rs` inside `mod legacy`; the copy was rustfmt-reformatted, so a textual diff against the original showed only line-wrapping noise while the two bodies drifted as independent sources. The same mounted-copy drift was removed from `checkout_compensation_error_safe.rs` (734-line legacy copy), `rustok-payment`'s `checkout_execution.rs` (eight sibling `mod` mounts replaced by the contracted flat-include composition), and `graphql/mutations/safe_checkout.rs` (753-line byte-identical resolver copy under boundary/shim modules replaced by `include!("checkout.rs");`). | [Mounted facade](../../crates/modules/rustok-commerce/src/storefront_checkout_runtime_mounted.rs), [Compensation facade](../../crates/modules/rustok-commerce/src/services/checkout_compensation_error_safe.rs), [Payment execution](../../crates/modules/rustok-payment/src/checkout_execution.rs), [GraphQL checkout facade](../../crates/modules/rustok-commerce/src/graphql/mutations/safe_checkout.rs), [Audit](../../maintainer-conflicts-2026-11-17.md) |
| `P-BOUNDED-OWNER-FACTS` | Cart's promotion guard logged raw request payloads (`scope = ?request.scope`) and Order's checkout recovery adapter logged a raw `checkout_operation_id = %request.checkout_operation_id` UUID at owner boundaries. Both now log bounded facts (`scope_kind = request_facts.scope_kind`, `checkout_operation_id_non_nil = !request.checkout_operation_id.is_nil()`), matching the bounded shape already used by the sibling diagnostics in the same files. The same raw-UUID shape was later removed from Order's compensation and settlement owner entries (`checkout_operation_id`/`cart_id`/`order_id` → `_non_nil` facts in `checkout_owner_context.rs` and `checkout_compensation.rs`). | [Promotion guard](../../crates/modules/rustok-cart/src/promotion_guard.rs), [Checkout recovery](../../crates/modules/rustok-order/src/checkout_order_recovery.rs), [Owner context](../../crates/modules/rustok-order/src/checkout_owner_context.rs), [Audit](../../maintainer-conflicts-2026-11-17.md) |
| `P-NIL-UUID-COMPARE` | Direct equality comparison against `Uuid::nil()` via `==` or `!=` in production paths. Replaced with idiomatic zero-cost `.is_nil()` checks. | [Checkout finalization](../../crates/modules/rustok-commerce/src/services/checkout_finalization.rs), [Reply move](../../crates/modules/rustok-forum/src/services/topic_reply_range_move.rs), [Artifact set](../../crates/modules/rustok-pages/src/services/page/artifact_set.rs) |
| `P-HTTP-BOUNDED-CONTROLLER-FACTS` | HTTP controller diagnostics emitted raw request-controlled paths, slugs, names, permission keys, tool names and stage/correlation values before validation, enabling log injection and unbounded log volume. Controllers now log bounded lengths/presence instead; MCP correlation IDs are restricted to 1–128 printable ASCII characters before audit and SSE event-ID construction, preventing Axum's invalid-ID panic. The i18n lookup failure path had the same shape: it concatenated an unbounded rejected key/attribute before truncating the trace field. Keep a printable 128-byte diagnostic prefix plus truncation marker in the typed error and log only that error (detect `rg -n 'diagnostic_identifier|Fluent message resolution failed' crates/ui/rustok-ui-i18n/src/messages.rs`). The correlation-ID and i18n regressions are authored but unrun. | [Artifact HTTP](../../apps/server/src/controllers/artifact_http.rs), [Marketplace registry](../../apps/server/src/controllers/marketplace_registry.rs), [MCP](../../apps/server/src/controllers/mcp.rs), [MCP runtime](../../crates/modules/rustok-mcp/src/persistence/runtime.rs), [Channel](../../apps/server/src/controllers/channel.rs), [Flex](../../apps/server/src/controllers/flex.rs), [Artifact permissions](../../apps/server/src/controllers/artifact_permissions.rs) |
| `P-GRAPHQL-STORAGE-PROBE-NIL-ID` | GraphQL `systemHealth` built a chronological storage probe key with `Uuid::nil()` and then called `expect`, although the canonical `ObjectKey` constructor rejects nil identities; a configured media storage backend therefore made the host-authorized health query panic. HTTP readiness had already been fixed independently, leaving the GraphQL path behind. Both surfaces now share a per-runtime non-nil probe identity, serialize access to its stable key, and attempt cleanup after ambiguous writes. A focused runtime-identity regression is authored but unrun. | [Shared storage probe](../../apps/server/src/services/storage_health_probe.rs), [GraphQL system health](../../apps/server/src/graphql/system.rs), [HTTP readiness](../../apps/server/src/controllers/health.rs) |
| `P-STORAGE-PROBE-WAITER-CANCELLATION` | Dropping a readiness or GraphQL waiter could cancel cleanup after a storage write and release the shared staging key while the backend outcome was uncertain. Hand the per-runtime guard to a bounded probe task; retain it through cleanup after successful, failed or timed-out writes, then use the same guard for shutdown drain. Continue to reuse one stable key and do not claim crash-safe or remote-commit guarantees. Detect `rg -n 'run_owned_storage_probe|drain_storage_health_probe' apps/server/src/services`. Category: storage lifecycle; dimensions: ownership, cancellation and failure semantics. Source regression authored, unrun. Doctor's advisory recognizes the historical direct lock/write/delete path and the canonical worker's missing or early-released guard; unknown ownership and task shapes remain owner review. | [Shared storage probe](../../apps/server/src/services/storage_health_probe.rs), [Runtime shutdown](../../apps/server/src/services/app_lifecycle.rs) |
| `P-STORAGE-PROBE-CLEANUP-VERIFICATION` | A successful staging-object delete acknowledgement was treated as cleanup even when absence had not been observed. Verify removal with head inside the same cleanup deadline; only NotFound establishes absence for this observation, and a returned object or unknown result must fail cleanup without hiding the original I/O failure. Historical correction `35a44459990ba75b84f394c9af7aba8d5a1c73f9`. Doctor's advisory recognizes the historical delete-only success guard and a false-success existing-object arm, not arbitrary storage consistency or crash-safe cleanup. | [Shared storage probe](../../apps/server/src/services/storage_health_probe.rs) |
| `P-BLOCKING-IO-IN-ASYNC` | The artifact runtime hashed the running executable with synchronous `std::fs` operations from an async runtime-composition call path. Since the executable may be up to 1 GiB, this could occupy a Tokio worker for a prolonged period. The digest now runs through `spawn_blocking` and join failures become composition errors. | [Artifact runtime](../../apps/server/src/services/artifact_runtime.rs) |
| `P-RELEASE-IMAGE-CONFIG-ISOLATION` | The runtime-only release image copied the whole config directory, baking development/test/browser-smoke YAML and their known local credentials into production, and omitted `RUSTOK_HTTPS=true` even though host startup requires it in production. The image now contains only the binary plus an empty operator-mounted config directory with explicit production env; the binary archive carries only a safe production template. | [Release Dockerfile](../../apps/server/Dockerfile.release), [Release workflow](../../.github/workflows/release.yml), [Release package script](../../scripts/release/package-server.sh), [Release verifier](../../scripts/verify/verify-release-runtime-image-contract.mjs) |
| `P-RBAC-GENERATION-READ-FAILURE-CACHE` | RBAC lag recovery and periodic generation reads returned errors before fencing stale permission snapshots; the watchdog likewise retained the cache on database read failure. Use a shared recovery read that clears the local permission cache and rejects pre-failure fills on error, without advancing the durable checkpoint or swallowing the error. The request-local snapshot and cross-replica delivery contracts are unchanged. Detect `rg -n read_rbac_invalidation_generation_for_cache_recovery apps/server/src/services`. Source regression authored, unrun. | [Generation watchdog](../../apps/server/src/services/rbac_invalidation_generation.rs), [Listener](../../apps/server/src/services/rbac_cache_invalidation.rs) |
| `P-RBAC-INVALIDATION-PROCESS-GLOBAL-CACHE` | RBAC mutation publishers resolved their `CacheService` through a process-global `Lazy<RwLock<Option<CacheService>>>`, even though `ensure_cache_service` owns a distinct local invalidation bus and Redis client per `ServerRuntimeContext`. Starting another runtime overwrote the publisher owner, so mutations could fan out through the wrong runtime and rely on delayed durable-generation reconciliation. Publishers now receive the originating runtime cache explicitly; auth-admin and GraphQL writers share the context-owned service, and a two-owner regression plus architecture guard protects the boundary. | [RBAC invalidation](../../apps/server/src/services/rbac_cache_invalidation.rs), [Cache runtime](../../apps/server/src/services/cache_runtime.rs), [Auth admin provider](../../apps/server/src/services/auth_admin_mutation_provider.rs), [GraphQL RBAC writer](../../apps/server/src/graphql/rbac_runtime.rs) |
| `P-CREDENTIAL-BROKER-EXCHANGE-DEADLINE` | The command credential broker formerly timed out only child completion while awaiting an independently spawned stdout reader; pipe writes or reads could stall and timeout/cancellation could detach that reader. Keep both pipe I/O futures and child exit under one exchange timeout using the owner joined scope; close pipes and drop the child on failure. Historical correction `485e22a45c97a1aa0f571f1ef8bc46cbba3fefb2`. Doctor's advisory recognizes the exact historical spawn/wait/join sequence and the canonical direct unbounded pipe join, not general child-process termination. | [Credential broker](../../crates/utils/rustok-build-publication/src/credentials.rs) |
| `P-MEDIA-MULTIPART-READ-DEADLINE` | Media upload and profile upload previously awaited raw multipart reads; a stalled input could retain an upload slot. Calculate one overall monotonic deadline before collection, pass it to field, body and end-of-envelope reads; do not reset it per read or cancel persistence with it. Historical correction `6e32679d0917a9e7fe97a4aa8693839fb25393c5`. Doctor's advisory recognizes direct canonical awaited reads and explicit per-read reset shapes, not arbitrary multipart APIs or deadline propagation. | [Media REST owner](../../crates/modules/rustok-media/docs/README.md), [Controllers](../../crates/modules/rustok-media/src/controllers/mod.rs) |
| `P-MEDIA-IMAGE-RESPONSE-ADMISSION` | A successful public image response formerly returned raw bytes without process-wide admission. Even handler-scoped admission would release before the transport drops its final Bytes clone. Reserve before reading and move the permit into the backing allocation with `admitted_image_bytes`; validated bodyless 304 releases without a body. Historical correction `6e32679d0917a9e7fe97a4aa8693839fb25393c5`. Doctor's advisory recognizes the direct successful raw body constructor and canonical wrapper returning unowned bytes, not arbitrary response ownership or all ingress quotas. | [Media REST owner](../../crates/modules/rustok-media/docs/README.md), [Controllers](../../crates/modules/rustok-media/src/controllers/mod.rs) |
| `P-AUTH-CREDENTIAL-WORK-ADMISSION` | Host async credential wrappers submitted directly to the blocking pool before the owner could bound admission. Use the shared process-wide asynchronous credential work budget and move the admitted running permit into the blocking closure until completion, including request cancellation and unwind. Historical correction `07fd9f805550060332728873f5e41486bb2be747`. Doctor's advisory recognizes the three historical host dispatchers and direct missing/early-drop permit forms in the canonical worker; alternate captures or helper flows remain owner review. | [Auth owner](../../crates/modules/rustok-auth/docs/README.md#process-wide-credential-work-admission), [Host bridge](../../apps/server/src/auth.rs) |
| `P-OCI-REQUEST-PERMIT-REENTRY` | The OCI HEAD not-found response retained its owned request semaphore permit while the same transport began the POST upload. A shadowed variable remains alive during the replacement initializer; with a single slot the second request cannot acquire. Explicitly drop the not-found response before the new request, without releasing admission early on response-consuming paths. Historical correction `a5c958837c6ab48f186e018f281c51fe32f88531`. Doctor's advisory recognizes the exact adjacent owner HEAD/status/POST sequence and empty not-found branch, not arbitrary lock cycles. | [OCI transport](../../crates/modules/rustok-modules/src/oci_transport.rs), [Modules owner](../../crates/modules/rustok-modules/docs/README.md) |
| `P-OAUTH-REGISTERED-CALLBACK-POLICY` | Exact callback membership alone allowed previously registered URLs to bypass current redirect policy at the authorize controller, code issuance and exchange admission/settlement. Use the shared `registered_redirect_is_allowed` predicate, including under the app lock, so current app type, managed-manifest loopback policy, fragment/userinfo and reserved response query requirements apply to legacy values. Historical correction `5b4086949a2e6811a0524f3883331d4e7ad4216c`. Doctor's advisory recognizes the canonical direct negated membership guards; it does not prove the helper, lock, or other callers. | [OAuth app service](../../apps/server/src/services/oauth_app.rs), [OAuth token service](../../apps/server/src/services/oauth_token_service.rs), [Authorize controller](../../apps/server/src/controllers/oauth.rs) |
| `P-REMOTE-SECRET-URL-CONSTRUCTION` | Vault Kubernetes-login/KV reads and Kubernetes Secrets reads previously formatted the endpoint and raw mount/path/namespace/name as a URL, permitting path normalization and query/fragment syntax to change the intended request. Validate endpoint, path or DNS name components; append explicit URL path segments before dispatching credentials. Historical correction `e4969ac86c0f1b69986ccf4dc699bf2e3a77cae2`. Doctor's advisory recognizes the three historical direct owner request templates, not arbitrary URL construction, aliases, or universal endpoint validation. | [Secrets contract](../../crates/utils/rustok-secrets/CRATE_API.md), [Remote resolvers](../../crates/utils/rustok-secrets/src/remote.rs) |
| `P-ARTIFACT-HTTP-DIRECT-CLIENT` | The artifact `platform.http` broker screened and pinned its destination but inherited process/system proxy behavior on the shared and pinned clients. A proxy may independently resolve the destination; automatic redirects likewise leave the screened destination. Use the canonical restricted builder with explicit `no_proxy()` and `redirect(Policy::none())` for both clients without overriding that policy. Historical correction `b897f0ab36df1a5ecffa6a384425ecd39345267e`. Doctor's advisory recognizes direct canonical builder chains and explicit conflicting overrides; aliases, custom policies, alternate call paths and the DNS/address/deadline checks remain owner review. Category: outbound request boundary. | [Artifact HTTP contract](../../crates/modules/rustok-modules/docs/README.md#outbound-http-capability-ssrf-boundary), [HTTP broker](../../crates/modules/rustok-modules/src/capability_http.rs) |
| `P-MOUNTED-SECRET-READ-BOUNDARY` | The mounted-file secret resolver previously canonicalized its requested path and checked containment, then reopened it by name with a whole-file read. Filesystem replacement could invalidate that observation; special files and unbounded reads also violate the small-secret contract. On Unix open resolved relative components against held directory descriptors without following substituted symlinks; verify the opened regular file, bound actual consumption to the maximum plus one byte, reject oversize, and preserve UTF-8/error semantics. Doctor's advisory source rule recognizes the historical direct path reopen and the canonical opened descriptor's direct unlimited read or cap equal to the accepted maximum; alternative control flows, aliases and the separate non-Unix fallback remain owner review. Historical correction `5f81e9abb35fcfbb70e79ce37dc8fd0d6799b3df`. Category: filesystem containment and bounded credential reads. | [Secret resolver contract](../../crates/utils/rustok-secrets/CRATE_API.md), [MountedFileResolver](../../crates/utils/rustok-secrets/src/lib.rs) |
| `P-DEBUG-CONFIG-SECRET-REDACTION` | Derived or nested `Debug` output exposed Redis/SMTP/search credentials, runner tokens, Iggy addresses/passwords and process arguments/environment values, database URIs, raw host settings, S3 credential-bearing URLs, and opaque acknowledgement tokens. Remove derived `Debug` from secret-bearing types and implement explicit redacted diagnostics using configured-state flags; every nested type must redact independently. Populate nested configurations with sentinel secrets and assert none appear in formatted output. Detect with `rg -n 'derive\\(.*Debug|password|secret|token|api_key|redis_url|endpoint_url|environment|arguments|uri' apps/server/src crates/modules/rustok-iggy/src crates/modules/rustok-iggy-connector/src crates/utils/rustok-storage/src`. Category: diagnostic confidentiality; dimension: side-effect completeness and redaction. Source regressions authored, unrun. | [Server settings](../../apps/server/src/common/settings.rs), [Host config](../../apps/server/src/host.rs), [Iggy config](../../crates/modules/rustok-iggy/src/config.rs), [Iggy connector](../../crates/modules/rustok-iggy-connector/src/lib.rs), [Storage config](../../crates/utils/rustok-storage/src/runtime.rs) |
| `P-HOST-DELIVERY` | The embedded admin shell loads the shared RichText adapter from a root-relative `/richtext/frame/...` URL, but the server mounted the content-owned router only through the storefront composition; admin-only hosts therefore returned 404. The `embed-admin` feature now enables `richtext-assets`, and composition mounts the owner router when no storefront is embedded. Category: host composition and build configuration; dimensions: deployment-surface parity and preconditions. Detect by tracing every root-relative asset against each supported host profile and its Cargo feature graph. | [Router](../../apps/server/src/services/app_router.rs), [Features](../../apps/server/Cargo.toml), [Admin shell](../../apps/admin/index.html) |
| `P-HTTP-IMMUTABLE-UNFINGERPRINTED-ASSET` | Embedded admin assets used one-year immutable caching for every non-document path, including stable names such as `output.css`, `leptos-adapter.mjs`, and `asset-manifest.json`; deployments could leave browsers serving stale bytes. Only content-fingerprinted paths now receive immutable caching; stable names use `no-cache` with ETags and the same policy on 304 responses. Category: HTTP cache correctness; dimensions: representation identity and freshness. Detect by inspecting every `immutable` Cache-Control response against actual build output names. | [Router](../../apps/server/src/services/app_router.rs), [Regression](../../apps/server/src/services/app_router.rs) |
| `P-SERVER-NONZERO-LISTENER-PORT` | Parsing a host port as `u16` accepted zero from YAML and `PORT`/`RUSTOK_PORT`; TCP then selected an ephemeral port while deployment ingress and readiness expected the configured listener. Validate the final config value and each environment override in `1..=65535`. Category: host configuration; dimensions: preconditions, bounds, and deployment correctness. Detect by tracing `parse_server_port` and `resolve_server_endpoint` through both config and environment paths. | [Host](../../apps/server/src/host.rs), [Regression](../../apps/server/src/host.rs) |

### P-NIL-UUID-COMPARE — use .is_nil() instead of direct equality with Uuid::nil()

- **Category:** Idiomatic Rust and identity invariants.
- **Review candidate:** For a `uuid::Uuid` value, direct equality with `Uuid::nil()`
  and the corresponding `.is_nil()` predicate are logically equivalent.
  The preferred predicate expresses intent; the source match establishes
  neither a correctness defect nor a measured performance difference.
  Doctor reports the candidate as P2 heuristic.
- **Canonical correction:** Use `id.is_nil()` or `!id.is_nil()`. Where a missing
  identifier represents absence, prefer `Option<Uuid>` over a Nil UUID sentinel.
- **Verification:** Scoped compilation and Doctor hygiene scan.

### P-VISIBILITY-NORMALIZATION-WIDENS-ACCESS

- **Category:** Visibility integrity. **Dimensions:** Preconditions and side effects.
- **Observed behavior:** The Product metadata trigger discarded malformed allowlist
  elements and replaced some malformed containers with an empty allowlist. Product
  interprets an empty allowlist as unrestricted.
- **Owner contract:** Normalize valid input in the Product writer. Keep the storage
  check and SQL read admission on the same strict predicate. Reject malformed writes
  and filter historical invalid rows before counting or pagination.

  ```sql
  WHERE rustok_product_channel_visibility_valid(metadata)
  ```

- **Detection:** Run `rg -n 'normalize_channel_visibility|channel_visibility_valid' crates/modules/rustok-product/src`
  and compare the active trigger and public query predicate against the Product decoder.
- **Consumer parity:** Commerce direct and staged checkout must use Product's
  published strict visibility helper for Product projections. Inventory's
  compatibility parser can discard malformed elements or treat a malformed
  container as absent; applying it to Product would admit a row rejected by
  the catalog and Index. Reuse the Product predicate without adding a query,
  dependency or duplicate parser. Keep Inventory and shipping policy separate.
  Detect with `rg -n 'is_metadata_visible_for_public_channel' crates/modules/rustok-commerce/src/services/checkout_catalog.rs`.
  Source regression covers malformed and mixed lists, duplicate identities,
  bounds, and legitimate unrestricted/restricted cases; execution pending.

### P-MIGRATION-OMITTED-LOCAL-SOURCE — migration source coverage

- **Category** — Source provenance. **Logic dimensions** — Preconditions and bounds, branch completeness.
- **Failure mode** — A valid digest over a declared list can omit a file
  that supplies executable migration logic. The Blog baseline loads the
  nested `schema/tables/translations.rs`; Forum soft-delete revisions load
  their SQLite counters through a literal `#[path]`. Omitting either from
  the declaration still gives a digest when only the supplied list is hashed.
- **Implementation** — Starting with the reviewed migration entrypoint,
  inspect the actual Git blobs and require each supported Rust module and
  literal include target in the migration's declaration. Report this as
  local source coverage. Build-time expansion and imported or generated
  inputs require separate evidence.

```json
{
  "migration": "step",
  "entrypoints": ["src/migrations/step.rs"],
  "files": ["src/migrations/step.rs", "src/migrations/step/schema.rs"]
}
```

Find likely edges with `rg -n '\bmod\s+\w+\s*;|#\[path\s*=|\binclude(_str|_bytes)?!' crates/modules -g '*.rs'`.

### P-LEPTOS-SSR-SEED-REPLAY — keep admitted request-local data stable across render passes

- **Category:** SSR rendering; **dimensions:** order of operations and state transition integrity.
- **Observed failure:** the protected Admin `Suspense` route consumed a one-shot owner seed during resource discovery (`dry_resolve`). The final HTML held an access error instead of the admitted record even though the serialized projection was correct and the host observed an earlier consumption. The Chromium pre-WASM DOM check reproduced the failure.
- **Canonical remediation:** the server constructs `UiAdminDocumentSeed::for_server_render(data)` for one admitted document. Every render pass of the exact route obtains the same typed projection; a mismatch or malformed value invalidates the seed. The independently verified browser constructs `UiAdminDocumentSeed::new(data)` and consumes it only once. Neither constructor substitutes for owner authorization.
- **Detection:** `grep -R -n 'UiAdminDocumentSeed::new\|UiAdminDocumentSeed::for_server_render\|take_for_route' apps/admin/src xtask/src/scaffold/ui/admin/src crates/ui/rustok-ui-core/src`.
- **Verification:** the focused [UI Core regression](../../crates/ui/rustok-ui-core/src/admin_document.rs) passed; the live protected hydration matrix remains open until the original DOM and refusal cases pass.

### P-LEPTOS-HYDRATION-CODEGEN — build the crate that owns the hydrated view

- **Category** — Build and verification. **Logic dimension** — Preconditions.
- **Observed failure** — The generated persisted admin package and the Groups
  admin package hit the compiler's type-query depth limit when emitting WASM
  for nested Leptos hydration futures. A successful type check does not
  exercise this code-generation step.
- **Implementation** — Build the affected crate for `wasm32-unknown-unknown`
  with its actual hydrate feature. If the diagnostic identifies layout of
  generated view futures, address it at the view owner's crate boundary and
  rerun the build. Use a crate-local bound for a measured code-generation limit
  on an existing view. Leave the chosen bound close to the view owner.

```rust
// Nested Leptos view futures are laid out by the compiler during code generation.
#![recursion_limit = "256"]
```

Build the owner with `cargo build -p rustok-groups-admin --target wasm32-unknown-unknown --no-default-features --features hydrate`.
See the [scaffold matrix](../../xtask/src/scaffold/matrix.rs) and
[Groups crate root](../../crates/modules/rustok-groups/admin/src/lib.rs).

### P-SOURCE-GUARD-ENTRYPOINT — check the operation that owns the invariant

- **Category** — Verification. **Logic dimensions** — Preconditions and branch completeness.
- **Observed failure** — The Blog comment write guard searched an entire adapter
  for the name of a retired tenant check. Storefront reads also check tenant
  enablement, so a global search for the replacement could still pass if the
  write check disappeared. The Fly SSR form guard reported unused Move Page
  fields because its read check ignored the payload readers it already used to
  discover required fields.
- **Implementation** — Inspect the selected entry point. Check that admission
  precedes the owner command. When a handler delegates field reads to a
  recognized helper, use that same evidence to check consumed and required
  fields. Keep a passing example and a negative example that removes the
  relevant read or gate. Use runtime tests for semantics the source check
  cannot establish.

```js
const requiredKeys = requiredKeysOf(arm.text);
if (!requiredKeys.has(name) && !arm.text.includes(`.get("${name}")`)) {
  fail(`field ${name} is never read by its handler`);
}
```

Find likely boundaries with `rg -n 'need\(native,|requiredKeysOf|never read by its handler' scripts/verify -g '*.mjs'`.
See [Blog write guard](../../scripts/verify/verify-blog-comments-storefront-write-surface.mjs)
and [Fly SSR controls](../../scripts/verify/verify-fly-ssr-control-contract.mjs).

### P-CARGO-FIXTURE-TARGET — shared integration fixtures

- **Category** — Test discovery. **Logic dimensions** — Preconditions and branch completeness.
- **Failure mode** — Cargo auto-discovers `tests/support.rs` as a test target.
  Compiling a helper target and running zero tests can appear successful in a
  suite report even though the helper has no executable scenario.
- **Implementation** — Put the shared module in `tests/support/mod.rs`. Leave
  each integration target importing the same fixture module.

```rust
// tests/owner_scenario.rs
mod support;
```

Find candidates with `rg --files -g 'support.rs' -g 'main.rs' crates/modules`
and inspect the package's test targets with `cargo metadata --no-deps --format-version 1`.

### P-CARGO-EXTRACTION-DRIFT — packaged source integrity

- **Category** — Dependency provenance. **Logic dimensions** — Preconditions and bounds, branch completeness.
- **Failure mode** — A locked `.crate` can keep the correct SHA-256 while
  a file under Cargo's extracted `registry/src` tree changes or a new file
  appears. In the registry verification regression, changing `src/lib.rs`
  leaves the archive digest intact.
- **Implementation** — Compare the committed lockfile checksum with the
  archive bytes, then verify the packaged relative paths and file bytes in
  the corresponding extracted tree. Reject unlisted files other than
  Cargo's own cache marker. Record whether this is an inspection of the
  current cache or evidence collected during the build.

```sh
cargo test --locked -p xtask --bin xtask verifies_extracted_cache_against_the_locked_archive
```

### P-GIT-OBJECT-REPLACEMENT — immutable Git evidence

- **Category** — Source provenance. **Logic dimensions** — Preconditions and bounds, branch completeness.
- **Failure mode** — Default `git ls-tree` and `git cat-file` reads in the
  migration snapshot tooling let a local `refs/replace` redirect a pinned
  object ID. A regression replaces an SQL blob and observes different source
  bytes from a normal Git read of the original object ID.
- **Implementation** — Route all source object reads through the same Git
  command constructor and disable replace refs before resolving, listing or
  reading the objects.

```rust
let mut command = Command::new("git");
command.current_dir(root).arg("--no-replace-objects");
```

Check call sites with `rg -n 'Command::new\("git"\)|ls-tree|cat-file' xtask/src/migrations.rs`.

### P-MIGRATION-DIALECT-DRIFT — portable migration selection

Database compatibility covers preconditions and branch completeness. A migration
that installs PostgreSQL triggers on an existing PostgreSQL-only table also
requires exclusion from the portable SQLite composition. In Product, both new
commit-ordering migrations reached their dialect guard during SQLite setup.

Keep the production migration and dialect guard intact. Record the exact
migration identity in the shared `SQLITE_INCOMPATIBLE_MIGRATIONS` selection and
use the same predicate in narrower SQLite fixtures.

```rust
let portable = migrations
    .into_iter()
    .filter(|migration| sqlite_test_migration_is_compatible(migration.name()));
```

Detect new drift with the portable schema test and verify the full production
composition on PostgreSQL.

```sh
cargo test --locked -p rustok-migrations --lib sqlite_test_migrator
```

### P-RETENTION-OFFSET-DIALECT — bound the retained set

This persistence pattern covers branch completeness and transactional side effects.
Pages document saves and restores rolled back on SQLite when receipt cleanup
queried with `OFFSET` alone. PostgreSQL accepts that syntax. For a fixed recent
window, select the retained primary keys with an ordered `LIMIT`. Update the
remaining rows in one statement with the same tenant and aggregate filters, in
the mutation's transaction. This preserves the compact receipt tombstones and
avoids loading the response bodies being expired.

```rust
let retained_ids = scoped_receipts
    .select_only()
    .column(Column::Id)
    .order_by_desc(Column::CreatedAt)
    .order_by_desc(Column::Id)
    .limit(retention_window)
    .into_query();
let expires = Expr::col((Entity, Column::Id)).not_in_subquery(retained_ids);
```

Find candidates with `rg -n '\.offset\(' crates/modules -g '*.rs'` and inspect
queries that do not also set a limit. See the
[Pages owner regression](../../crates/modules/rustok-pages/tests/page_body_draft_and_history_sqlite.rs).

### P-RETENTION-ELIGIBILITY-BEFORE-LIMIT — do not schedule retained frontiers

This persistence pattern covers branch completeness and algorithmic correctness.
Blog comment projection retention selected old rows before checking whether a
newer delivery existed. A full batch of permanent frontiers prevented every
later eligible row from being compacted. Tenant discovery also claimed work
forever when only retained rows remained. Aggregating UUID event IDs with
`MAX` is not portable across PostgreSQL and SQLite.

Use the same eligibility predicate for discovery and batch selection. Express
the strictly newer witness using the full tenant and aggregate scope, compare
event IDs directly, and apply a deterministic limit only to eligible rows.

```rust
let candidates = compactable_deliveries(cutoff);
let batch = candidates
    .filter(Column::TenantId.eq(tenant_id))
    .order_by_asc(Column::ProcessedAt)
    .order_by_asc(Column::EventId)
    .limit(batch_size);
```

Find candidates with `rg -n 'retention|compact|cleanup' crates/modules -g '*.rs'`
and inspect whether eligibility is applied before the batch limit. See the
[Blog retention regression](../../crates/modules/rustok-blog/src/services/scheduler/retention.rs).

### P-PROJECTION-COUNTER-SETTLEMENT — refuse invalid derived effects

Category: persistence and event projection. Dimensions: bounds, side-effect
completeness and identity. Blog comment projection used saturating arithmetic,
which could acknowledge an event even when its counter effect could not be
represented. The global receipt key was also inserted with a conflict-ignore
policy after the counter update, although different post locks do not
serialize collisions on that key.

Validate the counter transition with checked arithmetic and reject a negative
result. Check a retained receipt's scope before treating it as a replay, and
use a strict insert in the same transaction as the counter and outbox effects.
A conflicting insert must abort the transaction.

```rust
let next = count.checked_add(delta).filter(|value| *value >= 0)
    .ok_or_else(|| Error::Internal("Projection count out of range".into()))?;
```

Detect with `rg -n 'saturating_add|do_nothing' crates/modules -g '*projection*.rs'`.
[Blog handler and regressions](../../crates/modules/rustok-blog/src/services/comment_projection.rs).

### P-DUPLICATE-LEDGER-INSERT — share the operation reservation

Persistence owns the effect of reserving the idempotency key. Copying the
release reservation into the bootstrap path left its columns and bound values
out of sync, which aborted the import before it could record a release.

Share the insert in the ledger owner. Keep the interpretation of a previously
reserved key in the calling operation, where admission, revocation and signed
import can validate their own replay state.

```rust
let reserved = try_reserve_release_idempotency_key(txn, kind, context, digest).await?;
```

Detect copies of the reservation SQL with `rg 'INSERT INTO module_static_distribution_release_idempotency_keys' crates/modules/rustok-modules/src`
and exercise valid import and replay against PostgreSQL.

### P-DB-INTEGER-WIDTH — decode the stored SQL width

Database projection preconditions include the SQL type of each value. The
distribution build counter decoded as `i64` on SQLite and failed with the same
decoder on PostgreSQL `INTEGER` (`INT4`). The failure affected build resolution
and worker claims.

Decode the physical type at the store boundary, then perform the checked
conversion to the domain counter. The native and dynamic rollout readers
share the same decoder for the declared `INTEGER` assignment count and
ordinal. SQL `BIGINT` revisions and aggregate counts keep the `i64` decoder.

```rust
let count = backend.int4_from_row(row, "attempt_count").map_err(store_error)?;
u32::try_from(count).map_err(|_| ModuleStaticDistributionError::AttemptOverflow)
```

For a shared SQL projection, normalize the returned type explicitly. Iggy
Connector and Social Graph select `CAST(source_partition AS BIGINT) AS
source_partition` and cast their respective attempt counters the same way.
The existing `i64` decoder then handles initial claims, replay and readback on
both PostgreSQL and SQLite. Indexed identity predicates use the original columns.

The live Alloy publication fixture exposed the same width error on the exact
stage replay: `sandbox_capability_grants` is PostgreSQL `INTEGER` but its
receipt comparison decoded `i64`. The replay projection now selects
`CAST(sandbox_capability_grants AS BIGINT) AS sandbox_capability_grants` without
changing the schema, receipt identity or zero-grant policy. The first successful
write alone could not detect this failure. Exercise the exact replay after the
real PostgreSQL migration, not only against synthetic SQLite tables.

For operation receipts, completion is a boolean, not a counter. The native
rollout replay failed before its identity check because a numeric `CASE`
projected PostgreSQL `INT4` into an `i64` reader. Select
`(completed_at IS NOT NULL) AS completed` and reuse
`SupportedBackend::bool_from_row` for both databases. Detect the old receipt
projection with `rg 'CASE WHEN completed_at IS NULL THEN 0 ELSE 1 END AS completed'`.

Use `rg 'attempt_count (INTEGER|BIGINT)|try_get.*attempt_count' crates/modules/rustok-modules/src`
to compare the schema and readers. Run the owner path on PostgreSQL to verify
the driver mapping.

### P-FLY-CROSS-DOCUMENT-INTENT — check document ownership as well as revision

- **Category:** Multi-document UI safety and request authorization.
- **Observed defect:** The browser envelope had an owning document `page_id`
  but the dispatcher ignored mismatches and validated only revision/hash.
  A stale callback from another page could be applied to the wrong editor.
- **Canonical correction:** Reject an explicit owning page ID that does not
  equal `controller.page_id()` before any command or selection. Independently
  verify the completed workspace result belongs to the currently mounted
  page/revision/hash/command sequence before processing its facade effects.
- **Verification:** Source regression authored; integration evidence deferred.

### P-FLY-PARTIAL-INTENT — one browser gesture is one transaction

- **Category:** UI/command state atomicity and side-effect completeness.
- **Observed defect:** The browser dispatcher changed selection before validating
  an operation that might fail, leaking half-applied user intent into the editor
  and clipboard. Multi-step actions likewise committed their first steps.
- **Canonical correction:** Treat a compound browser intent as one transaction:
  preserve the prior controller state, execute all steps, and restore it when
  any step or final response construction fails. Non-mutating hot paths without
  selection hints need no clone. Review performance with large projects.
- **Fast detection:** `rg -n 'apply_selection_hint|dispatch_named_intent' crates/modules/rustok-page-builder/admin/src`.
- **Verification:** Regression for selection hint followed by invalid insertion,
  authored but not executed.

### P-FLY-SPLIT-VALIDATION-BOUNDS — no weaker secondary validators

- **Category:** User-input bounds, render/action parity and denial-of-service resistance.
- **Observed defect:** Stored Fly action/form identifiers passed a duplicated ASCII-only
  validator with no core 128-byte limit. The strict action URL policy also omitted
  the 2048-byte limit used by rendered URL attributes.
- **Canonical correction:** Reuse the exact canonical identifier validator and
  URL length bound in every admission path, without a second independent policy.
- **Fast detection:** `rg -n 'fn validate_identifier|MAXIMUM_URL_LENGTH' crates/ui/fly/src`.
- **Verification:** Regression cases for 128/129-byte identifiers and 2048/2049-byte
  URLs authored, not executed.

### P-FLY-UNVERSIONED-MUTATION — missing concurrency tokens must not mean no check

- **Category:** Browser mutation authorization, optimistic concurrency and
  preconditions.
- **Observed defect:** `validate_revision` in Page Builder checked revision
  only when it happened to be present. Omission bypassed the check entirely
  for insert, remove, save and all other mutating intents.
- **Canonical correction:** Require the observed page, revision and project
  hash for every mutating request, returning typed errors when any precondition
  is absent or stale. Non-mutating selection/preview remains unversioned.
  A trusted in-process adapter may bind the values captured by the exact
  workspace render that created its callback; it must not re-read the live
  controller and thereby upgrade a stale event. Untrusted HTTP input must
  never be silently upgraded.
- **Fast detection:** `rg -n 'validate_revision|\.revision\.as_deref\(\)|dispatch_browser_intent' crates/modules/rustok-page-builder/admin/src`.
- **Verification:** Browser-intent mutation/selection unit regressions authored,
  unrun; both host/browser transports must be tested end-to-end.

### P-FLY-STALE-SAVE-ACK — acknowledgements apply only to their snapshot

- **Category:** Browser/editor state transitions, optimistic concurrency and
  the side-effect completion dimension.
- **Observed defect:** A save started for command sequence N, then a new edit
  advanced to N+1. The success handler unconditionally cleared `dirty` and
  overwrote the draft hash with the hash of the earlier saved snapshot.
  Separately, a successful browser response without `dirty` erased a parked
  revision-conflict warning, even though no save was confirmed.
- **Canonical correction:** Carry the submitted sequence into save completion,
  and clear the dirty state only when the current sequence still matches.
  For persisted failure state, only a response that explicitly confirms a
  clean working copy (`dirty: false`) may clear the warning. In JavaScript:
  `if (state.dirty === false) clearSaveFailure(pageId)`; in Rust, compare
  `saved_sequence == current_sequence` before clearing `dirty`.
  A stronger cross-transport contract should also correlate every response
  with a unique request token; do not mistake a successful HTTP status for
  a verified persisted revision.
- **Fast detection:** `rg -n 'SaveSucceeded|save_started_sequence|settleSaveFailure|dirty ===' crates/ui/fly`.
- **Verification:** Unit and browser regressions authored but not executed;
  mounted-host optimistic concurrency remains maintainer verification.

### P-SETTINGS-MIXED-REVISION-SNAPSHOT — read the value with its revision

Category: optimistic concurrency. Dimensions: snapshot integrity and order of operations.

The static module lifecycle projection used separate autocommit reads for
`tenant_modules.settings` and `module_static_tenant_lifecycle.revision`.
If a save commits between those reads, an operator can receive an old
document with the new revision. A subsequent CAS accepts the stale document
and can erase the intervening change.

Read the value and revision in one owner-issued snapshot. When reusing
separate store queries, keep both on the same connection and transaction.
Use repeatable-read isolation for PostgreSQL multi-statement snapshots.

```rust
let tx = begin_snapshot_transaction(db).await?;
let values = load_overrides(&tx, tenant_id).await?;
let revisions = load_revisions(&tx, tenant_id, &values).await?;
tx.commit().await?;
```

Detect with `rg -n 'tenant_override_snapshots|static_lifecycle_snapshots' crates/modules/rustok-modules/src`
and inspect every operator read that builds a single revisioned settings document.
See the [static lifecycle projection](../../crates/modules/rustok-modules/src/lifecycle_writer.rs).

### P-GENERATION-ACK-BEFORE-CACHE-EFFECT — checkpoint only after invalidation

- **Category:** Cache consistency, authorization projection freshness and
  concurrent delivery/recovery.
- **Observed defect:** Durable-generation reconciliation acknowledged a
  generation but never invalidated the separate effective-policy cache
  after missing one or more tenant invalidations. An in-order handler
  likewise advanced its tracker before applying the effect.
- **Remediation:** Use a shared transition mutex, evict all effective
  policies and shared backends on an advanced/unverified recovered
  generation, and move normal acknowledgement after cache invalidation.
  On unexpected invalidation keys use full-cache eviction, not a silent
  selective-invalidation miss. Preserve the canonical `*` global key,
  and reject a nil tenant UUID as an invalid selective-invalidation key.
  A lifecycle envelope with the canonical platform nil sentinel is a global
  invalidation, not an invalid tenant key: classify it before rotating the
  tenant generation, using `platform_wide_policy_event(event, envelope.tenant_id)`.
  The same classification controls the synchronous local policy eviction.
- **Verification:** Unit source tests cover gap, changed/unchanged
  reconciliation, unrelated tenant policies and malformed keys; unrun.

### P-MANIFEST-DEPENDENCY-DRIFT — Compare mandatory edges in both directions

**Build composition.** Preconditions and branch completeness.

[Digital Case](../../modules.digital-case.toml) omits DigiSeller's Digital
Keys requirement. The [server catalog](../../apps/server/src/modules/manifest/validation.rs)
adds Customer to Commerce even for guest use. Taking the union before
comparison hides the omission and preserves the extra requirement.

Compare normalized mandatory slug sets before merging. A complete project
projection must match in both directions. A partial catalog entry may
inherit package requirements. Check it for extra mandatory edges and verify
the final resolved set. Report differences with the profile and consumer.
Check version constraints separately. Keep co-requisites and operation-level
bindings distinct. For two Rust `BTreeSet` values, compute both differences.

```rust
let missing: Vec<_> = required.difference(&declared).collect();
let extra: Vec<_> = declared.difference(&required).collect();
```

Locate the cases with `rg -n 'digiseller_connector|digital_key|commerce|customer' modules.digital-case.toml crates/modules/rustok-{digiseller-connector,commerce}/rustok-module.toml apps/server/src/modules/manifest/validation.rs`.
Repeat the [profile and preview checks](../modules/module-presets-plan.md#module-interaction-review)
with both missing and unexpected edges.

### P-MANIFEST-PACKAGE-DISCOVERY — Resolve declared package paths

**Build composition.** Preconditions and branch completeness.

The [server feature check](../../scripts/ci/modules-manifest-features.mjs)
guessed a directory from each slug and treated a failed read as absence of a
runtime entry. The [preset review](../modules/module-presets-plan.md#composition-review-on-2026-12-12)
found 15 skipped packages, including all four AI connectors. For example,
the former `ai_blog_connector` lived in `rustok-ai-blog-connector`.

Resolve each first-party path entry through its manifest path and verify the
package slug. Fail on unreadable or invalid metadata before deciding whether
the package declares a runtime entry. For a trusted workspace path, use the
existing Manifest reader.

```rust
let package = rustok_manifest::load_module_package_manifest(
    workspace.join(declared_path).join("rustok-module.toml"),
)?;
```

Find directory guesses with `rg -n -F 'rustok-${slug}' scripts/ci`. In a
negative fixture, remove one required connector feature from its Cargo group
and require the diagnostic to name the missing connector.

### P-OPTIONAL-UI-FEATURE-PROPAGATION — Preserve optional module selection

- **Category:** Build composition. **Logic dimensions:** Preconditions and branch completeness.
- **Failure mode:** The host wiring checker required a strong dependency feature
  for Digital Keys even though the UI crate was selected by a dedicated optional
  feature. The same optional pattern is used by Forms and AI. Adding a strong
  edge to each host profile activates the UI crate in builds that omit it.
- **Owner contract:** Keep UI selection explicit. Validate and accept Cargo's
  weak propagation for optional dependencies.

```toml
[features]
ui-example = ["dep:example-admin"]
hydrate = ["example-admin?/hydrate"]
```

Find these declarations with `rg -n '\?/hydrate|\?/ssr' apps/admin/Cargo.toml`.

### P-OPTIONAL-EDITOR-AVAILABILITY — Guard optional editor controls

- **Category:** Module integration. **Logic dimensions:** Admission and side-effect completeness.
- **Failure mode:** Product's two editor implementations mount SEO controls
  without checking whether SEO is enabled for the tenant. The Leptos panel
  can request SEO data while unavailable. The Next card still offers edits
  through Product's separate metadata fields.
- **Owner contract:** Mount optional controls only after resolving effective
  availability and the applicable grant. Hide and stop requests on loss of
  availability. Keep the base editor and saved owner values intact. Reject
  stale calls on the server. Digital Keys already separates the Accounting
  and Flex visibility checks. [Canonical rule](../UI/module-package-architecture.md#optional-integrations-inside-module-editors)

```tsx
{access.can_read_journal === true && (
  <AccountingSection
    scope={graphqlScope}
    access={access}
    revision={journalRevision}
  />
)}
```

The [workspace response](../../crates/modules/rustok-digital-key/CRATE_API.md#platform-capability-bindings)
combines binding, effective module policy and operation grants. Recheck
them at the target operation. Find SEO mount points with `rg -n 'SeoEntityPanel|ProductSeoCard' crates/modules apps/next-admin/packages` and follow the request and its server admission.

### P-OPTIONAL-OWNER-PORT-EDGE — Keep optional provider implementations out of consumers

- **Category:** Build composition. **Logic dimensions:** Preconditions and branch completeness.
- **Failure mode:** SEO imported a read-port re-export from the Media runtime.
  Cargo linked the owner implementation even when no Media provider was selected.
- **Owner contract:** Import optional collaboration ports from the provider's
  contract crate. The host selects and injects the implementation; the consumer
  follows its documented behavior when no provider is available. Check the
  normal/build dependency graph as well as the declared feature list.

```sh
cargo tree --locked -p rustok-seo -e normal,build --prefix none |
  grep -E '^rustok-media v'
```

The command must find no Media runtime crate; `rustok-media-ports` may remain.

### P-FLEX-LOCALE-STORAGE-SCOPE — Keep authoring in the exact storage scope

- **Category:** Localized owner data. **Logic dimensions:** Preconditions, state transitions and side effects.
- **Failure mode:** The shared Flex resolver displayed historical inline metadata as localized copy. The Accounting mutation also applied display fallback to its response after writing an empty target locale. A caller could receive one locale's value while editing another.
- **Owner contract:** Resolve display fallback from eligible persisted locale rows. Base authoring and its response on the exact locale. A write that reconciles a field's previous storage scope preserves the already-authored target value and applies the explicit patch last.

```rust
let localized = values.localized.get(&locale).cloned().unwrap_or_default();
let prepared = prepare_attached_values_update_from_values(
    schema, &locale, &Value::Object(values.shared), Value::Object(localized), payload,
)?;
```

Find scope crossings with `rg -n 'prepare_attached_values_update_from_values|resolve_attached_payload_from_values' crates`. Check the merge input and mutation readback separately from the display query.

### P-LOCALE-GENERATION-TRANSITION-RACE — serialize effects with checkpoints

- **Category:** Concurrent cache invalidation, durable generation offsets,
  and operational readiness.
- **Observed defect:** Separate tasks shared an atomic tracker but not the
  asynchronous sequence around its observations, local cache clearing,
  acknowledgements and the global readiness flag.
- **Remediation:** Share one per-listener async transition lock between all
  cloned task owners, covering both event application and reconciliation
  through the readiness update. Preserve durable generation checks.
- **Verification:** Tokio regression confirms both entrypoints are fenced
  by a lock held by another clone; not executed.

### P-REGISTRY-PUBLISH-GUARD-PARITY — one route recognizer for auth boundaries

- **Category:** Authorization routing and request framing.
- **Observed defect:** The outer registry middleware matched an exact
  publication URL while the actual policy accepted terminal slashes. The
  canonical publication route could enter an unprotected handler via a
  distinct path spelling if the transport exposed a matching alias.
- **Remediation:** Reuse the publish policy's canonical path predicate at
  the outer interception point. When serializing a normalized request body,
  remove obsolete content-length *and* transfer-encoding metadata.
- **Verification:** Source tests cover multiple trailing slash spellings,
  HTTP methods and normalizing-body framing; unrun.

### P-CORS-IMPLICIT-LOOPBACK — bind hosts do not grant browser trust

- **Category:** Web security and configuration fail-closed behavior.
- **Observed defect:** A production CORS layer enabled credentials and
  automatically allowed a localhost origin when configuration was missing,
  invalid, or derived from a wildcard bind address.
- **Remediation:** Require explicit HTTP(S) browser origins in production,
  reject URL credentials and non-origin components, and leave the
  allow-list empty when none is valid. Reject unspecified IPv4/IPv6 bind
  addresses even when entered explicitly, instead of converting them
  into localhost browser authority. Preserve explicit configuration entries
  until the common validator runs; use bind-host rewriting only for the
  development fallback. Validate raw authority syntax before URL parsing
  can erase paths or control characters. Same-origin HTTP is unaffected.
- **Verification:** Regression scenarios for missing/invalid origins,
  explicit environment bind addresses, valid mixed lists, raw URL syntax
  and development bind-host fallback; unrun.

### P-DISPATCHER-SHUTDOWN-REGISTRATION-RACE — shutdown owns each published task

- **Category:** Background task lifecycle, startup admission and graceful shutdown.
- **Observed defect:** A worker startup reservation fenced competing
  initializers but did not serialize the final check-stop/spawn/handle
  publication with the shutdown snapshot. A direct entrypoint outside
  router bootstrap could leak a late background dispatcher or one of
  its four recovery worker handles.
- **Remediation:** Share one per-runtime synchronous registration
  mutex between dispatcher and all four child worker publication
  paths and each corresponding shutdown handle take; recheck stop
  with the mutex held, and release it before joining. Use a drop-safe
  startup reservation for product-media. The rate-limit registry follows the
  same publication fence and retains its closed state after draining; removing
  a terminal registry would allow a late initializer to recreate it.
- **Verification:** Concurrent stop-vs-start and snapshot-vs-registration
  Tokio regressions for dispatcher and child workers authored but unrun.

### P-EVENT-TRANSPORT-LOSING-INSERT — losing CAS must use the owner

- **Category:** Publication correctness and concurrent startup.
- **Observed defect:** A transactional EventBus caller could race
  `shared_insert_if_absent`, lose the registry insert, and still use its
  own unregistered default transport, diverging from the process's
  selected forwarder transport.
- **Remediation:** Resolve the writer through the published Events runtime
  graph or the writer registered for a registry-only host. Reject transactional
  writes and leave the outbound bus closed until a writer is registered.
  The delivery factory must reuse the published runtime graph: replacing
  the listener bus while the dispatcher retains its prior subscription
  disconnects relay delivery. Serialize construction and return the existing
  graph before reading mutable desired deployment settings.
  Apply the same rule to the host cache singleton: a failed insert followed
  by a separate lookup must never fall back to an unregistered cache bus.
  Detect split singleton resolution with
  `rg -n 'shared_insert_if_absent|unwrap_or\(candidate\)' apps/server/src/services`.
- **Verification:** Concurrent early callers cannot register a writer.
  Runtime tests cover the configured transport identity and local delivery.
  The PostgreSQL fixture delivers an outbound event to a module handler via
  Iggy on a schema without `sys_events`.

### P-TENANT-ERROR-INPUT-REFLECTION — do not echo untrusted routing facts

- **Category:** HTTP error confidentiality and bounded response envelopes.
- **Observed defect:** Public tenant-resolution messages used an internal
  error Display containing untrusted hostnames, asserted slugs and
  validation reasons, with no response-size bound.
- **Remediation:** Preserve typed internal diagnostics and the current
  HTTP status/error-code mapping; return a fixed public message for
  every error class. Follow the existing tenant context-load pattern.
- **Verification:** Response-level Tokio regression checks redaction,
  bounded size and error-code/status preservation across variants; unrun.

### P-HTTP-UNBOUNDED-TRACE-CONTEXT — trace metadata is untrusted input

- **Category:** Unbounded tracing cardinality, credential exposure and log integrity.
- **Observed defect:** Pre-routing traces copied arbitrary client HTTP header
  strings and custom method names directly into request spans.
- **Remediation:** Preserve legitimate UUID/hex tracing identities and valid
  W3C traceparent, but redact arbitrary or oversized values from span fields.
  Map extension HTTP methods to a fixed `OTHER` category; do not change
  transport propagation or routing behavior.
- **Verification:** Focused pure unit tests for accepted identifiers, malformed
  and overlong values, traceparent IDs and extension methods; unrun.

### P-HTTP-RAW-PATH-TRACE — pre-routing spans must not expose URL segments

- **Category:** Sensitive diagnostic data and untrusted request paths.
- **Observed defect:** HTTP edge traces emitted `request.uri().path()`;
  metrics-auth and rate limit repeated it. Additional inspection found
  identical raw-path logging in seven middleware files for tenant, auth,
  locale, channel, security headers and registry authorization. Unknown
  routes and dynamic segments can contain identifiers and reset tokens.
- **Remediation:** Emit a closed family label before routing. Use exact
  static health/metrics/GraphQL labels and generic API/admin/default
  categories; never interpolate arbitrary path components. Preserve the
  original URI for actual routing, auth/tenant and rate-limit matching.
  Reuse the same vocabulary across all middleware; registry diagnostic
  methods have a separate fixed group. Matched Axum templates remain
  available after routing for Prometheus HTTP labels.
- **Verification:** Unit source regressions cover sensitive nested paths and
  segment-boundary lookalikes; unrun.

### P-QUERYRESULT-DECODE-ORDER — preserve SQL-only metadata before mapping

- **Category:** Rust type safety at data-store projection boundaries.
- **Observed defect:** A result variable was shadowed after decoding into a
  minimal public receipt; a later SQL-only lease inspection was attempted on
  the decoded type, causing an uncompilable branch.
- **Remediation:** Compute the lease-expiry boolean from `QueryResult` before
  decoding to the privacy-preserving public receipt. Keep the raw broker
  claim state and the externally exposed receipt DTO separate.
- **Verification:** Static source-order guard; Rust compilation not run.

### P-DLQ-OBSERVER-SINGLE-OWNER — scanning and reporting share a shutdown fence

- **Category:** Lifecycle supervision and concurrent optional observers.
- **Observed defect:** The physical DLQ scanner and its telemetry companion
  used non-atomic check-then-spawn registry updates. Competing bootstrap and
  direct calls could orphan Tokio handles, and shutdown could snapshot before
  a late starter published the task.
- **Remediation:** Use one short synchronous registration mutex for both
  companions and have shutdown acquire it before taking the worker snapshot.
  Check stop and retained task liveness under the mutex before publishing.
  Treat disabled/unavailable/not-applicable static records differently from
  finished live tasks; preserve the latter for shutdown accounting. Observer
  failure remains non-blocking for event delivery.
- **Verification:** Completed-task and post-stop admission tests for both
  companion paths, plus static lifecycle markers; unrun.

### P-OBSERVER-LIFECYCLE-OWNERSHIP — observation tasks need a single owner

- **Category:** In-process concurrency, health and graceful shutdown.
- **Observed defect:** Independent read-only observers used
  `shared_contains::<ObserverHandle>()` before spawning and then overwrote
  the registry with `shared_insert`. Concurrent starts could orphan a
  `JoinHandle`; a retained exited task falsely represented active metrics.
- **Remediation:** Acquire a typed atomic startup reservation before
  publishing the observer, retain it on successful publication, release it
  automatically on failure, and inspect `JoinHandle::is_finished` before
  returning idempotent success. Protect the stop-check and handle publication
  with a shared mutex that shutdown also acquires before taking its handle
  snapshot. Reject admission after the shared shutdown signal; preserve any
  old handle so shutdown accounting can observe it.
- **Detection:** Inspect read-only observers along with durable consumers:
  non-effectful tasks can still leak resources, leave stale gauges and
  misreport lifecycle state. New tests cover exited Tokio tasks and contested
  in-process startup.

### P-DLQ-AMBIGUOUS-PUBLISH — lease expiration is not proof of failure

- **Category:** Durable external side effects, retry and crash recovery.
- **Observed failure:** `publishing` poison receipts were automatically
  reclaimable after lease expiry; on an Iggy publish error, the server would
  release its claim and resend. A broker can accept a message and lose its
  response, so neither the transport error nor lease expiry proves that an
  earlier publish did not happen.
- **Remediation:** Preserve the pending publishing receipt and stable source
  identity; return `Busy` while the attempt remains leased and
  `ReconciliationRequired` after expiry. Do not release or repeat the
  external send after an uncertain outcome. Retain the original source offset
  until a persisted confirmed publish allows acknowledgment. A late
  publisher can still settle the original claim. Operator recovery requires
  effect-owner evidence and an audited, fenced decision.
- **Verification:** Exercise an expired claim and concurrent publisher in
  SQLite and PostgreSQL; ensure the second publisher cannot publish and the
  original can still persist the confirmed result. Existing tests and
  verification contracts were updated but have not been executed.

### P-WORKER-SHUTDOWN-ADMISSION — stop after awaits, before new effects

- **Category:** Concurrency, lifecycle shutdown and durable retry; **logic
  dimensions:** order/concurrency, side-effect completeness and state
  transition integrity.
- **Observed failure:** Checking a stop flag only at an outer polling-loop
  boundary allows a bounded inner loop to claim more durable items after the
  stop request. Similarly, an `await` between a batch entry's stop check and
  its first effectful operation makes the earlier admission obsolete. A broker
  consumer's `tokio::select!` may also return the delivery branch when receive
  and shutdown become ready simultaneously.
- **Correct handling:** Finish the operation whose claim/effect boundary was
  already entered, including its transactional receipt or failure transition.
  Before the next claim, retry phase, newly received broker message, or effect
  after a policy `await`, re-read the subscribed stop flag and exit if
  signaled. Leave a broker delivery unacknowledged if received after stop. Do **not** cancel a
  transaction halfway through its owner-managed recovery semantics.
- **Detection:** Inspect `for` / `while` batches and the awaited steps
  between `stop_rx.borrow()` and effectful service calls, including
  `tokio::select!` receive branches; start with
  `rg -n 'claim_next|process_candidate|materialize_source_inbox|process_fanout_job|stop_rx.borrow' apps/server/src/services`.
  The existence of a stop check at the top of the outer worker loop is not
  proof of a shutdown boundary inside a cycle.

### P-WORKER-STARTUP-LIVENESS — dead handle is not readiness

- **Category:** Concurrent startup and durable worker lifecycle; **logic dimensions:** state transitions, side effects, and order/concurrency.
- **Root cause:** A worker can exit while its owned `JoinHandle` remains in the
  runtime's typed registry. `shared_contains::<WorkerHandle>()` answers only
  whether the handle was published, not whether its task is still alive.
  Treating that as successful bootstrap hides a stalled consumer.
- **Remediation:** Check the retained handle's `is_finished()` status in the
  initial preflight, the failed-reservation contender, and the post-claim
  double-check. A live handle permits idempotent success. A missing handle
  may acquire the atomic startup claim. A terminated handle must return an
  observable error while remaining owned for shutdown/join accounting. Do
  not blindly spawn another consumer with an unacknowledged offset or effects.
  A scheduler with a documented stopped-host no-op must distinguish a retained
  handle from an absent, already drained handle under its startup/shutdown
  registration lock. In `apps/server/src/services/app_runtime.rs`, both
  module-work and Workflow cron had invoked the stop-aware liveness guard
  before the explicit no-op, returning an error even after the handle was
  drained. The corrected ordering preserves the retained-handle error and
  the absent-handle stop check; regression coverage is source-only.
  Dispatcher-owned paid-order, marketplace financial, payment-provider and
  Product Media recovery workers had the same retained-handle false success.
  Their synchronous constructors share one registration gate with shutdown,
  so the canonical liveness check, reservation and publication can all occur
  inside that gate. Return the child startup error through dispatcher bootstrap,
  preserve the handle for shutdown, and release a claim when an optional
  dependency is absent. Focused regression authored, unrun.

  ```rust
  if published_worker_running::<WorkerHandle>(
      ctx, "worker name", WorkerHandle::is_finished,
  )? {
      return Ok(());
  }
  ```

- **Detection:** `rg -n 'shared_contains::<.*WorkerHandle>' apps/server/src/services`
  then inspect the worker's early-return, contention, and post-claim branches
  against the actual task liveness and owner recovery contract.

For `P-ID-ENTROPY`, Forum's route identifier changed from 12 to 16 hex
characters in `1c5a07dc8b`; this does not establish that a collision occurred.
The current [Forum route owner](../../crates/modules/rustok-forum/src/services/topic_route.rs)
generates and accepts 16 characters, and [Search](../../crates/modules/rustok-search/src/engine.rs)
accepts both canonical 16-hex owner routes and legacy 12-hex route projections,
eliminating route contract drift while preserving backwards compatibility.

The confirmed-cases inventory is intentionally narrower than the pattern
catalog. Add a concrete affected path, historical change or reproduction, and
verification status before describing another pattern as an observed defect.

The Forum error adapter currently searches formatted error details for SQLSTATE
and trigger tokens. This is a source-level candidate for
`P-SQLSTATE-DISCRIM`; a specific misclassification against a PostgreSQL error
has not been reproduced. [Forum error adapter](../../crates/modules/rustok-forum/src/error.rs)

The Alloy executor currently discards errors from `record_error` after a script
failure. If persistence fails, the failed execution may not advance the counter
used to disable a repeatedly failing script, and the accounting failure is not
reported by that call site. This is a confirmed source-level failure branch,
not evidence that such a persistence failure has occurred in production.
`P-ANTI-SWALLOW` reports the call for review. See the
[executor](../../crates/modules/alloy/src/runner/executor.rs),
[registry implementation](../../crates/modules/alloy/src/storage/sea_orm/mod.rs),
and [threshold](../../crates/modules/alloy/src/model/script.rs).

In AI accounting, two branches turn rollback errors into `None` and discard
them. A rollback failure is therefore not reported at those call sites; whether
the affected database connection recovers depends on the driver and runtime.
See [accounting](../../crates/modules/rustok-ai/src/accounting.rs).

The AI admin [approval actions](../../crates/modules/rustok-ai/admin/src/ui/components/chat_session_panel.rs)
previously discarded the transport result and refreshed the session for both approve and reject.
They now capture any transport error into an `action_error` reactive signal and display an error banner to the operator on failure.

---

### P-REVISION-REFUSAL-FACTS — recognize only genuine predecessor conflicts

- **Category:** error mapping / state transition integrity.
- **Observed defect:** Product SKU revision refusal classification accepted equal revisions
  and integer spellings that the write admission parser rejected (leading zeroes or plus
  signs). This could turn a validation failure into a conflict in the public response
  and command receipt classification.
- **Canonical correction:** Reuse the owner revision admission parser and require an
  actual mismatch. For positive revision counters, reject nonpositive stored predecessors
  before incrementing. In the existing reserved-message contract:
  `match (parse(expected), parse(current)) { (Ok(a), Ok(b)) => a != b, _ => false }`.
  Keep the typed public codes unchanged; prefer typed owner facts for new contracts.
- **Detection:** `rg -n 'revision_conflict_of|expected_variant_revision|next_revision' crates/modules/rustok-product/src`.
- **Evidence:** [Product revision control](../../crates/modules/rustok-product/src/services/catalog/concurrency.rs),
  [command-port mapping](../../crates/modules/rustok-product/src/catalog_command_port.rs).
  Focused regression sources authored, not executed.

### P-SCOPED-PROJECTION-FALLBACK — never substitute a broader stock scope

- **Category:** scope integrity / branch completeness.
- **Observed defect:** Product storefront detail reused the unscoped variant quantity
  when the Inventory channel map omitted an identity, contradicting Inventory's
  own public projection and potentially displaying stock outside the sales channel.
- **Canonical correction:** Consume only the selected scope's authoritative result.
  Inventory's public quantity contract maps missing entries to zero
  (`map.get(&variant_id).copied().unwrap_or(0)`), preserves signed values and
  propagates provider errors. Never reuse a broader projection as proof of availability.
- **Detection:** `rg -n 'apply_public_channel_inventory_to_product|resolve_variant_inventory_quantity' crates/modules/rustok-product`.
- **Evidence:** [Product public projection](../../crates/modules/rustok-product/src/services/catalog/helpers.rs),
  [Inventory public projection](../../crates/modules/rustok-inventory/src/services/public_channel.rs).
  Focused regression sources authored, not run.

### P-BATCH-PRICE-IDENTITY — reject repeated and ambiguous price positions

- **Category:** batch admission / deterministic state transitions.
- **Observed defect:** Pricing batch authoring repeatedly updated one logical
  channel/currency position and used `.one()` on potentially ambiguous stored
  matches, unlike the single-row writer.
- **Canonical correction:** Under the SKU lock, admit the full input using the
  normalized currency and resolved Channel UUID as the duplicate key; reject
  multiple exact stored matches through the shared bounded row selector
  (`.limit(2).all(...)`). Preserve one transaction and one catalog predecessor
  advancement for the successful batch.
- **Detection:** `rg -n 'set_prices|unique_existing_price|admit_batch_price_identity' crates/modules/rustok-pricing/src`.
- **Evidence:** [Pricing commands](../../crates/modules/rustok-pricing/src/services/pricing/commands.rs).
  Focused regression sources authored, not executed.

### P-MONEY-STORAGE-RANGE — currency representability is not storage representability

- **Category:** persistence admission / monetary integrity.
- **Observed defect:** Pricing accepted major-unit values that fit the platform
  currency minor-unit i64 but exceeded the narrower NUMERIC(16,6) price columns,
  exposing callers to database overflow after validation.
- **Canonical correction:** The storage owner intersects its real nonnegative
  decimal range and scale with the exact currency rule. Apply it to both money
  fields in authoring, bootstrap and stored-price validation. Product consumes
  the typed owner refusal; it does not copy the storage bound. Do not round or
  clamp submitted values to make them fit.
- **Evidence:** [Pricing validation](../../crates/modules/rustok-pricing/src/services/pricing/types.rs),
  [Pricing bootstrap](../../crates/modules/rustok-pricing/src/services/bootstrap.rs),
  [Product adapter](../../crates/modules/rustok-pricing/src/integrations/product_pricing_port.rs).
  Boundary regressions authored, not executed.

### P-SCOPED-MUTATION-POSTCOMMIT-READ — do not rediscover the committed target

- **Category:** mutation response integrity / scoped selection.
- **Observed defect:** Pricing percentage-rule projection committed a list
  update, then searched an unscoped active-list projection. A channel-scoped
  list disappeared from that projection; expiry or concurrent writes could
  also substitute a refusal or a later value for the committed mutation.
  Forum category create and update also read the Taxonomy projection after
  commit, so a provider failure could report a failed command after the
  category and route alias were already saved.
- **Canonical correction:** capture the exact saved row and requested
  translation projection inside the owner transaction, validate stored
  percentage precision before commit, and return the captured result only
  after successful commit. Do not claim this solves unknown commit outcomes.
- **Evidence:** [Pricing commands](../../crates/modules/rustok-pricing/src/services/pricing/commands.rs),
  [Pricing service regression](../../crates/modules/rustok-commerce/tests/pricing_service_test/price_list.rs),
  [Forum category commands](../../crates/modules/rustok-forum/src/services/category.rs).
  Regression sources authored, not executed.

### P-CHANNEL-PRICE-ALIAS-IDENTITY — resolve before selecting a price row

- **Category:** identity / scoped mutation.
- **Observed defect:** Direct base-price writers verified a Channel UUID/slug
  but searched using the submitted nullable tuple. A later request using
  another alias inserted a second row for the same channel/currency/tier.
- **Canonical correction:** Resolve the tenant Channel, match its UUID or
  current slug-only row, and share that predicate with discount preview.
  Reject multiple matches; preserve the existing row ID and scope. Keep
  unscoped and other-channel rows separate and list override scope exact.
- **Evidence:** [Pricing commands](../../crates/modules/rustok-pricing/src/services/pricing/commands.rs),
  [shared predicate](../../crates/modules/rustok-pricing/src/services/pricing/queries.rs),
  [regression](../../crates/modules/rustok-commerce/tests/pricing_service_test/price_set.rs).
  Historical duplicates require reconciliation; regression source unexecuted.

### P-PRICE-EVENT-FACTS — encode exact stored predecessor and successor

- **Category:** event integrity / transactional state.
- **Observed defect:** PriceUpdated rounded the previous stored amount and
  converted failures into absence, while the successor was taken from input.
- **Canonical correction:** only a missing row yields a missing predecessor;
  invalid stored money refuses ordinary mutation. Verify exact persisted
  successor money and currency before publishing, derive catalog scope from
  the saved row, and retain the single transaction and revision advance.
- **Evidence:** [Pricing commands](../../crates/modules/rustok-pricing/src/services/pricing/commands.rs),
  [regression](../../crates/modules/rustok-commerce/tests/pricing_service_test/price_set.rs).
  Historical invalid money requires reconciliation; regressions authored, unrun.

### P-INVENTORY-BOOTSTRAP-OWNERSHIP — supplied location snapshots are not authority

- **Category:** transactional ownership / lock ordering.
- **Observed defect:** Initial inventory bootstrap inserted tenant-less
  item and level records using a supplied warehouse snapshot, without
  proving the SKU parent tenant or current active warehouse ownership.
- **Canonical correction:** Admit the entire bounded SKU batch and lock
  verified tenant-owned variants before location creation or locking.
  The low-level writer repeats the SKU proof and verifies the saved
  active location by tenant and ID before any bookkeeping write.
- **Evidence:** [Inventory bootstrap](../../crates/modules/rustok-inventory/src/services/bootstrap.rs),
  [Product adapter](../../crates/modules/rustok-inventory/src/product_inventory_port.rs),
  [regressions](../../crates/modules/rustok-commerce/tests/inventory_quantity_writes.rs).
  Source regressions authored, not executed.

### P-RESERVATION-CLAIM-COVERAGE — counters do not replace active claims

- **Category:** reservation integrity / current-state admission.
- **Observed defect:** Anonymous reserve could increase a counter already
  below the total live ledger claims, including keyed reservations. A bounded
  aggregate that omitted overflow groups could also misrepresent them as zero.
- **Canonical correction:** Under the shared item lock, read the exact level
  and prove its counter covers all active claims at that location. Refuse
  aggregate overflow explicitly, match original counters on update, and
  preserve existing allocation history. Do not automatically repair counters.
- **Evidence:** [Inventory service](../../crates/modules/rustok-inventory/src/services/inventory.rs),
  [regression](../../crates/modules/rustok-commerce/tests/inventory_quantity_release.rs).
  Regression source authored, not executed.

### P-INVENTORY-PHYSICAL-COUNTERS — signed availability is not negative physical stock

- **Category:** shared arithmetic / read-write parity.
- **Observed defect:** Native availability accepted negative stocked or
  incoming counters while Product projection rejected them. Duplicate
  item/level identities could also inflate projected stock.
- **Canonical correction:** Reuse the checked owner projection reducer for
  native response arithmetic, reject all negative physical counters and
  duplicate identities, and apply the same selected-level bound per item.
  Retain signed net availability for backorders and exact wide accumulation.
  Anonymous release refuses negative physical stock before mutation.
- **Evidence:** [quantity reducer](../../crates/modules/rustok-inventory/src/services/quantity.rs),
  [native service](../../crates/modules/rustok-inventory/src/services/inventory.rs),
  [regressions](../../crates/modules/rustok-inventory/src/services/quantity/tests.rs).
  Source-only evidence; tests not executed.

### P-INVENTORY-BOUNDED-IDENTITY-READ — refuse ambiguity and truncation

- **Category:** identity / bounded projection.
- **Observed defect:** Native inventory reads and reservation selection
  could choose the first item for a SKU; catalog quantity projections
  materialized unbounded rows before checking arithmetic bounds.
- **Canonical correction:** Probe at most two native item matches and
  refuse ambiguity. Share chunked projection loaders with an overflow
  sentinel and per-item original level bound before channel filtering.
  Never return a truncated projection as authoritative stock.
- **Evidence:** [Inventory service](../../crates/modules/rustok-inventory/src/services/inventory.rs),
  [projection loaders](../../crates/modules/rustok-inventory/src/services/quantity.rs),
  [regression](../../crates/modules/rustok-inventory/src/services/quantity/tests.rs).
  Source-only evidence, not executed.

### P-INVENTORY-EXACT-SAVED-QUANTITY — verify the persisted successor

- **Category:** transactional effect / event integrity.
- **Observed defect:** A successful conditional counter update could return
  one affected row while storage rewrote counters, leaving the planned
  availability, event and actual persisted state inconsistent.
- **Canonical correction:** Retain the complete bounded locked predecessor,
  change only the target stocked counter in the expected successor, and
  verify the saved levels before publishing source history or events.
- **Evidence:** [quantity writer](../../crates/modules/rustok-inventory/src/services/quantity.rs),
  [regression](../../crates/modules/rustok-commerce/tests/inventory_quantity_writes.rs).
  Regression source authored, not executed.

### P-BACKORDER-OWNER-PROOF — caller policy snapshots do not authorize availability

- **Category:** ownership / stale policy admission.
- **Observed defect:** The exported channel availability check returned
  true for a caller-supplied continue policy before proving SKU ownership
  or checking current Product policy.
- **Canonical correction:** Validate request shape, resolve the tenant-owned
  SKU and parent, and use current owner policy for advisory availability.
  Preserve the separate locked allocation contract and do not treat a
  compatibility projection input as authorization.
- **Evidence:** [public channel check](../../crates/modules/rustok-inventory/src/services/public_channel.rs),
  [regression](../../crates/modules/rustok-commerce/tests/inventory_reservation_channel.rs).
  Source regression authored, not executed.

## 1. Core Philosophy: The 6 Universal Logic Dimensions

Under [AGENTS.md §4](../../AGENTS.md), verify the affected behavior and its owner contract across the **6 Universal Logic Dimensions**. Use source matches to find code to inspect. A match alone cannot establish a behavioral defect:

```mermaid
flowchart TD
    D1["1. Preconditions & Bounds<br/>(Fail-closed, settings validation, limits)"]
    D2["2. Branch Completeness<br/>(Zero error swallowing, no dummy Ok masks)"]
    D3["3. State Transition Integrity<br/>(DB CHECK constraints, monotonic status)"]
    D4["4. Side-Effect Completeness<br/>(Atomic outbox, lock release, cache flush)"]
    D5["5. Algorithmic Correctness<br/>(Entropy, math precision, collision handling)"]
    D6["6. Concurrency & TOCTOU<br/>(Lock-before-check, advisory locks, isolation)"]

    D1 --> D2 --> D3 --> D4 --> D5 --> D6
```

---

## 2. Catalog of Platform Patterns

### Pattern 1: Scope-Generic Deduplication (`P-SCOPE-GENERIC`)
* **Category:** Structural Architecture & Code Deduplication
* **Problem:** In complex modules, multiple entities require nearly identical storage, multi-layer inheritance, or batch insertion logic (e.g. category visibility, category moderation, topic visibility, reply policies). Writing separate services for each entity creates thousands of lines of copy-pasted SQL/SeaORM queries.
* **Pattern Solution:** The following generic interface is illustrative.
  Forum's actual scope types and ownership live in
  [audience_policy.rs](../../crates/modules/rustok-forum/src/services/audience_policy.rs).
  1. Define a marker trait `EntityScope` with static metadata:
     ```rust
     pub trait EntityScope: Send + Sync + 'static {
         const NAME: &'static str;
         const TABLE_PREFIX: &'static str;
         const SUBJECT_COLUMN: &'static str;
     }
     ```
  2. Implement a single generic struct with `PhantomData<S>`:
     ```rust
     pub struct PolicyEngine<S: EntityScope> {
         pub subject_id: Uuid,
         pub constraints: Option<AudienceConstraints>,
         _marker: PhantomData<S>,
     }
     ```
  3. Keep the shared storage functions (`insert_*_raw`, `load_*_raw`) parameterized and tested in a single submodule.
  4. **Preserve External DTOs:** Convert generic internals into strongly-typed public DTOs (`ForumCategoryModerationAudiencePolicy`, `SellerAudiencePolicy`) or type aliases. Public transports and OpenAPI/GraphQL schemas must never leak internal generic structures.
* **Anti-Pattern (Forbidden):**
  * Copy-pasting this generic engine into unrelated modules where the data model does not match.
  * Creating speculative scopes without an existing canonical consumer.

---

### Pattern 2: Database-Enforced State Invariants (`P-DB-CHECK`)
* **Category:** State Transition & Data Integrity
* **Problem:** Application-level validation is fragile. Migrations, raw SQL updates, or missed application branches can leave rows in corrupted states (e.g. `status = 'archived'` while `is_locked = false`, or `deleted_at IS NOT NULL` while `status = 'active'`). A database trigger can also overwrite a valid application update when it uses an older predicate. Forum's counter guards counted archived threads after the owner began excluding them. Inspect the trigger, command and reconciliation predicates together (`rg -n 'forum_enforce_.*reply_count|topic.status.*archived' crates/modules/rustok-forum/src`).
* **Pattern Solution:** Enforce the owner's actual invariant in each supported
  database and verify command, trigger, and repair predicates together. Forum's
  archived-topic lock invariant is implemented by its
  [owner migration](../../crates/modules/rustok-forum/src/migrations/m20261109_000043_enforce_archived_locked_invariant.rs).

---

### Pattern 3: Lock-Before-Check Concurrency (`P-LOCK-ORDER`)
* **Category:** Order of Operations & TOCTOU Elimination
* **Problem:** Checking invariants (such as rate limits, inventory availability, balance thresholds, or slug uniqueness) *before* acquiring the transactional or advisory lock introduces a Time-Of-Check to Time-Of-Use (TOCTOU) race condition.
  Concurrent Blog tag removals both counted a relation the other transaction
  had yet to commit deleting. The usage row serialized the upserts only after
  they had already computed stale counts. Blog enters its tenant tag lock
  before changing any relation or acquiring a post or term write lock.
  Forum direct deletion likewise admitted `allow_user_content_deletion` only
  through preflight, then could ignore a stricter transactional policy. Its public
  topic/reply owners now re-admit locked source ownership and transactional policy
  before snapshots and destructive writes. Internal moderation shares locking and
  removal effects but keeps its own authorization; do not accidentally impose author
  self-deletion policy on moderation. Ten policy cases per topic/reply kind are
  authored for SQLite/PostgreSQL; Rust execution is pending. Eight supplemental
  source-guard fixtures pass. A transactional read does not by itself prove
  serialization against every later settings-writer commit.
  Detection: `rg -n 'pub async fn delete|module_settings_in_tx|enforce_author_deletion_policy' crates/modules/rustok-forum/src/services/{topic_owner,reply_owner}.rs`
  and `npm run verify:forum:delete-policy`.
* **Pattern Solution:**
  Always acquire the mutex or advisory lock first, and verify preconditions *inside* the protected critical section:
  ```rust
  // Correct Order of Operations:
  let txn = db.begin().await?;

  // 1. Acquire transaction-level lock first
  lock_entity_in_tx(&txn, tenant_id, entity_id).await?;

  // 2. Perform precondition & rate-limit checks
  enforce_rate_limit_in_tx(&txn, tenant_id, author_id).await?;

  // 3. Mutate entity state
  insert_or_update(&txn, ...).await?;

  txn.commit().await?;
  ```
* **Anti-Pattern (Forbidden):**
  * Performing rate-limit increment or stock validation on a non-transactional connection before `db.begin()`.
  * Using raw string formatting with `execute_unprepared` for advisory locks instead of parameterized SeaORM `Statement`.

---

### P-LOCK-ORDER for overlapping foreign-key cascades

A Channel hard delete and an Auth application delete can cascade into the
same OAuth binding while competing for the global resolution-generation row.
A child cascade is a write path even when the owner service contains no
explicit child DELETE. Before Channel issues its parent DELETE, pin the
existing bound Auth parent identities in UUID order with PostgreSQL
`FOR KEY SHARE NOWAIT`; reject lock contention as a retryable whole-command
conflict. No active-app requirement applies to removal. SQLite already
reserves the writer. Do not change foreign owners' business data merely to
avoid the cascade. Detect with `rg -n 'pin_oauth_cascade_parents_for_delete|delete_channel' crates/modules/rustok-channel/src/services/channel_service.rs`.
The PostgreSQL regression holds an uncommitted Auth cascade, requires prompt
conflict with unchanged committed default/generation/binding, then commits
Auth and retries Channel deletion. Source regression authored, unrun.

### P-LOCK-ORDER for consumer identity admission

A consumer that stores a foreign owner identity must not treat a nonlocking
lookup as a write-time guarantee. Pricing's co-located Channel reference
admission rechecks the exact tenant/UUID/slug under PostgreSQL KEY SHARE
NOWAIT on both tenant and Channel parents before persisting any scoped
price. This prevents a concurrent destructive writer from invalidating the
admission before commit while avoiding waits under Pricing's own locks.
Ordinary reads stay nonlocking; later deletion remains an independent owner
decision, not a new cascade. SQLite retains snapshot/write serialization.
Detect with `rg -n 'resolve_channel_identity_for_write' crates/modules/rustok-{channel,pricing}/src`.
PostgreSQL source contention regression authored, unrun.

### P-LOCK-ORDER in delivery profile changes

An Outbox drain can succeed on a partially provisioned database. A separate
preflight also releases the queue fence before the Events profile save.
Collect external broker evidence before the SQL transaction, then reserve the
target policy and queue locks, verify the target's completion ledger, and
commit retirement with the profile change.

```rust
relay_admission.admit_in_tx(&txn, &context).await?;
rustok_outbox_storage::drain::verify_local_resume_in_tx(&txn).await?;
journal.retire_in_transaction(&txn, proof, actor_id).await?;
```

Detect a detached database preflight with
`rg -n 'verify_standalone_drain|verify_local_resume|retire_in_transaction' apps/server/src/services/event_delivery_settings_service.rs`.

### P-LOCK-ORDER in credential rotation

When a credential inherits a mutable policy, authorize the currently stored policy
under the same aggregate lock that serializes policy updates. Checking it before
that lock lets rotation proceed after a concurrent policy change that the caller
could not authorize. MCP token rotation resolves the delegated principal facts,
locks the client, and reads the policy on the rotation transaction before issuing
or revoking tokens.

```rust
let client = lock_client_for_update_txn(&txn, tenant_id, client_id).await?;
Authority::validate_token_rotation(&txn, &client, manager_permissions, delegated_permissions)
    .await?;
```

Detection: compare the order of the client lock and policy validation in the
rotation method and its callers.

`rg -n "rotate_token|lock_client_for_update_txn|validate_token_rotation" crates/modules/rustok-mcp/src/persistence`

### Pattern 4: Fail-Closed Security Floor (`P-FAIL-CLOSED`)
* **Category:** Preconditions, Bounds & Authorization
* **Problem:** Evaluating child permission layers (e.g. category-level audience, product visibility) before evaluating global tenant policies allows unauthorized access if a child entity is marked "public" while the entire tenant/feature is restricted.
* **Pattern Solution:**
  Tenant-wide and security policies act as a hard floor. Check fail-closed conditions at the very top of the evaluation chain:
  ```rust
  // Fail-closed floor check
  if !allow_anonymous_reading && security.is_public_read() {
      return Err(DomainError::AuthenticationRequired);
  }

  // Only if the global floor passes, evaluate category/resource policies
  evaluate_resource_audience(&security, resource_policy)?;
  ```
* **Anti-Pattern (Forbidden):**
  * Treating `PermissionScope::None` as permission to proceed when the guard owns the access decision. Return a denial in the guard's own contract, such as `Err(Forbidden)` or `Ok(false)`. A secondary policy may return `Ok(())` to mean “no additional restriction” when an earlier guard already owns authorization.
* **Verification:** Exercise a missing-scope caller against an otherwise public resource and verify the final outcome. The scanner flags explicit success branches for review.

---

### P-PUBLIC-READ-OWNER-ADMISSION — enforce visibility before building a public response

* **Category:** Authorization scope and branch completeness.
* **Problem:** Blog's native storefront, GraphQL and SEO route adapters each
  filtered slug results after reading the localized post. SEO also read using
  system authority, so its published-status filter admitted rows without a
  publication timestamp.
* **Pattern Solution:** Apply tenant, publication and channel policy in the
  owner operation before loading localized response data. Use public authority
  for public routes. Keep explicitly granted editorial reads in the same owner
  operation.
  ```rust
  let channel_slugs = self.load_channel_slugs(tenant_id, post.id).await?;
  if !can_read_any_post && !is_post_visible_for_channel(&channel_slugs, channel_slug) {
      return Ok(None);
  }
  ```
* **Verification:** Compare hidden and missing route results and verify locale
  fallback, the publication stamp, channel availability and editor authority.
* **Detection:** `rg -n 'get_post_by_slug|is_post_visible_for_channel' crates/modules/rustok-blog`
  and trace public callers to the owner gate before DTO assembly.

---

### P-RELEASE-SECURITY-MODE-DRIFT — environment labels must not weaken release security

* **Category:** Deployment security and preconditions.
* **Problem:** Host startup treats every non-debug binary as production for database, HTTPS/HSTS, and JWT validation, while individual middleware and controllers may consult only the environment label. A release binary with `RUSTOK_ENV=staging` could therefore skip a security gate, issue a non-`Secure` credential cookie, allow development CORS or plaintext WebSockets, expose observability details, accept the development tenant profile, or omit the installer setup token.
* **Pattern Solution:** Derive one host security mode and use it consistently for every security-sensitive boundary:
  ```rust
  fn production_security_mode_for(environment_is_production: bool, debug_assertions: bool) -> bool {
      environment_is_production || !debug_assertions
  }
  ```
  Keep `is_production_environment()` for behavior that genuinely depends on the selected environment label and is not a security gate. Do not duplicate the release-build expression in individual middleware.
* **Anti-Pattern (Forbidden):**
  * Using `is_production_environment()` alone for a security decision when host startup uses the release-aware security mode.
  * Reimplementing `|| !cfg!(debug_assertions)` in multiple components.
* **Verification:** Test the mode matrix: debug + non-production label is non-production; release + non-production label is production-security mode; any build with a production label is production-security mode. Audit every environment predicate in `apps/server/src` and verify that security-sensitive consumers use the shared helper.
* **Detection:** Doctor rule `P-RELEASE-SECURITY-MODE-DRIFT` flags `cfg!(debug_assertions)` outside `common/settings.rs` in non-test, non-CLI code. Also verify `rg -n 'is_production_environment\(\)|cfg!\(debug_assertions\)|is_production_security_mode\(\)' apps/server/src` and classify each environment-only use as a non-security setting or a missed security boundary.

---

### P-TENANT-AUTHORITY-TO-HOST-WRITE — tenant grants must not authorize host-global side effects

* **Category:** Authorization scope and cross-tenant isolation.
* **Problem:** A tenant-scoped `mcp:manage` grant authorized scaffold apply even though the destination was the process-wide host workspace. A tenant administrator could therefore write source files into a workspace shared by other tenants. Tenant/client binding proves which tenant owns the MCP draft; it does not prove authority to mutate host-global state.
* **Pattern Solution:** Keep tenant `mcp:manage` for tenant-owned client and draft operations, but require an independent `HostAuthority::Manage` credential for host-wide filesystem writes. Enforce the host check in the canonical service boundary as well as the HTTP middleware, and record the host operator actor separately from the tenant/client actor in the durable audit event.
* **Anti-Pattern (Forbidden):**
  * Treating a tenant-scoped permission or tenant/client binding as authorization for a process-global filesystem mutation.
  * Relying only on HTTP middleware when remote MCP, GraphQL, or in-process transports can reach the same service port.
* **Verification:** Missing and read-only host authority must be denied; host `manage` authority must be accepted only when the tenant-level MCP operation is also authorized. Verify both direct apply and remote MCP tool paths, and assert that the audit record contains the host operator actor.
* **Detection:** `rg -n 'apply_scaffold_draft|workspace_root|MCP_MANAGE|HostAuthority' apps/server/src/services apps/server/src/middleware apps/server/src/controllers` and classify every process-global side effect by its authorization scope.

---

### Shared checkpoint scope (`P-SHARED-CHECKPOINT-SCOPE`)

**Category** — State transition integrity and authorization.

**Failure mode** — Taxonomy's editorial discovery omits module terms the actor
cannot read. Rebuilding the tenant's shared Translation inventory from that
view discards other modules' records. Filtering the same journal by actor can
also advance the shared checkpoint past unreadable changes.

**Owner contract** — Authorize the whole metadata projection at its owner.
Both the baseline and the journal must cover the same tenant and resource
scope. Check editorial permissions separately when serving localized content.
The inventory baseline stores only identity, revision and lifecycle.

```rust
// TranslationInventoryService rebuilds from the provider's maintenance view.
let page = provider.list_inventory_resources(context, request).await?;
```

Find owner discovery filters and their maintenance entry points with
`rg -n 'async fn (list_inventory_resources|read_changes)|authorize_term' crates/modules`.

### Commit-ordered journal cursor (`P-JOURNAL-COMMIT-ORDER`)

**Category** — Order of operations and concurrency.

**Failure mode** — Taxonomy formerly used the change UUID as its checkpoint.
An earlier insert can commit after a later insert and fall behind an already
stored checkpoint. Same-millisecond IDs can also sort a term's deletion ahead
of its creation.

**Owner contract** — Give each entry a publication position that can only
become visible after all earlier positions in that scope. Taxonomy increments
its tenant journal head during PostgreSQL commit and inside SQLite's serialized
write transaction. Reads seek on the position and leave the UUID as identity.

```rust
query
    .filter(ChangeColumn::Position.gt(after))
    .order_by_asc(ChangeColumn::Position)
```

Find candidate journals with `rg -n 'ChangeColumn::Id\.(gt|lt)|order_by_asc\(ChangeColumn::Id' crates/modules`.
Test by holding one write open, committing a second, checkpointing and then
committing the first.

### Pattern 5: Bounded Identifier Entropy (`P-ID-ENTROPY`)
* **Category:** Calculation & Algorithmic Correctness
* **Problem:** The probability of at least one collision among 10 million identifiers in one uniqueness namespace is about 16.3% at 48 bits and 0.000271% at 64 bits, assuming independent, uniform draws. Twelve hex characters encode at most 48 bits. A 12-character prefix of the simple form of UUIDv7 is its timestamp, as defined by [RFC 9562](https://www.rfc-editor.org/rfc/rfc9562.html#name-uuid-version-7), so the uniform-random assumption does not apply.
* **Pattern Solution:** Choose the entropy budget for the namespace and expected volume. Enforce uniqueness at the owner persistence boundary and define an explicit collision outcome, such as retry on the relevant uniqueness conflict. A lookup with `LIMIT 2` detects ambiguity but cannot enforce uniqueness. Preserve existing public route compatibility when changing an identifier scheme.
* **Verification:** Inspect the generator, effective random bits, uniqueness scope, and collision path. The scanner recognizes narrow short-ID declarations, UUID compaction, and short-ID SQL column hints.

---

### P-PROVIDER-FABRICATED-REFERENCE — Resolve attached identities through the selected owner

- **Category and logic dimensions:** Owner collaboration, preconditions, and failure propagation.
- **Failure mode:** The Groups fallback accepted any category UUID, generated a placeholder
  summary, and synthesized tag IDs. The directory also converted Taxonomy storage errors into
  empty results. An unavailable or broken provider could therefore produce a successful write
  or read with data the owning module had never issued.
- **Remediation:** Permit operations that require no reference to run without a provider. For
  operations with a reference, obtain the selected provider and propagate its failure. For native
  writes, read the canonical snapshot once using the aggregate transaction and reuse it in the
  result and receipt.

```rust
let category = self.taxonomy()?
    .load_categories((&transaction).into(), tenant_id, &[category_id], &locale, None)
    .await?
    .remove(&category_id)
    .ok_or_else(|| GroupsError::Validation("Group category does not exist".into()))?;
```

- **Detection:** `rg -n 'Noop.*TaxonomyPort|load_categories|unwrap_or_default' crates/modules/rustok-groups/src`.
  Verify missing-provider, missing-identity, and provider-error paths against the composed host.

### Pattern 6: Zero Error Swallowing (`P-ANTI-SWALLOW`)
* **Category:** Branch Completeness & Anti-Slop
* **Problem:** Developers and AI agents frequently use `let _ = ...`, dummy `Ok(())` fallbacks, or `std::hint::black_box(...)` to silence compiler warnings and linter errors (such as `let_underscore_must_use = "deny"`), masking aborted rollbacks or unhandled failures.
* **Pattern Solution:**
  1. Propagate errors via typed `Result<T, DomainError>`.
  2. If an error cannot fail the outer operation (e.g. best-effort background notification or rollback cleanup), log it explicitly with structured context:
     ```rust
     if let Err(err) = txn.rollback().await {
         tracing::warn!(error = %err, %tenant_id, "Transaction rollback failed during error recovery");
     }
     ```
  3. Check the discarded expression’s type and its failure contract. The scanner
     flags discarded calls for review and skips plain values. It recognizes
     a trailing `?` through parentheses and unlabeled block tails, or across
     an explicit `if/else` or `match` when every branch propagates. A `?`
     earlier in a block does not handle a separate result returned at the end. Verify the remaining value type and failure contract at the
     owner boundary. For structured output, a direct `serde_json::to_value`
     replaced by null or an empty array and immediately inserted/pushed into a
     collection is also a review candidate: the encoding error is unavailable
     at the insertion. This narrow observation does not establish that a
     concrete serializer can fail or that an empty entry is inadmissible;
     explicit error handling and unrelated fallback expressions stay out.
     At a fingerprint boundary, the historical Fly baseline/snapshot shape
     `let bytes = serde_json::to_vec(...).unwrap_or_default();`
     followed by `ProjectHash::from_bytes(&bytes).hex()` returns an ordinary
     fingerprint even when encoding fails. The bounded selected-root
     single-use origin query checks the exact immutable local and shared
     borrow into the explicitly imported Fly `ProjectHash` return expression;
     separate consumers, mutable borrows, unknown wrappers, conditional/test
     roots, shadows and incomplete origin evidence are excluded. Distinct
     failed inputs would share the empty-byte fingerprint if serialization
     can fail; review the concrete type and preserve a propagated or explicitly
     rejected failure state. Do not presume already-parsed JSON values can
     fail encoding or extend this source shape to arbitrary digest names.
     Opt-in rustc `unused_results` already identifies an unused Option
     from a direct discarded call.ok() statement. Import that typed
     diagnostic under the same review ID when the exact highlighted
     statement matches; no native duplicate and no blanket warning
     on retained/returned Options. The compiler does not establish
     the original receiver type or the owner's failure contract.
     A configured reqwest Client builder ending in
     `build().unwrap_or_default()` also warrants review: a construction
     failure can silently substitute a client without the requested total
     timeout or redirect policy. The bounded source check admits the
     qualified builder or an explicit direct module/root Client import,
     one or more witnessed timeout/redirect configuration steps, and
     the immediate default fallback, not arbitrary builder names or
     unconfigured clients. Preserve the construction error; do not
     assume failure occurs in a specific deployment. Feature-gated
     non-test constructors are included; shadows, local items,
     unknown chains and deferred bodies are not.
  4. For batch or adapter outcomes, inspect both typed errors and successful
     return values containing failure counts or error details. In the installer
     seed workflow, a loader failure with an unknown item count was previously
     stored with `failed_count = 0`; checking that count alone reported success.
     Preserve the unknown count and treat the diagnostic as a failed outcome:
     ```rust
     let succeeded = outcome.failed_count == 0 && outcome.errors.is_empty();
     ```
     When continuation is disabled, a partial outcome must fail the enclosing
     operation. Validate known missing dependencies before invoking owner ports.
     Find candidates with `rg -n 'failed_count == 0|continue_on_content_error' crates`;
     inspect each owner's semantics rather than treating the match as a defect.
* **Anti-Pattern (Forbidden):**
  * Using `std::hint::black_box` in production service code to suppress unused variable or must-use warnings.

---

### Pattern 7: Module Tree Decoupling (`P-ZERO-INCLUDE`)
* **Category:** Compilation Hygiene & Zero AI Slop
* **Problem:** The `include!("...")` macro is abused to merge multiple files into one module to bypass circular dependencies or file-count limits. This breaks `rust-analyzer`, `goto-definition`, incremental compilation, and cargo documentation.
* **Pattern Solution:**
  1. Use standard Rust module hierarchies and explicit exports, such as `mod category; pub use category::CategoryService;`.
  2. Break circular dependencies by defining narrow traits (e.g. `LockProvider`, `AncestorLoader`) implemented by the caller or foundation crate, rather than text-including source files.
  3. Keep handwritten Rust source in modules. Build output loaded through `concat!(env!("OUT_DIR"), ...)` is a separate use case. The scanner gates bare and standard-qualified (`std::` or `core::`) literal Rust includes outside recognized test, example, and build contexts. Other explicit qualifiers can refer to unrelated macros and are not matched; the scanner does not resolve macro names.
  4. When replacing a file-stitching macro, register the existing source file as a module and move child declarations to their owner as needed. Pasting the file body at the call site can leave a second copy and a stray statement delimiter. Retarget source guards to the compiled modules and verify the resulting tree with a scoped build.
* **Mounted-facade exemption boundary:** A small, contracted family of mounted facades is the sanctioned inverse case, and the doctor's literal-include finding is a known false positive there. In these facades a verify contract pins the composition `mod legacy { include!("owner_file.rs"); }` (or a flat include list) as the terminal state of a `P-COPY-DRIFT-MOUNT` cutover: the included file remains the single owner of that source and the wrapper only adds sanitizing adapters and public policies. Current members: `graphql/mutations/safe_cart.rs`, `graphql/mutations/safe_legacy_helpers.rs`, `graphql/mutations/safe_checkout.rs`, `graphql/safe_query/source.rs`, `storefront_checkout_runtime_mounted.rs`, `services/checkout_compensation_error_safe.rs`, and `rustok-payment`'s `checkout_execution.rs`. The slop in this family is the drifting hand-inlined copy it replaced, not the include that removed the copy. Review a literal-include finding by asking which of the two states it protects: a second copy that can drift (defect), or the single-owner include that prevents one (contracted).

---

### Pattern 8: Configuration & Settings Bounding (`P-CONFIG-BOUND`)
* **Category:** Preconditions & Anti-DoS
* **Problem:** Inconsistent settings bounds can make an owner's operations reject valid inputs. Confirm the relevant settings and write paths for each owner.
* **Pattern Solution:**
  The following illustrative validation demonstrates an ordering check:
  ```rust
  impl ModuleSettings {
      pub fn validate(&self) -> Result<(), DomainError> {
          if self.min_length > self.max_length {
              return Err(DomainError::Validation("min_length cannot exceed max_length".into()));
          }
          if self.rate_limit_seconds > 86_400 {
              return Err(DomainError::Validation("rate_limit_seconds cannot exceed 24 hours".into()));
          }
          Ok(())
      }
  }
  ```
  Apply the owner's actual bounds at its settings write boundary.

---

### Pattern 9: Elimination of Dead Twins (`P-DEAD-TWIN`)
* **Category:** Maintenance Integrity & Zero AI Slop
* **Problem:** An unused implementation can obscure the active owner. For example, Forum's experimental merge reconciliation executor added a second lock while each reconciliation path already acquired its owner-defined transaction lock. Removing an implementation based only on local callers can also break public consumers. Forum's posting policy fact providers and its create cooldown have distinct callers and responsibilities.
* **Pattern Solution:**
  * Trace reexports, host composition and tests before deleting a duplicate. Preserve the transaction and idempotency contracts of active callers.
  * If a prototype is planned for future delivery, preserve it in an ADR or design specification, not as dead code inside `src/`.

---

### Pattern 10: Bounded Tree Projections (`P-BOUNDED-TREE`)
* **Category:** Algorithmic Correctness & Memory Safety
* **Problem:** Recursive hierarchy traversals without an owner-defined bound can exhaust memory on sufficiently large inputs. Confirm the affected entrypoint and its actual bounds before classifying a finding as a defect.
* **Pattern Solution:**
  1. Establish a node or depth bound from the owner's requirements and resource budget.
  2. When hierarchy exceeds the bounded memory envelope, require depth-limited queries (`?depth=2`) or streaming traversals.

---

### Pattern 10A: Selected GraphQL Operation Policy (`P-GQL-SELECTED-OP`)

- **Category:** GraphQL transport security and request correctness.
- **Logic dimensions:** Preconditions and bounds, branch completeness.
- **Observed behavior:** A GraphQL document can contain several named operations, but the executor runs only the operation selected by `operationName`. A request-preparation security policy that scans every operation can reject a harmless selected operation because an unselected operation contains an admin, tenant, service-principal, or legacy mutation field. This is a false authorization denial and a request-level availability defect.
- **Remediation:** Parse the document and classify only the operation the executor will run. A missing operation name selects the sole operation; a multi-operation document without a name is invalid and has no selected operation. `operationName` selects the executed AST operation; it is never itself an authorization grant. Permissions and field policy remain server-owned.
- **Verification:** In a multi-operation document, select a public operation beside an unselected sensitive operation and verify it executes; select the sensitive operation and verify its guard still denies; cover a single named operation and a multi-operation document without a name.
- **Detection:** Review GraphQL `prepare_request` classifiers for unfiltered `document.operations.iter()` loops and ensure their policy input matches the operation passed to `NextExecute`.

### Pattern 10B: Cycle-Safe GraphQL Fragment Traversal (`P-GQL-FRAGMENT-CYCLE`)

- **Category:** GraphQL parser hardening and denial-of-service resistance.
- **Logic dimensions:** Preconditions and bounds, algorithmic correctness.
- **Observed behavior:** GraphQL fragment spreads form a directed graph, not a guaranteed tree. The parser can produce an AST containing cyclic fragment references; GraphQL validation rejects the cycle later, but host `prepare_request` security classifiers run before that validation. Recursive fragment inspection without a visited set can therefore recurse indefinitely and overflow the request task's stack before the normal validation error is returned.
- **Remediation:** Track visited fragment names per selected operation before expanding a spread. When classification depends on traversal context, include that context in the visited key. Use an explicit worklist rather than recursive calls: even an acyclic chain of distinct fragments can exhaust the stack before validation. Continue inspecting the first visit so sensitive fields reachable through a cycle are still detected; do not rely on later GraphQL validation to protect earlier host preflight code. The shared host walker in `apps/server/src/graphql/mod.rs` preserves field order, root-only policies and context-sensitive Forum visits. The same explicit-worklist principle applies to the Fluent reference graph in `crates/ui/rustok-ui-i18n/src/messages.rs`: keep active-path cycle detection separate from memoized completed nodes, and use enter/exit frames to preserve postorder variable propagation. A 10,000-edge acyclic/cyclic regression is authored; detect recursive schema expansion with `rg -n 'resolve_node_variables' crates/ui/rustok-ui-i18n/src/messages.rs`.
- **Verification:** Cover self-cycles, multi-fragment cycles and long acyclic chains, with a sensitive field in the reachable fragment; classification must terminate and still detect the field. Verify context-sensitive revisits and root-only traversal. Host source regressions authored, unrun.
- **Detection:** Review `Selection::FragmentSpread` handlers in GraphQL request-preparation policies for recursive expansion and missing context-aware cycle guards.

### P-GQL-NESTED-VARIABLE-AMPLIFICATION — classify immutable input once

- **Observed defect:** Host tenant preflight repeatedly traversed the same nested variable for each reference before GraphQL validation, allocated unused diagnostic path strings at every level, and accumulated duplicate tenant IDs. Deep nested values also grew the traversal call stack.
- **Category / logic dimension:** Input validation and resource bounds; algorithmic correctness and preconditions.
- **Remediation:** Use an explicit worklist, deduplicate nested variable names within each selected operation, and collect distinct tenant identities. Keep direct tenant argument classification independent: an object already scanned as nested input is not a valid direct UUID.
- **Detection:** `rg -n 'collect_nested_tenant|visited_nested_variables|requested_tenant_ids' apps/server/src/graphql/tenant_security.rs`. Review pre-validation input visitors for repeated variable expansion and recursive path construction.
- **Verification:** Repeated variable, mixed direct/nested use and nested list regressions are authored; execution remains unverified.

### Pattern 10C: Token-Effective Authority on REST (`P-TOKEN-CEILING`)

- **Category:** Authentication, OAuth, and RBAC authorization.
- **Logic dimensions:** Preconditions, authorization, and branch completeness.
- **Observed behavior:** In the server's [channel REST controller](../../apps/server/src/controllers/channel.rs), an authenticated `CurrentUser` has a token-effective permission snapshot, but the prior channel-management guard re-resolved persisted RBAC grants by user ID. Unlike the GraphQL execution path, the REST handler had no task-local RBAC request scope. An OAuth token narrowed to unrelated scopes could therefore be admitted on the strength of its user's broader database grants.
- **Remediation:** Enforce the current authenticated token's effective permissions at the REST admission boundary; do not silently re-resolve unscoped user grants when the token carries a narrower ceiling. Also bind actor tenant to the routed tenant before allowing writes. Owner-defined RBAC semantics (including implied manage permissions) still apply through `has_effective_permission`.
- **Verification:** With a privileged underlying/inferred role, supply a permission snapshot without the required token-effective manage grant and verify denial; allow valid effective manage grants and deny a mismatched tenant.
- **Detection:** Review authenticated HTTP handlers for unscoped permission reads while a token-effective `CurrentUser` is available. The current host HTTP admission installs a scope and the RBAC service checks it; a plain `RbacService` call is not a violation by itself. Verify the actual scope and fallback contract.

### P-RBAC-SCOPE-INVALIDITY-FALLBACK — distinguish invalid request authority from absence

- **Category:** Authorization / fail-closed request authority.
- **Canonical contract:** [Invalidated RBAC request snapshots fail closed](../../DECISIONS/2026-11-02-invalidated-rbac-request-scope.md). A matching invalid snapshot is an error, not the absence of a scope. An explicit missing-scope result may permit the owner-defined unscoped fallback.
- **Historical evidence:** [Fix 580428f](https://github.com/RusTokRs/RusTok/commit/580428f69cc7c07cab2c4a30749a28f56aed00c5) switched the host permission gates from the Option-returning lookup to the fallible checked lookup. A preceding asynchronous authority check does not make the later lossy read equivalent to a checked snapshot.
- **Doctor scope:** Opt-in contract review in the canonical `apps/server/src/services/rbac_service.rs` permission gates. Detect adjacent top-level successful `if let Some(...)` from the explicitly imported/qualified legacy `permissions_for` accessor followed by direct awaited persisted `authorize_request(...).await?` for the same bare tenant/actor identities. This is an advisory source observation, not a general proof of an exploitable bypass. Other owner routes, indirect calls, non-adjacent fallback, shadowed names, and checked/deny-only paths are not classified by this rule.
- **Remediation:** Use `checked_permissions_for(...)?` (propagate the error); only an actual missing-scope result may proceed to the documented fallback. Do not forbid legitimate scope-aware `RbacService` checks or the deny-only use of `permissions_for`.

### Pattern 10D: Lockout Must Not Become a Password Oracle (`P-LOCKOUT-PASSWORD-ORACLE`)

- **Category:** Authentication and credential-guessing resistance.
- **Logic dimensions:** Preconditions, authorization outcomes, and concurrency.
- **Root cause:** Checking the password before checking an active lockout makes the response depend on password validity. If failed attempts are no longer counted while locked, an attacker can submit unlimited guesses and distinguish the correct password from an incorrect one through different errors.
- **Remediation:** Check an active lockout before verifying the stored password. Run the same dummy-hash verification used for unknown accounts and return one generic credential failure for every password while locked. Recheck the lock under the transaction after a successful hash verification, and return the same generic failure if a concurrent request activated it after the initial read.
- **Verification:** For a locked account, submit both the correct and an incorrect password and assert the same public error, unchanged lock state and unchanged failure counter. Also cover the race where another request activates the lock between the initial read and the transaction.
- **Detection:** Inspect login branches that verify a stored password before testing lockout state, and ensure the locked branch cannot reveal whether the password was correct.

### Pattern 11: Transactional Batching & Anti-N+1 (`P-BATCH-QUERY`)
* **Category:** Algorithmic & Concurrency Performance
* **Problem:** Executing per-item queries inside a transaction can increase round trips and extend lock duration. Measure the affected path and check transaction semantics before changing it.
* **Pattern Solution:**
  1. Batch all IDs into an `is_in` set:
     ```rust
     let rows = Entity::find()
         .filter(Column::TenantId.eq(tenant_id))
         .filter(Column::Id.is_in(ids))
         .all(txn)
         .await?;
     ```
  2. Bound the batch size and index the results for lookup. Preserve the caller’s ordering, missing-ID behavior, and lock semantics when replacing per-item queries.
  3. For bounded read projections, apply the caller's limit in the owner query
     before loading related evidence. Keep both reads in one snapshot and
     restrict the batch to the selected tenant-owned IDs. See
     [Modules lifecycle recovery](../../crates/modules/rustok-modules/src/recovery.rs).
* **Detection:** The lexical check retains its existing scope. An additional
  syntax-backed observation covers a rustfmt-split `.all(db).await` in a
  repeated body when the visible chain starts with a qualified `Entity::find`
  (including an `*Entity` alias) and contains only explicit equality filters
  and ordering. Explicit `is_in` batches, unknown query shapes, deferred
  bodies and migration files are not newly reported. No runtime I/O, query
  cost, or safe batch replacement is inferred from the shape. Multiline
  `.one()` observations were not promoted: two transaction-local Forum/SEO
  examples require owner review of sequential writes, not a new finding.


---

### Pattern 12: Zero Runtime Panics in Production (`P-ZERO-PANIC-PROD`)
* **Category:** Preconditions, Bounds & Anti-Slop
* **Problem:** A panic on fallible runtime data can abort the current task or
  process depending on build settings and panic boundaries. A source match does
  not prove reachability: validate the caller's invariant and input provenance.
  In [ArtifactRelease::fork](../../crates/modules/rustok-modules/ports/src/artifact.rs),
  the publicly constructible and deserializable parent descriptor is parsed with
  `expect` although only the new descriptor is validated. In
  [transition view conversion](../../crates/modules/rustok-modules/src/transition_service.rs),
  public unsigned fields are converted to signed fields with `expect`; values
  outside the signed range panic even though safe Rust or deserialization can
  construct them. These are source-level API cases; external transport reachability
  has not been established.
  The vendored [DeltaOfDelta iterator](../../crates/utils/serde-columnar-vendored/src/iterable.rs)
  unwraps the fallible decoder constructor; a local probe reproduced a panic from
  public `new(&[])`.
  The [decoder](../../crates/utils/serde-columnar-vendored/src/strategy/rle.rs)
  also unwraps reads of potentially truncated bitstreams; a local probe reproduced
  this with `[1, 0, 1, 128]`. Propagation through a specific Loro snapshot or
  network request has not been reproduced.
* **Pattern Solution:**
  1. Convert all runtime value parsing to return `Result<T, DomainError>` or `PortError::invalid_input`.
  2. For genuinely static constants, construct them at compile time via `const` or pre-validate them during module initialization.
  3. Use fallible conversions at public boundaries unless the source type itself
     enforces the range; distinguish test fixtures and reviewed invariants.
  4. Never leave bare `unreachable!()` or panic macros in production UI/service match branches; either handle fallback states gracefully or document the physical invariant explicitly with `// INVARIANT:`.

  ```rust
  let parent_version = Version::parse(&self.descriptor.version)
      .map_err(|error| ModuleArtifactError::InvalidVersion(error.to_string()))?;
  ```

  Detection: `cargo xtask doctor hygiene --all --ignore-rule P-UNFINISHED-CODE`
  and inspect `P-ZERO-PANIC-PROD` with its callers. Doctor checks `.expect()`,
  `.unwrap()`, `.unwrap_err()`, `panic!()`, and `unreachable!()` in production code.

---

### Pattern 13: Allocation Hygiene & Late Clones (`P-HOTPATH-ALLOC`)
* **Category:** Algorithmic Efficiency & Memory Optimization
* **Problem:** Cloning an input before a rejection can add allocations. Establish whether that cost matters for the actual path before refactoring.
* **Pattern Solution:**
  1. Validate borrowed slices (`&str`, `&[u8]`) first.
  2. Allocate and normalize (`.to_string()`, `.into()`, `.clone()`) strictly *after* all precondition gates have succeeded.

---

### Pattern 14: SQLSTATE Error Discrimination (`P-SQLSTATE-DISCRIM`)
* **Category:** Branch Completeness & Error Robustness
* **Problem:** Matching database errors via raw message substrings (e.g. `err.to_string().contains("topic conflict")`) is brittle. Changing a trigger message, database locale, or driver wording silently breaks error mapping, returning `500 Internal Server Error` instead of `409 Conflict`.
* **Pattern Solution:**
  1. Discriminate database errors via standard SQLSTATE error codes:
     * `23505`: Unique constraint violation (`Conflict`).
     * `23503`: Foreign key violation (`BadRequest` / `NotFound`).
     * `P0001`: PostgreSQL user-defined trigger exception (`RAISE EXCEPTION`).
  2. Prefer structured constraint identity or distinct owner-defined SQLSTATEs for failures that share a generic code. Where a legacy contract exposes only a stable message token, keep the fallback at that boundary and test it against the actual database error.

---

### Pattern 15: Contextual Observability Spans (`P-STRUCTURED-TRACE`)
* **Category:** Observability & Production Diagnostics
* **Problem:** When the effective span lacks tenant, actor, or operation context, operators cannot correlate authorization or storage failures with the affected request.
* **Pattern Solution:**
  1. Establish context at the owner entry point or inherit it from the caller. Exclude sensitive inputs from span fields:
     ```rust
     #[tracing::instrument(
         skip(self, security, input),
         fields(tenant_id = %tenant_id, user_id = %security.user_id())
     )]
     pub async fn update_entity(&self, tenant_id: Uuid, security: SecurityContext, input: Input) -> DomainResult<Output> {
         // ...
     }
     ```
  2. Verify the emitted span or trace for the failing operation. A function name and nearby span marker are lexical hints and cannot prove inherited context.

---

### Pattern 16: Ignored Transaction Finalization (`P-TXN-ROLLBACK-SWALLOW`)
* **Category:** Branch Completeness & Transaction Integrity
* **Problem:** Discarding a commit result can report success for a failed or uncertain write. Discarding a rollback result hides cleanup failure. PostgreSQL [transaction advisory locks](https://www.postgresql.org/docs/current/explicit-locking.html#ADVISORY-LOCKS) are released at transaction end. Session advisory locks survive rollback and require explicit release or session termination.
* **Pattern Solution:** Propagate commit failure and use the owner’s idempotency or reconciliation contract when the outcome is uncertain. On failure recovery, report explicit rollback errors with context while preserving the primary error:
  ```rust
  if let Err(rollback_err) = transaction.rollback().await {
      tracing::warn!(%rollback_err, "transaction rollback failed");
  }
  return Err(primary_error);
  ```
* **Observed Groups remediation:** The membership Moderation adapter discarded both rollback errors and failed terminal producer-receipt persistence. Application and receipt completion now share explicit rollback; if finalization itself fails, the adapter returns a retryable error preserving the primary code/message and the failed stage. A failed rollback must not be followed by recording a permanent rejection as though finalization succeeded.
* **Verification:** Identify the actual transaction and lock kind. Test that callers never receive false success and that cleanup failures remain observable. The scanner flags discarded `commit` and `rollback` calls.

---

### Pattern 17: Synchronous Lock Guard Across Await Points (`P-SYNC-LOCK-AWAIT`)
* **Category:** Async Concurrency & Thread Pool Starvation
* **Problem:** A synchronous guard retained across suspension keeps the lock held. A competing synchronous acquisition can then block an executor thread or deadlock with the suspended task. Some guards also make a future non-`Send`.
* **Pattern Solution:** Prefer a short synchronous scope that releases the guard before awaiting. Use an async lock when the owner genuinely requires a critical section that spans suspension.
  ```rust
  let snapshot = {
      let guard = self.cache.lock(); // parking_lot::Mutex
      guard.clone()
  };
  remote_client.send(snapshot).await?;
  ```
* **Verification:** Inspect the guard type and all reachable suspension paths, including conditional drops. Where supported, run [Clippy’s `await_holding_lock`](https://clippy.rust-lang.org/master/index.html#await_holding_lock) on the owning crate. The scanner uses lexical acquisition and scope cues.

---

### Pattern 18: Unprepared SQL String Interpolation (`P-RAW-SQL-INTERP`)
* **Category:** Security, Preconditions & Injection Prevention
* **Problem:** Formatting runtime values into SQL can change query semantics and permit injection. Fixed SQL fragments and identifiers selected from a closed set have a different trust boundary from request values.
* **Pattern Solution:**
  1. Bind runtime values as parameters. For identifiers that cannot be bound, use a typed query builder or a fixed allowlist. The scanner traces direct formatting and simple local bindings; verify the origin of each interpolated value.
  2. Use parameterized queries via SeaORM or SeaQuery:
     ```rust
     use sea_orm::{ConnectionTrait, Statement};

     let stmt = Statement::from_sql_and_values(
         db.get_database_backend(),
         "UPDATE orders SET status = $1 WHERE id = $2 AND tenant_id = $3",
         [status.into(), order_id.into(), tenant_id.into()],
     );
     db.execute(stmt).await?;
     ```

---

### Pattern 19: Tenant Isolation Fallback & Identity Leaks (`P-TENANT-FALLBACK-LEAK`)
* **Category:** Multi-Tenancy & Fail-Closed Security
* **Problem:** A default UUID used as a tenant selector can violate the authorization boundary if it reaches data access without an owner-defined denial. A source match alone does not establish a cross-tenant leak.
* **Pattern Solution:**
  1. Multi-tenant operations must fail closed:
     ```rust
     let tenant_id = tenant_id.ok_or(DomainError::TenantNotFound)?;
     ```
  2. Do not use dummy nil UUIDs as wildcard or fallback selectors. Verify that absent and wrong-tenant requests cannot reach another tenant’s rows. The scanner recognizes explicit tenant selectors and assignments, and cannot establish identity flow through wrappers.
  3. Native storefront handlers consume the host-resolved scope. Looking up
     a supplied slug again or falling back to a deployment variable can select
     a different workspace after admission. Only a remote client may use the
     configured slug as a routing hint. Keep authorization on the host.
     ```rust
     let tenant = leptos_axum::extract::<rustok_api::TenantContext>().await?;
     ```
     Detect repeated resolution with `rg -n 'TenantService::new|get_tenant_by_slug' crates/modules/*/storefront/src`.
  4. An early direct rejection of an immutable typed `rustok_api::AuthContext` or `RequestContext` input against the `uuid::Uuid` tenant parameter is input validation, not evidence of a database row loaded without tenant filtering. Doctor distinguishes these narrow, explicit same-line guards before other statements (including a prefix of other direct rejecting guards), with canonical qualified or explicitly imported type names. Unknown/shadowed types, compound conditions, ambiguous same-line occurrences, and actual loaded-row checks remain review candidates. The `Tenant Fallback Leakage` diagnostic is unaffected. Keep these fail-closed guards; their classification does not establish overall tenant safety.

---

### Pattern 20: Transactional Outbox Decoupling (`P-OUTBOX-DETACHED`)
* **Category:** Side-Effect Completeness & Atomicity
* **Problem:** Publishing independently of the owner’s mutation can emit an event for a rolled-back change or lose the event after a successful commit.
* **Pattern Solution:**
  1. In transactional scopes, always write outbox events through the transaction handle using `publish_in_tx`:
     ```rust
     event_bus.publish_in_tx(&txn, domain_event).await?;
     txn.commit().await?;
     ```
  2. Verify that commit makes both rows durable and rollback leaves neither the change nor its outbox row. The scanner flags direct publication when it sees transaction evidence in the same function. Verify the publisher implementation and transaction handle at the owner boundary.

---

### Pattern 21: UI Reactive Signal Invalidation (`P-LEPTOS-DEAD-SIGNAL`)
* **Category:** Client Architecture & UI Reactivity
* **Problem:** A discarded signal read outside a reactive tracking context does not establish a subscriber. Verify the actual consumer before treating the source match as a UI defect.
* **Pattern Solution:**
  1. Bind signal dependencies inside an effect when the operation needs reactive tracking:
     ```rust
     Effect::new(move |_| {
         let value = signal.get();
         update_view_model(value);
     });
     ```
  2. In Leptos views, reference signals directly within view macros: `move || signal.get()`.

---

### Pattern 22: Lingering Incomplete Code & Work Markers (`P-UNFINISHED-CODE`)
* **Category:** Production Readiness & Maintenance Integrity
* **Problem:** Reachable `todo!()` and `unimplemented!()` can panic in production. A `TODO` or `FIXME` comment identifies work to review; it does not establish that an invariant is broken.
* **Pattern Solution:** Complete runtime paths with typed error and edge-case behavior. Track agreed follow-up work in the owning plan or ADR. Check that affected inputs cannot reach incomplete execution paths.

---

### Pattern 23: Blocking Sleep in Async Functions (`P-SYNC-SLEEP-AWAIT`)
* **Category:** Async Concurrency & Thread Pool Starvation
* **Problem:** Calling `std::thread::sleep` on an executor worker occupies the thread for the whole delay. Concurrent waits can starve requests and timers.
* **Pattern Solution:** Use the runtime timer for async waiting. Keep necessary blocking work on a blocking executor.
  ```rust
  tokio::time::sleep(delay).await;
  ```
* **Detection:** Start with `rg -n 'std::thread::sleep' crates apps -g '*.rs'`. Verify the execution context, including `spawn_blocking` and dedicated threads. The scanner recognizes direct synchronous sleep calls in lexically async functions.

---

### Pattern 24: Owner SQL Read Boundaries (`P-OWNER-READ-BOUNDARY`)
* **Category:** Module Isolation & Concurrency
* **Problem:** Distribution's Product and Channel Index adapters read owner-private tables. A storage change can break the adapter despite an unchanged owner API. Splitting freshness checks into separate reads can admit stale rows or produce the wrong page or count.
* **Pattern Solution:** Put the projection and selection rules in the owner. Compose the published SQL in the existing transaction or query when the consumer needs one snapshot. For example, Distribution composes `rustok_channel_ports::postgres_projection::POSTGRES_IDENTITY_GENERATIONS` into the Product Index freshness query. That keeps the Channel generation and Product rows in the same PostgreSQL snapshot.
* **Detection:** Start with `rg -ni '(from|join) (products|product_[a-z_]+|channels|channel_index_[a-z_]+)' crates/modules/rustok-distribution/src`. Review ownership and verify that delayed or deleted owner state is rejected before pagination and exact count.
* **Commerce example:** The storefront Product list had a compiled ORM handler
  alongside the owner-port handler. Remove the superseded handler and check that
  Product counts and pages the same tenant- and channel-filtered SQL query.
* **Localized record example:** The scaffold publishes an exact-locale
  publication and revision predicate. The module control plane supplies the
  tenant discovery decision. Index combines both before selecting the page
  and counting. The PostgreSQL fixture checks the period after an owner edit
  or withdrawal and before the next Outbox delivery.
  [Owner predicate](../../xtask/src/scaffold/persistence/index_publication.rs.in),
  [PostgreSQL fixture](../../xtask/src/scaffold/matrix/index_fixture.rs.in)
* **Separate database:** Ask the owner to match bounded candidate keys by
  record ID, exact locale and revision in one snapshot. Preserve the caller's
  candidate order. Applying that check to a single already-paginated batch
  cannot establish exact count or a filled page. The serving adapter must
  define continuation over raw candidates. Seal the last inspected identity
  so skipped unpublished IDs cannot be read from the token. Leave accepted
  lookahead for the next page and allow an empty page to continue when a
  bounded window was entirely stale. Detect the owner checks with
  `rg -n 'row.revision == candidate.revision|after_candidate|POSTGRES_FRESHNESS' crates/modules/rustok-distribution xtask/src/scaffold`.
  [Remote public reader](../../crates/modules/rustok-distribution/src/localized_record_index/public_reader.rs)
* **Ranked Search:** An ID-only decision can admit a replacement projection
  written between owner verification and the final ranked query. Bind the
  verified owner, entity, ID, exact locale, revision and title in the final
  SQL predicate used for the page, total and facets. Detect the binding with
  `rg -n 'exact_copies|module_record,revision' crates/modules/rustok-search/src`.
  [Search execution](../../crates/modules/rustok-search/src/pg_engine.rs)
* **Standalone detail cache:** An existing value cannot establish current
  publication. Probe the owner for the exact tenant, record and locale before
  cache lookup. Scope keys by the full request identity and admitted revision.
  Fill only when the authoritative payload still carries that revision. If a
  concurrent edit or withdrawal wins between probe and fill, return the new
  owner outcome without writing the previous key. Detect the gates with
  `rg -n 'published_revision|current_title' crates/modules/rustok-distribution/src/localized_record_index`.
  [Cache binding](../../crates/modules/rustok-distribution/src/localized_record_index/cache.rs)

### Owner contract for a composed command (`P-DISTRIBUTION-OWNER-COMMAND`)

* **Category:** Module isolation. **Dimensions:** Ownership, side effects and replay.
* **Problem:** The Digital Keys posting adapter assembled the stock document in
  Distribution and called the concrete journal service. The same kind of
  concrete owner call appears in the Product Taxonomy binding. An owner API or
  storage change can then require edits in the composition crate, even when
  the operation's public semantics still hold.
* **Pattern Solution:** Publish the missing operation in the owner's ports
  package. The consumer maps its own facts to the typed request. Composition
  supplies the selected provider. The owner retains the authorization contract,
  transaction, receipt and conflict behavior.
  ```rust
  let journal_id = accounting
      .post_document(context, request, Some(initiated_by))
      .await?;
  ```
* **Detection:** Run `rg -n 'Service::new|::services::|_in_tx\(' crates/modules/rustok-distribution/src -g '!**/*test*'`. Trace hits from registration to the owner operation. Separate factory selection from execution and identify explicit shared-transaction boundaries before moving a call.
  [Accounting contract](../../crates/modules/rustok-accounting/ports/src/lib.rs),
  [Digital Keys caller](../../crates/modules/rustok-digital-key/src/controllers/mod.rs)

---

### Pattern 25: Observe Trigger-Derived Revisions (`P-TRIGGER-ROW-CHANGE`)

* **Category:** Transactional integrity. **Dimension:** Side-effect completeness.
* **Problem:** A PostgreSQL `AFTER UPDATE OF revision` trigger checks the statement's target columns. An earlier `BEFORE UPDATE` trigger can change the revision on a scalar edit, leaving the append-only projection at its previous watermark. Both the initial Product graph ledger and its canonical successor contained this defect.
* **Pattern Solution:** Match the row transition after the write. Reuse the owner reconciler so the source and derived watermark commit together.
  ```sql
  CREATE OR REPLACE TRIGGER trg_products_index_graph_projection_update
  AFTER UPDATE ON products
  FOR EACH ROW
  WHEN (OLD.index_revision IS DISTINCT FROM NEW.index_revision)
  EXECUTE FUNCTION rustok_product_capture_index_graph_projection_from_product();
  ```
* **Detection:** Run `rg -ni 'AFTER UPDATE OF .*revision|NEW\\.[a-z_]*revision\\s*:=' crates/modules` and compare each live update trigger with the preceding triggers on its table. On PostgreSQL, update an indexed scalar alone and verify that the projection records the final revision.

---

### Pattern 26: Clean Up Only Created Fixtures (`P-FIXTURE-OWNERSHIP`)

* **Category:** Resource ownership. **Dimension:** Side-effect completeness.
* **Problem:** The PostgreSQL smoke and fresh verifier used a fixture name as evidence of ownership. If creation failed because the database or role already existed, dropping that name could delete a resource from another run.
* **Pattern Solution:** Treat each successful exclusive creation as the acquisition of that resource. Carry partial acquisition into cleanup and surface cleanup errors alongside the primary failure.
  ```rust
  create_postgres_database(&admin, &name).await?;
  let result = run_fixture(&name).await;
  let cleanup = drop_postgres_database_if_exists(&admin, &name).await;
  finish_fixture(result, cleanup)
  ```
* **Detection:** Run `rg -ni 'DROP (DATABASE|ROLE) IF EXISTS|drop_postgres_database_if_exists' crates` and trace ownership on each cleanup path. Pre-create the fixture name and verify that the attempt fails while the original resource survives.

### P-SCAFFOLD-DIRECTORY-PREFLIGHT — check the directories apply will claim

* **Category:** Filesystem planning. **Dimensions:** Admission and concurrency.
* **Problem:** Native scaffold preview checked individual file targets but
  accepted occupied Next Admin package and dashboard directories when they held
  only unrelated files. Apply requires exclusive ownership of those directories.
* **Pattern solution:** Check the vacancy and parent of each directory that the
  selected profile creates. Reuse the same check at apply and keep the exclusive
  claim to handle a competing writer after planning.
  ```rust
  let package_root = root.join(PACKAGES).join(&route);
  require_vacant_directory(&package_root)?;
  ```
* **Detection:** Run `rg -n 'claimed_roots|require_vacant_directory' xtask/src/scaffold`.
  Exercise preview and apply with an occupied root containing an unrelated file
  and verify that both preserve it.

### P-SOURCE-EDIT-ANCHOR — derive insertion offsets from parsed source

* **Category:** Source generation. **Dimensions:** Identity and side effects.
* **Problem:** A textual `"paths": {` search could select a field outside
  `compilerOptions` or miss valid formatting. Adding a fixed trailing comma
  also made a previously empty object invalid.
* **Pattern solution:** Resolve the target by its syntactic path and derive the
  insertion offset from that node's source bytes. Add separators according to
  the parsed entries. Apply the same approach as scaffold TOML registration,
  which inserts using parser spans.
  ```rust
  let paths = options.paths.get();
  let existing: HashMap<String, Vec<String>> = serde_json::from_str(paths)?;
  let separator = if existing.is_empty() { "" } else { "," };
  ```
* **Detection:** Run `rg -n 'split_once.*anchor|find.*anchor|RawValue' xtask/src/scaffold`.
  Test repeated field names at different nesting levels, empty containers and
  byte preservation outside the insertion.

### Pattern 27: Strongly-Typed Domain & Library Errors (`P-TYPED-DOMAIN-ERROR`)

* **Category:** API design & error handling. **Dimension:** Branch completeness & anti-swallowing.
* **Problem:** Using bare `String`, `&str`, or `anyhow::Error` as error types in library crates or domain modules erases error identity, loses compiler-checked variant discrimination, prevents callers from cleanly handling and matching domain outcomes, and forces string inspection.
* **Pattern Solution:** Define strongly-typed error enums via `#[derive(thiserror::Error)]` in each module or library. Ensure every failure path returns a typed error variant that callers can match on.
  ```rust
  #[derive(Debug, thiserror::Error)]
  pub enum ModuleOperationError {
      #[error("module '{0}' was not found")]
      NotFound(String),
      #[error("invalid module state: {0}")]
      InvalidState(String),
  }
  ```
* **Detection:** Doctor checks for `Result<..., String>`, `Result<..., &str>`, or `anyhow::` in non-test, non-CLI library and module code.

### Pattern 28: Idiomatic Pattern Matching Over Check-Then-Unwrap (`P-CHECK-THEN-UNWRAP`)

* **Category:** Reliability & idiomatic Rust. **Dimension:** Branch completeness & order of operations.
* **Problem:** Checking an `Option` or `Result` with `.is_some()`, `.is_none()`, `.is_ok()`, or `.is_err()` and then unwrapping with `.unwrap()` or `.expect()` in subsequent statements bypasses Rust's affine type system. If the variable is mutated, shadowed, or refactored, the unwrap can panic. Furthermore, developers are often tempted to silence `P-ZERO-PANIC-PROD` with dummy invariant comments rather than binding the value atomically.
* **Pattern Solution:** Use idiomatic Rust pattern matching (`if let Some(val) = ...`, `if let Ok(val) = ...`, or `match`) to bind the inner value safely and atomically without panic-prone unwraps.
  ```rust
  // Anti-pattern: check-then-unwrap
  if user.is_some() {
      let u = user.unwrap();
      process(u);
  }

  // Idiomatic pattern: atomic binding
  if let Some(u) = user {
      process(u);
  }
  ```
* **Detection:** Doctor checks for `if <var>.is_some()` or `if <var>.is_ok()` followed by `<var>.unwrap()` or `<var>.expect(...)` in the subsequent scope window.

---

### Pattern 29: Mounted-Copy Drift (`P-COPY-DRIFT-MOUNT`)
* **Category:** Compilation Hygiene & Zero AI Slop. **Dimension:** Single source of truth.
* **Problem:** A wrapper module hand-inlines the body of a sibling source file — typically as `mod legacy { /* full copy of owner_file.rs */ }` under a mounted facade — instead of mounting that file. The copy is usually rustfmt-reformatted, so a textual diff against the original shows only line-wrapping noise while the two bodies silently drift apart as independent sources. Any fix applied to the original file (a bounded diagnostic, a new error variant, a signature change) does not reach the mounted copy, and the copy's stale behavior is what actually serves the mounted path. This is the mechanical-slop form of `P-DEAD-TWIN`: the twin is not dead, it is live and diverging.
* **Pattern Solution:**
  1. Mount the single owner of the source instead of pasting it: `mod legacy { include!("owner_file.rs"); }` for the contracted facade family (see the `P-ZERO-INCLUDE` mounted-facade boundary), or a normal `mod owner_file;` with explicit re-exports elsewhere.
  2. When auditing a suspected copy, normalize both bodies (strip indentation, collapse whitespace) before diffing; a raw diff hides semantic equivalence under reformatting noise. The storefront checkout audit found a 611-line copy whose raw diff exceeded a thousand lines while the normalized diff was zero.
  3. Keep wrapper-only concerns (sanitizing adapters, public policies, bounded mappers) in the wrapper file, and keep the owner file free of wrapper imports so it can be mounted textually without shim indirection. Where the owner file must reference crate items through shims, keep the `use super::..._shim as ...;` lines in the wrapper immediately before the include.
  4. A copy that exists only to rename an import (a "facade copy" instead of a facade) is the same defect: fix the import path or the module wiring instead of duplicating the body.
* **Detection:** Manual today. Candidate heuristic: a file containing a `mod` block whose whitespace-normalized content matches another file in the same crate at ≥90% (after stripping the wrapper's own items), reported as a duplicate-source finding with the matched path.

---

### Pattern 30: Bounded Owner Facts at Boundaries (`P-BOUNDED-OWNER-FACTS`)
* **Category:** Observability & Diagnostic Safety. **Dimension:** Data minimization at owner boundaries.
* **Problem:** Adapter and guard code at owner boundaries logs raw owner values — `error = ?error`, `internal_message = %error.message`, `tenant_id = %context.tenant_id`, `scope = ?request.scope`, or raw UUID request fields (`checkout_operation_id = %request.checkout_operation_id`). Raw `Debug`/`Display` of owner errors and request payloads forwards owner-internal text (validation messages, provider payloads, PII-shaped identifiers) into consumer-facing logs, and it makes log shape depend on owner internals that change without notice. The recurring verified form of this defect is a raw field appearing in one log site while sibling logs in the same file already use the bounded shape — the file itself proves the intended contract.
* **Pattern Solution:**
  1. Log bounded facts instead of values: presence flags (`channel_present`), non-nil checks (`checkout_operation_id_non_nil = !request.checkout_operation_id.is_nil()`), lengths (`tenant_id_length`, `owner_message_len`), and closed enum labels (`scope_kind = request_facts.scope_kind`, `error_kind`).
  2. Derive the bounded facts once per call (`let request_facts = cart_promotion_request_facts(&request);`) and reuse the same facts structure in validation, logging, and mapping so the shapes cannot diverge.
  3. Owner-internal service files may log their own values; the boundary is the mounted/sanitizing adapter. When a facade mounts an owner file that still carries raw logging (contracted `P-COPY-DRIFT-MOUNT` cutovers), the raw lines live in the owner file where the owner's diagnostic contract governs them, not in the wrapper.
  4. Keep the public error path and the diagnostic path separate: the public envelope carries a stable code and static message; the correlated log carries the bounded facts. Never satisfy a bounded-diagnostics requirement by logging the raw value through a different macro level.
* **Detection:** Doctor rule `P-BOUNDED-OWNER-FACTS` flags `tracing` macro calls emitting raw owner fields (`?error`, `%error.message`, `%context.tenant_id`, `%request.<field>`, or raw `token`/`secret`/`password`/`cookie`/`authorization`/`private_key`) in files that already establish bounded sibling shapes (`*_present`, `*_length`, `*_len`, `*_non_nil`, `*_kind`). The exact [core SIEM webhook diagnostic owner](../../crates/libs/rustok-core/src/security/audit.rs) also admits the bounded batch-size/count facts: raw configured destination URL in startup/send-result tracing, or the directly bound reqwest request error (its Display may include the URL). Require explicit configuration/exporter types, the visible Webhook or req.send().await branch, canonical tracing macro and short direct field/token shape; exclude redacted URLs/errors and unrelated macros/types. This is separate from the general CodeQL sensitive-logging query, not an assertion that SIEM is enabled.

---

### Pattern 31: Infallible Integer Casts (`P-TRY-FROM-LEN-PANIC`)
* **Category:** Reliability & Panic Prevention. **Dimension:** Zero runtime panics in production.
* **Problem:** Production code converts container lengths via `u64::try_from(slice.len()).expect("bounded component length")` or `.unwrap()`. Converting `usize` to `u64` is infallible on 32-bit and 64-bit target architectures (`len as u64`). Using `try_from().expect()` introduces panic branches, pollutes code with pseudo-invariants, and increases runtime fragility.
* **Pattern Solution:**
  1. Use infallible native casts for widening integer conversions: `let length = value.len() as u64;`.
  2. Reserve `try_from` only for narrowing integer conversions (e.g. `u64 -> u32` or `usize -> i32`), and always propagate or handle the resulting error without `expect` or `unwrap`.
* **Detection:** Doctor rule `P-TRY-FROM-LEN-PANIC` reports heuristic length-conversion candidates, preserving the destination type. `u64` and `usize` conversions are P2 review candidates; `i64` and `u32` conversions are P1 because the range may be narrower. Direct regex match on `(?:u64|usize|i64|u32)::try_from\s*\([^)]*\.len\(\)\s*\)\s*\.(?:expect|unwrap)`.

---

### Pattern 32: Non-Panicking Migration Failure Paths (`P-MIGRATION-PANIC`)
* **Category:** Database & Migration Integrity. **Dimension:** Branch completeness and anti-swallowing.
* **Problem:** Database migrations use `unreachable!()` or `panic!()` in dialect match branches (e.g. `match manager.get_database_backend() { DbBackend::Postgres => ..., _ => unreachable!(...) }`). When migrations are executed in an unsupported dialect or during dry-run validations, panicking aborts the process rather than reporting a typed `DbErr::Custom`.
* **Pattern Solution:**
  1. Always return a typed migration error: `_ => Err(DbErr::Custom("unsupported database backend".to_string()))`.
  2. Ensure migration failure paths preserve rollback semantics without tearing down the host process.
* **Detection:** Doctor rule `P-MIGRATION-PANIC`: flags `unreachable!()` and `panic!()` inside `src/migrations/*.rs`.

---

### Pattern 33: Unique Distributed Lease Ownership Token (`P-DISTRIBUTED-LEASE-OWNER`)
* **Category:** Distributed Concurrency & Coordination. **Dimension:** Concurrency and TOCTOU.
* **Problem:** Distributed lease claiming (e.g. for scheduled jobs, outbox relays, reconcilers) uses process-local counters (e.g. `worker-1` or `format!("worker-{}", id)`). When multiple replica instances run concurrently, multiple distinct replicas claim or renew leases under the identical owner token, leading to split-brain execution and concurrent mutation races.
* **Pattern Solution:**
  1. Include a globally unique instance token in every lease owner identifier: `format!("{worker_prefix}:{}:{}", instance_id, Uuid::new_v4())` or storage-issued fencing tokens.
  2. Validate that the lease owner string fits the database column schema length without truncation.
* **Detection:** Doctor rule `P-DISTRIBUTED-LEASE-OWNER`: flags `claim_lease` / `claim_execution` where the owner string uses static prefixes without instance-level entropy.

---

### Pattern 34: Atomic Backpressure Queue Reservation (`P-ATOMIC-BACKPRESSURE`)
* **Category:** Concurrency & Resource Bounding. **Dimension:** Order of operations and concurrency.
* **Problem:** A `load-then-increment` sequence on atomic counters (`capacity.load()` followed by `if capacity < max { capacity.fetch_add(1) }`) is a check-then-act race. Concurrent tasks can all observe capacity below the threshold and collectively overrun the buffer, leading to silent message drops in bounded broadcast rings.
* **Pattern Solution:**
  1. Reserve queue permits with an atomic compare-and-swap loop (`compare_exchange` or `fetch_update`).
  2. Release reservations consistently on completion, send failure, and task cancellation.
* **Detection:** Doctor rule `P-ATOMIC-BACKPRESSURE`: flags atomic `.load()` followed by conditional `.fetch_add()` within lexical window.

---

### Pattern 35: Background Worker Task-Handle Liveness (`P-WORKER-READINESS-LIVENESS`)
* **Category:** Runtime Observability & Health. **Dimension:** State transition integrity.
* **Problem:** Long-lived background workers (outbox relay, cache synchronizer, index reconciler) are spawned with `tokio::spawn`, but their `JoinHandle` is discarded or omitted from readiness probes. When a worker terminates unexpectedly, the HTTP host remains green (200 OK) while background operations have silently stopped.
* **Pattern Solution:**
  1. Retain worker `JoinHandle`s in health registries and verify `!handle.is_finished()` in readiness snapshots.
  2. Mark optional workers as required once they are successfully initialized.
* **Detection:** Manual review of startup lifecycle services; verify that spawned workers register liveness probes.

---

### Pattern 36: Critical Identity Fallback Leakage (`P-NIL-IDENTITY-FALLBACK`)
* **Category:** Multi-Tenancy & Authorization. **Dimension:** Preconditions & bounds / Branch completeness.
* **Problem:** Replacing `.expect()` with `.unwrap_or_default()` or `unwrap_or(Uuid::nil())` on critical entity identities (`seller_id`, `actor_id`, `user_id`, `channel_id`, `account_id`, `order_id`, `organization_id`). When the identity is absent or malformed, the operation silently proceeds with Nil UUID (`00000000-0000-0000-0000-000000000000`), polluting shared data stores or bypassing tenant isolation.
* **Pattern Solution:**
  1. Fail closed on missing required identities: `entity_id.ok_or(DomainError::IdentityRequired)?`.
  2. If the field is truly optional in the domain, model it explicitly as `Option<Uuid>` and check `is_some()` rather than collapsing to Nil.
* **Detection:** Doctor rule `P-NIL-IDENTITY-FALLBACK`: flags `.unwrap_or_default()` or `unwrap_or(Uuid::nil())` on critical identity identifiers.

---

### Pattern 37: SQLite Row Lock Bypass (`P-SQLITE-UNLOCKED-RACE`)
* **Category:** Database Concurrency & Isolation. **Dimension:** Order of operations and concurrency.
* **Problem:** Because SQLite does not support `SELECT ... FOR UPDATE`, dialect match arms discard locking (`DbBackend::Sqlite => query, _ => query.lock_exclusive()`). Under SQLite's default deferred transaction mode (`BEGIN DEFERRED`), omitting row locks allows concurrent transactions to interleave read-modify-write operations, leading to lost updates.
* **Pattern Solution:**
  1. Ensure transactions in SQLite are opened with immediate write locks (`BEGIN IMMEDIATE`) or serialized via an application mutex.
  2. Document the concurrency contract explicitly: `// INVARIANT: SQLite transaction uses BEGIN IMMEDIATE isolation`.
* **Detection:** Doctor rule `P-SQLITE-UNLOCKED-RACE`: flags SQLite dialect arms that discard `.lock_exclusive()` without an invariant comment.

  Comments receives a caller-owned transaction. Its SQLite branch executes a
  scoped no-op thread update before the first lookup, including for a missing
  target. This acquires the SQLite writer slot before the transaction can
  take a read snapshot that a competing commit would invalidate. See
  [thread storage](../../crates/modules/rustok-comments/src/entities/comment_thread.rs).

  **Pages examples:** the shared admission helper lives in
  [page persistence](../../crates/modules/rustok-pages/src/services/page/persistence.rs);
  exact metadata translation and route-history import must use the same
  immediate SQLite writer boundary before reading their revision/route ledgers.

  **Forum example:** a deferred reply deletion or topic restoration could read
  a snapshot before its first write, then fail to upgrade the transaction after
  a concurrent commit. Start the owner transaction with
  `let txn = begin_storage_write(&self.db).await?;` before reading lifecycle
  state. Detect these entry points with `rg -n 'fn (delete|restore)|begin_storage_write|\.begin\(' crates/modules/rustok-forum/src/services/{topic,reply}_owner.rs`.
  See [platform writer admission](../../crates/libs/rustok-api/src/bound_table.rs).

---

### Pattern 38: Silent Domain Event Discard (`P-SILENT-EVENT-DISCARD`)
* **Category:** Distributed State & Messaging. **Dimension:** Side-effect completeness / Anti-swallowing.
* **Problem:** Domain events or outbox entries dispatched via `let _ = event_dispatcher.publish(event).await` or `.enqueue(event).await.ok()`. If the outbox table or message broker fails, the mutation commits while downstream consumers (search indexing, cache invalidation, billing, notifications) are never notified, causing silent state desynchronization.
* **Pattern Solution:**
  1. Atomically write outbox records in the same transaction as the primary mutation.
  2. Propagate publication errors with `?` or initiate compensatory rollback.
* **Detection:** Doctor rule `P-SILENT-EVENT-DISCARD`: flags `let _ =` or `.ok()` on event dispatcher / outbox publication calls.

---

### Pattern 39: Loop Helper Database Calls (`P-LOOP-HELPER-AWAIT`)
* **Category:** Persistence & Performance. **Dimension:** Algorithmic correctness.
* **Problem:** N+1 database queries hidden inside loop bodies by extracting the query into a helper method (e.g. `for item in items { self.load_item_details(txn, item.id).await?; }`). Static scanners that check only for direct `.all(&txn).await` miss these indirect query loops.
* **Pattern Solution:**
  1. Batch load related records before the loop: `let map = self.load_items_batch(txn, &ids).await?;`.
  2. Lookup in-memory from the pre-fetched map inside the loop.
* **Detection:** Doctor rule `P-LOOP-HELPER-AWAIT`: flags database helper method calls with transaction/db handles inside loop bodies.

---

### Pattern 40: Unchecked Slice Range Indexing (`P-BYTE-SLICE-PANIC`)
* **Category:** Memory & Codec Safety. **Dimension:** Preconditions and bounds.
* **Problem:** In binary decoders and token parsers, indexing byte slices with constant ranges (e.g. `&bytes[0..12]` or `&slice[1..5]`) without verifying length first. Malformed or truncated inputs cause runtime panics (out-of-bounds index).
* **Pattern Solution:**
  1. Check slice length up-front: `if bytes.len() < 12 { return Err(CodecError::TooShort); }`.
  2. Or use safe slicing: `bytes.get(..12).ok_or(CodecError::TooShort)?`.
* **Detection:** Doctor rule `P-BYTE-SLICE-PANIC`: flags direct range slicing on slice/buffer variables without length guards.

---

### Pattern 41: Shadow Macro & Module Include Hijack (`P-SHADOW-MACRO-HIJACK`)
* **Category:** Module Architecture & Maintainability. **Dimension:** Branch completeness & state transition.
* **Problem:** Masking external crates or shadowing standard library macros (e.g. defining local `mod rustok_pricing_shim`, `macro_rules! format { ... }`, or `use self::shim as ...`) and then textually embedding target code via `include!("...")` to alter its compile-time behavior without explicit interfaces. This breaks language server navigation, rust-analyzer, incremental compilation, and creates confusing AST scoping bugs.
* **Pattern Solution:**
  1. Refactor underlying services to accept explicit typed parameters, configuration structs, or traits instead of ambient module names.
  2. Implement proper error boundary wrappers with `thiserror` rather than hijacking macro expansions.
* **Detection:** Doctor rule `P-SHADOW-MACRO-HIJACK`: flags local `macro_rules!` format/println or `..._shim` module definitions followed by `include!(...)`.

---

### Pattern 42: Inherent Impl Splitting via Textual Inclusion (`P-SPLIT-INHERENT-IMPL-HACK`)

- **Category** — Module structure.
- **Logic dimension** — Cohesion.
- Multiple literal `include!("fragment.rs")` directives inside one inherent impl splice
  source fragments into the item scope. The included fragments depend on that
  scope for imports and resolution.
- An inherent impl can reside in a different module in the same crate. Put
  coherent impl blocks in ordinary modules where field visibility permits it,
  or extract helpers with explicit arguments.

```rust
mod read {
    use super::Store;

    impl Store {
        pub fn read(&self, key: &str) -> Option<String> {
            self.read_entry(key)
        }
    }
}
```

Doctor flags an inherent impl with at least two direct literal Rust includes.
The generic `P-ZERO-INCLUDE` rule covers literal includes elsewhere. The
specific rule uses syntax and does not expand macros.

---

### Pattern 43: Production Dependency Hidden in Dev-Dependencies (`P-DEV-DEP-PROD-LEAK`)
* **Category:** Build Invariants & Dependency Sovereignty. **Dimension:** Preconditions & bounds.
* **Problem:** A library crate or domain module references an external or workspace dependency in production code (`src/` or `migrations/`), but that dependency is declared exclusively under `[dev-dependencies]` in `Cargo.toml`.
  - When running `cargo check -p <crate>` or `cargo test`, Cargo implicitly compiles dev-dependencies, masking the deficiency during local crate development.
  - However, when downstream consumer crates depend on the library (e.g. `rustok-server` or CLI tools), or when compiling `--lib` without dev-dependencies, Cargo excludes dev-dependencies. The compilation abruptly crashes with `error[E0433]: cannot find module or crate X in this scope`.
* **Pattern Solution:**
  1. Inspect whether the dependency is genuinely required in production or migrations.
  2. If required, move the dependency into `[dependencies]` in `Cargo.toml`.
  3. If optional or target-specific, feature-gate both the dependency in `[dependencies]` and its usage in code (`#[cfg(feature = "...")]`).
* **Detection:** Doctor rule `P-DEV-DEP-PROD-LEAK` compares dev-only Cargo names with the roots of parsed `use` imports (including groups and multiline imports), direct `extern crate` declarations, and simple same-line paths in non-test source. Nested segments such as `helper` in `crate::helper::Type` do not name a dependency. The rule does not resolve names or expand macros; files that fail parsing keep the lexical fallback.

---

### Pattern 44: Incompatible String Argument to MapErr (`P-MAP-ERR-STRING-CONVERSION-MISMATCH`)
* **Category:** Type safety and error propagation.
* **Problem:** `Result::map_err` passes the source error to the supplied function. A constructor receiving `String` is correct when the source error already is `String`; the name of the constructor does not establish a mismatch.
* **Review:** Use an explicit typed conversion if the errors differ. Convert the error to text only when discarding its structured information is intentional.
* **Detection:** Doctor imports [rustc E0631](https://doc.rust-lang.org/error_codes/E0631.html) through `--cargo-diagnostics` only when rustc identifies the bound in [Result::map_err](https://doc.rust-lang.org/stable/std/result/enum.Result.html#method.map_err) and reports a found function taking `String`. Other compilation errors remain visible in Cargo; Doctor does not guess the error type from source spelling.

---

## 3. Summary Matrix

The evidence column describes how to verify the invariant at its owner. “Manual” means RusToK Doctor has no rule for that pattern.

| ID | Dimension | Evidence to verify | RusToK Doctor |
|---|---|---|---|
| `P-SCOPE-GENERIC` | Structure | Equivalent behavior and one owner across scopes | Manual |
| `P-DB-CHECK` | State integrity | Database rejects invalid state transitions or combinations | Manual |
| `P-LOCK-ORDER` | Concurrency | Competing writers cannot invalidate a checked precondition | Manual |
| `P-FAIL-CLOSED` | Authorization | Missing scope is denied even for an otherwise public resource | Heuristic: explicit success for absent scope |
| `P-RELEASE-SECURITY-MODE-DRIFT` | Deployment security | Release binaries retain production security gates regardless of environment label | High: `cfg!(debug_assertions)` outside `common/settings.rs` |
| `P-TENANT-AUTHORITY-TO-HOST-WRITE` | Authorization scope | Tenant grants cannot authorize host-global filesystem mutations | Manual: inspect host-wide side effects |
| `P-ID-ENTROPY` | Calculation | Effective entropy, uniqueness scope, and collision handling | Heuristic: named widths, UUID compaction, short-ID schema |
| `P-ANTI-SWALLOW` | Failure paths | Required failures propagate or are handled and observable | Heuristic: discarded call, `black_box`, empty JSON entry or default HTTP client replacing a construction error |
| `P-ZERO-INCLUDE` | Module structure | Handwritten Rust is wired with explicit modules | High: direct literal Rust inclusion outside recognized exemptions |
| `P-CONFIG-BOUND` | Preconditions | All writers reject invalid combinations and limits | Manual |
| `P-DEAD-TWIN` | Ownership | Active callers and exports show whether an implementation is redundant | Heuristic: broad inner lint suppression |
| `P-BOUNDED-TREE` | Algorithmic bounds | Deep, wide, and cyclic input respects the declared budget | Manual |
| `P-GQL-SELECTED-OP` | GraphQL authorization | Only the operation selected for execution is classified | Manual |
| `P-GQL-FRAGMENT-CYCLE` | GraphQL parser safety | Cyclic fragment graphs terminate while retaining reachable field detection | Manual |
| `P-TOKEN-CEILING` | OAuth/RBAC authorization | REST gates cannot widen the effective token permissions by rereading grants | Manual |
| `P-LOCKOUT-PASSWORD-ORACLE` | Authentication | Correct and incorrect passwords produce the same result while an account is locked, including a concurrent lock transition | Manual |
| `P-BATCH-QUERY` | Performance and concurrency | Query count stays bounded without changing lock or result semantics | Heuristic: transaction query in a loop |
| `P-ZERO-PANIC-PROD` | Reliability | Runtime inputs cannot trigger panic paths | Heuristic: panic-prone calls |
| `P-HOTPATH-ALLOC` | Allocation | Invalid requests avoid unnecessary allocations on the affected path | Heuristic: early clone |
| `P-SQLSTATE-DISCRIM` | Error mapping | Real SQLSTATE and constraint failures map correctly | Heuristic: error-message substring match |
| `P-STRUCTURED-TRACE` | Observability | Emitted or inherited spans contain required context | Heuristic: mutation name and nearby span marker |
| `P-TXN-ROLLBACK-SWALLOW` | Failure paths | Commit errors propagate and rollback errors remain observable | Heuristic: discarded finalization call or direct `.await.ok()` conversion |
| `P-FIXTURE-OWNERSHIP` | Side effects | Name collisions leave pre-existing fixtures intact | Manual |
| `P-SYNC-LOCK-AWAIT` | Concurrency | Actual synchronous guard lifetimes exclude suspension | Heuristic: lock and await in lexical scope |
| `P-RAW-SQL-INTERP` | Security | Runtime values are bound and interpolated identifiers are trusted | Heuristic: formatted direct SQL or local binding |
| `P-TENANT-FALLBACK-LEAK` | Tenant isolation | Missing and wrong-tenant identities fail closed | Heuristic: fallback on a tenant selector |
| `P-OUTBOX-DETACHED` | Side effects | Domain write and outbox write commit or roll back together | Heuristic: direct publish with transaction evidence in the same function |
| `P-LEPTOS-DEAD-SIGNAL` | UI reactivity | An update reruns the intended reactive consumer | Heuristic: discarded signal read outside known reactive scopes |
| `P-UNFINISHED-CODE` | Runtime completeness | Affected runtime paths cannot reach incomplete code | Heuristic: work marker or incomplete-code macro |
| `P-SYNC-SLEEP-AWAIT` | Concurrency | Blocking delay runs outside executor workers | Heuristic: direct blocking sleep in async function |
| `P-OWNER-READ-BOUNDARY` | Ownership and concurrency | Owner controls storage reads and the adapter preserves snapshot and admission semantics | Manual |
| `P-TRIGGER-ROW-CHANGE` | Side effects | An update that derives a revision in a trigger commits the matching projection | Heuristic: column-filtered AFTER UPDATE trigger in migration SQL; inspect active migration chain and dialect |
| `P-JSON-DECODE-DEFAULT` | Failure paths | Invalid stored or external JSON is handled according to the owner's compatibility contract | Heuristic: direct `serde_json::from_*` followed by `unwrap_or_default` |
| `P-FILTER-DROPPED-ERROR` | Failure paths | Partial results and rejected items follow the owner's contract | Heuristic: `filter_map` converts item errors into `None` |
| `P-PAGE-AGGREGATE` | Calculation | An aggregate represents all matching records under the owner's filter and consistency contract | Manual |
| `P-COMMAND-ADMISSION` | Concurrency | Same-key concurrent commands serialize admission before reading receipt state | Manual |
| `P-REPLAY-PRECONDITION` | Idempotency | A replay preserves the original command identity and revision | Manual |
| `P-ORPHAN-SPAWN` | Concurrency | Background tasks supervise JoinHandles or JoinSet | High: unassigned tokio::spawn statements |
| `P-UNSAFE-VEC-SETLEN` | Memory safety | Bounds and initialization verified before set_len | Critical: direct set_len on vector |
| `P-CLIENT-PER-REQUEST` | Resource management | HTTP clients and sockets reused across requests | High: Client::new() or UdpSocket::bind in async fn or loop |
| `P-TLS-DANGER-BYPASS` | Security | Root CAs and signatures strictly verified | Critical: danger_accept_invalid_certs or dummy assertions |
| `P-UNBOUNDED-ALLOC-OOM` | Preconditions & bounds | Network payload lengths validated against max limit | Critical: vector allocated from unvalidated byte buffer length |
| `P-CANONICAL-DIGEST` | Cryptographic integrity | Variable-length elements prefixed with length in signatures/hashes | Manual |
| `P-PTR-ARG` | API design | Borrowed slices used instead of &String, &Vec, &PathBuf | High: &String, &Vec, or &PathBuf in function parameters |
| `P-BLOCKING-IO-IN-ASYNC` | Concurrency | Asynchronous tasks use non-blocking I/O or spawn_blocking | High: synchronous std::fs or std::process::Command in async fn |
| `P-STALE-ALLOW-LINT` | Code completeness | Complete the migration or scope an exception to one item with a reason | Heuristic AST check for broad or unexplained dead-code, unused, and deprecated lint exceptions |
| `P-LINT-SUPPRESSION` | Verification | Specific exception with a reason on the smallest affected item | Heuristic AST check for broad scope, lint groups, hidden stale expectations, and missing reasons |
| `P-TEST-SKIP-AS-PASS` | Verification | Report test prerequisites through the test runner | Heuristic AST check for a logged skip followed by a successful early return |
| `P-LOG-RAW-PRINT` | Observability | Production code uses tracing macros instead of raw stdout/stderr prints | High: direct println!, eprintln!, or dbg! in non-CLI/non-test code |
| `P-TYPED-DOMAIN-ERROR` | Error handling | Library and domain modules propagate strongly-typed domain errors with thiserror | High: Result with bare String, &str, or anyhow in domain/library signatures |
| `P-CHECK-THEN-UNWRAP` | Reliability | Atomic pattern matching (if let / match) used instead of check-then-unwrap | High: if .is_some()/.is_ok() followed by .unwrap()/.expect() |
| `P-COPY-DRIFT-MOUNT` | Module structure | The mounted path compiles the single owner file, not a hand-inlined copy | Manual: normalized duplicate-content match |
| `P-BOUNDED-OWNER-FACTS` | Observability | Boundary adapters log bounded facts (presence, length, kind), not raw owner values | High: raw owner field in tracing macro alongside bounded sibling facts |
| `P-TRY-FROM-LEN-PANIC` | Reliability | Infallible length conversions avoid panicking try_from | Heuristic: try_from on .len() followed by expect/unwrap; target type determines impact |
| `P-MIGRATION-PANIC` | Database integrity | Migrations return DbErr::Custom instead of crashing | High: unreachable! or panic! in migration files |
| `P-DISTRIBUTED-LEASE-OWNER` | Distributed coordination | Lease tokens are unique across replicas | Heuristic: worker-prefixed format; instance uniqueness needs owner evidence |
| `P-ATOMIC-BACKPRESSURE` | Concurrency | Queue capacity reservations use compare-and-swap | High: load-then-increment race on queue capacity atomics |
| `P-WORKER-READINESS-LIVENESS` | Observability | Readiness probes verify task-handle liveness | Manual |
| `P-NIL-IDENTITY-FALLBACK` | Authorization | Critical identities fail closed without Nil fallback | Heuristic: unwrap_or_default or Uuid::nil on identity-shaped values |
| `P-SQLITE-UNLOCKED-RACE` | Concurrency | SQLite transactions document immediate lock semantics | Heuristic: SQLite arms bypassing lock_exclusive without local invariant |
| `P-SILENT-EVENT-DISCARD` | Reliability | Event and outbox dispatch failures propagate | High: let _ = or .ok() on outbox/event publish |
| `P-LOOP-HELPER-AWAIT` | Performance | Queries in loops batched even through helper methods | Heuristic: database helper calls inside loop bodies |
| `P-BYTE-SLICE-PANIC` | Reliability | Byte slice decoders verify length before constant range indexing | Heuristic: range index on buffer without bounds check |
| `P-SHADOW-MACRO-HIJACK` | Architecture | Modules and macros not shadowed before textual inclusion | Heuristic: earlier local shim module or format/println macro before include! |
| `P-SPLIT-INHERENT-IMPL-HACK` | Architecture | Inherent impl blocks not mechanically split across include! files | Heuristic AST: multiple literal Rust includes in one inherent impl |
| `P-DEV-DEP-PROD-LEAK` | Build invariants | Production code only uses dependencies declared in [dependencies] | High: dev-only dependency referenced in non-test source |
| `P-MAP-ERR-STRING-CONVERSION-MISMATCH` | Type safety | Error mapper accepts the source error type | Rustc E0631 for Result::map_err with an incompatible String-taking function |
| `P-THISERROR-SOURCE-FIELD-COLLISION` | Error derivation | `#[from]` and `#[source]` are attached to valid error variants and fields without thiserror collisions | Heuristic AST: explicit or implicit source selection of a string-shaped payload in an Error-derived struct or variant |
| `P-LOSSY-JSON-NUMBER` | Numeric precision | Integer values and JSON numbers preserve exact precision without lossy `as f64` / `.as_f64()` casts | Heuristic: float coercion of integer types or `Value::as_f64()` comparisons |
| `P-NIL-UUID-COMPARE` | Identity invariants | Nil UUID checks use `.is_nil()` rather than direct `==` / `!= Uuid::nil()` equality | P2 heuristic: `== Uuid::nil()` or `!= Uuid::nil()` |
| `P-GRPC-DEADLINE-STATUS` | Transport timeouts | gRPC error mapping treats `Code::Cancelled` alongside `Code::DeadlineExceeded` as timeout | High: match arm with `Code::DeadlineExceeded` missing `Code::Cancelled` |
| `P-SLOP-COMMENT` | Code clarity | Comments explain non-obvious domain invariants rather than restating adjacent code | Medium: mechanical captain-obvious comment prefixes (`// create a new ...`, `// helper function to ...`, etc.) |
| `P-RUST-SELECT-CANCEL-UNSAFE` | Async cancellation | Dropped select branches do not lose progress or queue position | Heuristic AST: known cancellation-unsafe methods in branch futures |
| `P-RUST-UNSAFE-SEND-SYNC-CONTRACT` | Memory safety | Manual Send/Sync implementations uphold ownership, aliasing and synchronization invariants | Heuristic AST: every manual unsafe Send/Sync impl requires owner review |
| `P-RUST-FFI-UNWIND-BOUNDARY` | FFI reliability | Rust panics and foreign exceptions respect the selected ABI unwind contract | Heuristic AST: direct panic-capable operation inside non-unwinding ABI function |
| `P-RUST-LOCK-ORDER-CYCLE` | Concurrency | Shared locks are acquired in one canonical order while guards overlap | Heuristic AST: reversed self-field lock order across methods in one impl |
| `P-RUST-BLOCKING-TASK-CANCELLATION` | Task lifecycle | Timeout/abort does not imply a started spawn_blocking operation stopped | Manual: trace JoinHandle ownership and cooperative cancellation |
| `P-RUST-UNBOUNDED-CHANNEL` | Resource bounds | Producer admission and queue growth are bounded under slow consumers | Manual: inspect unbounded channels and end-to-end backpressure |
| `P-RUST-POISON-RECOVERY` | State integrity | Mutex poison recovery revalidates or restores protected invariants | Manual: inspect PoisonError recovery and post-panic state |
| `P-RUST-LOSSY-NUMERIC-CAST` | Numeric integrity | Numeric conversions preserve range, sign and precision | Compiler import: four Clippy cast lints plus owner-level range review |
| `P-RUST-SERDE-REQUIRED-DEFAULT` | Serialization contract | Required authority and domain fields cannot silently default when absent | Manual: compare Serde defaults with the owning schema contract |
| `P-RUST-DROP-BLOCKING` | Resource lifecycle | Destructors do not block, wait indefinitely or attempt async shutdown | Manual: inspect Drop bodies and prefer explicit close/shutdown |
| `P-RUST-LET-UNDERSCORE-FUTURE` | Async lifecycle | Required futures are polled or supervised | Clippy `let_underscore_future` |
| `P-RUST-LET-UNDERSCORE-LOCK` | Concurrency | A named guard spans the critical section | rustc `let_underscore_lock` |
| `P-RUST-UNUSED-IO-AMOUNT` | I/O integrity | Partial I/O byte counts remain accounted for | Clippy `unused_io_amount` |
| `P-RUST-STATIC-MUT-REFERENCE` | Memory safety | Shared state has a locally enforced aliasing contract | rustc `static_mut_refs` |
| `P-RUST-AWAIT-HOLDING-REFCELL` | Async lifecycle | Dynamic borrows end before reentrant work can run | Heuristic: Clippy `await_holding_refcell_ref` and actual borrow lifetime |
| `P-RUST-ARC-NONSEND-SYNC` | Ownership | Shared state satisfies the sharing contract of its owner | Heuristic: Clippy `arc_with_non_send_sync` and caller intent |

---

## 4. Periodic Domain Hygiene & Code Cleanup Utility

> [!NOTE]
> **Автономная периодическая чистка (Offline Periodic Maintenance Utility):**
> `rustok-doctor` предоставляет вспомогательную утилиту для периодической фоновой санитарной чистки кодовой базы.
> Doctor complements established Rust compiler, lint, dependency and security tools rather than replacing them. The [Doctor scope and extension policy](../../crates/utils/rustok-doctor/README.md#relationship-to-the-rust-ecosystem) requires evidence of distinct RusToK-specific signal before adding native checks; supported external tooling may run independently.
> Он **НЕ** входит в обязательный протокол непрерывного аудита (`CONTINUOUS_CODE_REVIEW.md`, `continuous-review-ledger.md`) и **НЕ** заменяет глубокую архитектурную проверку и 6 Universal Logic Dimensions.
> Агенты, выполняющие директиву `реализуй план аудита`, выполняют проверку крейта по контракту аудита. Doctor предоставляет дополнительные данные для анализа.

Doctor проверяет исходный код Rust и находит кандидатов из матрицы антипаттернов для плановой чистки:

```bash
# Periodic domain-module maintenance sweep (e.g. monthly cleanup)
npm run verify:hygiene:strict

# Scan a specific domain module (smart resolution: forum -> crates/modules/rustok-forum)
cargo xtask doctor hygiene --crate forum

# Scan multiple crates at once
cargo xtask doctor hygiene --crate commerce,forum,index

# Scan staged Rust blobs directly from the Git index
cargo xtask doctor hygiene --staged --strict

# Scan all modified files in working tree
cargo xtask doctor hygiene --changed

# Scan changes relative to a base branch
cargo xtask doctor hygiene --diff main

# Gate only source findings introduced since the base
cargo xtask doctor hygiene --diff main --only-new --strict --suggest-fixes

# Filter by minimum severity (P0 = critical only, P1 = high+, P2 = all)
cargo xtask doctor hygiene --crate commerce --severity P0

# Display remediation guidance
cargo xtask doctor hygiene --crate commerce --suggest-fixes

# Export machine-readable JSON or GitHub-flavored markdown report artifact
cargo xtask doctor hygiene --crate commerce --markdown-report commerce_hygiene.md
cargo xtask doctor hygiene --crate commerce --json --fail-on P1

# Generate a patch that appends advisory comments to the scanned source
cargo xtask doctor hygiene --crate commerce --patch commerce_hygiene.patch

# Run regression tests for the scanner
npm run test:verify:hygiene
```

The scanner runs through the `rustok-doctor` library and `xtask`. Git modes require Git.
Severity (`P0` through `P2`) describes potential impact. The separate `confidence`
field is `high` for a direct source or typed diagnostic, or `heuristic` for a candidate
that needs review. Text, JSON, CSV, and Markdown reports show both. `--severity`
filters findings by impact. `--strict` is equivalent to `--fail-on P2`: the scanner
returns `1` for high-confidence findings at or above the threshold, in text
and JSON modes. A target-selection, source-read, or diagnostics import
failure returns `2`. A failed Cargo build also returns `2` and preserves the
findings emitted before failure.

Git modes select files and scan their full contents. A pre-existing match in a
selected file can fail a gate even when the matching line was not edited.
Use [`--only-new`](../../crates/utils/rustok-doctor/docs/README.md#checking-new-findings)
to compare source findings against the Git baseline. The pull request job
uses the recorded base commit.

The patch keeps flagged Rust statements intact and appends advisory comments with
their original line numbers. Check a working-tree patch with `git apply --check`
and a `--staged` patch with `git apply --cached --check`.

The offline pass uses lexical scope and a best-effort Rust AST. It preserves
literal contents for checks that need them. Type-aware findings come from
optional rustc and Clippy diagnostics from the caller's Cargo capture.
The Leptos rule recognizes effect, memo, and `view!` delimiters. An empty report
indicates zero matches for the selected rules, sources, and available
diagnostics. Verify behavioral invariants with the owner's tests and runtime
evidence.

### Doctor coverage

Run `cargo xtask doctor coverage` from the repository. Add `--json` for the
complete mapping keyed by pattern ID. The command compares this catalog with
the same rule IDs used by the source scanner and Cargo diagnostics importer.

- `source` uses lexical or AST checks on selected Rust source.
- `compiler` requires a Cargo JSON capture with the relevant diagnostics.
- `owner_review` requires the pattern's documented source review, owner tests,
  or other evidence. This includes database, deployment, and cross-owner
  invariants whose correctness depends on behavior.

The command returns exit code 2 if an active diagnostic ID is missing from this
catalog. Run coverage after adding or renaming a detector or catalog entry.

### Rustc and Clippy diagnostics

These rules are general Rust guidance. Their compiler observations were
reproduced on isolated examples. Severity covers potential impact, and
confidence reflects which conclusions the diagnostic supports. Use the
[Doctor capture workflow](../../crates/utils/rustok-doctor/docs/README.md#importing-cargo-diagnostics)
on the owning package.

| Pattern | Default | Failure and canonical remediation | Diagnostic |
| --- | --- | --- | --- |
| `P-RUST-LET-UNDERSCORE-FUTURE` | P1 high | A wildcard discards a future without polling it. Use `operation().await?` for required work or transfer ownership to a supervised task. Use `drop(future)` to make intentional abandonment explicit. | [Clippy `let_underscore_future`](https://rust-lang.github.io/rust-clippy/master/index.html#let_underscore_future) |
| `P-RUST-LET-UNDERSCORE-LOCK` | P1 high | A wildcard discards the synchronization guard immediately. Keep `let _guard = lock.lock()?` in scope for the critical section. Use `drop(guard)` for explicit release. | [rustc `let_underscore_lock`](https://doc.rust-lang.org/stable/rustc/lints/listing/deny-by-default.html#let-underscore-lock) |
| `P-RUST-UNUSED-IO-AMOUNT` | P1 high | A successful read or write may transfer fewer bytes than requested. Use the returned count, or use `reader.read_exact(&mut buf)?` or `writer.write_all(buf)?` when the contract requires a complete transfer. | [Clippy `unused_io_amount`](https://rust-lang.github.io/rust-clippy/master/index.html#unused_io_amount) |
| `P-RUST-STATIC-MUT-REFERENCE` | P0 high | A reference to `static mut` places aliasing requirements across potentially reentrant or concurrent access. Prefer an immutable `static` that holds a suitable atomic, mutex, or one-time initializer. | [Rust 2024 `static_mut_refs`](https://doc.rust-lang.org/edition-guide/rust-2024/static-mut-references.html) |
| `P-RUST-AWAIT-HOLDING-REFCELL` | P1 heuristic | A dynamic borrow across suspension may conflict with reentrant access. An inner scope can compute an owned value and end the borrow before `.await`. Review explicit drops and the actual borrow lifetime. | [Clippy `await_holding_refcell_ref`](https://rust-lang.github.io/rust-clippy/master/index.html#await_holding_refcell_ref) |
| `P-RUST-ARC-NONSEND-SYNC` | P2 heuristic | An atomic reference count leaves the inner type's thread-safety requirements in place. Use `Rc` for local ownership where the API permits it, or use an inner type with the required synchronization guarantees. | [Clippy `arc_with_non_send_sync`](https://rust-lang.github.io/rust-clippy/master/index.html#arc_with_non_send_sync) |
| `P-RUST-EAGER-FALLBACK-ALLOCATION` | P2 heuristic | Review work done before the fallback is selected; defer it only if evaluation order and side effects permit. No allocation cost is inferred. | [Clippy `or_fun_call`](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#or_fun_call) |
| `P-RUST-ERROR-CAUSE-DISCARDED` | P2 heuristic | Review ignored error causes while preserving intentional redaction. | [Clippy `map_err_ignore`](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#map_err_ignore) |
| `P-RUST-STRING-FORMAT-ALLOCATION` | P2 heuristic | Review temporary formatting copied into an existing String; preserve exact output and formatting errors. | [Clippy `format_push_string`](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#format_push_string) |
| `P-MAP-ERR-STRING-CONVERSION-MISMATCH` | P1 high | A String-taking error mapper is incompatible with the error passed by Result::map_err. Review the actual conversion. | [rustc E0631](https://doc.rust-lang.org/error_codes/E0631.html), limited to the Result::map_err bound and String-taking signature notes |
| `P-RUST-LOSSY-NUMERIC-CAST` | P2 heuristic | Prove that the admitted inputs preserve width, sign, and precision. Use checked conversions or an exact representation at domain boundaries. | `clippy::cast_possible_truncation`, `clippy::cast_possible_wrap`, `clippy::cast_sign_loss`, `clippy::cast_precision_loss` |

### Verified compiler overlap

Check this register before adding or broadening a native rule. It records
the tested **source shape**, the compiler diagnostic that already covers it,
and what Doctor should still report. A lint that was off by default is
still an overlap when explicitly enabled. The linked checkpoints retain
the RusToK witnesses or controls, pinned toolchain, profiles and outcome.

| Tested source shape | Verified diagnostic | Doctor decision | Replay evidence |
| --- | --- | --- | --- |
| Eager fallback in `unwrap_or` (owned path clone, JSON String, formatting, collection reservation) | Opt-in [Clippy `or_fun_call`](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#or_fun_call) | Compiler-owned `P-RUST-EAGER-FALLBACK-ALLOCATION`. Import the observation; do not restore the source matcher or infer an allocation. | [xtask and Fly witnesses, typed replay](../../crates/utils/rustok-doctor/docs/implementation-plan.md#native-diagnostics-must-add-signal-beyond-compiler-lints) |
| Ignored cause in `map_err(\|_\| ...)` (constant variant or literal string) | Opt-in [Clippy `map_err_ignore`](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#map_err_ignore) | Compiler-owned `P-RUST-ERROR-CAUSE-DISCARDED`. Import only; do not restore the wildcard source matcher or assume redaction is wrong. | [Translation and Tenant witnesses, Cargo replay](../../crates/utils/rustok-doctor/docs/implementation-plan.md#code-quality-let-clippy-own-discarded-map_err-causes) |
| `String::push_str(&format!(...))`, `String += &format!(...)`, qualified std format | Opt-in [Clippy `format_push_string`](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#format_push_string) | Compiler-owned `P-RUST-STRING-FORMAT-ALLOCATION`; import the type-resolved observation and do not retain the AST duplicate. Keep independent growing-prefix rebuild checks. | [PageBuilder and Fly typed replay](../../crates/utils/rustok-doctor/docs/implementation-plan.md#format-append-compiler-ownership) |
| `map_err(Constructor)` with a String-taking constructor and a different source error | [rustc E0631](https://doc.rust-lang.org/error_codes/E0631.html) | Compiler-owned `P-MAP-ERR-STRING-CONVERSION-MISMATCH`. Require the actual map_err bound and String signature notes; a constructor name is not evidence of a mismatch. | [Events and Server negative controls, rustc replay](../../crates/utils/rustok-doctor/docs/implementation-plan.md#code-quality-remove-name-only-warnings-for-error-mapping) |
| Wildcard assignment that discards a typed `Result`, including a block returning a separate unhandled result | Opt-in [Clippy `let_underscore_must_use`](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#let_underscore_must_use) | Clippy owns the type-resolved must-use fact. `P-ANTI-SWALLOW` remains a broader heuristic review and does not infer a resolved type. Do not treat this overlap as new native signal. | [Discard and propagation controls](../../crates/utils/rustok-doctor/docs/implementation-plan.md#post-release-distinguish-propagated-errors-from-discarded-values) |
| Direct call followed by discarded `.ok();` | Opt-in [rustc `unused_results`](https://doc.rust-lang.org/rustc/lints/listing/allowed-by-default.html#unused-results) | Compiler owns the ignored Option fact. Under existing `P-ANTI-SWALLOW`, import only the exact highlighted call.ok() statement with a compiler-confirmed unused Option; no native duplicate, no blanket warning on used Options or arbitrary unused results. | [Docs and historical telemetry, typed replay](../../crates/utils/rustok-doctor/docs/implementation-plan.md#failure-propagation-directory-entries-and-compiler-owned-discarded-options--2026-12-23) |
| Explicit scalar Mutex construction in a local binding | Opt-in [Clippy `mutex_atomic`](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#mutex_atomic) and [`mutex_integer`](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#mutex_integer) | Compiler-owned `P-RUST-LOCK-FOR-ATOMIC`. Retire type-only native advice: a field or parameter type does not prove independent scalar operations. Do not replace a lock used for a coordinated protocol. | [Doctor admission and Core EventBus controls](../../crates/utils/rustok-doctor/docs/implementation-plan.md#scalar-mutex-compiler-ownership) |
| Consecutive `replace` calls using the same replacement | Default [Clippy `collapsible_str_replace`](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#collapsible_str_replace) on the typed same-output control | Leave that shape to Clippy. Doctor's `P-RUST-LITERAL-REPLACE-CHAIN` remains distinct: at least four distinct patterns and distinct replacements. | [Pages/UI witnesses and same-output control](../../crates/utils/rustok-doctor/docs/implementation-plan.md#code-quality-repeated-whole-string-literal-replacements) |
| `split(...).collect::<Vec<_>>().len()` with no other consumer | Opt-in [Clippy `needless_collect`](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#needless_collect) | Doctor leaves the verified direct nonempty string/character literal split followed by Vec collection and length only to Clippy. The fixed-part-count check still requires a separate read of the parts. | [Forms/Forum witnesses and length-only control](../../crates/utils/rustok-doctor/docs/implementation-plan.md#code-quality-unbounded-split-work-before-a-fixed-part-count) |
| Direct iterator `iter().cloned().filter(...)` before materialization | Default [Clippy `iter_overeager_cloned`](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#iter_overeager_cloned) on the typed String iterator | Leave the iterator form to Clippy; native `P-RUST-CLONE-BEFORE-FILTER` is reserved for the distinct typed JSON Option shape, where Clippy does not report the rejected deep copy. | [Pages metadata and PageBuilder JSON ownership](../../crates/utils/rustok-doctor/docs/implementation-plan.md#json-clone-before-filter-and-decode) |
| ASCII lowercase on both operands of an equality check | Default [Clippy `manual_ignore_case_cmp`](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#manual_ignore_case_cmp) | Leave equality to Clippy. `P-RUST-REPEATED-FILTER-NORMALIZATION` reports repeated normalization of a captured query per item, not equality syntax. | [Blog, Index and Product witnesses and equality control](../../crates/utils/rustok-doctor/docs/implementation-plan.md#code-quality-per-row-normalization-of-a-captured-search-term) |
| `str.bytes().count()` | Default [Clippy `bytes_count_to_len`](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#bytes_count_to_len) | Leave byte counts to Clippy. `P-RUST-CHAR-COUNT-FOR-LIMIT` reports full Unicode scalar counts before an upper-bound check, never byte counts. | [Forms and Navigation witnesses and byte-count control](../../crates/utils/rustok-doctor/docs/implementation-plan.md#code-quality-unicode-maximum-comparisons-using-named-bounds) |

When a new overlap is verified, update this register and the corresponding
rule entry. Record the exact lint or rustc code, default versus opt-in result,
and the boundary of the overlap. Reopen a compiler-owned shape only with
a new real witness for a gap under the pinned compiler and relevant lints.

---

## P-JSON-DECODE-DEFAULT — Preserve JSON decode failures

- **Category:** Persisted-data integrity and compatibility.
- **Logic dimensions:** Preconditions, failure paths, side-effect completeness.
- **Historical behavior:** The AI run projections applied
  `serde_json::from_value(model.decision_trace).unwrap_or_default()` in two
  [mapping paths](../../crates/modules/rustok-ai/src/service/mapping.rs). An
  incompatible stored value could appear as an empty trace. Both paths now
  propagate decode errors through `map_err(json_err)?`.
  In [MCP policy mapping](../../crates/modules/rustok-mcp/src/persistence/models/mcp_policies.rs),
  a malformed `denied_tools` value could become an empty list. The mapping now
  parses policy lists through fallible `parse_string_list` calls. See
  [the authorization order](../../crates/modules/rustok-mcp/src/access.rs).
- **Remediation:** If the owner requires a valid trace, propagate the typed
  decode failure, as the same mapper does for `tool_calls`. For an accepted
  legacy representation, handle that representation explicitly and make unexpected
  failures observable rather than defaulting every decoding error.

```rust
let trace = serde_json::from_value(model.decision_trace).map_err(json_err)?;
```

Detection: `cargo xtask doctor hygiene --crate ai` or
`rg -n 'serde_json::from_(value|str|slice)' crates/modules/rustok-ai/src`.
Doctor detects direct chained defaults within 16 source lines as candidates;
it does not infer provenance, validate schemas, or follow intermediate bindings.

## P-FILTER-DROPPED-ERROR — Account for rejected batch items

- **Category:** Batch completeness and error visibility.
- **Logic dimensions:** Branch completeness, side-effect completeness.
- **Observed behavior:** The AI provider-target migration previously decoded profile slugs
  using `filter_map(... .ok())` when constructing a blocking error. If a slug
  could not be decoded, it was omitted from the diagnostic. The migration
  failed closed because it checked the original row count. It now propagates
  decoding failures from `String::try_get`. See the
  [migration](../../crates/modules/rustok-ai/src/migrations/m20260712_000001_provider_targets.rs).
  The [SEO projection](../../crates/modules/rustok-seo/src/services/meta.rs)
  similarly drops translations whose JSON cannot be decoded; whether partial
  results are acceptable must be resolved by the SEO owner. The Payment
  storefront's [refund summary](../../crates/modules/rustok-payment/storefront/src/transport/graphql_adapter.rs)
  excludes amounts that fail decimal parsing, which can understate the displayed
  sum for malformed input. This describes a source-level failure path; malformed
  GraphQL refund data was not reproduced against a running backend.
- **Remediation:** Propagate errors when a batch must be complete, or explicitly
  document and observe rejected entries when partial results are supported.

```rust
let entries = values.into_iter().map(parse_entry).collect::<Result<Vec<_>, _>>()?;
```

Detection: `rg -n 'filter_map\(.*(\.ok\(\)|Result::ok)' crates/modules`.
Doctor handles calls within a 16-line window. Matches do not establish that a
particular owner forbids partial results, and it does not follow helper functions.

## P-PAGE-AGGREGATE — Do not present a page subtotal as a full aggregate

- **Category:** Pagination and calculation correctness.
- **Logic dimensions:** Preconditions and bounds; calculation correctness.
- **Observed behavior:** The Payment storefront requests the first 50 refunds
  and computes `refunded_amount` from that page while returning the count of all
  matches. This occurs in the [GraphQL adapter](../../crates/modules/rustok-payment/storefront/src/transport/graphql_adapter.rs)
  and the [native read path](../../crates/modules/rustok-commerce/src/storefront_checkout_runtime.rs)
  with its [summary mapping](../../crates/modules/rustok-payment/storefront/src/transport/native_server_adapter/server_functions.rs).
  If an order has more than 50 matching positive refunds, the amount returned is
  a page subtotal even though `total` includes later pages. This follows from
  the code; a database containing 51 refunds was not exercised in this review.
  Both storefront summaries also add all returned statuses, while the
  [Payment owner](../../crates/modules/rustok-payment/src/services/payment.rs)
  counts only `Refunded` for `refunded_amount`. The GraphQL adapter's existing
  unit example adds a `pending` amount to a `refunded` amount, demonstrating
  this predicate drift without requiring a database.
- **Remediation:** The owning payment read contract should return an aggregate
  over the complete authorized, tenant-scoped filter, independently of page size.
  Preserve the owner's status and currency semantics and define snapshot behavior.

```text
count, refunded_amount = owner.aggregate_refunds(tenant, authorized_order, filter)
items = owner.list_refunds(tenant, authorized_order, filter, page)
```

Detection: `rg -n 'per_page: 50|refunded_amount|summarize.*refund' crates/modules/rustok-payment/storefront/src crates/modules/rustok-commerce/src`.
Doctor does not currently detect this cross-function relationship.

## Related Documents

- [RusToK Doctor](../../crates/utils/rustok-doctor/README.md) — Repository hygiene diagnostics
- [Coding Standards](./coding.md) — Rust syntax and styling rules
- [Engineering standards navigation](./patterns-vs-antipatterns.md) — Links to the owners of platform contracts
- [Continuous Code Review Protocol](../CONTINUOUS_CODE_REVIEW.md) — The audit workflow
- [Continuous Review Ledger](./continuous-review-ledger.md) — Living audit progress
- [AGENTS.md](../../AGENTS.md) — Canonical platform contract



## P-COMMAND-ADMISSION — Serialize receipt admission before snapshots

- **Category:** Idempotency and transaction concurrency.
- **Logic dimensions:** Order/concurrency, state transitions, side-effect completeness.
- **Observed defect:** Groups invitation/application writes queried receipts before
  waiting on child locks. Concurrent identical requests could both miss a receipt;
  the loser then validated changed lifecycle state instead of replaying success.
  On SQLite a read before writer reservation could also fail snapshot promotion.
- **Canonical solution:** Bound and normalize the tenant/key; acquire transaction
  admission before reads; replay the receipt; then lock the aggregate and children,
  authorize, mutate, append audit/outbox where required, and persist the receipt in
  the same transaction. PostgreSQL advisory-key hash collisions may serialize extra
  requests but must never replace exact receipt identity/hash comparison.

```rust
let transaction = database.begin().await?;
reserve_command(&transaction, tenant_id, &key).await?;
if let Some(result) = replay_receipt(&transaction, &key).await? {
    transaction.commit().await?;
    return Ok(result);
}
// Lock aggregate before children; authorize and write owner state and receipt.
transaction.commit().await?;
```

Detection: `rg -n 'begin\(\)|replay_receipt|reserve_command' crates/modules/rustok-groups/src`.
Review ordering in the actual compiled module graph; source markers do not prove
runtime admission or replay. Keep parallel same-key DB tests beside sequential replay.

## P-REPLAY-PRECONDITION — Preserve the original command revision

- **Category:** Idempotency and optimistic concurrency.
- **Logic dimensions:** State transitions and order/concurrency.
- **Observed defect:** Installer seed toggles reused a deterministic command key
  while reading the current aggregate revision again. After the first successful
  toggle the new revision changed the command fingerprint, so a retry conflicted
  with its own receipt. Blindly accepting the old receipt can also conceal a later
  opposite toggle.
- **Artifact lifecycle:** Bind the receipt to the authenticated actor, not
  just the scope and key. An activation retry rechecks the receipt after
  acquiring the serving fence and before reading mutable admission facts.
  Trace, correlation and free-text reason do not redefine the command.
- **Canonical solution:** Recover the immutable revision from the owner's exact
  receipt and verify all command identity fields; fail when historical evidence
  is absent. Handle a same-key admission racing the initial lookup. If the caller
  promises current state, check that state after replay and describe its locking
  limits instead of treating historical success as proof of present state.

```rust
let original = owner.original_toggle_revision(tenant, slug, enabled, &context).await?;
let revision = match original {
    Some(revision) => revision,
    None => owner.static_lifecycle_snapshot(tenant, slug).await?.revision,
};
// Submit with the original identity and revision; reconcile a concurrent admission.
```

Detection: `rg -n 'idempotency_key|expected_revision' crates/modules crates/utils`;
trace retries through the owning journal and test both repeated commands and a
later opposing transition.

## P-CONSUMER-GRAMMAR — Contain untrusted text with the consumer's grammar

- **Category:** Output containment and parser differentials.
- **Logic dimensions:** Preconditions and bounds, algorithmic correctness.
- **Observed defect:** Both storefronts wrapped landing CSS in `@scope (…) { … }` after
  scanning it with a hand-written approximation of CSS: a quote was "escaped" when
  the previous character was a backslash, `url(` was recognised by its neighbours,
  and Unicode whitespace was treated as CSS whitespace. A stylesheet could show the
  scanner one block structure and the browser another, so a `}` the scanner kept
  closed the wrapper and released the remaining rules onto the host page. The
  Leptos twin also returned any input starting with `@scope` unchanged, and the
  result could contain `</style` although it is emitted as `<style>` text.
- **Canonical solution:** Recognise tokens exactly where the consuming parser
  starts them (for CSS: comments, strings, escapes, names, hash/at-keyword/numeric
  tokens, `url()` tokens, `{}`/`()`/`[]` blocks). Make the output well-formed by
  construction: drop a closer that would end the wrapper, close what the input left
  open, and pass through only the function's own output. Escape for every grammar
  the result is embedded in (here CSS inside an HTML raw-text element). Upstream
  sanitization narrows the input; it does not replace containment at the boundary.

```rust
let scan = scan_blocks(&css, true); // tokenizer-accurate block structure
let mut completed = scan.text;      // stray top-level `}` already dropped
if !scan.open.is_empty() {
    completed.push('\n');           // backslash-newline is not an escape
    completed.extend(scan.open.iter().rev().map(|block| block.closer()));
}
```

Detection: `rg -n -F -e "[i - 1]" -e "starts_with(\"@scope\")" -e "inner_html" -e "dangerouslySetInnerHTML" crates apps`
lists previous-character checks, prefix-based pass-through and raw embedding
sites. A match is a place to read, not a defect: confirm which parser consumes
the text and compare the scanner with that parser's token rules.

## P-TWIN-VECTORS — Pin twin implementations with shared vectors

- **Category:** Leptos ↔ Next.js parity.
- **Logic dimensions:** Branch completeness, side-effect completeness.
- **Observed defect:** `scopeLandingCss` (Next.js) was hardened while its Rust twin
  `scope_landing_css` (Leptos) kept the original defects; each side had its own
  copy of the tests, so nothing failed. The Rust side had drifted further: the
  stylesheet was scoped to a class the host could replace, which left published
  landings unstyled in `rustok-pages-storefront`, and two of four surfaces emitted
  project CSS unscoped.
- **Canonical solution:** When the same pure function exists in Rust and
  TypeScript, keep one vector file under the owning module's `contracts/` and
  assert it from both test suites with exact expected output. Change both
  implementations in one change and add a vector for each behaviour change. Anchor
  a UI contract to something the component renders itself, never to a value the
  caller may override, and assert that every surface goes through the shared
  function.

```rust
let vectors: ParityVectors =
    serde_json::from_str(include_str!("../../contracts/landing-css-scope-parity.json"))?;
for case in vectors.cases {
    assert_eq!(scope_landing_css(&case.css, SELECTOR), wrap(SELECTOR, &case.inner));
}
```

Detection: `rg -n "byte-exact copy|Rust twin|must stay in sync" apps crates` lists
declared twins; for each, check that a shared fixture exists and that both suites
read it. Shared vectors prove agreement on the listed inputs only.

## P-RETRY-PROGRESS — A retry must make progress or reach its deadline

- **Category:** Retry loops and repeated side effects.
- **Logic dimensions:** Branch completeness, state transitions, order/concurrency.
- **Observed defect:** The draft-session token lock broke a stale lock with
  `let _ = fs::remove_file(..); continue;`. When the removal failed, the lock was
  found stale again on every pass and the `continue` skipped the deadline check: an
  unbounded busy loop on a request thread. In the Pages builder, a draft whose save
  had failed was saved again on every later intent, including ones that changed
  nothing, so a persistent failure answered each click with an error and a reload.
- **Canonical solution:** A branch that retries must either observe the state
  change that justifies the retry or fall through to the bound. Propagate the
  failure of the step the retry depends on. Key automatic retries to a change in
  the input that failed (here the document hash), and leave an explicit action as
  the way to retry unchanged input. Count a cleanup as done only when it happened.

```rust
if stale {
    remove_file_if_present(&lock_path)
        .map_err(|err| SsrDraftSessionError::Io(err.to_string()))?;
    continue; // sound only because the stale lock is gone
}
```

Detection: `rg -n -B3 "continue;" crates | rg "let _ ="` and
`rg -n "\.is_ok\(\)|let _ = .*remove|let _ = .*delete" crates` list retries and
counters that follow a discarded result. Read each loop for the path that reaches
its deadline.

## P-GRPC-DEADLINE-STATUS — Preserve retryability when Tonic cancels an expired request

- **Category:** FBA transport error translation.
- **Logic dimensions:** Branch completeness, order of operations and concurrency.
- **Observed defect:** With Taxonomy stopped, the Product storefront request
  could exhaust the caller's gRPC deadline before Product returned its typed
  dependency error. Tonic converts `TimeoutExpired` to `Cancelled`. The Product
  client handled only `DeadlineExceeded` as a timeout, so the Commerce REST
  boundary returned a nonretryable HTTP 500. The Taxonomy client already accepts
  both deadline status forms.
- **Canonical solution:** Decode the owner's structured `PortError` first. For
  bare transport statuses, classify both deadline forms as retryable timeouts.
  A timeout leaves a write's outcome unknown. Retry a command with its original
  idempotency key so the owner can replay any committed result.

```rust
Code::Cancelled | Code::DeadlineExceeded => PortErrorKind::Timeout,
```

Detection: Doctor rule `P-GRPC-DEADLINE-STATUS` flags match arms containing `Code::DeadlineExceeded =>` without `Code::Cancelled` in non-test code. `rg -n 'Code::(Cancelled|DeadlineExceeded)' crates/modules` locates
all status mappings; exercise mounted consumers with their downstream owner unavailable.

A related Product SQL cancellation regression demonstrated why the owner needs
a separate unwind/response reserve within the transport budget: an observed
PostgreSQL timeout could still race Tonic's bare cancellation. The owner now
reserves a quarter of the budget, capped at 500 ms. The targeted PostgreSQL
fixture watches an ungranted AccessShareLock on the actual Product relation
rather than a rendered COUNT prefix, because the publication-day summary now
seeks rows without COUNT. It verifies retryable typed errors, no outstanding
lock and successful recovery for both unfiltered and filtered reads over both
embedded and standalone gRPC boundaries. Do not treat an expired transport as
proof of the owner's SQL result.

[Product client](../../crates/modules/rustok-product/ports/src/grpc/client.rs),
[Taxonomy client](../../crates/modules/rustok-taxonomy/ports/src/grpc/client.rs),
[mounted Commerce regression](../../apps/server/tests/product_remote_storefront_http.rs).

## P-BOOTSTRAP-STATE-ADMISSION — Validate a bootstrap candidate before persisting it

- **Category:** Startup and durable configuration.
- **Logic dimensions:** Preconditions, side-effect completeness, order of operations.
- **Observed defect:** The API host created the initial `platform_state` row
  before comparing the module manifest with the compiled registry. Startup
  rejected the invalid composition, but the next startup loaded the same
  persisted revision and ignored the corrected manifest file.
- **Canonical solution:** Validate the candidate at the first-write boundary.
  The owner still serializes competing initializers. Existing installations
  load their active snapshot from the database.

```rust
ManifestManager::validate(&bootstrap)?;
ManifestManager::validate_with_registry(&bootstrap, &crate::modules::build_registry())?;
let bootstrap_json = Self::manifest_snapshot_json(&bootstrap)?;
let snapshot = owner.ensure_active_snapshot(&bootstrap_json, "bootstrap").await?;
```

Detection: `rg -n 'ensure_active_snapshot\(' apps/server` finds initialization
calls. Check that a rejected first start leaves no active row and can be
retried with a corrected manifest. [Host composition](../../apps/server/src/services/platform_composition.rs).

## P-UNRECOGNIZED-TO-SINK — Input a reader does not recognise never reaches the sink

- **Category:** Output containment and fail-open fallbacks.
- **Logic dimensions:** Preconditions and bounds, branch completeness.
- **Observed defect:** The Next storefront fetched a landing artifact only when the
  page body announced one of two formats that no server path produces. Every real
  page took the last branch, which wrapped the received text in a `<div>` and
  rendered it with `dangerouslySetInnerHTML`. That text was the authoring document
  from GraphQL, so published landings showed their source instead of the page, and
  markup in an authoring text field reached the browser without the publish
  sanitizer. The artifact splitter had the same shape: when it found no `<body>` it
  returned the whole input as the body.
- **Canonical solution:** A reader accepts the one format its producer writes and
  rejects everything else with a typed error; it has no branch that returns the
  input unchanged. Markup reaches an HTML sink only from the reader's success
  path. Address the trusted resource by identity (page id and locale) instead of
  deciding from the content what it might be. Pin the reader to the producer with
  a test that compares the two definitions. Where the owner can expose the trusted
  value as a typed field, prefer that to any reader: the consumer then has one
  shape to render and an explicit absent state, and nothing to recognise.

```tsx
// `landing` is the typed published content; the authoring `body` is not selected.
const landing = page?.status === "published" ? page.landing : null;
if (!landing) {
  notFound();
}
```

Detection: `rg -n "dangerouslySetInnerHTML|inner_html" apps crates` lists the sinks;
for each, follow the value back and read every branch of its reader for one that
returns or wraps the input (`rg -n "return \{ html: " apps` finds the direct form).

## P-OWNER-COPY-PRESERVATION — Preserve owner state during a partial write

**Category:** Module boundaries. **Logic dimension:** Side-effect completeness.

Product sent empty icon and color values to Taxonomy's exact category snapshot
writer during a translation sync. The writer interpreted the empty values as
clears and advanced the presentation revision.

Use the owner operation that matches the fields the caller can set. A copy
write preserves presentation and lets Taxonomy extend its own route history.
It retains historical slugs as aliases and rejects a request to reuse one
as the canonical route.

```rust
sync_module_category_copy_in_tx(txn, tenant_id, localized_snapshot).await?;
```

Inspect exact snapshot writers used by copy or translation mutations with
`rg -n 'sync_module_category_in_tx\(' crates/modules`.

## P-CHECK-FOLLOWS-SOURCE — A source-pinning check changes with the source it pins

- **Category:** Verification integrity.
- **Logic dimensions:** Preconditions and bounds, branch completeness.
- **Observed defect:** Source verifiers of Pages and Page Builder pin Rust, TypeScript
  and Markdown by text. Sources changed without them, in six ways. A cleanup removed
  the statements that read deleted documents by text and left 75 scripts that do not
  parse. A governance change deleted three plans that verifiers and contracts still
  read. A module implementation moved from `lib.rs` to `module.rs` and three checks
  kept reading the old file. A formatter rewrote quotes, so required markers stopped
  matching and forbidden ones (`trace: "on"`) could never match. A check on one
  struct read to the end of the file and failed on an unrelated type added later.
  An ordering check compared positions of helper functions in a file instead of the
  order of calls. More than half of the affected scripts ran in no workflow, so
  nothing showed the drift; the workflows that ran the rest were already red.
- **Canonical solution:** A change that moves, renames, reformats or deletes pinned
  source updates the check in the same commit, and runs it. Remove a reference by
  editing the syntax tree or by hand, never by deleting lines, and parse the result.
  Slice the source to the item the check is about (one function, one struct) and
  assert order inside the function that makes the calls. Compare data as data: split
  a table row into cells, compare strings without their quote form. After changing a
  check, break the source once and see the check fail. A check that no workflow runs
  is not evidence; wire it or delete it.

The shared FFA lint used to accept adapter files next to `transport.rs` even
though ordinary Rust child declarations resolve under `transport/`. The layout
fixtures now exercise both forms of the facade, a misplaced child, and ambiguous
entry points where both Rust module files exist.

Next Product editor fixtures missed variant journal state, and a fixture for
variant replay bound the journal to a different Product ID than the request.
Exercise the editor handler with the actual journal and matching resource
identity. After a payload change, cover admission and replay with a lost
response so schema drift surfaces before the user attempts a save.

```js
// One struct, not the rest of the file.
const start = model.indexOf("pub struct PageMetadataPatch {");
const patch = model.slice(start, model.indexOf("\n}\n", start) + 2);
```

Detection: `for f in $(git ls-files '*.mjs'); do node --check "$f" || echo "$f"; done`
lists scripts that do not parse. Running every verifier at the commit and at its
parent separates new failures from old ones. For each path string in a verifier or
contract, `test -e` finds references to deleted files.

## P-TWO-SIDED-MARKUP — A markup contract is derived from both of its sides

- **Category:** Verification integrity, cross-language contracts.
- **Logic dimensions:** Branch completeness, preconditions and bounds.
- **Observed defect:** In the default server-rendered Page Builder the editor controls
  work only when a Rust view emits a `data-fly-*` attribute and `fly-browser.js` binds
  the same one. A migration replaced the views that emitted `data-fly-block-id` and
  three action values with views that emitted `data-fly-block` and a Leptos click
  handler, which does not exist without hydration. The adapter bound nothing, the
  palette and the layer tree rendered and did nothing, and every build was green: the
  adapter tests ran against markup written in the test, and the view tests asserted
  the attributes the views happened to emit. A second control had the opposite defect:
  the view emitted an action the adapter had no case for. A list of the contract kept
  in a check would have been a third copy with the same fate.
- **Canonical solution:** Name both sides of the contract and derive it from them.
  The check reads what the consumer binds and what the producers emit, compares the
  two sets in both directions, and keeps no list of its own; a known gap is an entry
  that names the backlog record, and the entry is rejected once the gap is closed.
  Each part needs a test on each side that uses the real artifact: the producer test
  renders the real view, the consumer test loads the shipped script. A control whose
  transport the host did not provide is not rendered. State that the server renders
  from and that is not a command (a previewed viewport) travels in the route under a
  key that the view and the server resolver share as one constant.

```js
// Both directions, from the sources, with no list in the check.
for (const action of adapterActions) if (!emitted.has(action)) fail(`unbound: ${action}`);
for (const action of emitted) if (!handles(action)) fail(`unhandled: ${action}`);
```

Detection: `rg -o 'data-[a-z-]+' <script>` against `rg -o 'data-[a-z-]+' <views>`;
the difference in either direction is a candidate. For each test of the script,
check whether its markup comes from a view or was typed into the test.

## P-ADMITTED-STATE — A gate before a transition accepts the state after it

- **Category:** Verification integrity, state transitions.
- **Logic dimensions:** State transitions, branch completeness.
- **Observed defect:** A verifier required a registry node to be `pending` so that an
  admission could run. The admission ran and set the node to `verified`; the verifier
  then failed forever, and nothing separated that from a real drift. In the same
  family, one module's readiness was written in a registry, in the local plan the
  registry names as its source, and in two contracts; one commit changed the registry
  only, and the contracts went on requiring the old row "until approval". Two
  evidence runners compared the row as a string against a table that a formatter had
  padded, so they refused to run for a reason unrelated to the state.
- **Canonical solution:** A check on a value that a transition changes accepts exactly
  the value before and the value after, names which one it found, and rejects any
  third value. The transition itself still refuses to run twice. A fact stated in more
  than one place has one source; every other statement is checked against it by a
  check that runs with the others, and a change to the source updates them in the same
  commit. Compare a table row by its cells.

```js
const allowed = [admission.before_value, admission.admitted_value];
if (!allowed.includes(current)) fail(`drift: ${current} is neither ${allowed.join(" nor ")}`);
```

Detection: `rg -n '!== "pending"|=== "pending"' scripts/verify` lists checks that
know one side of a transition. For a status that appears in a registry, search the
same identifier in `contracts/` and in the owner plan and compare the values.

## P-SHADOWED-HANDLER — A handler is tested through the entry point that reaches it

- **Category:** Verification integrity, dispatch.
- **Logic dimensions:** Branch completeness, preconditions and bounds.
- **Observed defect:** Four page intents were sent in two payload shapes under one name:
  a typed envelope that addressed a page by index, and an SSR form that named it by id.
  The dispatcher had an arm for each name that read the envelope shape, and a fallback
  that handed every other name to a form resolver. The resolver had arms for the same
  four names, written for the form shape. They were never reached: the dispatcher arms
  came first. Three forms failed on a missing index, and the fourth succeeded with a
  generated id in place of the one the author typed. The resolver arms had no test
  through the dispatcher, and a first check that asked "does some arm carry this name"
  answered yes.
- **Canonical solution:** One name with two shapes needs an explicit discriminator in
  one place: a guard that names the keys that tell the shapes apart, before the arms
  that read either of them. A handler is tested by sending the bytes its producer sends
  to the public entry point, not by calling the handler. A check that follows a request
  to its handler reads the arms in source order with their guards and reports an arm
  that an earlier one always pre-empts.
  The shapes differ in how the payload is read, not in what the intent does. A step that
  follows the read (opening the page that was created) is one function both arms call.
  In the same code the envelope arm opened the created page and the form arm did not,
  for as long as each arm kept its own tail.

```rust
"create_page" if is_ssr_page_form(payload) => {
    let effects = dispatch_ssr_form(controller, intent, payload)?;
    open_created_page(controller, effects)?
}
"activate_page" | "remove_page" | "rename_page" | "patch_page_metadata"
    if is_ssr_page_form(payload) => dispatch_ssr_form(controller, intent, payload)?,
```

Detection: list the string arms of the dispatcher and of every resolver it falls back
to; a name in both is a candidate. For each, send the payload of every producer through
the entry point.

## P-ATTRIBUTE-REACH — A reused attribute is checked against everything that already reads it

- **Category:** Markup contracts, verification integrity.
- **Logic dimensions:** Preconditions and bounds, parity across surfaces.
- **Observed defect:** `data-fly-component-id` marked the nodes of the canvas preview. A
  later change put the same attribute on the rows of the layer tree, so that the browser
  adapter could select a component from a row. The canvas preview also wrote a global
  style rule for the selected component, `[data-fly-component-id="<id>"] { outline … }`,
  with no canvas scope: it was correct while only canvas nodes carried the attribute. In
  the workspace, which renders both in one document, the row of the selected component
  took the canvas outline, `position: relative` and `z-index`. The change that added the
  attribute was reviewed against the consumer it was written for and against no other.
- **Canonical solution:** An attribute is a public name. Before an element gains an
  attribute that already exists, list every reader of that attribute in the same document
  — style rules, `querySelector`, `closest`, observers — and decide for each whether the
  new element belongs to it. A style rule or a query that means "inside this surface"
  says so with the scope of the surface.

```rust
format!(".fly-canvas--interactive [data-fly-component-id=\"{id}\"] {{ outline: … }}")
```

Detection: search for the attribute name in selectors and queries, not only in the views
that emit it. `scripts/verify/verify-fly-ssr-control-contract.mjs` (part 7) fails on a
canvas style rule keyed on a contract attribute without a class scope.

## P-HOST-DELIVERY — A capability is verified in the configuration that the host builds

- **Category:** Build configuration, verification integrity.
- **Logic dimensions:** Parity across surfaces, preconditions and bounds.
- **Observed defect:** `rustok-page-builder-admin` declares `default = ["ssr", "browser-js"]`,
  and its tests ran with the default features. Both of its consumers depend on it with
  `default-features = false` and enabled `ssr` alone, so the admin binary rendered
  `<span data-fly-browser-adapter="disabled">` where the tested build rendered the adapter.
  The adapter script also took a `script_nonce` property that no caller passed, and the
  canvas `srcdoc` document had no nonce at all, while the host answers with a
  `script-src … 'nonce-<n>'` policy that drops an inline element without it. The browser
  tests served their pages without a policy. Every check was green; no control worked in
  the host.
- **Canonical solution:** A capability has three conditions outside its own crate: the
  features that the host enables, the inputs that the host passes, and the policy under
  which the host serves it. Each is stated at the consumer and checked there. A default
  feature is not a guarantee for a consumer that turns defaults off; an optional input
  with no caller is an unconnected capability.

```toml
ssr = [
  "rustok-page-builder-admin/ssr",
  "rustok-page-builder-admin/browser-js",
]
```

Detection: for a crate with default features, list the consumers that set
`default-features = false` and compare the features they name with the features the tests
use. For an optional property or context value, search for a writer. `scripts/verify/
verify-fly-ssr-first.mjs` fails on a manifest feature that enables the editor's `ssr`
without `browser-js` and on a missing nonce hand-off.

The server's embedded admin shell also requests the RichText adapter from a
root-relative `/richtext/frame/...` path. Mounting the content-owned router only
through the storefront left admin-only host profiles with a 404. The server now
enables `richtext-assets` through `embed-admin` and mounts the owner router in
admin-only composition; the storefront continues to provide it exactly once
when that surface is present. The regression exercises both the frame document
and stable adapter path through the admin-only composition helper.

## P-ADMIN-MOUNT — Preserve the host mount in rendered module links

**Category:** Leptos navigation. **Logic dimension:** Side-effect completeness.

Workflow and Automation rendered logical module paths directly in anchors.
A root-mounted test host accepted them. Under `/admin`, opening a journal
or editor sent the browser to `/modules/…` and returned 404.

Keep view models mount-independent. Resolve the path once in the render
context with `leptos_ui_routing::mounted_href`. The router already resolves
logical paths for programmatic navigation with default options.

```rust
let href = mounted_href(&item.detail_href);
view! { <A href=href>{item.name}</A> }
```

Find candidates with `rg '<A href=' crates/modules/*/admin/src`. Follow
the link and return to the list under the embedded mount after login.

## P-RUNTIME-PORT-PROPAGATION — Pass the selected port to nested services

**Category:** Runtime composition. **Logic dimension:** Branch completeness.

Blog's primary transports selected the host's Taxonomy port. Widget previews,
draft previews and RSS constructed services with the standalone default, so the
same post could lose Taxonomy data on those paths.

Pass the selected port whenever a transport or an owner service constructs
another service that reads or mutates owner data:

```rust
let posts = PostService::new(db, event_bus).with_taxonomy_port(taxonomy_port);
```

Trace the constructors from each entry point with
`rg -n 'PostService::new\(|with_taxonomy_port\(' crates/modules/rustok-blog`.

Commerce GraphQL cart addition needs the same selected Product runtime for the
direct catalog read and the Pricing adapter's catalog reads. Select it once,
clone its read port, and pass the runtime into the Pricing adapter.

The Blog/Forum conversion bridge took a separate path to Taxonomy and then
called a Blog relation writer without its port. Promotion could create Blog
tags without the caller's permission, and the usage projection lost its
canonical tag key or retained unused global tags. Both conversion directions
now use the Blog port and owner commands. Exercise a promotion with and
without the creation grant, then verify tag usage after demotion.

## P-ORPHAN-SPAWN — Supervise background tasks and retain JoinHandles

- **Category:** Concurrency, task supervision, and lifecycle shutdown.
- **Logic dimensions:** Side-effect completeness, order/concurrency, branch completeness.
- **Observed behavior:** Discarding a `JoinHandle` detaches the task and removes the caller's opportunity to observe its result through the handle. Detached work can outlive the owner or stop mid-operation during runtime shutdown. This appeared in workflow task dispatch and HTTP request handlers. The [workflow cron scheduler](../../crates/modules/rustok-workflow/src/services/cron_scheduler.rs) now returns the scheduler handle and owns dispatch tasks in a `JoinSet`.
- **Remediation:** Give the task an owner that can observe completion and coordinate shutdown. Use a retained `JoinHandle` or `tokio::task::JoinSet` when the owner must observe task errors. A task tracker can wait for completion, and a cancellation token can signal cooperative shutdown.

```rust
// Vulnerable: unmanaged fire-and-forget task
tokio::spawn(async move {
    engine.execute(workflow_id, tenant_id, None, steps, ctx).await;
});

// Remediation: retain handle in supervisor or track via JoinSet
let handle = tokio::spawn(async move {
    if let Err(e) = engine.execute(workflow_id, tenant_id, None, steps, ctx).await {
        error!(%workflow_id, error = %e, "workflow execution failed");
    }
});
self.tasks.lock().await.push(handle);
```

Detection: `cargo xtask doctor hygiene --crate <crate>` or
`rg -n '^\s*(let\s+_\s*=\s*)?(tokio::)?spawn\(' crates/ apps/`.
Doctor detects unassigned `spawn(...)` statements that terminate with a semicolon, while exempting test suites, tail expressions returning `JoinHandle`, and bound variables.

## P-BROADCAST-OUTBOX-ADMISSION — Bound and lifecycle-order in-memory outbox bridges

- **Category:** Event delivery, backpressure, and lifecycle shutdown.
- **Logic dimensions:** Side-effect completeness, order/concurrency, capacity bounds, failure semantics.
- **Observed behavior:** A Tokio broadcast sender can return success while a slow receiver has already fallen behind and old messages are overwritten. If configurable backpressure is disabled, retrying one outbox write can block the forwarder long enough for that loss to occur. Subscribing only inside a spawned task also leaves a first-publish window with no receiver. Finally, stopping the forwarder concurrently with producers creates a check-empty/late-publish race during shutdown.
- **Remediation:** Subscribe synchronously before returning the publisher; always enforce a hard admission limit no greater than broadcast capacity even when configurable early thresholds are disabled; give the forwarder a dedicated stop signal and drain it only after producers have stopped and joined. Keep the original envelope through retries. A process-local bridge is still not crash-durable before its first outbox insert; business mutations requiring atomic event durability must use the transactional outbox.
- **Evidence:** [Server event bus](../../apps/server/src/services/event_bus.rs), [server lifecycle](../../apps/server/src/services/app_lifecycle.rs), [event transport contract](../../apps/server/docs/event-transport.md). Regression coverage is authored but uncompiled/unrun in this task.

## P-UNSAFE-VEC-SETLEN — Validate capacity and bounds before mutating vector length

- **Category:** Memory safety and `unsafe` invariant preservation.
- **Logic dimensions:** Preconditions and bounds, algorithmic correctness.
- **Observed behavior:** In low-level buffer manipulation or C-style FFI wrappers, code allocates a vector via `Vec::with_capacity(capacity)` and subsequently updates its length using `unsafe { vec.set_len(written) }`. If the foreign function or decoder returns an error, fails to fully populate elements in `0..written`, or if `written > capacity`, uninitialized memory is exposed to safe Rust, producing Undefined Behavior (UB) and potential segfaults under edge cases.
- **Remediation:** Avoid `set_len` in safe application crates (`#![forbid(unsafe_code)]`). Where raw buffer interaction is required, initialize the buffer before passing (e.g. `vec![0u8; capacity]` or `Vec::resize`), or assert `written <= vec.capacity()` and verify that the write operation completed successfully before invoking `unsafe { vec.set_len(written) }`.

```rust
// Vulnerable: uninitialized memory exposed on partial write or overflow
let mut out = Vec::with_capacity(estimated_size);
let written = unsafe { decompress(input.as_ptr(), input.len(), out.as_mut_ptr(), out.capacity()) };
unsafe { out.set_len(written); }

// Remediation: initialize memory safely or strictly validate bounds
let mut out = vec![0u8; estimated_size];
let written = decompress_safe(&input, &mut out)?;
out.truncate(written);
```

Detection: `cargo xtask doctor hygiene` or
`rg -n '\.set_len\(' crates/ apps/`.
Doctor flags direct invocations of `.set_len(...)` in non-test source files.

## P-CLIENT-PER-REQUEST — Reuse HTTP clients and sockets across requests

- **Category:** Resource management and network efficiency.
- **Logic dimensions:** Preconditions and bounds, order/concurrency, side-effect completeness.
- **Observed behavior:** Instantiating `reqwest::Client::new()` or binding `UdpSocket::bind("0.0.0.0:0")` on every individual request in an `async fn` or within a loop creates a new connection pool, TLS context, and file descriptor per request. Under load, this rapidly exhausts available file descriptors (FD leak / `EMFILE`), causes socket port exhaustion (`TIME_WAIT`), and completely disables HTTP keep-alive connection reuse. Observed in admin REST adapters ([rest_adapter.rs](../../crates/modules/rustok-channel/admin/src/transport/rest_adapter.rs)) and AI-generated probe handlers.
- **Remediation:** Instantiate network clients and sockets once as long-lived instances. Store the client in a service struct, dependency injection context, or module state, or initialize statically via `std::sync::LazyLock<reqwest::Client>`. Reuse the shared client across all request dispatches.

```rust
// Vulnerable: new client and connection pool created on every request
pub async fn send_notification(url: &str, body: &Payload) -> Result<()> {
    let client = reqwest::Client::new();
    client.post(url).json(body).send().await?;
    Ok(())
}

// Remediation: reuse long-lived client from service struct or LazyLock
pub struct NotificationService {
    client: reqwest::Client,
}

impl NotificationService {
    pub fn new() -> Self {
        Self { client: reqwest::Client::new() }
    }

    pub async fn send_notification(&self, url: &str, body: &Payload) -> Result<()> {
        self.client.post(url).json(body).send().await?;
        Ok(())
    }
}
```

Detection: `cargo xtask doctor hygiene --crate <crate>` or
`rg -n '(Client::new|ClientBuilder::new|UdpSocket::bind)' crates/ apps/`.
Doctor flags client instantiation and socket binding inside async functions and loop blocks.

## P-TLS-DANGER-BYPASS — Enforce strict TLS certificate and signature verification

- **Category:** Security and cryptographic verification.
- **Logic dimensions:** Preconditions and bounds, branch completeness.
- **Observed behavior:** To bypass TLS handshake errors or self-signed certificate warnings during rapid development, AI models frequently generate "solutions" that disable TLS verification completely — e.g. calling `.danger_accept_invalid_certs(true)`, `.danger_accept_invalid_hostnames(true)`, or implementing custom `ServerCertVerifier` / `HandshakeSignatureValid` traits that return `Ok(ServerCertVerified::assertion())`. This completely neutralizes Man-In-The-Middle (MITM) protection, allowing any attacker on the network to intercept or forge authenticated traffic.
- **Remediation:** Never bypass certificate verification or signature checks in production builds. In development environments where custom root certificates are needed, add the certificate authority to the client's trusted root store via `.add_root_certificate(cert)` instead of disabling security checks globally.

```rust
// Critical vulnerability: all TLS signatures blindly asserted valid
fn verify_tls13_signature(&self, ...) -> Result<HandshakeSignatureValid, rustls::Error> {
    Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
}

// Remediation: rely on standard verifier or explicitly configure trusted root store
let cert = reqwest::Certificate::from_pem(&pem_bytes)?;
let client = reqwest::Client::builder()
    .add_root_certificate(cert)
    .build()?;
```

Detection: `cargo xtask doctor hygiene` or
`rg -n 'danger_accept_invalid|HandshakeSignatureValid::assertion|ServerCertVerified::assertion' crates/ apps/`.
Doctor flags any occurrence of danger-mode certificate acceptance or assertion mocks with Critical severity.

## P-TLS-PROVIDER-FEATURE-UNIFICATION — Select the worker TLS provider before startup

- **Category:** Service startup and transport configuration.
- **Logic dimensions:** Preconditions and branch completeness.
- **Observed defect:** The native worker mTLS listener panicked before a
  handshake when Cargo enabled both Ring and AWS-LC. Tonic's server relies
  on Rustls process-wide provider selection, which cannot infer a choice
  from those features together.
- **Remediation:** Select a supported provider in the shared listener before
  constructing the TLS server, only if the process has not already selected
  one. Do not change trust roots or certificate verification.

Detect mixed features with
`cargo tree -e features -i rustls -p rustok-artifact-node-controller`;
verify the configured listener with a real mTLS handshake.

## P-UNBOUNDED-ALLOC-OOM — Validate length before allocating buffers

- **Category:** Memory bounds and DoS prevention.
- **Logic dimensions:** Preconditions and bounds, calculation correctness.
- **Observed behavior:** Network protocols and binary RPC decoders read a length prefix from incoming packet headers (e.g. `u32::from_be_bytes(len_buf) as usize`) and immediately allocate a buffer using `vec![0u8; len]` or `Vec::with_capacity(len)` without validating `len` against an upper limit. An untrusted remote peer can send a header claiming a 4 GB length, causing the node to immediately abort with an Out-Of-Memory (OOM) panic or crash under memory pressure. The same boundary defect appears in string-based browser message bridges when an unbounded `postMessage` payload is passed directly to `serde_json::from_str`: parser allocations and CPU are then controlled by the sender before domain validation can reject the decoded message.
- **Remediation:** Enforce a hard protocol limit (e.g. `MAX_FRAME_SIZE` or `MAX_PAYLOAD_BYTES`) on the parsed length *before* allocating memory. Validate `len <= MAX_ALLOWED_LEN` and return a typed protocol error if the declared length exceeds the limit. For string-based JSON bridges, validate the UTF-8 byte length (`payload.len()`) against a shared message ceiling before deserialization, and apply the same ceiling to outbound serialization before `postMessage`.

```rust
// Vulnerable: remote attacker triggers OOM by declaring 4GB length
let len = u32::from_be_bytes(len_buf) as usize;
let mut response_bytes = vec![0u8; len];

// Remediation: validate against explicit upper bound before allocation
let len = u32::from_be_bytes(len_buf) as usize;
if len > MAX_PAYLOAD_BYTES {
    return Err(ProtocolError::PayloadTooLarge { len, max: MAX_PAYLOAD_BYTES });
}
let mut response_bytes = vec![0u8; len];
```

String-based browser bridge:

```rust
if payload.len() > MAX_IFRAME_MESSAGE_BYTES {
    return Err(BridgeError::PayloadTooLarge);
}
let message: BridgeMessage = serde_json::from_str(payload)?;
```

The exact [core SIEM audit processor](../../crates/libs/rustok-core/src/security/audit.rs)
also allocates a typed event vector from `SiemWebhookConfig::batch_size`.
The configuration field is an unrestricted `usize`; `.max(1)` is a
minimum, not an allocation ceiling. An excessively large configured
value may fail during initial vector allocation, before any audit event.
Doctor recognizes the direct Webhook match and adjacent typed allocation
in `SecurityAudit::run`; arbitrary configuration/allocator flows are
not inferred. Use an explicit owner maximum for capacity and batch
accumulation, with predictable rejection or bounded normalization.
SIEM is optional; the candidate is not a claim about active deployments.

Detection: `cargo xtask doctor hygiene`, `rg -n 'from_(be|le)_bytes' crates/ apps/`, or
`rg -n 'serde_json::from_str|postMessage|onmessage' crates/ apps/`.
Review every externally supplied string for a byte bound before JSON parsing; the search is
a candidate finder, not proof that a guard is absent. Doctor flags buffer allocations
(`vec![...; len]` or `Vec::with_capacity(len)`) following `from_be_bytes` / `from_le_bytes`
without an intervening bound check or guard function.

## P-CANONICAL-DIGEST — Delimit variable-length fields in cryptographic digests

- **Category:** Cryptographic integrity and signature malleability.
- **Logic dimensions:** Preconditions and bounds, calculation correctness.
- **Observed behavior:** When computing cryptographic digests, HMACs, or digital signatures over structured data composed of multiple variable-length elements (such as domain strings, addresses, or payload slices), code simply appends raw bytes sequentially: `hasher.update(field_a); hasher.update(field_b);`. Because there are no length prefixes or field delimiters, different inputs can produce identical byte streams (e.g. `["192.168.1.1", ":8080"]` and `["192.168.1.1:", "8080"]` both produce `"192.168.1.1:8080"`). This creates a signature malleability vulnerability.
- **Remediation:** Use canonical serialization for cryptographic commitments. Prefix every variable-length field with its byte length (e.g. encoded as a fixed-width `u32` or LEB128/varint) before writing to the hasher, or use a length-delimited structured encoding like canonical CBOR / protobuf:

```rust
// Vulnerable: ambiguous boundary permits collision/malleability
for addr in &addrs {
    hasher.update(addr.as_bytes());
}

// Remediation: prefix each element with its byte length
for addr in &addrs {
    let bytes = addr.as_bytes();
    hasher.update(&(bytes.len() as u32).to_be_bytes());
    hasher.update(bytes);
}
```

Detection: Review signature generation and hash commitment implementations in security and identity boundaries.

## P-PTR-ARG — Use borrowed slices rather than references to owned containers

- **Category:** API design and allocation minimization.
- **Logic dimensions:** Preconditions and bounds, algorithmic efficiency.
- **Observed behavior:** Function signatures accepting `&String`, `&Vec<T>`, or `&PathBuf` (or nested in `Option<&String>`, `Option<&Vec<T>>`, `Option<&PathBuf>`, or `&[&String]`) force callers to construct, allocate, or borrow specifically owned containers, even when a borrowed slice `&str`, `&[T]`, or `&Path` would suffice. For example, `fn validate(name: &String)` rejects a string literal `"admin"` without an explicit `String::from("admin")` allocation. Observed in fulfillment administration ([core.rs](../../crates/modules/rustok-fulfillment/admin/src/core.rs)) and flex standalone schemas ([standalone.rs](../../crates/modules/flex/src/standalone.rs)).
- **Remediation:** Replace references to owned types with their standard borrowed slice counterparts: `&str` instead of `&String`, `&[T]` instead of `&Vec<T>`, and `&Path` instead of `&PathBuf`. For in-place mutation buffers (e.g. `&mut String` or `&mut Vec<T>`), retain the mutable reference.

```rust
// Vulnerable to redundant allocations and inflexible caller requirements
pub fn format_allowed_profiles(locale: Option<&str>, profiles: Option<&Vec<String>>) -> String {
    // ...
}

// Idiomatic and zero-cost: accepts &[String], &Vec<String>, array slices, and literals
pub fn format_allowed_profiles(locale: Option<&str>, profiles: Option<&[String]>) -> String {
    // ...
}
```

Detection: `cargo xtask doctor hygiene --crate <crate>` or
`rg -n 'fn \w+\([^)]*:\s*(Option<)?&(String|Vec<|PathBuf)' crates/ apps/`.
Doctor flags immutable references to `String`, `Vec`, or `PathBuf` in non-test function signatures.

## P-BLOCKING-IO-IN-ASYNC — Disallow synchronous filesystem I/O in async functions

- **Category:** Async concurrency and worker thread starvation.
- **Logic dimensions:** Order and concurrency, side-effect completeness.
- **Observed behavior:** Calling synchronous filesystem operations (`std::fs::read`, `std::fs::write`, `std::fs::File::open`, `std::fs::remove_file`) directly within an `async fn` blocks the executing Tokio worker thread for the entire duration of the OS syscall. Under concurrent load, multiple blocking I/O calls deplete the async executor thread pool, causing severe request latency, timer drifts, and thread starvation.
- **Remediation:** In asynchronous contexts, use non-blocking equivalents from `tokio::fs` or offload heavy/blocking file operations to the dedicated blocking pool via `tokio::task::spawn_blocking`:

```rust
// Blocking: starves executor worker thread
async fn load_template(path: &Path) -> Result<String, Error> {
    let content = std::fs::read_to_string(path)?;
    Ok(content)
}

// Non-blocking remediation via tokio::fs
async fn load_template(path: &Path) -> Result<String, Error> {
    let content = tokio::fs::read_to_string(path).await?;
    Ok(content)
}
```

Detection: `cargo xtask doctor hygiene --crate <crate>`.
Doctor flags supported direct calls to `std::fs::` inside async bodies. A separate bounded root-scope review also recognizes direct calls through explicit root std::fs module imports (including renamed/grouped self imports); local item/import shadows, root glob or std shadows, generic shadows, deferred closures/async blocks, conditional roots and explicitly annotated runtime entrypoints are excluded. It also reviews one direct unqualified call from a root-file async function/method to a private synchronous root-file helper containing a supported qualified or explicitly root-imported standard filesystem operation. The bounded syntax check excludes potential local shadows, conditional statements, nested items, deferred bodies and transitive calls; it does not resolve an arbitrary call graph or infer runtime latency.

## P-STALE-ALLOW-LINT — Require a scope and reason for code-completeness exceptions

- **Category** — Code completeness and refactoring.
- **Logic dimensions** — Branch completeness and state transitions.
- Bare suppressions for `dead_code`, `unused_imports`, `unused_mut`,
  `unused_variables`, and `deprecated` can hide abandoned code and unfinished
  migrations. A file-wide deprecation exception also covers unrelated future
  uses. RusToK has used these in SEO bulk processing and Brand integration tests.
- Remove abandoned code, complete the migration, or scope a necessary
  expectation to the specific item with a reason.

```rust
#[expect(deprecated, reason = "Required by the old API during the documented migration")]
fn read_compat_catalog() { /* call the legacy API */ }
```

Doctor parses the attribute in production and test files, including inside
`cfg_attr`. It reports broad dead-code and unused suppressions as `P-DEAD-TWIN`
and other findings in this family as `P-STALE-ALLOW-LINT`.

## P-LINT-SUPPRESSION — Review broad and unexplained lint exceptions

- **Category** — Verification and maintainability.
- **Logic dimensions** — Branch completeness and failure visibility.
- A whole-test-file `#![allow(clippy::print_stderr)]` in Index covered every
  future stderr call. The same scope appears in
  [Forum tests](../../apps/server/tests/forum_versioned_invalidation_multi_process_serialization.rs).
  [Pricing admin](../../crates/modules/rustok-pricing/admin/src/transport/native_server_adapter/mod.rs)
  shows module-wide exemptions for unused imports and argument count.
  Feature-gated suppressions also occur in
  [Product admin](../../crates/modules/rustok-product/admin/src/transport/admin_catalog_graphql.rs).
- Repair the underlying issue. When a diagnostic is expected on one item, name
  that lint with `#[expect(..., reason = "...")]` on the smallest affected item.
  Rust can then report a stale expectation after the underlying condition disappears.
  Use a narrowly scoped `allow` with a reason when the documented exception can
  be valid in configurations where the lint does not fire.

```rust
#[expect(clippy::print_stdout, reason = "The evidence collector reads this stdout record")]
fn emit_evidence(version: &str) {
    println!("version={version}");
}
```

Doctor reports `allow` and `expect` on files, modules, impls, and traits,
specific exceptions without a nonempty string reason, and exceptions for
`warnings`, `unused`, Clippy groups, or `unfulfilled_lint_expectations` at
any scope. The AST pass checks nested `cfg_attr` without evaluating features or
expanding macros. It reports review candidates, including CLI and test code.
Run `cargo xtask doctor hygiene --changed` or use `rg -n 'allow\(|expect\(' crates apps xtask`
for an initial inventory.

## P-LOG-RAW-PRINT — Prohibit direct stdout/stderr prints in production runtime code

- **Category:** Observability and structured logging hygiene.
- **Logic dimensions:** Side-effect completeness, order and concurrency.
- **Observed behavior:** Invocations of `println!`, `eprintln!`, or `dbg!` in library crates, domain services, or controllers bypass the unified platform tracing infrastructure (`tracing`). Raw standard I/O prints lack structured fields (such as `tenant_id`, `trace_id`, `span_id`), cannot be dynamically filtered by log levels (`RUST_LOG`), and can contend on standard I/O mutexes under heavy request concurrency.
- **Remediation:** Replace ad-hoc prints with structured `tracing` macros (`tracing::info!`, `tracing::warn!`, `tracing::error!`, or `tracing::debug!`). CLI binaries (`main.rs`, `cli.rs`, `xtask`), build scripts (`build.rs`), examples, and test files are exempted.

```rust
// Forbidden in services and libraries
println!("User {} logged in", user_id);

// Canonical structured logging
tracing::info!(%user_id, %tenant_id, "User authenticated successfully");
```

Detection: `cargo xtask doctor hygiene --crate <crate>` or
`rg -n '\b(println|eprintln|dbg)!\s*\(' crates/ apps/`.
Doctor flags raw print macros in production code outside test, CLI, and build
contexts, including invocations with parentheses, braces, or brackets.

## P-TEST-SKIP-AS-PASS — Report missing integration test prerequisites

- **Category:** Verification and runtime evidence.
- **Logic dimensions:** Preconditions and branch completeness.
- **Observed behavior:** PostgreSQL tests in Index returned `Ok(())` before running any
  scenario when the database URL was missing or invalid. The normal test summary
  counted them as passed. The same pattern appears in Distribution's
  [channel convergence harness](../../crates/modules/rustok-distribution/tests/product_channel_convergence_postgres.rs).
- **Remediation:** Mark tests that require external services as ignored by default.
  Configure the service and enable the tests in the dedicated CI job or evidence
  runner. Return a configuration error when an explicitly enabled test cannot run.

```rust
#[tokio::test]
#[ignore = "requires a PostgreSQL test database"]
async fn verifies_storage_contract() -> TestResult<()> {
    let database_url = postgres::database_url()?;
    run_scenario(&database_url).await
}
```

Run the target with `cargo test -p <crate> --test <target> -- --include-ignored`.
Find candidates with `rg -n -A 6 'let Some\(database_url\) = ' crates/modules -g '*postgres*.rs'`
and inspect early returns for a successful result.
See the [Index harness](../../crates/modules/rustok-index/tests/drift_finding_locale_scope_postgres_test.rs)
and [CI step](../../.github/workflows/index-contract-ci.yml).

Doctor reports a candidate when a test-context `if` or `let ... else` branch
prints or logs an explicit skip and then returns `Ok(())`, `Ok(None)`, or unit
through a bare `return`. For `Ok(None)`, inspect callers to see whether the
test returns success. The heuristic finding includes the log location and the
return expression. To verify it, run the affected test without its external
dependency and inspect its runner status with `--show-output`.

## P-CLDR-PARENT-SCRIPT-KEY — Preserve script-specific parent lookup keys

- **Category** — Locale resolution.
- **Logic dimensions** — Identity and branch completeness.
- ICU data-locale normalization removed a likely script
  before catalog parent lookup. The `zh-Hant-MO` catalog request lost its
  explicit `zh-Hant-HK` parent and reached the generic script catalog first.
- Look up the explicit or inferred script key in the compiled
  CLDR parent map first. Allow the scriptless key only for the region's likely
  script. Follow regional parents in the same language and script and stop on
  repeated regions.

```rust
let mut key = locale.clone();
key.script = locale.script.or(likely_script);
let explicit_parent = lookup(&key);
```

Find data-locale fallback consumers with `rg -n 'LocaleFallbacker|fallback_for\(' crates/ui`.
See the [catalog resolver](../../crates/ui/rustok-ui-i18n/src/locale.rs)
and [regional fallback regression](../../crates/ui/rustok-ui-i18n/tests/structured_locale_fallback_tests.rs).

## P-LOSSY-JSON-NUMBER — Preserve numeric identity at validation and UI boundaries

- **Category:** Numeric precision and transport integrity.
- **Logic dimensions:** Preconditions and bounds; calculation correctness.
- **Observed behavior:** Static module settings converted JSON integers to `f64`
  before checking bounds, and Next Admin parsed and reserialized the same
  documents with JavaScript `Number`. A valid integer above 2^53 can round to a
  different integer, bypass a limit, or be silently changed by an unrelated edit.
  The Settings baseline also reproduced rounding during JSON admission.
  `serde_json::Value` parsed `-9223372036854775809` as a float representing
  `i64::MIN`, after which the integer schema accepted it. Preserve and check
  the original number token before width validation. Reconcile any stored
  float-form integers and the original receipt identity before cutover.
  Distribution also converted TOML to JSON before admitting Settings schemas.
  TOML `nan` and infinite bounds became JSON null and were read as absent
  bounds. The generic JSON value visitor also replaced non-finite numbers
  inside TOML defaults with null.
- **Remediation:** Preserve the owner's numeric domain throughout the write path.
  Compare integer values without casting them to floating point; if a bound is
  represented as a finite float, compare against its mathematical ceiling or
  floor in a wide integer domain. This does not make the float bound itself an
  exact representation of every integer. For browser JSON editing, use a
  lossless parser/serializer, including every structured-field editor that
  rewrites the document. Use an exact bound type when the contract requires it.
  Deserialize schema bounds directly from the source format so the owner can
  check finiteness. When reading defaults and options into JSON values, reject
  non-finite input at every depth before constructing a JSON number.
  Use the shared parser for raw module settings, including the expected CAS
  snapshot and nested UI fields. Keep the owner's decoded number identity for
  persisted values and exact replay.

```rust
// An integer upper bound check against an already represented finite f64.
let exceeds = integer_value > max_bound.floor() as i128;
// At document ingress, before schema validation and receipt admission.
let settings = rustok_settings::parse_settings_json(raw)?;
```

```ts
const updated = formatSettingsJson(originalDocument, true);
const edited = mergeSettingsJson(updated, changes);
```

The helpers above refer to the module settings editor's lossless JSON boundary;
other owners must use the corresponding parser and object validation for their
own document contract.

Detection: `rg -n 'as_f64\(\)|JSON\.parse\(|JSON\.stringify\(' crates/libs/rustok-settings/src/lib.rs apps/next-admin/src/features/modules/components`;
inspect numeric values and whether the parsed document is ever written back.
For manifest admission, run `rg -n 'serde_json::to_value|try_into' crates/modules/rustok-distribution/src/static_settings.rs`
and check that decoding preserves TOML numbers until schema validation.

## P-THISERROR-SOURCE-FIELD-COLLISION — Avoid String fields named source in thiserror types

- **Category:** Domain error typing and macro attribute collision.
- **Logic dimensions:** Branch completeness, anti-swallowing.
- **Observed behavior:** In a struct or enum derived with `#[derive(thiserror::Error)]`, declaring a field named `source: String` (or `&str` / `Box<str>`) without another explicit source causes `thiserror`'s derive macro to infer `source` as an error cause (`std::error::Error::source`). Because `String` does not implement `std::error::Error`, the compiler rejects the derived code with `error[E0599]: the method as_dyn_error exists for reference &String, but its trait bounds were not satisfied`.
- **Remediation:** Name the payload field `message`, `details`, or `cause`, or use `r#source` with thiserror 2 to opt out of name-based inference without changing the public field name. Do not use `#[source(false)]`; thiserror 2.0.18 requires a path-only source attribute. Preserve real typed causes and serialization contracts.

```rust
// Forbidden: collisions between field name and thiserror source inference
#[derive(Debug, thiserror::Error)]
pub enum FieldDefinitionError {
    #[error("unknown field type: {source}")]
    UnknownFieldType { source: String },
}

// Canonical remediation: use a descriptive field name or thiserror 2 raw identifier
#[derive(Debug, thiserror::Error)]
pub enum FieldDefinitionError {
    #[error("unknown field type: {message}")]
    UnknownFieldType { message: String },
}
```

Detection: `cargo xtask doctor hygiene --crate <crate>`.
Doctor uses AST evidence for string-shaped fields selected as the cause by an explicit `#[source]`/`#[from]` or the implicit `source` name. Explicit fields take precedence within each variant; `r#source` opts out of implicit selection in thiserror 2. Conditional field sets and unresolved types remain owner/compiler review topics.


## Distributed event delivery, leases, and backpressure

### Preserve source identity when one aggregate produces several effects

Messenger events for one conversation used the same notification inbox key.
Each message represents a separate effect, even when notifications group
them under one conversation target. Build the per-message key from the
conversation and message ID. Supply the previous key only for matching an
already persisted record of the same message.

```rust,ignore
let source = source_event_ref(
    tenant_id,
    messenger_message_source_id(conversation_id, message_id),
    MESSENGER_SOURCE,
    MESSENGER_MESSAGE_DISPATCHED,
    message_id,
)?
.with_previous_id(conversation_id)?;
```

Admission matches tenant, source, type, and revision before reusing a previous
inbox. The next message gets a new inbox. Retry a delivered envelope under the
same transport UUID and require the existing receipt to identify the same message.

### Branch on the table before reading table-specific trigger fields

The Notifications PostgreSQL guard serves two tables with different row types.
Evaluate the table name as a PL/pgSQL control-flow statement so PostgreSQL
only prepares expressions that refer to fields present in that table.

```sql
CASE TG_TABLE_NAME
    WHEN 'notifications' THEN
        IF NEW.actor_id IS NOT NULL AND NOT EXISTS (
            SELECT 1 FROM users
            WHERE users.id = NEW.actor_id AND users.tenant_id = NEW.tenant_id
        ) THEN
            RAISE EXCEPTION 'notification actor tenant mismatch' USING ERRCODE = '23514';
        END IF;
    -- Other table branches use their own columns.
END CASE;
```

Exercise successful writes on both tables and reject attempts to link rows
across tenants.

### Lease ownership must be unique across replicas

A process-local counter is not a distributed lease identity. If two replicas
both claim work as `worker-1`, an expired lease can be reclaimed by the second
replica while the stale first worker still presents the same owner string. The
stale worker can then pass an owner-equality check and commit work under the
new lease.

**Invariant:** every lease owner token is unique across concurrent replicas and
worker restarts. Use a per-instance UUID or a storage-issued fencing token;
keep any local counter only for diagnostics. Validate the token against the
storage column's actual length.

**Regression check:** create two workers with the same local instance number
and assert that their lease owner tokens differ. Also verify the serialized
token fits the owner column.

### Backpressure reservation must be atomic and match the real queue

A load-then-increment sequence is a check-then-act race: concurrent producers
can all observe capacity below the critical threshold and collectively exceed
it. With a bounded broadcast ring, a controller configured larger than the
ring can also accept messages that Tokio has already overwritten for a slow
receiver.

**Invariant:** reserve queue capacity with a compare-and-swap loop, and never
configure the logical queue depth above the underlying channel capacity.
Every successful reservation must be released exactly once after processing,
on send failure, for lagged messages, and when a receiver is dropped or
cancelled.

**Regression check:** race concurrent acquisitions against a known critical
depth and assert the accepted count never exceeds it. Exercise send failure,
normal completion, lag, cancellation, and receiver teardown to ensure the
depth returns to zero.

### Durable forwarders must retry the same identity

Consuming an in-memory event and logging a failed database write is data loss.
Retrying a write without idempotent storage semantics is also unsafe: an
ambiguous commit can succeed in storage while returning an error to the caller,
and a naive retry then fails on the duplicate primary key.

**Invariant:** keep the original envelope and its ID until durable persistence
is confirmed. The outbox insert must accept an exact duplicate of the same
canonical envelope, but reject reuse of that ID for different facts. Do not
acknowledge downstream delivery merely because an event entered a broadcast
queue; wait for all required local handlers to complete.

**Regression check:** force a transient transport failure and assert that the
same envelope ID is retried and persisted once. Publish the same envelope twice
and assert one row; reuse its ID with different payload and assert a conflict.
For projection delivery, block a handler and verify the relay call remains
pending, then fail the handler and verify the relay receives an error.

### Required background workers must be visible to readiness

A long-lived worker can fail independently of the HTTP host. If startup registers
the worker but readiness omits its handle, the host can remain green while durable
delivery, retention, recovery, or another required projection has stopped.

**Invariant:** every worker that is required for the current runtime profile must
have one readiness snapshot tied to its actual task-handle liveness. Optional
workers become required once they are successfully started. The snapshot must not
infer health merely from configuration when the worker was never created.

**Regression check:** start each required worker in the test runtime, assert that
its readiness snapshot is required and live, terminate its task, and assert that
the snapshot reports it as finished.

### Shutdown must drain durable handoffs before aborting

Aborting a worker while it owns an accepted but not-yet-persisted event discards
the only copy of that event. A shutdown signal should stop new work, allow
already accepted work to reach durable storage, and use a bounded timeout only
as the final fallback.

**Invariant:** signal and join event-forwarding workers cooperatively. Drain
their accepted queue before dropping the receiver; after the deadline, abort
and release any in-memory capacity reservations so the host cannot leak
backpressure state.

**Regression check:** request shutdown with queued events and a transient
transport failure, then assert that the worker retries, persists the same
envelope, releases all queue permits, and exits before the shutdown deadline.

### P-PRODUCT-FACET-OPTION-PARITY — Attribute dictionary integrity in list filters and facets

- **Category / logic dimension:** read-model correctness; preconditions, tenant integrity,
  and parity between enumeration and selection.
- **Observed failure:** resolving an option by UUID bypassed eligibility checked by the
  option-code path. The bucket query counted any assignment row, even after the
  dictionary option was archived or the option/assignment attributes disagreed.
  A visible facet could therefore navigate to a filter returning an inconsistent result.
- **Canonical remediation:** both resolution paths and facet enumeration JOIN the
  owning `product_attribute_options` row, require `option.tenant_id = value.tenant_id`,
  `option.attribute_id = value.attribute_id`, `option.archived_at IS NULL`,
  and correlate the intermediate assignment's tenant. Keep value detach checks
  and the original Product tenant predicate. Do not treat a foreign identifier as
  a valid dictionary selection merely because a join row references it.
- **Fast detection:** `rg -n "product_attribute_value_options|facet_pavo|pavo.option_id" crates/modules/rustok-product/src/services/catalog`
  and verify every option-filter or facet branch enforces all four conditions.
- **Verification:** test both UUID and code selections, archived and foreign
  option assignments, and parity of selectable values with the displayed buckets.
  The source tests added with this fix have not been executed.

### P-SEARCH-UNCONDITIONAL-CATALOG-FACETS — Optional enrichments must follow result scope

- **Category / logic dimensions:** query correctness; preconditions and dependency isolation.
- **Observed failure:** Search loaded product attribute buckets for every query, including content-only and empty result sets. A PostgreSQL deployment with Search and a generated content owner failed because the retired product-attribute projection was absent.
- **Canonical remediation:** check the source and entity together over the filtered candidate set, including matches outside the current page. Run the enrichment query only for that source and entity. Resolve each active enrichment through its owner contract.

  ```rust
  if has_catalog_matches {
      facets.extend(query_product_attribute_facets(db, cte, base_values, filters, query).await?);
  }
  ```

- **Fast detection:** `rg -n 'query_product_attribute_facets|index_product_attribute_values' crates/modules/rustok-search/src/pg_engine.rs`. Trace each call to the filtered candidate scope.
- **Verification:** run the generated PostgreSQL publication fixture with platform and owner migrations and without retired Index v1 tables.

### P-PRODUCT-PAGED-FILTER-PUSHDOWN — Server-paginated grids must push filters into the owner query

- **Category / logic dimension:** read-model correctness; query semantics and pagination order.
- **Observed failure:** the mounted Product grid used server pagination but applied column filters to the rows already returned for the current page. The visible rows could therefore be empty while matching products existed on another page; totals and page boundaries still described the unfiltered catalog. The filter controls also diverged from the Next admin query contract.
- **Canonical remediation:** only expose column predicates supported by the owner list query; serialize those values into route state; restore them into the grid on SSR, hydration and browser history changes; execute the owner filter before count/order/offset/limit. Do not silently emulate a server predicate by filtering one fetched page. Until an owner predicate exists, do not expose that column as filterable.
- **Fast detection:** inspect every `DataGrid` / `DataTableShell` with server pagination and trace each filter control to the request input. Confirm that `count` and page rows share the same filter set and that the UI does not run a local-only second filter.
- **Verification:** seed matching and nonmatching products across multiple pages; filter on page 2; verify total, last page, Back/Forward restoration, clear-all, and parity between native and GraphQL/Next transports. Tests added for this case have not been executed.

### P-STOREFRONT-DISCOVERY-ROUND-TRIP — Keep applied catalog state separate from buyer state

- **Category / logic dimensions:** route correctness; state ownership and storefront parity.
- **Observed failure:** the Next catalog passed navigation defaults without the
  current page to product cards. Leptos used a separate partial allowlist, and
  the detail page's fragment-only return could reveal a list where a catalog
  price filter had not run.
- **Canonical remediation:** build card links from the applied discovery context,
  not filter-form defaults or the entire request. Use the same normalized
  fields to rebuild the mounted catalog URL and reapply its owner reads.
  Keep a bounded URL and exclude SKU, cart and quote state from the return:

  ```text
  card   = productRoute(productIdentity, appliedCatalogControls + currentPage)
  return = catalogRoute(normalizeDiscovery(cardContext)) # no buyer selectors
  ```

- **Fast detection:** `rg -n 'catalogQuery=|storefrontCatalogReturnHref|product-results' apps/next-frontend/packages/rustok-product crates/modules/rustok-product/storefront`.
  Trace a card on page two with an active range all the way to the real catalog read.
- **Verification:** source regressions for applied query state and buyer-key
  exclusion were authored, not run.

### P-UI-MANUAL-SERVER-GRID — Render server pages through the platform Grid

- **Category / logic dimensions:** UI ownership, pagination bounds and cross-client parity.
- **Observed failure:** Digital Keys rendered inventory and order rows with parallel HTML tables and pagination controls in Next and Leptos. Neither client inherited the shared Grid behavior.
- **Canonical remediation:** pass the server rows and stable owner IDs to the canonical table. When only previous and next are known, keep paging tokens in the module query and use the shared navigation controls.

  ```rust
  <DataGrid columns=columns data=rows key_fn=key_fn cell_renderer=render_cell
      cursor_pagination=GridCursorPagination { on_previous, on_next } />
  ```

- **Fast detection:** run `node scripts/verify/verify-product-next-data-table-host.mjs` for both Next hosts and `node scripts/verify/verify-ui-grid-messages.mjs` for the Rust module clients. Direct renderer markup belongs to the shared grid implementation.

### P-NEXT-LOCAL-ROW-MODELS — Apply local grid operations through registered row models

- **Category / logic dimensions:** UI state, calculation and order of operations.
- **Observed failure:** Blog categories, App Connections and Workflow could advance the page counter while rendering the same rows. The Next table wrapper used stock TanStack features without the row-model factories. App Connections and Workflow also asked for server pagination on results that their queries supplied as collections.
- **Canonical remediation:** pass `clientPagination` for a collection the caller has already loaded. The shared hook registers filtering, sorting and pagination row models. Apply column filters before counting and paging. The route write commits filter values with the first page so an eager row-model reset cannot cancel a pending filter update.

  ```tsx
  <DataTableShell data={rows} columns={columns} clientPagination getRowId={(row) => row.id} />
  ```

- **Fast detection:** compare every `DataTableShell` caller with its owner query. For a local collection, set a filter from the last page and confirm the page, count and first visible row all change. For an owner page, confirm the owner response supplies its filtered total, page and size.

### P-GRID-FILTER-SNAPSHOT — Debounce the full registered filter state

- **Category / logic dimensions:** UI state, ordering and side-effect completeness.
- **Observed failure:** clearing one Next grid filter and editing another before the debounce fired lost the first removal. The remaining URL value reapplied the cleared filter.
- **Canonical remediation:** derive every pending write from the full registered filter state, including `null` for inactive filter keys. Commit the page reset and filter settings together while preserving unrelated route keys.
- **Fast detection:** run `npm --prefix apps/next-admin run test:grid`. The filter navigation test clears a facet and edits a text filter within one debounce window.

### P-GRID-FILTER-DRAFT-INVALIDATION — Invalidate drafts on the owning filter's changes

- **Category / logic dimensions** — UI state, input ownership and order of operations.
- **Observed failure** — Applying a Leptos column filter discarded pending input in other columns. Sorting a Next grid during a pending input also discarded the draft.
- **Canonical remediation** — Compare each draft with that column's last applied value. Use explicit invalidation for browser history and the grid's clear action. When sorting a Next grid, commit the pending filter snapshot with the new sort and reset the page in the same route update.

  ```rust
  if external != last_published || reset_revision != last_reset_revision {
      replace_pending_draft(external);
  }
  ```

- **Fast detection** — Edit two filters within a debounce window, clear while typing, and sort while a filter edit is pending. Verify the applied query and the rendered input values.

### P-GRID-POINTER-CAPTURE-LIFETIME — Cancel drags when their grip disappears

- **Category / logic dimensions** — UI state, pointer ownership and cleanup.
- **Observed failure** — Removing a column during a Next grid drag left the highlight and active pointer behind. The next drag could no longer start.
- **Canonical remediation** — Associate the pointer with the grip that captured it. Clear the gesture when that grip is removed and verify the pointer and grip before committing a drop.

  ```ts
  if (drag && !drag.handle.isConnected) cancelDrag();
  ```

- **Fast detection** — Run the column-order regression in `npm --prefix apps/next-admin run test:grid`.

### P-GRID-KEYED-ROW-PAYLOAD — Bind retained rows to their current data

- **Category / logic dimensions:** UI state, identity and mutation-target integrity.
- **Observed failure:** Leptos retained a keyed grid row with the payload it received when it mounted. Replacing the record under the same ID left both the cells and the row action bound to the old value.
- **Canonical remediation:** retain the row by stable ID and resolve its payload reactively from the current visible rows. Resolve the same ID again when invoking a row action and skip the action if the row has left the page.
- **Fast detection:** run `cargo test -p rustok-grid-leptos --lib row_identity_follows_replacement_reorder_and_removal`.

### P-POSTGRES-BLOCK-DELIMITERS — Run procedural SQL fixtures against PostgreSQL

- **Category / logic dimensions:** migration and fixture integrity, branch completeness.
- **Observed failure:** a single `$` delimiter blocked fresh Outbox migrations
  and the PostgreSQL security-epoch concurrency fixture before its assertions.
- **Canonical remediation:** use a matching named PostgreSQL dollar quote on
  both sides of the body and execute the migration or fixture on PostgreSQL.

  ```sql
  DO $schema_check$ BEGIN NULL; END; $schema_check$;
  ```

- **Fast detection:** `rg -n '(DO|AS) \$\s' crates/libs/rustok-outbox-storage/src crates/modules/rustok-modules/src`.

### P-SEARCH-PROJECTION-OWNER-IDENTITY — Scope shared projection writes by stored owner identity

- **Category / logic dimensions:** projection ownership, destructive side effects, diagnostics correctness.
- **Observed failure:** the direct Content and Commerce projectors deleted by tenant and entity type. A generated module's `node` or `product` could disappear during a core refresh or count as a core document in diagnostics.
- **Canonical remediation:** share the stored owner predicate across deletion, bootstrap, diagnostics and repair. Reserve the direct key shapes at the generic source boundary and preserve direct rows on module-scope deletes.

  ```sql
  sd.entity_type = 'node'
    AND sd.document_key = CONCAT('node:', sd.document_id::text, ':', sd.locale)
  ```

- **Fast detection:** `rg -n 'DELETE FROM search_documents|CORE_(NODE|PRODUCT)_SCOPE_SQL' crates/modules/rustok-search/src`. Verify that each delete uses a writer identity in addition to tenant and any entity filters.

### P-RETRIEVAL-SNAPSHOT — Use one authorized revision for search and expansion

**Category and dimensions** Read consistency, scope, ordering and data minimization.

**Observed failure** A two-step retrieval adapter searched the latest snapshot,
then opened the latest snapshot again to expand the results. A publication
between calls could replace an entity under the same identifier. Comparing
the request tenant with the configured tenant also missed foreign chunks
already in the selected store.

**Remedy** Validate stored ownership and source identities before searching.
Pin one immutable snapshot per request. Resolve each citation against that
snapshot and project only the fields the consumer needs. Start a fresh read
for the next request. Exercise a publication between the two calls.

```rust
let snapshot = self.snapshot().await?;
let revision = snapshot_revision(snapshot)?;
atoms.push(entity_atom(entity, snapshot, revision)?);
```

**Fast detection** Run `rg -n 'load_latest_snapshot|expand_structure|search_snapshot_with_composition' crates/modules`.
Check whether both stages observe the same authorized revision.

### P-PROJECTION-REVERSIBLE-REMOVAL — Reconcile current visibility on redelivery

- **Category and dimensions** Derived state, lifecycle transitions and event ordering.
- **Observed code path** Pages could be published again under the same ID while a prior unpublish event was pending. Search unconditionally deleted the current document when that event arrived. An older owner snapshot could also reach the projection after a newer refresh if both workers read before taking a shared lock.
- **Canonical implementation** Treat a reversible transition as a request to reconcile. Read the owner's current published documents inside the locked projection transaction and replace the current document set. An empty set removes the document. The Pages path calls `refresh_owner_entity(driver, tenant_id, "page", page_id)` for publish and unpublish.
- **Fast detection** `rg -n 'NodeUnpublished|delete_owner_entity|load_public_entity_in_transaction' crates/modules/rustok-{pages,search}/src`. Follow status transitions that can reuse the same entity ID and verify the owner read occurs inside the scope lock.

### P-FLY-DOCUMENT-CACHE-INVALIDATION — Invalidate document caches at every public mutation boundary

- **Category / logic dimensions:** cached read-model consistency; side-effect completeness, mutation ownership and order of operations.
- **Observed failure:** `ProjectDocument` caches its project hash and component index. Public page/catalog commands mutated `project.pages`, `project.styles` or `project.extensions` directly, while mutable page/component accessors returned borrows without invalidating either cache. The public `project` field also allowed consumers to bypass every accessor-level guard. These cache and partial-write hazards are now closed: `project` is private, `project()` is read-only, and `project_mut()` invalidates both caches before exposing a mutable borrow. Symbol and theme commands stage changes on a candidate document so late validation errors cannot leak partial state.
- **Canonical remediation:** every public command that mutates document-owned state invalidates caches on successful completion. Any public accessor that returns a mutable borrow invalidates before handing out that borrow. Keep the raw project field private; use `project()` for reads and `project_mut()` for writes. Compound mutations that can still fail after a write must validate before the first side effect or stage the whole operation on a candidate document and publish it only after success. Do not rely on `FlyEditor`'s outer transaction to make public lower-level helpers safe.
- **Regression check:** compute `document.hash()` before each direct mutation and assert that the post-mutation hash changes; build the component index before mutation and verify newly added/removed components are reflected; force a late symbol/theme validation failure and assert the original document and hash remain unchanged; keep compile-fail coverage proving external callers cannot access `ProjectDocument.project` directly.

### P-CONFIRMATION-EFFECTIVE-AUTHORITY — Bind approval to resolved authority

- **Category / logic dimensions:** authorization, TOCTOU, preconditions.
- **Observed failure:** the OAuth form authenticated the raw optional scope parameter, but an omitted scope was resolved from mutable app policy at both GET and POST. Newly configured permissions could be authorized without having appeared on the confirmation page.
- **Canonical remediation:** bind both original request intent and the effective authority set displayed to the user in the authenticated confirmation. Recompute and verify before any approval side effects; keep the transactional owner-side authorization check. In this flow `issue_consent_csrf(..., &validated.requested_scopes, ...)` and `verify_consent_csrf(..., &validated.requested_scopes, ...)` share a canonical set encoding; changed authority requires fresh confirmation.
- **Fast detection:** `rg -n 'issue_consent_csrf|verify_consent_csrf|validate_authorization_scopes' apps/server/src/controllers/oauth.rs`; trace mutable default resolution across GET-to-POST flows.
- **Verification:** test omitted-scope expansion and contraction, unchanged explicit requests and equivalent scope ordering. Source tests authored, unrun.

### P-RESTORE-PARENT-ADMISSION — Lifecycle inverses must re-admit the current parent

- **Category / logic dimensions:** lifecycle integrity, branch completeness and transactional ordering.
- **Observed failure:** Forum reply restoration replayed the source and optional solution
  before admitting parent lifecycle. Ordinary replies could restore under an archived
  topic, but an accepted reply's solution replay raised a storage error because the
  database correctly required a non-archived target. Historical snapshot contents
  accidentally selected the public failure behavior.
- **Canonical remediation:** acquire the parent write fence, validate its current
  lifecycle before replay, then lock dependent scopes and restore atomically. Keep
  the database invariant; do not omit optional historical relations to make replay
  succeed. Preserve the snapshot for a later explicit parent reopen and retry.

```rust
let topic = TopicService::find_topic_for_update_in_tx(&txn, tenant_id, topic_id).await?;
if topic.status == TopicStatus::Archived {
    return Err(ForumError::TopicArchived);
}
// Lock solution/reply, then replay source, relations, aggregates and outbox.
```

- **Inverse-boundary completeness:** whole-thread restoration differs from a child
  command beneath a still-archived parent. Forum topic restoration must also restore
  a topic that was already archived before deletion, including its original solution.
  A blanket active-solution guard stranded that valid snapshot. Migration 47 permits
  only historical solution INSERTs tied to the exact tenant/topic and approved child
  delete snapshots; target UPDATEs and ordinary archived INSERTs stay forbidden.
  Consume the admission snapshots in the same transaction and keep archived public
  contributions at zero. Do not temporarily publish the parent or drop its relation
  to make an inverse pass. Seven extracted-SQL scenarios pass on SQLite/PostgreSQL
  17.6, including 15 mismatch subcases and down/up behavior; owner tests remain unrun.
- **Fast detection:** `rg -n 'pub async fn restore|restore_reply_from_delete_snapshot_in_tx|TopicArchived' crates/modules/rustok-forum/src/services/{reply_owner,topic_owner}.rs`.
- **Verification:** test ordinary and accepted replies, exact persisted checkpoints
  before/after refusal, explicit reopen then successful retry with original solution
  metadata, and a second restore without new counts/events. Three minimal SQLite
  SQL checks reproduce the guard discrepancy and the valid reopened target; Rust
  service tests (SQLite/PostgreSQL) remain unexecuted without Cargo.

### P-OWNER-READ-CONNECTION-ESCAPE — Keep provider reads on the aggregate connection

- **Category / logic dimensions:** capability composition, transaction ordering,
  branch completeness and tenant isolation.
- **Observed failure:** the Forum consumer port accepts a borrowed transaction,
  but Taxonomy's module route+alias API originally exposed only its service pool.
  Calling that API from a host adapter would miss uncommitted route/alias changes
  or contend with the caller's own SQLite write. The generic parent reader also
  filled absent placements as roots, unsuitable for authorization inheritance.
- **Canonical remediation:** expose a connection-aware owner API, delegate both
  route registry and alias provenance reads on that connection, and fail explicit
  missing connections. Keep strict module-membership/placement reads separate
  from generic APIs whose documented semantics allow implicit root placements.
  Register the adapter before host capability snapshots; merely installing it
  later cannot repair already-materialized consumers.

```rust
match connection {
    ForumTaxonomyConnection::Transaction(txn) =>
        TaxonomyService::resolve_term_route_for_module_in(
            txn, tenant_id, kind, module, locale, fallback, slug,
        ).await,
    // Connection delegates on the supplied connection; None is a typed failure.
}
```

- **Fast detection:** `rg -n 'resolve_term_route_for_module|load_module_category_parents_in_strict|on_connection|forum_taxonomy::register' crates/modules/rustok-taxonomy/src apps/server/src/services`.
  Trace both route matching and alias provenance; inspect factory materialization
  order rather than relying only on the final extension registry contents.
- **Verification:** authored real-owner server tests read uncommitted canonical/
  alias routes, names and parent mappings, then roll back and check absence. Also
  test missing connections, missing schema, wrong tenant/scope and joint-registry
  selection. Rust tests remain unexecuted without Cargo; Node guards are source
  evidence only. Topic-policy provider propagation remains an explicit subsequent
  phase, not a guarantee supplied by this adapter.

### P-AUTH-LATE-CLOCK-ROLLBACK — Commit expiry evidence outside the domain transaction

- **Failure:** a late clock observation inside a failed domain transaction can
  classify a credential as expired without persisting that evidence across
  restart. A nested writer on the domain pool can deadlock on pool exhaustion;
  a second SQLite writer to the same file cannot make progress.
- **Remediation:** use a dedicated same-primary PostgreSQL writer pool or an
  offline-bound separate SQLite file, acquire no domain locks from the clock
  writer, sample again under the clock singleton lock, and commit the monotonic
  observation before using it. Fence uncertain commit outcomes. Refuse missing
  bound-store configuration or mismatched bindings rather than reseeding.
  Pin PostgreSQL routing identity at startup and check a source floor read
  before observing source time. Verify FULL/EXTRA and persistent journal mode
  on each sidecar transaction; synchronous alone cannot make MEMORY/OFF durable.
  Persist checked witness clock evidence even when a CAS affects zero rows,
  retaining the domain revision and using the clock-only commit guard.
- **Evidence:** [application clock](../../crates/modules/rustok-auth/src/application_clock.rs),
  [clock ADR](../../DECISIONS/2026-11-25-jwt-clock-discontinuity.md).
  Source regressions authored; actual pool saturation, crash/failover,
  real-file SQLite and exact domain commit-time deadlines remain unverified.

### P-UI-DRAFT-COMPOSITION — Honor draft classification in host code generation

Category: Composition. Logic dimension: preconditions and branch completeness.

Both Leptos host build scripts treated every local UI package as a declared
surface or support package. A generated `future_ui` workspace member could
therefore pass module validation and still stop an unrelated host build.

Use the manifest's existing classification and relevant `provides` declarations
when validating package presence. Only actual surface declarations contribute
routes or slots.

```rust
let draft = classification == "future_ui" && surface.is_none() && support.is_none();
if package_exists && declared_crate.is_none() && !draft {
    return Err(missing_ui_declaration);
}
```

Find other host composition checks with
`rg -n 'ui_manifest_path\.exists\(\)|declared_crate\.is_none\(\)' apps -g build.rs`.

### P-AUTH-FINAL-KEY-ELIGIBILITY — Revalidate the exact credential at publication

A healthy replacement keyring does not establish that the previously verified or prepared JWT still has an eligible key. Revalidate the exact token after async policy/storage work and at host publication; retain original durable refresh and signed access deadlines plus proof-bound retry grace across adapters. WebSocket deadlines must also be monotonic and observed expiry sticky; check local authority before send without holding locks across socket IO. Durable Auth recovery SMTP likewise revalidates the exact prepared JWT after the asynchronous Events and owner attempt fence checks, before first polling SMTP; the earlier credential observation is not sufficient. Source regression authored, unrun. See [access resolver](../../apps/server/src/extractors/auth/mod.rs), [session lifecycle](../../apps/server/src/services/auth_lifecycle.rs) and [OAuth exchange](../../apps/server/src/services/oauth_token_service.rs).

### P-AUTH-CROSS-REPLICA-ADMISSION-SNAPSHOT — Refuse mixed or stale authority reads

Credential extraction bypassed the RBAC grant cache but still depended on a
local TTL module policy and on separate relation/role reads. Resolve the live
module policy at credential admission and bracket static grants/hierarchy with
a single-statement owner revision snapshot. Recheck current durable credential,
account, tenant and effective capability evidence after policy and clock IO;
reject changed or shortened authority rather than widening the original
snapshot. Optimistic reads are not a distributed transaction or a guarantee
against changes after the last observation. Source regression authored, unrun.
See [access resolver](../../apps/server/src/extractors/auth/mod.rs) and
[RBAC revisions](../../crates/modules/rustok-rbac/src/role_grant_revision.rs).

### P-AUTH-USER-ADMIN-STALE-ACTOR — Authorize against both request and locked live authority

Built-in provisioning and existing-user administration could rely on the
request snapshot after the actor had lost grants or become inactive. Lock
actor and target users in stable UUID order, resolve locked module policy,
materialize missing built-in destinations and lock the union of static role
rows before reading grants and hierarchy. Require both request and current
authority for the operation and exact destination grants; retain the existing
continuity guard. Never interpret a service app ID as a user ID. Source
regression authored, unrun; initiating credential evidence and other owners'
lock order remain separate. See [user admin](../../apps/server/src/services/auth_admin_mutation_provider/user_admin.rs)
and [RBAC role fences](../../crates/modules/rustok-rbac/src/role_grant_revision.rs).


### P-FLY-BASE-PATH-PREFIX-ESCAPE — reject URL-normalized prefix escapes

- **Observed failure:** Internal page-link base paths were checked for schemes, network-path references, whitespace, controls and backslashes, but literal `.`/`..` segments and percent-encoded dot segments or separators were accepted. Browsers normalize those segments when navigating, so a link configured under `/shop` could resolve outside that prefix.
- **Canonical remediation:** reject literal and percent-encoded dot segments and encoded slash/backslash separators before concatenating the page slug. Do not reject ordinary dotted names such as `/shop/v1.0`; compare complete path segments after decoding only the dot escape relevant to URL normalization.
- **Regression check:** verify `/shop/../admin`, `/shop/%2e%2e/admin`, `/shop/.%2E/admin`, `/shop/%2fadmin` and `/shop/%5cadmin` are rejected while ordinary versioned segments remain accepted. Tests authored, not executed.

### P-DEBUG-CONFIG-SECRET-REDACTION — redact secrets from nested Debug output

- **Category:** Diagnostic confidentiality. **Logic dimension:** side-effect completeness (diagnostic output) and security redaction.
- **Observed defect:** Deriving `Debug` for a runtime settings/configuration type recursively formats nested fields. A URL, password, token, environment value, raw settings document or opaque acknowledgement token can therefore escape through tracing, panic/assertion output, support diagnostics or crash reports even when the top-level caller never logs that field explicitly. Redacting only one outer struct is insufficient if a nested type still derives `Debug`.
- **Canonical correction:** Remove derived `Debug` from every secret-bearing type and implement a field allowlist. Keep operationally useful non-secret fields; represent credentials and credential-bearing URLs only as booleans such as `password_configured`, `api_key_configured` or `endpoint_url_configured`. Omit raw JSON configuration, full database/Redis URLs, access keys, tokens, process arguments and environment values. Apply the rule recursively to nested configuration and opaque transport-token types. Do not replace a secret with a reversible or partially masked value.

  ```rust
  impl std::fmt::Debug for SmtpSettings {
      fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
          f.debug_struct("SmtpSettings")
              .field("host", &self.host)
              .field("port", &self.port)
              .field("username_configured", &!self.username.is_empty())
              .field("password_configured", &!self.password.is_empty())
              .finish()
      }
  }
  ```

- **Event fixture evidence:** Derived `Debug` on shared mock recorders
  recursively formatted full event envelopes, including tenant/actor/event
  IDs and owner payloads. The in-memory Core publication path also traced
  `?envelope.event` when no receiver existed. Use count-only recorder
  diagnostic allowlists with nonblocking snapshots and canonical event type
  in the Core no-subscriber event. Preserve typed envelope accessors and
  error/counter semantics. Detect with
  `rg -n 'derive.*Debug|event = \?envelope.event' crates/utils/rustok-test-utils/src/events.rs crates/libs/rustok-core/src/events/bus.rs`.
  Test compact and pretty formatting with synthetic sentinel payloads/IDs;
  exercise busy and poisoned locks and capture the actual rejection trace.
  See [public fixture](../../crates/utils/rustok-test-utils/src/events.rs)
  and [Core bus](../../crates/libs/rustok-core/src/events/bus.rs).
  Scoped runtime proof is tracked in the fixture implementation plan.

- **Auth transport evidence:** Derived or incomplete custom `Debug` also exposed GraphQL credential inputs (including password-reset email), the installer bootstrap password, and OAuth browser confirmation and token-exchange redirect evidence. The Auth owner now uses explicit redacted implementations for these inputs; both compact and pretty formatting have sentinel regressions. See [GraphQL Auth inputs](../../crates/modules/rustok-auth/src/graphql/auth_types.rs), [bootstrap](../../crates/modules/rustok-auth/src/bootstrap.rs), and [REST OAuth DTOs](../../crates/modules/rustok-auth/src/rest.rs). Wire serialization remains unchanged; regressions are unrun.
- **Doctor coverage (source, contract-review only):** The executable
  subset recognizes top-level unconditional raw fields only at canonical
  owner files. Supported raw shapes are `String`, `Option<String>`,
  `serde_json::Value`, `Vec<String>`, `BTreeMap<String, String>`, and the
  exact acknowledgement nonce type in the connector enum. For the core
  SIEM webhook extra_headers field only, also recognize
  `HashMap<String, String>` (including its std-qualified form).
  - Host/Cache: `RegistryRemoteExecutorSettings.shared_token`, historical
    `CacheSettings.redis_url` and current `CacheDeploymentSettings.redis_url`,
    `EmailSettings.{from,reset_base_url}`, `SmtpSettings.{username,password}`,
    `SearchSettings.{url,api_key}`, `DatabaseConfig.uri`, `HostConfig.settings`,
    and `JwtConfig.mac_root`.
  - Iggy and connector: `BundledConfig` / `BundledConnectorConfig`
    arguments and environment maps; `ExternalConfig` /
    `ExternalConnectorConfig` addresses, username/password, TLS domain
    and CA path; `SubscriberMessageMetadata.ack_token` and
    `ConnectorAckToken::IggySdk` historical consumer ID/current delivery
    nonce. An outer `IggyConfig` is not independently flagged simply
    because it includes nested configuration; its nested implementations
    are reviewed separately.
  - Storage: `LocalStorageConfig.base_url` and `S3StorageConfig` endpoint
    and public base URLs, access key ID, secret access key and session token.
  - Auth GraphQL: sign-in/up, refresh, forgot/reset password, request/confirm
    email change, password change and invite acceptance credential/identity
    inputs, plus `AuthPayload` tokens; bootstrap request email/name/password.
    Auth REST: `AuthResponse`, `CookieSessionResponse`, `TokenResponse`
    tokens, `TokenRequest` credential/code/redirect/verifier fields,
    `AuthorizeRequest` / `BrowserAuthorizeRequest` / `ConsentRequest`
    redirect, state and code challenge (and consent CSRF), and revocation
    token/client secret. Public metadata that these explicit formatter
    contracts intentionally expose is not treated as a secret by name.
  - Auth clients: the [admin form owner](../../crates/modules/rustok-auth/admin/src/core.rs)
    LoginRequest/RegisterRequest/PasswordResetRequest and ChangePasswordRequest
    raw credentials/identity input fields, confirmation and email-change
    credential fields, plus [cookie session response](../../crates/modules/rustok-auth/ui/src/transport/cookie_adapter.rs)
    access_token. The canonical [admin DTOs](../../crates/modules/rustok-auth/admin/src/model.rs)
    CreateUserInput/password, IssuedUserInvite/token, [request context](../../crates/modules/rustok-auth/admin/src/transport/mod.rs)
    token and [shared UI session](../../crates/ui/rustok-ui-auth/src/lib.rs)
    token are explicitly redacted current controls. This does not classify
    their intentionally displayed metadata or change client transport/wire
    serialization.
  - Security: the tenant policy [domain](../../crates/modules/rustok-security/src/domain/mod.rs)
    `SecurityPolicy`, [update input](../../crates/modules/rustok-security/src/dto/mod.rs)
    `UpdateSecurityPolicyInput`, and [persistence model](../../crates/modules/rustok-security/src/entities/policy.rs)
    `Model` each retain raw `captcha_secret_key` and derive Debug. Select
    that field at those three exact owner paths, not the intentionally public
    CAPTCHA site key or other same-named ORM models. This does not classify
    wire serialization or establish a reachable log sink.
  - Core SIEM: [SiemWebhookConfig](../../crates/libs/rustok-core/src/security/audit.rs)
    retains raw URL, optional authorization header and static extra headers
    (e.g. provider API keys). Its nested SecurityConfig/SiemConfig wrappers
    are not separately flagged. Review only that owner field for the raw
    HashMap shape, not other maps or wrapped/redacting values. This does not
    establish that the exporter is wired by a host or that Debug is logged.
  - Installer: the [SecretValue](../../crates/utils/rustok-installer/src/secrets.rs)
    Plaintext named variant's raw String value carries the database URL or
    administrator password nested in the installer plan. Review the
    enum's derive or direct match-arm formatter, not the intentionally
    visible reference locator or every outer plan wrapper. The
    [seed request owners](../../crates/utils/rustok-installer/src/seed.rs)
    expose raw password and optional demo customer password fields;
    their existing explicit redaction is a clean regression control.
  Reports recognize Debug derives and direct raw `self.field` references
  in the single-expression formatter-parameter
  `debug_struct(...).field(...).finish()` chain. The acknowledgement
  and Installer plaintext enums additionally admit direct forwarding of
  the sensitive named binding in an unguarded `match self` IggySdk or
  Plaintext arm, respectively. A misleading
  configured-state label does not make a raw field safe. This is a
  heuristic owner review before a reachable log sink is established;
  conditional declarations, unrelated types, wrapping secret types,
  aliases, multi-statement builders, macros and indirect or nested
  formatting are not inferred. Other owner surfaces remain manual review.
- **Regression:** Populate each nested secret-bearing field with a unique sentinel (including URL user-info/query tokens, bundled arguments/environment values, raw host settings and opaque ack tokens), format the outermost runtime configuration with `Debug`, and assert that every sentinel is absent. Add focused tests for independently formatted nested types.
- **Fast detection:** `rg -n 'derive\\(.*Debug|password|secret|token|api_key|redis_url|endpoint_url|environment|arguments|uri' apps/server/src crates/modules/rustok-iggy/src crates/modules/rustok-iggy-connector/src crates/utils/rustok-storage/src`; manually inspect every match where a derived Debug type contains a credential, URL or opaque token.
- **Evidence:** [Server settings](../../apps/server/src/common/settings.rs), [Host config](../../apps/server/src/host.rs), [Iggy config](../../crates/modules/rustok-iggy/src/config.rs), [Iggy connector](../../crates/modules/rustok-iggy-connector/src/lib.rs), [Storage config](../../crates/utils/rustok-storage/src/runtime.rs). Source regressions authored; compilation and execution remain maintainer verification.


### P-RUST-CREDENTIAL-FORM-REDIRECT — do not replay a credential form outside provider authority

- **Category:** Information exposure and HTTP destination authority. **Review:** A visible file-local reqwest Client constructor permits the default redirect policy (including a default-client fallback after a configured builder failure), and the same typed owner sends an explicit configured credential in a form to a fixed HTTPS provider endpoint. HTTP 307/308 may replay the request body to the redirect target. The bounded selector requires a direct client field and constructor, a matching owned credential field in a literal form pair, a direct awaited POST/form/send chain, and no opaque mutation of the form. A simple optional remote-IP enrichment is supported. Custom clients, unknown redirect policies, unrelated form inputs, unrecognized transformations and ambiguous symbols remain owner review. This is not generic URL taint, transport encryption or provider identity verification.
- **SIEM owner extension:** Keep the stable form-rule ID for the same destination-authority defect in the exact [core SIEM webhook exporter](../../crates/libs/rustok-core/src/security/audit.rs). The typed configuration stores a configured URL, and the visible client is used for a direct audit-event JSON batch POST with optional authorization and extra headers. Reqwest strips standard sensitive headers on authority changes, but its replayable JSON body and arbitrary nonstandard credential headers are not thereby protected. Require the owner constructor, exact event serialization and direct send, with only the recognized header steps admitted. The finding is not evidence of deployed SIEM.
- **Correction:** Reject redirects for credential-bearing forms and SIEM webhooks, including failure fallback clients, or prove a separate destination-bound policy that cannot replay sensitive data outside authorized authority. Preserve bounded failure semantics without disclosing credentials.
- **Evidence:** [Security HTTP verification adapters](../../crates/modules/rustok-security/src/adapters/captcha.rs). Isolated loopback HTTP 307/308 responses replay synthetic form bytes under reqwest default behavior; explicit redirect rejection prevents the second request. No real providers or credentials are exercised.

### P-RUST-MANAGED-CHILD-AMBIENT-ENVIRONMENT — explicit child inputs do not clear inherited environment

- **Category:** Information exposure and managed process admission. **Review:** A locally constructed std/Tokio Command uses a configured executable and its sibling explicit environment map, sets a corresponding credential field from the same parameter, and directly spawns without clearing inherited environment. The bounded source selector follows only a short sequence of non-escaping builder calls, including simple branches with only recognized builder operations; unknown calls, aliases, unsupported conditional imports, cleared environments and helper-owned commands remain unassessed. Matching production cfg import/function predicates are supported without evaluating target configurations. `envs` adds or replaces entries, and `env_remove` removes only explicitly named entries; neither establishes a least-authority environment boundary.
- **Correction:** Confirm the owner deployment contract. If isolation is required, clear inherited environment before supplying the approved inputs, preserving explicit executable lookup and necessary platform/runtime configuration. Do not remove required operator credentials indiscriminately. This is a review candidate, not proof actual host secrets are present or accessed.
- **Evidence:** [Iggy bundled child startup](../../crates/modules/rustok-iggy-connector/src/lib.rs) uses an explicit configured map and dedicated broker credentials; [native role command](../../crates/libs/rustok-runtime/src/native_process.rs) provides a cleared-environment control. Synthetic isolated parent/child tests observe marker inheritance versus a cleared environment without reading genuine secrets.

## 5. Rust-Specific Semantic Hygiene

These rules cover language and runtime failure modes that are not fully represented
by the existing cross-platform patterns. They are general review rules, not
claims that the corresponding defects currently exist in RusToK. A Doctor
finding is a syntactic candidate; confirm the owning type, runtime contract,
and reachable behavior before classifying it as a defect.

### P-RUST-SELECT-CANCEL-UNSAFE — Do not lose progress when a select branch is cancelled

- **Category:** Async lifecycle and concurrency. **Logic dimensions:** branch completeness, side-effect completeness, and progress ownership.
- **Failure:** tokio::select! (and equivalent selection macros) drops losing branch futures when one branch completes. A loop that recreates a non-cancellation-safe future can lose partial I/O progress or its place in a fairness queue.
- **Known Tokio candidates:** AsyncReadExt::{read_exact, read_to_end, read_to_string}, AsyncWriteExt::write_all, Mutex::lock, RwLock::{read, write}, Semaphore::acquire, and Notify::notified. The Tokio list is not exhaustive and method names alone do not prove the receiver type.
- **Canonical remediation:** use a cancellation-safe primitive; retain an explicit byte/record offset when partial progress is possible; or move the operation into an owned task whose lifecycle and result are controlled independently of the selection loop. Cancellation during final shutdown may be intentional when losing progress is acceptable.
- **Doctor detection:** implemented as a best-effort syn AST check. It inspects the future-expression token range before each branch's =>, including optional if preconditions, and does not inspect handler expressions. It recognizes read_exact, read_to_end, read_to_string, write_all, lock, acquire, and notified without resolving receiver types, expanding macros, or following aliases. It intentionally omits generic read/write names because those also identify cancellation-safe AsyncReadExt::read and AsyncWriteExt::write; RwLock read/write remain owner-review candidates until type resolution is available. Confidence is heuristic.
- **Regression:** a branch containing write_all or read_exact is reported; recv, a safe read/write primitive, and a handler-only call are not. Include optional branch preconditions and multiple branches. Verify that comments and string literals do not trigger a finding.

Reference: [Tokio select! cancellation safety](https://docs.rs/tokio/latest/tokio/macro.select.html).

### P-RUST-UNSAFE-SEND-SYNC-CONTRACT — Prove manual thread-safety implementations

- **Category:** Memory safety. **Logic dimensions:** ownership, aliasing, and synchronization.
- **Failure:** unsafe impl Send or unsafe impl Sync overrides compiler-derived auto-trait behavior. An unsound implementation can permit data races, invalid aliasing, use-after-free, or invalid destruction across threads.
- **Canonical remediation:** prefer compiler-derived auto traits. If a manual implementation is necessary, document the complete invariant: ownership and lifetime of every pointer, aliasing rules, mutation synchronization, thread-affine resources, and destruction behavior. Test the public bounds and use Miri/Loom where their models apply. A SAFETY comment is evidence of intent, not proof.
- **Doctor detection:** implemented as a best-effort AST check for every positive unsafe impl Send and unsafe impl Sync outside test-only scopes. The finding is deliberately heuristic: a sound implementation still requires owner review.
- **Regression:** both Send and Sync impls are reported; ordinary trait impls and impls inside cfg(test) modules are excluded.

Reference: [Rustonomicon — Send and Sync](https://doc.rust-lang.org/nomicon/send-and-sync.html).

### P-RUST-FFI-UNWIND-BOUNDARY — Keep panics within the declared ABI contract

- **Category:** FFI reliability. **Logic dimensions:** failure propagation and boundary completeness.
- **Failure:** a Rust panic reaching a non-unwinding ABI such as C or system aborts the process when panic unwinding is enabled. A foreign exception unwinding into Rust through a non-unwinding ABI is undefined behavior. An -unwind ABI permits unwinding but still requires compatible runtime contracts.
- **Canonical remediation:** return an explicit status/error across a non-unwinding boundary. If panic containment is required, define and test the recovery contract at the boundary; do not assume catch_unwind makes arbitrary foreign unwinding safe.
- **Doctor detection:** implemented as a best-effort AST check for direct panic!, assert!, todo!, unimplemented!, unreachable!, panic_any, .unwrap(), or .expect() inside a non-unwinding extern function. It excludes the Rust ABI and ABI names ending in -unwind. It does not follow callees, prove reachability, recognize catch_unwind containment, or inspect nested closure/async/function bodies. Confidence is heuristic.
- **Regression:** a direct panic-capable operation in extern "C" is reported; equivalent code in extern "C-unwind" and extern "Rust" is not.

References: [Rust Reference — function unwinding](https://doc.rust-lang.org/reference/items/functions.html#unwinding) and [Rust Reference — FFI panic behavior](https://doc.rust-lang.org/reference/panic.html#unwinding-across-ffi-boundaries).

### P-RUST-LOCK-ORDER-CYCLE — Use a canonical order for overlapping locks

- **Category:** Concurrency. **Logic dimensions:** order and concurrency, and resource lifecycle.
- **Failure:** two concurrent operations acquire the same locks in opposite orders. If their guards overlap, each operation can wait forever for the lock held by the other.
- **Canonical remediation:** define one canonical order for acquiring a set of locks and apply it at every call site. Release a guard before acquiring another lock when the operation does not require an atomic multi-lock section. Do not hold locks across unrelated I/O.
- **Doctor detection:** implemented as a best-effort AST heuristic. Within one impl, it compares direct top-level local guard bindings rooted at self and recognizes lock, read, write, and their common try-lock variants. Explicit drop(guard) ends the tracked lifetime. It does not resolve lock types, inspect nested control-flow blocks, follow helper calls, or prove that both guards overlap on a concurrent path. Confidence is heuristic.
- **Regression:** opposite self.first/self.second acquisition order across two methods is reported; one consistent order and a first guard explicitly dropped before the second acquisition are not.

### P-RUST-BLOCKING-TASK-CANCELLATION — Do not mistake a timed-out blocking task for a stopped task

- **Category:** Task lifecycle. **Logic dimensions:** cancellation, side-effect completeness, and ownership.
- **Failure:** once a spawn_blocking closure has started, aborting its JoinHandle does not stop the closure. A timeout around the handle can stop waiting while the blocking operation continues and commits external side effects.
- **Canonical remediation:** use cooperative cancellation inside the closure, make the side effect idempotent or explicitly owned, and supervise completion during shutdown. Do not report an operation as cancelled merely because its waiter timed out.
- **Doctor detection:** a heuristic AST review candidate recognizes immediate abort() of a qualified Tokio spawn_blocking handle or passing that handle by value directly to qualified timeout/timeout_at. Stored handles, borrowed handles, closure cooperation and side-effect ownership require data-flow and owner review.
- **Regression:** delay a started blocking closure, time out its waiter, and verify the owner still observes or reconciles the eventual side effect.

Reference: [Tokio spawn_blocking](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html).

### P-RUST-UNBOUNDED-CHANNEL — Bound producer pressure and queued memory

- **Category:** Resource bounds. **Logic dimensions:** preconditions, capacity, and side-effect completeness.
- **Failure:** an unbounded channel can accumulate messages without backpressure when producers outpace the consumer. A slow or stalled consumer can turn an otherwise healthy workload into unbounded memory growth.
- **Canonical remediation:** use bounded channels with an explicit full-queue policy, admission control, and observable backpressure. Keep an unbounded channel only when an independent and enforceable bound exists.
- **Doctor detection:** a heuristic AST review candidate recognizes qualified unbounded channel constructors. Constructor evidence alone is not a defect: producer rates, message lifetime and any external capacity bound still require owner review.
- **Regression:** sustain producers faster than a deliberately slow consumer and verify bounded memory, rejection/backpressure behavior, and shutdown drainage.

### P-SIEM-AUDIT-RETAINED-SENDER — Release the processor-owned producer before EOF drainage

- **Category:** Resource lifecycle and audit-event delivery; advisory resource-safety review.
- **Observed behavior:** The [core security audit processor](../../crates/libs/rustok-core/src/security/audit.rs) constructs a paired Tokio bounded channel through AuditLogger, stores its sender in the logger and its receiver in SecurityAudit, then consumes the owner in `run`. It awaits receiver EOF before flushing the remaining SIEM batch while retaining the internal sender. Dropping all external producers therefore does not terminate the receive loop. A partially accumulated batch may remain pending.
- **Remediation:** Release the processor-owned sender before draining, or explicitly close the receiver from an owned shutdown signal and drain admitted events before final flush. Preserve local audit logging and the configured external sink contract.
- **Doctor detection:** At the exact owner file, verify the canonical Tokio mpsc import, typed paired sender/receiver fields, direct channel and audit constructors, by-value async run, direct receiver loop and post-loop SIEM flush. Abstain for visible sender release, receiver closure, unknown owner usages/macros, alternative control flow, or unrelated channel identities. This is not an assertion that SIEM is enabled or a generic concurrency/liveness analyzer.
- **Regression:** An isolated bounded Tokio channel with a retained owner sender stays pending after external producers drop; releasing the retained sender lets the same loop drain the final partial batch.

### P-RUST-ASYNC-BUSY-WAIT — Avoid non-cooperative spinning inside async tasks

- **Category:** Async scheduling. **Failure:** an empty or spin-only loop can occupy an executor worker rather than suspending until progress is possible.
- **Canonical review:** use asynchronous notifications, channels or timers when waiting on a resource; keep bounded spinning only with a justified execution-context contract.
- **Evidence:** [Rust spin_loop](https://doc.rust-lang.org/std/hint/fn.spin_loop.html).

### P-RUST-RETRY-WITHOUT-BOUND — Bound immediate retries and classify errors

- **Category:** Failure handling and availability. **Failure:** a retry loop without visible termination, pacing or error classification can repeatedly consume CPU or overload a failing dependency.
- **Canonical review:** define retryable errors, an attempt or time budget, cancellation and suitable backoff. Keep deliberate supervision loops under a documented lifecycle contract.

### P-RUST-RUNTIME-CREATION-IN-LOOP — Own runtime construction at a lifecycle boundary

- **Category:** Resource lifecycle. **Failure:** creating a runtime for every iteration may repeatedly allocate scheduler resources and worker threads.
- **Canonical review:** reuse an appropriate runtime when possible; preserve explicit isolation and shutdown contracts.
- **Evidence:** [Tokio Runtime](https://docs.rs/tokio/latest/tokio/runtime/struct.Runtime.html).

### P-RUST-THREAD-SPAWN-IN-LOOP — Bound repeated OS thread creation

- **Category:** Resource bounds. **Failure:** spawning one OS thread per item can exceed thread, memory or scheduling budgets when input is large or unbounded.
- **Canonical review:** verify concurrency admission and joining or shutdown; use a bounded worker pool when the workload calls for it.
- **Evidence:** [Rust thread spawn](https://doc.rust-lang.org/std/thread/fn.spawn.html).

### P-RUST-POISON-RECOVERY — Revalidate invariants after mutex poisoning

- **Category:** State integrity. **Logic dimensions:** state integrity and recovery.
- **Failure:** PoisonError::into_inner() returns access to the protected value; it does not repair an invariant that may have been interrupted by a panic. Continuing as though the value were valid can spread partial state.
- **Canonical remediation:** validate and restore the protected invariant before resuming, or fail closed and rebuild the state. Treat poisoning as an advisory signal: it is not proof that data is corrupt, and it is not guaranteed to detect every interrupted mutation.
- **Doctor detection:** a heuristic AST review candidate recognizes qualified standard Mutex::lock or RwLock::read/write UFCS followed by unwrap_or_else with a PoisonError::into_inner path. It does not establish protected-state validity, later repair, or general lock-result data flow.
- **Regression:** panic during a multi-step mutation, then verify the chosen recovery path restores a valid state or refuses further use.

Reference: [std::sync::Mutex poisoning](https://doc.rust-lang.org/std/sync/struct.Mutex.html#poisoning).

### P-RUST-NAN-COMPARISON — Use an explicit NaN predicate

- **Category:** Numeric integrity. **Failure:** ordinary equality and ordering comparisons with NaN do not test whether a value is NaN.
- **Canonical review:** use is_nan, is_finite or an explicit ordering policy according to the contract. Keep deliberate IEEE comparison behavior.

### P-RUST-INTEGER-DIVISION-BEFORE-FLOAT — Preserve fractional results when intended

- **Category:** Numeric precision. **Failure:** converting an integer quotient to float after division cannot recover its discarded remainder.
- **Canonical review:** convert before dividing if a fractional result is required; preserve deliberate integer truncation and exact domain arithmetic.

### P-RUST-LITERAL-OVERFLOW-POLICY — Review arithmetic that actually wraps or saturates

- **Category:** Numeric integrity. **Failure:** wraparound or clamping can hide a violated range invariant when the mathematical result is outside the type range.
- **Canonical review:** use an explicit checked error path for invalid overflow; retain documented modular, saturating or boundary-test semantics where intended.

### P-RUST-UNCHECKED-ALLOCATION-SIZE — Validate size arithmetic before layout construction

- **Category:** Memory sizing. **Failure:** a count-times-element-size expression may overflow before a layout constructor can validate it.
- **Canonical review:** prefer Layout::array or checked size arithmetic with an explicit error path, unless the operands have a proven bound.

### P-RUST-REVERSED-LITERAL-RANGE — Verify forward iteration bounds

- **Category:** Boundary correctness. **Failure:** an ordinary forward integer range with descending endpoints is empty and does not perform descending iteration.
- **Canonical review:** verify endpoints and inclusion, and reverse the appropriate ascending range when descending iteration is intended.

### P-RUST-DURATION-UNIT-MISMATCH — Preserve time units across conversion boundaries

- **Category:** Numeric and temporal integrity. **Failure:** reconstructing a duration using a different unit from the accessor without conversion changes its scale.
- **Canonical review:** retain Duration or explicitly convert units and handle precision and range requirements.

### P-RUST-LOSSY-NUMERIC-CAST — Preserve range, sign, and precision

- **Category:** Numeric integrity. **Logic dimensions:** calculation and boundary validation.
- **Failure:** as conversions can truncate integer width, change signedness, wrap values, or lose floating-point precision. The impact is especially serious for money, limits, timestamps, IDs, pagination, and protocol fields.
- **Canonical remediation:** use TryFrom/TryInto for fallible range changes, checked arithmetic for operations that can overflow, and domain-appropriate decimal or integer representations for exact values.
Doctor imports all four Clippy cast lints listed under
[Rustc and Clippy diagnostics](#rustc-and-clippy-diagnostics). It keeps distinct
lint causes even on the same cast. Verify the input range and precision at the
owning boundary. The source checks for panicking length conversions and JSON
number coercion remain documented under their own pattern IDs.
- **Regression:** cover minimum, maximum, negative, out-of-range, and precision-boundary values for each externally supplied numeric field.

Reference: [Rust Reference — numeric casts](https://doc.rust-lang.org/reference/expressions/operator-expr.html#numeric-cast).

### P-RUST-SERDE-REQUIRED-DEFAULT — Do not default required authority or domain fields

- **Category:** Serialization contract. **Logic dimensions:** preconditions, fail-closed behavior, and state integrity.
- **Failure:** serde(default) can turn a missing field into a valid-looking value. On tenant/owner identity, permissions, currency, amount, status, or security configuration, that can silently widen access or change business meaning.
- **Canonical remediation:** keep required fields required. Use defaults only for genuinely optional compatibility fields, versioned formats, or values with an explicit owner-approved default. Validate cross-field invariants after deserialization.
- **Doctor detection:** not implemented. Field names alone cannot establish whether a default is semantically safe; the rule requires the owning schema and compatibility contract.
- **Regression:** omit each required field, supply null, wrong types, and unknown fields, and verify deserialization fails or follows the documented versioned migration.

Reference: [Serde field attributes](https://serde.rs/field-attrs.html).

### P-LEASE-BOUND-INGRESS — Local admission must independently expire

- **Category:** Runtime authority and transport lifecycle. **Logic dimensions:** clocks, ownership, concurrency and terminal transitions.
- **Failure:** An unbounded listener can continue forwarding while its owner-renewal coroutine awaits an RPC. Renewing from another clock sample with the same durable expiry can silently extend local authority. A claim handoff after expiry can revive the old endpoint.
- **Canonical remediation:** Require a bounded monotonic deadline for the acceptor and every admitted connection, deduct the full RPC latency and margin, cap a repeated owner expiry to the previous budget, and update only after an exact accepted renewal. Complete claim transition inside the incumbent deadline; terminal/expired windows cannot reopen. Independent local tasks are not an OS watchdog or proof of process/worker termination.
- **Control-writer ownership:** An independent ingress deadline alone does not stop worker admission while the supervisor holds stdin. Own the sole writer in an independently timed task before worker admission; retain the accepted owner lease across observation, bound every claim handoff, cancel uncertain writes and cancelled or mismatched host replies without replay, and drop the writer on expiry. For paused successor boot, retain the original local hold and transfer from launch only on a live exact boot acknowledgement. Narrow Update's hold to traffic/ingress and extend it only on exact serving adoption or renewal; never extend Recovery's bounded diagnostic hold. Require an explicit, acknowledged EOF inside the original stop window before producing clean-stop evidence. Timeout or watchdog EOF requests ordinary shutdown, not proof of worker cessation.
- **Post-EOF escalation:** A shutdown request is not termination evidence. For stock native children arm an independent bounded grace timer when the sole writer closes. Signal only the exact original process capability: on Linux pin the waitable group leader and serialize signals with the sole owner's final nonblocking reap/abandonment; on Windows hold the duplicated actual process handle. Force intent must become sticky before the first signal. The timer never reaps or proves clean exit. Do not expose raw mutable child access, and never signal an unpinned numeric PID/PGID after owner settlement.
- **Kernel parent-death boundary:** In-agent watchdogs and `kill_on_drop` cannot run after an abrupt agent crash. Install Linux `PR_SET_PDEATHSIG(SIGKILL)` before executing the direct role; capture the expected parent PID before fork and verify it after setting the signal to reject prior reparenting. Fail spawn on either error. The signal is thread-parent scoped, not inherited across fork, and may be cleared on privileged exec or credential change; a trusted role must not clear it. Do not convert forced death into clean exit evidence or claim full process-tree containment from a direct-role signal.
- **Spawn attempt fence:** Tokio's process spawn may create a standard child before failing async pipe or reaper registration, so an error does not establish that no process ran. Latch the managed launch fence before invoking spawn and reject a second attempt. Retain it on all errors. For stock native roles and trusted AWS/Python maintenance tools use the shared runtime owner: retain the original standard OS child and exact stop capability before converting individual async pipes. Force bounded settlement on partial setup failure; start the independent abandonment reaper before OS creation, transfer only unreaped exclusive handles after signal detachment, and never publish clean evidence from its polls. Do not reuse a standard child's numeric ID after reap. Join non-reaping leader observation with bounded stdin/stdout/stderr under the original deadline when a residual member could hold a pipe open. Keep the leader pinned through pipe completion and cancel all arms on error; never start a fresh deadline after leader exit or detach output-reader tasks. Local authoring permits no new execution budget for forced cleanup. Detect `rg -n 'spawn_attempted|spawn_with_registration|ChildStdin::from_std|ChildStdout::from_std' crates/libs/rustok-runtime/src crates/workers/rustok-artifact-node-agent/src crates/modules/rustok-modules/src`.
- **Detection:** Inspect unbounded local ingress construction, accepted heartbeat-to-deadline propagation, same-expiry replay, control writer ownership and claim handoff across await points. Search for `rg -n 'kill_on_drop|PR_SET_PDEATHSIG|pre_exec' crates/libs/rustok-runtime/src/native_process*` to distinguish in-agent cleanup from pre-exec kernel parent-death arming.
- **Regression:** [Lease budget](../../crates/workers/rustok-artifact-node-agent/src/native_lease.rs), [local ingress](../../crates/workers/rustok-artifact-node-agent/src/native_readiness/managed/ingress.rs), [first-install handoff](../../crates/workers/rustok-artifact-node-agent/src/native_readiness/managed/first_install/supervisor.rs), [sole control writer](../../crates/workers/rustok-artifact-node-agent/src/native_readiness/managed/control_pipe.rs), [successor supervision](../../crates/workers/rustok-artifact-node-agent/src/native_readiness/managed/launch.rs), [native stop guard](../../crates/libs/rustok-runtime/src/native_process/stop_guard.rs), [termination fixtures](../../crates/workers/rustok-artifact-node-agent/src/native_process/termination.rs), [Linux parent-death fixtures](../../crates/libs/rustok-runtime/src/native_process/parent_death.rs), [storage maintenance fixtures](../../crates/modules/rustok-modules/src/storage_process.rs), [Cargo authoring fixtures](../../crates/modules/rustok-modules/cli/src/cargo_process.rs). Cover combined stdout/stderr budget, inherited pipes after leader exit, expected leader status with live residual members, abrupt agent SIGKILL, spawning-thread exit, pre-arm reparent rejection, autonomous force after EOF, zero leader exit with surviving members, no signal after reap, unrelated group isolation, partial frame, cancelled host acknowledgement, same-expiry cap, live renewal, old-window handoff and held TCP connection expiry without supervisor polls.

### P-AUTHORING-INIT-CLEANUP-OWNERSHIP — Absent-path preflight is not deletion authority

- **Category:** filesystem ownership; **Dimensions:** concurrency, failure behavior.
- **Observed defect:** the init caller removed its target on any error, even
  when create-new lost a race to a different creator or the external Cargo
  process had not been conclusively stopped. The initial absence check did
  not establish rights to remove a later path.
- **Remediation:** leave partial-write cleanup to the owner materializer
  that successfully created the directory. Once the materializer returns
  success and an external command may run, retain the incomplete project
  on failure rather than recursively deleting by an unverified path.
- **Detection/regression:** `rg -n 'resolve_new_target|initialize_created_target|remove_dir_all' crates/modules/rustok-modules/cli/src/lib.rs`;
  [CLI initialization race test](../../crates/modules/rustok-modules/cli/src/lib.rs).

### P-RUST-ASYNC-TERMINATION-PROOF — Cancellation is not quiescence

- **Category:** Runtime and resource lifecycle. **Logic dimensions:** cancellation, completion, state integrity and side-effect ordering.
- **Failure:** Aborting an acceptor or dropping a JoinSet requests cancellation without joining admitted connections. Dropping a lease-watched process future can lose its owned child handle before termination and reaping are observed. Treating a forced or previously observed exit as clean drain can prematurely release an execution fence.
- **Canonical remediation:** Signal terminal withdrawal, close admission, join all admitted tasks, and retain join errors across repeated waits. Keep the child outside cancellable observation, request EOF only after the final authority check, explicitly terminate and wait on failure, and never turn forced/uncertain cleanup into a clean exit receipt. Direct-child settlement does not establish descendant or provider quiescence.
- **Cooperative build workspace fence:** An OS lock held by an async caller is
  released on cancellation before an abandoned process is necessarily settled.
  Persist an unresolved launch marker under that same lock before spawn; only
  timely ordinary settlement or proof of no launch clears it. Forced cleanup
  does not prove reusable shared outputs. Reject a nonempty marker even after
  the old OS lock is released, and reconcile actual processes and outputs before
  explicit recovery. [Local Cargo/Trunk workspace regressions](../../crates/utils/rustok-build/src/execution.rs).
- **Static build attempt evidence:** A create-only receipt can exist before
  its launcher exits or even while an interrupted child still writes outputs.
  Reserve one durable launch per exact claim/attempt before spawn, accept a
  receipt only after timely successful launcher settlement, and bind replay
  to the raw validated receipt digest. An interrupted attempt cannot rerun or
  delete its earlier workspace; a new owner claim receives a different path.
  [Launcher settlement regressions](../../crates/workers/rustok-static-distribution-worker/src/executor.rs).
- **Dynamic module build workspaces:** A duplicate delivery that removes a
  request-ID directory can erase an incumbent's live inputs and replace
  its output path. Reserve a create-only request/attempt directory before
  extraction; never clean an existing or externally started workspace
  on Drop. Only conclusively returned prelaunch errors may release their
  own reservation. Keep the validated terminal result in a synced,
  create-only bounded receipt bound to the request digest outside the job
  mount; replay exact results without new external work. Join optional
  stdin and aggregate stdout/stderr with non-reaping exit observation
  under the original deadline. A local receipt is neither distributed
  idempotency nor a remote-container stop proof.
  [Dynamic worker regressions](../../crates/workers/rustok-module-build-worker/src/runner.rs).
- **Build output identity and executable pins:** A metadata-before-path-read
  check permits symlink/FIFO/directory substitution or file growth. An
  artifact validator that rereads a mutable descriptor or passes a checked
  pathname to another tool can validate one object and publish another.
  Retain the original output directory descriptor before launch; use
  single-leaf no-follow opens, inspect inode type before I/O, reject links,
  bound actual bytes and recheck digest at every data boundary. Pass the
  verified component bytes over stdin and the sealed finalized descriptor
  value directly to publication. Pin deployment tool hashes at construction,
  readiness and immediately before invocation, binding remote receipt and
  local replay scope to the expected tool identity. This is not atomic
  exec-by-descriptor or proof of remote source/cache freeze.
  [Output regressions](../../crates/workers/rustok-module-build-worker/src/output.rs),
  [publication regressions](../../crates/workers/rustok-module-build-worker/src/artifact.rs).
  Detect: `rg -n 'symlink_metadata|fs::read|File::open|Command::new' crates/workers/rustok-module-build-worker/src`.
- **Signing cache and credential ceiling:** Releasing an async cache lock
  after dropping a child future does not establish that the old updater
  stopped. Take the cache generation out of the reusable slot before
  launch; only timely clean settlement may return it. Recheck the fixed
  executable and exact remaining credential lifetime after lock acquisition
  and staging; an original monotonic lease ceiling and sticky observed
  expiry prevent wall-clock rollback from restoring authority. Pipe EOF,
  non-reaping leader observation and final reap share one broker deadline.
  [Publication regressions](../../crates/utils/rustok-build-publication/src/signing.rs).
- **Independent verification window:** A new timeout per trust-root candidate
  or predicate can renew verification authority, and a signer identity
  shared by active and retiring roots cannot establish which root verified.
  Cap the actual retiring-root window by its exclusive expiry and the one
  original request deadline, check the exact root through evidence admission,
  and stop fallback on operational failure. Bound raw output and require
  structured signature evidence of the same OCI manifest after observed
  process settlement. Do not forward the worker's ambient environment,
  including listener secrets and CLI policy overrides: clear it and import
  only supported, explicitly selected deployment credential/trust inputs.
  Isolate the updater in a create-private (0700) cache directory, take it
  out of the reusable slot before launch, and restore only after timely
  successful process settlement. The original deadline includes lock wait.
  This is not whole-tree or provider isolation. Detect with
  `rg -n 'env_clear|TUF_ROOT|cache.take|trust_home.lock' crates/workers/rustok-verification-worker/src`.
  [Verification regressions](../../crates/workers/rustok-verification-worker/src/cosign.rs).
- **Detection:** Inspect `JoinSet::drop`, `JoinHandle::abort`, `kill_on_drop`, lost lease and `Child::wait` branches where callers publish a stop receipt or release launch authority.
- **Linux native group settlement:** A zero exit of the group leader is insufficient when adopted descendants still execute. Keep the original positive leader PID waitable using non-reaping status reads, validate its own group before signaling and inspect members before leader reap. Reject clean settlement on observed executing members; force cleanup only the verified group, never reuse a numeric PGID after reaping. A cancellation Drop can signal but cannot confirm completion. Cooperative process-group inspection is not proof of escaped descendants or Windows job containment.
- **Regression:** [Ingress](../../crates/workers/rustok-artifact-node-agent/src/native_readiness/managed/ingress.rs), [owned child termination](../../crates/workers/rustok-artifact-node-agent/src/native_process/termination.rs), [Linux group](../../crates/libs/rustok-runtime/src/native_process/group.rs). Exercise a live socket, terminal cancellation, repeated close failure, zero leader exit with a live residual member, unrelated group preservation and forced reaping; retain the fence for missing proof.

### P-RUST-DROP-BLOCKING — Keep destructors non-blocking and non-failing

- **Category:** Resource lifecycle. **Logic dimensions:** lifecycle and failure-path completeness.
- **Failure:** Drop cannot be async. Blocking I/O, thread::sleep, JoinHandle::join, block_on, or indefinite lock waits in a destructor can stall an executor or shutdown path. Panicking in Drop during an existing unwind can abort the process.
- **Canonical remediation:** provide explicit close/shutdown methods that return a result and can be awaited. Keep Drop as a short, best-effort, non-blocking fallback that does not panic.
- **Doctor detection:** a heuristic AST review candidate recognizes qualified standard blocking filesystem, sleep, park, join and lock calls, and qualified executor block_on, in conventional Drop::drop bodies. Nested closures, async blocks and items are excluded. One direct unqualified call to a qualifying private synchronous root-file helper with an explicit standard filesystem call is also reviewed, subject to the same bounded scope/shadowing controls as blocking I/O in async code. Actual duration and method receiver types are unresolved. Explicit panic sites are tracked separately by P-RUST-DROP-PANIC.
- **Regression:** verify explicit shutdown waits and reports failures, while dropping an unclosed value does not block an executor thread or panic.

Reference: [Rust API Guidelines — destructors](https://rust-lang.github.io/api-guidelines/dependability.html#c-dtor-block-c-dtor-fail).



### P-RUST-DROP-PANIC — Keep destructors free of explicit panic paths

- **Category:** Resource lifecycle. **Failure:** panicking in Drop can abort the process if another panic is already unwinding.
- **Canonical review:** report fallible cleanup through an explicit owner operation and avoid panicking in destructor fallback paths. Verify invariants and failure handling rather than suppressing diagnostics blindly.
- **Evidence:** [Rust destructor documentation](https://doc.rust-lang.org/std/ops/trait.Drop.html).

### P-RUST-REGEX-COMPILE-IN-LOOP — Reuse invariant compiled patterns

- **Category:** CPU and allocation. **Failure:** compiling an invariant regex on every iteration repeats compilation work.
- **Canonical review:** compile once at an appropriate lifecycle boundary when the pattern, configuration and failure semantics permit it.

### P-RUST-FLUSH-IN-LOOP — Review repeated writer flush boundaries

- **Category:** I/O batching. **Failure:** flushing on every iteration may defeat buffering and increase I/O or synchronization overhead.
- **Canonical review:** batch writes when the framing, latency and visibility contract allows it. Flush alone does not guarantee durable storage.

### P-RUST-UNBUFFERED-FILE-BYTES — Buffer byte iteration over files

- **Category:** I/O efficiency. **Failure:** direct Read::bytes over a standard File can perform a separate read for every byte.
- **Canonical review:** use BufReader or chunked reads when equivalent, preserving streaming and error semantics.

### P-RUST-INTERVAL-RECREATED-IN-LOOP — Preserve periodic timer state

- **Category:** Async timing. **Failure:** recreating an interval each iteration resets its cadence and may defeat periodic waiting.
- **Canonical review:** reuse an interval for periodic work, or explicitly select reset or one-shot behavior when intended.

### P-RUST-SEQUENTIAL-HTTP-GET — Review independent network waits before serializing them

- **Category:** Async scheduling. **Failure:** independent requests awaited in sequence can add their latencies rather than overlap waiting.
- **Canonical review:** use a shared client and bounded concurrency only where request ordering, error handling, cancellation and rate limits permit it. Distinct URLs do not prove independent remote effects.

### P-RUST-REPEATED-FILE-READ — Review invariant path reads inside repeated work

- **Category:** I/O and resource lifecycle. **Failure:** repeatedly opening or reading an unchanged file may add redundant I/O.
- **Canonical review:** reuse a handle or immutable snapshot where freshness, cursor and file replacement semantics allow it. Preserve intentional polling and reloading.

### P-RUST-FILE-SYNC-IN-LOOP — Review the cost and contract of durability boundaries

- **Category:** I/O and durability. **Failure:** repeated file synchronization may add latency to every iteration.
- **Canonical review:** batch only under an explicit crash-recovery and acknowledgement contract. Never weaken required durable writes as an optimization.

### P-RUST-FULL-STREAM-BUFFER — Bound reads that consume a stream until EOF

- **Category:** Resource bounds. **Failure:** reading a file or socket until EOF can consume unbounded memory or wait indefinitely for a peer to close.
- **Canonical review:** apply byte budgets, framing and suitable deadlines where the input can be large or untrusted. Retain full reads under proven external limits.
- **Additional source evidence:** a checked metadata length used as a Vec's initial capacity is not a bound on later reads. The narrow manual-loop observation tracks the same reader, metadata and accumulator, an EOF break and slice append without a visible running-byte check. Extra statements, a distinct reader, bounded-reader setup and digest-only loops are not promoted. This reports a review lead, not proof that the external input is unbounded.
- **Whole-file preflight evidence:** a qualified std/Tokio metadata length guard returning before a read on the same visible path does not constrain the bytes actually consumed by a later qualified whole-file helper or by the exact freshly opened local standard reader / empty Vec / UFCS read shape. The syntax check admits only adjacent returning metadata guards with a visible upper bound and a bounded predicate walk. Additional operations, different paths, opaque predicates, bounded take adapters and general stored readers remain outside this observation. Review owner-proven immutable or externally bounded inputs; no race or contract violation is inferred solely from this source shape.
- **Imported file preflight:** in a file-root function or impl method, recognize explicit root imports of `std::fs` (including grouped `fs::{self, ...}`), adjacent returning size/type guards on that same path, and either a direct propagated/returned `fs::read`/`read_to_string` result or the exact fresh-file/empty Vec/`read_to_end` method shape. The equivalent negated `metadata.file_type().is_file()` guard on the same metadata binding is recognized as a type check, not a size limit; the [Pages retained health packet](../../crates/modules/rustok-pages/src/provider_health_binding.rs) demonstrates full materialization before a late length check. A simple `u64` cast on the limit and a `Result` match returning unchanged metadata on success and returning from each error arm are admitted. Local item shadows, nested roots, unresolved aliases, arbitrary match results, intervening operations and bounded readers are excluded. Named local constants are not treated as imports.

- **Remote credential/trust file evidence:** the same rule recognizes the four canonical local file reads in [Vault and Kubernetes remote resolver adapters](../../crates/utils/rustok-secrets/src/remote.rs): the bound Vault Kubernetes service-account token, the Kubernetes resolver's own token path, and asynchronous/synchronous in-cluster CA loading. The exact qualified whole-file helpers or opened CA file / empty Vec / read-to-end block are recognized in the named owner methods; unrelated files, unknown owners, bounded helper or take-based readers and changed path/binding shapes are excluded. A constructor-selected credential path is not an enforced byte cap. Preserve owner-approved projected-volume symlink rotation and typed error/UTF-8 behavior; separately establish regular-file admission and maximum-plus-one rejection. This is a resource observation, not the tenant-controlled mount path containment rule and not proof of a deployed oversized credential.
- **Setup credential file evidence:** the same rule recognizes the [AI deployment Vault token configuration](../../crates/modules/rustok-ai/src/runtime_extensions.rs) and [installer local secret and dotenv reads](../../crates/utils/rustok-installer/src/secrets.rs). The exact owner functions consume qualified standard whole-file reads with mapped error propagation, bound token/file path or dotenv reference split. Unknown roots, explicit std shadows, alternate binding paths, conditional/generic functions and bounded helpers are excluded. Enforce a byte limit on the complete input before trimming a token or parsing a dotenv key; preserve UTF-8, newline semantics, explicit error propagation and operator-approved path/rotation behavior. This does not prove tenant path selection or require a single common numerical cap for different owners.

- **Host deployment YAML evidence:** the canonical [host startup loader](../../apps/server/src/host.rs) reads the operator-selected environment YAML with qualified Tokio read_to_string before parse_host_config. Recognize the adjacent immutable path constructed from config_dir and the environment YAML filename, direct propagated read and the same borrowed path/raw parser arguments in load_config. Alternate paths, conditional/generic functions, local item or competing Tokio root imports and bounded helpers are excluded. Strict schema validation and secret-redacted diagnostics do not constrain the input byte count; preserve these behaviors and reject oversized input before parsing. The bounded JWT keyring read in the same owner is not a match. This is not a tenant path or YAML parser exploit claim.

- **Server module manifest evidence:** review the six canonical local reads of composition and package TOML in [ManifestManager](../../apps/server/src/modules/manifest/mod.rs), [co-requisites](../../apps/server/src/modules/manifest/corequisites.rs), and [package validation](../../apps/server/src/modules/manifest/validation.rs). The exact same-path qualified std/Tokio whole-file operations are followed by TOML/co-requisite parsing, including the direct optional-package Result match forwarding the successful raw value. Recognize only the documented owner paths/functions and their local contract reexports, not arbitrary globs, competing roots, conditional/generic declarations, alternate paths, deferred bodies or bounded readers. Preserve required versus optional package missing/error handling, UTF-8, and package authority while enforcing actual bytes read before interpretation. These are local operator/package inputs; no tenant path injection or manifest exploit is inferred.

- **Object store whole-body evidence:** an inherent async method on a file-root struct with an explicit `rustok_storage::StorageRuntime` field (qualified or direct root import) and root `object_store::ObjectStoreExt` import initializes a local using the exact `self.<field>.objects.get(key).await?.bytes().await?` chain, allowing propagated error mapping at both calls. Direct locals in the method and in one immediate `for` body are recognized. The canonical [Modules upload completion](../../crates/modules/rustok-modules/src/data/upload.rs) also uses its parent's documented StorageRuntime/ObjectStoreExt reexports via `super::*`; Doctor recognizes this exact owner and method, not arbitrary wildcard modules. It rejects competing imports, unknown owners and over-budget import trees. The runtime owns an `Arc<dyn ObjectStore>`; `GetResult::bytes` materializes the selected object before a caller can check its actual contents. This is a resource-budget advisory, not proof that external bounds are absent. Ranged `get_opts`, streaming, unknown receivers, local item shadows, conditional roots, generic type shadows, nested/deferred bodies and unrelated module/glob imports are excluded. Review expected size and running byte bounds without changing version or integrity contracts.

### P-RUST-HTTP-FULL-BODY-BUFFER — Bound full HTTP response materialization

- **Category:** Resource bounds. **Failure:** fully consuming an untrusted response with bytes, text or json can accumulate excessive memory.
- **Canonical review:** enforce a response-byte budget while streaming unless an independent enforceable bound exists. Retain bounded full-body reads when appropriate.
- **Header preflight evidence:** in an async function or method, an initial returning `response.content_length().is_some_and(|length| length > limit)` guard on an explicitly typed `reqwest::Response` parameter does not bound the immediately following awaited `bytes`, `text` or `json` whole-body read. An absent length bypasses the guard; an after-read length check cannot prevent materialization. This narrow syntactic review does not resolve aliases, intervening operations or external size limits. Bounded chunk/stream accumulation is not a match.
- **Stored owner responses:** Doctor's existing rule also recognizes the historical Stripe `post_form`, artifact HTTP `invoke` and Automation HTTP step `execute` owners: a canonical local request builder is sent (or the artifact's built request is executed), the recognized response is inspected for status/headers/length, then immediately consumed with an awaited whole-body read. Unknown response uses, transfers, shadows and noncanonical request builders end the review. This does not generalize to arbitrary stored response types, aliases or control flow.
- **CAPTCHA provider responses:** the same rule recognizes the current `TurnstileVerifier` and `RecaptchaVerifier` in [Security's HTTP adapters](../../crates/modules/rustok-security/src/adapters/captcha.rs): file-local typed `reqwest::Client`, canonical inline production module and trait method, direct fixed HTTPS POST/form/send, then a stored response consumed through awaited `json`, `text` or `bytes`. A request timeout limits duration, not retained response bytes; a header length check alone also is not an enforced byte cap. Unrecognized client types, conditional alternatives, aliases, transfers, opaque response uses, bounded decoders or streaming chunk reads remain outside this selector. The observed provider timeout does not establish an actual response size or remote exploit.

### P-RUST-IO-ERROR-DISCARDED — Preserve filesystem error classification

- **Category:** Error semantics. **Failure:** converting an I/O Result directly with ok() erases permission, corruption, missing-file and other error distinctions. Defaulting a standard filesystem read/read_to_string to empty data can also turn a failed input into a persisted empty artifact.
- **Canonical review:** distinguish expected absence from other errors, or document the intentional best-effort boundary. Propagate required failures. The narrow direct qualified `std::fs::read_dir(...)?` (optional `map_err`) followed by `filter_map(Result::ok)` also hides per-entry I/O errors after successful directory opening; do not infer generic iterator types or warn on explicit error propagation. In actual build scripts the bounded selected-root single-use query additionally annotates the existing defaulted-read advisory when the same buffer reaches an explicit standard filesystem write. No duplicate warning; uncertain flow retains the ordinary read-failure advisory.

### P-RUST-EAGER-FALLBACK-ALLOCATION — Avoid eagerly allocating an unused fallback

- **Category:** Allocation and evaluation. **Failure:** unwrap_or evaluates its argument before selecting the present or fallback value. A formatted or preallocated buffer may be discarded unused.
- **Canonical review:** use the appropriate lazy unwrap_or_else closure when it preserves evaluation semantics. Keep eager expressions when their side effects or ordering are intentional.
- **Evidence:** [Rust Option unwrap_or](https://doc.rust-lang.org/std/option/enum.Option.html#method.unwrap_or).

### Curated Rust engineering anti-pattern inventory

This inventory consolidates established Rust ownership, performance, memory-layout,
concurrency, API-design, and unsafe-code review patterns from the Rust Performance
Book, Clippy, the Rustonomicon, the Rust Reference, the Rust API Guidelines, Tokio,
Serde, and relevant library documentation.

**Detection contract:** patterns in this inventory are `owner_review` by default.
The patterns explicitly listed in the Native Doctor AST detector scope below
are registered as `source` in `cargo xtask doctor coverage`. Adding an inventory
entry alone does not implement a detector. Clippy lint names below identify
existing upstream diagnostics; they are not automatically enabled or imported
by Doctor unless separately listed in the Rustc and Clippy diagnostics table.
A finding requires evidence from the owning type, workload, API contract, or
runtime behavior. These patterns are not blanket bans.

#### Ownership, borrowing, and zero-copy

### P-RUST-UNNECESSARY-CLONE — Do not deep-clone to work around ownership

- **Category:** Ownership and allocation. **Failure:** cloning a String, Vec, map, or other owning value solely to satisfy a borrow conflict can allocate and copy a potentially large object. Repeated clones can multiply memory traffic.
- **Canonical review:** first check whether the callee can borrow, whether ownership can be moved, whether the operation can be split into non-overlapping scopes, or whether a cheap shared handle is actually required. Keep a clone when independent ownership or snapshot semantics are part of the contract.
- **Evidence:** Clippy `redundant_clone`, `clone_on_copy`, and `iter_overeager_cloned`; [Rust Performance Book — heap allocations](https://nnethercote.github.io/perf-book/heap-allocations.html).

### P-RUST-UNNECESSARY-OWNED-CONVERSION — Avoid allocating owned data before an owned boundary

- **Category:** Ownership and allocation. **Failure:** calling `to_owned()`, `to_string()`, `to_vec()`, or an equivalent conversion before a consumer that only reads the value creates an unnecessary allocation or copy.
- **Canonical review:** keep `&str`, `&[T]`, `&Path`, or another borrowed representation through read-only work. Convert to owned data only at the boundary that must retain, mutate, or transfer it. This extends the narrower input-validation case already covered by `P-HOTPATH-ALLOC`.
- **Evidence:** Clippy `unnecessary_to_owned`; [Rust Performance Book — heap allocations](https://nnethercote.github.io/perf-book/heap-allocations.html).

### P-RUST-REDUNDANT-COW — Avoid immediate owned Cow round trips

- **Category:** Ownership and representation. **Failure:** constructing Cow::Owned and immediately calling into_owned adds a representation boundary without using a borrowed variant or clone-on-write behavior.
- **Canonical review:** use the original owned value directly when the wrapper supplies no required type constraint. Keep Cow for APIs that genuinely accept both borrowed and owned data.
- **Evidence:** [Rust standard Cow](https://doc.rust-lang.org/std/borrow/enum.Cow.html).

### P-RUST-REDUNDANT-REFCELL — Avoid immediate interior-mutability round trips

- **Category:** Ownership and interior mutability. **Failure:** constructing RefCell and immediately consuming it with into_inner does not use its dynamic borrow checking or shared mutation contract.
- **Canonical review:** use the original value directly when the wrapper supplies no required type constraint. Keep RefCell when shared-reference mutation is part of the ownership model.
- **Evidence:** [Rust standard RefCell](https://doc.rust-lang.org/std/cell/struct.RefCell.html).

### P-RUST-REDUNDANT-PIN — Avoid immediate safe pinning round trips

- **Category:** Pinning and representation. **Failure:** wrapping a pointer using safe Pin::new and immediately consuming it with Pin::into_inner does not use a pinned operation.
- **Canonical review:** use the pointer directly when no intentional Unpin requirement or type constraint is needed. Do not remove pinning from address-sensitive values or futures that depend on it.
- **Evidence:** [Rust standard Pin](https://doc.rust-lang.org/std/pin/struct.Pin.html).

### P-RUST-IDENTITY-CONVERSION — Avoid explicitly identical primitive conversions

- **Category:** Type conversion. **Failure:** a primitive From call on an explicitly identical primitive literal introduces a conversion boundary that does not change the value or its type.
- **Canonical review:** use the typed literal directly when no explicit conversion contract is required. Do not infer identity for conversions of unresolved expressions.
- **Evidence:** [Rust standard From](https://doc.rust-lang.org/std/convert/trait.From.html).

### P-RUST-OWNED-ARGUMENT-NOT-CONSUMED — Borrow arguments that the function does not consume

- **Category:** API ownership. **Failure:** a function takes a large owned value, uses it only for inspection, and drops it on return. Callers may have to clone or surrender ownership unnecessarily.
- **Canonical review:** prefer `&T`, `&mut T`, or slices when the function does not need ownership. Keep by-value arguments when the function consumes the value, needs to store it, or deliberately accepts flexible owned inputs.
- **Evidence:** Clippy `needless_pass_by_value` and `large_types_passed_by_value`; [Rust API Guidelines — caller decides where to copy](https://rust-lang.github.io/api-guidelines/flexibility.html#caller-decides-where-to-copy-and-place-data-c-caller-control).

### P-RUST-REFERENCE-COUNTING-OVERUSE — Use Rc and Arc only for genuine shared ownership

- **Category:** Ownership and concurrency. **Failure:** wrapping single-owner or short-lived values in `Rc` or `Arc` adds a heap allocation and reference-count bookkeeping without providing a needed sharing contract. Hot shared reference counts can themselves become contended cache-coherence traffic.
- **Canonical review:** prefer moves and borrows for single ownership. Use `Rc` for genuinely shared single-threaded ownership and `Arc` for genuinely shared cross-thread ownership. Remember that cloning an `Arc` is shallow and increments a reference count; it is not equivalent to deep-cloning the inner value.
- **Evidence:** [Rust Performance Book — heap allocations](https://nnethercote.github.io/perf-book/heap-allocations.html); [Tokio — shared state](https://tokio.rs/tokio/tutorial/shared-state); [Pragmatic Rust Guidelines — avoid needless indirection](https://microsoft.github.io/rust-guidelines/guidelines/performance/#nested-type-hierarchies-should-avoid-needless-indirection-m-avoid-indirection).

### P-RUST-UNNECESSARY-BOXING — Avoid redundant heap indirection

- **Category:** Memory layout and allocation. **Failure:** `Box<Vec<T>>`, `Box<String>`, or `Vec<Box<T>>` can add an allocation or pointer indirection when the collection or owning container already provides heap storage.
- **Canonical review:** use the direct value unless indirection is required for recursive types, dynamic dispatch, stable address/pinning, large-variant size control, or an explicit ownership boundary. Do not mechanically remove boxes from those valid designs.
- **Evidence:** Clippy `box_collection` and `vec_box`; [Rust Performance Book — heap allocations](https://nnethercote.github.io/perf-book/heap-allocations.html).

### P-RUST-ZERO-COPY-OPPORTUNITY — Preserve borrowed input when the format and lifetime permit it

- **Category:** Parsing and data movement. **Failure:** parsers and deserializers copy strings or byte slices into owned buffers even when the input remains alive and the output could safely borrow from it. Cloning an entire JSON Value into from_value also copies fields that the returned type may never read; selecting and cloning an optional nested field or cloning the same whole-value fallback can have the same cost.
- **Canonical review:** consider borrowed output types, Serde `Deserialize<'de>`, `#[serde(borrow)]`, `Cow`, and sliceable shared byte buffers such as `Bytes`. Zero-copy is not universally possible: stream readers cannot lend stable input slices, escaped values may need transformation, and the output must not outlive its input. For a cloned JSON input, move the original when no longer needed or review borrowed Value deserialization if equality of accepted output and rejection behavior is established; owned output may still allocate and custom visitors may differ.
- **Evidence:** [Serde — deserializer lifetimes](https://serde.rs/lifetimes.html); [Bytes — cheaply cloneable and sliceable buffers](https://docs.rs/bytes/latest/bytes/struct.Bytes.html).

### P-RUST-ZERO-COPY-RETENTION — Do not retain a huge backing buffer for a tiny long-lived slice

- **Category:** Memory retention. **Failure:** a small view into a reference-counted buffer can keep the entire backing allocation alive long after the rest of the data is no longer needed.
- **Canonical review:** compare retained-buffer size and lifetime with the cost of copying the small surviving region. Copying a small long-lived field can be better than retaining a very large network frame or file buffer. Keep zero-copy when the backing storage is shared or short-lived enough that retention is cheaper.
- **Evidence:** [Bytes — shared backing storage and slicing](https://docs.rs/bytes/latest/bytes/struct.Bytes.html); [Rust Performance Book — heap allocations](https://nnethercote.github.io/perf-book/heap-allocations.html).

### P-RUST-LIFETIME-ESCAPE-HACK — Do not leak or widen lifetimes to silence ownership errors

- **Category:** Ownership and memory safety. **Failure:** using `Box::leak`, an unnecessary `'static` bound, or a lifetime cast to make a borrow checker error disappear can turn a local ownership problem into permanent memory retention or an invalid reference.
- **Canonical review:** redesign the owner/borrower relationship, return a value tied to its input lifetime, move owned data into the task that needs it, or use a genuinely process-lifetime allocation only when that lifetime is part of the design. Unsafe lifetime extension belongs under a separate proof of validity.
- **Evidence:** [Rustonomicon — unbounded lifetimes](https://doc.rust-lang.org/nomicon/unbounded-lifetimes.html); [Serde — lifetime bounds](https://serde.rs/lifetimes.html).

#### Allocations, collections, and memory layout

### P-RUST-JSON-CLONE-FOR-STATUS — Review JSON clones used only for deserialization status

- **Category:** Allocation and copying. **Failure:** `serde_json::from_value::<T>(value.clone()).is_ok()` (or `is_err()`) duplicates the input before deserializing and reduces the result to a boolean.
- **Canonical review:** measure on accepted and rejected inputs. Borrowed deserialization may avoid copying unconsumed data, but it can allocate for the output and may call different methods on a custom Serde visitor. Preserve the same accepted input and failure behavior; do not mechanically change deserializers or replace parsing with an object-shape check.
- **Evidence:** [serde_json::from_value](https://docs.rs/serde_json/latest/serde_json/fn.from_value.html) consumes a `Value`; [Serde's deserializer contract](https://serde.rs/impl-deserialize.html) distinguishes the visitor callbacks.

### P-RUST-CLONE-BEFORE-FILTER — Clone only accepted values when equivalent

- **Category:** Ownership and data movement. **Failure:** cloning an optional borrowed JSON Value before a kind predicate duplicates rejected objects, arrays or strings. Iterator-only eager cloning is covered by default Clippy.
- **Canonical review:** filter the borrowed Option before cloning its accepted value when the predicate is a pure JSON kind query; preserve the required independent owned result. Copying trivial values is not assumed costly.
- **Evidence:** [Rust Option::cloned](https://doc.rust-lang.org/std/option/enum.Option.html#method.cloned); verified compiler overlap register.

### P-RUST-COUNT-FOR-EXISTENCE — Short-circuit existence checks where possible

- **Category:** Iterator consumption. **Failure:** using count only to compare with zero may traverse elements that an existence check could skip.
- **Canonical review:** use next or any where appropriate, preserving exhaustion and side effects.
- **Evidence:** [Rust Iterator::any](https://doc.rust-lang.org/std/iter/trait.Iterator.html#method.any).

### P-RUST-CHAR-COUNT-FOR-LIMIT — Avoid a full Unicode count just to test a maximum

- **Category:** String traversal. **Failure:** `text.chars().count() > N` scans the full string even if it is already beyond the allowed scalar count.
- **Canonical review:** preserve the scalar limit. A byte length at most `N` fits; more than `4 * N` bytes cannot fit. Use overflow-safe bounds and check ambiguous lengths with scalar counting or bounded traversal. Measure near-limit inputs before assuming a bounded traversal is faster.
- **Evidence:** [Rust str::chars](https://doc.rust-lang.org/std/primitive.str.html#method.chars) and [char::len_utf8](https://doc.rust-lang.org/std/primitive.char.html#method.len_utf8).

### P-RUST-REDUNDANT-WHITESPACE-ADAPTER — Do not re-normalize whitespace tokens

- **Category:** Iterator transformations. **Failure:** a nonempty filter after a standard whitespace split cannot remove any tokens; trimming a token of the Unicode split cannot alter it.
- **Canonical review:** keep the existing split method and remove only adapters made redundant by that standard iterator. Arbitrary delimiter splits can yield empty or padded tokens; ASCII splitting does not imply Unicode trimming is redundant.
- **Evidence:** [Rust Unicode whitespace splitting](https://doc.rust-lang.org/stable/std/primitive.str.html#method.split_whitespace) and [ASCII whitespace splitting](https://doc.rust-lang.org/stable/std/primitive.str.html#method.split_ascii_whitespace).

### P-RUST-REPEATED-SORT — Avoid repeated sorting without an intervening need

- **Category:** Collection processing. **Failure:** consecutive sorts can repeat comparisons and reorder equal elements unnecessarily.
- **Canonical review:** retain a single sort when the order and comparator contract allow it. Do not assume comparator purity.

### P-RUST-SORT-FOR-EXTREMUM — Avoid full ordering solely to select an extremum

- **Category:** Algorithmic cost. **Failure:** sorting all elements just to consume one endpoint can do more work than selecting the minimum or maximum directly.
- **Canonical review:** use an extremum iterator consumer when it preserves comparison behavior, tie selection and drop order.

### P-RUST-JSON-ROUND-TRIP — Avoid unnecessary JSON representation boundaries

- **Category:** Data transformation. **Failure:** serializing and immediately deserializing through JSON can allocate and change representation or validation behavior.
- **Canonical review:** use typed conversions when they preserve semantics; retain serialization where it is part of the contract.

### P-RUST-STRING-REBUILD-IN-LOOP — Avoid rebuilding accumulated string prefixes

- **Category:** Allocation and copying. **Failure:** repeatedly formatting a new string containing the previous accumulated prefix can recopy all previous content.
- **Canonical review:** append directly to an owned buffer when formatting, aliasing and evaluation semantics permit it.

### P-RUST-INTERMEDIATE-COLLECT — Avoid materializing an intermediate collection without a consumer need

- **Category:** Allocation and iteration. **Failure:** collecting an iterator into a temporary Vec or map only to count, search, fold, join string slices, or immediately iterate it again adds allocation and memory traffic.
- **Canonical review:** use iterator consumers such as `count`, `any`, `find`, `fold`, or a fused iterator chain when they preserve the intended semantics. Keep materialization when it is needed for reuse, stable ordering, ownership, mutation, or an API boundary.
- **Fixed-count splits:** when a delimiter split is collected just before checking a fixed part count, the implementation can retain every part of an input it will reject. If an iterator suffices, inspect only as far as the largest accepted count plus one. Preserve the delimiter, empty final segments and all subsequent validation.
- **JSON byte-count evidence:** a qualified `serde_json::to_vec` or `serde_json::to_string` directly consumed by `.map(|bytes| bytes.len())`, `.map_or(fallback, |bytes| bytes.len())`, or `?.len()` (with optional `map_err` before `?`) allocates encoded bytes that are never otherwise read. Review `serde_json::to_writer` with an overflow-checked counting writer; a limit-aware writer may also stop early when only a size ceiling matters. Preserve serialization and fallback/error semantics. A named buffer subsequently written, hashed, decoded or otherwise reused is not this shape.
- **Named JSON size guard:** an immutable local initialized by qualified `serde_json::to_vec(...)?` or `serde_json::to_string(...)?` (optionally with preceding `map_err`) immediately followed by a returning `buffer.len() > limit` guard, also as one direct operand of `||`, is a review candidate only if the remaining lexical block is fully assessed and every visible buffer use is a direct zero-argument `len`. The review is limited to 32 suffix statements and 512 visit units, with bounded child lists. Data reuse, shadowing, conditional or unsupported syntax, deferred execution, unknown macros and exhaustion withhold the finding. Conventional literal-only `format!` messages are admitted only when their decoded literal cannot capture the buffer name; explicit formatting arguments remain unassessed. This does not resolve macro identity or establish allocator costs.
- **Named checked JSON byte count:** the same ID admits an immutable qualified `to_vec`/`to_string` local with propagated error, immediately consumed by `u64::try_from(buffer.len()).map_err(...)` in a direct function/method return or a propagated local declaration, including a direct for-loop body. A selected-root single-use origin query requires that exact binding and one modeled occurrence. The bounded lexical suffix review (32 statements/512 visit units) rejects any non-length use, shadowing, implicit captures, unknown macros and incomplete syntax; for this shape only, plain typed bindings, simple type arguments, local closure bodies and explicit conventional `vec!` tokens may be assessed when they cannot consume that buffer. Nested macro invocations and raw-identifier references with the same spelling are excluded. Review counting serialization while preserving the checked conversion and error contracts; don't remove materialization when the bytes are independently used.
- **Named casted JSON size guard:** the same ID additionally reviews a propagated immutable JSON buffer with an adjacent returning `buffer.len() as u64 > local.field` guard, provided the shared selected-root query identifies the exact initializer and one modeled length use, and the bounded remaining scope does not reuse the bytes. Cast and comparison operands are evaluated in order in the CFG; both conversion and overloaded comparison effects remain opaque. Only this admitted suffix may account for explicit qualified `serde_json::json!` tokens without the binding name, nested macros, or implicit captures. Existing uncast guard and checked conversion modes are unchanged. Preserve the exact conversion, error precedence and byte limit; do not assume early termination of serialization is behavior-equivalent.
- **JSON digest evidence:** a qualified `serde_json::to_vec(...)?` (optional preceding `map_err`) used directly as an argument to `sha2::Sha256::digest`, or moved from an adjacent immutable local into that digest at a top-level function/method return boundary, materializes bytes whose only visible consumer is the hash. A bare `Sha256::digest` requires a direct root `use sha2::Sha256` or `use sha2::{..., Sha256}`. The narrow return wrappers include `Ok`, `hex::encode`, conventional two-argument `format!` and digest iterator-to-hex formatting. Local item shadows, shadowing generics, conditional/test contexts, nested roots, arbitrary macro/wrapper forms, borrowed or separately reused buffers and unresolved aliases are excluded. Review serializing the **same** value with the **same** serializer representation into a writer that updates SHA-256; finalize only after successful serialization. Verify exact canonical bytes, digest and serialization error parity; do not alter ordering, custom serialization, domain separation or receipt semantics.
- **Stateful JSON digest evidence:** the same native ID also admits an immutable propagated `to_vec` local, adjacent fresh imported `Sha256::new()` mutable binding, optional single literal or unshadowed root byte-string constant domain update, direct move into `update(buffer)`, and immediate `Ok(hex::encode(hasher.finalize()))` (or exact `sha256:{}` formatting). Only these selected function/method roots receive bounded shared CFG, reaching-definition and solver analysis. The query requires one modeled binding occurrence, its exact declaration origin and no unknown pre-sink consumer; exact constructor and prefix calls alone are accounted for. Reuse, local item shadows, optional roots, arbitrary prefix expressions, unknown post-update code, hidden format captures and budget exhaustion withhold this advisory. Review the original bytes, prefix, error and finalization contract; this is not type resolution or a source rewrite.
- **Inline stateful and named digest result:** the same stateful suffix recognizer also accepts an immediate qualified `to_vec(...)?` argument to `update` after the fresh constructor and optional single domain prefix, immediately followed by exact finalization. No local-origin analysis is necessary for the inline value. A separate adjacent immutable digest binding `let digest = Sha256::digest(bytes);` followed by the known return wrappers has the same shared single-use origin proof as the named stateful input. The original buffer must be moved, never borrowed or independently retained; local items, conditional roots, unrelated tail statements, shadowing and unsupported wrappers are excluded. Preserve the digest bytes, domain prefix and error outcome, including caller-visible fingerprint formatting. No native duplicate of Clippy `format_collect`: formatting the 32-byte digest is separate from allocating the full serialized document.
- **File-local digest helper:** a propagated immutable JSON buffer with an adjacent `Ok(helper(&buffer))` return is admitted only when one private unconditional synchronous file-root helper has the exact `&[u8] -> String` SHA-256/hex body (direct hex encoding or exact lowercase byte formatting), no other statements or transitive calls. The selected call must have an unbound bare callee in root-relative binding analysis, and the exact one modeled shared borrow of the original buffer. A parameter/local callable/unknown binding, local item, cfg, custom or deferred helper, qualified imported helper, reuse, or exhausted work withholds the observation. Unbound excludes lexical shadows; it is not a general item-resolution proof. Review streaming without modifying unrelated helper callers or changing bytes, formatting, or errors; do not duplicate Clippy's format_collect on the fixed-size digest.
- **Evidence:** [Clippy `needless_collect`](https://rust-lang.github.io/rust-clippy/master/index.html#needless_collect).

### P-RUST-LITERAL-REPLACE-CHAIN — Review repeated whole-string allocations

- **Category:** String traversal and allocation. **Failure:** a chain of standard `str::replace` calls constructs a fresh owned string at each pass, even when a nonempty input has no matching pattern.
- **Canonical review:** measure the cost on representative inputs. Keep the replacement order and cascading behavior. Distinct replacement strings alone do not prove that the passes can be merged.
- **Evidence:** [Rust str::replace](https://doc.rust-lang.org/stable/std/primitive.str.html#method.replace). Clippy's [collapsible_str_replace](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#collapsible_str_replace) addresses a different same-replacement shape.

### P-RUST-REPEATED-FILTER-NORMALIZATION — Normalize stable query text once per filter pass

- **Category:** String traversal and allocation. **Failure:** trimming and lowercasing the same captured text in a per-item predicate repeats work and builds a temporary owned string each time.
- **Canonical review:** check that the option is stable and these are standard string methods. Compute or lazily cache the same normalized term once per pass when it preserves Unicode versus ASCII handling, absence and empty-string behavior, and lazy evaluation.
- **Evidence:** [Rust Unicode lowercasing](https://doc.rust-lang.org/stable/std/primitive.str.html#method.to_lowercase) and [ASCII lowercasing](https://doc.rust-lang.org/stable/std/primitive.str.html#method.to_ascii_lowercase). Clippy's [manual_ignore_case_cmp](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#manual_ignore_case_cmp) covers equality comparisons, not this per-item normalization.

### P-RUST-STRING-FORMAT-ALLOCATION — Avoid allocating a temporary String just to append it

- **Category:** Allocation and formatting. **Failure:** `push_str(&format!(...))` or `s += &format!(...)` creates a temporary String before appending its bytes to an existing String.
- **Canonical review:** use `write!` with `std::fmt::Write`, direct `push_str`/ `push`, or a pre-sized destination where appropriate. Preserve ordinary `format!` when a new owned String is actually the required result.
- **Evidence:** compiler-owned, opt-in Clippy `format_push_string` imported from Cargo JSON. The native matcher is retired; see the verified overlap register. [Rust Performance Book — heap allocations](https://nnethercote.github.io/perf-book/heap-allocations.html).

### P-RUST-UNPLANNED-COLLECTION-GROWTH — Reserve capacity when a trustworthy bound is already known

- **Category:** Allocation. **Failure:** repeatedly growing a Vec, String, HashMap, or HashSet despite already knowing the expected or maximum item count can cause avoidable reallocations and copies.
- **Canonical review:** use `with_capacity` or `reserve` when an accurate count or reasonable bound is available. Do not guess a large capacity, call `reserve_exact` reflexively, or reserve merely to silence a performance review; speculative over-allocation also consumes memory.
- **Evidence:** [Rust Performance Book — heap allocations](https://nnethercote.github.io/perf-book/heap-allocations.html); [std::collections capacity guidance](https://doc.rust-lang.org/std/collections/index.html); [Vec capacity and reserve](https://doc.rust-lang.org/std/vec/struct.Vec.html).


### P-RUST-REUSE-HOT-ALLOCATIONS — Reuse caller-owned buffers across repeated work

- **Category:** Allocation rate and API design. **Failure:** allocating a fresh Vec, String, or scratch buffer for every item in a hot loop can create allocator contention and memory churn even when the previous buffer could be cleared and reused.
- **Canonical review:** expose or retain reusable output buffers where the lifecycle permits it; clear and refill them, or use a bounded arena for deeply nested short-lived allocations when profiling justifies it. Avoid introducing a global pool without a clear ownership, capacity, and contention policy.
- **Evidence:** [Pragmatic Rust Guidelines — reuse allocations](https://microsoft.github.io/rust-guidelines/guidelines/performance/#reuse-allocations-where-possible-m-mem-reuse); [Rust Performance Book — heap allocations](https://nnethercote.github.io/perf-book/heap-allocations.html).

### P-RUST-SMALLVEC-OVERUSE — Do not replace every Vec with inline-capacity storage

- **Category:** Collection layout and stack footprint. **Failure:** SmallVec can avoid allocations for short collections, but its inline capacity increases the size of every value and containing struct; large inline capacities can increase copies, stack use, and cache pressure.
- **Canonical review:** use allocation profiles and observed length distributions to choose inline capacity. Keep Vec when most values exceed the inline capacity, the containing type is widely instantiated, or the extra inline storage costs more than the saved allocations.
- **Evidence:** [Rust Performance Book — short Vecs and SmallVec trade-offs](https://nnethercote.github.io/perf-book/heap-allocations.html).

### P-RUST-ALLOCATING-TELEMETRY-HOTPATH — Keep per-item logging and telemetry allocation-aware

- **Category:** Observability and throughput. **Failure:** eagerly formatting messages, serializing large debug payloads, or constructing allocated strings for every item in a hot loop can make diagnostics a material part of the workload.
- **Canonical review:** prefer structured/lazy fields, stable identifiers, sampling, aggregation, and batch-level events. Preserve detailed per-item telemetry where it is required for audit or correctness, but measure its cost and avoid eagerly building a formatted String when the logger can defer formatting.
- **Evidence:** [Pragmatic Rust Guidelines — telemetry overhead](https://microsoft.github.io/rust-guidelines/guidelines/performance/#library-telemetry-does-not-tank-performance-m-log-overhead); [Pragmatic Rust Guidelines — hot paths](https://microsoft.github.io/rust-guidelines/guidelines/performance/#identify-profile-optimize-the-hot-path-early-m-hotpath).

### P-RUST-REPEATED-SHRINK-TO-FIT — Do not shrink reusable collections in a hot loop

- **Category:** Allocation and memory churn. **Failure:** repeatedly calling `shrink_to_fit` or equivalent after small removals can cause reallocations, copying, and allocator churn when the collection is about to grow again.
- **Canonical review:** retain capacity for reusable buffers and shrink only at a genuine lifecycle boundary when releasing memory is more valuable than reuse. The standard library does not automatically shrink collections after removals.
- **Evidence:** [Vec — shrink behavior](https://doc.rust-lang.org/std/vec/struct.Vec.html); [std::collections — capacity and shrinking](https://doc.rust-lang.org/std/collections/index.html).

### P-RUST-LINKEDLIST-LOCALITY — Do not choose LinkedList for ordinary sequential storage

- **Category:** Data structures and cache locality. **Failure:** a linked list adds per-node allocation, pointer chasing, and poor spatial locality. Its constant-time insertion/removal claims do not account for traversal and cache costs.
- **Canonical review:** prefer `Vec` for contiguous sequences and `VecDeque` for queue/deque workloads unless frequent node splicing or another measured requirement justifies LinkedList.
- **Evidence:** Clippy `linkedlist`; [std::collections::LinkedList](https://doc.rust-lang.org/std/collections/struct.LinkedList.html).

### P-RUST-VEC-FRONT-REMOVE — Avoid repeated front removal from a Vec

- **Category:** Algorithmic complexity and locality. **Failure:** repeated `remove(0)` or `insert(0, ...)` shifts the remaining elements and can turn a queue-like workload into quadratic work.
- **Canonical review:** use `VecDeque` for repeated front/back queue operations, or maintain a cursor/range over a Vec when consumed prefixes need not be physically removed immediately.
- **Evidence:** [std::collections operation costs](https://doc.rust-lang.org/std/collections/index.html); [VecDeque](https://doc.rust-lang.org/std/collections/vec_deque/struct.VecDeque.html).

### P-RUST-SLICE-MEMBERSHIP-IN-LOOP — Review repeated linear membership scans

- **Category:** Algorithmic cost. **Failure:** repeated slice membership checks can scan a sequence for every query.
- **Canonical review:** consider an appropriate reusable membership index for large workloads. Preserve equality, freshness, memory limits and small-input performance.
- **Growing ordered dedup evidence:** the adjacent fresh Vec / negated contains(&item) / push(item) loop, including the witnessed second Vec receiving the original while the membership Vec receives its clone, can compare every distinct pair. The narrow syntax check excludes fixed literal arrays/ranges, unknown loop bodies, different operands and indexed collections. Review actual cardinality, first-occurrence order, generic Eq/Hash/Clone semantics and small workloads before changing the algorithm. No unconditional rewrite.

### P-RUST-LINEAR-MEMBERSHIP-FILTER — Review nested membership work during filtering

- **Category:** Collection processing. **Failure:** filtering one sequence with a linear membership test over another can require work proportional to their length product.
- **Canonical review:** consider a set or other suitable index if ordering, duplicates, equality and update semantics allow it.

### P-RUST-REPEATED-LINEAR-LOOKUP — Review per-item searches of the same captured collection

- **Category:** Algorithmic cost. **Failure:** a mapping or filter-mapping closure, or an ordinary for loop, runs `iter().find()` over a captured collection for each outer key; a direct iterator filter may likewise repeat an `iter().any()` key membership search. Mapping an optional field to its position through a repeated captured-collection search also multiplies the input sizes. With standard slice or Vec iterators this can compare every pair when keys fail to match.
- **Canonical review:** measure the actual cardinality before adding an index. Preserve the first match for duplicate keys, missing-key semantics and outer output order. Linear search is often simpler and cheaper for a small input.
- **For-loop evidence:** admit up to three consecutive leading local searches (optionally after an adjacent returning rejection guard), with a plain named iteration source and a captured local or one named collection field. Keys may be simple local/field paths up to two fields or one zero-argument accessor; a single equality or `&&` of two paired equalities must compare the inner and outer items. Already introduced local names, arbitrary method arguments, index expressions, OR predicates and nonleading searches remain unassessed. Accessor purity, receiver type, collection stability and key semantics are not resolved; preserve them before choosing an alternative.
- **Filter evidence:** direct iter/into_iter/keys followed by a unary filter whose expression-only predicate is a leading, optionally negated any() search (or the first side of &&). Require a distinct captured local, a paired equality with a field projection or dereference, and no arbitrary predicate or intervening statements. Simple same-reference scalar equality is left to compiler review; the witnessed projected and reference-level cases are not covered by pinned Clippy. Do not infer receiver types, cardinality, or predicate purity.
- **Evidence:** [Iterator::find](https://doc.rust-lang.org/stable/std/iter/trait.Iterator.html#method.find) short-circuits on the first match; Clippy's [manual_find](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#manual_find) lint rewrites a loop into a find, not repeated searches into indexed lookups.

### P-RUST-CLONE-BEFORE-SEARCH — Avoid cloning an entire collection before a short-circuiting search

- **Category:** Ownership and iteration. **Failure:** cloning an owned collection before searching may allocate and copy elements that will never be examined.
- **Canonical review:** search by reference and clone only the selected value where equivalent; preserve snapshots, predicate and destructor behavior.

### P-RUST-ALLOCATING-SORT-KEY — Review repeated allocation in sort key evaluation

- **Category:** Sorting cost. **Failure:** converting each key to a String during sorting may repeat formatting and allocation work.
- **Canonical review:** consider borrowed keys or cached/precomputed keys when they preserve ordering, stability and memory budgets. A string accessor returning a static string can be used without repeatedly allocating an owned String; verify its actual type and ordering. The native check does not classify arbitrary field clones as allocations.

### P-RUST-LINEAR-DEDUP-LOOP — Review linear membership checks during deduplication

- **Category:** Algorithmic cost. **Failure:** checking a growing linear output collection before each push can require quadratic work.
- **Canonical review:** use a separate membership index for larger inputs where first-occurrence order and equality remain correct; avoid unnecessary indexing for small bounded collections.

### P-RUST-HASHMAP-DOUBLE-LOOKUP — Use the entry API instead of repeating a key lookup

- **Category:** Collection efficiency. **Failure:** `contains_key` followed by `insert`, or a separate lookup followed by insertion, can hash and probe the same key twice.
- **Canonical review:** use `entry`, `or_insert_with`, or the value returned by `insert` when the operation's semantics match. Preserve separate operations when their intervening behavior or borrow requirements are intentional.
- **Evidence:** Clippy `map_entry`; [Rust API Guidelines — expose intermediate results](https://rust-lang.github.io/api-guidelines/flexibility.html#functions-expose-intermediate-results-to-avoid-duplicate-work-c-intermediate).

### P-RUST-HASHER-SECURITY-TRADEOFF — Do not trade HashDoS resistance for speed without a trust boundary

- **Category:** Hashing and security. **Failure:** replacing the standard HashMap hasher with a faster but weaker algorithm for attacker-controlled keys can expose collision-based denial-of-service behavior.
- **Canonical review:** change hashers only after profiling demonstrates hashing is a bottleneck and the key source/trust boundary is understood. Use a collision-resistant hasher for untrusted keys; a faster hasher may be reasonable for trusted internal data.
- **Evidence:** [Rust Performance Book — hashing](https://nnethercote.github.io/perf-book/hashing.html).

### P-RUST-LARGE-ENUM-VARIANT — Review oversized enum variants against their runtime distribution

- **Category:** Type size and memory traffic. **Failure:** an enum's size is determined by its largest variant, so a rarely used large payload can inflate every value, collection, and move of that enum.
- **Canonical review:** inspect actual variant frequency, allocation cost, cache pressure, and copy/move hot paths before boxing a payload or moving it to an arena. Boxing can make the common representation smaller but adds indirection and allocation.
- **Evidence:** Clippy `large_enum_variant`; [Rust Performance Book — type sizes](https://nnethercote.github.io/perf-book/type-sizes.html).

### P-RUST-LARGE-STACK-ALLOCATION — Bound large stack allocations

- **Category:** Stack and resource safety. **Failure:** large local arrays or large temporary values can exceed thread stack limits, particularly on worker threads with smaller stacks or under deep call chains.
- **Canonical review:** use bounded buffers, heap-backed storage, chunking, or caller-provided scratch space when the size is large or input-dependent. Do not heap-allocate every small array without evidence.
- **Evidence:** Clippy `large_stack_arrays`; [Rust Performance Book — type sizes](https://nnethercote.github.io/perf-book/type-sizes.html).

### P-RUST-STRUCT-LAYOUT-PADDING — Measure type padding instead of guessing field layout

- **Category:** Memory layout. **Failure:** padding and oversized fields can increase the size of frequently allocated or copied structs. Conversely, source field order is not a portable layout guarantee for the default Rust representation.
- **Canonical review:** measure `size_of`, alignment, allocation counts, and hot-path copy traffic. Optimize field order only when the representation guarantees that order, such as an applicable `repr(C)` contract. Do not add `repr(C)` merely as a speculative optimization or rely on an undocumented layout.
- **Evidence:** [Rust Reference — type layout](https://doc.rust-lang.org/reference/type-layout.html); [Rust Performance Book — type sizes](https://nnethercote.github.io/perf-book/type-sizes.html).

### P-RUST-FALSE-SHARING — Separate independently written hot data when measurements show cache-line contention

- **Category:** Concurrency and cache coherence. **Failure:** independent atomics or counters updated by different cores can occupy the same cache line. Coherence invalidations then cause false sharing despite the fields being logically independent.
- **Canonical review:** profile cache contention first. Where confirmed, isolate hot fields or use a target-aware wrapper such as Crossbeam `CachePadded`. Cache-line size and prefetch behavior are architecture-dependent; do not hardcode one universal padding size.
- **Evidence:** [Crossbeam CachePadded](https://docs.rs/crossbeam/latest/crossbeam/utils/struct.CachePadded.html); [Rust Performance Book — profiling](https://nnethercote.github.io/perf-book/profiling.html).

### P-RUST-OVERALIGNMENT — Do not pad or over-align every object speculatively

- **Category:** Memory layout and cache utilization. **Failure:** applying `repr(align(...))` or cache-line padding indiscriminately increases object size, allocator pressure, and cache footprint, and can make overall performance worse.
- **Canonical review:** align only independently accessed hot state when measurements support it. Keep ordinary data compact; distinguish false-sharing prevention from general struct alignment and ABI requirements.
- **Evidence:** [Rustonomicon — other representations](https://doc.rust-lang.org/nomicon/other-reprs.html); [Crossbeam CachePadded](https://docs.rs/crossbeam/latest/crossbeam/utils/struct.CachePadded.html).

### P-RUST-PACKED-LAYOUT-MISUSE — Do not use packed layout as a generic space optimization

- **Category:** Memory safety and layout. **Failure:** `repr(packed)` can create unaligned fields. Creating ordinary references to those fields is undefined behavior, and unaligned accesses can be slower or unsupported on some targets.
- **Canonical review:** use packed layout only for a real wire-format or ABI requirement and access fields with value copies or explicit unaligned pointer operations. Prefer naturally aligned representations for ordinary in-memory structures.
- **Evidence:** [Rust Reference — packed alignment and field references](https://doc.rust-lang.org/reference/type-layout.html); [Rustonomicon — other representations](https://doc.rust-lang.org/nomicon/other-reprs.html).


### P-RUST-UNNECESSARY-NESTED-INDIRECTION — Keep hot data close to its access path

- **Category:** Memory locality and ownership. **Failure:** chains of nested Box/Rc/Arc pointers can add dependent memory loads on hot paths, even when each individual shared pointer is defensible. The resulting pointer chasing can dominate a small operation.
- **Canonical review:** identify fields read together on hot paths and consider embedding small immutable values or lifting hot flags/metadata closer to their consumers. Preserve shared ownership for genuinely shared heavyweight data; do not flatten large objects or duplicate mutable authority without a measured reason.
- **Evidence:** [Pragmatic Rust Guidelines — avoid needless indirection](https://microsoft.github.io/rust-guidelines/guidelines/performance/#nested-type-hierarchies-should-avoid-needless-indirection-m-avoid-indirection); [Rust Performance Book — type sizes](https://nnethercote.github.io/perf-book/type-sizes.html).

### P-RUST-POOR-DATA-LOCALITY — Review pointer-heavy layouts on hot traversal paths

- **Category:** Cache locality and memory traffic. **Failure:** repeated pointer chasing, fragmented nodes, and unnecessarily scattered allocations can turn sequential work into cache-miss-heavy traversal.
- **Canonical review:** consider contiguous storage, arenas, index-based relationships, batching, or structure-of-arrays layouts when profiling identifies memory latency as a bottleneck. Do not convert every array-of-structures design; layout should follow access patterns and measured workload.
- **Evidence:** [std::collections — collection costs and locality](https://doc.rust-lang.org/std/collections/index.html); [Rust Performance Book — type sizes](https://nnethercote.github.io/perf-book/type-sizes.html).

#### Concurrency and asynchronous execution

### P-RUST-LOCK-FOR-ATOMIC — Do not use a mutex solely to protect a simple atomic value

- **Category:** Synchronization. **Failure:** a mutex around a standalone flag or counter may add lock overhead where a correctly ordered atomic operation is sufficient.
- **Canonical review:** consider AtomicBool, AtomicUsize, or another appropriate atomic only when the invariant is truly expressible by atomic operations. A mutex remains preferable for compound invariants, waiting protocols, or state transitions that must be observed atomically as a group.
- **Evidence:** compiler-owned opt-in Clippy `mutex_atomic` and `mutex_integer` from Cargo JSON; see the verified compiler overlap register. Native type-only evidence is retired because it cannot distinguish independent values from coordinated waiting or check-and-act protocols.

### P-RUST-ASYNC-MUTEX-OVERUSE — Do not default to an async mutex for every async function

- **Category:** Async synchronization. **Failure:** using an async-aware mutex for short synchronous critical sections can add unnecessary async lock machinery. Switching mutex types does not by itself remove contention or improve throughput.
- **Canonical review:** a standard mutex can be appropriate for short, low-contention, non-awaiting critical sections. Use an async mutex when a guard genuinely must span suspension or when the resource's async contract requires it. Never hold a synchronous guard across an await.
- **Evidence:** [Tokio — shared state and mutex selection](https://tokio.rs/tokio/tutorial/shared-state).

### P-RUST-UNBOUNDED-TASK-FANOUT — Bound concurrent task creation and in-flight work

- **Category:** Async resource bounds. **Failure:** spawning one task per unbounded input item or joining an unbounded collection of futures can exhaust memory, sockets, database connections, or downstream capacity.
- **Canonical review:** use bounded channels, semaphores, concurrency-limited streams, batching, or explicit admission limits. Choose the bound from downstream capacity and workload requirements; do not assume that async tasks are free.
- **Evidence:** [Tokio — channels and bounded concurrency](https://tokio.rs/tokio/tutorial/channels).

### P-RUST-CPU-BOUND-ASYNC-EXECUTOR — Keep long CPU-bound work off async runtime workers

- **Category:** Async scheduling and throughput. **Failure:** long synchronous CPU loops inside async tasks prevent executor workers from polling other ready tasks, increasing latency and reducing throughput.
- **Canonical review:** chunk and yield only when cooperative scheduling is appropriate; otherwise use a bounded CPU worker pool or a suitable blocking-task boundary. Do not move trivial CPU work to another task merely to add scheduling overhead.
- **Evidence:** [Tokio — spawning and blocking work](https://tokio.rs/tokio/tutorial/spawning); [Pragmatic Rust Guidelines — yield points for long-running tasks](https://microsoft.github.io/rust-guidelines/guidelines/performance/#long-running-tasks-should-have-yield-points-m-yield-points).

### P-RUST-BLOCK-ON-IN-ASYNC — Do not synchronously block an executor from async code

- **Category:** Async runtime safety. **Failure:** calling `block_on`, blocking waits, synchronous sleeps, or equivalent runtime-blocking operations from an executor worker can stall unrelated tasks or cause nested-runtime failures and deadlocks.
- **Canonical review:** await the future, use the runtime's supported blocking boundary for genuinely blocking work, or move synchronous orchestration outside the runtime. Distinguish a documented runtime entry point from a nested blocking call.
- **Evidence:** [Tokio — bridging with sync code](https://tokio.rs/tokio/topics/bridging); [Tokio — spawning and blocking work](https://tokio.rs/tokio/tutorial/spawning).

### P-RUST-UNNECESSARY-TASK-SPAWN — Do not spawn work that should simply be awaited

- **Category:** Async lifecycle and scheduling. **Failure:** spawning a task for every small sequential operation adds scheduling, task-allocation, and supervision overhead, and may detach errors or lifecycle ownership.
- **Canonical review:** await directly when the caller owns the operation and no independent concurrency is required. Spawn when independent progress, concurrency, or a deliberate task-lifecycle boundary is needed; retain and supervise the handle when completion matters.
- **Owner boundary:** the [Storage health probe](../../apps/server/src/services/storage_health_probe.rs) must retain its admitted per-runtime guard inside an independently owned task until the write/read/cleanup and result observation complete, even when its HTTP/GraphQL waiter is cancelled. Doctor recognizes the exact propagated lock admission, named guard move and operation/record/tail sequence at this file's canonical task call, and does not recommend inlining that specific spawn. Missing, wild-card-discarded or prematurely released guards still receive the independent cancellation advisory; unknown ownership and other spawns continue through ordinary review.
- **Evidence:** [Tokio — tasks and channels](https://tokio.rs/tokio/tutorial); existing Doctor rule `P-ORPHAN-SPAWN` covers a narrower lost-task-handle symptom.

### P-RUST-LOCK-CONTENTION — Reduce measured contention before replacing synchronization primitives

- **Category:** Concurrency and throughput. **Failure:** broad critical sections, shared hot maps, or a single global lock can serialize otherwise independent work and block unrelated tasks.
- **Canonical review:** shorten critical sections, move I/O outside locks, batch updates, shard independent keys, or use an owner task and message passing when that improves the state model. Measure contention and preserve atomic invariants; replacing a mutex with an atomic or another lock is not automatically correct.
- **Evidence:** [Tokio — shared state, sharding, and message passing](https://tokio.rs/tokio/tutorial/shared-state); [Pragmatic Rust Guidelines — throughput](https://microsoft.github.io/rust-guidelines/guidelines/performance/).

### P-RUST-ATOMIC-ORDERING-MISMATCH — Prove atomic ordering against the synchronization invariant

- **Category:** Concurrency correctness. **Failure:** choosing Relaxed, Acquire, Release, or SeqCst by habit can either fail to establish required happens-before relationships or impose stronger ordering than the algorithm needs.
- **Canonical review:** write down which data is published, which thread observes it, and what ordering relation is required. Use the weakest ordering that is proven correct, not the weakest ordering that happens to pass a test. Include concurrency-model tests where practical.
- **Evidence:** [Rustonomicon — concurrency](https://doc.rust-lang.org/nomicon/concurrency.html); [Rust standard atomic ordering](https://doc.rust-lang.org/std/sync/atomic/enum.Ordering.html).

#### API design, type system, and error semantics

### P-RUST-MONOMORPHIZATION-CODE-BLOAT — Balance generic specialization against binary size

- **Category:** Generics and code size. **Failure:** a highly generic function instantiated for many concrete types can generate many specialized copies, increasing compile time and binary size.
- **Canonical review:** keep generics where static dispatch, inlining, or type precision is valuable. Consider a trait-object or erased internal boundary when many instantiations provide little runtime benefit and code size matters. Measure before changing public APIs.
- **Evidence:** [Rust Book — generic monomorphization](https://doc.rust-lang.org/book/ch10-01-syntax.html); [Rust API Guidelines — advantages and disadvantages of generics](https://rust-lang.github.io/api-guidelines/flexibility.html#functions-minimize-assumptions-about-parameters-by-using-generics-c-generic).

### P-RUST-DYNAMIC-DISPATCH-HOTPATH — Review dynamic dispatch in proven hot loops

- **Category:** Dispatch and performance. **Failure:** repeated vtable calls and pointer indirection in a very hot loop can inhibit inlining and add measurable overhead.
- **Canonical review:** use static dispatch or concrete types when profiling shows dynamic dispatch is material and the type set is manageable. Keep trait objects when heterogeneity, plugin boundaries, or binary-size control is more important than the dispatch cost.
- **Evidence:** [Rust API Guidelines — trait objects](https://rust-lang.github.io/api-guidelines/flexibility.html#traits-are-object-safe-if-they-may-be-useful-as-a-trait-object-c-object); [Rust Performance Book](https://nnethercote.github.io/perf-book/).

### P-RUST-CONSTANT-ASYNC-FUNCTION — Review async contracts without deferred work

- **Category:** API and async complexity. **Failure:** an async function returning only a constant may introduce an unnecessary Future boundary.
- **Canonical review:** preserve trait, callback and caller contracts. Use synchronous operations only when no future contract is needed.

### P-RUST-IMMEDIATE-CONSTANT-ASYNC — Avoid immediate constant future round trips

- **Category:** Async expression complexity. **Failure:** immediately awaiting a constant-only async block can add a redundant future boundary.
- **Canonical review:** use the value directly when future construction, capture and evaluation semantics are not required.

### P-RUST-BOXED-ASYNC-IMMEDIATE-AWAIT — Review boxing of immediately consumed concrete futures

- **Category:** Async allocation. **Failure:** directly awaiting Box::pin(async {...}) may allocate without a storage or type-erasure need.
- **Canonical review:** directly await concrete futures when possible; preserve boxing needed for recursion, future size, address stability or a required contract.

### P-RUST-IDENTICAL-CONSTANT-BRANCHES — Review conditionals that cannot change the value

- **Category:** Logic completeness. **Failure:** returning an identical constant from both branches can hide missing behavior or an unnecessary decision.
- **Canonical review:** verify intended branch-specific behavior; preserve condition evaluation and side effects if simplifying.

### P-RUST-CONSTANT-VALIDATION — Verify that validation actually examines its inputs

- **Category:** Logic and admission completeness. **Failure:** a constant predicate ignoring its explicit inputs can silently accept invalid data or reject valid data.
- **Canonical review:** implement the required validation or explicitly document a deliberate constant policy. Names alone do not establish an authorization contract.

### P-RUST-SELF-COMPARISON — Value compared with itself

- **Category:** Local logical correctness. **Review:** Direct comparisons of the same simple name; NaN and overloaded comparisons can be intentional.
- **Correction:** verify the actual owner invariant and intended operands, effects or result contract before changing behavior. This is an advisory source candidate, not a proof.

### P-RUST-REPEATED-CONDITION — Repeated condition

- **Category:** Local logical correctness. **Review:** Adjacent identical simple short-circuit operands or adjacent if/else-if predicates; no call expressions.
- **Correction:** verify the actual owner invariant and intended operands, effects or result contract before changing behavior. This is an advisory source candidate, not a proof.

### P-RUST-CONTRADICTORY-CONDITION — Complementary conditions

- **Category:** Local logical correctness. **Review:** Simple names or ordered name equality predicates with opposite polarity under && or ||; custom operators are unresolved.
- **Correction:** verify the actual owner invariant and intended operands, effects or result contract before changing behavior. This is an advisory source candidate, not a proof.

### P-RUST-IDENTICAL-VALUE-BRANCHES — Identical named branch values

- **Category:** Local logical correctness. **Review:** Ordinary simple-predicate if/else with sole same-name tails; distinct from literal branch detection.
- **Correction:** verify the actual owner invariant and intended operands, effects or result contract before changing behavior. This is an advisory source candidate, not a proof.

### P-RUST-INVERTED-RESULT-GUARD — Opposite result guard outcome

- **Category:** Local logical correctness. **Review:** Direct named-receiver is_err returning Ok(()) or is_ok returning Err(...) in a sole explicit return; intentional recovery is possible.
- **Correction:** verify the actual owner invariant and intended operands, effects or result contract before changing behavior. This is an advisory source candidate, not a proof.

### P-RUST-IGNORED-VALIDATION-RESULT — Discarded validation-like result

- **Category:** Local logical correctness. **Review:** Direct validation/admission-named calls, including await, used as statements or wildcard initializers; explicit ? is excluded; unit-returning calls can be intentional.
- **Correction:** verify the actual owner invariant and intended operands, effects or result contract before changing behavior. This is an advisory source candidate, not a proof.

### P-RUST-DISCARDED-CALCULATION — Discarded arithmetic calculation

- **Category:** Local logical correctness. **Review:** Discarded ordinary arithmetic over names/literals; overloaded operators and deliberate checks require review.
- **Correction:** verify the actual owner invariant and intended operands, effects or result contract before changing behavior. This is an advisory source candidate, not a proof.

### P-RUST-CONFIG-SHADOWED-BY-LITERAL — Configuration shadowed by literal

- **Category:** Local logical correctness. **Review:** Adjacent same-name local bindings from a direct config/settings field followed by a literal; configuration precedence remains owner review.
- **Correction:** verify the actual owner invariant and intended operands, effects or result contract before changing behavior. This is an advisory source candidate, not a proof.

### P-RUST-IMMEDIATE-STATE-OVERWRITE — Immediate state overwrite

- **Category:** Local logical correctness. **Review:** Adjacent literal assignments to the same simple name; no state graph or external observation is inferred.
- **Correction:** verify the actual owner invariant and intended operands, effects or result contract before changing behavior. This is an advisory source candidate, not a proof.

### P-RUST-CALCULATION-OVERWRITTEN — Calculated value overwritten before use

- **Category:** Local data flow and operation ordering. **Review:** Adjacent simple arithmetic initializer or assignment and literal replacement of the same name, including typed local bindings. Operator effects and drop behavior remain unresolved.
- **Correction:** Verify the actual owner contract, target identity, effects and error handling before changing behavior. This is an advisory source candidate, not a proof.

### P-RUST-VALIDATION-BEFORE-SUCCESS — Named validation result before success

- **Category:** Local data flow and operation ordering. **Review:** A validation/admission-named call (including await) bound immediately before a unit Ok return. Explicit error propagation is excluded; unit-returning validation and deliberate policies remain valid.
- **Correction:** Verify the actual owner contract, target identity, effects and error handling before changing behavior. This is an advisory source candidate, not a proof.

### P-RUST-MUTATION-BEFORE-SUCCESS — Mutation result ignored before success

- **Category:** Local data flow and operation ordering. **Review:** A direct one-name-argument save/insert/update/delete/remove/persist-shaped call discarded or bound immediately before a unit Ok return. No fallibility or durable effect is inferred.
- **Correction:** Verify the actual owner contract, target identity, effects and error handling before changing behavior. This is an advisory source candidate, not a proof.

### P-RUST-GUARD-TARGET-MISMATCH — Guard checks a different target

- **Category:** Local data flow and operation ordering. **Review:** An early rejecting authorization-like guard followed by a fallible mutation with a different simple argument, or an early is_none/is_err rejection followed by unwrap/expect on another named receiver. Actor/target relationships and independent invariants require owner evidence.
- **Correction:** Verify the actual owner contract, target identity, effects and error handling before changing behavior. This is an advisory source candidate, not a proof.

### P-RUST-MUTATION-BEFORE-VALIDATION — Mutation precedes rejecting validation

- **Category:** Local data flow and operation ordering. **Review:** A direct fallible mutation followed immediately by a rejecting negated validation-like guard on the same simple argument. A postcondition inside a transaction may be intentional.
- **Correction:** Verify the actual owner contract, target identity, effects and error handling before changing behavior. This is an advisory source candidate, not a proof.

### P-RUST-REPEATED-MUTATION — Adjacent identical mutation calls

- **Category:** Local data flow and operation ordering. **Review:** Adjacent direct fallible mutation-like calls with identical simple receiver or unqualified function, method, and argument. Idempotency, receiver changes, and deliberately repeated effects are not established.
- **Correction:** Verify the actual owner contract, target identity, effects and error handling before changing behavior. This is an advisory source candidate, not a proof.

### P-RUST-VALIDATION-RESULT-REPLACED — Validation decision replaced with a constant

- **Category:** Local data flow and effect lifecycle. **Review:** A direct validation-like call bound to a name and immediately shadowed or assigned a boolean literal. No proof of a bypass or return type.
- **Correction:** Verify actual preconditions, transaction ownership, error policy and state invariants at the owner boundary before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-STALE-VALIDATION — Checked value replaced before mutation

- **Category:** Local data flow and effect lifecycle. **Review:** A rejecting negated validation-like guard, or a named result followed by its rejecting guard, with an intervening literal or different-name replacement of the checked argument before a direct fallible mutation of that name. Three/four adjacent statements; no alias or normalization inference.
- **Correction:** Verify actual preconditions, transaction ownership, error policy and state invariants at the owner boundary before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-PARTIAL-MUTATION-SEQUENCE — Separate mutation receivers with shared target

- **Category:** Local data flow and effect lifecycle. **Review:** Two adjacent mutation-shaped calls with ? on distinct simple non-transaction-named receivers and the same simple argument. Shared transactions, atomicity and compensation remain owner review.
- **Correction:** Verify actual preconditions, transaction ownership, error policy and state invariants at the owner boundary before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-TRANSACTION-AFTER-FINALIZATION — Transaction-like receiver reused after finalization

- **Category:** Local data flow and effect lifecycle. **Review:** A direct successful commit/rollback-like call with ? on tx, txn or transaction immediately followed by another finalizer or fallible mutation on that same receiver. No resolved transaction type or API lifecycle.
- **Correction:** Verify actual preconditions, transaction ownership, error policy and state invariants at the owner boundary before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-RETRY-UNCLASSIFIED-MUTATION — Mutation retried on any error

- **Category:** Local data flow and effect lifecycle. **Review:** A named mutation-like call followed by an is_err guard on that result whose sole statement repeats the same fallible call, including matching await shape. No error classification or idempotency proof.
- **Correction:** Verify actual preconditions, transaction ownership, error policy and state invariants at the owner boundary before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-SUCCESS-BEFORE-MUTATION — Success flag set before fallible mutation

- **Category:** Local data flow and effect lifecycle. **Review:** A success-shaped named field of a simple receiver is set to true immediately before a fallible mutation on another receiver or unqualified function. External observability and recovery are not inferred.
- **Correction:** Verify actual preconditions, transaction ownership, error policy and state invariants at the owner boundary before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-MATCH-ERROR-FALLBACK — Match error replaced with success or default

- **Category:** Branch completeness and local invariant integrity. **Review:** Two unguarded conventional Ok/Err arms with Err(_) and direct literal or qualified Default::default fallback; the success arm forwards its binding or returns Ok while the error arm also returns Ok with a default. Also detects a direct Ok(Some(...)) success arm paired with Ok(None) on Err(_) or a plain underscore-prefixed error binding, including direct explicit returns. Also detects direct get/find/lookup/load/fetch/read/query-shaped calls (including await, excluding _or_ operations) followed by .ok() and an explicit successful-absence boundary: a direct or immediately adjacent single-binding Some let-else returning Ok(None), or a direct Ok wrapper. A classified missing-entity variant, propagated error, side-effecting recovery, intervening statements, unknown chains or bare Option conversion is not inferred as unconditional successful absence. Intentional recovery or concealment remains valid.
- **Correction:** Verify actual owner contracts, return semantics and edge cases before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-RATE-LIMITER-ABSENCE-BYPASS — Missing enforcement must not delegate required operations

- **Category:** Error-security and resource admission. **Review:** In an identified async-graphql execution extension, an absent optional limiter extracted from its field causes direct delegation to the next executor while the same limiter is used for a later rate-limit check. Applies across module owners, not to an absent document-policy classifier, disabled-but-present limiter or arbitrary Option fallback. Historical Auth correction `22208d9ea5c803a04c7dbbfbb4339e15ce1030da`; current Blog extension supplies independent source evidence.
- **Correction:** Decide whether the selected operation requires enforcement before delegation. Keep an explicit disabled policy separate from unavailable required enforcement; preserve legitimate unclassified routes and typed availability failures. This is a review candidate, not proof that a particular missing dependency is reachable in production.

### P-RUST-CREDENTIAL-ERROR-AS-DENIAL — Verification unavailability is not invalid credentials

- **Category:** Error-security and credential outcome integrity. **Review:** A direct call to a recognized fallible RusToK password or OAuth client-secret verifier (qualified path or explicit file-level import) immediately replaces its Result error with a fixed credential-denial variant/constructor, false, the boolean default or an identity-mapped false fallback. The source shape excludes unrecognized verifiers, input parsing, classified adapters, nested modules and ambiguous local bindings/imports. It does not infer arbitrary aliases or prove the effective protocol policy. Historical OAuth correction `07fd9f805550060332728873f5e41486bb2be747`.
- **Correction:** Preserve the distinction between unavailable verification and a definitive negative match through the owning error boundary; only a completed negative result establishes invalid credentials. Preserve retry, rate-limit and accounting semantics while keeping public messages non-disclosing. This is a nonblocking review candidate, not an authentication bypass or a requirement to expose backend details.

### P-RUST-VALIDATION-FAIL-OPEN — Validation fallback permits success

- **Category:** Branch completeness and local invariant integrity. **Review:** Direct validation/admission-named call, including await, immediately followed by a literal success fallback: unwrap_or(true), unwrap_or_else with a constant true closure, or map_or(true, identity closure). The actual Result/Option or custom return type and acceptance policy are unresolved.
- **Correction:** Verify actual owner contracts, return semantics and edge cases before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-CONSTANT-QUANTIFIER — Collection predicate ignores every element

- **Category:** Branch completeness and local invariant integrity. **Review:** Direct all/any method with a sole wildcard-input closure returning a boolean literal, including a single-expression block. Deliberate emptiness checks and constant policy remain valid.
- **Correction:** Verify actual owner contracts, return semantics and edge cases before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-FILTER-MAP-ALWAYS-NONE — Filter map discards every element

- **Category:** Branch completeness and local invariant integrity. **Review:** Direct filter_map with a wildcard-input closure returning only None. No iterator type, side effects of consuming it, or owner projection contract are inferred.
- **Correction:** Verify actual owner contracts, return semantics and edge cases before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-INDEX-UPPER-BOUND-GAP — Upper bound guard allows equality

- **Category:** Branch completeness and local invariant integrity. **Review:** Early rejecting index > collection.len() guard immediately followed by direct indexing, or a reference to that indexing, of the same simple receiver/index names. Does not infer custom indexing or independent bounds.
- **Correction:** Verify actual owner contracts, return semantics and edge cases before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-PRE-MUTATION-SNAPSHOT-RETURNED — Pre-mutation snapshot returned after mutation

- **Category:** Branch completeness and local invariant integrity. **Review:** Adjacent named receiver clone, fallible mutation on the same receiver, and Ok of the earlier clone (tail or return). Deliberate predecessor returns and shared clone semantics require owner review.
- **Correction:** Verify actual owner contracts, return semantics and edge cases before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-LOOP-FIRST-SUCCESS — Loop returns success after first mutation

- **Category:** Branch completeness and local invariant integrity. **Review:** For loop over a plain binding with exactly two statements: a direct fallible mutation of the binding and explicit return Ok(()). A deliberate first-item operation remains valid.
- **Correction:** Verify actual owner contracts, return semantics and edge cases before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-REQUIRED-FIELDS-CONJUNCTION — Missing-field guard requires both fields missing

- **Category:** Local domain invariant review. **Review:** A rejecting if with sole Err return and no else joins two direct is_none/is_empty field checks on distinct fields of the same simple object with &&. Whether one field suffices is owner policy.
- **Correction:** Verify the actual field, identity, range and owner contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-IMPOSSIBLE-RANGE-REJECTION — Range rejection requires incompatible bounds

- **Category:** Local domain invariant review. **Review:** A rejecting if with sole Err return combines strict lower and upper comparisons on the same simple name with &&, using ordered nonnegative integer literals with identical suffixes. Custom comparisons are unresolved.
- **Correction:** Verify the actual field, identity, range and owner contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-IDENTITY-FIELD-SELF-CHECK — Identity guard compares same field

- **Category:** Local domain invariant review. **Review:** A rejecting if compares identical simple receiver and identity-shaped field with == or !=. No identity or custom equality type resolution.
- **Correction:** Verify the actual field, identity, range and owner contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-IDENTITY-RESET-ON-UPDATE — Identity reset in struct update

- **Category:** Local domain invariant review. **Review:** A struct update with a simple named base explicitly resets a conventionally named identity field using Default::default or Uuid::nil/default. A deliberate new-entity copy is permitted.
- **Correction:** Verify the actual field, identity, range and owner contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-TENANT-FIELD-IDENTITY-MISMATCH — Tenant field receives different identity role

- **Category:** Local domain invariant review. **Review:** A tenant_id initializer reads a different conventionally named identity field from a simple source object. Actual authority, aliases and type conversions are unresolved.
- **Correction:** Verify the actual field, identity, range and owner contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-RECIPROCAL-FIELD-MAPPING — Reciprocal field mapping

- **Category:** Local domain invariant review. **Review:** Two explicit named destination fields read one another's correspondingly named fields from the same simple source. Intentional reversals and adapter contracts remain valid.
- **Correction:** Verify the actual field, identity, range and owner contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-INVERTED-EMPTY-GUARD — Nonempty collection rejected before first index

- **Category:** Local domain invariant review. **Review:** An early rejecting !is_empty guard immediately precedes index zero access of the same simple receiver, optionally through a reference. Custom collection semantics are unresolved.
- **Correction:** Verify the actual field, identity, range and owner contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-MIXED-NAMED-UNITS — Arithmetic or comparison mixes named units

- **Category:** Local numeric and business arithmetic review. **Review:** Direct addition, subtraction or comparison of two simple names with distinct recognized time or binary-storage suffixes in the same dimension. No type or conversion inference.
- **Correction:** Verify the numeric representation, units, sign, rounding, error and owner contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-MONEY-MINOR-UNITS-FLOAT — Exact money minor units cast to float

- **Category:** Local numeric and business arithmetic review. **Review:** Direct f32/f64 cast of a conventional cents/minor-unit money name. Bounded presentation conversions and approximate analytics can be intentional.
- **Correction:** Verify the numeric representation, units, sign, rounding, error and owner contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-PERCENT-DIVISION-BEFORE-FLOAT — Percentage divided before float conversion

- **Category:** Local numeric and business arithmetic review. **Review:** Direct division of a conventional percentage name by 100 before float cast. Integral source types are not resolved; distinct from the explicit literal division rule.
- **Correction:** Verify the numeric representation, units, sign, rounding, error and owner contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-MONEY-ROUNDED-BEFORE-SCALING — Money rounded before minor-unit scaling

- **Category:** Local numeric and business arithmetic review. **Review:** Cents-shaped binding from a conventional whole-unit money name rounded, floored, ceiled or truncated before multiplication by 100, optionally cast. Currency exponent and policy remain owner review.
- **Correction:** Verify the numeric representation, units, sign, rounding, error and owner contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-PERCENT-SCALE-OMITTED — Percentage amount multiplied without visible scaling

- **Category:** Local numeric and business arithmetic review. **Review:** Discount_amount or tax_amount binding directly multiplies a conventional money name and percentage name. A pre-normalized rate may be intentional.
- **Correction:** Verify the numeric representation, units, sign, rounding, error and owner contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-REMAINING-ADDS-CONSUMPTION — Remaining amount adds consumption

- **Category:** Local numeric and business arithmetic review. **Review:** Remaining-shaped binding adds conventional stock/total and consumed/reserved names. Signed deltas and stock conventions remain owner review.
- **Correction:** Verify the numeric representation, units, sign, rounding, error and owner contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-PAGINATION-OFFSET-OPERATOR — Pagination offset uses unusual operator

- **Category:** Local numeric and business arithmetic review. **Review:** Offset-shaped binding divides conventional page by page size or adds size to page minus one. Page numbering and offset contracts are unresolved.
- **Correction:** Verify the numeric representation, units, sign, rounding, error and owner contracts before changing behavior. This is an advisory source candidate, not proof.

Newsletter's one-based page offsets also need checked multiplication even
when the operator is correct. Reject any offset beyond the common signed
database range before constructing the statement.

```rust
page.checked_sub(1)
    .and_then(|index| index.checked_mul(per_page))
    .filter(|offset| *offset <= i64::MAX as u64)
```

Detect direct page arithmetic with
`rg -n 'offset\(|page\s*-\s*1' crates/modules/rustok-newsletter/src/services`.

### P-COUNTED-PAGE-OFFSET — Avoid traversing a known empty or short tail

**Category** Storage and pagination. **Dimensions** Algorithmic correctness,
bounds and snapshot consistency.

The Product storefront counted the visible rows and then skipped almost
100 million entries to fetch the last 16. Even an empty page beyond the
end paid for a second full traversal. When a query already has an exact
count of the same filtered rows in one stable snapshot, skip an empty
page. For a nonempty page, choose the shorter traversal.

```rust
// Precondition: offset < total, per_page > 0.
let remaining = total - offset;
let take = per_page.min(remaining);
let from_end = remaining - take;
let reverse = from_end < offset;
let skip = offset.min(from_end);
```

Reverse every sort key including the unique tie-breaker when reading
from the end, then reverse the returned rows. Retain the original offset
for response metadata. Never derive the reverse offset from an estimate,
a stale cache or a count from a different snapshot. Test ties, both sort
directions, partial pages and the exact boundary. See the
[Product regression](../../crates/modules/rustok-product/tests/catalog_scale_sqlite.rs).

Find candidates with `git grep -n -E '\.count\(|\.offset\(' -- 'crates/modules/*/src/services/*.rs'`.

### P-RUST-REVERSED-ELAPSED-SUBTRACTION — Elapsed duration subtracts end from start

- **Category:** Local numeric and business arithmetic review. **Review:** Elapsed/duration-shaped binding subtracts conventional matching end name from start name. Signed intervals and clock semantics remain owner review.
- **Correction:** Verify the numeric representation, units, sign, rounding, error and owner contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-CHECKED-ARITHMETIC-ZERO-FALLBACK — Checked arithmetic failure replaced with zero or default

- **Category:** Local numeric and business arithmetic review. **Review:** Direct checked add/sub/mul/div/rem method on simple named receiver with one simple operand followed by unwrap_or(0) or unwrap_or_default. Custom methods and deliberate saturation/default policy remain valid.
- **Correction:** Verify the numeric representation, units, sign, rounding, error and owner contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-DISCARDED-ASYNC-BLOCK — Explicit async block discarded without polling

- **Category:** Local asynchronous and state consistency review. **Review:** Direct nonempty async block as a statement or wildcard initializer. Awaited, returned or named future bindings are not matched; capture/drop effects remain possible.
- **Correction:** Verify the actual task, effect ordering, freshness, delivery and lifecycle contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-JOIN-INNER-RESULT-DISCARDED — Spawned task inner result discarded

- **Category:** Local asynchronous and state consistency review. **Review:** Adjacent named qualified Tokio spawn of an explicit async block with direct Ok/Err tail, then discarded handle.await? with a single question mark. No inferred task types or cross-block tracking.
- **Correction:** Verify the actual task, effect ordering, freshness, delivery and lifecycle contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-EVENT-BEFORE-MUTATION — Event published before related mutation

- **Category:** Local asynchronous and state consistency review. **Review:** Adjacent propagated event-shaped publication and mutation on different simple receivers with the same named argument. Outbox receivers are excluded; commands and precondition events may be deliberate.
- **Correction:** Verify the actual task, effect ordering, freshness, delivery and lifecycle contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-REPEATED-EVENT-PUBLICATION — Adjacent identical event publications

- **Category:** Local asynchronous and state consistency review. **Review:** Adjacent propagated publication calls on recognized event receivers with identical receiver, method, argument and await shape. Delivery, deduplication and idempotency contracts remain owner review.
- **Correction:** Verify the actual task, effect ordering, freshness, delivery and lifecycle contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-CACHE-INVALIDATION-BEFORE-MUTATION — Cache invalidated before related mutation

- **Category:** Local asynchronous and state consistency review. **Review:** Adjacent propagated invalidate/evict/remove on a recognized cache receiver and mutation on a different receiver with the same named argument. No cache-coherence or concurrency proof.
- **Correction:** Verify the actual task, effect ordering, freshness, delivery and lifecycle contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-CACHED-PRE-MUTATION-RETURNED — Cached value returned after related mutation

- **Category:** Local asynchronous and state consistency review. **Review:** Named propagated cache lookup, adjacent mutation on another receiver using the same named key, then Ok of the cached binding. Predecessor returns and freshness policy require owner review.
- **Correction:** Verify the actual task, effect ordering, freshness, delivery and lifecycle contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-RESOURCE-USED-AFTER-CLOSE — Resource-like receiver used after close

- **Category:** Local asynchronous and state consistency review. **Review:** Adjacent propagated zero-argument close (optionally awaited) and propagated one-simple-argument read/write/send on the same conventional resource receiver. No resolved lifecycle type.
- **Correction:** Verify the actual task, effect ordering, freshness, delivery and lifecycle contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-COLLECTION-COUNTER-DIRECTION — Collection and named counter move in opposite directions

- **Category:** Local asynchronous and state consistency review. **Review:** Adjacent simple push/remove on a conventional named collection and opposite +=/-= 1 of its corresponding named counter. Custom collections and inverse counters require owner evidence.
- **Correction:** Verify the actual task, effect ordering, freshness, delivery and lifecycle contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-PATCH-ABSENCE-DEFAULT-OVERWRITE — Patch absence overwrites existing field with default

- **Category:** Local data integrity and component boundary review. **Review:** Direct assignment to a conventional data field on an existing-object name from the corresponding patch/input field with unwrap_or_default or an explicit empty fallback. Omission versus clearing semantics are unresolved.
- **Correction:** Verify owner update, serialization, query, cardinality and concurrency contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-DATA-FIELD-RESET-ON-UPDATE — Stored data field reset in struct update

- **Category:** Local data integrity and component boundary review. **Review:** Named existing-object struct update explicitly resets a conventional data field to None, empty string or named empty/default constructor. Deliberate clearing remains valid.
- **Correction:** Verify owner update, serialization, query, cardinality and concurrency contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-ZERO-AFFECTED-ROWS-SUCCESS — Zero affected rows reported as success

- **Category:** Local data integrity and component boundary review. **Review:** Adjacent named propagated mutation with simple argument and direct rows_affected == 0 guard returning Ok(()). Idempotent no-op and write cardinality are owner contracts.
- **Correction:** Verify owner update, serialization, query, cardinality and concurrency contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-AFFECTED-ROWS-DISCARDED — Affected row count ignored before success

- **Category:** Local data integrity and component boundary review. **Review:** Direct rows_affected field or zero-argument method discarded or bound immediately before unit Ok return. No database type or required cardinality is inferred.
- **Correction:** Verify owner update, serialization, query, cardinality and concurrency contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-FILTERED-QUERY-NOT-EXECUTED — Original query executed instead of filtered clone

- **Category:** Local data integrity and component boundary review. **Review:** Named clone/filter of a conventional query receiver followed immediately by propagated all/one/fetch execution on the original receiver. Intentional independent queries and actual authorization/filter contract are unresolved.
- **Correction:** Verify owner update, serialization, query, cardinality and concurrency contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-JSON-STRING-DOUBLE-ENCODING — Serialized JSON string encoded again

- **Category:** Local data integrity and component boundary review. **Review:** Adjacent local bindings use qualified serde_json to_string/to_string_pretty with ?; the second serializes the first binding directly or by shared reference. Deliberate JSON string envelopes remain valid.
- **Correction:** Verify owner update, serialization, query, cardinality and concurrency contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-VERSION-CONFLICT-ON-EQUALITY — Matching version rejected as conflict

- **Category:** Local data integrity and component boundary review. **Review:** Direct rejecting if compares expected and current version or revision names/fields with equality and returns a conventional conflict-shaped error. Actual optimistic locking semantics remain owner review.
- **Correction:** Verify owner update, serialization, query, cardinality and concurrency contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-CONSTANT-DEDUP-KEY — Deduplication key ignores every element

- **Category:** Local data integrity and component boundary review. **Review:** Direct dedup_by_key with a sole wildcard-input closure returning a literal. Conventional consecutive deduplication collapses equal keys; intentional reduction and custom methods remain valid.
- **Correction:** Verify owner update, serialization, query, cardinality and concurrency contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-FORWARDING-AUTHORITY-OMITTED — Authority input missing from direct delegation

- **Category:** Direct delegation and error boundary review. **Review:** Single same-named direct delegation omits a plain authority-shaped input. The receiver may already own the scope; no security bypass is established.
- **Correction:** Verify actual owner signatures, authority, policy and error contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-FORWARDING-QUERY-PARAMETER-OMITTED — Query input missing from direct delegation

- **Category:** Direct delegation and error boundary review. **Review:** Single same-named direct delegation omits a plain filter, sort or pagination input. Fixed boundary policy can be intentional.
- **Correction:** Verify actual owner signatures, authority, policy and error contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-FORWARDING-CONFIG-LITERAL — Configuration input replaced by literal during delegation

- **Category:** Direct delegation and error boundary review. **Review:** Equal-arity same-named direct delegation replaces an unused configuration-shaped parameter at its position with a literal. Actual configuration precedence is unresolved.
- **Correction:** Verify actual owner signatures, authority, policy and error contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-FORWARDING-INPUT-OMITTED — Input missing from same-named direct delegation

- **Category:** Direct delegation and error boundary review. **Review:** Single same-named direct delegation forwards fewer simple named inputs and omits an ordinary non-policy parameter. Receiver-bound or intentionally different contracts remain valid.
- **Correction:** Verify actual owner signatures, authority, policy and error contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-FORWARDING-ARGUMENT-ORDER — Direct delegation reorders inputs

- **Category:** Direct delegation and error boundary review. **Review:** Equal-arity same-named direct delegation forwards every input exactly once in a different order. Actual callee signature/types are unresolved; adapter reorder may be required.
- **Correction:** Verify actual owner signatures, authority, policy and error contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-FORWARDING-DUPLICATE-ARGUMENT — Direct delegation repeats input and omits another

- **Category:** Direct delegation and error boundary review. **Review:** Equal-arity same-named direct delegation repeats a simple parameter and omits another. Deliberate shared arguments remain valid.
- **Correction:** Verify actual owner signatures, authority, policy and error contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-AUTH-ERROR-AS-NOT-FOUND — Access error translated into missing entity

- **Category:** Direct delegation and error boundary review. **Review:** Unguarded explicit access-denial/authentication variant arm maps to Err(NotFound). Intentional concealment is permitted; check internal and public error contracts.
- **Correction:** Verify actual owner signatures, authority, policy and error contracts before changing behavior. This is an advisory source candidate, not proof.

### P-RUST-OPERATION-ERROR-AS-NOT-FOUND — Unclassified failure translated into missing entity

- **Category:** Error-security and outcome integrity. **Review:** A direct lookup-shaped call, access/visibility check or recognized environment/path canonicalization operation immediately maps every error through a wildcard adapter to a qualified NotFound-shaped variant/constructor, including a single Result::map function-path adapter preserving the error. Also detects a direct is_err check (including one of at most sixteen visible OR alternatives) leading to a sole explicit Err(NotFound-shaped) return. The actual return type and error policy are unresolved. Named error adapters, classified error matches, side-effecting recovery, AND guards, mere input validation, unrelated calls and explicit access-denial concealment remain distinct.
- **Correction:** Preserve operational error classification and map only the documented actual absence or intentionally concealed outcome to NotFound; preserve non-disclosing messages and internal availability/retry evidence. This is a review candidate, not proof of an authorization bypass or a requirement to expose backend information.

### P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE — Internal diagnostic forwarded to GraphQL message

- **Category:** Information exposure and error boundaries. **Review:** A recognized RusToK GraphQLError internal_error constructor directly receives the bound raw error or its to_string in an error adapter/arm; or a recognized async-graphql Error/FieldError new constructor receives the raw binding from a conventional typed internal-error variant or a direct SeaORM Entity read. Qualified paths or explicit file-level imports are required, and the direct source and message binding must match. A generic owner lookup with a potentially public error, static message, explicit public validation variant, classified helper, unrelated constructor or ambiguous local scope is not selected. A returned INTERNAL_ERROR code does not sanitize its message. A two-statement typed owner adapter is additionally selected when an immutable adjacent code binding matches the same borrowed error, explicitly maps an unguarded same-type `Database(_)` arm to INTERNAL_ERROR or INTERNAL_SERVER_ERROR, and returns an identified GraphQL constructor of the original error's whole `to_string()` followed by the visible `ErrorExtensions::extend_with` closure setting exactly the bound code. Generic Storage wrappers, dynamic classification, unrecognized extensions, additional transformations and explicitly bounded messages are not inferred by this whole-error selector.
- **Pages owner fallback:** the exact [page mutation mapper](../../crates/modules/rustok-pages/src/graphql/mutation.rs) and [starter mapper](../../crates/modules/rustok-pages/src/graphql/starters.rs) are also selected when their explicitly imported or crate-qualified PagesError is borrowed in the same two-statement classification, with a final unguarded literal wildcard `PAGES_OPERATION_FAILED`, followed by the same whole-error message and code extension. [PagesError::Database](../../crates/modules/rustok-pages/src/error.rs) retains the backend diagnostic in Display; its RichError conversion instead bounds the public message while retaining the source separately. Other wildcard-coded errors, artifact audit/repair's fixed public messages, different codes, unknown types or transformations are not inferred.
- **Pages domain query boundary:** the exact [Pages read owner](../../crates/modules/rustok-pages/src/graphql/query.rs) uses PageService with the typed DatabaseConnection and TransactionalEventBus bindings or public-list helper parameters, and PageBuilderArtifactService with its known type-preserving cache builder. Recognize reviewed PagesResult methods, direct success-only map, the two canonical slug-read branches and the page lookup’s raw Err binding. Its explicit not-found and public-forbidden concealment branches remain outside this disclosure check. Preserve those visibility/error distinctions while projecting backend failures safely. Unknown services, rejected roots, altered branch/value shapes, deferred or shadowed bindings and separately mapped errors are excluded.
- **Pages authoring owner boundary:** the exact [scenario-baseline](../../crates/modules/rustok-pages/src/graphql/scenario_baseline.rs), [site-symbol](../../crates/modules/rustok-pages/src/graphql/symbols.rs), and [layout-template](../../crates/modules/rustok-pages/src/graphql/templates.rs) GraphQL owners use reviewed PagesResult methods on direct constructors from an identified DatabaseConnection or the scenario owner’s immutable local service. A single success-value Result::map preserves the raw Database error. Require explicit owner imports and typed context; reject competing roots, local binding shadows, unknown receivers/arity, deferred bodies and unrelated owners. Generic serialization/validation errors and calls to the existing mapped error adapter are not duplicate candidates for this selector.
- **Newsletter owner boundary:** the exact [Newsletter query](../../crates/modules/rustok-newsletter/src/graphql/query.rs) and [mutation](../../crates/modules/rustok-newsletter/src/graphql/mutation.rs) roots use an explicitly typed GraphQL runtime Arc, local SubscriberService or CampaignService constructor from its DatabaseConnection, and the immediately adjacent reviewed NewsletterResult method. [NewsletterError](../../crates/modules/rustok-newsletter/src/error.rs) Database retains the underlying diagnostic in Display. Admit the canonical GraphQL prelude and owner DTO glob only after checking their origin; competing imports, runtime shadows, unknown service shapes, interposed work and deferred calls are excluded. The public confirmation mapper selects the static InvalidConfirmation message or a fixed temporary-unavailability fallback and remains a clean control, as does the bounded [campaign command port](../../crates/modules/rustok-newsletter/src/ports/mod.rs) database-error projection.
- **AI owner boundary:** At the exact [AI GraphQL query](../../crates/modules/rustok-ai/src/graphql/query.rs), [mutation](../../crates/modules/rustok-ai/src/graphql/mutation.rs) and [subscription](../../crates/modules/rustok-ai/src/graphql/subscription.rs) roots, select a direct awaited crate-qualified AiManagementService call to an explicitly reviewed AiResult-returning method with its known arity, immediately mapped to an identified GraphQL message from the bound raw error. [AiError](../../crates/modules/rustok-ai/src/error.rs) retains internal Runtime, Provider, Serialization and Transport details; the service's db_err maps a backend Display into Runtime. The exact AI assignment query additionally admits the immutable Result of the two direct list_agent_model_assignments/list_tenant_agent_model_assignments match arms, immediately consumed by the returned collection with the same raw error mapper. Both branches return the same AiResult and map database errors to Runtime. A static safe message, structured-policy PortError code, unrelated validation API, qualified other service, unknown method, alternative local result alias, multi-statement branch or deferred closure is not inferred as this owner flow.
- **Messenger owner boundary:** At the canonical [Messenger query](../../crates/modules/rustok-messenger/src/graphql/query.rs) and [mutation](../../crates/modules/rustok-messenger/src/graphql/mutation.rs) Object roots, require the immediately following statement of an explicit imported/qualified MessengerService constructor or typed GraphQL context-data runtime binding. The precise optional device-key builder keeps the same service in both branches; the immediately following pagination alternatives are also inspected. Select only the reviewed MessengerResult methods and arities returning the raw bound error through a recognized GraphQL constructor. [MessengerError](../../crates/modules/rustok-messenger/src/error.rs) retains Database/Internal diagnostics; its HTTP mapping deliberately redacts those variants. Unknown/shadowed receivers, nested/deferred calls, intervening statements, unrelated E2EE validation or bounded public messages are not inferred. No generic receiver type or arbitrary local flow is resolved.
- **Alloy owner boundary:** the exact [Alloy query](../../crates/modules/alloy/src/graphql/query.rs) and [mutation](../../crates/modules/alloy/src/graphql/mutation.rs) roots directly bind the typed scoped runtime through the canonical GraphQL context helper. Its storage and execution-log field types are defined in [ScopedAlloyRuntime](../../crates/modules/alloy/src/runtime.rs); the reviewed methods and argument counts return ScriptResult, and [ScriptError::Storage](../../crates/modules/alloy/src/error.rs) retains backend details. Select immediate raw error adapters after the direct awaited field call, one direct success-only Result::map or two fully recognized direct match alternatives; also recognize an explicit Err binding on the direct result. Require a single immutable runtime binding and exclude conflicting bindings, local items, opaque macro references to that runtime/context and deferred bodies. Do not infer arbitrary service calls, safe AlloyAuthoringError or cron error types, explicit known absence, or static public messages.
- **Profiles classified alias:** the exact [query](../../crates/modules/rustok-profiles/src/graphql/query.rs) and [mutation](../../crates/modules/rustok-profiles/src/graphql/mutation.rs) owner `map_profile_error(ProfileError)` first creates the whole Display alias and then selects an explicitly classified `ProfileError::Database(_)` match alternative, including an unguarded grouped OR arm, that passes the alias to the canonical `<FieldError as GraphQLError>::internal_error`. The transparent database variant retains DbErr, and that helper assigns the code without changing the message. Admit only the verified owner imports and DTO glob, exact adjacent immutable alias, same matched error and canonical sink. Exclude arbitrary aliases, other owners, guarded cases, fixed/bounded messages and ordinary validation or absence classifications.
- **Correction:** Map each owner error to a documented, bounded, non-disclosing public message. Preserve safe internal diagnostic evidence separately. This is a source review candidate, not proof that a deployed response contains a secret or that every Display implementation is sensitive.

### P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE — Internal diagnostic forwarded to HTTP message

- **Category:** Information exposure and error boundaries. **Review:** An identified rustok_web HttpError internal constructor (or new with a recognized explicit HTTP 500 status) receives the raw bound failure, to_string, direct format! interpolation or a directly adjacent string alias of the matched error. A file-local, one-argument helper forwarding verbatim to the canonical constructor, including the host's explicit http_error adapter, is also recognized. A local named-field carrier is recognized only when its direct constructor (or one transparent fixed-500 wrapper) stores the status and raw String message, and its identified Axum IntoResponse converts the status/message tuple directly or exposes that message through Json and an identified, single-tail Serde envelope projection. Custom serializers, skipped fields, unrecognized vector macros, unknown transformations and ambiguous local types are not inferred. The same HTTP rule also checks Leptos `ServerFnError::new`/ `ServerError` for a matching conventional internal variant in a visible, file-local typed RusToK mapper whose result is directly returned by a recognized default `#[server]` endpoint via `.map_err(mapper)`, including the explicit SSR/non-SSR tail-block contract. Canonical Leptos prelude and unambiguous local bindings are required; custom encoders, unreturned mappings, ordinary validation and unrelated error types are not selected. The pinned server-function encoder serializes the diagnostic into the HTTP 500 body. Static public messages, non-500 status, ordinary validation, recognized error-policy helpers, unrelated constructors and unmodeled response tuples/types are not inferred. No resolved type or arbitrary dataflow.
- **Correction:** Preserve the client-visible status and stable code but issue a bounded non-disclosing message; retain appropriate internal diagnostic context. This is a source review candidate, not proof that a deployed response contains a secret.

- **Search admin SSR owner:** at [native_server_adapter.rs](../../crates/modules/rustok-search/admin/src/transport/native_server_adapter.rs), the exact map_core_error(rustok_core::Error) mapper forwards whole Display. A default HTTP server endpoint demonstrably propagates a reviewed direct Search diagnostics, analytics or dictionary database-backed result via map_err(map_core_error)? inside its explicit SSR block. Admit only the known DTO mapping module glob and noncompeting local context imports for this path. Unknown calls/arity, unpropagated or deferred results, other globs, shadows, custom codecs and bounded messages are excluded. The GraphQL sibling explicitly bounds internal core-error variants and is a negative control.
- **Search settings and storefront SSR owners:** the exact Search admin adapter also directly forwards the qualified two-argument `SearchSettingsService::load_effective` `DbErr` via `.await.map_err(ServerFnError::new)?`. The [storefront adapter](../../crates/modules/rustok-search/storefront/src/transport/native_server_adapter.rs) shares a raw `server_error(impl std::fmt::Display)` mapper; admit it only on proven immediate propagation of the qualified five-argument `execute_audience_eligible_search` core result from an explicit default SSR endpoint. Report the shared mapper once and direct constructor sites individually. Unqualified or unknown calls, ordinary extractor and validation errors, unknown globs, shadows, custom codecs and bounded messages are excluded.
- **AI admin SSR owner:** at [native_server_adapter.rs](../../crates/modules/rustok-ai/admin/src/transport/native_server_adapter.rs), admit the unique raw `server_error(impl std::fmt::Display)` only when a reviewed qualified `rustok_ai::AiManagementService` AiResult immediately propagates from an explicit SSR endpoint. The service's db_err maps backing diagnostics to AiError::Runtime. The exact canonical [AuthorizedBrowserClient](../../crates/modules/rustok-auth/ui/src/ui/leptos/client.rs) changes browser metadata while retaining standard response wire types; the pinned macro chooses Client separately from Protocol. Allow this exact client option solely for the AI owner; unknown clients, protocol/codec overrides, shadows, deferred/unused errors and bounded messages remain excluded. Share the reviewed arity catalog with the GraphQL owner selector; report the shared mapper once.
- **Region admin SSR owner:** the exact [native adapter](../../crates/modules/rustok-region/admin/src/transport/native_server_adapter.rs) forwards the database-backed RegionResult via `ServerFnError::new` (the transparent Database variant preserves DbErr). Require the explicit owner import, unique immutable local RegionService constructor and exact method/arity; allow the known list success-only iterator chain. The get_region site is admitted only in the unique typed load_region_detail helper whose awaited result is directly returned by an admitted endpoint using that service. Report the three direct sites and shared detail helper, not every caller. Exclude other types, shadows, deferred/discarded results, uncalled helpers, unmodeled projections, custom codecs and bounded messages. The [owner Region read port](../../crates/modules/rustok-region/src/services/region/read_port.rs) classifies Database into a fixed unavailable message and is a clean control.
- **Brand admin SSR owner:** the exact [native adapter](../../crates/modules/rustok-brand/admin/src/transport/native_server_adapter.rs) forwards raw BrandResult errors through `.await.map_err(|e| ServerFnError::new(e.to_string()))?` on directory/detail reads and the returned create/update/delete command branches. Require canonical BrandService and BrandPort imports, the unique immutable local constructor (or exact logo/event-bus builder chain), the reviewed method/arity, direct closure binding and immediate propagation. Only the explicit returned command match with visible unguarded corresponding arms is admitted. Share the local service proof with Region; exclude unknown ports/builders/traits, competing bindings, deferred/discarded results, custom codecs and bounded messages. The [public Brand port](../../crates/modules/rustok-brand/src/services/brand/public_ports.rs) bounds Database/Outbox failures; it is a clean control.
- **Public Pages route SSR owner:** the exact [host route adapter](../../crates/modules/rustok-pages/storefront/src/transport/host_route_adapter.rs) exposes raw TenantResult/PagesResult diagnostics from the fallback tenant lookup, route resolution, page get and public artifact-existence check. Require the canonical explicit owner imports, the unique immutable local PageRouteService constructor, the known inline constructors/method arities, explicit default server endpoint and direct propagation through the visible else/locale-loop statements. The route/page unguarded Err(binding) arms explicitly return Err(ServerFnError::new(raw)); the other two calls immediately propagate via the canonical constructor/raw closure. Preserve intentional not-found, conflict and forbidden handling. Reject other owners, shadowed bindings, deferred code, unknown loops/constructors, guarded raw arms and custom codecs. The match-only source prefilter explicitly admits this exact native owner.
- **Public Profiles SSR owner:** the exact [native adapter](../../crates/modules/rustok-profiles/storefront/src/transport/native_server_adapter.rs) returns unguarded `Err(error)` from the reviewed ProfilePresentationService handle lookup via `return Err(ServerFnError::new(error.to_string()))`. Require the canonical service import, exact for_audience constructor, type-preserving social/taxonomy builder chain, method/arity, explicit default SSR endpoint and visible direct match, with unambiguous bindings. ProfileError::Database transparently retains DbErr; the ProfileByHandleNotFound arm deliberately conceals absence/visibility and is excluded. Share the Pages match-return proof; admit the exact match-only Profiles owner in the prefilter. Unknown owners/builders, custom codecs, shadowing, guarded errors, deferred code, bounded messages and local unreturned results remain excluded.
- **Pages data and Navigation storefront SSR owners:** the exact [Pages data adapter](../../crates/modules/rustok-pages/storefront/src/transport/native_server_adapter.rs) and [Navigation active-menu adapter](../../crates/modules/rustok-navigation/storefront/src/transport/native_server_adapter.rs) now require the host-resolved scope. The earlier database-backed fallback no longer applies. Pages additionally propagates its immutable PageService public slug/list reads and the selected-page branch's PageBuilderArtifactService cache-builder lookup through the canonical constructor; its success-only map preserves error propagation. Navigation returns the visible active-menu match with raw remaining Err(binding) mapped into ServerFnError. Require canonical owner imports, the exact documented constructors/builders, method arity and direct ? or returned match boundary; no arbitrary match/alias inference. Bounded channel errors, deliberate menu/locale absence and request-only homepage fail-closed behavior stay excluded.

### P-RUST-GRPC-ERROR-STATUS-MISMATCH — Error variant translated to incompatible gRPC status

- **Category:** Direct delegation and error boundary review. **Review:** Unguarded explicit error variant maps to Err(tonic::Status::<contrasting status>(...)) for narrow NotFound/AlreadyExists or InvalidArgument/Unavailable pairs. Domain/transport policy remains owner review.
- **Correction:** Verify actual owner signatures, authority, policy and error contracts before changing behavior. This is an advisory source candidate, not proof.

Local statement-sequence rules conservatively stop at outer `cfg`/`cfg_attr` boundaries, including multi-statement lookahead and literal gaps. Test-only expression blocks and match arms are excluded from the native Rust-pattern visitor; mixed test/production cfg remains eligible. Direct delegation treats an explicit parameter used as the method receiver as consumed rather than omitted. Guarded patterns are not treated as unconditional error mappings.

Nested conditional returns do not establish unconditional guards or first-item exits. When a cache removal followed by a mutation matches both the specific cache invalidation ordering and the generic partial-mutation rule, report only the specific cache ordering candidate for that pair.

### P-RUST-EMPTY-LOOKUP-CONTRACT — Distinguish an empty provider from an implemented lookup

- **Category:** Operation completeness. **Failure:** ignoring lookup inputs and returning None or an empty collection can disguise missing implementation as an authoritative absence.
- **Canonical review:** implement the lookup or document and test the intentional empty provider contract.

### P-RUST-PASSTHROUGH-FUNCTION — Review private forwarding boundaries for actual value

- **Category:** Abstraction cost. **Failure:** forwarding-only helpers can accumulate indirection without adding a policy, type adaptation or useful ownership boundary.
- **Canonical review:** retain deliberate adapters, stable names and test seams. Simplify only when the boundary does not add value.

### P-RUST-ERROR-CAUSE-DISCARDED — Preserve error causes until a deliberate boundary

- **Category:** Failure diagnostics. **Failure:** replacing an error with a constant while ignoring its cause loses distinctions and local diagnostic context.
- **Canonical review:** retain source information or deliberately record and translate failures at the owning boundary. Preserve required redaction and do not leak secrets.
- **Evidence:** [Clippy map_err_ignore](https://rust-lang.github.io/rust-clippy/rust-1.100.0/index.html#map_err_ignore), available to Doctor through `--cargo-diagnostics`, not a duplicate source rule.

### P-RUST-IGNORED-ARGUMENT-SUCCESS — Verify success reports against visible work

- **Category:** Logic and operation completeness. **Failure:** unconditionally returning Ok(()) while ignoring explicit inputs may report success without performing required work.
- **Canonical review:** implement the operation and surface failures, or document a deliberate no-op under the owner contract. Never infer an operation's required effects from its name alone.

### P-RUST-OVERGENERALIZED-GENERICS — Keep generic bounds proportional to the actual contract

- **Category:** API and type-system complexity. **Failure:** unnecessary type parameters, blanket bounds, or abstraction layers make APIs harder to use, increase monomorphization, and can constrain callers without providing a real capability.
- **Canonical review:** require only the traits and relationships the implementation uses. Keep abstraction when it enables real reuse, independent testing, or extension; do not generalize a single concrete operation without a consumer need.
- **Evidence:** [Rust API Guidelines — generic parameters](https://rust-lang.github.io/api-guidelines/flexibility.html#functions-minimize-assumptions-about-parameters-by-using-generics-c-generic).

### P-RUST-STRINGLY-TYPED-API — Represent domain distinctions with types

- **Category:** Type safety and API design. **Failure:** using arbitrary strings or primitive integers for finite statuses, identity kinds, units, or security modes allows invalid and ambiguous values to cross API boundaries.
- **Canonical review:** use enums, newtypes, and validated domain types to encode distinctions and invariants. Keep strings at serialization and external-input boundaries, then parse them into the canonical type.
- **Evidence:** [Rust API Guidelines — newtypes and custom argument types](https://rust-lang.github.io/api-guidelines/type-safety.html).

### P-RUST-BOOLEAN-PARAMETER-TRAP — Do not hide multiple operation modes behind positional booleans

- **Category:** API clarity. **Failure:** calls such as `run(true, false)` obscure intent and make adding new modes error-prone.
- **Canonical review:** use a named options struct, builder, or enum when parameters represent independent choices or mutually exclusive modes. Keep a boolean when it is genuinely a single, obvious predicate and the call site remains clear.
- **Evidence:** [Rust API Guidelines — arguments convey meaning through types](https://rust-lang.github.io/api-guidelines/type-safety.html#arguments-convey-meaning-through-types-not-bool-or-option-c-custom-type).

### P-RUST-ERROR-TYPE-ERASURE — Preserve typed errors until the owning boundary

- **Category:** Error semantics and observability. **Failure:** converting errors to String or discarding their source chain too early loses machine-readable causes, retry classification, and useful context for callers.
- **Canonical review:** preserve domain and infrastructure error types through internal boundaries; add context without erasing the source. Convert to a user-facing message only at the presentation boundary. Dynamic error objects remain valid at appropriate application boundaries.
- **Evidence:** [Rust API Guidelines — meaningful error types](https://rust-lang.github.io/api-guidelines/interoperability.html); [Rust error design](https://nrc.github.io/error-docs/error-design/error-handling.html).

### P-RUST-DEFAULT-INVALID-STATE — Do not let Default construct an invalid domain value

- **Category:** Domain modeling. **Failure:** a derived or hand-written Default implementation can create a value that violates required identity, status, amount, or lifecycle invariants, allowing invalid state to exist before validation.
- **Canonical review:** implement Default only when there is a meaningful valid default. Otherwise use an explicit constructor or builder that requires the invariant-bearing inputs. This is distinct from the narrower serialized-field rule `P-RUST-SERDE-REQUIRED-DEFAULT`.
- **Evidence:** [Rust API Guidelines — common traits](https://rust-lang.github.io/api-guidelines/interoperability.html); [Rust API Guidelines — builders](https://rust-lang.github.io/api-guidelines/type-safety.html#builders-enable-construction-of-complex-values-c-builder).

### P-RUST-DEREF-ABUSE — Do not use Deref as general inheritance or implicit conversion

- **Category:** API predictability. **Failure:** implementing Deref on ordinary domain types to expose unrelated inner methods creates surprising method resolution and couples the wrapper API to its representation.
- **Canonical review:** implement Deref primarily for smart-pointer-like types with transparent target semantics. Prefer explicit methods, AsRef, Borrow, or named accessors for ordinary domain wrappers.
- **Evidence:** [Rust API Guidelines — only smart pointers implement Deref](https://rust-lang.github.io/api-guidelines/predictability.html#only-smart-pointers-implement-deref-and-deref-mut-c-deref).

#### Unsafe code and representation invariants

### P-RUST-UNSAFE-BLOCK-INVARIANT — Make every unsafe block locally auditable

- **Category:** Memory safety. **Failure:** unsafe operations without a nearby explanation of the exact preconditions and invariants make it difficult to verify pointer validity, alignment, aliasing, initialization, and lifetime assumptions.
- **Canonical review:** minimize unsafe scope, state the safety invariant at the call site, and prove every unsafe precondition from the surrounding code. A SAFETY comment records a proof obligation; it does not make an unsound operation safe.
- **Evidence:** [Rustonomicon](https://doc.rust-lang.org/nomicon/); [Rust Reference — undefined behavior](https://doc.rust-lang.org/reference/behavior-considered-undefined.html).

### P-RUST-TRANSMUTE-OVERUSE — Prefer checked conversions over bit reinterpretation

- **Category:** Unsafe representation. **Failure:** using transmute for ordinary numeric conversion, pointer conversion, or layout assumptions bypasses type validity and representation guarantees.
- **Canonical review:** prefer From/Into, TryFrom/TryInto, byte-order-aware parsing, or a representation-checked abstraction such as bytemuck/zerocopy when its trait contract is satisfied. For every remaining transmute, prove equal size, valid target bit patterns, alignment, aliasing, and lifetime requirements.
- **Evidence:** [Rustonomicon — transmutes](https://doc.rust-lang.org/nomicon/transmutes.html); [Rust Reference — type layout](https://doc.rust-lang.org/reference/type-layout.html).

### P-RUST-UNBOUNDED-RAW-LIFETIME — Bound references created from raw pointers

- **Category:** Unsafe lifetime safety. **Failure:** dereferencing a raw pointer into a reference without a lifetime tied to a real owner can create an unbounded lifetime that outlives the allocation.
- **Canonical review:** bind the returned reference to an explicit input lifetime or keep the pointer operation inside a narrowly scoped unsafe abstraction whose owner guarantees validity. Never infer that a raw pointer is valid for `'static`.
- **Evidence:** [Rustonomicon — unbounded lifetimes](https://doc.rust-lang.org/nomicon/unbounded-lifetimes.html).

### P-RUST-MAYBEUNINIT-PROOF — Prove complete initialization before assume_init

- **Category:** Unsafe initialization. **Failure:** calling `assume_init` before every field and every non-padding byte required by `T` contains a valid initialized value, including on all error and panic paths, is undefined behavior.
- **Canonical review:** track exactly which elements are initialized, ensure cleanup drops only initialized elements, and call assume_init only after the proof is complete. Prefer safe constructors and initialized buffers unless the performance benefit is measured and the proof is maintainable.
- **Evidence:** [Rustonomicon — uninitialized memory](https://doc.rust-lang.org/nomicon/uninitialized.html).

### P-RUST-DISCARDED-RAW-OWNER — Preserve transferred raw ownership

- **Category:** Memory and resource lifecycle. **Failure:** discarding the result of an owning into_raw operation loses the explicit ownership handle or strong reference, and automatic cleanup no longer runs.
- **Canonical review:** keep the safe owner or document an explicit ownership transfer and matching release operation. Never reconstruct ownership more than once.

### P-RUST-FORGOTTEN-FRESH-OWNER — Avoid immediately forgetting fresh owners

- **Category:** Resource lifecycle. **Failure:** passing a fresh Box, Rc or Arc to mem::forget skips normal destruction or reference-count release.
- **Canonical review:** retain normal ownership unless a deliberate lifetime leak or transfer is part of the contract.

### P-RUST-REDUNDANT-MANUALLYDROP — Avoid immediate manual-destruction wrapper round trips

- **Category:** Ownership and destruction. **Failure:** wrapping and immediately unwrapping ManuallyDrop does not use its destructor-control behavior.
- **Canonical review:** keep the original value where type and destruction semantics permit.

### P-RUST-RAW-OWNER-ROUND-TRIP — Avoid unnecessary raw ownership boundaries

- **Category:** Unsafe ownership. **Failure:** immediately converting an owner into raw form and reconstructing the same kind of owner adds an unsafe boundary without visible pointer use.
- **Canonical review:** retain the safe owner when equivalent. Review type, allocator and ownership constraints before removing an explicit boundary.

### P-RUST-REDUNDANT-ZERO-FILL — Avoid duplicate safe buffer initialization

- **Category:** Memory traffic. **Failure:** zero-filling a freshly zero-initialized byte array with no intervening operation can repeat initialization work.
- **Canonical review:** keep one safe initialization; measure generated code and never replace safe initialization with unproven uninitialized storage.

### P-RUST-REDUNDANT-UNSAFE-BLOCK — Keep unsafe scope tied to actual operations

- **Category:** Unsafe auditability. **Failure:** empty or literal-only unsafe blocks introduce a misleading safety boundary.
- **Canonical review:** remove the unsafe marker where no unsafe operation is needed; retain narrow, justified unsafe scopes.

### P-RUST-RAW-POINTER-ALIASING — Preserve aliasing and exclusivity when using raw pointers

- **Category:** Unsafe memory model. **Failure:** raw-pointer code can create overlapping mutable references, mutate through a shared reference, or retain pointers across reallocation or destruction. The compiler may optimize under Rust's reference aliasing guarantees.
- **Canonical review:** document pointer provenance, validity, alignment, aliasing, mutation, and lifetime for each unsafe abstraction. Use raw pointers only where a safe borrow cannot express the required operation, and create references only when their full contract holds.
- **Evidence:** [Rustonomicon — aliasing](https://doc.rust-lang.org/nomicon/aliasing.html); [Rustonomicon — ownership](https://doc.rust-lang.org/nomicon/ownership.html).

### P-RUST-PIN-UNSAFE-PROJECTION — Preserve structural pinning invariants

- **Category:** Unsafe pinning. **Failure:** using `Pin::get_unchecked_mut`, `Pin::new_unchecked`, or a custom projection without proving that pinned fields are never moved can invalidate self-referential or address-sensitive values.
- **Canonical review:** use safe pin projection or a well-reviewed projection abstraction where possible. For manual projection, identify which fields are structurally pinned, which may move, and how Drop preserves the pinning contract.
- **Evidence:** [Rust standard library — Pin](https://doc.rust-lang.org/std/pin/struct.Pin.html); [Rust standard library — pinning and structural projection](https://doc.rust-lang.org/std/pin/).

### P-RUST-ZEROED-INVALID-TYPE — Do not assume an all-zero bit pattern is a valid value

- **Category:** Unsafe initialization. **Failure:** `mem::zeroed` or zeroed MaybeUninit storage can create invalid values for references, NonZero types, enums, and other types whose valid bit patterns exclude zero.
- **Canonical review:** use a valid constructor or MaybeUninit with explicit field initialization. Prove that every produced bit pattern is valid for the exact target type before constructing a Rust value.
- **Evidence:** [Rust standard library — mem::zeroed safety](https://doc.rust-lang.org/std/mem/fn.zeroed.html); [Rustonomicon — uninitialized memory](https://doc.rust-lang.org/nomicon/uninitialized.html).


#### Performance validation

### P-RUST-UNMEASURED-PERFORMANCE-CHANGE — Require representative evidence for performance rewrites

- **Category:** Performance engineering. **Failure:** changing allocators, hashers, cache-line padding, field layout, collection types, dispatch strategy, or buffer ownership based only on intuition can move costs elsewhere or regress real workloads.
- **Canonical review:** identify the hot path, record a baseline, benchmark representative input distributions, and profile CPU, allocations, and memory/cache behavior before and after. Check both throughput and latency where relevant. Treat microbenchmarks as evidence for a narrow operation, not proof of end-to-end improvement.
- **Evidence:** [Rust Performance Book — benchmarking](https://nnethercote.github.io/perf-book/benchmarking.html) and [profiling](https://nnethercote.github.io/perf-book/profiling.html); [Pragmatic Rust Guidelines — identify and profile hot paths](https://microsoft.github.io/rust-guidelines/guidelines/performance/#identify-profile-optimize-the-hot-path-early-m-hotpath).

#### Native Doctor AST detector scope

The following patterns have native, Doctor-owned best-effort syn AST checks.
They do not invoke Clippy or depend on Clippy lint output. Every result remains
heuristic because the scanner does not resolve Rust types, macro expansions,
borrow-checker facts, or interprocedural data flow.

- P-RUST-UNNECESSARY-CLONE: detects a .clone() result directly borrowed or immediately inspected through a narrow read-only view method (for example, as_ref or as_str). It does not classify deep versus shallow clone; in particular, Arc/Rc cloning is a reference-count operation and may be intentional.
- P-RUST-UNNECESSARY-OWNED-CONVERSION: detects .to_owned() and .to_vec() results directly borrowed or immediately viewed through a narrow method (as_ref, as_str, as_bytes, as_slice, or iter). It deliberately does not classify .to_string() or general inspections such as len/contains because formatting and type-specific behavior may make those conversions necessary. It does not follow values through bindings or prove that the consumer does not retain them.
- P-RUST-ZERO-COPY-OPPORTUNITY: detects returned generic types constrained by DeserializeOwned or an equivalent higher-ranked Deserialize bound when a typed function argument is immutable &str, &[u8], &String, or &Vec<u8>. Also reports qualified serde_json::from_value of a direct clone of a local, one local dereference, or one field on a local, immediately consumed by map_err(...) or ok(). Also detects a literal-key selection using local.get(...).cloned().unwrap_or_else(|| local.clone()) before a qualified from_value followed by map_err/ok, directly or as an adjacent named local consumed by the next local initializer. Different roots/keys computed at runtime, intervening uses and broader aliases are excluded. Preserve present null or malformed nested fields instead of falling back. Direct is_ok/is_err status consumers remain P-RUST-JSON-CLONE-FOR-STATUS. No inferred aliases, general computed clone receivers, borrowed-output requirement, or proof of equivalent custom visitor behavior.
- P-RUST-LIFETIME-ESCAPE-HACK: detects Box::leak calls. It does not prove that the allocation is unbounded or unintended; deliberate process-lifetime storage can be valid when explicitly owned and bounded.
- P-RUST-STRING-FORMAT-ALLOCATION: compiler-owned; imports only explicit clippy::format_push_string diagnostics. Source-only push_str(&format!(...)) and += &format!(...) are no longer matched.
- P-RUST-INTERMEDIATE-COLLECT: detects explicit conventional collect::<Vec<_>>() immediately followed by into_iter(), len(), or is_empty(), or directly used as a chain/zip argument. Also detects a direct split_whitespace().collect::<Vec<_>>().join(" ") chain without a named token collection. A named Vec collected directly from a literal-delimiter split also qualifies when the next expression begins with exact small count equality (or two alternatives) and reads the Vec by indexing or iterating it. This extension excludes bounded splits, length-only consumers and shadowed bindings. The direct literal-delimiter split → Vec → len() shape is also left to opt-in Clippy `needless_collect`. Custom-qualified Vec spellings are excluded. Also detects the direct qualified serde_json::to_vec/to_string byte-count consumers, bounded named JSON size guards (including the narrow selected-root casted field guard), checked named byte-count conversion and the narrow imported/qualified SHA-256 return-boundary consumption described above, including direct inline stateful updates and selected-root stateful/named-result/file-local helper SHA-256 provenance; no general def-use or macro resolution. Also detects an entire cloned JSON array immediately consumed through unwrap_or_default().into_iter().filter_map(...).collect() when a typed row JSON read or qualified parsed JSON produces an array for a narrow string projection, or Value::as_array feeds qualified per-item from_value in a direct match. A lazy uncollected iterator, unknown input/projection and the already borrowed traversal are excluded. It does not resolve aliases, prove allocation cost, or prove that lazy iteration preserves eager evaluation and destructor timing.
- P-RUST-REPEATED-SHRINK-TO-FIT: detects argument-free shrink_to_fit() inside repeatedly evaluated loop regions. Receiver types, capacity changes, and workload are not resolved.
- P-RUST-VEC-FRONT-REMOVE: detects .remove(0) in repeatedly evaluated loop regions. Receiver types and loop trip counts are not resolved. Both loop checks exclude the current for-loop iterable expression and reset inherited loop context for nested functions, closures, and async blocks; loops inside those bodies are checked independently.
- P-RUST-HASHMAP-DOUBLE-LOOKUP: detects an if without else containing a negated contains_key and a sole immediate insert with matching simple path or literal keys (including a direct clone of a path key) on the same stable syntactic local/field receiver. Different keys, nested branches, intervening statements and method-derived receivers are excluded. It does not prove the receiver is a HashMap, Clone equivalence or that Entry preserves evaluation order.
- P-RUST-UNNECESSARY-BOXING: detects Box<Vec<_>>, Box<String>, Vec<Box<_>>, and direct Box::new(Vec/String constructor) forms. Recursive layout, pinning, ABI, and stable-address requirements still need review.
- P-RUST-PACKED-LAYOUT-MISUSE: detects repr(packed) and repr(C, packed(N)) on structs and unions. It does not inspect field accesses or prove undefined behavior; packed layouts may be required by a wire format or external ABI.
- P-RUST-LINKEDLIST-LOCALITY: detects LinkedList type paths and constructors. It does not prove that the workload is sequential or that node splicing is unnecessary.
- P-RUST-TRANSMUTE-OVERUSE: detects calls named transmute or transmute_copy; it does not prove that a particular conversion is unsound.
- P-RUST-MAYBEUNINIT-PROOF: detects assume_init family operations; it does not track which fields or elements were initialized.
- P-RUST-ZEROED-INVALID-TYPE: detects calls named zeroed; it does not resolve the result type's valid bit patterns.
- P-RUST-PIN-UNSAFE-PROJECTION: detects unchecked Pin construction and projection operations; it does not prove the pointee's address-stability contract.
- P-RUST-UNSAFE-BLOCK-INVARIANT: reports unsafe blocks without a nearby real comment with a leading case-insensitive SAFETY: label in a small source window. Arbitrary prose containing the label, such as TODO or UNSAFETY:, is not a recognized rationale. A nearby comment is not proof of soundness, and a documented invariant outside the window may produce a candidate.

- P-RUST-REFERENCE-COUNTING-OVERUSE: detects Rc::new/Arc::new immediately viewed via a narrow read-only method, or assigned to an immutable untyped local whose subsequent visible block uses are exclusively narrow read methods. Moves, clone calls, unknown uses, macros, closures, nested items and shadowing invalidate local candidates. The local suffix must contain at most 64 statements; conditional boundaries and incomplete scans invalidate the candidate. It does not prove that a representation or shared lifetime is unnecessary.
- P-RUST-UNNECESSARY-NESTED-INDIRECTION: detects direct Box/Rc/Arc type nesting with conventional standard-library spellings. Aliases, custom pointer types, recursive representation and actual memory access costs are not resolved.
- P-RUST-OVERALIGNMENT: reports explicit literal power-of-two repr(align(N)) of at least 64 bytes on structs, unions and enums. This threshold selects large alignment requests for review; it is not a cache-line size assumption or proof of unjustified padding.
- P-RUST-LARGE-STACK-ALLOCATION: reports local explicitly typed primitive arrays or repeated primitive literals with a known fixed-width element size and literal length totaling at least 64 KiB. Constants, inferred unsuffixed numeric element types, target-dependent widths, nested arrays and macro expansion are not evaluated. This measures source-level element storage, not actual stack placement.
- P-RUST-LOCK-FOR-ATOMIC: compiler-owned; imports explicit opt-in clippy::mutex_atomic and clippy::mutex_integer diagnostics as heuristic advisories. Source-only type matches are retired. Even a typed diagnostic does not prove an unchanged synchronization contract, target atomic support, memory ordering or independent operations; async/custom mutexes and fields outside Clippy coverage remain owner-review concerns.
- P-RUST-OWNED-ARGUMENT-NOT-CONSUMED: detects immutable owned String/Vec arguments in private non-async Rust free functions whose body uses the argument exclusively as receiver of narrow read-only methods. Unknown uses, moves, macros, shadowing, closures and nested items invalidate candidates. Trait methods, public APIs and caller contracts are outside this check.

- P-RUST-SMALLVEC-OVERUSE: detects conventional SmallVec<[primitive; literal]> type spellings with at least 1 KiB of known inline element storage. It does not measure actual type size or collection length distributions.
- P-RUST-REUSE-HOT-ALLOCATIONS: detects local Vec/String::with_capacity with a positive integer literal inside a repeated loop region. It does not establish allocator calls or whether the value escapes each iteration.
- P-RUST-UNPLANNED-COLLECTION-GROWTH: detects a mutable Vec::new binding immediately followed by an exclusive literal range loop with at least 32 iterations and a sole direct push of the loop binding into that Vec. It does not evaluate general bounds or prove an allocation strategy is optimal.
- P-RUST-BLOCK-ON-IN-ASYNC: detects qualified synchronous block_on functions from futures, pollster, async-std and Tokio runtime UFCS inside async bodies. The execution context resets for nested synchronous functions and closures. Unresolved receiver methods and imports are outside the check.
- P-RUST-UNNECESSARY-TASK-SPAWN: detects a qualified Tokio spawn call immediately awaited; panic, cancellation, task-local state and scheduling semantics must be reviewed before removing the task. The positively identified retained-guard Storage probe call is excluded by its exact AST anchor; generic, unknown and regressed task shapes retain the ordinary review.
- P-RUST-UNBOUNDED-TASK-FANOUT: detects a qualified Tokio spawn result pushed directly into a collection inside a loop. It does not prove missing admission, unbounded input or actual concurrency; bounded workloads may match.

- P-RUST-ASYNC-MUTEX-OVERUSE: detects a single tail expression inspecting len/is_empty directly on lock().await of an explicitly typed Tokio Mutex parameter, or the corresponding immediate qualified Tokio Mutex::lock UFCS expression in an async body. It does not resolve aliases, other callers, lock contention, or general guard lifetimes.
- P-RUST-BOOLEAN-PARAMETER-TRAP: detects adjacent literal boolean arguments at a direct path or method call. It does not prove an API is confusing or resolve argument semantics.
- P-RUST-STRINGLY-TYPED-API: detects private Rust free functions whose single tail match dispatches an immutable borrowed str parameter over at least three distinct string literals and a wildcard, without guards. Parsing and protocol boundaries may legitimately match.
- P-RUST-ERROR-TYPE-ERASURE: detects map_err with a single untyped closure binding immediately converted through its argument-free to_string method. It does not resolve the receiver or determine whether presentation-boundary conversion is appropriate.
- P-RUST-ALLOCATING-TELEMETRY-HOTPATH: detects qualified log/tracing level macros in repeated loop regions with a literal format string and a direct nested format! argument. Structured macro fields, aliases, event enablement and actual hotness are outside this detector.

- P-RUST-OVERGENERALIZED-GENERICS: detects repeated identical simple positive trait paths or lifetime bounds on a declared type parameter, including repetitions between inline and where bounds. Skips trait generic arguments, higher-ranked predicates and unresolved equivalences. Does not decide whether distinct bounds are necessary.
- P-RUST-REDUNDANT-COW: detects conventional Cow::Owned followed immediately by argument-free into_owned. Borrowed variants and later conversions are not matched.
- P-RUST-REDUNDANT-REFCELL: detects immediate new/into_inner chains or UFCS round trips for conventional RefCell paths. Does not infer local borrow lifetimes or shared mutation requirements.
- P-RUST-REDUNDANT-PIN: detects immediate safe Pin::into_inner(Pin::new(...)) round trips; does not analyze unsafe pinning or futures.
- P-RUST-IDENTITY-CONVERSION: detects primitive From calls on same-type suffixed numeric, bool, char and byte literals. Custom qualified types and unresolved or unsuffixed numeric inputs are excluded.

- P-RUST-UNBOUNDED-CHANNEL: recognizes qualified unbounded constructors from Tokio, std mpsc, futures, crossbeam, flume and async-channel. External admission and actual queue growth are not resolved.
- P-RUST-POISON-RECOVERY: recognizes qualified std Mutex::lock and RwLock::read/write UFCS with immediate unwrap_or_else(PoisonError::into_inner). Explicit repair closures and other unresolved lock paths are not matched.
- P-RUST-ASYNC-BUSY-WAIT: detects empty or single qualified spin_loop call bodies of loop/while expressions in async contexts. While conditions containing an await or macro are conservatively excluded.
- P-RUST-RETRY-WITHOUT-BOUND: detects a loop with a sole two-arm match, Ok(_) breaking and Err(_) continuing without guards. Does not resolve operation-internal timing, cancellation or bounds.
- P-RUST-RUNTIME-CREATION-IN-LOOP: detects qualified Tokio Runtime::new calls in repeated loop regions.
- P-RUST-THREAD-SPAWN-IN-LOOP: detects qualified std::thread::spawn calls in repeated loop regions. No thread count or lifecycle proof is implied.

- P-RUST-DROP-BLOCKING: detects qualified blocking calls in conventional Drop implementations; also reviews a direct unqualified call to a qualifying private synchronous root-file filesystem helper. No receiver type, blocking duration or transitive helper-call graph is resolved.
- P-RUST-DROP-PANIC: detects explicit standard-spelling panic, assertion, unreachable, todo, unimplemented and qualified panic_any sites in Drop bodies; skips deferred closures, async blocks and nested items. Unwrap/expect are separately reviewed by P-ZERO-PANIC-PROD.
- P-RUST-BLOCKING-TASK-CANCELLATION: detects direct qualified spawn_blocking handles immediately aborted or passed by value to qualified Tokio timeout/timeout_at. It does not prove task execution began or that cancellation ownership was lost.
- P-RUST-IO-ERROR-DISCARDED: detects direct ok() conversion on qualified standard filesystem calls and immediate unwrap_or_default on standard fs::read/read_to_string, including unshadowed explicit root std::fs module imports in direct function/method bodies, plus the direct qualified read_dir/filter_map(Result::ok) entry-discard shape. The empty-read fallback is also checked in actual build.rs files (not examples or tests); an exact read-to-write local provenance match adds consequence evidence without duplicating the finding. Other production AST rules remain excluded from build scripts. Deferred bodies, custom modules, local items, glob/conditional and generic shadowing, and async I/O defaulting remain unassessed. It does not prove every error is required to propagate at that boundary.

- P-RUST-CLONE-BEFORE-FILTER: detects leading local initialization from an explicitly typed Option<&serde_json::Value> parameter, cloned before a direct is_object/is_array/is_string predicate on its closure binding (optionally followed by unwrap_or_else). Excludes null-only rejection, computed/mutating predicates, shadowed or unresolved bindings, and already-filtered borrows. Iterator cloned().filter is left to default Clippy iter_overeager_cloned; no source duplicate.
- P-RUST-COUNT-FOR-EXISTENCE: detects iter().count() or iter().filter(...).count() in == 0, != 0, > 0 or reversed equivalent comparisons. Does not infer iterator purity or complexity.
- P-RUST-REDUNDANT-WHITESPACE-ADAPTER: detects a direct filter whose sole predicate is negated is_empty() on the bound token after split_whitespace()/split_ascii_whitespace(), or a direct map(str::trim) after the Unicode split only. It does not follow transformed tokens or resolve custom method types.
- P-RUST-CHAR-COUNT-FOR-LIMIT: detects direct chars().count() > N or N < chars().count() for positive unsuffixed or usize literals, plain named limits, and simple crate/self/super paths. Already-bounded iterators, exact counts, byte counts and computed bound expressions are not reported. This advisory does not infer a runtime speedup.
- P-RUST-JSON-CLONE-FOR-STATUS: reports a direct zero-argument clone of a local, one dereference of a local, or one field feeding qualified serde_json::from_value followed directly by is_ok() or is_err(). It excludes cases that consume the decoded value or use a computed clone receiver.
- P-RUST-REPEATED-LINEAR-LOOKUP: reports the existing leading mapping-closure lookup, the bounded for-loop shape and the direct iterator-filter membership shape above, sharing initializer and comparison recognition but retaining the original narrower mapping contract (no accessor calls). Short result-consumer chains are recognized. The additional optional-position form requires a direct iter/into_iter mapping with a struct result whose leading field uses outer.named_field.and_then(|key| captured_local_or_field.iter().position(|item| item.named_field == key)); one expression-only callback block is allowed. Missing keys, first-match order and duplicates must be preserved. Row-local sources, other keys, earlier struct-field effects, arbitrary index lookups, types and cardinalities are unresolved.
- P-RUST-REPEATED-FILTER-NORMALIZATION: reports the leading `captured_text.trim().to_lowercase()` or ASCII equivalent inside the leading `if let Some(..) = captured_option` of a direct `local.iter().filter(|row| { ... })` predicate. The capture must be a plain local distinct from the row parameter. AST evidence does not establish receiver types or invariance across iterations.
- P-RUST-LITERAL-REPLACE-CHAIN: reports one candidate for a qualifying chain of four or more adjacent replace calls using distinct nonempty string patterns and distinct literal string replacements. The source check does not resolve receiver types or replay replacement order.
- P-RUST-REPEATED-SORT: detects adjacent same-name local receiver calls to the same argument-free sort/sort_unstable method. Does not resolve receiver types or comparator effects.
- P-RUST-SORT-FOR-EXTREMUM: detects the last three block statements forming a mutable explicitly typed Vec binding, its direct sort, and a tail into_iter().next()/next_back() expression. Does not infer tie or drop behavior.
- P-RUST-JSON-ROUND-TRIP: detects direct qualified serde_json from_value(to_value(...)?) and from_str/from_slice with borrowed matching serializer results using ?. Does not resolve schema or validation requirements.
- P-RUST-STRING-REBUILD-IN-LOOP: detects repeated local assignment of format!("{}{}", same_binding, suffix). Does not resolve destination type, formatting effects or actual allocations.

- P-RUST-DISCARDED-RAW-OWNER: detects a conventional Box/Rc/Arc::into_raw call in a semicolon expression or attribute-free let _ initializer. Does not follow stored or transferred pointers.
- P-RUST-FORGOTTEN-FRESH-OWNER: detects qualified std/core mem::forget of a direct conventional Box/Rc/Arc::new call. Intentional leaks are still review candidates.
- P-RUST-REDUNDANT-MANUALLYDROP: detects immediate conventional ManuallyDrop::into_inner(ManuallyDrop::new(...)).
- P-RUST-RAW-OWNER-ROUND-TRIP: detects immediate conventional matching owner-family from_raw(into_raw(...)); does not prove allocator or generic type equivalence.
- P-RUST-REDUNDANT-ZERO-FILL: detects an adjacent zero fill on a mutable local initialized with [0u8; positive literal]. Actual generated stores are not measured.
- P-RUST-REDUNDANT-UNSAFE-BLOCK: detects empty or literal-only unsafe blocks; skips test-only blocks and does not infer safety of calls or macros. Replaces missing-rationale findings in this narrow case.
- P-RUST-MAYBEUNINIT-PROOF additionally distinguishes direct conventional uninit followed by assume_init-family methods or direct assume_init/assume_init_read UFCS; target validity is unresolved.

- P-RUST-NAN-COMPARISON: detects ordinary comparison operators with explicitly spelled standard f32/f64 NaN constants. No float type resolution is performed.
- P-RUST-INTEGER-DIVISION-BEFORE-FLOAT: detects a cast to conventional f32/f64 of a division of nonnegative fixed-width unsigned literals, with an explicit left suffix and a nonzero remainder. It excludes inferred, signed and target-dependent operands.
- P-RUST-LITERAL-OVERFLOW-POLICY: detects wrapping/saturating add/sub/mul on explicit fixed-width unsigned literal receivers and compatible literal arguments when checked mathematical arithmetic falls outside the type range. Does not classify intentional overflow as a proven defect.
- P-RUST-UNCHECKED-ALLOCATION-SIZE: detects qualified Layout::from_size_align whose size is the direct product of a local path and qualified size_of. Bounds and checked arithmetic elsewhere are not resolved.
- P-RUST-REVERSED-LITERAL-RANGE: detects direct forward literal ranges with descending endpoints in for loops; excludes reverse adapters, equal endpoints, dynamic bounds and target-dependent typed operands.
- P-RUST-DURATION-UNIT-MISMATCH: detects qualified std/core Duration constructors and directly nested qualified accessors with different units, optionally with a u64 cast. Explicit arithmetic conversions and unresolved methods are excluded.

- P-RUST-REGEX-COMPILE-IN-LOOP: detects qualified regex::Regex::new and regex::bytes::Regex::new on string literals in repeated loop regions; excludes dynamic patterns and deferred bodies.
- P-RUST-FLUSH-IN-LOOP: detects qualified std::io::Write::flush and Tokio AsyncWriteExt::flush in repeated loop regions. Receiver types, batching and protocol contracts remain unresolved.
- P-RUST-UNBUFFERED-FILE-BYTES: detects std::io::Read::bytes(std::fs::File::open(...)?) and the corresponding immediate method call. Buffered and stored readers are excluded.
- P-RUST-INTERVAL-RECREATED-IN-LOOP: detects qualified Tokio interval and interval_at constructors in repeated loop regions, not existing timer ticks.
- P-RUST-HTTP-FULL-BODY-BUFFER: detects immediate bytes/text/json calls on direct reqwest::get(...).await? responses and the typed initial Content-Length preflight / adjacent awaited whole-body read described above. The documented Stripe, artifact HTTP, Automation and Security CAPTCHA stored-response owners are also recognized; other stored responses, unresolved aliases, other predicates and streaming are excluded. No actual body size or independent external limit is inferred.
- P-CLIENT-PER-REQUEST additionally recognizes qualified reqwest async/blocking Client::builder() and convenience get calls inside repeated loop regions as advisory AST findings, without proving a builder produces a client or a request executes.

- P-RUST-CONSTANT-ASYNC-FUNCTION: detects attribute-free private free async functions with no arguments or generic parameters and a literal/unit-only tail. Public, attributed, opaque-return and trait contracts are excluded.
- P-RUST-IMMEDIATE-CONSTANT-ASYNC: detects immediate await of a non-move, attribute-free async block with a literal/unit-only tail. Deferred work and move capture are excluded.
- P-RUST-BOXED-ASYNC-IMMEDIATE-AWAIT: detects immediate await of conventional Box::pin on a concrete async block. Recursive future sizing and other boxing requirements are unresolved.
- P-RUST-IDENTICAL-CONSTANT-BRANCHES: detects ordinary if/else blocks with identical literal/unit-only tails; does not discard condition evaluation or infer side effects. If-let and else-if are excluded.
- P-RUST-IGNORED-ARGUMENT-SUCCESS: detects attribute-free private free functions with conventional Result<(), E>, nonempty explicitly ignored inputs, and a sole Ok(()) tail; also detects inherited-visibility implementation methods with operation-shaped names and ignored nonreceiver inputs. Does not prove required side effects or classify intentional no-ops.

- P-RUST-SEQUENTIAL-HTTP-GET: detects adjacent attribute-free immutable local bindings of reqwest::get(literal).await? for distinct literal URLs and distinct names. Remote effects, independence and actual overlap benefits remain unresolved.
- P-RUST-REPEATED-FILE-READ: detects qualified std/Tokio read, read_to_string and File::open with a literal path in repeated loop regions. File freshness, cursor and replacement semantics remain unresolved.
- P-RUST-FILE-SYNC-IN-LOOP: detects qualified std/Tokio File::sync_all and sync_data in repeated loop regions. Does not establish whether synchronization can be batched without weakening durability.
- P-RUST-FULL-STREAM-BUFFER: detects direct read_to_end/read_to_string methods or qualified Read/AsyncReadExt calls on freshly opened standard/Tokio files or connected TCP streams with immediate ? (and await for Tokio). Also reviews the exact metadata-preflight/Vec-capacity/EOF accumulation, qualified metadata-preflight/whole-file read and bounded imported-root shapes described above; also recognizes the typed StorageRuntime whole-object chain described above. The exact Vault/Kubernetes workload credential/trust, AI/installer setup credential, host deployment YAML and server module manifest reads above are also recognized; other stored readers, take adapters and limits are not resolved.

- P-RUST-SLICE-MEMBERSHIP-IN-LOOP: detects local as_slice().contains(...) calls in repeated loop regions, and the exact adjacent fresh Vec ordered-dedup shape described above. No actual input size or production latency is established.
- P-RUST-LINEAR-MEMBERSHIP-FILTER: detects iter().filter with a single-binding closure directly testing another local as_slice().contains(*binding). Indexed membership and unresolved predicates are excluded.
- P-RUST-CLONE-BEFORE-SEARCH: detects clone().into_iter() immediately consumed by find, find_map, position, any or all. Collection and Clone costs are unresolved.
- P-RUST-ALLOCATING-SORT-KEY: detects sort_by_key/sort_unstable_by_key closures returning binding.to_string(), a direct named item field converted to String (including the witnessed field.as_str().to_string()), or such a component of a flat tuple of at most eight elements, including an expression-only closure block. Also detects a direct sort statement in a file-root function or method using an unshadowed, unique private unconditional file-root helper (one immutable reference parameter, explicit String or flat tuple return type with a directly converted String component, expression-only body), either by bare function reference or a unary forwarding closure on its item/borrowed named field. Nested scopes/items, unknown macro bindings, computed arguments and cached keys are excluded. Arbitrary Clone cost and actual allocation costs are unresolved.
- P-RUST-LINEAR-DEDUP-LOOP: detects a direct for body with a sole if !output.contains(&item) and sole output.push(item). Does not resolve output type, input cardinality or equality semantics.

- P-RUST-SELF-COMPARISON: Direct comparisons of the same simple name; NaN and overloaded comparisons can be intentional.
- P-RUST-REPEATED-CONDITION: Adjacent identical simple short-circuit operands or adjacent if/else-if predicates; no call expressions.
- P-RUST-CONTRADICTORY-CONDITION: Simple names or ordered name equality predicates with opposite polarity under && or ||; custom operators are unresolved.
- P-RUST-IDENTICAL-VALUE-BRANCHES: Ordinary simple-predicate if/else with sole same-name tails; distinct from literal branch detection.
- P-RUST-INVERTED-RESULT-GUARD: Direct named-receiver is_err returning Ok(()) or is_ok returning Err(...) in a sole explicit return; intentional recovery is possible.
- P-RUST-IGNORED-VALIDATION-RESULT: Direct validation/admission-named calls, including await, used as statements or wildcard initializers; explicit ? is excluded; unit-returning calls can be intentional.
- P-RUST-DISCARDED-CALCULATION: Discarded ordinary arithmetic over names/literals; overloaded operators and deliberate checks require review.
- P-RUST-CONFIG-SHADOWED-BY-LITERAL: Adjacent same-name local bindings from a direct config/settings field followed by a literal; configuration precedence remains owner review.
- P-RUST-IMMEDIATE-STATE-OVERWRITE: Adjacent literal assignments to the same simple name; no state graph or external observation is inferred.
- P-RUST-CALCULATION-OVERWRITTEN: Adjacent simple arithmetic initializer or assignment and literal replacement of the same name, including typed local bindings. Operator effects and drop behavior remain unresolved. Also examines up to three intervening unrelated literal bindings; other statements stop the scan.
- P-RUST-VALIDATION-BEFORE-SUCCESS: A validation/admission-named call (including await) bound immediately before a unit Ok return. Explicit error propagation is excluded; unit-returning validation and deliberate policies remain valid. Also examines up to three intervening unrelated literal bindings; other statements stop the scan.
- P-RUST-MUTATION-BEFORE-SUCCESS: A direct one-name-argument save/insert/update/delete/remove/persist-shaped call discarded or bound immediately before a unit Ok return. No fallibility or durable effect is inferred. Also examines up to three intervening unrelated literal bindings; other statements stop the scan.
- P-RUST-GUARD-TARGET-MISMATCH: An early rejecting authorization-like guard followed by a fallible mutation with a different simple argument, or an early is_none/is_err rejection followed by unwrap/expect on another named receiver. Actor/target relationships and independent invariants require owner evidence.
- P-RUST-MUTATION-BEFORE-VALIDATION: A direct fallible mutation followed immediately by a rejecting negated validation-like guard on the same simple argument. A postcondition inside a transaction may be intentional.
- P-RUST-REPEATED-MUTATION: Adjacent direct fallible mutation-like calls with identical simple receiver or unqualified function, method, and argument. Idempotency, receiver changes, and deliberately repeated effects are not established.
- P-RUST-VALIDATION-RESULT-REPLACED: A direct validation-like call bound to a name and immediately shadowed or assigned a boolean literal. No proof of a bypass or return type.
- P-RUST-STALE-VALIDATION: A rejecting negated validation-like guard, or a named result followed by its rejecting guard, with an intervening literal or different-name replacement of the checked argument before a direct fallible mutation of that name. Three/four adjacent statements; no alias or normalization inference.
- P-RUST-PARTIAL-MUTATION-SEQUENCE: Two adjacent mutation-shaped calls with ? on distinct simple non-transaction-named receivers and the same simple argument. Shared transactions, atomicity and compensation remain owner review.
- P-RUST-TRANSACTION-AFTER-FINALIZATION: A direct successful commit/rollback-like call with ? on tx, txn or transaction immediately followed by another finalizer or fallible mutation on that same receiver. No resolved transaction type or API lifecycle.
- P-RUST-RETRY-UNCLASSIFIED-MUTATION: A named mutation-like call followed by an is_err guard on that result whose sole statement repeats the same fallible call, including matching await shape. No error classification or idempotency proof.
- P-RUST-SUCCESS-BEFORE-MUTATION: A success-shaped named field of a simple receiver is set to true immediately before a fallible mutation on another receiver or unqualified function. External observability and recovery are not inferred.
- P-RUST-MATCH-ERROR-FALLBACK: Two unguarded conventional Ok/Err arms with Err(_) and direct literal or qualified Default::default fallback; the success arm forwards its binding or returns Ok while the error arm also returns Ok with a default. Also detects a direct Ok(Some(...)) success arm paired with Ok(None) on Err(_) or a plain underscore-prefixed error binding, including direct explicit returns. Also detects direct get/find/lookup/load/fetch/read/query-shaped calls (including await, excluding _or_ operations) followed by .ok() and an explicit successful-absence boundary: a direct or immediately adjacent single-binding Some let-else returning Ok(None), or a direct Ok wrapper. A classified missing-entity variant, propagated error, side-effecting recovery, intervening statements, unknown chains or bare Option conversion is not inferred as unconditional successful absence. Intentional recovery or concealment remains valid.
- P-RUST-VALIDATION-FAIL-OPEN: Direct validation/admission-named call, including await, immediately followed by a literal success fallback: unwrap_or(true), unwrap_or_else with a constant true closure, or map_or(true, identity closure). The actual Result/Option or custom return type and acceptance policy are unresolved.
- P-RUST-CONSTANT-QUANTIFIER: Direct all/any method with a sole wildcard-input closure returning a boolean literal, including a single-expression block. Deliberate emptiness checks and constant policy remain valid.
- P-RUST-FILTER-MAP-ALWAYS-NONE: Direct filter_map with a wildcard-input closure returning only None. No iterator type, side effects of consuming it, or owner projection contract are inferred.
- P-RUST-INDEX-UPPER-BOUND-GAP: Early rejecting index > collection.len() guard immediately followed by direct indexing, or a reference to that indexing, of the same simple receiver/index names. Does not infer custom indexing or independent bounds.
- P-RUST-PRE-MUTATION-SNAPSHOT-RETURNED: Adjacent named receiver clone, fallible mutation on the same receiver, and Ok of the earlier clone (tail or return). Deliberate predecessor returns and shared clone semantics require owner review.
- P-RUST-LOOP-FIRST-SUCCESS: For loop over a plain binding with exactly two statements: a direct fallible mutation of the binding and explicit return Ok(()). A deliberate first-item operation remains valid.
- P-RUST-REQUIRED-FIELDS-CONJUNCTION: A rejecting if with sole Err return and no else joins two direct is_none/is_empty field checks on distinct fields of the same simple object with &&. Whether one field suffices is owner policy.
- P-RUST-IMPOSSIBLE-RANGE-REJECTION: A rejecting if with sole Err return combines strict lower and upper comparisons on the same simple name with &&, using ordered nonnegative integer literals with identical suffixes. Custom comparisons are unresolved.
- P-RUST-IDENTITY-FIELD-SELF-CHECK: A rejecting if compares identical simple receiver and identity-shaped field with == or !=. No identity or custom equality type resolution.
- P-RUST-IDENTITY-RESET-ON-UPDATE: A struct update with a simple named base explicitly resets a conventionally named identity field using Default::default or Uuid::nil/default. A deliberate new-entity copy is permitted.
- P-RUST-TENANT-FIELD-IDENTITY-MISMATCH: A tenant_id initializer reads a different conventionally named identity field from a simple source object. Actual authority, aliases and type conversions are unresolved.
- P-RUST-RECIPROCAL-FIELD-MAPPING: Two explicit named destination fields read one another's correspondingly named fields from the same simple source. Intentional reversals and adapter contracts remain valid.
- P-RUST-INVERTED-EMPTY-GUARD: An early rejecting !is_empty guard immediately precedes index zero access of the same simple receiver, optionally through a reference. Custom collection semantics are unresolved.
- P-RUST-MIXED-NAMED-UNITS: Direct addition, subtraction or comparison of two simple names with distinct recognized time or binary-storage suffixes in the same dimension. No type or conversion inference.
- P-RUST-MONEY-MINOR-UNITS-FLOAT: Direct f32/f64 cast of a conventional cents/minor-unit money name. Bounded presentation conversions and approximate analytics can be intentional.
- P-RUST-PERCENT-DIVISION-BEFORE-FLOAT: Direct division of a conventional percentage name by 100 before float cast. Integral source types are not resolved; distinct from the explicit literal division rule.
- P-RUST-MONEY-ROUNDED-BEFORE-SCALING: Cents-shaped binding from a conventional whole-unit money name rounded, floored, ceiled or truncated before multiplication by 100, optionally cast. Currency exponent and policy remain owner review.
- P-RUST-PERCENT-SCALE-OMITTED: Discount_amount or tax_amount binding directly multiplies a conventional money name and percentage name. A pre-normalized rate may be intentional.
- P-RUST-REMAINING-ADDS-CONSUMPTION: Remaining-shaped binding adds conventional stock/total and consumed/reserved names. Signed deltas and stock conventions remain owner review.
- P-RUST-PAGINATION-OFFSET-OPERATOR: Offset-shaped binding divides conventional page by page size or adds size to page minus one. Page numbering and offset contracts are unresolved.
- P-RUST-REVERSED-ELAPSED-SUBTRACTION: Elapsed/duration-shaped binding subtracts conventional matching end name from start name. Signed intervals and clock semantics remain owner review.
- P-RUST-CHECKED-ARITHMETIC-ZERO-FALLBACK: Direct checked add/sub/mul/div/rem method on simple named receiver with one simple operand followed by unwrap_or(0) or unwrap_or_default. Custom methods and deliberate saturation/default policy remain valid.
- P-RUST-DISCARDED-ASYNC-BLOCK: Direct nonempty async block as a statement or wildcard initializer. Awaited, returned or named future bindings are not matched; capture/drop effects remain possible.
- P-RUST-JOIN-INNER-RESULT-DISCARDED: Adjacent named qualified Tokio spawn of an explicit async block with direct Ok/Err tail, then discarded handle.await? with a single question mark. No inferred task types or cross-block tracking.
- P-RUST-EVENT-BEFORE-MUTATION: Adjacent propagated event-shaped publication and mutation on different simple receivers with the same named argument. Outbox receivers are excluded; commands and precondition events may be deliberate.
- P-RUST-REPEATED-EVENT-PUBLICATION: Adjacent propagated publication calls on recognized event receivers with identical receiver, method, argument and await shape. Delivery, deduplication and idempotency contracts remain owner review.
- P-RUST-CACHE-INVALIDATION-BEFORE-MUTATION: Adjacent propagated invalidate/evict/remove on a recognized cache receiver and mutation on a different receiver with the same named argument. No cache-coherence or concurrency proof.
- P-RUST-CACHED-PRE-MUTATION-RETURNED: Named propagated cache lookup, adjacent mutation on another receiver using the same named key, then Ok of the cached binding. Predecessor returns and freshness policy require owner review.
- P-RUST-RESOURCE-USED-AFTER-CLOSE: Adjacent propagated zero-argument close (optionally awaited) and propagated one-simple-argument read/write/send on the same conventional resource receiver. No resolved lifecycle type.
- P-RUST-COLLECTION-COUNTER-DIRECTION: Adjacent simple push/remove on a conventional named collection and opposite +=/-= 1 of its corresponding named counter. Custom collections and inverse counters require owner evidence.
- P-RUST-PATCH-ABSENCE-DEFAULT-OVERWRITE: Direct assignment to a conventional data field on an existing-object name from the corresponding patch/input field with unwrap_or_default or an explicit empty fallback. Omission versus clearing semantics are unresolved.
- P-RUST-DATA-FIELD-RESET-ON-UPDATE: Named existing-object struct update explicitly resets a conventional data field to None, empty string or named empty/default constructor. Deliberate clearing remains valid.
- P-RUST-ZERO-AFFECTED-ROWS-SUCCESS: Adjacent named propagated mutation with simple argument and direct rows_affected == 0 guard returning Ok(()). Idempotent no-op and write cardinality are owner contracts.
- P-RUST-AFFECTED-ROWS-DISCARDED: Direct rows_affected field or zero-argument method discarded or bound immediately before unit Ok return. No database type or required cardinality is inferred.
- P-RUST-FILTERED-QUERY-NOT-EXECUTED: Named clone/filter of a conventional query receiver followed immediately by propagated all/one/fetch execution on the original receiver. Intentional independent queries and actual authorization/filter contract are unresolved.
- P-RUST-JSON-STRING-DOUBLE-ENCODING: Adjacent local bindings use qualified serde_json to_string/to_string_pretty with ?; the second serializes the first binding directly or by shared reference. Deliberate JSON string envelopes remain valid.
- P-RUST-VERSION-CONFLICT-ON-EQUALITY: Direct rejecting if compares expected and current version or revision names/fields with equality and returns a conventional conflict-shaped error. Actual optimistic locking semantics remain owner review.
- P-RUST-CONSTANT-DEDUP-KEY: Direct dedup_by_key with a sole wildcard-input closure returning a literal. Conventional consecutive deduplication collapses equal keys; intentional reduction and custom methods remain valid.
- P-RUST-FORWARDING-AUTHORITY-OMITTED: Single same-named direct delegation omits a plain authority-shaped input. The receiver may already own the scope; no security bypass is established.
- P-RUST-FORWARDING-QUERY-PARAMETER-OMITTED: Single same-named direct delegation omits a plain filter, sort or pagination input. Fixed boundary policy can be intentional.
- P-RUST-FORWARDING-CONFIG-LITERAL: Equal-arity same-named direct delegation replaces an unused configuration-shaped parameter at its position with a literal. Actual configuration precedence is unresolved.
- P-RUST-FORWARDING-INPUT-OMITTED: Single same-named direct delegation forwards fewer simple named inputs and omits an ordinary non-policy parameter. Receiver-bound or intentionally different contracts remain valid.
- P-RUST-FORWARDING-ARGUMENT-ORDER: Equal-arity same-named direct delegation forwards every input exactly once in a different order. Actual callee signature/types are unresolved; adapter reorder may be required.
- P-RUST-FORWARDING-DUPLICATE-ARGUMENT: Equal-arity same-named direct delegation repeats a simple parameter and omits another. Deliberate shared arguments remain valid.
- P-RUST-AUTH-ERROR-AS-NOT-FOUND: Unguarded explicit access-denial/authentication variant arm maps to Err(NotFound). Intentional concealment is permitted; check internal and public error contracts.
- P-RUST-OPERATION-ERROR-AS-NOT-FOUND: Unclassified direct lookup/visibility/environment/path operation error maps to qualified NotFound-shaped error via a constant map_err adapter or sole Err return from an independently sufficient is_err check. No resolved type, interprocedural policy or arbitrary control flow is inferred.
- P-RUST-GRPC-ERROR-STATUS-MISMATCH: Unguarded explicit error variant maps to Err(tonic::Status::<contrasting status>(...)) for narrow NotFound/AlreadyExists or InvalidArgument/Unavailable pairs. Domain/transport policy remains owner review.
- P-RUST-CONSTANT-VALIDATION: detects attribute-free private free functions or inherited-visibility implementation methods with validation/admission-shaped names, conventional bool return, nonempty explicitly ignored nonreceiver inputs and a sole boolean literal tail. Names and constants are review evidence, not proof of missing authorization.
- P-RUST-EMPTY-LOOKUP-CONTRACT: detects analogous lookup-shaped functions/methods returning conventional Option::None or an empty Vec via Vec::new or vec![]. Does not infer whether an empty provider is intentional.
- P-RUST-PASSTHROUGH-FUNCTION: detects attribute-free private nonasync, nonconst, safe, ABI-less, nongeneric free functions forwarding all simple arguments unchanged and in order to a qualified function in a sole tail call. Does not establish whether a deliberate boundary is unnecessary.
- P-RUST-ERROR-CAUSE-DISCARDED: imports `clippy::map_err_ignore` when a Cargo capture enables it. A diagnostic does not establish that the internal cause should be exposed. The source heuristic was retired.

General async mutex guard lifetimes, generic abstraction cost, Deref intent,
Default domain invariants, dynamic dispatch hotness, CPU-bound workload cost,
and error type erasure across owner boundaries remain owner-review topics.

The catalog patterns concerning cache-line false sharing, actual struct padding,
zero-copy retention, generic code bloat, and workload-dependent allocation
reuse remain owner-review topics. Reliable detection requires target layout,
resolved types, whole-program flow, or representative runtime profiling; a
textual heuristic would be too noisy to present as an actionable defect.

#### Inventory references and future detector candidates

The following upstream Clippy diagnostics are especially relevant to this inventory:
`redundant_clone`, `clone_on_copy`, `unnecessary_to_owned`,
`needless_pass_by_value`, `needless_collect`, `format_push_string`,
`iter_overeager_cloned`, `box_collection`, `vec_box`, `linkedlist`,
`map_entry`, `large_enum_variant`, `large_stack_arrays`,
`mutex_atomic`, and `await_holding_lock`. Their lint groups, MSRV,
applicability, and known limitations must be checked before importing them into
Doctor's compiler diagnostics. Do not enable all Pedantic, Nursery, or
Restriction lints globally as a shortcut.

Primary references:
- [Clippy lint catalogue](https://rust-lang.github.io/rust-clippy/master/index.html)
- [The Rust Performance Book — heap allocations](https://nnethercote.github.io/perf-book/heap-allocations.html)
- [The Rust Performance Book — hashing](https://nnethercote.github.io/perf-book/hashing.html)
- [The Rust Performance Book — type sizes](https://nnethercote.github.io/perf-book/type-sizes.html)
- [The Rust Performance Book — profiling](https://nnethercote.github.io/perf-book/profiling.html)
- [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/)
- [Rustonomicon](https://doc.rust-lang.org/nomicon/)
- [Rust Reference — type layout](https://doc.rust-lang.org/reference/type-layout.html)
- [Tokio tutorial](https://tokio.rs/tokio/tutorial)
- [Serde deserializer lifetimes](https://serde.rs/lifetimes.html)
- [Crossbeam CachePadded](https://docs.rs/crossbeam/latest/crossbeam/utils/struct.CachePadded.html)
- [Pragmatic Rust Performance Guidelines](https://microsoft.github.io/rust-guidelines/guidelines/performance/)

### P-HTTP-IMMUTABLE-UNFINGERPRINTED-ASSET — Immutable caching requires a content-fingerprinted path

- **Category:** HTTP cache correctness and deployment consistency.
  **Logic dimensions:** representation identity, freshness, and branch completeness.
- **Observed defect:** The embedded admin response applied a one-year
  `immutable` policy to every non-document asset. Stable filenames such as
  `output.css`, `leptos-adapter.mjs`, and `asset-manifest.json` can change
  between releases without changing their URL, so browsers may keep serving
  stale bytes and never revalidate.
- **Canonical correction:** Reserve long-lived immutable caching for build
  outputs whose path is content-fingerprinted. Stable-name assets must
  revalidate (for example, `Cache-Control: no-cache`) and retain an ETag;
  conditional 304 responses must preserve the same cache policy.
- **Doctor detection:** No dedicated rule. Search for
  `max-age=31536000, immutable` and inspect the actual build manifest/output
  names rather than assuming every file below an asset directory is hashed.
- **Regression:** Cover stable and fingerprinted names on both 200 and
  conditional 304 responses. Include fixed-name CSS, adapters and manifests,
  and verify the fingerprint rule against the build output contract.
- **Evidence:** [Admin asset response](../../apps/server/src/services/app_router.rs),
  [cache regressions](../../apps/server/src/services/app_router.rs).
  Regression source authored, not executed.

### P-HTTP-ASSET-ENCODING-VALIDATOR — Match validator strength to representation identity

- **Category:** HTTP cache correctness. **Logic dimensions:** representation
  identity, branch completeness and transport parity.
- **Observed defect:** Embedded admin assets advertised a strong truncated
  SHA-256 ETag before the outer compression layer selected the wire encoding.
  Conditional requests also read only the first If-None-Match field line.
- **Canonical correction:** Use a weak full-content validator for semantically
  equivalent encoded variants, compare weakly for GET/HEAD, combine repeated
  conditional field lines and preserve Vary: Accept-Encoding on 200 and 304.
  A genuinely strong validator instead needs to identify the exact encoded
  representation.
- **Doctor detection:** `rg -n 'ETAG|IF_NONE_MATCH|CompressionLayer' apps/server/src`;
  trace validator generation through response transformations.
- **Regression:** Cover repeated fields, weak and strong-form matches, stale
  tags, wildcard, changed content, HEAD and Vary parity. Source tests unrun.
- **Evidence:** [Embedded admin response](../../apps/server/src/services/app_router.rs)
  and [HTTP edge](../../apps/server/src/middleware/http_stack.rs).

### P-SERVER-NONZERO-LISTENER-PORT — Reject ephemeral port zero in host configuration

- **Category:** Host configuration and deployment correctness.
  **Logic dimensions:** preconditions and bounds; side-effect completeness.
- **Observed defect:** Parsing only as `u16` accepted port zero from both the
  YAML host configuration and `PORT`/`RUSTOK_PORT` overrides. Binding a TCP
  listener to port zero asks the operating system to choose an ephemeral port,
  which does not satisfy a fixed service/ingress/readiness contract.
- **Canonical correction:** Validate the final resolved port and each
  environment override in `1..=65535`. Do not silently turn zero into a
  default; tests that need an ephemeral listener should bind one directly
  inside the test rather than using production host configuration.
- **Doctor detection:** No dedicated rule. Trace
  `parse_server_port` and `resolve_server_endpoint` to ensure both
  environment and YAML paths reach the same nonzero validator.
- **Regression:** Reject zero from the environment parser and from the final
  YAML-resolved endpoint; preserve valid boundary ports 1 and 65535.
- **Evidence:** [Host endpoint resolution](../../apps/server/src/host.rs),
  [port regressions](../../apps/server/src/host.rs). Source regressions
  authored, not executed.

### P-WATERMARK-TARGET-IDENTITY — A scalar checkpoint cannot authenticate an event target

- **Category:** distributed authorization and cache recovery.
  **Logic dimensions:** side-effect completeness, identity and concurrency.
- **Observed defect:** An in-order RBAC notification could name a different user
  from the mutation that reused its generation after database restore. Matching
  the database generation and process predecessor did not prove target coverage;
  the global checkpoint could suppress subsequent watchdog recovery.
- **Canonical correction:** Apply a namespace-wide fence before acknowledging a
  scalar watermark unless durable evidence binds the exact event to its target.
  Keep target-specific invalidation only where the committing owner knows the
  mutation. Do not treat the counter as a database-incarnation witness.
  In the listener: `invalidate_all_user_permissions_cache().await` precedes
  `acknowledge_rbac_applied_generation` and the process checkpoint update.
- **Doctor detection:** `rg -n 'InOrder|observe_applied|parse_rbac_invalidation_target' apps/server/src/services/rbac_cache_invalidation.rs`.
- **Regression:** Deliver a delayed notification for another subject at the
  reused durable generation; verify the actual subject's cache and old epoch
  are fenced before the checkpoint advances. Source regression authored, unrun.
- **Evidence:** [RBAC listener](../../apps/server/src/services/rbac_cache_invalidation.rs).

### P-I18N-NUMERIC-SELECTOR-IDENTITY — Separate value identity from presentation

- **Evidence:** Fluent 0.16.0 numeric variant comparison included the entire formatting options object, so a valid exact value could fail to match an authored numeric key after padding or scale changes.
- **Remediation:** Compare numeric value in the selector matcher only; keep public equality, plural operands, and source-order evaluation unchanged. A release-pinned local dependency patch isolates the correction.
- **Detection:** Inspect `FluentValue::matches` in [vendored Fluent](../../crates/utils/fluent-bundle-vendored/src/types/mod.rs) and the [regression](../../crates/ui/rustok-ui-i18n/tests/decimal_format_tests.rs). Regression authored, unrun.

## 6. Event and derived-infrastructure hygiene

### P-IGGY-CONSUMER-PROFILE-COUPLING — Admit by transport when the consumer needs only Iggy

Forum Search and Product Index refresh already settle deliveries through Iggy
offsets and owner storage. Requiring `outbox_iggy` at startup blocked those
consumers when Events selected the standalone Iggy publisher. For a worker with
these prerequisites, check `delivery_profile.requires_iggy()` and obtain the
transport published by the host. Consumers that still require an Outbox source
row need their own migration before using this check.

```rust
if !event_runtime.delivery_profile.requires_iggy() {
    return Err(Error::Message("This consumer requires Iggy".into()));
}
```

Detect with `rg 'delivery_profile.*OutboxIggy' apps/server/src/services`.
Category: event delivery. Dimensions: startup admission and dependency direction.

### P-UNJUSTIFIED-DERIVED-INFRASTRUCTURE — Require a real consumer or measured query before adding infrastructure

- **Forum votes:** Setting the same value previously rewrote both vote tables
  and allocated a Search projection revision without changing the projected score.
  Use a value-conditional UPSERT and its affected-row count to publish only real
  changes, within the owner transaction. Read the score and the viewer vote in
  one grouped query (SUM and a conditional MAX) rather than combining two
  potentially different snapshots. Detection: `rg -n 'upsert_.*vote_in_tx|current_user_vote' crates/modules/rustok-forum/src/services/vote.rs`.
  Evidence: [vote owner](../../crates/modules/rustok-forum/src/services/vote.rs),
  [regressions](../../crates/modules/rustok-forum/tests/votes.rs). Tests authored,
  not executed.
- **Forms:** Intake and triage use the owner submission table. Publishing
  `forms.submission.received` with every accepted insert made the form depend
  on event delivery even though no first-party consumer subscribed to the fact.
  Persist the submission and call the optional email port after the write.
  Keep the historical event decoder for retained deliveries.
- **Observed evidence:** Blog's public Comments page has an authoritative owner-port
  read and now obtains thread identity, approved membership, total and localized
  bodies from one owner database snapshot. That live response does not need to be
  reconstructed from Blog's event ledger. The ledger remains separately required
  for the current persisted count, Search payload and degraded snapshot contract;
  it is not evidence that every read needs events. Blog also removed the redundant
  `idx_blog_preview_tokens_token` index because the token's UNIQUE constraint
  already supplied the lookup index.
- **Root cause / failure mode:** Treating an available owner query as a projection
  problem, or adding indexes/outbox/ledgers by convention, duplicates state and
  creates write amplification, stale-read paths, retention work and additional
  recovery boundaries. Blindly deleting existing infrastructure is the opposite
  error: it breaks real consumers and replay guarantees.
- **Canonical correction:** Classify the operation before implementation:
  owner-local read/write -> owner query/transaction; cross-owner read or immediate
  command -> typed owner port; durable asynchronous cross-owner effect -> typed
  event in the owner transaction. Add a projection only for a named latency,
  throughput or availability requirement with rebuild/reconciliation. Add a
  relational index only for a concrete query whose representative PostgreSQL
  plan justifies its read benefit over write/storage/migration cost. Reuse the
  host-selected Events writer and existing Search/Cache capabilities. Preserve
  existing accepted contracts until a coordinated replacement is deployed and
  reconciled.
  ```rust
  // Owner-local work: no external consumer, no event.
  let txn = db.begin().await?;
  let current = load_owner_row_for_update(&txn, tenant_id, id).await?;
  let change = validate_and_apply(&txn, current, command).await?;
  if change.is_changed() {
      change.persist(&txn).await?;
  }
  txn.commit().await?;
  ```

  ```rust
  // Cross-owner read: use the owner's public port, not an event projection.
  let (items, total) = comments_port
      .list_public_comments_for_target(context, "blog_post".into(), post_id, filter, fallback)
      .await?;
  ```

  ```rust
  // Separate owner transaction: publish only a real external asynchronous fact.
  let txn = db.begin().await?;
  let change = apply_and_persist(&txn, tenant_id, command).await?;
  if change.is_changed() && change.requires_external_delivery() {
      event_bus
          .publish_contract_in_tx(&txn, tenant_id, actor_id, typed_event)
          .await?;
  }
  txn.commit().await?;
  ```
- **Index review:** Match the proposed index to its actual WHERE/JOIN/ORDER BY/keyset
  query; inspect existing primary/unique/composite indexes and leading-prefix
  overlap; compare representative PostgreSQL `EXPLAIN (ANALYZE, BUFFERS)` plans;
  record write amplification, storage and migration impact. Do not add one merely
  because a column is a foreign key, tenant key, status or timestamp.
- **Detection:** `rg -n 'publish_(in_tx|contract_in_tx)|create_index|Index::create|ProjectionRevision' crates/modules`.
  Every candidate needs manual consumer/query tracing; a text match alone is not
  proof of an unnecessary event or index.
- **Evidence:** [Comments public read](../../crates/modules/rustok-comments/src/public_read.rs),
  [Blog projection](../../crates/modules/rustok-blog/src/services/comment_projection.rs),
  [Blog index migration](../../crates/modules/rustok-blog/src/migrations/m20261030_000002_add_blog_list_indexes.rs),
  [Owner-local infrastructure ADR](../../DECISIONS/2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md).

### P-PUBLIC-CACHE-AUTHORITY — Resolve current visibility before loading cached bytes

Pages looked up the cached public landing and native page list before reading
owner publication and channel membership. Paused or delayed event delivery could
then serve a withdrawn page and return a conditional 304. Resolve the current
owner binding first and cache only the bytes of the immutable artifact version.
Read membership directly from the owner.

```rust
let binding = resolve_public_binding_in_tx(&txn, tenant, page, locale, fallback, channel).await?;
if let Some(binding) = binding {
    let artifact = service.load_public_artifact_in_tx(&txn, &binding).await?;
    // Build the public representation or compare its ETag.
}
```

Detect with `rg 'generation_snapshot|storefront_pages_cache_key' crates/modules/rustok-pages/{src/controllers,src/graphql,storefront/src}`.
Category: visibility and caching. Dimensions: preconditions and operation ordering.

## P-CAS-PHYSICAL-DELETE-ABA — A durable claim revision cannot revoke an already dispatched object-store delete

A digest is content identity, not physical allocation identity. The legacy Modules
CAS correctly quarantines a stalled deleting candidate because an expired
lease cannot stop an unconditional delete of a reusable digest key. Releasing
the claim on timeout could allow a new publisher to put bytes at that key
before an old request arrives.

Use the owner ledger's immutable generation UUID/key, bind the GC mark to
that generation, and commit its exact claim revision and irreversible retirement
before dispatching the external delete. A retry may delete only the same retired
key; NotFound settles that generation, never a later one. Completion compares
generation and claim revision under the digest fence. Legacy unbound claims
remain quarantined, and reserved orphan collection needs writer quiescence.

Detect: `rg -n 'claim_unreferenced_blob_gc|retired_claim_revision|generation_gc_targets|reconcile_generation_blobs' crates/modules/rustok-modules/src`.
Category: destructive storage effects. Dimensions: identity, concurrency, retries.
Owner implementation: [CAS adapter](../../crates/modules/rustok-modules/src/artifact_cas.rs),
[GC authority](../../crates/modules/rustok-modules/src/installation/store/blob_gc.rs).
Generation-mode regression sources are authored, not executed.

The legacy CAS cutover has the same ABA boundary for creates: a successful
copy receipt is not publication authority, and matching bytes on an
AlreadyExists response do not prove which allocation wrote them. Reserve a
new UUID and durable copy attempt before create, rehash the actual target
and source, and seal one immutable selected receipt. After an ambiguous
write, use a fresh allocation; replay of a selected receipt rehashes the
actual objects and must not recreate its key. Keep prepared allocations
non-serving until the coordinated cutover. Detect:
`rg -n 'prepare_legacy_blob_generation|module_artifact_blob_cutover_copies' crates/modules/rustok-modules`.
Preparation regressions are authored, not executed.

## P-CAS-DRAIN-ADMISSION-RACE — Empty SQL counts are not a fleet drain

The Modules CAS cutover must not count reservations, delete claims or node
assignments and then independently set a freeze flag. A publisher or agent
can acquire a new permit between those operations, and a lease reaper can
remove an expired reservation while a PUT is still in flight.

Close new durable admissions under the same permanent phase authority that
advances the drain. PostgreSQL admission takes a shared row lock until
commit, while the phase transition takes the write lock without acquiring
digest or assignment row locks; SQLite serializes writers. Stop automatic
expiry reaping during drain. Allow existing explicit settlement and require
the persisted sets to be empty before recording database-drained status.
That status does not establish process/provider quiescence or a frozen
inventory; unreserved effects require separate fencing and drain evidence.

Detect: `rg -n 'module_artifact_storage_cutover|delete_expired_blob_publication_reservations|active_claim_id' crates/modules/rustok-modules/src`.
Category: maintenance cutover. Dimensions: concurrency, evidence, destructive effects.
Owner implementation: [storage cutover authority](../../crates/modules/rustok-modules/src/storage_cutover.rs),
[migration 000237](../../crates/modules/rustok-modules/src/migrations/m20261208_000237_artifact_storage_cutover_drain.rs).
SQLite and PostgreSQL regression sources are authored, not executed.

The published legacy CAS path additionally requires per-dispatch effect
evidence (migration 000238). A pre-I/O phase read alone leaves a gap after
the read, while a reservation row may disappear independently of the
provider call. Commit a fresh effect UUID with exact kind/digest/key and
phase revision before dispatch; only a terminal returned response settles
that receipt. Cancellation or an unknown outcome is not settlement. An
unresolved receipt blocks SQL-drained confirmation independently of ordinary
reservation/GC/node claims. Never treat a successful retry as completion of
another attempt. The journal cannot fence an older binary or a direct
provider client; external credential/process quiescence is still required.
Detect: `rg -n 'admit_legacy_effect|record_legacy_effect_returned|module_artifact_legacy_cas_effects' crates/modules/rustok-modules`.
Owner implementation: [storage cutover authority](../../crates/modules/rustok-modules/src/storage_cutover.rs),
[migration 000238](../../crates/modules/rustok-modules/src/migrations/m20261208_000238_legacy_cas_effect_journal.rs).
Regression sources authored, not executed.

### P-LEGACY-CAS-WORKER-EPOCH — permanent dispatch identity

Category: maintenance cutover. Dimensions: identity, concurrency, evidence.
An effect UUID plus a phase read cannot identify the writer that owns the
external attempt. Bind the permit to an immutable registered worker UUID
and a pinned admission revision; check membership and the current epoch
under the phase fence before inserting a new effect. Never refresh a stale
writer from the current revision, infer a worker from historical receipts,
or adopt a duplicate registration. A terminal return may settle only the
original permit during drain. Lazy owner-composition registration is not a
fleet census or provider credential fence.
Detect: `rg -n 'worker_instance_id|legacy_worker_identity|admit_legacy_effect' crates/modules/rustok-modules/src`.
Owner implementation: [storage cutover authority](../../crates/modules/rustok-modules/src/storage_cutover.rs),
[migration 000239](../../crates/modules/rustok-modules/src/migrations/m20261208_000239_legacy_cas_worker_identity.rs).
SQLite and PostgreSQL regression sources authored, not executed.

### P-LEGACY-CAS-RECONCILIATION — exclusive evidence paths

Category: maintenance cutover. Dimensions: identity, concurrency, evidence.
An unresolved dispatch must not be rewritten into an observed terminal
response. A separate immutable receipt binds external maintenance evidence
to the exact attempt and drain; serialize reconciliation and terminal return
on the effect row with cutover-first lock order. Reject reused evidence,
conflicting replay and fabricated historical attribution. A receipt records
a trusted attestation, not automatic provider or process verification.
Detect: `rg -n 'reconcile_legacy_effect|module_artifact_legacy_cas_reconciliations' crates/modules/rustok-modules`.
Owner implementation: [storage cutover authority](../../crates/modules/rustok-modules/src/storage_cutover.rs),
[migration 000240](../../crates/modules/rustok-modules/src/migrations/m20261208_000240_legacy_cas_reconciliation.rs).
SQLite and PostgreSQL regression sources authored, not executed.

### P-LEGACY-CAS-WORKER-SHUTDOWN — local permit drain and durable acknowledgement

Category: maintenance cutover. Dimensions: concurrency, lifecycle, evidence.
An empty unresolved-effect count does not prove that the local writer no
longer holds a dispatch permit. Hold a clone-shared read guard throughout
each admitted attempt; only an exclusive local gate can irrevocably close
admission and record the exact worker/epoch/drain acknowledgement. Require
durable settlement of all attributed effects in the same SQL command.
Keep unacknowledged-worker inventory distinct from database drain. A
normal restart, heartbeat expiry, crash or unverified reconciliation is
not process-exit or provider-quiescence evidence. Record independently
established offline shutdown evidence as a distinct immutable source,
never as a self-acknowledgement; do not infer proof from its digest alone.
Detect: `rg -n 'acknowledge_legacy_worker_shutdown|module_artifact_legacy_cas_worker_shutdowns' crates/modules/rustok-modules apps/server/src`.
Owner implementation: [storage cutover authority](../../crates/modules/rustok-modules/src/storage_cutover.rs),
[migration 000241](../../crates/modules/rustok-modules/src/migrations/m20261208_000241_legacy_cas_worker_shutdown.rs).
SQLite and PostgreSQL regression sources authored, not executed.

### P-LEGACY-CAS-CREDENTIAL-FENCE — provider boundary evidence

Category: maintenance cutover. Dimensions: identity, authorization, evidence.
A SQL worker UUID is not a provider credential identity: shared clients,
ambient credentials, signed URLs and filesystem access may outlive local
shutdown. Commit the exact deployment manifest and separate permanent
drain-bound attestation; do not treat a declaration, credential expiry or
policy upload as verified enforcement. Require independent live provider/OS
denial across all legacy mutation paths and isolation from generation
writers. A receipt cannot settle outstanding effects or authorize FROZEN.
Detect: `rg -n 'legacy_credential_fence|module_artifact_legacy_cas_credential_fence' crates/modules/rustok-modules`.
Owner implementation: [storage cutover authority](../../crates/modules/rustok-modules/src/storage_cutover.rs),
[migration 000242](../../crates/modules/rustok-modules/src/migrations/m20261208_000242_legacy_cas_credential_fence.rs).
SQLite and PostgreSQL regression sources authored, not executed.

### P-LEGACY-CAS-PROVIDER-ENFORCEMENT — explicit deny and separate clients

Category: storage cutover. Dimensions: authorization, identity, evidence.
Provider-side denial is distinct from SQL fencing. For AWS S3, preserve
the reviewed bucket policy, require exact predecessor and exclusive
administration (no conditional policy update), and read back the installed
policy. Lifecycle can bypass object denies; require no existing lifecycle
or replication configuration and guard bucket-wide reconfiguration. A
generation client must not fall back to legacy credentials for target reads,
writes or GC. Separate handles alone do not prove role/target separation.
Policy observations are not complete fence or quiescence receipts.
Owner implementations: [AWS S3 operator tool](../../crates/utils/rustok-storage/scripts/aws-s3-cas-credential-fence.py),
[CAS composition](../../crates/modules/rustok-modules/src/artifact_cas.rs).
Offline regressions authored, unrun; no live provider evidence.


### P-STORAGE-CREDENTIAL-ISSUANCE-REPLAY — unresolved reservation is not retry authority

Category: maintenance cutover. Dimensions: identity, concurrency, external effects.
A durable reservation is not a provider dispatch permit. Keep each issuance
identity permanent, admit only a current non-retired generation principal
after the attested database drain, and block new reservations while a prior
one remains unresolved. Retirement must not erase uncertain effects.
Independent settlement must cover the exact request, closed dispatch path
and ineffective credentials. A lost response must not trigger reissuance.
SQLite implicit rowid REPLACE must not erase principal history.
Owner implementation: [issuance journal](../../crates/modules/rustok-modules/src/storage_cutover/credential_issuance.rs),
[migration 000302](../../crates/modules/rustok-modules/src/migrations/m20261208_000302_storage_credential_issuance.rs).
SQLite regression source authored, not executed; provider dispatch unimplemented.


### P-STORAGE-CREDENTIAL-DISPATCH-RETURN — one-shot external call and separate local response admission

Category: maintenance cutover. Dimensions: concurrency, external effects, recovery.
A reservation alone cannot authorize a provider call. Commit a one-shot
dispatch marker after rechecking exact request and principal, then call a
trusted adapter outside SQL locks. Recheck retirement and settlement under
the cutover fence before admitting a response. Persist only redacted return
observations; discard a denied response and never turn a timeout, cancelled
future or success into no-live-credential evidence. Already admitted requests
require provider-side fencing even if the local response is discarded.
Owner: [maintenance broker](../../crates/modules/rustok-modules/src/storage_cutover/credential_broker.rs),
[migration 000303](../../crates/modules/rustok-modules/src/migrations/m20261208_000303_storage_credential_dispatch.rs).
SQLite regression sources authored, unrun; concrete provider adapter pending.


### P-STORAGE-STS-IMMUTABLE-SESSION — exact issuer and returned role identity

Category: maintenance cutover. Dimensions: identity, external effects, authorization.
The role ARN can be reused after deletion. Bind the immutable role ID and
issuer ID, exact reviewed request and session policy including the S3 resource
owner account (a bucket name alone is not sufficient); verify GetCallerIdentity,
GetRole and the returned assumed-role ID/session ARN. Recheck role drift after
the call, prohibit automatic retries and do not admit an unexpected or expired
response. Treat failed readback as an unresolved issuance. Local readback does
not enforce exclusive role assumption or prove effective permissions.
Owner: [AWS STS adapter](../../crates/modules/rustok-modules/src/storage_cutover/aws_sts.rs).
Offline regressions authored, unrun; no live AWS evidence.


### P-NATIVE-MANIFEST-CANDIDATE-ATOMICITY — reject without mutating caller state

Category: module lifecycle. Dimensions: dependency, composition, error handling.
A native install, uninstall or version-pin operation must not mutate the caller's
manifest before validating the complete candidate. Clone, apply, validate, and
replace only on success; preserve membership, default-enabled intent and pins
on every error. An exact requested version constrains the selected package's
declared version; it cannot replace that evidence or select another source.
Owner-side build/deployment admission remains separate.
Source: [manifest mutations](../../apps/server/src/modules/manifest/mod.rs),
[Forum regression](../../apps/server/src/modules/manifest/tests.rs).
Regression source authored, not executed.

### P-IRREVERSIBLE-CHECKPOINT — preserve a forward-only state on preemption

Category: module lifecycle. Dimensions: monotonic state and rollback admission.
Do not replace a recorded point of no return with a generic recovery state:
that state can admit predecessor rollback. Preserve the reason and fences;
reject re-recording the boundary. Forward convergence still requires current
authority. See [transition coordinator](../../crates/modules/rustok-modules/src/transition_coordinator.rs)
and [watchdog regression](../../crates/modules/rustok-modules/tests/transition_watchdog_tests.rs).
Regression sources authored, unrun.

### P-MODULE-FINALIZE-DEADLINE — check expiry at owner admission

Category: module lifecycle. Dimensions: time-of-check and idempotency.
Do not rely on a periodic watchdog to enforce a stored observation deadline.
After the owner fences and receipt waits, reject a fresh finalization at or
after expiry with no durable side effects. Replay exact completed receipts
before judging current state. See [transition service](../../crates/modules/rustok-modules/src/transition_service.rs)
and [service regression](../../crates/modules/rustok-modules/tests/transition_service_tests.rs).
Regression source authored, unrun.

### P-WATCHDOG-MONOTONIC-READ-ORDER — compare against an epoch observed after the page

- **Category:** concurrent reconciliation and observation ordering.
- **Observed defect:** the watchdog read the security epoch before its
  checkpoint page. An advance and a valid new checkpoint could commit
  between the reads, then the old epoch falsely preempted the new checkpoint.
- **Correction:** read the page before the monotonic epoch when every
  checkpoint is written under that epoch fence. This only classifies
  watchdog intervention; it does not grant authority or replace the live
  fenced check in the finalizing command.
- **Detect:** `rg -n 'watchdog_candidates|load_registry' crates/modules/rustok-modules/src/transition_service.rs`.

### P-JOURNAL-REAPER-ELIGIBLE-STATES — filter before locking and limiting

- **Category:** bounded maintenance and operation state integrity.
- **Observed defect:** the static module journal reaper loaded completed and
  already-failed rows that it cannot mutate. Those rows consumed pages, and an
  unrelated historical identity error could stop the active operation sweep.
- **Correction:** select only states with a legal automatic transition before
  applying the limit, acquiring locks, or decoding rows. Preserve history,
  claims, and the full identity checks for eligible rows, even when those
  checks consult history to detect a collision.
- **Detect:** `rg -n 'reap_stale_page|committed_hook_pending' crates/modules/rustok-modules/src/operation_store.rs`.

### P-WATCHDOG-CHECKPOINT-ISOLATION — do not abort unrelated reconciliation

Category: module lifecycle. Dimensions: transactional evidence and failure isolation.
A rollout checkpoint and its event commit together. If one checkpoint
transaction fails, preserve its prior state, process the other loaded
checkpoints, and still report the failure. Treat an update lost to a newer
revision as stale work, not as a new checkpoint outcome. Exclude known
non-actionable states before loading rows; report row decode errors without
blocking other candidates. Bound each tick with keyset paging, advancing by
the last scanned storage key rather than the last successful mutation. A
shutdown requested during one checkpoint permits that transaction to settle
but not the next checkpoint to start; retain the input cursor on interruption.
Do not reuse the reduced query for operator inventory or write fences. See [transition service](../../crates/modules/rustok-modules/src/transition_service.rs).
Regression source authored, unrun.

### P-POISON-CHOICE-ATOMICITY — cross-store terminal choice before external send

Category: durable consumers. Dimensions: concurrency, identity, external effects.
An owner receipt and a neutral exact-byte receipt are alternative terminal
choices for the same physical source. An unlocked pair of lookups cannot
exclude concurrent reservation. Take the common group/source-coordinate
transaction fence before either receipt's row locks; read the competing owner
through its read port on the same transaction at READ COMMITTED. Commit before
physical publication; never hold the fence across broker I/O. Stop old writers
before rollout. Broker-delivered owner mutation admission must share the fence
and atomically commit a positive physical completion (without duplicating raw
payload) with the durable effect and any source retention obligations. Both
poison stores must reject that completion. Historical logical receipts alone
cannot reconstruct physical coordinates; independent replay is a separate scope.
State transitions must fence exact source coordinates and bytes, not merely a
logical owner key. Sources: [connector receipt](../../crates/modules/rustok-iggy-connector/src/consumer_poison_receipt.rs),
[Social Graph receipt](../../crates/modules/rustok-social-graph/src/index_dlq_receipt.rs).
PostgreSQL concurrency and SQLite exact transition regression sources authored, unrun.

### P-STORAGE-RECONCILIATION-OBSERVATION — bounded recovery and stale probes

- **Category:** recovery scheduling and concurrent external observations.
- **Observed defect:** Media's delete-first bounded query could indefinitely starve ready checks; failed staging cleanup remained at the head of the expiry queue. Concurrent stale results could overwrite newer reconciliation diagnostics or count a deletion twice, and a DELETE acknowledgement was recorded without checking absence.
- **Remediation:** Rotate eligible rows by persisted observation time and stable identity; condition result mutations on the observed row identity, lifecycle and progress. Preserve the asset transaction for unavailable-source propagation. Require HEAD NotFound after DELETE before recording absence; a point-in-time observation is not a provider-side durability or late-writer fence. Source regression authored, unrun.
- **Detect:** `rg -n 'reconciliation_snapshot|delete_and_confirm_absence|reconciliation_rows|reconcile_upload_sessions' crates/modules/rustok-media/src/service.rs`.

The Modules generation CAS collector also retried the same permanently
retired key first on every pass; a delete or absence-read failure prevented
other candidates from progressing. Keep the failing exact claim, continue
independently authorized targets, and return a storage error after the pass.
Owner authority errors must still stop the pass. This does not authorize
replaying deletes on reusable keys. In the legacy collector, distinguish
unconfirmed provider effects from authority or journal errors at the adapter
boundary. Preserve the reusable-key claim without replay and continue only
independently authorized digests. Bound unconfirmed effects per pass because
unlike retired generation keys, reusable keys cannot automatically recover
from a provider outage. Detect with
`rg -n 'reconcile_generation_blobs|confirm_absence|BlobCollectionUnconfirmed' crates/modules/rustok-modules/src`.

### P-STORAGE-WRITE-INTENT-PUBLICATION — persist external object identity before PUT

- **Category:** external side effects, cancellation, and atomic publication.
- **Observed defect:** Media originals and renditions wrote bytes before the SQL transaction that first recorded their identity. Process death or an unavailable database could leave an unindexed object. Compensation based on an absent blob read could not fence an uncertain commit.
- **Remediation:** Persist the owner-local identity before conditional create, acknowledge completed writes separately, consume the written intent atomically with publication, and claim the same intent before compensation. Only reclaim confirmed writes; preserve ambiguous PUT evidence and require a canonical exact key, no published blob, and HEAD absence before removing the intent. This is not a global ledger or a provider quiescence certificate. Regression sources unrun.
- **Detect:** `rg -n 'write_unpublished_object|consume_object_write_intent|reconcile_object_write_intents' crates/modules/rustok-media/src/service.rs`.

### P-STORAGE-PROCESSING-ATTEMPT-FENCE — transient conflicts must not poison retry receipts

- **Category:** recovery, state transitions, and command idempotency.
- **Observed defect:** Media Finalizing uploads could not be reclaimed while unexpired. Failure settlement lacked attempt identity, and a temporary in-progress conflict could be persisted as a terminal owner receipt. Renditions previously fenced settlement by timestamp rather than a distinct attempt identity.
- **Remediation:** Grant a new UUID per claim, allow stale takeover within the owner lifecycle, require the exact tenant and attempt in success/failure updates, and mark processing conflicts retryable so the same command receipt can resume. Retain terminal expiry and validation. Takeover does not revoke already dispatched I/O; use distinct object keys and owner-local write intents. Source regressions unrun.
- **Detect:** `rg -n 'AttemptId|UPLOAD_FINALIZATION_LEASE_SECONDS|RenditionInProgress' crates/modules/rustok-media/src`.

### P-STORAGE-INVENTORY-OBSERVATION — inventory is not deletion authority

- **Category:** recovery and storage ownership.
- **Observed defect:** Media previously reconciled only known metadata; historical orphan objects and unresolved PUTs without visible objects had no bounded operator inventory. A missing metadata match or a single HEAD NotFound can be a concurrent or delayed-write observation, not proof that cleanup is safe.
- **Remediation:** Keep the inventory owner-local and read-only, require a tenant prefix, reconstruct canonical keys, check exact keys and identities across owner tables, and report both visible objects and unresolved journal samples. Bound sample memory independently of traversal; fail on list/DB errors. Require external quiescence and exact revalidation for deletion. Source regressions unrun.
- **Detect:** `rg -n 'inventory_storage|canonical_id|UnconfirmedPutObservation' crates/modules/rustok-media/src`.

### P-STORAGE-ATTACHED-REPLAY-VERIFICATION — Metadata replay is not physical byte evidence

- **Category / dimensions:** storage integrity, retry completeness, bounded reads.
- **Failure:** Registry HTTP upload and platform authoring skipped storage on
  an attached replay; a successful database receipt could conceal missing or
  corrupt bytes. Collision reads also buffered an unbounded second body.
- **Canonical correction:** authorize the canonical slot, conditionally create
  only an unattached object and verify its actual complete bytes against the
  bounded upload on every attempt. An attached replay must never recreate or
  overwrite missing/corrupt bytes.
- **Detection:** `rg -n 'artifact_already_attached|stage_publish_artifact_bytes' crates/modules/rustok-modules apps/server/src`.
- **Evidence:** [owner staging](../../crates/modules/rustok-modules/src/governance/upload.rs),
  [HTTP adapter](../../apps/server/src/services/registry_governance/publishing.rs),
  [platform authoring](../../crates/modules/rustok-modules/src/authoring.rs).
  Source regression authored, not executed.

### P-SNAPSHOT-COLLECTION-SCAN-PRIORITY — Apply eligibility before a bounded scan

- **Category / dimensions:** lifecycle progress, bounds, retention.
- **Failure:** Snapshot GC ordered all ready rows by age before applying its
  1,000-row scan limit. Old legal holds and future retention deadlines could
  indefinitely hide newer eligible snapshots.
- **Canonical correction:** prioritize durable interrupted claims, then rows
  satisfying local retention predicates, then retained rows. Preserve the
  policy decision and the locked precondition recheck before deletion.
- **Detection:** `rg -n 'MAX_SNAPSHOT_COLLECTION_SCAN|load_collection_candidates' crates/modules/rustok-modules/src/data_snapshot.rs`.
- **Evidence:** [snapshot collection and regression](../../crates/modules/rustok-modules/src/data_snapshot.rs).
  Source regression authored, not executed.


### P-SNAPSHOT-RECOVERY-FAILURE-ISOLATION — Preserve independent durable work

- **Category / dimensions:** lifecycle progress, failure propagation, bounded storage reads.
- **Failure:** one failed snapshot collection or copy-intent verification
  prevented later independent work; a single reconciliation transaction
  could roll back already verified receipts. Unbounded object reads and late
  restore quota checks admitted unnecessary memory and storage side effects.
- **Canonical correction:** keep per-claim completion independent and report
  the first failure after the bounded sweep. Verify exact metadata again
  before committing each receipt. Bound object reads by owner size and
  digest; validate the locked manifest and quota before reserving copy work.
- **Detection:** `rg -n 'reconcile_stale_intents|collect_candidate|read_verified_snapshot_object' crates/modules/rustok-modules/src`.
- **Evidence:** [snapshot service](../../crates/modules/rustok-modules/src/data_snapshot.rs),
  [copy-intent reconciliation](../../crates/modules/rustok-modules/src/data_snapshot_intents.rs).
  Source regressions authored, not executed.


### P-SNAPSHOT-RESTORE-REPLAY-AFTER-LOCK — Serialize by immutable identity

- **Category / dimensions:** idempotency, concurrency, lifecycle.
- **Failure:** a restore checked its receipt before acquiring a target lock
  filtered by mutable staging status; a concurrent successful restore could
  advance the target to verified and cause an exact retry to fail.
- **Canonical correction:** lock immutable tenant/owner/namespace identity,
  re-read the exact operation receipt, then check staging, contract, revision
  and reference predicates. Apply the same fence at final commit. A failed
  copy may recover only an exact committed receipt.
- **Detection:** `rg -n 'admit_restore_namespace|find_restore_operation_in' crates/modules/rustok-modules/src/data_snapshot.rs`.
- **Evidence:** [restore admission and regression](../../crates/modules/rustok-modules/src/data_snapshot.rs).
  Source regression authored, not executed.

### P-SNAPSHOT-SCAN-CONTINUATION — Persist progress independently of claim success

- **Category / dimensions:** bounded maintenance, concurrency, lifecycle.
- **Failure:** always selecting the first bounded page left later work
  inaccessible behind permanently retained or failing rows.
- **Canonical correction:** use an exclusive live keyset and persist the last
  examined position, including retained and failed entries. Advance using a
  revision compare-and-set, wrap at the end, and never treat scan progress as
  deletion or publication authority.
- **Detection:** `rg -n 'load_scan_checkpoint_on|advance_scan_checkpoint' crates/modules/rustok-modules/src`.
- **Evidence:** [checkpoint owner](../../crates/modules/rustok-modules/src/data_snapshot_scan.rs),
  [collection](../../crates/modules/rustok-modules/src/data_snapshot.rs),
  [copy intents](../../crates/modules/rustok-modules/src/data_snapshot_intents.rs).
  Source regression authored, not executed.

### P-RESTORE-CANCEL-BEFORE-EFFECT — Serialize release with first durable copy

- **Category / dimensions:** cancellation, lifecycle, external effects.
- **Failure:** releasing an abandoned restore hold without proving copy
  admission has stopped can race an already reserved external write.
- **Canonical correction:** authorize the exact cancellation, serialize
  with target admission and the durable hold, prove absence of all copy
  intents, commit terminal cancellation evidence and release together.
  First-copy admission locks/checks the same hold. Existing reservations
  are uncertain effects, not safe-to-delete or safe-to-release evidence.
- **Evidence:** [snapshot owner](../../crates/modules/rustok-modules/src/data_snapshot.rs),
  [database fence](../../crates/modules/rustok-modules/src/migrations/m20261212_000305_restore_cancel_before_copy.rs).
  This rule covers standalone pre-copy cancellation only.

### P-JOURNAL-ACK-FENCE-LIFETIME — Retain authority through the external effect

- **Category / dimensions:** event delivery, concurrency, operation ordering.
- **Failure:** the independent Module Build dispatcher committed publication
  verification before acknowledging the broker. Offline settlement could
  acquire its conflicting locks between verification and ACK.
- **Canonical correction:** return the transaction holding the existing
  journal publication/maintenance fence to the broker adapter. Hold it
  through the admitted ACK, then release it. Check generation on both sides
  of idle polling without holding a transaction across the poll or remote
  owner work. A confirmed ACK followed by SQL cleanup failure is not a
  refused ACK.
- **Detection:** `rg -n 'verify_consumer_publication_on|fence_consumer_operation_on|acknowledge\(' crates/workers/rustok-module-build-dispatcher/src crates/modules/rustok-events-module/src`.
- **Evidence:** [dispatcher](../../crates/workers/rustok-module-build-dispatcher/src/lib.rs),
  [shared PostgreSQL fence regression](../../crates/modules/rustok-iggy/tests/postgres_journal.rs).
  Extended source regression authored, unrun.

### P-ADVISORY-READ — Bound and authorize optional evidence

- **Category / dimensions** — authorization, side effects, failure handling and bounds.
- **Failure** — the previous AI Order reader accepted a forwarded grant after
  revocation. Per-ID timeouts accumulated and run diagnostics copied amounts
  and status snapshots from the model input.
- **Correction** — require both the request grant and current persisted
  tenant-wide scope. Apply one absolute deadline, deduplicate IDs and
  discard the whole batch on error or identity mismatch. Keep snapshots out
  of diagnostics. A required writer must instead reject before inference.

```rust
match tokio::time::timeout_at(deadline, read).await {
    Ok(Ok(row)) if row.order_id == requested => snapshots.push(row),
    _ => return degraded_without_snapshots(),
}
```

- **Detection** — `rg -n 'read_order_status|order_status_context|timeout_at' crates/modules/rustok-{ai,distribution}/src`.
- **Evidence** — [binding](../../crates/modules/rustok-distribution/src/ai_order.rs)
  and [advisory handlers](../../crates/modules/rustok-ai/src/direct_order_tasks.rs).

### P-REAUTHORIZE-AI-WRITES — Require current grants at owner calls

**Authorization and effect ordering.** The former Blog, Product and Media
pair factories checked forwarded permissions. A grant revoked during
inference could therefore survive the second admission check. Require both
the request grant and the current persisted grant. Run the check before
provider execution and again before the owner operation. Preserve owner
revision and receipt checks.

```rust
if !has_effective_permission(request_grants, &required)
    || !has_effective_permission(current_grants, &required)
{
    return Err(permission_denied());
}
```

Detect write paths with `rg -n 'check_admission|check_copy_admission|async fn save' crates/modules/rustok-distribution/src/ai_*.rs`.
See [shared admission](../../crates/modules/rustok-distribution/src/ai_integration.rs)
and the [Media revocation test](../../crates/modules/rustok-distribution/src/ai_media_tests.rs).


### P-CHANNEL-RULE-SHARED-TENANT-FK

Independent foreign keys on a policy rule prove only that its policy set and
its action channel exist; they do not prove common tenancy. Carry their shared
tenant on the owner row and enforce both composite references (or equivalent
SQLite child and parent guards). Refuse inconsistent historical rows before
backfilling; preserve the original deletion semantics. Detect with
`rg -n 'fk_channel_rules_tenant_|channel_resolution_policy_rules' crates/modules/rustok-channel/src`.
Category: persistence; dimensions: tenant scope, migration atomicity and direct
write integrity. Regression sources authored, unrun.


### P-CHANNEL-AUTH-FACT-TENANT-BINDING

An OAuth identity in a request extension is routing evidence only within the
already admitted tenant. Before projecting Channel facts, compare both the
Auth context tenant and the authenticated admission's tenant binding with the
selected tenant. Reject a mismatch before client-ID lookup or cache access;
never use Channel to select a tenant or authenticate a user. Detect with
`rg -n 'build_request_facts|HttpUserAdmission' apps/server/src/middleware/channel.rs`.
Category: request authority; dimensions: tenant isolation and transport facts.
Doctor opt-in contract review recognizes the historical direct
`HttpUserAdmission.current_user().oauth_app_id()` projection and the
canonical authenticated-arm projection missing one or both binding
rejections, including a missing preceding AuthContext tenant guard. It
is restricted to the known host Channel facts builder and same selected
tenant/app delegation; unfamiliar equivalent guards remain owner
review. [Historical fix](https://github.com/RusTokRs/RusTok/commit/aa9abe8a7dbf45596049d153790c387439d47175).
Regression sources authored, unrun.


### P-CHANNEL-BINDING-OBSERVED-STATE

A create/edit form that calls an upsert can overwrite a concurrently created
or changed binding even when its local selection is correct. Carry an explicit
missing or existing-ID/state expectation to the owner transaction. Compare
under the existing parent and child locks before deciding no-op or DML; on
mismatch return a reloadable conflict with no generation advance. Legacy
unconditional upsert remains explicit compatibility behavior. Detect with
`rg -n 'bind_(module|oauth_app)_checked|BindingExpectation' crates/modules/rustok-channel apps/server/src/controllers/channel.rs`.
Category: concurrent writes; dimensions: identity, stale state and invalidation.
Regression sources authored, unrun.

### P-HOST-QUERY-OUTPUT-ADMISSION — Revalidate composed URL selectors before writing history

- **Category:** UI routing. **Dimensions:** bounds and side-effect ordering.
- **Failure:** the Leptos storefront Product and Cart history writers admitted their inputs but could merge or re-encode them into a query exceeding the SSR/CSR host limits. Reloading the resulting URL then failed admission.
- **Correction:** reuse the canonical decoder on the final encoded query before calling the history adapter: `decode_single_value_ui_query(&query).ok()?;`. Refuse the write rather than dropping unrelated host selectors or truncating values.
- **Detection:** `rg -n 'selection_target|reference_target|decode_single_value_ui_query' apps/storefront/src/cart_buyer_route.rs apps/storefront/src/cart_buyer_client.rs`.
- **Evidence:** [host route composition and regressions](../../apps/storefront/src/cart_buyer_route.rs), [browser history caller](../../apps/storefront/src/cart_buyer_client.rs). Regression source authored, not executed.


### P-CHANNEL-PRIMARY-TARGET-OBSERVATION

An editor promoting a non-primary target may displace a newer primary chosen
by another operator even when the edited row itself is unchanged. Compare the
observed primary identity (including absence) under the same parent fence as
the promotion, as well as the exact edited row for updates. Do not reject a
non-promoting edit solely because an unrelated primary changed. No-op and
conflict decisions precede any primary-clearing DML. Detect with
`rg -n 'require_primary_target|TargetWriteExpectation' crates/modules/rustok-channel`.
Category: concurrent writes; dimensions: target selection, stale state and invalidation.
Regression sources authored, unrun.

### P-HOST-MODULE-REFRESH-PUBLICATION — Fence each operator refresh publication

- **Category:** UI lifecycle. **Dimensions:** concurrency, state transitions and scope integrity.
- **Failure:** the Leptos module workspace fenced only its installed-list response; slower registry, composition, build and marketplace reads could overwrite newer snapshots. Manual and polling catalog requests also wrote the same state independently.
- **Correction:** bind each publication to the active request sequence and ready Auth generation, verify after every await, and use one catalog publisher for the current applied filters. Refuse disposed or stale readers; a failed composition read cannot supply a write revision.
- **Detection:** `rg -n 'refresh_orchestration_state|refresh_marketplace_catalog|accepts_module_refresh_response' apps/admin/src/features/modules/components/modules_list.rs`.
- **Evidence:** [Leptos workspace and regression](../../apps/admin/src/features/modules/components/modules_list.rs), [Next workspace](../../apps/next-admin/src/features/modules/components/modules-list.tsx), [Next regression](../../apps/next-admin/src/features/modules/components/module-refresh.test.mjs). Regression sources authored, not executed.

### P-HOST-BUILD-SUBSCRIPTION-LIFECYCLE — Scope and release live build subscriptions

- **Category:** UI lifecycle. **Dimensions:** ownership, cleanup, stale response and recovery.
- **Failure:** leaked browser WebSocket closures survived route/session changes; connection acknowledgement prematurely disabled polling, subscription completion did not restore it, and broadcast payloads could overwrite newer owner state.
- **Correction:** one mounted Auth/tenant scope owns the socket and detaches its handlers before closing; accept only matching subscribed operation frames; bound handshake/reconnect and stop retrying protocol/operation denials. Treat broadcast events as hints coalesced into the next polling tick and retain periodic owner reconciliation, including while idle. Fence recovery reads as well.
- **Detection:** `rg -n 'BuildProgressSocket|SocketMaintenance|refresh_live_state' apps/admin/src/features/modules`.
- **Evidence:** [browser adapter and protocol regression](../../apps/admin/src/features/modules/transport/build_progress_socket.rs), [Leptos workspace](../../apps/admin/src/features/modules/components/modules_list.rs), [Next polling](../../apps/next-admin/src/features/modules/components/modules-list.tsx). Regression source authored, not executed.


### P-CHANNEL-TARGET-IDENTITY-SCOPE

Web hosts are tenant-exclusive; opaque non-web identities are channel-local
and case-sensitive. Enforce the appropriate uniqueness in storage, classify
conflicts with the same scope, and refuse ambiguous existing data instead of
merging settings. Category: persistence; dimensions: identity, concurrency,
migration and invalidation. Regression sources authored, unrun.


### P-CHANNEL-STALE-REMOVAL

A delete by row ID alone can remove a row changed since an operator opened the
catalog. Pass its observed state to the same owner fence used for edits and
compare before deleting. The guarded REST command requires JSON, so losing a
request body cannot silently downgrade it to legacy unconditional DELETE.
Keep unavailable Auth applications removable from Channel without revoking
credentials. Detect with `rg -n 'delete_target_checked|remove_module_binding_checked|revoke_oauth_app_binding_checked' crates/modules/rustok-channel apps/server/src/controllers/channel.rs`.
Category: concurrent writes; dimensions: identity, stale state, transport compatibility and invalidation.
Regression sources authored, unrun.

### P-CHANNEL-SELECTOR-PROJECTION-BOUNDS

The selected Channel read validated only blank/NUL input and accepted a
provider-returned nonempty slug even if it contained NUL or exceeded the owner
column width. Reuse `normalize_channel_slug` for input and returned identity;
reject malformed requests before dispatch and malformed provider projections as
invariant violations. Detect with `rg -n 'validate_slug_selector|normalize_channel_slug' crates/modules/rustok-channel/src/ports.rs`.
Category: typed read boundary; dimensions: identity, bounds, branch completeness.
The separate Channel Index identity selector also rejects decoded NUL before
SQL or gRPC dispatch, rather than classifying an invalid PostgreSQL text value
as storage unavailability. Its existing UTF-8 byte/count/canonical bounds
remain unchanged. Detect with `rg -n 'index_identity_selector_invalid' crates/modules/rustok-channel/ports/src`.
Regression sources authored, unrun.

### P-CHANNEL-CATALOG-AUTH-SCOPE

The Channel admin resource was tagged by tenant/page but not Auth generation;
the rendering branch did not check even the tenant before binding its rows to
current transport credentials. Capture the credential-free ready Auth generation
and tenant alongside the result, refuse stale or unready catalogs and bind
channel-name drafts and create receipts to the same scope. Never serialize the
access token in the SSR resource. Local mutation callbacks must check busy at
entry rather than rely on a disabled control, and shared action feedback must
be mounted in every workspace. Detect with
`rg -n 'catalog_scope_matches|auth_generation|busy.get_untracked' crates/modules/rustok-channel/admin/src`.
Category: client scope; dimensions: identity, concurrency and transport feedback.
Source regressions authored, unrun; cross-card coordination remains open.

### P-CHANNEL-GENERATION-WRITE-FENCE

A trigger that updates a singleton generation row can succeed with zero
affected rows when the authority is absent. This commits a routing mutation
without any durable invalidation and may reuse a stale replica baseline after
repair. Require a valid, incrementable generation and exactly one affected
row in the existing PostgreSQL/SQLite triggers; abort the mutation otherwise.
Never reconstruct the authority as a write side effect. Upgrade installed
schemas with a separate reversible migration; verify the old generation is
retained and that a failed trigger rolls back the changed row.
Detect with `rg -n 'Channel resolution generation unavailable|guard_resolution_generation' crates/modules/rustok-channel`.
Category: durable authority; dimensions: transactional integrity and cache freshness.
Source regressions authored, unrun.

### P-CHANNEL-WORKSPACE-COMMAND-ADMISSION

Per-card busy flags allowed overlapping writes and releasing them before a
fresh bootstrap made obsolete observations actionable after a write or
ambiguous failure. Share one root-mounted admission gate across every card
and create form. Bind each command to its ready catalog stamp (Auth
generation, tenant, refresh and request); check before dispatch and receipt
publication, reconcile on completion before releasing the gate, and do not
publish into a disposed card. Detect with
`rg -n 'MutationGate|MutationGuard|catalog_stamp' crates/modules/rustok-channel/admin/src`.
Category: client lifecycle; dimensions: concurrency, identity and outcome integrity.
Source regressions authored, unrun.

### P-HOST-MUTATION-ADMISSION — Serialize workspace command admission and reconciliation

- **Category:** UI lifecycle. **Failure:** per-card loading indicators did not prevent two callbacks sharing form state and owner revisions from dispatching concurrently; an old poll or an old-session receipt could publish after a command.
- **Correction:** acquire a synchronous mounted-scope guard before dispatch, verify the same scope before publishing, and exclude overlapping owner reads from mutation admission. Reconcile after acknowledgement or ambiguous failure; missing active-build or tenant state cannot imply absence. Preserve the exact recovery retry key/revision within the current mount and never override owner denial.
- **Evidence:** [Leptos workspace](../../apps/admin/src/features/modules/components/modules_list.rs), [Next workspace](../../apps/next-admin/src/features/modules/components/modules-list.tsx), [Next recovery](../../apps/next-admin/src/features/modules/components/recovery-workspace.tsx). Unit regression authored, not executed; mounted concurrency verification pending.

### P-HOST-TRANSITION-COMMAND-OWNERSHIP — Keep operator intents above remountable cards

- **Category:** UI lifecycle. **Failure:** transition cards owned in-flight mutation state and replay keys, so list refresh or tab replacement could dispose them while a command was pending; selected checkpoint and active list could disagree in revision.
- **Correction:** admit commands from the current workspace checkpoint under the shared write guard; retain exact owner-input keys at the mounted scope, reconcile after outcomes and fence all reads by request, selection and Auth. Prefer the newer checkpoint observation. Do not dispatch a changed command as an automatic retry.
- **Evidence:** [Leptos workspace](../../apps/admin/src/features/modules/components/modules_list.rs), [Next workspace](../../apps/next-admin/src/features/modules/components/modules-list.tsx). Regression authored; mounted verification pending.

### P-HOST-SSR-INERT-CONTROLS — Native navigation must survive scriptless delivery

- **Category / dimensions:** UI delivery; branch completeness and observable behavior.
- **Failure:** the storefront header's scope picker depended on Leptos click
  handlers, although the document host renders without whole-page hydration.
  It also submitted to a route other than the registered module route.
  The same delivery constraint applies to retry navigation in standalone Admin.
- **Correct pattern:** use native GET forms, select controls and links for
  navigation/read retry. Derive action paths from the admitted host route and
  offer only current enabled source scopes. Keep actual owner authorization
  server-side. Do not add a hydration bundle solely for ordinary navigation.
- **Detection:** inspect `rg -n 'on:click|on:submit|HydrationScripts' apps/admin/src apps/storefront/src`
  and verify each essential control on the actual scriptless SSR document.
  Regression source: [storefront header](../../apps/storefront/src/widgets/header/mod.rs),
  [admin dashboard](../../apps/admin/src/pages/dashboard.rs).
  SSR rendering/browser checks are not established by source inspection alone.

### P-PRODUCT-CATEGORY-SEO-STORAGE — Reject unsupported optional writes

- Category: persistence integrity; dimensions: branch completeness and side-effect completeness.
- Failure: category creation silently skipped supplied SEO copy on non-PostgreSQL storage,
  while blank strings on PostgreSQL materialized empty SEO-only rows.
- Correction: normalize blank optional copy to absence, then validate the selected storage
  capability before beginning the cross-owner write; retain the same guard at persistence.
  A backend with no canonical SEO storage must not acknowledge a nonempty SEO write.
- Detection: `rg -n 'ensure_category_seo_backend|write_category_seo_translation_in_tx' crates/modules/rustok-product`.
- Evidence: Product category creation source correction and two unrun regression definitions
  in `crates/modules/rustok-product/src/services/catalog_schema_service/categories.rs`.

### P-PRODUCT-TAXONOMY-UNAVAILABLE — Do not finalize dependency failures as invalid requests

- Category: typed error and receipt integrity; dimensions: branch completeness and recovery.
- Failure: the absent Taxonomy adapter returned Product Validation for nonempty tag writes
  and category synchronization. The Product receipt boundary could finalize this temporary
  dependency failure as a terminal rejection, unlike the same adapter's reads.
- Correction: classify missing required providers as Core External (retryable Unavailable);
  retain successful empty operations only when there is no dependency work. Use the existing
  Product error mapper and receipt terminal policy, not a new error hierarchy.
- Detection: `rg -n 'require an active Taxonomy capability|requires an active Taxonomy capability' crates/modules/rustok-product/src/ports/taxonomy.rs`.
- Evidence: source regression `missing_taxonomy_writes_are_retryable_dependency_failures`
  in that file; not executed.

### P-TAXONOMY-MODULE-CATEGORY-ADMISSION — Generic commands cannot bypass module ownership

- Category: authorization and cross-owner invariants; dimensions: alternate entry points, deletion and hierarchy integrity.
- Failure: generic Category placement and cleanup-delete commands admitted module-scoped categories even though generic term CRUD already required the owning module. A caller could bypass the consumer's membership, inheritance and lifecycle policy.
- Correction: after tenant-scoped owner lookup under the existing transaction fence, refuse module scope on generic commands before any mutation or cleanup. Keep explicit module-scope owner commands available; do not grant their authority to generic transports.
- Detection: `rg -n 'Module-owned Category|Module-owned Categories' crates/modules/rustok-taxonomy/src/{category_hierarchy,category_delete}.rs`.
- Evidence: two source regressions in `crates/modules/rustok-taxonomy/tests/category_hierarchy.rs`, unrun.

### P-PRODUCT-CATEGORY-POINT-WRITE — Directory bounds must not gate ancestry writes

- Category: query scope and lifecycle completeness.
- Failure: child creation loaded the entire bounded category directory, rejecting valid parent IDs in tenants exceeding its 1,000-row cap and coupling a point mutation to unrelated owner projections.
- Correction: follow the selected live Product ancestry inside the existing tenant writer fence, validate every exact Taxonomy owner, bound traversal by canonical depth, and retain the visible-root projection rule. Leave the directory cap and authoritative Taxonomy mutation checks intact.
- Evidence: `category_child_creation_is_independent_of_directory_limit` in Distribution's `tests/product_taxonomy.rs` (source only, unrun).


### P-SCAFFOLD-RELEASE-FEATURE-OMISSION — A reviewed module must be in the expanded build

A generated native module had a Cargo `mod-*` feature and manifest entry,
but no default or reviewed opt-in root, so the real release planner could
silently omit its implementation while the UI was registered. The
generator must register that feature in `native-composition-opt-ins`
exactly once (not turn it on by default); the shared manifest owner
rejects a selected declared module missing from the expanded native
feature set. The converse still rejects effective unselected modules.
Category: composition integrity; dimensions: branch completeness, owner
identity and selected/observed parity. Detection:
`rg -n 'native-composition-opt-ins|composition_roots' xtask/src/scaffold crates/libs/rustok-manifest/src`.
Owner: [native build](../../crates/libs/rustok-manifest/src/native_build.rs);
adapter: [scaffold registration](../../xtask/src/scaffold/registration_toml.rs).


### P-MODULE-SECURITY-ABSENT-WITNESS

- **Category / dimensions:** authorization, continuity, persistence.
  Global release-security and registry-witness readers could treat an RLS-hidden
  row as an implicit clear or unlisted baseline. Observe absence only with
  complete visibility of every global authority relation in the same statement;
  commit checks require current isolation. Preserve exact successor revisions
  and terminal revocation even under ordinary DML. An independent current-grant
  gate must deny blocked releases without claiming execution-lease continuity.
- **Owner:** [security state](../../crates/modules/rustok-modules/src/security_state.rs),
  [capability router](../../crates/modules/rustok-modules/src/artifact_capability_router.rs);
  [witness migration](../../crates/modules/rustok-modules/src/migrations/m20261223_000339_artifact_security_state_integrity.rs).

### P-MODULE-OBJECT-GC-UNPROVEN-FIRST-DELETE

- **Category / dimensions:** destructive effects, tenant identity, timing.
  A queue locator with an old-looking suffix is not proof of owned bytes.
  Require exact published allocation evidence before the first delete or
  reclaim; retire it durably under the claim and recheck grace using the
  database clock after acquiring owner locks. Missing or foreign identity
  remains retained, even if the object exists and no local reference is visible.
- **Owner:** [data-object GC](../../crates/modules/rustok-modules/src/data/gc.rs).

### P-RECOVERY-CIPHERTEXT-EXACT-READBACK

- **Category / dimensions:** recovery integrity, side-effect ordering.
  A structurally valid ciphertext/KMS key-version response alone does not
  establish a usable recovery point. The settings owner previously validated
  only the ciphertext envelope before persisting creation. Authenticate the
  returned ciphertext under the full reviewed context and compare the exact
  canonical bytes before writing a point, receipt or outbox event:
  `if cipher.decrypt(&context, &ciphertext).await? != canonical_bytes { return Err(integrity_error); }`.
  A wrong authenticated value or unavailable decrypt must leave no durable
  recovery claim. Recheck integrity independently before purge/restore.
- **Detection:** `rg -n 'cipher\.encrypt|cipher\.decrypt|validate_ciphertext' crates/modules/rustok-modules/src/artifact_settings_recovery.rs`; review create-before-insert control flow and the wrong-plaintext regression.
- **Owner:** [settings recovery](../../crates/modules/rustok-modules/src/artifact_settings_recovery.rs).

### P-ARTIFACT-QUEUE-RETIREMENT-FENCE

- **Category / dimensions:** lifecycle, concurrency, destructive admission.
  Event and schedule enqueue previously read the shared admitted descriptor
  without locking its installation/admission rows. An uninstall could retire
  the work generation after that read and before the enqueue committed.
  Retain shared exact installation/admission row fences through queue
  enqueue, claim and materializer commit; re-read after admission. Use
  PostgreSQL NOWAIT to avoid an inverse wait from a queue claim and a
  SQLite zero-row writer reservation; do not turn contention into terminal
  delivery cancellation. Purge requires the exact retired generation,
  complete queue/intent visibility and no unresolved transition/journal
  claim under the existing exclusive owner fences. Neither an expired lease
  nor an empty queue proves a physical worker stopped.
- **Detection:** `rg -n 'load_admitted_descriptor|FOR SHARE OF installation, admission|artifact_retirement_block' crates/modules/rustok-modules/src`.
- **Owners:** [delivery admission](../../crates/modules/rustok-modules/src/delivery_descriptor.rs),
  [retirement prerequisite](../../crates/modules/rustok-modules/src/artifact_retirement.rs).

### P-ARTIFACT-PRIVATE-WRITE-RESERVATION-FENCE

- **Category / dimensions:** external effects, idempotency, concurrency,
  destructive admission. Direct object/chunk writes previously allocated a
  permanent key in a separate transaction after checking execution/session
  eligibility. Purge or revocation could win the gap before provider I/O,
  and an exact chunk replay allocated a new unresolved key. Commit the exact
  physical reservation with current execution and namespace/session authority;
  check the same quota/revision rules before dispatch and publication.
  Keep provider I/O outside SQL locks. Data purge reads the reserved,
  non-abandoned identities with complete visibility under the namespace
  fence. No timeout or compensation is terminal proof; ambiguous reservations
  need independent reconciliation. The host-only direct absence command
  binds the exact reserved non-referenced identity and unique independent
  evidence, observes provider HEAD outside SQL locks, then reauthorizes and
  commits receipt/abandonment together. It never deletes visible bytes.
  Do not reuse the restore-specific abandonment command for direct writes.
- **Detection:** `rg -n 'prepare_object_write|lock_open_upload_chunk_on|has_unsettled_private_object_keys' crates/modules/rustok-modules/src/data`.
- **Owners:** [object broker](../../crates/modules/rustok-modules/src/data/objects.rs),
  [chunk owner](../../crates/modules/rustok-modules/src/data/upload.rs),
  [allocation ledger](../../crates/modules/rustok-modules/src/data/helpers.rs),
  [direct reconciliation](../../crates/modules/rustok-modules/src/data/direct_write_reconciliation.rs),
  [purge owner](../../crates/modules/rustok-modules/src/data/purge.rs).

### P-MODULE-SETTINGS-COLLECTION-HELD-PREFIX

- **Category / dimensions:** liveness, bounded scanning.
  A fixed first page of policy-denied or held settings recovery points could
  prevent every later point from reaching its locked collection check. Return a
  tenant/policy-bound continuation after the last examined point; resume after
  held rows and wrap after end of round. This cursor is not deletion authority.
- **Owner:** [settings recovery collection](../../crates/modules/rustok-modules/src/artifact_settings_recovery.rs).


### P-MODULE-OPERATOR-PROJECTION-IDENTITY

- **Category / dimensions:** read consistency, tenant scope, exact transition identity.
  An operator read using separate unscoped pool queries could hide the active
  installation under PostgreSQL RLS, combine different snapshots, infer a
  predecessor from a chronological neighbor, or label blocked admissions
  Active. Scope one consistent read transaction, require an unambiguous
  validated admission and use the exact persisted predecessor pointer and
  consistent status/hold basis. Unknown shared platform impact is not zero
  and cannot prove automatic eligibility. Fingerprint displayed facts rather
  than only manifest digests; the read projection is not operation authority.
- **Owner:** [Modules operator](../../crates/modules/rustok-modules/src/operator.rs).

### P-OPERATIONS-TOOL-RELEASE-AND-REPORT-IDENTITY

- **Category / dimensions:** immutable signed identity, concurrency, recovery.
  Conflict-ignored publication cannot acknowledge a different release with
  the same ID or version. Read the actual persisted signed bytes in the
  transaction, use representable signed timestamp precision and typed
  backend binds. A desired component digest can be identical during forward
  maintenance and predecessor recovery: include the owner recovery attempt
  in the report, compare it under the operation lock and deny stale effects.
- **Owner:** [operations-tool maintenance](../../crates/modules/rustok-modules/src/operations_tool.rs).


### P-MODULE-QUEUE-DRAIN-REPLAY

- **Category / dimensions:** destructive batch bounds, authorization, replay.
  A zero limit must not silently become a destructive one-item batch, and a
  lost response to a bounded drain must not cancel the next page on retry.
  Validate the exact installation/tenant and command context, require
  transaction-held authorization before replay/effect and at commit, and
  persist the actor-bound receipt with both queue mutations. Treat recorded
  remaining counts as a snapshot, not as proof that in-flight work stopped.
- **Owner:** [queue-drain service](../../crates/modules/rustok-modules/src/queue_drain.rs).


### P-MODULE-BUILD-EXACT-EXECUTION-FENCE — lease expiry does not grant execution

- **Observed defect:** Replacing an expired module-build claim can launch a
  second remote OCI/signing operation while the original is unresolved.
- **Remediation:** Only queued-to-running owner CAS grants execution, with
  exact event identity. Preserve live/expired claim, query only an exact
  fence-bound terminal receipt, accept late evidence only for the current
  claim, and protect the transition in storage. Unresolved receipts block
  acknowledgement. Local receipt caching is not global provider quiescence.
- **Verification:** `build::tests::lost_response_redelivery_queries_only_receipt_and_never_redispatches`,
  `build::tests::database_fence_rejects_old_dispatcher_reclaim_and_sqlite_replace`.


### P-BUILD-SOURCE-EXACT-STREAM — hashing a path does not verify later reads

- **Observed defect:** Source CAS inspected and hashed an archive, then reopened
  its path to extract or copy. A different stream could be consumed under the
  first stream's identity; syntax checks, implicit directories and actual
  trailing bytes also differed between inspection and extraction.
- **Remediation:** Parse, hash and mirror/extract one bounded retained stream.
  Bind unsafe-format denial to the requested digest, count actual bytes and
  implicit directories, and reject path/file-directory aliases in every ingress.
  Do not expose the final build source to the network-scoped materializer;
  freshly extract it from verified CAS afterward and repeat config/cache checks.
  Archive identity is not a persistent tree snapshot: use the parser's exact
  payload digest and directory manifest to recheck complete materialized
  trees before and after local execution, retaining inode/version evidence.
  Do not classify source failures from a changed tree.

- **Verification:** opened_archive_is_not_replaced_between_hash_and_extraction,
  exact_stream_bounds_include_every_terminator_byte,
  dependency_source_and_final_build_source_are_independently_materialized.

The same retained-handle rule applies to local terminal receipts: a synced
named staging file followed by a path-based hard link can publish a different
inode; stat followed by path-open can read a different inode. Reserve the
unnamed worker-owned inode before execution, link the exact synced descriptor
create-only, and require a stable single-link private file in the retained
root during recovery. Sync the existing directory name before accepting it.
Verify with terminal_receipt_rejects_aliases_permissions_and_attempt_root_replacement.

For immutable artifact ingestion, an async cleanup statement after verification
or CAS cannot run if that future is dropped. Create a private staging file
create-only, assume cleanup ownership only after successful creation, and
transfer its RAII owner across every await until the next owner consumes it.
A failed create must not unlink another file; an interrupted pull must not
leave a complete-looking local stage. Distributed pull streams require both
the exact size/digest and a terminal frame plus successful EOF, not just a
matching prefix. Verify cancellation while trust verification is pending,
overlong/truncated streams, and wrong reference/media type. The local
cancellation proof does not establish remote registry or deployment quiescence.



### P-BUILD-TERMINAL-FENCE — result equality does not prove the original claim

- **Observed defect:** Recording a completed build cleared the original
  execution claim UUID; replay compared result hashes alone and could not
  distinguish another claim presenting the same bytes. Ordinary owner SQL
  could also rewrite immutable request and terminal result evidence.
- **Remediation:** Atomically transfer the original private claim into the
  terminal row, require its revision and identity for claim-bearing replay,
  and recheck the exact persisted result before the completion event. Guard
  writes, deletion, SQLite replacement and PostgreSQL truncate. Preserve
  historical results without fabricating lost claim identities. Correlate
  diagnostic evidence by digest, not by exposing claim authority.
- **Verification:** terminal_replay_requires_original_claim_and_inventory_retains_fence_digest,
  sqlite_module_build_settlement_guards_exact_transfer,
  postgres_module_build_settlement_guards_exact_transfer.

### P-BUILD-BOUNDED-DIAGNOSTICS — a settlement budget must not hide history

- **Observed defect:** The only global build inventory rejects more than
  4096 rows, including immutable completed history; operators could not
  inspect a single outstanding claim once that total was reached.
- **Remediation:** Use the same exact owner decoder for bounded request-ID
  keyset diagnostics and exact tenant/request lookup. Require complete
  visibility for each independent snapshot and distinguish invalid evidence.
  A continuation is not a complete proof; preserve the separate fenced
  settlement total budget. Do not expose private claim or payloads.
- **Verification:** build_obligation_pages_are_bounded_and_exact_lookup_never_proves_settlement,
  postgres_build_obligation_diagnostics_refuse_rls_filtered_visibility,
  diagnostic_cli_reads_bounded_owner_page_and_exact_request_without_payload.

### P-BUILD-FENCED-PAGED-SETTLEMENT — bound memory, not the diagnostic history

- **Observed defect:** The 4096-row diagnostic cap was also a hard limit on
  offline settlement of an immutable build ledger. A completely terminal
  history could permanently block a journal rebind.
- **Remediation:** Separate the explicit total settlement budget from the
  diagnostic cap, and scan bounded keyset pages under one retained owner
  write fence and complete visibility. Validate all evidence, fail closed on
  any unresolved row or lookahead overflow, and use the same owner limit in
  both offline composition manifests. Independent diagnostic pages, counts
  and truncation cannot authorize settlement.
- **Verification:** sqlite_fenced_settlement_scans_history_above_diagnostic_limit,
  postgres_fenced_settlement_retains_write_fence_across_pages,
  module_build_manifest_accepts_explicit_larger_settlement_budget.

### P-BUILD-COLD-CARGO-CACHE — resolved identities do not verify cached source

- **Observed defect:** A shared/materialized Cargo home could contain modified
  registry/src files or configuration while Cargo.lock remained fixed. Host
  cargo metadata with cleared environment also failed to locate rustc. The
  previous lock check accepted ambiguous dependency names and ignored resolved
  graph edges.
- **Remediation:** Import only lock-checksummed compressed registry inputs and
  bounded sparse-index data through retained handles; validate expansion,
  manifests, exact package identities and edges; use separate fresh metadata
  and cold build homes, pin the compiler and cache digest, and fail closed
  on unsupported or mismatched input. Do not equate a launcher receipt with
  proven immutable external mounts.
- **Verification:** registry_import_excludes_preunpacked_sources_and_rechecks_every_staged_byte,
  immutable_cached_manifest_cannot_redirect_host_cargo_to_a_path_dependency,
  real_cargo_metadata_uses_only_checked_cold_cache.


### P-BUILD-DERIVED-SPARSE-INDEX — archived bytes do not verify index feature metadata

- **Observed defect:** Lock-checksummed archives were copied into a cold Cargo
  home, but the provider's sparse index could change default or optional
  features, dependency alias/target/kind, or version selection data without
  changing archive bytes.
- **Remediation:** Derive only locked-version records from checked normalized
  crate manifests and exact checksums, preserve resolver-relevant semantics,
  reject unsupported/ambiguous forms and never read the provider index. The
  generated yanked flag prevents new resolution, not proof of registry status.
- **Verification:** generated_records_match_real_registry_manifest_semantics,
  real_cargo_resolves_authenticated_renamed_and_weak_features.


### P-BUILD-SEED-AND-SUPERVISOR-RECEIPT — separate mutable execution from evidence

- **Observed defect:** The launcher received the verified cold seed as writable
  CARGO_HOME and the worker dropped the checked tree before launch; metadata
  HOME/target were reused. A receipt in guest output could be substituted and
  a request-matching receipt did not bind the emitted result.
- **Remediation:** Stage distinct seed and writable scratch, account for the
  extra compressed copy, retain the seed identity, verify exact files and
  versions before/after execution, and use a supervisor-only receipt directory
  with an exact result digest. Fail closed on changed inputs or missing evidence;
  local checks do not prove physical external mount isolation or termination.
- **Verification:** cache_seed_rejects_replacements_and_restored_bytes,
  seed_budget_accounts_for_the_distinct_writable_copy,
  guest_output_cannot_substitute_supervisor_receipt_or_result_bytes,
  worker_launcher_boundary_rejects_mutated_seed_and_guest_receipt,
  real_cargo_metadata_uses_only_checked_cold_cache.
- **Detection:** `rg -n 'RUSTOK_MODULE_BUILD_CARGO_CACHE_SEED|RUSTOK_MODULE_BUILD_OCI_RECEIPT_DIR|verify_cache_seed|oci_job_result_digest' crates/workers/rustok-module-build-worker/src`.
  Category: runtime isolation; dimensions: identity, resource bounds, result settlement.


### P-OWNER-RECEIPT-SQL-PROJECTION — execute receipt proof queries

Category: persistence; dimensions: branch completeness, identity and replay.
An owner-stage receipt query contained literal backslashes and projected only
the old command fields even though the verifier required the resulting
revision, current request, exact stage identity/status and receipt count.
Compilation cannot validate raw SQL or its result column names. Select the
proof columns and owner joins in the same query, e.g.
`SELECT o.resulting_request_revision, r.revision AS current_revision,
s.request_id AS stage_request_id ...`, with bound values; use ordinary
multiline Rust strings or a single line-continuation backslash. Exercise both
the real writer/read-back and historical replay against the database, including
a substituted stage and duplicate revision.

Detection: `rg -n 'validation_stage_report_replay|record_validation_stage_report_receipt' crates/modules/rustok-modules/src/governance`.

### P-SQLITE-HOST-SCHEMA-FIXTURE — include the actual migration prerequisites

Category: persistence testing; dimensions: order of operations and schema
integrity. A standalone Modules fixture ran the entire owner migration chain
without the host-owned `platform_state` table. SQLite accepted the trigger
definition but rejected a later schema alteration because the referenced
table did not exist. Compose the explicit empty host-schema fixture before
the owner migrations; never disable trigger enforcement or seed a fake
active authority. An upgrade regression must stop the migration list at its
predecessor, not apply newer migrations out of order.

Detection: `rg -n 'ModulesModule.migrations\(\)' crates/modules/rustok-modules`; inspect real host migration order and fixture setup.

### P-OWNER-FIXTURE-DRIFT — consumer fixtures bypass platform settings

Category — ownership and persistence. Dimensions — authorization and
transaction consistency. Forum and SEO fixtures read settings with local
queries that ignored the module grant. One reader also converted invalid
JSON to defaults. Use the same Modules reader as the host and replace only
the port whose failure or stale result the scenario exercises. Commerce
fixtures also changed module enablement across projects with a broad update.
Always address one project and slug and require exactly one affected row.

```rust
let project = rustok_test_host::setup_module_settings(&db).await?;
rustok_test_host::enable_module(&db, project, "seo", settings).await?;
let reader = rustok_test_host::settings_reader(db.clone());
rustok_test_host::set_module_enabled(&db, project, "seo", false).await?;
```

Detect direct edges with `python3 scripts/architecture_dependency_guard.py`.
Find copied queries with `rg -n '(FROM|INTO|CREATE TABLE) tenant_modules' crates/modules/rustok-{forum,seo}`.

### P-BOUND-INSERT-LIMIT — concurrent intake exceeds the limit

Category — persistence. Dimensions — concurrency and isolation.
Forms counted recent submissions and inserted on separate autocommit
operations. Two callers could observe the same remaining slot. Bind the
table first, then serialize the count and insert for that business key.
PostgreSQL uses a transaction advisory lock and a fresh read after waiting.
SQLite starts an immediate write transaction. Notify only after commit.

```rust
let saved = submissions.insert(row, Some(limit)).await?.ok_or_else(rate_limited)?;
```

Find separate checks with `rg -n 'enforce_rate_limit|\.count\(' crates/modules/rustok-forms/src`.
See [bound storage](../../crates/libs/rustok-api/src/bound_table.rs).

### P-EXTERNAL-PUBLICATION-IDENTITY — metadata occurrence is not the executable

- **Observed defect:** External-prebuilt staging compared the JSON attachment
  checksum to the executable digest, while its worker branch could report
  delivery validation success without calling the independent verifier. A real
  separately built OCI artifact could not satisfy the publication contract.
- **Remediation:** Preserve each immutable identity (attachment generation,
  metadata checksum, canonical OCI manifest, payload and finalized descriptor).
  Bind the reviewed owner stage to the author metadata, exact repository and
  independently verified provenance under the current validation claim. Require
  the resulting witness before success. Never manufacture a build-service
  attestation for an external build, and never grant its validation worker a
  publication lease; use the isolated pull credential contract.
- **Detection:** Compare every origin's worker branch, owner stage lookup,
  admission subject, migration guard and final contract projection. Test a
  correct package with deliberately different metadata/payload hashes, wrong
  repository/descriptor/provenance, missing claim and legacy unbound stages.
