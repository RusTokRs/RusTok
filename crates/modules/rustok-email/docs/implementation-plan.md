# Implementation plan for `rustok-email`

## Current state

`rustok-email` is a core module with owner-owned Email admin UI. It owns SMTP delivery,
template rendering, typed delivery requests and receipts, and the
`EmailDeliveryPort`; authorization remains with the calling module or host.
The disabled-provider path returns a typed noop receipt, and the published port
requires deadline and write-idempotency semantics.

Cycle-001 inspection found that these published semantics are not yet the
runtime delivery contract. The port previously validated the presence of a
deadline and idempotency key but did not apply either value. Built-in auth email
continues to use a server-owned sender and detached tasks instead of the owner
port or durable delivery state. Tenant email settings are persisted separately
from the bootstrap configuration actually used by the SMTP sender.

Draft PR #2490 stages bounded process-local idempotency, real delivery deadlines,
input bounds, HTML autoescaping, recipient-log redaction, and secret-safe email
settings projections. It also closes a confirmed exposure where callers with
`settings:read` could receive the runtime SMTP password and where the native
admin path returned historical email settings JSON without redaction. These
changes are not in `main` and have no successful Cargo Check/test/Clippy evidence
on one SHA, so they do not count as a completed release fix.

## FFA/FBA status block

- FFA status: `in_progress`
- FBA status: `transport_verified`
- Structural shape: `core_transport_ui`
- FBA provider contract: [`rustok-email-ports`](../ports/README.md) owns
  `EmailDeliveryPort` / `email.delivery`. The provider registry remains in
  `crates/modules/rustok-email/contracts/email-fba-registry.json`.
- Runtime and fallback evidence:
  `crates/modules/rustok-email/contracts/evidence/email-contract-test-static-matrix.json`
  and `crates/modules/rustok-email/contracts/evidence/email-runtime-fallback-smoke.json`.
- `npm run verify:email:fba` and `npm run verify:foundation:fba-runtime-smoke`
  lock provider metadata, policy semantics, typed validation, and fallback
  behavior, but do not prove durable SMTP delivery or host adoption.

## Open results

1. **Adopt one durable email-delivery execution path.** Persist delivery intent
   and idempotency identity in durable owner state or a transactionally coupled
   outbox, supervise retries, and store a terminal receipt before acknowledging
   completion. Process-local reservations may remain an optimization only.
   **Depends on:** email migration ownership and the platform outbox contract.
   **Done when:** duplicate, timeout, cancellation, process restart, provider
   failure and replay tests prove at-most-one accepted delivery per identity or
   a documented provider-safe retry contract.

2. **Remove the server-owned auth delivery bypass.** Password-reset and email
   verification flows currently render and send through `apps/server` and use
   detached `tokio::spawn`; restart or cancellation can lose delivery. Move the
   flow to the published owner port and durable execution path without keeping
   a parallel compatibility sender.
   **Depends on:** durable delivery receipts and auth-owner request identity.
   **Done when:** auth no longer owns SMTP/rendering policy, background work is
   supervised, and targeted restart/cancellation tests preserve delivery intent.

3. **Make the settings control plane authoritative or remove it.** Backend source
   cutover implemented: deployment configuration is the sole SMTP authority.
   Single and aggregate Settings reads project active values and tenant writes
   fail before persistence. Both admin clients are read-only, obsolete native
   and GraphQL Email write adapters are removed, and deployment edits require
   restart. Both admin clients now read the typed Email deployment operation.
   The native and GraphQL adapters use the same port and revision-zero
   snapshot without a settings row lookup. Legacy category reads use the same
   allowlisted projection. Mounted runtime and compilation remain open.

4. **Scrub historical email secrets with an owned migration.** Source implemented
   by the platform settings schema owner in `m20261213_000900_scrub_legacy_email_settings`.
   It clears complete obsolete email JSON (including unknown nested secrets)
   without deleting row identity, revision or audit metadata; non-email rows
   are untouched. No separate Email migration source is needed for this table.
   The PostgreSQL backfill register and SQLite predecessor-schema replay test
   cover the cutover. The down step does not recover removed payloads.
   **Remaining:** stop legacy writers, apply the migration, rotate affected
   provider credentials, protect pre-cutover backups/WAL, and collect migration
   replay evidence. No old binary may be restarted with the obsolete write path.

