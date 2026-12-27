# `rustok-notifications` Documentation

## Purpose

`rustok-notifications` is the notification owner for user notifications, templates, delivery channels, and preference management.

## Scope

- Notification templates, queues, delivery status, and user preferences;
- Multi-channel delivery (in-app, email, push);
- Read/unread tracking and batching.

## Integration

- Consumes domain events delivered through the selected Events profile to trigger notification delivery;
- Provides GraphQL and native ports for in-app inbox and settings.

## Verification

- `cargo test -p rustok-notifications`
- `cargo xtask module validate notifications`

## Related documents

- [Crate README](../README.md)
- [Implementation Plan](./implementation-plan.md)

# `rustok-notifications` live contract

## Responsibility zone

Notifications owns inbox/read state, exact unread counts, bounded mark-all,
selected-ID state commands, bounded exact-group state commands, durable grouping,
exact-group reads, bounded group summaries, authenticated native/GraphQL storefront reads
and open authorization, the module-owned grouped storefront UI, preferences, bounded fanout,
digests, retention, delivery attempts, intake receipts/quarantine, and replay/reconciliation. Source modules own semantic state, subscriptions, audience
facts, visibility, target authorization, and routes. Profiles and Social Graph own
recipient privacy. Delivery modules own channel transports.

## Integration boundary

[`rustok-notifications-ports`](../ports/README.md) is the portable source and
reconciliation contract. Native producers use [`rustok-notifications-embedded`](../embedded/README.md) to register
`NotificationSourceProviderFactory` values through `ModuleRuntimeExtensions`; the
server materializes them with `HostRuntimeContext` only when Notifications is selected.
The native registration helpers bind the source slug to
`ModuleRuntimeExtensions::registering_module_slug()`; registration outside a module
hook or a slug claimed on behalf of another module is rejected. Duplicate slugs,
direct/deferred provider collisions, source identity mismatches, and build failures
are startup errors. Explicit standalone hosts and detached tests can populate
`NotificationSourceRegistry` or `NotificationSourceFactoryRegistry` directly;
that is trusted composition, not a portable module authorization mechanism.

The owner does not decode platform envelopes and does not read producer-private or
Modules-private tables. The executable server injects envelope decoding and
cross-owner policy ports. Producer transactions remain independent from notification
availability.

Notifications remains absent from `settings.default_enabled`; tenants must have an
effective `notifications` capability before provider materialization, audience
resolution, or candidate processing.

## Persistence

Twelve ordered module-local PostgreSQL/SQLite migrations own notification/read
lifecycle, delivery attempts, fanout jobs/items and leases, durable source inbox
state, outbox intake receipts/quarantine, preferences, digests, encrypted push
subscriptions, group-key population, the group-summary access path and email enrollment:

1. `m20260721_000010_create_notification_persistence`;
2. `m20260722_000011_create_notification_source_inbox`;
3. `m20260722_000012_add_candidate_processing`;
4. `m20260723_000013_add_outbox_intake_receipts`;
5. `m20260723_000014_add_outbox_intake_rejections`;
6. `m20260726_000015_populate_notification_group_keys`;
7. `m20260726_000016_add_notification_group_summary_index`;
8. `m20261204_000017_fix_notification_tenant_guard`;
9. `m20261206_000018_create_mention_email_enrollment`;
10. `m20261211_000019_create_fanout_cursor_history`;
11. `m20261211_000020_bind_mention_email_enrollment`;
12. `m20261211_000021_record_mention_email_reconciliation`.

Accepted and rejected intake outcomes are keyed by the delivered event ID and mutually
exclusive. Source inbox and accepted receipt commit in one transaction. Permanent
invalid envelopes are quarantined; retryable failures retain no terminal intake
record. Accepted replay re-decodes the current envelope and must match persisted
source identity. The intake consumer neither depends on nor mutates relay status.

Missing notification group keys are assigned as
`g1:{target_owner}:{target_id}`. Existing null values are backfilled and explicit
non-null keys remain authoritative. PostgreSQL assigns missing keys before insert;
SQLite assigns them inside the inserting transaction. The partial
`idx_notifications_group_summary` index orders non-archived grouped rows by exact
recipient latest activity. Existing `idx_notifications_group` supports exact group
scans, bounded group-state selection, and stored counts.

