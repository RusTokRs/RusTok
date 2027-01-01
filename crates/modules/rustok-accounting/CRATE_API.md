# rustok-accounting / CRATE_API

## Public Modules

`controllers`, `domain`, `dto`, `error`, `events`, `migrations`, `module`,
and `ports`.

## Platform Capability Bindings

- `AccountingModule` declares optional native registration and permissions.
- `AccountingMigrationSource` contributes the tenant-local journal schema.
- `AccountingJournalService` implements the portable `AccountingJournalPort`,
  `AccountingJournalReadPort` and native `AccountingBalanceReadPort`. It owns storage, replay and rule resolution.
- `in_process_accounting_journal_runtime` supplies the selected native raw journal read/command pair; the DTOs and validation live in `rustok-accounting-ports`.
- `in_process_document_posting_port` supplies the embedded implementation of
  the [document posting contract](./ports/README.md).
- The host registers `controllers::axum_router` from the package manifest.

## Domain Collaborations

Embedded consumers pass authorized tenant, actor and deadline information
through `PortContext`. The caller defines the source document and operation.
Accounting resolves the tenant's debit and credit mapping. Analytical
dimension IDs may reference the source domain. Accounting persists them as
provided and applies the chart's dimension requirements.

## Primary Public Types and Signatures

- `AccountingJournalPort::{post_transaction,post_storno_reversal}` and `AccountingJournalReadPort::read_transaction` in `rustok-accounting-ports`
- `rustok_accounting_ports::AccountingDocumentPostingPort::post_document`
  applies the tenant rule and returns the committed journal UUID.
- `AccountingDocumentPostingPort::post_linked_refund` posts a refund against a
  previous service capture and returns the refund journal UUID.
- `AccountingBalanceReadPort::{read_trial_balance,read_account_balance}`
- `AccountingJournalService::{create_account,create_posting_rule,post_document,read_transaction}`
- `AccountingJournalService::list_transactions` returns tenant-scoped journal
  headers ordered by posting time and journal ID, both descending.
- `PostingRuleRequest`, `PostingRuleAmount`, `PostingRule`, `LinkedRefundRequest`
- `CreateAccountInput`, `PostJournalTransactionInput`, `JournalPostingItem`,
  `JournalTransactionResponse`, `TrialBalanceQuery`, `TrialBalanceResponse`

## Minimum Contract Set

### Input DTOs/Commands

- `CreateAccountInput` defines a code, name, account type, optional currency and
  required analytical dimensions for entries to that account.
- `PostJournalTransactionInput` defines document type and optional document ID,
  transaction number, description, posting timestamp and balanced lines.
- `PostingRuleRequest` supplies document ID, document and operation types, and
  exact amounts grouped as required by the source fact. The owner generates
  one debit and one credit line per amount using the tenant rule.
- Supply the authorized tenant and actor, a deadline and a stable idempotency
  key in `PortContext`. A missing rule returns `NotFound`. Reusing a committed
  key with a different request returns `Conflict`.
- A trusted service calling `post_document` can pass the authenticated user
  who initiated the posting. The immutable journal receipt retains that user
  independently of the service's replay identity. A replay by a different
  operator retains the first committed initiator.
- Storno reverses the directions of one posted journal while preserving minor
  units, currency and analytical dimensions. Read queries are tenant scoped.
- `TrialBalanceQuery` accepts currency, party, contract, item, warehouse and
  optional RFC 3339 `from` and `until` timestamps. The period is inclusive
  at `from` and exclusive at `until`. Earlier entries contribute to opening
  balances. Turnover totals cover the period. Accounts with an opening balance
  are included even when they have no movement during the period.
- Dimension filters apply to individual posting lines. Their totals may
  differ when the matching debit and credit lines have different dimensions.

### Domain Invariants

- Each currency balances independently with positive integer minor units.
- Journal headers, posted lines and replay receipts are immutable. PostgreSQL
  and SQLite both enforce tenant foreign keys and seal the balanced journal.
- Rule creation requires distinct existing debit and credit accounts. Journal
  admission checks their currency and configured analytical dimensions.
