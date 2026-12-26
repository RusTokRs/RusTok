# Accounting implementation plan

## Current state

- Runtime kind: Optional native, embedded.
- Structural shape: `no_ui_boundary`.
- FFA status: `not_started`. Operator HTTP API.
- FBA status: `boundary_ready`. Embedded journal, balance and document posting
  ports. The published [document posting contract](../ports/README.md) is used by
  Digital Keys through the provider selected by Distribution.
- Storage: chart of accounts, posting rules, journals, posting lines, number
  sequences, request receipts and immutable refund links.

The embedded journal supports configurable postings, storno, exact replay and
bounded trial-balance reads with period, opening and closing balances, and
dimension filters. Operator routes can provision a chart and rules, record,
find and inspect a journal, reverse a posting and request trial balance.

## Raw journal contract publication (2026-12-24)

- Existing `rustok-accounting-ports` now publishes the actual raw journal/read/storno DTOs, direction and checked validation, alongside the unchanged document-posting contract. The native service remains the owner of accounts, permission admission, receipt, journal linkage and immutable storage.
- Marketplace Balance consumes the selected `AccountingJournalRuntime` instead of Accounting runtime. It checks the persisted source and exact response postings, omits zero-value lines without inventing a zero-amount journal, and refuses to translate partial refunds into whole-journal storno. Full storno requires an immutable original read and exact inverse posting facts; persisted `reverses_transaction_id` verifies the returned relationship.
- The bridge remains an explicit capability, not an auto-mounted financial side effect. An explicit raw correction posting is not a linked document refund; no automatic reconciliation or payout processing is introduced.
- Verification: 156 distinct scoped Rust tests passed, including seven isolated PostgreSQL 16.13 tests. The real Balance + Accounting bridge refused partial storno with no new journal, explicitly posted the exact partial correction, accepted a full zero-fee reversal as a two-line storno and replayed it without duplication. Existing native journal, stock-link and Flex annotation PostgreSQL coverage passed. The portable journal currency grammar matches Core, the pure graph excludes storage/owner runtimes, both strict layouts and 94 source regressions passed. Locked full Marketplace + Commerce financial server/SSR check passed on the merged local main (15m09s including the broad rebuild); the staged architecture gate passed.

## Release and Data Rollback Readiness

- Rollback unit: Component.
- Native migrations: `m20261209_000010_create_accounting_journal`,
  `m20261209_000011_create_accounting_document_fields`,
  `m20261209_000012_index_accounting_journal`,
  `m20261212_000001_add_accounting_journal_initiator`,
  `m20261219_000001_add_accounting_journal_operation`,
  `m20261220_000001_create_accounting_refund_links`,
  `m20261220_000003_create_accounting_settlement_links`, and
  `m20261220_000005_create_accounting_chargeback_links`.
- Supported migration policy: additive pre-activation.
- Recovery invariants: restore chart, rules, journal, posting lines, sequence
  and request receipts together with refund, chargeback and settlement links and the separate document
  annotations.
  Receipts preserve the authenticated initiator independently of the service
  replay key. Existing service receipts without an initiator retain that history.
- Disabling the module retains the journal. Destructive schema rollback is
  rejected.

## Remaining delivery work

- Publish an Events adapter when a durable consumer is wired and verified.
- Support the [installed Digital Keys operator scenario](../../rustok-digital-key/docs/implementation-plan.md#installed-operator-scenario)
  through the existing posting contract. Verify balanced receipt and issue
  entries in minor units, stable journal and initiator on concurrent retry,
  and refusal without a rule or permission. Reconcile restored receipt
  identities and balances before reopening posting. Cost alone cannot
  establish a customer payment.
- Establish operator UI parity if a module-owned UI is introduced.

## Stock journal query-budget fixture

The [Digital Case Query Budget workflow](../../../../.github/workflows/digital-case-query-budget.yml)
runs the exact owner-service regression on SQLite and disposable PostgreSQL
with 100 receipt and 100 issue
journals created through the posting service. It observes the real query for
one stock row's two references and a complete page's 200 distinct references,
twice each. It requires exactly one successful query and the correct journal
identity per requested reference. The fixture records numeric query and wall
time without SQL or values. See the [measurement boundary](../../../libs/rustok-telemetry/docs/implementation-plan.md#first-digital-case-owner-query-fixture).
[Run 51858474911](https://github.com/RusTokRs/RusTok/actions/runs/51858474911)
passed the exact case on `74b6ae5`: one successful query per read, both for
two and for 200 journal references, first and repeat. The same exact
PostgreSQL read fixture requires a fresh, explicitly opted-in CI service;
[Run 51860562494](https://github.com/RusTokRs/RusTok/actions/runs/51860562494)
passed both exact backend cases at `acd9613`, including one PostgreSQL
query and zero failures for every read of two or 200 references. The
repeat 200-link lookup observed 8798 µs driver SQL time and 9758 µs owner
wall time. The fixture now also checks independent concurrent callback
counts for one, two and three unobserved reads scoped to another tenant;
[Run 51862056496](https://github.com/RusTokRs/RusTok/actions/runs/51862056496)
passed the exact SQLite and PostgreSQL cases on `04ac980`, including
distinct query callback counts of one and two, three unobserved reads,
zero errors and no foreign journal links. Installed PostgreSQL and mounted
client evidence are separate.

## Flexible document annotations

The optional Flex integration exposes `accounting.document` through the
existing field-definition and attached-value operations. Accounting owns
the value and locale storage by posted journal UUID. Read/write permissions
apply in both modules. The selected native value/attribution port consumes a
portable generic Flex schema port, with exact scope, locale and authenticated
actor evidence, read snapshot, same transaction schema fence and rollback.
No concrete Flex runtime dependency is added outside isolated tests; posted
ledger facts remain immutable. CodeGraph identified the host read/update/clear
and Accounting attribution resolver; source verification now rejects direct
host owner construction. Explicit missing providers fail closed rather than
selecting another local participant. Verification: 37 SQLite/unit/GraphQL
tests and 3 isolated PostgreSQL cases passed, including exact locale and
tenant, a previously unused `sr-Latn-RS` value with the English row unchanged,
rejection of `und` and noncanonical tags, schema-generation contention,
foreign schema and receipt rejection,
transaction rollback, all-definition deactivation and journal invariance.
The native arbitrary-locale test does not claim live Tenant registration or
Channel-specific policy; those remain the common language acceptance gate.
The locked server library profile `mod-flex,mod-accounting,mod-digital_key`
compiled; the FBA table/layout, multilingual and standalone source guards,
documentation and staged architecture gate passed.
See [Document custom fields](../CRATE_API.md#document-custom-fields).

## Verification

- `cargo check -p rustok-accounting-ports`
- `cargo test -p rustok-distribution --no-default-features --features mod-digital_key,mod-accounting --lib digital_key_accounting_tests`
- `cargo check -p rustok-accounting --lib`
- `cargo test -p rustok-accounting --lib`
- `RUSTOK_ACCOUNTING_POSTGRES_TEST_URL=<test database> cargo test -p rustok-accounting --lib postgres_replays_concurrent_posts_and_retains_storno -- --ignored`
- `RUSTOK_ACCOUNTING_FLEX_POSTGRES_URL=<test database> cargo test -p rustok-accounting --lib flex_annotations_preserve_posted_journal_on_postgres -- --ignored`
- `cargo xtask module lint accounting`
- `cargo xtask module validate accounting`