5. **Merge and verify the staged security/port hardening.** Draft PR #2490
   applies deadlines, bounded request identity, HTML escaping, PII-safe logs and
   email-settings redaction. Fix every email-specific compile, test or Clippy
   failure before merging; queued or pre-compilation failures are not evidence.
   **Depends on:** a working locked dependency graph and Rust runners.
   **Done when:** targeted owner, server and admin tests pass on one PR SHA and
   the reviewed changes are merged without weakening the explicit blockers.

6. **Probe SMTP readiness rather than configuration shape only.** Source
   implemented using the active sender's SMTP connection and NOOP, under the
   existing host dependency deadline and circuit guard. It reports sanitized
   degradation without submitting mail or preventing unrelated traffic.
   **Remaining:** maintainer-run SMTP success, outage, TLS and authentication
   verification; relay readiness does not establish acceptance or mailbox delivery.

7. **Extend typed delivery payloads only with an owned contract.** Add a new
   template, delivery field, or receipt behavior together with module docs and
   host integration tests.
   **Depends on:** the consuming module's public delivery requirement.
   **Done when:** request validation, idempotency, template-error retry policy,
   and disabled-provider behavior are covered by targeted tests.

## Auth durable delivery: staged cutover requirements

The current best-effort Auth send path is not a durable operation. Its recovery
admission now has a five-second budget and fails closed before the sender is
invoked; SMTP has its separate exchange ceiling. These limits do not make an
accepted request restart-safe.

The accepted [Auth recovery email delivery ADR](../../../../DECISIONS/2026-12-13-auth-recovery-email-delivery.md)
records the owner and dispatch boundaries. Bounded purpose-specific JWT issuance
is implemented in source: the original password-reset request clock caps its
signed expiry, and both reset and verification signing APIs support an absolute
deadline. No durable consumer or new persistence/event contract is active yet.

The next slice must follow the accepted
[durable side-effect recovery](../../../../DECISIONS/2026-11-12-durable-side-effect-recovery.md)
and [owner-local operations](../../../../DECISIONS/2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md)
decisions. No separate generic Email queue or direct Outbox/Iggy implementation
is admitted.

- Start with Auth password-reset and verification intents. Auth owns their
  stable request identity, tenant/user identity, issuance recovery revision,
  original expiry, locale and terminal disposition. Do not use the latest
  account state or a fresh TTL to recreate an earlier request. At dispatch,
  check the same active account, revision, purpose and live signing authority;
  cancel expired, changed or already-verified subjects.
- Commit admission with the existing host-selected transactional Events writer
  for the named delivery consumer. Publish only an opaque intent identity and
  nonsecret routing context. Never put a recipient, password hash, credential
  fingerprint, signed JWT, raw challenge, recovery URL or rendered mail into
  event payloads or delivery diagnostics. Auth must define and test a bounded
  purpose-specific issuance operation before a worker can sign the original
  intent under the live key gate.
- Use the Email delivery port with a stable tenant-scoped operation key and
  bounded deadline. The durable attempt fence must be committed before SMTP
  contact; provider acceptance is distinct from mailbox delivery. Reuse existing
  owner receipt primitives where their settlement semantics actually match.
  Only a proven pre-dispatch failure or explicit temporary refusal may become
  retryable, with current authorization, original expiry and a bounded attempt
  policy. A lost acknowledgement or process crash after dispatch admission is
  reconciliation-required, not an automatic replay.
- Email-change confirmation is a separate cutover. It stores only the digest
  of a random opaque challenge; the digest cannot reconstruct the plaintext.
  Do not reissue or replace the challenge from a worker. Before enabling
  durable confirmation, Auth must own an approved recoverable secret handle
  or a reviewed equivalent credential contract, with expiry and destruction.
  Notification to the former mailbox also needs a protected immutable recipient
  reference because the current user email is already changed.
- Preserve generic password-reset responses, original account recovery
  authority, rate limits and transactional challenge consumption. Do not run
  the old detached sender for a flow once its durable consumer is admitted.

Required evidence: PostgreSQL independent connections, duplicate intake,
restart before and after dispatch fencing, credential revision change, key
revocation/rotation, original expiry, temporary and permanent refusal, lost
acknowledgement, disabled transport, no credentials in event/log/receipt
payloads, and unchanged public response semantics. This is a proposed
implementation sequence, not a new accepted event or storage contract and not
a claim of durable delivery.

