# Digital Keys implementation plan

## Current state

The embedded native module owns encrypted stock, bounded file imports, invoice
intake, atomic approval or rejection, audited disclosure, and stock and issue
reporting. Its Magento adapter reads live pool counts, submits committed invoices, and sends
email from transient per-invoice disclosure followed by acknowledgement.
When Accounting is selected, an operator can post acquisition and issue
documents through tenant posting rules.

## FFA/FBA status

- FFA status: `not_started`. Headless operator API. No module-owned UI routes.
- FBA status: `not_started`. The current profile is embedded. The Magento
  HTTP adapter is an external integration.
- Owner: `digital_key`.

## Release and Data Rollback Readiness

- Runtime kind: Optional
- Rollback unit: Component
- Data boundary owner: `digital_key`.
- Native migrations: `m20261209_000001_create_digital_key_stock` (additive, pre-activation).
- Rollback eligibility: `DeniedMaintenanceOnly`. Disabling the optional
  feature preserves data. Destructive schema rollback is denied.
- Recovery invariants: retain the deployment keyring, fingerprint secret,
  acquisition history, invoice receipt identities, issue facts and audits
  when restoring a database. Reconcile issued keys against later receipts
  before returning a restored database to service.

## Remaining delivery work

- Verify host installation, role bootstrap, and Magento staging cutover with
  operator credentials and representative stock. Reconcile legacy history and
  verify which previously available keys must be replaced after the incident.
- Verify local mail infrastructure discards key-bearing request and message
  bodies. Test quarantine and acknowledgement recovery after interrupted delivery.
- Before a RusToK Commerce cutover, wire native paid Order and Digital Keys
  through owner contracts and verify the digital product admission policy.
  Accounting's general ledger remains a separate owner.
- Build equivalent Leptos and Next.js surfaces if adding an in-app operator UI.

## Verification

- `cargo xtask module lint digital_key`
- `cargo xtask module validate digital_key`
- `cargo check -p rustok-digital-key`
- `cargo test -p rustok-digital-key --lib`
- `RUSTOK_DIGITAL_KEYS_TEST_DATABASE_URL=<test database> cargo test -p rustok-digital-key --lib postgres_competing -- --ignored`
- `cargo test -p rustok-distribution --lib --features mod-digital_key,mod-accounting digital_key_accounting`
  exercises configured receipt and issue postings and repeat requests.
- `cargo check -p rustok-server --lib --no-default-features --features mod-flex,mod-accounting,mod-digital_key`
  verifies combined host wiring.
- Staging acceptance must exercise production authentication, migrations,
  failed and duplicate submission, and retry after a Magento cron restart.
