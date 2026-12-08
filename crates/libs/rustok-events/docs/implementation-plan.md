# Implementation plan for `rustok-events`

## Source of truth

This file is the live plan for shared event contracts and guarantees remote consumers
may rely on. Transport execution remains owned by Outbox, Iggy, the server runtime,
or the consuming owner module.

Last reconciled with `main`: 2026-07-28.

## Current state

`rustok-events` is the canonical source of `DomainEvent`, `EventEnvelope`, sealed typed
families, schema metadata, semantic validation, and versioning policy.
`rustok-core::events` is a compatibility re-export only.

### Locale length validation (2026-11-05)

The Blog reference PostgreSQL scenario reproduced a valid owner locale being
rejected at event publication by a former 10-character limit. Root localized
events and Forms submission events now share `rustok_api::locale::MAX_LOCALE_TAG_LEN`
instead of separate 10/16/32 literals. Nonempty checks and event-specific rules
remain in place. Grammar and canonicalization remain publishing-owner policy
unless an event already validates canonical locale identity explicitly.

`types::tests::localized_events_share_the_platform_locale_length_bound` covers
the formerly narrower Content, Profiles, Blog, Forum, conversion, route and
Forms events with a real long locale, the 32-character boundary, an oversized
value and empty input. Wire fields, registry metadata and schema versions are
unchanged. The scoped library suite and the Blog long-locale PostgreSQL
scenario passed as recorded below. This does not admit
unrelated pending event digests or certify transport delivery.