## Provider expansion

The SMTP delivery port derives a stable tenant-scoped `Message-ID` from the
write idempotency key for correlation. This header is not a provider-side
idempotency receipt; ambiguous outcomes still require reconciliation.
The SMTP delivery port consumes the request deadline before dispatch and during
the exchange. A 30-second SMTP exchange ceiling also covers legacy senders.
Port 587 now requires STARTTLS; port 465 and custom ports retain implicit TLS.
Plaintext fallback is prohibited. Mode-selection and missing-STARTTLS regression
sources are authored; positive TLS integration and compilation remain pending. Explicit SMTP 4xx and 5xx negative responses are distinguished
from ambiguous transport outcomes; only the former is retryable. If the deadline expires before dispatch, the call is safe to
retry. After dispatch starts, a timeout or transport failure returns
`email.smtp_outcome_unknown` with automatic retry disabled. Durable admission
and reconciliation for the Notifications consumer are tracked in the
[Forum mention email ADR](../../../../DECISIONS/2026-12-06-forum-mention-email-delivery.md).
`cargo test --locked -p rustok-email --lib` passed on 2026-12-06, including the
loopback SMTP regression that receives the message and withholds its final
acknowledgement.

- [ ] Qualify the existing durable delivery work for the first external
  [Notifications scenario](../../rustok-notifications/docs/implementation-plan.md#first-external-delivery-channel)
  over SMTP. Use the existing Email delivery contract and prove one traceable
  outcome per delivery identity. A restart after uncertain acceptance must
  preserve the evidence needed for reconciliation.
- [ ] Revisit one API provider such as SES or Resend when SMTP fails a concrete
  delivery or observability requirement. Choose using that requirement, then
  test timeout, rejection, throttling, restart, and provider receipt handling.
  Consider failover only when the primary outcome establishes that another
  attempt is safe or a documented provider contract prevents duplicate effects.

## Scoped source hardening (2026-12-13)

Current main already has supervised auth email tasks and SMTP refusal/deadline
classification. This continuation preserves those boundaries, escapes auth HTML
variables exactly once while keeping plaintext unchanged, rejects non-web or
credential-bearing recovery origins and replaces stale reserved query parameters,
redacts recovery credentials and recipient diagnostics, rejects multiline
subjects and aligns disabled-provider recipient validation with SMTP.
Regression sources are authored; compilation and tests are maintainer-run.

Tenant settings reads now use a typed allowlist and writes reject secrets or
unsupported fields; historical password fields are never restored on save. The
Next admin no longer presents a password field or converts corrupt responses or
unsuccessful writes into successful snapshots. Both admin clients now show the active deployment projection and expose no save action.

Durable auth delivery across process restart remains open. The SMTP readiness
probe is implemented in source, with runtime verification pending. The deployment projection and historical secret cleanup are source-only;
operator migration execution, rotation and verification remain pending. The closed
draft PR #2490 is historical evidence, not an integration target.

## Verification

- `npm run verify:email:fba`
- `npm run verify:foundation:fba-runtime-smoke`
- `cargo xtask module validate email`
- `cargo xtask module test email`
- `cargo check -p rustok-email --lib`
- `cargo test -p rustok-email ports::tests`
- `cargo test -p rustok-email template::tests service::tests`
- Targeted server settings, auth delivery and admin native-adapter tests.
- Restart/replay/provider-failure evidence after durable delivery is implemented.

## Change rules

1. Keep delivery policy, rendering, provider behavior and receipts in this module.
2. Do not acknowledge durable delivery from process-local state or a detached task.
3. Keep credentials in a secret-bearing runtime source; tenant settings and public
   projections may contain only explicitly supported non-secret fields.
4. Update the root README, local docs and `rustok-module.toml` with a public
   delivery contract change.
5. Update this status block and `docs/modules/registry.md` with an FBA boundary
   change.

## Periodic release verification handoff

- Cycle: `cycle-001`
- Status: `blocked`
- Last verified at (UTC): `2026-07-30`
- Scope inspected: `EmailDeliveryPort; SMTP and disabled-provider behavior; templates and auth mailers; GraphQL/native/admin settings surfaces; password-reset and verification callers; deadlines, idempotency, retries, cancellation, restart behavior, health, secrets and PII`
- Findings: `P0=0, P1=5, P2=1, P3=1`
- Fixed in this pass: `staged draft PR #2490 with real delivery deadlines, bounded process-local request identity, input bounds, HTML autoescaping, PII-safe logs, SMTP-password redaction, secret-field rejection and safe email settings projections; added the missing cycle handoff`
- Remaining risks or blockers: `draft changes are not in main or compiled verified; durable delivery/outbox is absent; auth uses a server-owned detached delivery path; saved tenant settings do not drive runtime SMTP; historical secret-bearing rows lack an owned scrub migration; SMTP readiness does not probe the provider`
- Evidence: `PR #2490 at SHA 53f84914b37d61b7b5078a3cba42caf65c96a65a; owner port/service/template sources; server auth/email/settings and GraphQL callers; admin native adapter; platform settings migration and migration-source registry; CI run 30519187116 had not started jobs; earlier smoke stopped before compilation on an unlocked Athanor dependency and advisory validation found two expired exceptions`
- Next action: `resume PR #2490 when targeted runners are available, fix email-specific failures, then implement one durable owner delivery path and remove the auth/settings bypasses before closing-gate completion`
- Resume command: `cargo xtask module validate email && cargo xtask module test email && cargo test -p rustok-email ports::tests`

The candidate Auth recovery consumer reuses EmailDeliveryPort and the existing
host-rendered Auth templates over the cached sender. Its stable idempotency
key is the tenant-scoped intent identity; Message-ID is correlation only.
Disabled noop is cancellation, not SMTP acceptance. Only explicit SMTP
refusals (or the port's proven before-send timeout) authorize retry; generic
errors remain uncertain. Host listener binding is not installed pending
Events retry scheduling, Auth retention/reconciliation and runtime checks.

The candidate consumer's final Auth/Events admission runs after template
preparation via the existing Email service's shared port implementation.
Callback timeout is a proven before-send refusal; SMTP timeout is unknown.
The same monotonic budget bounds both. The callback does not hold a domain
transaction across SMTP and is not a remote provider fence.

The Auth owner recovery pass now owns due retry wakeups from the same intent
row, independent of Outbox/Iggy failure budgets. The transport ACK confirms
owner handoff/settlement, not SMTP success. No additional Email queue or
transport retry configuration is introduced. Candidate listener and recovery
worker must be selected together after the remaining activation gates.

The candidate binding now uses the existing weak host runtime link, resolving
an owning reference only for a delivery operation. Retaining the binding in
its own runtime cannot create a reference cycle. Exact Email port validation
and rendering failures are terminal proven nonacceptance rather than ambiguous
SMTP outcomes; unknown provider failures remain quarantined. Regression source
is authored and unrun. This hardening does not select production admission.

The candidate dispatcher now records Auth recovery worker election before
listener publication. Readiness retains the obligation when extensions or
the handle disappear; late recovery-only binding and binding without the Auth
module are rejected. Host-profile and sticky-readiness regression source is
unrun. This does not activate the production writer or consumer.

Password reset and public verification resend now share the host request lookup,
corroborated original clock and generic preparation-error boundary. Resend no
longer signs in the REST controller; registration and administrative verification
reuse the same bounded preparation helper with an awaited post-commit clock
observation. Inactive tenants also pass through the lookup timing mask. These
callers still select the existing sender until the durable cutover gates pass;
post-commit registration mail is not yet a durable effect. Regression source is
unrun. The next change replaces the shared request/send boundary with Auth-owned
intent admission, without changing transport DTOs or the email-change flow.

The common host request and post-commit verification paths now select Auth
intent admission when the explicit recovery listener binding is elected by
host composition. The choice is sticky for that runtime; an unconfirmed
commit, missing publisher or provisional binding cannot fall back to the old
sender. Local worker profiles require the paired consumer/recovery worker;
API-only hosts require a compatible worker deployment using the same durable
Events authority. The ordinary production composition still does not elect
this binding. The source regression exercises the existing Outbox writer and
missing-writer rollback without invoking legacy SMTP. Tests are unrun; event
digest, real PostgreSQL/SMTP/worker-profile and deployment evidence remain
mandatory before production selection and deletion of the staged legacy path.

Candidate host selection now rejects non-PostgreSQL storage, disabled Auth
retention and transport reliability labels without owner-transaction write
capability. Raw Iggy broker delivery is not a transactional publisher; the
selected journal adapter or Outbox must support owner writes. Source tests
cover the broker-only false positive and SQLite selection refusal. This is
local preflight, not cross-host deployment attestation or write-once runtime
evidence. The default production composition remains unchanged pending the ADR
gates; no new configuration flag or implicit activation is introduced.

## Deployment cutover rehearsal and acceptance (source only)

`rustok.email.durable_auth_recovery_enabled` defaults to false; the strict
`RUSTOK_EMAIL_DURABLE_AUTH_RECOVERY_ENABLED` environment override is supported.
Non-registry host composition selects the candidate binding from this same
immutable setting, requires the Auth module and existing PostgreSQL,
transactional Events and Auth retention prerequisites. API/SSR profiles admit
intents but never run local recovery workers; Full/Worker profiles own the
listener and recovery pass. Registry-only ignores the flag. No tenant setting
or hot reload can change this choice. Initial SMTP verification is still an
operator gate, not a startup claim; an intentionally disabled sender cancels
rather than fabricating acceptance.

Before production selection, run the canonical Events digest generator, review
its output, compile the affected crates and execute the scoped Auth/Email/server
regressions on the exact revision. On isolated PostgreSQL with real controlled
SMTP, rehearse both Full and split API+Worker using the same database, Events
writer authority, Auth keyring/signing leases, SMTP configuration and switch.
Verify request acceptance with the worker stopped, restart delivery, duplicate
wakeup, explicit temporary/permanent refusal, unknown acceptance after process
loss, revision/expiry cancellation, disabled provider, operator reconciliation,
retention and sanitized logs. Confirm the owner/event pair commits atomically;
inspect only opaque identifiers and status metadata, never tokens or message
bodies. Record exact revision, profiles, migration/contract versions and observed
results. Repeat on each Events profile intended for deployment.

Stop or drain all legacy Auth request producers and their detached email tasks
before enabling the switch on the coordinated fleet; start the compatible
worker before reopening request producers. Never mix legacy and durable request
producers against one deployment. A local startup check is not proof of remote
worker configuration. If activation fails, keep request producers quiesced;
retain the durable worker and unresolved intents for owner recovery/operator
settlement. Do not roll back migrations, erase evidence or replay ambiguous
SMTP effects. Do not disable the switch on live producers as an automatic
fallback. Delete the legacy paths only after the acceptance record is reviewed.

The switch is not enabled in checked-in deployment examples. Source tests for
defaults, override and host selection are authored but unrun. No runtime,
PostgreSQL, SMTP or fleet verification is claimed.

### Shared Events runtime acceptance candidates (source only)

The recovery suite is backend-neutral. All initial wakeups use the injected
transactional Events writer and the host-selected Events runtime, including
its acknowledged dispatcher and ordinary delivery-worker lifecycle. Email
and Auth never query transport rows, choose broker cursors, or implement
transport-specific fixtures. The Events owner remains responsible for
backend acknowledgement, journal and cursor acceptance evidence. A future
backend must satisfy the same Events contract and run these same scenarios,
not acquire another Auth/Email consumer or test suite.

Generate the canonical Events digest first. For default Events configuration,
set the disposable PostgreSQL admin URL (`RUSTOK_MIGRATION_SMOKE_ADMIN_URL`);
each invocation creates, migrates and drops a fresh database.

To run the **same commands** with another admitted Events profile, prepare a
fresh dedicated PostgreSQL database named `rustok_recovery_email*` with the
canonical migrations and that profile's normal Events infrastructure and
startup prerequisites. Set `RUSTOK_EVENTS_ACCEPTANCE_DATABASE_URL` to that
database and `RUSTOK_EVENTS_ACCEPTANCE_SETTINGS_PATH` to a dedicated JSON
file containing the existing `rustok.events` settings object (not the full
server config). The fixture selects the Worker runtime, includes the
connector capability, refuses a mismatched admitted profile or a nonempty
recovery-intent table, and uses the standard Events startup/shutdown. It does
not initialize, migrate, or delete an explicitly supplied database or create
a broker-specific fixture. Provision a fresh database and isolated Events
route for every invocation. Do not point these variables at shared or
production infrastructure. See the [Events contract](../../../../docs/architecture/event-flow-contract.md)
and [operator guide](../../../../apps/server/docs/event-transport.md) for profile
setup and prerequisites.

```sh
cargo test --locked -p rustok-server --lib recovery_postgres_acceptance_atomic_restart_and_duplicate -- --ignored --test-threads=1
cargo test --locked -p rustok-server --lib recovery_postgres_acceptance_real_smtp -- --ignored --test-threads=1
```

The first test checks publication refusal rollback, independent PostgreSQL
claim races and actual committed Events wakeup identity. The second submits
both purposes through the existing TLS SMTP sender and verifies stable
attempt counts after duplicate wakeups. The tests observe the acknowledged
handler completion; they do not independently attest the transport's
persistent acknowledgement or cursor state.

SMTP tests require dedicated sink-only TLS SMTP
`RUSTOK_RECOVERY_TEST_SMTP_HOST`, `RUSTOK_RECOVERY_TEST_SMTP_PORT`,
`RUSTOK_RECOVERY_TEST_SMTP_FROM`, `RUSTOK_RECOVERY_TEST_SMTP_RECIPIENT` and,
when required, `RUSTOK_RECOVERY_TEST_SMTP_USERNAME` and
`RUSTOK_RECOVERY_TEST_SMTP_PASSWORD`. Use only controlled test relay
credentials and a dedicated mailbox. Verify exactly one accepted message per
intent in the sink without retaining tokens as evidence. SMTP acceptance is
not inbox delivery.

### Fault injection through the same Events runtime

Configure the relay response after complete DATA; the fault variable only
selects the expected outcome, not relay configuration.

```sh
RUSTOK_RECOVERY_TEST_SMTP_FAULT=temporary_refusal cargo test --locked -p rustok-server --lib recovery_postgres_acceptance_smtp_faults_through_events -- --ignored --test-threads=1
RUSTOK_RECOVERY_TEST_SMTP_FAULT=permanent_refusal cargo test --locked -p rustok-server --lib recovery_postgres_acceptance_smtp_faults_through_events -- --ignored --test-threads=1
RUSTOK_RECOVERY_TEST_SMTP_FAULT=lost_ack cargo test --locked -p rustok-server --lib recovery_postgres_acceptance_smtp_faults_through_events -- --ignored --test-threads=1
```

Temporary: return 451 on both submissions; expect owner retry after the real
30-second backoff through the supervised Auth owner worker, without republishing. Permanent: return 550; one terminal
attempt. Lost ACK: accept DATA into the controlled sink then close without
the final reply; one quarantined attempt, no automatic resend.

For normal final 250 run:

```sh
cargo test --locked -p rustok-server --lib recovery_postgres_acceptance_process_loss_after_smtp -- --ignored --test-threads=1
```

The producer commits an intent before starting the delivery workers. A separate
process opens the same selected Events runtime and exits immediately after the
real SMTP adapter confirms acceptance and before owner settlement. The parent
observes the committed admitted fence, starts the real Auth owner worker
without Events delivery workers, waits for quarantine at the abandoned-attempt
horizon, and observes the original event through the reopened Events runtime. Child-only environment variables are set by the parent; do not set
them manually. The child checks the dedicated database and expected tenant,
intent and first attempt before any SMTP call; an unrelated dispatch cannot
satisfy the acceptance exit status. Child output is suppressed. Inspect only opaque Message-ID
metadata and submission counts: two for temporary refusal, one per other case.

The owner recovery worker also has a standalone acceptance scenario using
the same Events fixture, with delivery workers deliberately stopped:

```sh
cargo test --locked -p rustok-server --lib recovery_postgres_acceptance_owner_worker_without_event_delivery -- --ignored --test-threads=1
```

It checks aged pending recovery using the disabled sender and immediate
cancellation of fresh pending work after tenant deactivation, without an
SMTP attempt. The SMTP exchange budget is additionally bounded by the
Auth attempt's exclusive abandoned-attempt horizon as well as original
expiry; the final owner fence observation follows credential and Events
admission, then the exact signed JWT and original expiry are revalidated
against the live key gate without another asynchronous admission step.
This is not a distributed SMTP fence or a takeover lease. Source regression
is authored, not executed.

### Auth host composition acceptance

Use the same Events fixture and accepting TLS SMTP settings (final 250):

```sh
cargo test --locked -p rustok-server --lib recovery_postgres_acceptance_full_host_composition -- --ignored --test-threads=1
cargo test --locked -p rustok-server --lib recovery_postgres_acceptance_split_api_worker_composition -- --ignored --test-threads=1
```

Both exercise actual durable switch election, Auth module listener registration,
the public password-reset and post-registration verification entry points,
and the production owner and Events delivery workers. The split case uses
independent API and Worker contexts/pools, commits both intents while module
delivery is stopped, verifies the API has no local dispatcher/recovery worker
or legacy tasks, shuts down the API, and then starts the worker. For each
invocation verify two accepted messages in the controlled sink. These are
in-process composition tests, not a multi-process fleet or complete server
router/readiness rehearsal. Full and split use the same Events settings.

A configured non-registry host refuses missing recovery bindings during
composition and never falls through to the legacy sender before the durable
marker is published. A binding on an unconfigured or registry-only host is
also refused: extensions cannot override the deployment selection. The
prerequisite requires the admitted Events runtime and a durable transactional
writer, not a standalone transport. An incomplete startup suppresses the
request-side effect rather than admitting work into an unconfirmed runtime.

```sh
cargo test --locked -p rustok-server --lib recovery_postgres_acceptance_refuses_unadmitted_events_runtime -- --ignored --test-threads=1
```

### Revision, expiry, operator evidence and retention

```sh
cargo test --locked -p rustok-server --lib recovery_postgres_acceptance_revision_and_expiry -- --ignored --test-threads=1
cargo test --locked -p rustok-server --lib recovery_postgres_acceptance_reconciliation_and_retention -- --ignored --test-threads=1
```

The first scenario uses the selected Events runtime, a counting delivery
adapter and the database-owned revision trigger after password change.
It separately tests an expired intent with a current revision. Historical
fixtures construct already elapsed deadlines inside the disposable database;
they do not alter live clocks, immutable identity or disable SQL guards.
Initial wakeups still use the transactional Events writer. No SMTP attempt
is permitted for either invalidation.

The second scenario exercises the Auth owner service and production retention
sweep on migrated PostgreSQL, without broker or SMTP dependencies. It checks
concurrent identical operator evidence, conflicting evidence, wrong scope
and ordinal, nonacceptance before expiry, positive acceptance evidence,
parent/direct-delete guards, old terminal pruning, recent reconciliation
retention, unresolved/admitted evidence preservation and late wakeup refusal
after deletion. Historical rows obey normal transition guards. This does
not authenticate an operator or attest external SMTP evidence; the existing
`auth recovery-email-reconcile` CLI remains the deployment operator boundary.

### Cutover evidence checklist

Record a single exact repository revision and deployment manifest. Do not
enable the switch until every applicable gate below has actual evidence:

- Regenerate the canonical Events digest with
  `cargo run --locked -p rustok-events --example event_contract_digests -- --write`.
  Review and commit the generated diff, then run
  `cargo test --locked -p rustok-events` and
  `node scripts/verify/verify-event-contract-digest-admission.mjs`.
  See the [Events admission contract](../../../libs/rustok-events/docs/event-contract-digest-admission.md).
  Never compute or enter digest values manually.
- Compile and test the affected Auth, Email, Events and server crates on the
  exact candidate; run the named PostgreSQL scenarios individually with fresh
  isolated fixtures. Record the SMTP sink counts and Events-owned persistent
  acknowledgement/cursor evidence for each profile intended for deployment.
- Rehearse the actual multi-process host fleet with the same admitted Events
  route, database, keyring/signing authority and compatible SMTP configuration.
  Verify worker readiness, restart recovery, retention, operator access and
  the absence of legacy recovery effects; do not equate in-process composition
  with fleet acceptance.
- Apply the canonical migrations and complete the separate legacy settings
  scrub/credential-rotation obligations. Quiesce legacy producers, drain their
  tasks, start compatible durable workers, then reopen coordinated producers.
- On failure stop new producers, keep durable recovery and evidence available,
  and reconcile ambiguous attempts. Never automatically switch live producers
  back to legacy or roll back the populated ledger.

These are source-authored acceptance candidates, not executed evidence.
External relay and Events infrastructure setup, actual sink counts, Events-owned
transport acknowledgement evidence, full multi-process fleet rehearsal,
canonical digest generation, compilation and execution remain cutover gates.
The production switch remains off by default.