The schema stores no source-private payload, rendered HTML, contact address, phone
number, or plaintext push endpoint. Global server migration composition remains a
maintainer verification gate.

## Runtime pipeline

### Durable event intake

The host injects the distribution compatibility decoder for registered
historical notification source events from root and sealed envelopes. `NotificationEventIntake` commits an accepted inbox reference and
receipt, or a permanent rejection, using only Notifications tables. The
acknowledged Iggy module consumer composes this intake before the remaining
effects when intake is enabled. It commits the broker offset after the chain
succeeds. A retry of the
same event reuses the owner receipt even if a subsequent effect or the offset
commit failed. PostgreSQL serializes terminal decisions on the existing
event-identity lock in both delivery paths.

The Outbox profile uses the Outbox intake worker with an injected
`SqlEventIntakeSource`. Events locks the original Outbox row inside the
Notifications transaction, and the receipt port includes the acknowledgement
in that same transaction. Both paths share the same owner tables and event identities.
For compatibility the receipt tables and their delivered-event ID column retain
their Outbox names.

Messenger notification sources are keyed per message. The decoder also provides
the conversation ID used by earlier intake versions. Both paths reuse existing
inboxes and receipts for the same tenant, source, type, and message revision.
Later messages in that conversation receive their own inbox entries. Stop
all old-version intake workers before deploying this decoder. Any earlier
terminal rejections remain available for quarantine review. To find prior
message identity conflicts, filter `notification_outbox_intake_rejections`
by `messenger.message.dispatched` and `NOTIFICATION_SOURCE_IDENTITY_CONFLICT`,
then inspect the retained source event before deciding how to recover it.

`NotificationOutboxIntakeWorker` supplies claimed event types and its two terminal-ID
subqueries to the Events SQL source. The adapter selects supported committed
`sys_events` rows in stable `created_at/id` order, 32 by default and 64 maximum.
Accepted receipts and permanent rejections are anti-joined in that single query,
preventing invalid head-of-line starvation. Notifications does not define or query
the Outbox entity directly.
The server retains an exclusive process-local `created_at/id` cursor across
successful selections (including pages with retryable failures), preserves it
on selection errors, and wraps at the end of the scan. No retryable event is
acknowledged or excluded durably; restart begins from the oldest pending row.
SQLite retains the stored timestamp representation for exact tie handling.
The loop is default-off behind `RUSTOK_NOTIFICATIONS_OUTBOX_INTAKE_ENABLED`. When enabled, the server calls the Events intake adapter to register the decoder's supported event types in the generic Outbox consumer ledger before starting retention. A neutral receipt port writes the Outbox acknowledgement in the same transaction as an accepted receipt or permanent rejection; retryable failures do not acknowledge. Startup backfills prior terminal receipts before retention begins. The standalone intake uses only the owner inbox, receipts and rejections.

### Durable source fanout

`NotificationFanoutService` is the canonical lease and persistence authority.
`NotificationFanoutWorker` selects tenant-scoped source/job work without acquiring
leases; the default/hard batch is 32/64 and one audience page is capped at 256.
Before each source or job call, the server resolves effective `notifications`
capability and checks the worker stop signal again after the asynchronous
policy evaluation, before admitting a new materialization or fanout page.

Disabled tenant work is moved to `retryable_error` for 300 seconds; temporary policy
lookup failure is deferred for 30 seconds. Owner CAS transitions preserve execution
attempt count, set `next_attempt_at`, clear lease fields, and persist stable error metadata
before any producer call. The loop is default-off behind
`RUSTOK_NOTIFICATIONS_FANOUT_WORKER_ENABLED` and creates only pending candidates.

Every source, fanout and candidate claim stores a fresh UUID-suffixed lease
owner fence (bounded worker prefix plus unique claim identity). Reusing a worker
name after expiry does not let the old invocation finish a new claim. Source
materialization inserts/validates the descriptor job and commits its completed
inbox link in the same transaction; an unlinked new job cannot become runnable.
Previously stranded jobs from older writers are not repaired by this change.
Source materialization and each audience checkpoint admit at most ten execution
attempts. Claims increment the counter atomically before provider work; crash
recovery cannot admit an eleventh attempt. Successful page persistence resets the
counter. Retryable failures back off exponentially (30 seconds to one hour).
At exhaustion source work becomes rejected and fan-out becomes dead letter;
policy deferral cannot reopen either terminal state or charge a new execution.
Existing attempt counts are preserved. Long pending moderation currently consumes
this budget through the generic retryable provider error; a typed provider deferral
and authorized operator recovery remain separate release gates.