Local `cargo test -p rustok-events --locked --offline --lib` passed all 83
library tests on 2026-11-05, including the new length-bound scenario. Scoped
Clippy for Blog and Events also passed with warnings denied. Blog's configured
long-locale PostgreSQL and rollback execution passed and is recorded in its
[reference plan](../../../modules/rustok-blog/docs/implementation-plan.md#verification-record).

The committed `contracts/event-contract-digests.json` gates the root registry and
root/typed wire schemas. Digest generation is deterministic and never occurs as an
implicit build/test side effect. The current release train intentionally allows only
version-1 schemas until remote-consumer migration ownership is retained.

Root and typed envelopes validate at publication, outbox, relay, and JSON/MessagePack
decode boundaries. `EventRuntime` is published before dispatcher startup and owns the
shared Iggy transport used by outbound relay and approved inbound consumers.
The root envelope uses the nil tenant UUID only for the explicit allow-list of
platform-capable module events; every other root and typed contract envelope
rejects the sentinel before persistence or relay.

The dynamic artifact lifecycle publishes `module.artifact.activated` with the
new installation identity, optional direct-predecessor identity, and positive
owner revision. Actor, reason, idempotency fingerprint, and the operation
receipt remain in the lifecycle owner rather than the shared event payload.
Transition convergence publishes `module.transition.finalized` with the owner
revision and released-hold count. Security preemption that cannot safely reuse
an obsolete capability grant publishes `module.transition.failed_closed`;
this event never claims that serving traffic returned to a predecessor.

The typed-family implementation includes sealed
`social_graph.relation.state_changed` v1. Its payload contains relation id,
source/target user ids, canonical relation kind, active state, and revision only.
Tenant and actor remain envelope metadata. The Social Graph owner publishes the fact
transactionally and provides bounded service/system-only replay over authoritative
relation state.

The typed-family implementation also includes
`TranslationWorkflowEvent` v1 for job creation/cancellation/completion,
assignment, explicit blocked-item retry, proposal, apply, and recovery
lifecycle evidence. Translation publishes these contracts transactionally with
its workflow state. Payloads exclude source/target copy, proposal values,
operator reasons, claims, roles, and owner receipt data.

Contract tests cover public event-contract use cases.

## Delivered Social Graph → Index consumer contract

- Index is the first approved consumer of the sealed relation family.
- Active relations map to generic non-localized upserts, inactive relations to
  tombstones, relation id to entity identity, and revision to monotonic
  `source_version`.
- `SocialGraphIndexProjector` persists or exactly recognizes the tenant schema through
  Index-owned `PostgresSchemaRegistrationStore` before `PostgresMutationStore` apply.
- `Applied`, `Duplicate`, and `StaleIgnored` are durable terminal outcomes.
- Persistent group `rustok-social-graph-index` consumes the shared `domain` topic;
  unrelated sealed families are acknowledged without projection.
- Staged receive/project/ack retains one outstanding delivery across bounded retries.
- Runtime execution is default-off and requires explicit enablement, a worker host,
  and effective `outbox_iggy` delivery.
- Relay and consumer reuse the exact `Arc<IggyTransport>` created by `EventRuntime`.
- Shared `StopHandle` controls graceful shutdown and the worker handle participates in
  readiness only while explicitly enabled.
- Projection, DLQ publication, and source acknowledgement use bounded retry.
- Migration `m20260727_000004_create_index_dlq_receipts` binds a poison decision to
  tenant/consumer-group/event identity, exact source coordinates, exact broker bytes,
  stable error code, and projection attempts.
- Receipt states durably reserve and lease publication, then record `published` before
  source ack. The consumer checks them before projection.
- A `published`/`acknowledged` redelivery skips Index projection and DLQ publication and
  enters acknowledgement-only recovery. An unfinished receipt remains retryable DLQ
  work and cannot cross back into mutation apply.
- A versioned length-framed SHA-256 construction derives one RFC 9562 UUIDv8 from the
  immutable receipt identity and exact payload. Retry count, time, publisher identity,
  and random state are excluded.
- `publish_consumed_to_dlq` attaches that UUID separately from the source event ID,
  publishes exact bytes, and returns success only after the durable `published`
  transition. The worker records fresh and previously published outcomes separately.
- `IggyTransport` lazily opens an SDK publisher connection to the same configured
  endpoint and existing `dlq` topic, then maps the UUIDv8 to Iggy's `u128` message
  header. It creates no second transport or broker process.
- Ack failure after successful publication is replay-safe without DLQ republish.
  Receipt acknowledgement is best-effort bookkeeping after the source broker commit.
- Broker success followed by process/DB failure before the `published` transition is
  still an explicit confirmation ambiguity. Republication carries the same header ID,
  but physical suppression occurs only while deployment-owned Iggy deduplication is
  enabled and its per-partition cache/expiry contains that ID.
- A deterministic ID and bounded optional deduplication do not create an event-contract
  exactly-once guarantee. The durable owner receipt remains authoritative.
- Successfully decoded deliveries retain exact raw bytes. Undecodable bytes remain
  unacknowledged pending a connector-level poison-message contract.
- Missing/stopped/invalid enabled worker state reaches `runtime_guardrails`,
  `/health/ready`, and aggregate guardrail metrics. Disabled execution is healthy.
- Shared bounded Prometheus delivery metrics cover received/terminal outcomes,
  projection/DLQ/ack retries, stage/error failures, DLQ publish classifications,
  receive-to-ack duration, worker lifecycle, in-flight state/timestamp, and last
  success.
- A read-only Iggy observer connects to the already-running configured endpoint and
  reads every `domain` partition plus the persistent group checkpoint. It does not
  consume events, store offsets, publish, acknowledge, or manage a broker process.
- Position metrics expose snapshot timestamp, partition count, completeness, and exact
  total/max broker offset lag only when every partition has a coherent result. Empty
  partitions contribute zero; missing/inconsistent checkpoints make the snapshot
  incomplete and clear lag gauges.
- Metric labels are bounded and exclude tenants, event/relation identifiers, partition,
  offset, payloads, broker IDs, ack tokens, credentials, and raw error messages.
- Observer failures are retried independently and do not stop projection or enter the
  projection worker readiness contract.
- Bounded Social Graph replay uses the same schema/inbox/source-version path for repair.
- Profiles privacy remains on synchronous authoritative Social Graph ports and must not
  authorize from Index, DLQ receipts, broker IDs, deduplication state, or lag.

## FFA/FBA boundary

- FFA status: `in_progress`
- FBA status: `in_progress`
- Structural shape: `core -> transport -> ui/leptos`, with a sibling module-owned Next
  package.
- `rustok-events-module` remains the cycle-free runtime/manifest adapter and owns its
  admin delivery-profile surface.
- The host composes routes and delivery control; it does not own event schemas or
  module UI.

## Completed source results

- [x] Keep one canonical event/envelope/schema definition in `rustok-events`.
- [x] Validate root and typed payloads at publication, relay, and decode boundaries.
- [x] Keep registry, wire schemas, and committed digest artifact synchronized.
- [x] Restrict the root nil-tenant platform sentinel to an explicit module-event
  allow-list; all other root and typed envelopes reject it. The release artifact
  was reverified by `canonical_contracts` (14 passing tests) on 2026-08-06.
- [x] Own and guard outbound relay lifecycle.
- [x] Add sealed `social_graph.relation.state_changed` v1 and transactional publication.
- [x] Add bounded authoritative Social Graph replay.
- [x] Add generic Index conversion and Index-owned tenant schema registration.
- [x] Add persistent result-first Index consumption with duplicate/stale recognition.
- [x] Add default-off host startup, strict delivery gating, one shared Iggy transport,
  shutdown, bounded projection/DLQ/ack retry, durable exact-byte DLQ receipts,
  deterministic UUIDv8 broker headers, and acknowledgement-only recovery.
- [x] Add enabled-worker readiness and aggregate guardrail metrics.
- [x] Add bounded dedicated remote-consumer delivery telemetry.
- [x] Add read-only every-partition committed/high-watermark observation and
  completeness-gated total/max lag.
- [x] Add source guards for ordering, transport ownership, readiness, telemetry labels,
  broker-backed lag origin, incomplete-snapshot clearing, durable DLQ identity/state,
  deterministic header construction, explicit Iggy `u128` publication, and
  foreign-table isolation.

## Open results

1. **Keep reviewed event-contract digests synchronized.** Regenerate only through the
   deterministic example when a reviewed contract shape changes.
2. **Keep event types, registry, release artifacts, and consumer imports synchronized.**
   New families require direct `rustok-events` imports, semantic coverage, and owner
   recovery guidance.
3. **Prove remote cursor, receipt, header, and position recovery.** Execute real-Iggy
   restart, redelivery, ack failure, DLQ failure, publisher reconnect, connector loss,
   observer reconnect, shutdown, TLS/auth, rebalance, concurrent snapshot movement,
   and multi-replica ownership.
4. **Exercise the remaining DLQ confirmation ambiguity.** Fail after broker publication
   but before the durable `published` mark with deduplication disabled, enabled,
   capacity-evicted, and expired. Verify the configured window covers the maximum
   lease/restart/recovery horizon before relying on suppression.
5. **Choose the production confirmation mechanism.** Enforce and monitor an adequate
   Iggy deduplication contract, or adopt a broker transaction/DB-owned DLQ outbox relay
   before claiming stronger physical duplicate guarantees.
6. **Prove Index repair and concurrency.** Execute PostgreSQL concurrent schema
   registration/mutation/DLQ receipt claims, create drift, and repair through bounded
   owner replay/rescan while privacy remains on owner ports.
7. **Define undecodable poison handling.** Add a connector shape that preserves exact
   raw bytes and source coordinates before envelope construction without moving owner
   policy into the transport.
8. **Synchronize recovery guidance.** Outbox, replay, reindex, lag, dedup configuration,
   receipt retention, and DLQ runbooks must name exact schemas and avoid
   transport-owned payload copies.
9. **Separate the Outbox and Iggy profiles.** Track the
   [accepted delivery boundary](../../../../DECISIONS/2026-12-03-separate-outbox-and-iggy-profiles.md).
   The standalone journal transport and module consumer run without
   Outbox, using PostgreSQL publication identity and completion evidence.
   Move the remaining owner-transaction entrypoints, including static
   write-once calls, behind the selected Events writer. Replace remaining domain
   reads of Outbox state with owner data. Replace unconditional module
   dependencies on Outbox with the requirements of the selected profile. The
   publisher and consumer support a host stop signal, checkpointing admitted
   work and closing their cursors. Host startup now checks Iggy consumer
   admission independently of Outbox relay startup. The standalone publisher
   and topic consumers have independent retry, readiness and shutdown handles.
   The server composes them with the `iggy` deployment profile, which checks
   the legacy drain, the checkpoint and an empty stream on first activation.
   Events registration no longer requires a specific transport module. Server
   GraphQL module and artifact lifecycle commands and both artifact security
   transports now pass the selected writer to the owner transaction. Saving
   `iggy` checks the writer-side slot and initialized checkpoint.
   Both settings clients expose Outbox and Iggy for controlled cutover.
   Iggy saving requires the initialized journal and a ready connector.
   The reverse transition fences pending owner transactions and records the
   WAL boundary. Host admission checks required and registered groups on every
   journal topic, retained partition history and durable host receipts, then
   commits retirement evidence with the desired Outbox profile. Independent
   publishers follow the committed retirement on restart. The operator must
   declare separately hosted required groups before returning to Outbox.
   The server regression passed with PostgreSQL 16.13 and bundled and external
   Iggy 0.10.0. It refused a missing required group, rolled back retirement
   when the profile write failed or was suppressed, and accepted a retry on
   the same boundary. On restart, Outbox delivered a new event once without
   replaying the event completed by Iggy.
   A PostgreSQL 16.13 process test on the working tree based on `27125fe8f2`
   covered a cold Outbox start with Iggy stopped, legacy delivery with both
   required consumer receipts, and activation of standalone external Iggy
   through GraphQL. A login committed by an API replica while the WAL
   publisher was stopped completed once after restart with zero new Outbox
   rows. A second run closed admission while another accepted login still
   awaited WAL publication and restarted both Iggy processes. The pending
   drain reached confirmation and the accepted login completed once. The
   operator saved Outbox through GraphQL. After restarting the server
   processes, Outbox delivered a new login and the Iggy completion count
   stayed unchanged.
   The Next.js and Leptos browser runs each showed the reverse-cutover
   instruction while Iggy was active, rejected an early Outbox save, and
   saved Outbox after both Iggy processes restarted and drain completed.
   Each run restarted in Outbox and delivered a new login. Both browser
   clients also checked the Iggy journal guard, saved and reloaded external
   broker settings and preserved them while selecting the bundled broker.
   The Leptos browser used a fresh CSR build. The scoped admin packages
   passed 16 Leptos and 17 Next.js tests, and the Next.js type check passed.
   The host uses `rustok-events-journal`. Product Index, Forum Search,
   Social Graph Index and the standalone build dispatcher use their own
   groups when enabled. A complete drain needs each active owner's group
   and topic under the same admitted broker route.
   The journal verifies the replication connection against the writer database
   and the slot position during startup. A durable checkpoint covers slot
   continuity across publisher stops and is written before WAL feedback. The
   first publisher binds its admitted broker to the checkpoint before writers
   can accept new events. Transactional
   heartbeats advance WAL during idle periods. The Outbox preflight verifies
   that the old relay and consumer obligations can stop. After the preflight,
   [initialize the PostgreSQL checkpoint](../../../modules/rustok-iggy/docs/README.md#initialize-the-first-checkpoint)
   with the Iggy operator command while event writes are paused. Preserve old
   route evidence, verify cursor continuity, and activate the writer,
   publisher, and consumer together. Verify both profiles through normal
   application entrypoints.

   The shared transactional publisher now lives in `rustok-core::events`,
   and Order publishes through it without a production crate dependency on
   Outbox. Order dashboard statistics read the saved orders directly.
   The host selects the delivery runtime before providers capture the writer.
   Standalone Flex, the Flex field-definition registry, and static module
   settings mutations use the selected writer.
   The mounted Taxonomy translation provider uses the host-selected publisher.
   Reactions commands and repair write owner state and receipts directly.
   Reactions depends on Events for inbound subject deletion.
   RBAC artifact permission assignments use its
   publisher port and the module has no required Outbox dependency.
   The host composes Tenant locale-policy writes with the selected publisher.
   Tenant creation uses the same transactional contract, with explicit Outbox
   composition during initial installer bootstrap.
   Inventory stock, reservations and source history use the host-selected publisher,
   including Product bootstrap/quantity/deletion and Commerce shipment/return adapters.
   Source history retains its baseline and change UUIDs for write-once publication.
   The Inventory SQLite tests exercised real Outbox storage and a separate transactional
   transport in a database without Outbox tables. The latter refused a root stock event after
   writing the source revision event and verified rollback of both stock and source history.
   Real Iggy delivery of those Inventory writes remains a deployment verification.
   Stock-location translation still uses shared SQL operation receipts.
   Blog uses the selected publisher for tags, conversion between posts and
   topics, Taxonomy translation, and listener follow-up events. Its runtime
   module depends on Events. The post creation receipt still uses the shared
   SQL owner-operation storage.
   Marketplace Seller command receipts and Translation apply use the
   host-selected publisher. The native admin and GraphQL adapters share the
   composed seller ports and tenant enablement gate. Translation retains the
   shared SQL operation receipts. The storage owner provides an initializer for
   the receipts, database clock and retention guards without `sys_events`.
   The standalone Iggy fixture uses it. A dedicated PostgreSQL 16.13
   regression initialized the receipt schema twice, replayed the saved
   result, and pruned only the aged terminal receipt. The Iggy worker host
   schedules the same bounded receipt policy independently of the Outbox
   worker. The server fixture verified policy binding and graceful worker
   shutdown on PostgreSQL 16.13 with bundled and external Iggy 0.10.0.
   The production installer still needs a migration plan that selects this
   schema independently of Outbox.
   Messenger HTTP, WebSocket and GraphQL sends use the host-selected publisher.
   The module has no required Outbox dependency.
   Flex validates values in the owner operation. The field-definition cache
   reconciles against its database generation, while the event invalidates
   it promptly. Translation change cursors read Flex's owner journal.
   Verify deployment subscriptions before making any Flex event optional.
   Notifications accepts delivered root and sealed events through an owner
   intake that needs no Outbox source rows. The Iggy delivery decorator shares
   receipt identity with the current Outbox worker. Select the decorator with
   the standalone runtime after draining Outbox obligations.
   Messenger intake uses a stable source identity per message. Both intake
   paths reuse historical inboxes and receipts on an exact conversation and
   message revision match. Old terminal rejections remain available for
   quarantine review.
   The Notifications PostgreSQL maintenance migration repairs the tenant guard
   shared by notification and fan-out item writes. SQLite exercises both intake
   paths with historical and new source IDs. PostgreSQL verifies the same
   source transition without an Outbox table and checks the tenant guard on
   notification and fan-out writes.
   Product Index refresh records the exact causal event and actor in Product.
   The standalone Product daemon obtains the active writer from Events and
   drains historical Outbox causes while that route is active.
   Forum passes the selected publisher to moderation decisions, mention relations
   and Search invalidations. The PostgreSQL Search revision stores the root
   event ID and the typed event cites that ID as its cause. The PostgreSQL tests
   used a recording transport in a database without `sys_events` to verify the
   paired commit and rollback after the second event fails.
   Forum moderation uses Read Committed with owner locks and a reviewed-revision
   check to satisfy the Outbox clock guard. Real PostgreSQL Outbox moderation and
   concurrent revision fences passed.
   Forum reply publishers guard approval on the owner row inside their transaction.
   Forum's appended maintenance migration removes the historical Outbox trigger
   on PostgreSQL and SQLite, with rollback on installations that have Outbox.
   The composed installer always includes the platform migration that creates
   `sys_events`. It also replays the legacy Forum migration, whose PostgreSQL
   trigger DDL fails if that table is absent. On PostgreSQL 16.13, the compiled
   runner applied the 166-step prefix immediately preceding the legacy Forum
   migration. The historical step failed with `42P01` when `sys_events` could
   not be resolved. The isolated SQL candidate reproduced the owner trigger
   and function definitions on that prefix and installed all five owner
   guards with `sys_events` physically absent. With Outbox present, it
   installed the historical filter and passed the approved and unapproved
   reply cases in the isolated behavior fixture.
   Admission of a replacement and a profile-specific installer plan remain
   open under the [migration replacement contract](../../../../docs/guides/safe-database-migrations-and-squashing.md).
   The installer owner-schema phase can run before selecting the delivery
   schema. Its remaining-schema phase currently applies the full platform
   inventory. The PostgreSQL 16.13 installer schema test confirmed that the
   bootstrap has neither `sys_events` nor operation receipts and that completing
   the current inventory creates both tables and the Iggy checkpoint schema.
   A separate fresh PostgreSQL run of the compiled full inventory completed
   733 steps with zero tenants and zero Outbox rows. Three foreign keys from
   consumer receipts, dispatch attempts, and delivery checkpoints still
   referenced `sys_events`. The fresh Iggy plan needs to omit the whole Outbox
   delivery schema and retain the independent command receipt schema. Reuse
   `prepare_owner_operation_receipt_schema` to preserve receipt integrity,
   retention, and the shared clock fence when Outbox migrations are omitted.
   A disposable database restored the composed schema after excluding the
   sixteen Outbox delivery tables and the migration journal. It retained
   command receipts, their retention policy, and the guarded clock. On this
   schema an Iggy worker bound the initialized checkpoint before any tenants
   or users existed. The original executable then failed first SuperAdmin
   provisioning because Auth captured the bootstrap Outbox writer before
   Events selected Iggy. A separate run exported a database with an existing
   administrator and verified Iggy login publication, single completion, and
   API restart after restoring the schema without Outbox delivery objects.
   Application bootstrap now selects Events before provisioning the initial
   tenant and SuperAdmin. A combined Iggy host binds the route by starting
   the WAL publisher before provisioning. The module consumers start after
   handler composition. Tenant creation runs through
   the Tenant owner so the tenant, default locale, and event commit together.
   A fresh server build passed both the combined-host and split publisher/API
   process tests on the restored schema with external Iggy. In both tests an
   API attempted startup before binding and left the tenant and user tables
   empty. The committed WAL contained `tenant.created` and
   `user.account_registered` for the first tenant. Their event IDs matched
   the Iggy completions, and the tenant had one default locale. Repeating
   startup preserved both publications and a subsequent login delivered
   through Iggy. This schema was restored outside the installer.
   PostgreSQL also exposed a missing direct-deletion clock lock in the
   receipt-only initializer. The standalone path now uses the same `NOWAIT`
   fence as composed Outbox. Under an exclusive clock relation lock the SQL
   regression observed immediate rejection, then successful deletion on retry.
   The Iggy installation path must bind the configured journal
   before tenant and starter seeding. Without a checkpoint the shared publisher
   selects Outbox. An initialized checkpoint without a bound broker refuses
   writes. The release qualification still needs to exercise the approved
   empty-database path through both installer stages, tenant publication,
   and retry after journal binding.

   A local executable candidate applied 686 steps directly to empty
   PostgreSQL 16.13. It omitted 47 Outbox-related platform steps and used
   distinct candidate identities for the Forum guard and owner receipt setup.
   A fixture DDL trigger rejected creation of all sixteen delivery tables.
   The real installer owner-schema port ran twice. In a separate run, the
   signed test distribution was imported before remaining schema and its
   exact release and receipt survived a partial run, restart, and retry.
   The real installer seed port refused missing and unbound checkpoints.
   After journal binding, two seed attempts returned the same tenant ID and
   produced one `tenant.created` publication and one Iggy completion.
   The candidate matched the retained schema, privileges, enforcement, data,
   and sequences of the full-plan reference with Outbox delivery objects omitted.
   Both journals matched their own plans. The verifier checked eight fresh
   clock differences against the install windows, including Channel's six
   statement-level invalidations and RBAC's two migration advances.
   The stock status command and the stock installer owner-schema retry rejected
   the candidate-only identities. The admitted plan must therefore bind both
   installer schema phases and subsequent status and upgrade operations to the
   same history. Both PostgreSQL installer schema phases now use the migration
   runner's writer lock. The remaining phase requires the committed owner
   bootstrap and commits each step with its journal entry before continuing.
   The composed PostgreSQL 16.13 smoke injected an index conflict during the
   Builds migration. The failed step rolled back, preceding journal entries
   remained durable, and retry completed the full composition. Both phases
   refused to write while the CLI runner held the lock. The signed
   base-distribution import also passed through both phases on PostgreSQL 16.13.
   The next disposable candidate kept the original receipt creation and the
   Navigation, Pages, and Taxonomy dependencies on it. A separate step applied
   the shared receipt initializer. The resulting 687-step plan retained 685
   original declarations in their original order. Both real installer schema
   entrypoints used this plan in the candidate composition. A late journal
   insertion fault rolled back Iggy write-admission DDL and left two steps
   pending. The candidate CLI reported both, the installer completed them on
   retry, and candidate `status` and `up` then confirmed the exact journal.
   The stock CLI rejected that candidate history and preserved its journal.
   Relative to the 733-step reference, the candidate omitted sixteen delivery
   tables and their delivery-specific objects. All 4,389 retained schema dump
   declarations matched. Typed observations matched retained rows and sequence
   state, with eight bootstrap clocks validated against their install windows.
   A disposable reverse-provisioning replay used the 687 Iggy steps as the
   exact prerequisite prefix for 47 Outbox steps. A failed journal insert
   during the shared receipt fence rolled back that step and a new runner
   completed the phase on retry. The resulting 734-entry journal retained the
   Iggy history. Provisioning preserved the selected profile, WAL checkpoint,
   broker completions, receipt policy and recorded command response. The
   provisioned PostgreSQL schema matched all 4,565 declarations of the stock
   schema plus the fixture publication. The Outbox relay handled a new event
   once, and the preflights passed after delivery. Production still needs an
   admitted provisioning plan bound to the selected schema history.
   Local transport-level runs on the fresh Iggy schema used PostgreSQL 16.13
   and both bundled and external Iggy 0.10.0. The publisher restarted during
   the drain and replayed one event in each run. The existing completion
   prevented a repeat handler call, and the group acknowledged the new broker
   offset. After Outbox provisioning, retirement refused a missing group.
   Once the group existed, the fixture committed retirement with the profile
   update in the same transaction. The Outbox relay delivered only the new
   event and the existing owner command replayed its original response.
   The stock drain check could pass before the last provisioning step created
   the Outbox completion ledger. The settings service now rechecks both the
   drain and local-resume schema inside the retirement transaction and binds
   the relay's startup policy there. Isolated service runs with both broker
   modes rejected the missing ledger, rolled back retirement and the policy
   when the profile write was suppressed, then completed the return on retry.
   The full server runtime guard also passed with both broker modes on
   PostgreSQL 16.13. It refused an incomplete Outbox schema, rolled back
   retirement and the relay policy when a profile write failed, and delivered
   through Outbox after restart. The same build passed first Iggy delivery and
   Notifications without `sys_events` in both modes, and local Outbox delivery
   on SQLite and PostgreSQL. The Events and Iggy Connector admin suites passed
   16 Leptos tests, 17 Next.js tests and the Next.js type check.
   A later local browser run started the stock server on each freshly replayed
   candidate with automatic migrations disabled. It bound Iggy and provisioned
   the first tenant and SuperAdmin while `sys_events` was still absent. Next.js
   used external Iggy and a fresh Leptos CSR build used the bundled broker.
   Both clients rejected the Outbox save before provisioning and again after
   the WAL drain when the final completion-ledger migration was interrupted.
   After retry completed the 47 provisioning steps, both clients saved Outbox.
   On restart, the server delivered a new login through Outbox and retained
   the original Iggy completion count. A separate stock process run drained
   bootstrap events on their local Outbox route, settled a legacy `outbox_iggy`
   login with two acknowledgements, and activated Iggy through GraphQL. A login
   committed with its WAL publisher stopped then completed once after restart
   with zero extra Outbox rows.
   A scoped stock-installer regression on `9c65cccbc5` passed on PostgreSQL
   16.13. It exercised the owner phase, an interrupted remaining-schema step,
   and retry through the complete default composition. A local review also
   cross-checked the 48 displaced migration source files against that commit
   and verified their saved SQL trace digests. The candidate kept 685 original
   declarations in order. The reverse provisioning fixture kept its exact
   687-step prerequisite and applied 47 further steps.

### Outbox and Iggy cutover status

Local verification closed on 2026-12-08. The closing run reused the existing
installer candidate, runtime fixtures, and Leptos test executables. It passed
Outbox delivery on SQLite and PostgreSQL, the stock installer retry on its
default composition, the fresh Iggy candidate and its Outbox provisioning
retry, and live Iggy retirement with both broker modes. The Leptos and Next.js
admin suites passed 16 and 17 tests respectively.

- [x] Exercise the three delivery modes. Outbox passed on SQLite and
  PostgreSQL. Standalone Iggy passed on PostgreSQL 16.13 with the bundled and
  external brokers on schemas without `sys_events`.
- [x] Verify the local fresh Iggy bootstrap. The stock server initialized the
  first tenant and SuperAdmin on the replayed candidate schema with automatic
  migrations disabled.
- [x] Verify switching and restart recovery. The stock server settled the
  legacy `outbox_iggy` route before activating Iggy. Both admin clients
  completed the return to Outbox after interrupted provisioning resumed.
  Restart checks confirmed delivery through the selected route and preserved
  the prior Iggy completion evidence.
- [x] Reconcile the current publisher and consumer documentation with the
  [Events flow contract](../../../../docs/architecture/event-flow-contract.md).
  Owner receipt storage, legacy drain consumers, and Workflow signal
  publication remain documented at their owning boundaries.

The fresh Iggy draft was replayed on PostgreSQL 16.13 against `ae3887b909`.
It retained 709 declarations from the 757-step stock inventory in the same
order. The 711-step draft used both installer schema phases and the shared
owner receipt initializer. It preserved the Forum guards and completed after
an interrupted admission step. The draft's migration journal matched its
inventory and its schema contained the Iggy evidence and shared receipts
without `sys_events`. The stock CLI rejected the draft identities and left
their journal intact. On the same draft plan, bundled and external Iggy
delivered a Workflow signal committed while the WAL publisher was stopped.
Replaying the broker messages through a fresh group reused the original
Workflow execution in both modes.

The Forum consolidation pilot folds the old visibility-filter installation
and its later retirement into one step for a fresh Iggy schema. The step
installs the Forum table guards directly. The PostgreSQL fresh-install
verifier compared the 711-step and 710-step Iggy plans with separate empty
fixtures and exact migration journals. It found equivalent catalog and data
results, with eight bootstrap timestamps validated against their respective
install windows. Both Iggy broker modes delivered and replayed the Workflow
signals on the 710-step schema after the WAL publisher restarted. The replay
reused the original executions, and `sys_events` was absent. Both drafts
are local comparison inputs.

The schema-selection candidate retains the exact 757-step standard inventory.
It adds one first-step journal identity to the verified Iggy inventory. This
binds a fresh PostgreSQL installation during the owner phase, so the remaining
installer phase and migration CLI recover the selected plan from the target
database. The PostgreSQL run rejected an Iggy request against a standard
journal, resumed interrupted Iggy migrations through ordinary `migrate up`,
and completed with `sys_events` present only on the standard schema.
The candidate source is available through the opt-in `iggy-schema` build
feature for rehearsals. The default build continues to use the standard plan.

#### Before the first stable release

- [ ] Admit the Iggy migration replacement against the exact release commit
  under the [migration contract](../../../../docs/guides/safe-database-migrations-and-squashing.md#admit-and-seal).
  Refresh the candidate and replay evidence against that commit's complete
  migration inventory. Wire the production installer request to the approved
  schema selection, including server startup and the reverse Outbox provisioning
  path. Verify that installer phases and CLI status and upgrade commands
  share the journal-bound plan.
- [ ] Run the production installer from the admitted release image by digest
  against empty PostgreSQL with the Iggy profile selected. Confirm the
  migration journal matches the admitted plan and `sys_events` is absent.
  Emit a Workflow signal and confirm the receiving Workflow completes once.
  Record the release commit, image digest, migration plan and run result.

On 2026-12-08 GHCR issued a registry bearer token for the exact image read
scope, then returned HTTP 404 for its tag list. The authenticated organization
endpoint returned zero visible container packages. The maintainer confirmed
the image had never been published. The official `main` at `279ca4eb3e`
declared the first-release bootstrap state, and the repository returned zero
GitHub Releases and zero Git tag refs.

## Verification

- `cargo xtask module validate events`
- `cargo xtask module test events`
- `cargo test -p rustok-events --test social_graph_contracts -- --nocapture`
- `cargo run -p rustok-events --example event_contract_digests`
- `RUSTFLAGS="-Dwarnings" cargo check -p rustok-telemetry --all-targets`
- `cargo test -p rustok-telemetry`
- `RUSTFLAGS="-Dwarnings" cargo check -p rustok-index --all-targets`
- `cargo test -p rustok-index schema_registration --lib -- --nocapture`
- `RUSTFLAGS="-Dwarnings" cargo check -p rustok-iggy --all-targets`
- `RUSTFLAGS="-Dwarnings" cargo check -p rustok-social-graph --features index-consumer --all-targets`
- `cargo test -p rustok-social-graph --features index-consumer index_consumer::tests -- --nocapture`
- `cargo test -p rustok-social-graph --features index-consumer index_dlq_receipt::tests -- --nocapture`
- `cargo test -p rustok-social-graph --features index-consumer index_dlq_message_id::tests -- --nocapture`
- `RUSTFLAGS="-Dwarnings" cargo check -p rustok-server --features mod-social_graph --all-targets`
- `cargo test -p rustok-server social_graph_index_worker --lib -- --nocapture`
- `cargo test -p rustok-server runtime_guardrails --lib -- --nocapture`
- `node scripts/verify/verify-index-schema-registration.mjs`
- `node scripts/verify/verify-iggy-consumer-position.mjs`
- `node scripts/verify/verify-social-graph-relation-event-replay.mjs`
- `node scripts/verify/verify-social-graph-index-consumer.mjs`
- `node scripts/verify/verify-social-graph-index-runtime-consumer.mjs`
- `node scripts/verify/verify-social-graph-index-worker-lifecycle.mjs`
- `node scripts/verify/verify-social-graph-index-dlq-receipts.mjs`
- `node scripts/verify/verify-runtime-consumer-metrics.mjs`
- Real-broker deterministic-header/dedup disabled-enabled-expiry-capacity,
  multi-replica restart/recovery/position/receipt, and PostgreSQL evidence.

These commands and scenarios remain maintainer-run and were not executed manually in
this slice.

## Change rules

1. Keep canonical event payloads and schemas in this module.
2. Keep transport execution in its runtime owner; do not copy payload definitions.
3. Update digest artifacts only through intentional contract review.
4. Consumers persist or recognize tenant schema and owner result before ack.
5. Source consumers never write another owner's schema/projection tables directly.
6. Reuse the host-owned transport; additional SDK clients may connect only to its
   configured endpoint and must never create another bundled process.
7. Permitted DLQ publication and durable terminal receipt precede source ack;
   terminal-result ack failure is acknowledgement-only recovery.
8. A durable receipt is checked before projection and binds exact source coordinates and
   bytes. A deterministic broker ID must bind the same immutable identity and exclude
   attempt/time/random state.
9. Do not claim physical broker exactly-once from a receipt, message ID, or optional
   bounded deduplication cache without retained configuration/runtime evidence.
10. Enabled durable workers participate in readiness and bounded telemetry; disabled
    optional workers do not degrade the host.
11. Publish lag only from every-partition broker checkpoints/high-watermarks with an
    explicit completeness signal; never infer it from event age or one offset.
12. Position observation is read-only and cannot become event execution or owner policy.
13. Keep producer storage authoritative for bounded repair.
14. Update module docs, event flow, and recovery guidance with every contract change.
15. Keep the central plan registry limited to status and nearest priority.

## Inventory reservation family (2026-11-01; source only)

- [x] Register sealed `InventoryReservationEvent::Changed`, quantity-free non-nil Product/Variant
      UUIDs, `inventory.reservation.changed` v1, appended typed wrapper; preserve root wire.
- [x] Add four focused family regression definitions, **uncompiled/unrun**.
- [ ] Run the canonical Rust digest generator on the complete current tree and review admission
      together with the still-pending Checkout-family change. No generated values were edited.
- [ ] Compile and execute scoped contract regressions; prove configured delivery/consumer behavior
      in the owning Core/Outbox/server/Inventory/Search boundaries, not by registry markers.

[Admission gate](event-contract-digest-admission.md#pending-inventory-reservation-admission-2026-11-01).
This source continuation does not supersede historical generated evidence or certify Product step 8.