- A deterministic owner operation key plus actor, tenant and request digest
  identifies journal replay. Entries produced by an already committed receipt
  survive lost responses without a second financial effect.
- A generated journal number belongs to the committing transaction. A rollback
  leaves the number available. One full storno is permitted per original journal; `reverses_transaction_id` reports the persisted link. Partial corrections never use full storno.

### Events / Outbox Side Effects

Account and transaction fact types describe the accounting domain. The current
embedded service writes the journal and receipts in owner-local transactions.
It publishes no external event.

### Errors / Failure Codes

`PortError` distinguishes unauthorized access, validation errors, missing
records, conflicting requests, database unavailability, deadlines and
integrity failures. Database internals stay in the owner boundary.

## Journal search

`GET /api/accounting/journal` requires `accounting:read`. It accepts exact
`transaction_number`, `document_type` and `document_id` filters. Supply a page size with
`limit` (1–100, default 50). Reuse the same filters and pass the previous
response's `next_before_id` as `before_id` to fetch the next page. A null
cursor marks the end. Use an entry's `id` to read its postings from
`GET /api/accounting/journal/{id}` or to address its Flex fields.

The GraphQL query `accountingJournal` exposes the same document search to
direct operators, with camelCase arguments and the response fields
`entries` and `nextBeforeId`. Each entry exposes `initiatedByUserId` when a
user was recorded. Historical service entries without recorded user evidence
return null. Direct user journal operations derive attribution from their
existing receipt actor.

## Linked financial refunds

Supply an authorized service actor, a stable refund idempotency key distinct
from the capture key, and a `LinkedRefundRequest`. Accounting matches the
capture's document type, document UUID and the original `capture` posting
key within the same tenant and service. Only a committed single-amount
capture in the same currency is eligible. The refund inherits the capture's
analytical dimensions and uses the tenant rule for the same document type
with operation `linked_refund`. This operation is reserved for the linked
method and cannot be requested through `post_document`.

The journal, receipt and immutable capture link commit together. Separate
refunds and chargebacks may share a capture, but their combined principal
cannot exceed its original amount. An identical request returns the first journal ID and initiator;
a second key cannot repost the same refund document. A missing rule leaves
no posting or consumed retry key. An unposted or reversed capture, a
conflicting replay or an exceeded balance returns `Conflict`. Providers
without the linked command return `Unavailable`. Full storno is rejected
for a linked refund or its original capture; it is not a correction workflow
for this relationship. `GET /api/accounting/journal/{id}` returns
`refunds_transaction_id` for the refund, with `is_storno: false`.

## Linked financial chargebacks

`AccountingDocumentPostingPort::post_linked_chargeback` applies a separate
`linked_chargeback` tenant rule to confirmed debited principal. It matches
the posted capture by document type, ID and original posting key for the
same authorized tenant and service. The currency must match. The owner
serializes refunds and chargebacks against the same capture; their combined
posted principal cannot exceed the original amount. The rule, receipt and
journal link are applied atomically. A missing rule leaves no journal and
does not consume the retry key. Reusing the same key with the same request
returns the original journal UUID and initiator; a new key cannot repost the
same chargeback document. Providers without the linked command return
`Unavailable` and the generic document method cannot use the reserved rule.

Journal detail exposes `chargeback_of_transaction_id` and
`is_storno: false`; its document UUID identifies the chargeback fact. Full
storno is rejected for a linked debit or its capture. This command does not
admit dispute fees, recoveries, or unconfirmed debits.

## Linked financial settlements

`AccountingDocumentPostingPort::post_linked_settlement` accepts one full,
same-currency allocation against a posted capture from the same authorized
tenant and service. The capture document UUID and original posting key
identify the journal; reversed captures are rejected. Net and both fees are
explicit nonnegative minor units and must sum to the posted gross.

For each nonzero component the owner uses the tenant rule for the capture's
document type: `settlement_net`, `settlement_provider_fee` or
`settlement_marketplace_fee`. The debit accounts identify net proceeds and
expense components; each rule must credit the original capture's debit
clearing account. Accounting writes those debits and one credit for gross,
all with the original capture dimensions. Missing or incompatible rules
leave no journal and do not consume the retry key. Zero components add no
lines and require no rule.

