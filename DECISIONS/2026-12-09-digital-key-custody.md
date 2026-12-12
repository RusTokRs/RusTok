# Digital key custody and external invoice intake

- Date: 2026-12-09
- Decision status: Accepted
- Implementation status: In progress
- Owners: Digital Keys and Commerce
- Extends: [Owner-Local Operations](./2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md), [Accounting Architecture](./2026-10-12-atomic-crm-erp-accounting-architecture.md)
- Supersedes: None
- Superseded by: None

## Context

Magento duplicated digital product keys in an inventory table and order items.
The store continues to sell digital products and send buyer emails during the
transition. An incident makes durable storage of key material in Magento
unacceptable and requires explicit control of who can trigger stock issuance.

## Decision

Digital Keys is an opt-in embedded native module. Magento submits committed
paid-invoice facts, reads live pool counts and requests only the keys assigned
to its own invoice. It renders and sends email with those keys in memory and
acknowledges successful handoff. Magento retains the receipt and delivery
outcome. Admission is bound to the tenant OAuth app, store ID and allowed pools.

Digiseller uses a separately deployed Supplier API adapter and its own
OAuth app. The adapter verifies the seller's paid invoice before asking
Digital Keys for an assignment. A receipt lookup by external invoice ID
uses the same app, store and pool boundaries as disclosure. Digiseller's
response is retriable and provides no delivery acknowledgement to RusToK.

## Sources of truth and ownership

Digital Keys owns encrypted keys, acquisition batches, stock and issue facts.
Magento owns external invoices and customer notification. Accounting owns
the chart, posting rules and journal across domains. Flex owns definitions
and validation for configured custom fields. Accounting owns attached
values for its own documents. Inventory facts and quantities remain with
Digital Keys during the external-store phase.

## Invariants

A unit is assigned once. An acquisition batch carries the source, location,
pool and unit cost in one currency. Issue fixes the timestamp, invoice line
and acquisition basis. Use FIFO within each pool. The tenant, OAuth client
ID and invoice ID identify a single normalized receipt. Acknowledgement
requires an audited service disclosure and closes Magento access for that receipt.

## Non-goals

The bridge does not replace Magento checkout or payment. This owner does not
introduce a general ledger, standalone service, or native Commerce payment
and customer delivery flow.

## Data, transaction, and concurrency boundary

Acquisition and approval commit with all affected units. Insufficient stock
fails the whole approval. Disclosure audit and the first service disclosure
commit before cleartext leaves RusToK. Acknowledgement serializes on the same
receipt. AES-GCM binds ciphertext to tenant, batch, and unit. Keyed
fingerprints support tenant-wide deduplication.

## Context dimensions

A dedicated OAuth service app receives distinct intake, stock read and
delivery scopes. Its deployment binding contains the external store ID,
allowed pools and an optional operator-configured sales channel label. Digital
Keys records the label on the first successful invoice intake and uses it
with the existing store and order references in the operator inventory.
Retries retain the original label. Receipts without a recorded label retain
unknown channel attribution. Direct users have separately assigned operator permissions.
Stock metadata, import and fulfillment permissions are separate from plaintext
access. `digital_key_secrets:read` is a distinct resource grant and applies to
both direct invoice recovery and single-unit inspection. A direct stock
inspection also requires `digital_keys:read`. Supply and delivery OAuth apps
retain their invoice-scoped permissions. Stock list responses contain only
metadata and an authorization hint. An explicit single-unit request commits
the operator, unit, tenant and time before returning plaintext with no-store
headers. The operator screens start masked and fetch one value on demand.
Existing tenants receive the new grant on the protected Super Admin role
through an RBAC-owned migration. Other roles receive secret access through
explicit delegation under the existing authority ceiling.
External clients may attach a verified payment timestamp to the invoice.
Digital Keys preserves the first supplied value. It records allocation,
disclosure and handoff acknowledgement separately from the external payment.
Operator approval is the default. An explicit trusted binding enables
issuance from Magento's paid-invoice assertion, which grants the store
authority over enrolled stock. Timestamps use UTC and monetary amounts use
integer minor units in the acquisition currency.

## Events and projections

Stock and cost reports query owner data. Magento's analytics module reads
aggregate receipts and availability for its bound pools and aggregate
issues for its own app and store. Accounting receives an explicitly authorized request to post the immutable
stock document. Its tenant posting rule resolves the debit and credit
accounts. It applies the stock document identity as the stable retry key.
Automated durable posting remains a separate integration. Key material
never belongs in accounting documents or Events.

## Failure semantics

Unknown supplier formats and replay mismatches fail without partial writes.
A lost Magento response is retried under the existing invoice identity.
An ambiguous mail result remains quarantined for reconciliation with the
mailer. An acknowledgement retry does not fetch keys again or resend mail.

## Migration and cutover

Upgrade the existing Magento keys and analytics modules together. Reconcile available stock, old order-item
copies and public-media imports separately. Issued units must never enter
available stock. Retire old key storage only after authorized reconciliation.
Magento mail deployment must avoid durable local message copies and body logging.

## Alternatives considered

Letting Magento keep an encrypted local key stock would leave custody and
decryption authority in the same incident boundary. A direct-from-RusToK
buyer portal would replace the current Magento notification workflow.

## Verification

Exercise leading-zero imports, duplicate and invalid inputs, competing issue
commands, insufficient inventory rollback, replay, tenant scope and the split
between service and operator access. Verify Magento mail and live stock on a
staging shop before switching the invoice intake source.

## Consequences

The live stock count comes from RusToK. Magento keeps no inventory of keys
and cannot read another service app's receipts. A trusted auto-issue
configuration makes the bound Magento app a payment and recipient trust source
for its allowed pools. Operators can use the manual approval default when that
trust is unsuitable.