A bounded producer scan may return zero recipients with a next cursor. The cursor
must differ from the claimed cursor; the owner persists it under the same lease CAS,
creates no candidates, and keeps the job pending. Oversized pages and stalled
cursors fail closed. Each advancing cursor is uniquely recorded in durable
job-scoped history in the page transaction. Returning to any recorded cursor
rolls back the page and moves the job to dead letter. Existing jobs are seeded
with their current checkpoint; pre-migration history is unavailable.

### Candidate policy and lifecycle-serialized inbox creation

`NotificationCandidateWorker` selects bounded tenant-scoped work without acquiring
a lease. Before canonical claim, the server calls
`EffectiveModulePolicyService::resolve_snapshot`, requires `notifications`, and
captures the deterministic policy revision plus the manifest default-enabled module
set. The server rechecks the stop signal after that async observation, before
starting the next candidate claim; an operation already begun is left to finish. Disabled or unresolved work receives the 300/30-second owner CAS backoff
without invoking recipient privacy or source providers.

Enabled work is processed in this order:

1. claim or recover the candidate lease;
2. resolve exact preferences before wildcards;
3. evaluate Profiles/Social Graph recipient policy;
4. invoke source candidate admission (the default reauthorizes the target;
   Forum also verifies the exact event, current mention or subscription and
   source placement);
5. open the final notification transaction and validate the lease;
6. invoke `NotificationTenantCapabilityCommitGuard` with the observed policy
   revision and manifest defaults;
7. recheck preferences;
8. insert or validate one notification and complete the candidate under the same
   lease CAS.

The commit guard delegates to `SeaOrmModulePolicyRevisionConsumer`. The Modules
owner locks the `module.lifecycle` cursor and resolves `tenant_modules` on the
candidate transaction using already-observed manifest defaults. Current
`notifications` enablement and the observed revision must both match.

On PostgreSQL, the cursor uses `FOR UPDATE`, serializing final candidate commit with
tenant enable/disable commits. SQLite evidence covers transaction-bound resolution
and rollback only; it does not claim PostgreSQL contention evidence. Active-manifest,
artifact-security, maintenance, and node-readiness changes are not yet serialized by
this cursor.

The loop remains default-off behind
`RUSTOK_NOTIFICATIONS_CANDIDATE_WORKER_ENABLED`, requires ready recipient-policy
ports and `ModuleRegistry`, and never creates channel delivery attempts.

### Inbox open-time authorization

`NotificationInboxOpenService` loads one exact notification/tenant/recipient row.
Missing, cross-tenant, and cross-recipient rows return `Unavailable` before policy or
source calls. For an owned row, recipient privacy runs before source target
authorization. The service returns only a fresh route or `Unavailable`; it does not
expose the stored row, mutate inbox state, or enqueue delivery attempts.

The storefront port bounds database and owner reads by the shorter of the
request deadline and five seconds. Expiration while opening returns the
retryable `notifications.storefront.open_deadline` error, not a denied target.
The mention email consent read returns
`notifications.storefront.consent_deadline` on expiration, not absent consent.

### Bounded authorized inbox listing

`NotificationInboxListService` scans one exact tenant/recipient page in
`created_at DESC, id DESC` order. Requests default to 20 rows, are capped at 64, and
may apply one exact state filter. The versioned `i1` cursor preserves nanoseconds and
the UUID tie-breaker.

Every raw row passes through `NotificationInboxOpenService`. The read model exposes
typed source/template data, actor, priority, state, and inbox timestamps, but no
dedicated route or structural target fields. Continuation derives from the last visible
item and requires an authorized lookahead. Hidden-only rows expose no cursor. Retryable owner failures
abort without a partial result. Listing mutates no state or delivery attempt.

### Exact and bounded inbox state commands

`NotificationInboxStateService` owns exact `mark_seen`, `mark_read`, `mark_unread`,
and `archive` transitions. The forward order is
`unread → seen → read → archived`; mark-unread reopens only seen/read, while archived
remains terminal. Idempotent or protected commands return `changed=false` without
rewriting timestamps.