The receipt, balanced journal and capture link commit together, with one
settlement allowed per capture. Stable replay returns the original journal
UUID and initiating user. A second key cannot post another settlement for
the same capture. The reserved rule operations cannot post independently
through the generic document method. Providers without the linked command
return `Unavailable`. Journal detail exposes `settles_transaction_id` and
`is_storno: false`; its document UUID is the capture fact UUID. Full storno
of either end of this relationship is rejected. Settlement correction,
FX, chargebacks and netted refunds require separate evidence and contracts.

## Digital Keys posting references

`accountingDigitalKeyLinks(receiveIds, issueIds)` is an Accounting GraphQL read
for the visible stock page. Both owners must be enabled for the current tenant
and the direct operator must have `accounting:read` and `digital_keys:read`.
Pass only stock batch and issue receipt UUIDs from that page. The total request
is capped at 200 references before deduplication. No stock or customer
details, ledger lines or secrets are part of the call.

The result separates receipt and issue even if they have the same UUID. Each
source returns at most eight journal IDs and transaction numbers, with reversal
flags. A reversal inherits the original journal's source. New rule postings
retain their explicit operation; older Digital Keys service postings are
classified only when the immutable receipt proves the exact source identity.
`incomplete` asks the client to link to the full journal because more entries
exist or a legacy entry cannot be assigned safely. An empty complete result
means no classified posting; a failed read is not an empty result.

## Document custom fields

Use the Flex attached entity type `accounting.document` with the posted
Accounting journal transaction UUID as `entityId`. This applies to every
journal document type. Flex owns definitions and validation. Accounting stores
annotations separately and records the last authenticated editor. The portable
`AccountingDocumentAnnotationsPort<T>` is selected once by the host and uses
the selected `FlexGenericSchemaTransactionPort<T>` on the same owner-admitted
transaction. The native participant validates the returned tenant/donor schema
and locks the Flex generation before touching annotations. The read, update,
clear and editor proofs bind the exact document, locale and actor as applicable;
foreign evidence or an unavailable participant fails closed. GraphQL
`accountingDocumentAnnotationEditor(journalId:)` returns that user's ID to
direct operators with `accounting:read` and `flex_entries:read` when both modules
are enabled for the tenant. The query returns null for an unedited document.
Clear does not require an active definition or remove the journal; it retains
the authenticated editor. Annotation changes preserve the document date, source ID, journal number and
debit/credit lines.

Use `createFieldDefinition` and other field-definition operations to configure
fields for a tenant. The API requires the corresponding Flex schema permission
and `accounting:manage` to change definitions. Use `attachedValues`,
`updateAttachedValues`, and `deleteAttachedValues` to manage a journal's values.
Reads require the Flex read permission and `accounting:read`. Changes require
the relevant Flex entry permission and `accounting:update` under a human
principal. Each action requires both modules enabled for the tenant.

```graphql
mutation {
  createFieldDefinition(input: {
    idempotencyKey: "flex.definition.create:accounting.document:project_number"
    entityType: "accounting.document"
    fieldKey: "project_number"
    fieldType: "integer"
    label: {en: "Project number"}
  }) {
    id
    fieldKey
  }
}
```

```graphql
mutation {
  updateAttachedValues(input: {
    entityType: "accounting.document"
    entityId: "00000000-0000-4000-8000-000000000001"
    locale: "en"
    values: {project_number: 127}
  }) {
    entityId
    values
  }
}
```

Resolve with the preferred locale through `attachedValues`. A patch writes
one exact locale and the shared fields. Flex applies defaults and checks
required fields during annotation edits. Required annotation fields do not
gate ledger posting. Read fallback never supplies values to an exact-locale
write. A mutation returns shared fields and values saved for its exact locale.
Clearing annotations removes their values and retains the most recent
writer attribution. The definition remains available to other journals.
An annotation is supplementary information and does not become an Accounting rule, a currency, or a
posting dimension.
