# Digital Keys implementation plan

## Current state

The embedded native module owns encrypted stock, bounded file imports, invoice
intake, atomic approval or rejection, audited disclosure, and stock and issue
reporting. Its Magento adapter reads live pool counts, submits committed invoices, and sends
email from transient per-invoice disclosure followed by acknowledgement.
Issued units show the store binding's recorded sales channel and the external
store and order in both operator inventory views.
When Accounting is selected, an operator can post acquisition and issue
documents through tenant posting rules from either admin client or the operator
API. Both inventories show separate Accounting journal links for receipts and
write-offs while journal access is enabled. Each visible page sends its
distinct batch and issue receipt IDs to Accounting without modifying stock
filters, row identity or pagination.

### Automatic stock posting

When both owners are selected, the native host can opt a tenant into
`digital_key.auto_post_stock` (default: false). A newly committed receipt
or issue records a durable [posting job](../src/services/posting_queue.rs)
in its stock transaction. Existing stock, reads, replays of stock commands
and module activation do not enroll old movements. The module work scheduler
uses the selected Accounting provider and rechecks both owners and the
tenant setting on each attempt. A temporarily disabled provider parks the
existing job without blocking stock operations.

A queued issue waits for any earlier enrolled receipt of its allocated
batches. A missing posting rule is retried; a conflict stays visible rather
than starting a new posting identity. Manual and automatic calls share the
same document key and preserve the first journal ID and initiator. The
operator can read job status from the [HTTP contract](../CRATE_API.md#automatic-stock-posting).
No automatic revenue, settlements, fees or refunds are inferred from key
allocation or cost.

### Optional DigiSeller connector

The Digital Case manifest selects the optional
[DigiSeller Connector](../../rustok-digiseller-connector/docs/implementation-plan.md)
for the current project. The tenant can disable this adapter separately.
Generic Digital Keys builds leave it out. Digital Keys retains stock,
assignments and disclosures; the connector owns the seller protocol and
requires Digital Keys in its composition. Keep both the existing replay
identity and the current standalone service until the cutover checks pass.

## FFA/FBA status

- Structural shape: `core_transport_ui`.
- FFA status: `in_progress`. Leptos and Next.js both expose inventory, manual
  entry, file imports, invoice decisions and the Accounting workspace.
  Both read current operator capabilities and support shared and localized
  document text and the receipt and issue
  [journal columns](../../../../docs/modules/module-presets-plan.md#84-digital-keys-and-accounting-in-one-table).
  Inventory uses the owner HTTP API. The Leptos Accounting transport is in single-adapter state,
  GraphQL, native parity plan pending.
- FBA status: `not_started`. The current profile is embedded. The Magento
  HTTP adapter is an external integration.
- Owner: `digital_key`.

## Release and Data Rollback Readiness

- Runtime kind: Optional
- Rollback unit: Component
- Data boundary owner: `digital_key`.
- Native migrations: `m20261209_000001_create_digital_key_stock`,
  `m20261210_000001_add_invoice_sales_channel`,
  `m20261210_000002_add_invoice_paid_at`,
  `m20261212_000002_create_digital_key_unit_disclosures`,
  `m20261219_000002_create_digital_key_posting_queue`,
  `m20261219_000003_create_digital_key_financial_facts`,
  `m20261220_000002_create_digital_key_settlements`,
  `m20261220_000004_create_digital_key_chargebacks`, and
  `m20261220_000006_create_digital_key_chargeback_recoveries` (additive, pre-activation).
- Rollback eligibility: `DeniedMaintenanceOnly`. Disabling the optional
  feature preserves data. Destructive schema rollback is denied.
- Recovery invariants: retain the deployment keyring, fingerprint secret,
  acquisition history, invoice receipt identities, issue facts and disclosure audits
  when restoring a database. Reconcile issued keys against later receipts
  before returning a restored database to service.

## Invoice API tests

- [ ] Use the [mounted bridge](../src/controllers/tests.rs) as the second
  [shared assertion consumer](../../../utils/rustok-test-utils/docs/implementation-plan.md#mounted-consumer-tests).
  Submit the same synthetic invoice twice through `POST /api/digital-keys/invoices`.
  Check HTTP 200, the typed receipt ID and lookup result. Verify the same
  receipt, unchanged allocation count and no duplicate disclosure or posting.
- [ ] Repeat lookup with another service client and a second tenant.
  Confirm the documented refusal and absence of invoice or key data.
  Vary grants and scopes independently. The fixture injects principal
  context. Repeat with real service authentication during installation
  acceptance. Check Accounting effects only with posting configured.

Implementation verified on `b2bda88` ([scoped CI](https://github.com/RusTokRs/RusTok/actions/runs/51527714532)): the mounted bridge
uses the same bounded Axum collector as Blog without a Blog dependency.
The invoice replay checks the same typed receipt, disclosure replay compares
the synthetic key without printing it, and delivery acknowledgment checks
the receipt identity. Existing grant, scope, inventory and report assertions
remain. The exact mounted bridge test ran and passed (one executed, 20
filtered out), including separate client and tenant denial, grant/scope
variation, receipt and delivery replay. The fixture injects principal
context; installed authentication and durable Accounting posting with
a real configured provider remain separate acceptance requirements.

## Inventory query-budget fixture

The [Digital Case Query Budget workflow](../../../../.github/workflows/digital-case-query-budget.yml)
executes a named owner-service case on SQLite and disposable PostgreSQL over
100 distinct received batches
and approved invoice receipts. It observes the real bounded inventory query
for one row and a full 100-row page, twice each, with fixture mutations
excluded. The query callback must report exactly one successful query per
read and returned batch/receipt identities must match the occupied page.
See the [measurement boundary](../../../libs/rustok-telemetry/docs/implementation-plan.md#first-digital-case-owner-query-fixture).
[Run 51858474911](https://github.com/RusTokRs/RusTok/actions/runs/51858474911)
passed the exact case on `74b6ae5`: one successful query per read, both
for one and for 100 rows, first and repeat. The same exact PostgreSQL fixture
requires a fresh, explicitly opted-in CI service.
[Run 51860562494](https://github.com/RusTokRs/RusTok/actions/runs/51860562494)
passed both exact backend cases at `acd9613`, including one PostgreSQL
query and zero failures for every read of one or 100 rows. The repeat
100-row lookup observed 1530 µs driver SQL time and 1979 µs owner wall
time. The fixture now additionally checks independent concurrent callback
counts and three unobserved reads for an empty second tenant; that extension
passed the exact SQLite and PostgreSQL cases in
[run 51862056496](https://github.com/RusTokRs/RusTok/actions/runs/51862056496)
on `04ac980`: distinct query callback counts of one and two, three
unobserved reads, zero errors and no foreign stock. HTTP admission,
mounted client requests and installed PostgreSQL performance are not
inferred.

## Installed operator scenario

After [public contracts and build verification](../../../../docs/roadmaps/platform-delivery.md#start-here),
exercise the [small combinations](../../../../docs/modules/module-presets-plan.md#digital-keys-build-cases)
through installation, withdrawal, restore and replay. Use the installed Digital Case server and a separately deployed
Next.js Admin. Retain Leptos parity evidence for the same supported actions.

- [ ] Provision the tenant, operator permissions, [accounts and posting rules](../../rustok-accounting/docs/README.md#integration).
  Receive synthetic stock and post its receipt from inventory. Process a
  verified invoice, disclose only assigned units to the authorized store,
  post issue cost and inspect both journal links. Check amounts, currency,
  localized errors, refreshed permissions and unchanged IDs on retry.
- [ ] Interrupt between stock commit and posting. Recover the same source
  document after restart. Exercise concurrent delivery, insufficient stock,
  revoked access, another tenant and independent Accounting, Flex and
  DigiSeller switches. No refresh may post a movement or disclose a key.
- [ ] In both Admin clients, edit and remove an annotation, revoke Flex
  mid-edit and reload. Refuse stale writes, retain previously committed
  values and keep authorized journal reads and posting usable. Restore
  Flex and verify values, locale and tenant boundaries without key disclosure.
- [ ] Rehearse Magento cutover with operator credentials and representative
  stock separately from [DigiSeller cutover](../../rustok-digiseller-connector/docs/implementation-plan.md#local-work-phases).
  Reconcile legacy history and identify which previously available keys
  require replacement after the incident. Verify mail infrastructure
  discards key-bearing bodies, quarantines ambiguous sends and recovers
  acknowledgements without resending. Preserve the invoice and disclosure
  audit across restore. Reconcile later assignments before serving stock.
  Retain only redacted evidence.
- [ ] Before opting into automatic posting, rerun the host with the queue
  migration and settings binding. Test disabled-provider parking, missing
  rules, restart and manual replay racing the worker against one journal.
  Check opt-out and re-enable without enrolling historical stock. Confirm
  zero amounts produce no entry.
- [ ] Reproduce a receipt rejected with `posting_conflict`. In the
  [queue](../src/services/posting_queue.rs), `complete` marks rejection
  terminal while `receipt_pending` sees every enrolled receipt without a
  journal ID. Verify the held issue is visible and an authorized operator
  can reconcile the receipt and resume the issue with the original document
  identities. Prove each posts once under retry. Keep the issue blocked if
  reconciliation fails. This risk was identified in source.

## Remaining delivery work

The current Digital Case behavior is the MVP reference for the public-contract
plan. The feature work below remains backlog, not a prerequisite for the next
owner binding. Scope this migration to contract validation and compatibility;
do not add business operations or adapters as part of it.

- Connect verified financial sources to the
  [line evidence API](../CRATE_API.md#sale-and-refund-evidence). It accepts a
  paid digital line's exact capture and partial refunds, validates tenant,
  store and OAuth client, and stores them without touching inventory or
  Accounting on intake. A separate [explicit capture and refund command](../CRATE_API.md#explicit-capture-and-refund-posting)
  applies tenant-configured clearing rules to stored facts. A refund links to
  the original capture journal without changing it.
  No external adapter is needed to exercise that contract.
  Both PostgreSQL and SQLite exercise source replay, line and
  currency isolation, and the total refunded bound; the PostgreSQL scenario
  races two partial refunds. The existing fulfillment payload does not supply
  these facts. Magento's current adapter records a paid timestamp only in its
  payment confirmation observer; the DigiSeller adapter reads product, status,
  quantity and pay time, not verified per-line financial amounts. Neither is
  enrolled for financial intake yet. Missing capabilities include:

  | Stage | Source evidence needed |
  | --- | --- |
  | Purchase | Supplier party, supplier document number and date, and a document line reference distinct from the free-text source and import timestamp. |
  | Sale | External product/SKU if different from the pool, payment or capture ID, sale currency, and exact amounts per digital invoice line, including discount and tax when applicable. An order total alone does not identify the digital share of a mixed order. |
  | Settlement | [Intake and read contract](../CRATE_API.md#confirmed-settlement-allocation) for one confirmed same-currency payout line per capture, with exact gross, fees and net. [Explicit journal posting](../CRATE_API.md#explicit-settlement-posting) links to the original capture and writes net and fees atomically. Still open: real statement source, split/FX allocations and deployment acceptance. |
  | Refund and chargeback | Refunds use the stored original capture. [Confirmed chargeback intake](../CRATE_API.md#confirmed-chargeback-evidence) accepts provider-debited principal for the original capture and shares its refund cap. [Explicit Accounting posting](../CRATE_API.md#explicit-chargeback-posting) shares the refund journal cap. [Confirmed recovery evidence](../CRATE_API.md#confirmed-chargeback-recovery-evidence) is bounded by the original debited principal. Still open: real provider evidence, recovery journal posting and fee-only events. An issued key remains issued. |
  | Key exception | A disposition and timestamp for supplier revocation, replacement or quarantine, with the original and replacement unit IDs when applicable. Customer activation requires evidence from the issuer. |
  | Reconciliation | Effective transaction date distinct from journal posting time, linked entries by source event, and the posting or reversal outcome. |

  Accounting owns journal lines. Verified sale, settlement and refund evidence
  must come from the corresponding business owners or channel records. Missing
  amounts do not establish revenue or realized margin. Start with one verified
  sale or refund linked to a digital line. The native
  [Payment order port](../../rustok-payment/ports/src/order_read.rs) accepts an
  internal Order UUID and returns payment and refund data at order scope, not
  a digital-line allocation. Do not pass an external order ID as that UUID
  or apportion a mixed order from its total. Keep the external Digital Case
  profile independent of the native Order and Payment implementations.
  Magento supplies item-level amounts in the
  [invoice](https://developer.adobe.com/commerce/webapi/rest/tutorials/inventory/create-invoice)
  and refund details in the
  [credit memo](https://developer.adobe.com/commerce/webapi/rest/attributes).
  DigiSeller's [purchase details](https://my.digiseller.com/inside/api_general.asp?view=settings)
  and [seller account API](https://my.digiseller.com/inside/api_account.asp)
  provide distinct purchase and account evidence. Preserve the source amount
  and currency instrument and reconcile them before posting or conversion.
- Add native RusToK Commerce fulfillment using the same Digital Keys pools
  and stock history as external sales. Keep Product's digital admission
  guard until the following are wired and verified together.
  - Bind a native catalog variant to a Digital Keys pool and retain the
    selected pool for the order line. Checkout must account for shared
    stock, including concurrent Magento sales.
  - Issue from the vault using the committed paid Order and stable line
    IDs. Verify repeat processing, mixed carts, insufficient stock,
    payment failure and cancellation before issue.
  - Deliver to the buyer using the RusToK notification and email
    infrastructure. Verify retry after mail failure without allocating
    new keys. Durable order data, events and notification queues carry
    references and status only.
- Reconcile captured minor units against provider documents before admitting
  **financial** facts to Accounting. The owner inbox is not a journal and
  intentionally does not trigger a posting. Settlement intake checks exact
  line, time, currency and gross/fees/net arithmetic; it stores the first
  allocation and never uses an order total. SQLite and PostgreSQL cover
  replay, wrong tenant/client/store, conflicting amounts and reused payout
  lines. PostgreSQL also races duplicate and competing allocations. The
  intake does not yet have a live statement source and never creates a journal.
  A separate operator command posts one linked settlement. The Distribution
  fixture verifies exact net and fees, permission gates, missing-rule retry,
  journal detail and replay on SQLite and PostgreSQL.
  The manual linked-refund command
  is verified through the Distribution fixture on SQLite and PostgreSQL:
  permission gates, missing-rule retry, exact amount, replay, cumulative
  balance and incompatible storno. Chargeback evidence is stored separately;
  SQLite and PostgreSQL cover exact replay and the shared limit, and PostgreSQL
  races a refund against a chargeback. The operator posting shares the same
  limit independently in Accounting. The Distribution fixture verifies
  authorization, linked journal, rule retry, exact replay and a PostgreSQL
  race between the two posting types. Confirmed recovery intake separately
  stores provider credits and checks aggregate principal on the original
  chargeback. SQLite and PostgreSQL cover exact replay and mismatches;
  PostgreSQL also races competing partial recovery credits. The source
  intake neither reopens capture capacity nor posts a journal. Recovery
  posting and provider import remain open. The stock-cost queue handles
  receipts and issues; neither movement proves revenue, settlement or refund.
Existing SQLite and PostgreSQL posting fixtures use the real scheduler and
journal with controlled tenant settings. The [installed operator scenario](#installed-operator-scenario)
owns the remaining host check.

## Verification

For the two-profile pilot, run one end-to-end scenario from the workspace root.
It builds Core and Digital Case, starts a private PostgreSQL
cluster on loopback, checks the two registries across restart and exercises
import and issue while Accounting is disabled, re-enablement, one idempotent
journal posting and independent Flex and DigiSeller switches over the host APIs. It does
not use an existing database, contact Magento or launch the admin UI.

```sh
python3 scripts/verify/verify-digital-keys-pilot.py --pg-bin /path/to/postgresql/bin
```

Use Python 3.11+, OpenSSL and a non-root account with PostgreSQL binaries
matching the test environment. The test creates and removes its own cluster
and uses only generated credentials and synthetic stock.

- `cargo xtask module lint digital_key --embedded` for the stock manifest
- `cargo xtask module validate digital_key` with Digital Case as the active `modules.toml`
- `cargo check -p rustok-digital-key`
- `cargo test -p rustok-digital-key --lib`
- `cargo check -p rustok-digital-key-admin --features ssr`
- `cargo test -p rustok-digital-key-admin --lib`
- `cargo test -p rustok-distribution --lib --no-default-features --features mod-digital_key,mod-accounting digital_key_accounting_tests`
- `npm --prefix apps/next-admin run typecheck`
- `npm --prefix apps/next-admin run test:grid` mounts the Next.js workspace
  with simulated API responses and the English and Russian catalogs.
- `npm --prefix apps/next-admin run test:digital-key` checks the authenticated
  Next.js posting gateway and regression coverage for inventory and import routing.
- `RUSTOK_DIGITAL_KEYS_TEST_DATABASE_URL=<test database> cargo test -p rustok-digital-key --lib postgres_competing -- --ignored`
- `RUSTOK_DIGITAL_KEYS_TEST_DATABASE_URL=<disposable PostgreSQL database> cargo test -p rustok-digital-key --lib postgres_imports_and_delivery_matrix -- --ignored`
  verifies HTTP imports for XLSX, CSV and XML, the negative import cases,
  the operator inventory, payment intake, manual and automatic issue, repeat
  requests, tenant and app isolation, sales channel attribution, acknowledgement,
  analytics and issue cost.
- `RUSTOK_DIGITAL_KEYS_TEST_DATABASE_URL=<disposable PostgreSQL database> MAGENTO_PRODUCTKEYS_PATH=<path to Dart/Productkeys> cargo test -p rustok-digital-key --lib postgres_magento_client_over_https -- --ignored`
  runs the Magento PHP client over loopback HTTPS against the Digital Keys
  routes and PostgreSQL. Requires OpenSSL, Python 3 and PHP with cURL.
  `PHP_BIN` and `PHP_ARGS` can select an alternate PHP executable and options.
  The probe supplies fixture OAuth claims. Magento checkout, cron and SMTP
  still require a configured staging store.
- `cargo test --locked -p rustok-distribution --lib --no-default-features --features mod-digital_key,mod-accounting digital_key_accounting_tests`
  exercises the selected provider and the Digital Keys HTTP posting route,
  including rule lookup, rollback, replay, absence, tenant enablement and permissions.
- `RUSTOK_DIGITAL_KEYS_TEST_DATABASE_URL=<empty disposable PostgreSQL database> cargo test --locked -p rustok-distribution --lib --no-default-features --features mod-digital_key,mod-accounting postgres_posts_receipt_and_issue_through_tenant_rules_once -- --ignored`
  repeats the HTTP fixture with PostgreSQL migrations and races two posting
  requests for each operation. Each pair must return a single journal ID.
- `cargo check -p rustok-server --lib --no-default-features --features mod-flex,mod-accounting,mod-digital_key`
  verifies combined host wiring.
- Staging acceptance must exercise production authentication, migrations,
  failed and duplicate submission, and retry after a Magento cron restart.