`NotificationInboxMarkAllReadService`,
`NotificationInboxMarkAllUnreadService`, and
`NotificationInboxMarkAllArchiveService` select bounded exact-recipient pages and
delegate every row to the exact state owner. `NotificationInboxSelectedStateService`
applies one of the four commands to at most 64 explicit IDs in input order. Missing,
foreign, already-satisfied, and protected selected rows are all reported only as
`not_changed`, reducing existence-oracle detail.

`NotificationInboxGroupStateService` applies one bounded `mark_read`, `mark_unread`,
or `archive` action to one exact tenant/recipient/group. It validates the same opaque
191-byte group-key boundary as exact-group listing, selects only action-eligible rows
in `created_at DESC, id DESC` order, reuses the shared 20/64 bounds and `i1` cursor,
and delegates every selected identity to `NotificationInboxStateService`. Its page
returns only `scanned`, `changed`, `next_cursor`, and `has_more`.

Internal raw state commands call no privacy/source/target/delivery owner. The
storefront group-state command uses live-authorized eligible-row selection before
mutation; hidden rows cannot affect counters or continuation. The storefront deadline
bounds the operation. Neither path creates a delivery attempt. Earlier per-row transitions remain durable and idempotent if a
later operation fails.

### Exact unread count

`NotificationInboxUnreadCountService` counts stored `unread` rows for one exact
non-nil tenant and recipient. Tenant, recipient, and state filters precede
aggregation, and the query reuses `idx_notifications_inbox`. Missing or foreign
scopes return zero. The count reflects stored state and converges after
reconciliation archives unavailable rows. This raw count is internal only. Both native and
GraphQL storefront unread badges use the same live-authorized scan via the storefront port;
all raw batches must complete within the request deadline or no count is returned.

### Bounded inbox reconciliation

`NotificationInboxReconcileService` scans one bounded non-archived exact-recipient
page using the shared 20/64 bounds and `i1` cursor. Every row reuses open-time
privacy/source authorization. Allowed rows stay unchanged; `Unavailable` rows are
archived through the exact state owner. Foreign calls run after raw selection and
outside a notification transaction. Retryable failures stop the page, while earlier
archives remain durable and retry-safe.

### Durable group keys and exact-group listing

`m20260726_000015_populate_notification_group_keys` makes group identity durable at
the persistence boundary. `NotificationInboxGroupListService` reads one exact
tenant/recipient/group with an optional state filter, shared page bounds, the `i1`
cursor, and current open-time authorization. Suppressed rows do not consume visible page capacity or determine continuation. The read changes no state or delivery attempt.

### Bounded group summaries

`NotificationInboxGroupSummaryService` returns groups with at least one authorized
non-archived row, ordered by latest visible `created_at DESC, id DESC`. Requests
default to 20 visible groups and are capped at 64. Each result contains the opaque group
key, authorized non-archived `item_count`, authorized `unread_count`, and the
typed latest visible inbox item without a route.

Each member passes current recipient privacy before source authorization. Raw
candidate positions are internal upper bounds; public cursor and lookahead use
visible groups only. A hidden newest member does not hide older visible members.
Dependency failures or the storefront deadline abort without a partial result.
The read mutates no inbox state or delivery attempt.

### Bounded group state commands

`NotificationInboxGroupStateService` completes the owner-side grouped command set.
`mark_read` selects unread/seen rows, `mark_unread` selects seen/read rows, and
`archive` selects all non-archived rows for one exact group. Direct unread-to-read,
seen-history preservation, mark-unread timestamp clearing, and terminal archive are
inherited from the exact state owner. Missing, foreign, and already-satisfied groups
return an empty page without notification identity.

SQLite source evidence is `tests/inbox_group_state_sqlite.rs`; the static contract is
`scripts/verify/verify-forum-notification-inbox-group-state.mjs`.

### Cross-module reconciliation inspection port

`NotificationInboxReconciliationInspectPort` is the neutral read boundary for another owner that
needs bounded current-policy notification reconciliation evidence. Notifications implements the
port over `NotificationInboxReconcileService::inspect_page`; it does not expose inbox persistence
or source-private tables.

The request carries tenant identity only through `PortContext`, plus one exact recipient UUID and
the existing bounded `i1` cursor/limit contract. Read admission requires normal `PortContext`
deadline semantics. The response exposes only scanned/unavailable counts and continuation metadata.

