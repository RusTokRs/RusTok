# Digital Keys implementation plan

## Current state

The embedded native module owns encrypted stock, bounded file imports, invoice
intake, atomic approval or rejection, audited disclosure, and stock and issue
reporting. Its Magento adapter reads live pool counts, submits committed invoices, and sends
email from transient per-invoice disclosure followed by acknowledgement.
Issued units show the store binding's recorded sales channel and the external
store and order in both operator inventory views.
When Accounting is selected, an operator can post acquisition and issue
documents through tenant posting rules.

## FFA/FBA status

- FFA status: `in_progress`. Leptos and Next.js both expose inventory, manual
  entry, file imports and the Accounting workspace. Inventory uses the owner
  HTTP API. The Leptos Accounting transport is in single-adapter state,
  GraphQL, native parity plan pending.
- FBA status: `not_started`. The current profile is embedded. The Magento
  HTTP adapter is an external integration.
- Owner: `digital_key`.

## Release and Data Rollback Readiness

- Runtime kind: Optional
- Rollback unit: Component
- Data boundary owner: `digital_key`.
- Native migrations: `m20261209_000001_create_digital_key_stock`,
  `m20261210_000001_add_invoice_sales_channel` and
  `m20261210_000002_add_invoice_paid_at` (additive, pre-activation).
- Rollback eligibility: `DeniedMaintenanceOnly`. Disabling the optional
  feature preserves data. Destructive schema rollback is denied.
- Recovery invariants: retain the deployment keyring, fingerprint secret,
  acquisition history, invoice receipt identities, issue facts and audits
  when restoring a database. Reconcile issued keys against later receipts
  before returning a restored database to service.

## Remaining delivery work

- Reconcile externally settled revenue, gateway fees and refunds through
  their accounting owners. Invoice totals and allocation cost alone do not
  establish realized margin, especially for mixed orders or different currencies.
- Verify host installation, role bootstrap, and Magento staging cutover with
  operator credentials and representative stock. Reconcile legacy history and
  verify which previously available keys must be replaced after the incident.
- Verify local mail infrastructure discards key-bearing request and message
  bodies. Test quarantine and acknowledgement recovery after interrupted delivery.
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
- Extend the Accounting workspace to post eligible receipts and issues from
  the UI. The posting endpoints are available through the operator API.

## Verification

- `cargo xtask module lint digital_key`
- `cargo xtask module validate digital_key`
- `cargo check -p rustok-digital-key`
- `cargo test -p rustok-digital-key --lib`
- `cargo check -p rustok-digital-key-admin --features ssr`
- `cargo test -p rustok-digital-key-admin --lib`
- `npm --prefix apps/next-admin run typecheck`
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
- `cargo test -p rustok-distribution --lib --features mod-digital_key,mod-accounting digital_key_accounting`
  exercises configured receipt and issue postings and repeat requests.
- `cargo check -p rustok-server --lib --no-default-features --features mod-flex,mod-accounting,mod-digital_key`
  verifies combined host wiring.
- Staging acceptance must exercise production authentication, migrations,
  failed and duplicate submission, and retry after a Magento cron restart.
