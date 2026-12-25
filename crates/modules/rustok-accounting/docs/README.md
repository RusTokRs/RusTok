# Accounting operator setup

## Purpose

Record balanced, tenant-scoped entries for business documents across domains.
An operator creates the chart of accounts and chooses how document operations
post to that chart.

## Responsibility Zone

Accounting owns accounts, posting rules, journal headers, posting lines,
reversal receipts and balances. Upstream modules own the source documents and
their operational values. An Accounting document journal reference identifies
the original fact without duplicating it.

## Integration

Enable the Accounting module for the intended tenant. All HTTP paths below
are under `/api/accounting`. Supply a direct operator access token in the
Authorization header. Each POST requires a stable `Idempotency-Key`.

1. With `accounting:manage`, create both accounts through `POST /accounts`.
   Send `code`, `name`, and `account_type`, optionally `currency_code` and
   analytical dimensions. Available types are `asset`, `liability`, `equity`,
   `revenue` and `expense`. The insertion is repeatable with the same account
   code and definition.
2. With `accounting:manage`, create a rule through `POST /posting-rules`. Send
   `document_type`, `operation_type`, `debit_account_code` and
   `credit_account_code`. Use existing accounts and one distinct mapping per
   document and operation. For example, receiving digital product key stock may
   debit stock and credit the appropriate clearing account. The selected tenant
   chart determines exact account codes.
3. With `accounting:update`, record a manual entry through `POST /journal`.
   Include `document_type` and two or more balanced `lines`. Each line contains
   `account_code`, `direction` (`debit` or `credit`), positive integer
   `amount_minor` and `currency_code`. Storno uses `POST /journal/{id}/reverse`
   with optional `reason`.
4. With `accounting:read`, find a recorded entry at `GET /journal` by
   `transaction_number` or source `document_id`. Use the returned `id`
   to inspect its postings at `GET /journal/{id}` or configure its
   [Flex annotations](../CRATE_API.md#document-custom-fields).
   Use `GET /trial-balance?currency_code=USD` for all posted debit and credit
   turnovers. For a monthly report, add `from=2026-11-01T00:00:00Z` and
   `until=2026-12-01T00:00:00Z`. The report shows the opening balance, period
   turnover and closing balance for each account. Filter by `party_id`,
   `contract_id`, `item_id`, or `warehouse_id` for the corresponding posting lines.

An embedded integration may apply a configured rule using
`rustok_accounting_ports::AccountingDocumentPostingPort`. Each call supplies
an authorized tenant context, immutable document identity, a stable operation
key and amounts. The same key and payload return the original journal UUID.
A conflicting payload produces an error before any additional financial effect.
See the [ports package](../ports/README.md).

## Verification

- `cargo xtask module test accounting --profile unit --case domain::posting::tests::test_balanced_transaction`
  selects a single service-free case from the owner Cargo metadata. The balanced
  and unbalanced controls use literal in-memory postings and the checked
  [journal validator](../ports/src/journal_validation.rs); they perform no
  authentication, storage, migrations, network or host entrypoint. The default
  server Cargo feature is still compiled. This is not database or API evidence.
- `cargo xtask module test accounting --profile integration --case controllers::tests::chart_creation_requires_operator_permission_enabled_module_and_replay_key`
  enters the real owner Axum router via in-process requests. Its reviewed
  fixture creates an in-memory SQLite tenant row and runs Accounting migrations;
  it injects the direct-user context and enabled/disabled policy reader.
  No host login, socket, external database, or other runtime owner is started.
  The case checks permission, principal, policy, idempotency-key and journal
  pagination admission. It is not evidence of real host middleware or PostgreSQL.
- `cargo test -p rustok-accounting --lib`
- `RUSTOK_ACCOUNTING_POSTGRES_TEST_URL=<test database> cargo test -p rustok-accounting --lib postgres_replays_concurrent_posts_and_retains_storno -- --ignored`
- `cargo xtask module validate accounting`

## Related Documentation

- [Backend and HTTP contract](../CRATE_API.md)
- [Delivery and verification status](./implementation-plan.md)
- [Platform Accounting Decisions](../../../../DECISIONS/2026-10-12-atomic-crm-erp-accounting-architecture.md)