`NotificationsModule::register_runtime_extensions` publishes a deferred
`NotificationInboxReconciliationInspectPortFactory`. The factory is materialized with the
immutable host runtime context after source and recipient-policy capabilities are composed. Missing
owner capabilities fail closed; consumers do not construct the owner service directly.

### Authenticated storefront ports, transports, and UI

`NotificationInboxStorefrontPort` derives owner scope from a human-user `PortContext` and
exposes unread count, bounded group summaries/items, fresh open authorization, and bounded
group-state commands. Read calls require a deadline; write calls require deadline and
idempotency admission. Tenant and recipient identity never appear in storefront request DTOs.

Native Leptos server functions are selected for SSR/hydrate. The feature-gated GraphQL query
root is selected for CSR/headless unread count, grouped reads, and fresh open authorization.
The GraphQL runtime receives the host database, materialized source registry, and current
recipient-policy runtime, then exposes only the shared owner port. No path falls back to the
other. GraphQL group-state mutations now delegate to the same owner port and require
explicit idempotency plus deadline admission.

The grouped Notifications view uses owner-backed SSR bootstrap, bounded pages, exact-group
expansion, stale-response guards, authoritative post-command refresh, and allowed-only route
navigation. It automatically reloads its bootstrap when the reactive auth token or tenant
changes and uses the same resolved transport context for exact unread count plus the first
bounded summary page. A manifest-driven generic header action exposes the localized route and
exact unread badge without a host import of the Notifications UI. Optional failures degrade by
omitting the action rather than breaking the storefront shell.

The server starts workers in intake → fanout → candidate order. Invalid or unreadable
flags remain disabled.

## Forum sources

Forum supports `forum.topic.created` and `forum.mention.user_added`. Its provider
accepts legacy journal UUID/sequence references and semantic source identities from
committed envelopes. With exact recipient context, active initially non-public topic-created
events materialize identifier-only descriptors and still reauthorize every bounded subscription
candidate. Mention handling verifies immutable relation and current target visibility. Pending
replies are retryable; closed, hidden, deleted, self-mentioned, or restricted sources fail closed.
Moderator audience expansion remains deferred.

## Pending capabilities

The storefront owner port reads and changes explicit Forum mention email
consent. The tenant/user row starts absent and defaults to off at revision zero.
An enable operation records a database timestamp. Revocation clears that
timestamp while retaining and advancing the revision. Mutations require the
exact revision observed by the caller. The foreign key couples tenant and user,
and the enrollment is separate from channel wildcard preferences. The browser
controls and sending worker remain open in the
[first external delivery plan](implementation-plan.md#first-external-delivery-channel).

The explicit dispatch owner binds an admitted attempt to the enrollment revision
in its delivery row. A retry requires a known safe nonacceptance, due timestamp,
remaining budget, and the same enrollment generation; current target, recipient
policy and verified mailbox are rechecked. Revoked or changed eligibility cancels
a safe retry without contacting SMTP. Five attempts use 30/60/120/240-second
backoff, one stable delivery ID and distinct per-attempt fences. A lost response
or expired admitted lease remains reconciliation-required. Historical attempts
lack a proven enrollment revision and cannot be automatically retried. Production
worker composition and fresh PostgreSQL evidence are open. The owner exposes host-authority-gated terminal reconciliation: inspect the exact uncertain attempt, then atomically record externally confirmed acceptance or nonacceptance with actor, evidence UUID, attempt count, decision and resolution timestamp. It cannot requeue or send, and does not accept a tenant role as host authority. The production operator transport and independent evidence acquisition remain open.

- serialize active-manifest, artifact-security, maintenance, and node-readiness
  policy changes with final candidate commits;
- PostgreSQL cursor/lease contention evidence and operational health/lag metrics;
- bounded moderator directory expansion;
- tenant-wide scheduled reconciliation and payload redaction;
- channel delivery enqueue and transports with delivery-time authorization;
- retention, quarantine replay/purge, and administrative repair.

## Maintainer verification

```bash
cargo fmt --all -- --check
RUSTFLAGS="-Dwarnings" cargo check -p rustok-modules --all-targets
RUSTFLAGS="-Dwarnings" cargo check -p rustok-notifications-ports -p rustok-notifications-embedded --all-targets --all-features
RUSTFLAGS="-Dwarnings" cargo check -p rustok-notifications --all-targets
cargo test -p rustok-modules --test policy_commit_guard_sqlite -- --nocapture
cargo test -p rustok-notifications --test persistence_sqlite -- --nocapture
cargo test -p rustok-notifications --test fanout_sqlite -- --nocapture
cargo test -p rustok-notifications --test fanout_sparse_page_sqlite -- --nocapture
cargo test -p rustok-notifications --test candidate_sqlite -- --nocapture
cargo test -p rustok-notifications --test candidate_worker_sqlite -- --nocapture
cargo test -p rustok-notifications --test inbox_open_authorization_sqlite -- --nocapture
cargo test -p rustok-notifications --test inbox_listing_sqlite -- --nocapture
cargo test -p rustok-notifications --test inbox_state_sqlite -- --nocapture
cargo test -p rustok-notifications --test inbox_count_sqlite -- --nocapture
cargo test -p rustok-notifications --test inbox_mark_all_read_sqlite -- --nocapture
cargo test -p rustok-notifications --test inbox_mark_all_unread_sqlite -- --nocapture
cargo test -p rustok-notifications --test inbox_mark_all_archive_sqlite -- --nocapture
cargo test -p rustok-notifications --test inbox_selected_state_sqlite -- --nocapture
cargo test -p rustok-notifications --test inbox_reconcile_sqlite -- --nocapture
cargo test -p rustok-notifications --test group_key_population_sqlite -- --nocapture
cargo test -p rustok-notifications --test inbox_group_listing_sqlite -- --nocapture
cargo test -p rustok-notifications --test inbox_group_summary_sqlite -- --nocapture
cargo test -p rustok-notifications --test inbox_group_state_sqlite -- --nocapture
cargo test -p rustok-notifications --test outbox_intake_sqlite -- --nocapture
cargo test -p rustok-notifications --test fanout_worker_sqlite -- --nocapture
cargo test -p rustok-notifications --test fanout_policy_deferral_sqlite -- --nocapture
cargo test -p rustok-forum --test notification_source_sqlite -- --nocapture
node scripts/verify/verify-notifications-source-fanout.mjs
node scripts/verify/verify-notifications-candidate-policy.mjs
node scripts/verify/verify-notifications-recipient-policy-runtime.mjs
node scripts/verify/verify-notifications-candidate-worker.mjs
node scripts/verify/verify-notifications-outbox-intake.mjs
node scripts/verify/verify-notifications-fanout-worker.mjs
node scripts/verify/verify-forum-notification-inbox-open-authorization.mjs
node scripts/verify/verify-forum-notification-inbox-open-privacy.mjs
node scripts/verify/verify-forum-notification-inbox-listing.mjs
node scripts/verify/verify-forum-notification-inbox-state-mutations.mjs
node scripts/verify/verify-forum-notification-inbox-reconciliation.mjs
node scripts/verify/verify-forum-notification-inbox-mark-unread.mjs
node scripts/verify/verify-forum-notification-inbox-unread-count.mjs
node scripts/verify/verify-forum-notification-inbox-mark-all-read.mjs
node scripts/verify/verify-forum-notification-inbox-mark-all-unread.mjs
node scripts/verify/verify-forum-notification-inbox-mark-all-archive.mjs
node scripts/verify/verify-forum-notification-inbox-selected-state.mjs
node scripts/verify/verify-forum-notification-group-key-population.mjs
node scripts/verify/verify-forum-notification-inbox-group-listing.mjs
node scripts/verify/verify-forum-notification-inbox-group-summaries.mjs
node scripts/verify/verify-forum-notification-inbox-group-state.mjs
node scripts/verify/verify-forum-notification-inbox-storefront-port.mjs
node scripts/verify/verify-forum-notification-inbox-native-storefront-adapter.mjs
node scripts/verify/verify-forum-notification-inbox-grouped-storefront-ui.mjs
node scripts/verify/verify-forum-notification-navigation-badge.mjs
node scripts/verify/verify-forum-notification-inbox-grouped-graphql.mjs
node scripts/verify/verify-forum-notification-inbox-open-graphql.mjs
node scripts/verify/verify-forum-notification-inbox-group-state-graphql.mjs
node scripts/verify/verify-forum-notification-inbox-auth-reactive-bootstrap.mjs
node scripts/verify/verify-forum-notification-topic-descriptor-materialization.mjs
node scripts/verify/verify-forum-notification-plan-sync.mjs
cargo xtask module validate notifications
```

These commands were not run while publishing
`NOTIFY-03D/03E/03F/03G/03H/03I` or
`FORUM-20R/20S/20T/20U/20V/20W/20X/20Y/20Z/20AA/20AB/20AC/20AD/20AE/20AF/20AG/20AH/20AI/20AJ/20AK/20AL/20AM/20AN/20AO/20AP`.

## Related documents

- [Module README](../README.md)
- [Implementation gates](implementation-plan.md)
- [Outbox intake contract](../contracts/notifications-outbox-intake.json)
- [Fanout worker contract](../contracts/notifications-fanout-worker.json)
- [Candidate worker contract](../contracts/notifications-candidate-worker.json)
- Canonical roadmap: `crates/modules/rustok-forum/docs/implementation-plan.md`
- [forum-20am-plan-sync.md](./forum-20am-plan-sync.md) — synchronized owner note; runtime execution remains maintainer-owned.

## Forum owner notes

- [forum-20ab-selected-state.md](./forum-20ab-selected-state.md) — source-ready owner note; runtime execution remains maintainer-owned.
- [forum-20ac-group-listing.md](./forum-20ac-group-listing.md) — source-ready owner note; runtime execution remains maintainer-owned.
- [forum-20ad-group-key-population.md](./forum-20ad-group-key-population.md) — source-ready owner note; runtime execution remains maintainer-owned.
- [forum-20ae-group-summaries.md](./forum-20ae-group-summaries.md) — source-ready owner note; runtime execution remains maintainer-owned.
- [forum-20af-group-state.md](./forum-20af-group-state.md) — source-ready owner note; runtime execution remains maintainer-owned.
- [forum-20ag-storefront-port.md](./forum-20ag-storefront-port.md) — source-ready owner note; runtime execution remains maintainer-owned.
- [forum-20ah-native-storefront-adapter.md](./forum-20ah-native-storefront-adapter.md) — source-ready owner note; runtime execution remains maintainer-owned.
- [forum-20ai-grouped-storefront-ui.md](./forum-20ai-grouped-storefront-ui.md) — source-ready owner note; runtime execution remains maintainer-owned.
- [forum-20aj-navigation-badge.md](./forum-20aj-navigation-badge.md) — source-ready owner note; runtime execution remains maintainer-owned.
- [forum-20ak-grouped-graphql.md](./forum-20ak-grouped-graphql.md) — source-ready owner note; runtime execution remains maintainer-owned.
- [forum-20al-open-graphql.md](./forum-20al-open-graphql.md) — source-ready owner note; runtime execution remains maintainer-owned.
- [forum-20am-plan-sync.md](./forum-20am-plan-sync.md) — source-ready owner note; runtime execution remains maintainer-owned.
- [forum-20an-group-state-graphql.md](./forum-20an-group-state-graphql.md) — source-ready owner note; runtime execution remains maintainer-owned.

## Transaction-bound consumer effect admission (source only)

Notifications intake serializes terminal acceptance and rejection on the
canonical source row before reading either owner outcome. PostgreSQL uses
READ COMMITTED and FOR UPDATE NOWAIT; SQLite reserves its writer before
reading. Decode uses the locked source snapshot. Acceptance writes run in
a savepoint, rolled back before a permanent rejection is persisted; retryable
errors abort the whole transaction. An existing terminal outcome is replayed
without another owner write. A legacy contradictory accepted/rejected pair
fails closed and requires reviewed reconciliation. The terminal owner
outcome, source inbox and generic retention ACK commit together. No broker
or external I/O is allowed in this transaction.

OutboxConsumer::reserve_effect_in_transaction exposes the existing exact
consumer/event receipt insertion result as a transaction-local admission:
true means a new receipt, false means an exact prior committed receipt
(or one inserted earlier in the same transaction). Perform the SQL owner
effect only on true and commit receipt and effect together; roll back on
any error. It is not a reservation that can be committed separately and
does not cover external effects, broker replay after event retention, or
unregistered consumers. Existing late ACK/backfill semantics remain intact.
This does not automatically make arbitrary module handlers idempotent.
SQLite and PostgreSQL regression sources are authored, not executed.

Direct intake also checks the decoder's explicit claimed event types and
requires a decoded source event type to equal the locked canonical event type.
A mismatched decoder result is a conflict, never a terminal ACK or rejection.
