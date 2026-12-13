# Digital Keys operator setup

## Purpose

Store digital keys and reconcile acquisition, issue and delivery through the
embedded RusToK owner.

## Responsibility Zone

RusToK stores stock and cost data and enforces tenant and invoice scope.
Magento sells and sends emails using only the per-invoice delivery response.

## Integration

## Host setup

1. For the Digital Case installation, use
   [modules.digital-case.toml](../../../../modules.digital-case.toml).
   It selects the thirteen Core owners plus Digital Keys, Accounting, Flex, Media and the DigiSeller adapter,
   with external Next.js Admin and no embedded storefront. The existing
   Distribution binds Accounting's document posting provider when both owners
   are present. Magento connects as a separately configured external client.
   The stock Cargo build does not include Digital Keys. From the workspace root:

   ```sh
   export RUSTOK_MODULES_MANIFEST="$PWD/modules.digital-case.toml"
   features=$(cargo run --locked -q -p rustok-manifest --bin rustok-release-composition -- \
     server "$RUSTOK_MODULES_MANIFEST" apps/server/Cargo.toml) &&
   cargo build --locked -p rustok-server --bin rustok-server --release \
     --no-default-features --features "$features"
   ```

   DigiSeller is included in Digital Case, not a separate profile. Follow its
   [tenant binding instructions](../../rustok-digiseller-connector/README.md) to use it,
   or disable it for the tenant without rebuilding.

   Apply the platform migrations and configure the target tenant and external
   Admin. A feature plan alone does not install or start a deployment.
2. Provision distinct random 32-byte values encoded as 64 hex characters
   through the deployment secret provider. The process must have access to
   the values. Example keyring **references**:

   ```json
   {
     "active": "custody-2026",
     "encryption": {
       "custody-2026": {"resolver": "env", "key": "DIGITAL_KEYS_ENCRYPTION_HEX"}
     },
     "fingerprint": {"resolver": "env", "key": "DIGITAL_KEYS_FINGERPRINT_HEX"}
   }
   ```

   Set `RUSTOK_DIGITAL_KEY_KEYRING` to this JSON. Keep historical encryption
   references and their original values when changing the active ID. The
   fingerprint secret is stable across imports and restarts. Changing it
   requires explicit migration of stored fingerprints. Keep key material
   outside file imports, database dumps and Magento. Without a configured
   keyring, imports and disclosures fail closed.
3. Grant direct operator permissions according to duties. A new tenant's
   Super Admin role receives the built-in Digital Keys grants from RBAC.
   Create a tenant Service app in
   [App Connections](../../../../docs/guides/connect-external-apps.md) with
   `client_credentials` and grant `digital_keys:create`, `digital_keys:read`
   and `digital_keys:resolve` as scopes and permissions. Bind the app to the
   tenant HTTPS origin and use its OAuth client ID as the object key in
   `RUSTOK_DIGITAL_KEY_STORES`:

   ```json
   {
     "00000000-0000-4000-8000-000000000001": {
       "store_id": "1",
       "sales_channel": "Magento",
       "pools": ["SKU-POOL"],
       "issue_on_delivery": false
     }
   }
   ```

   The UUID is an illustration. Rotate the secret on the same app to preserve
   invoice replay identity. Configure `issue_on_delivery: true` only when
   the rebuilt Magento installation is trusted to assert payment and the
   buyer for its enrolled pools.

   Set `sales_channel` on each binding to the label operators should see
   for that integration, for example `Magento`, `Digiseller`, or a custom
   channel name. The first accepted invoice captures that label. Changing
   the configuration applies to new invoices. Older receipts without a
   captured value show an unknown channel and keep their store and order IDs.

## Magento 2 configuration

Install the updated `Dart_Productkeys` in the existing Magento module
directory. It uses the original store configuration and template IDs. In
Magento, select the store view under **Stores → Configuration → Dart →
Product Keys** and enter its tenant HTTPS address, OAuth client ID and
secret, and UTC cutover time in **RusToK Connection**. The original product attribute `productkey_pool` selects the RusToK pool.
An empty attribute falls back to the invoiced SKU. The OAuth app's RusToK
binding authorizes those pool codes. Magento discovers the app's pool
balances with `POST /api/digital-keys/availability` and body `{}`.

The Magento `Dart_ProductkeysAnalytics` grid uses
`POST /api/digital-keys/pool-report` with that store's read scope. It
reports receipts during the chosen period, issues for the store and the
live balance of each authorized pool. Use the store filter to switch the
OAuth binding. Shared pool balances describe the whole pool.

## Digiseller configuration

The [standalone Digiseller adapter](../../../../apps/digiseller/README.md)
verifies signed supplier callbacks and the invoice state in Digiseller.
Give it a dedicated Service app and bind its store ID and pools separately
from Magento. The adapter uses invoice lookup and audited disclosure to
return the same assignments on retry.

## Receiving stock

Open **Digital keys** in either admin client. Both the inventory and the order
queue use the platform Grid and load pages from RusToK. Each inventory row
shows one unit’s internal ID, pool, status, supplier or document reference,
location, receipt date and acquisition cost. Issued units also show their allocation
timestamp in UTC, sales channel, external store and order ID. The allocation
timestamp records the moment RusToK assigned the unit to its invoice. Filter
by exact pool code, sales channel and an inclusive range of UTC issue dates.
Expand **Batch and activity** in the source column for batch, invoice and
actor IDs.
After a successful receipt the list opens that batch. Use **All keys** to
return to the whole inventory.

Open **Orders and handoff** for accepted invoices, including those still
awaiting issue. The payment timestamp comes from the external system.
The handoff status records waiting for pickup, connector retrieval and
explicit confirmation. Magento confirms its mail handoff. Digiseller's
retrieval remains visible while its external delivery is unconfirmed in RusToK.
Select the invoice number to review the store and all pool quantities.
For a pending request, operators with `digital_keys:execute` can choose
**Issue keys** or reject the request, then confirm. Successful decisions
refresh the queue and inventory. An insufficient pool leaves the invoice
pending without a partial allocation. Approving an invoice does not reveal
any key to the operator.

Choose **Add keys** to enter one key per line, or **Import file** to select a
CSV, XLSX or XML file. Under **Download template**, choose the supplier's
format and replace the example key before uploading. Set the pool, source
reference, receiving location,
currency and unit cost once per batch. For Magento, use the product's
`productkey_pool` value, or its exact SKU when that attribute is unset. The
code also needs to be authorized for the store's OAuth app. The table uses
internal unit IDs. Cleartext delivery requires a scoped invoice and an audit
record.

The inventory requires `digital_keys:read`. Receiving new stock also requires
`digital_keys:update`.

### Stock access and code visibility

In **Access Control**, grant the warehouse role `digital_keys:read` and
`digital_keys:update`. Add `digital_keys:execute` if the role approves or
rejects allocations. This role sees masked codes and can upload a file. Its
browser shows the filename and the import outcome. The original supplier file
still contains the keys.

Grant `digital_key_secrets:read` separately to operators who may see raw code
values. The list starts masked for every role. **Reveal code** opens one unit
for an authorized operator, and closing the dialog clears it from the view.
The owner records the operator, unit and time for every successful reveal.
Direct recovery from an invoice also requires the secret-access grant along
with `digital_keys:resolve`. Existing tenant grants under `digital_keys` cover
stock operations. The RBAC upgrade grants `digital_key_secrets:manage` to the
protected Super Admin role. An authorized administrator can grant
`digital_key_secrets:read` to the viewer role. Connector delivery follows its
invoice and OAuth permissions.

### Receiving through the API

Use a direct operator access token through the Authorization header. Send
raw file bytes. Record one receiving location, source reference, pool and
unit cost per batch. A retry sends the same UUID and metadata.
Download the example with `GET /api/digital-keys/imports/template/{format}`,
where the format is `csv`, `xlsx` or `xml`. This requires the same operator
permission as receiving stock.

```bash
curl --fail-with-body --request POST \
  --header "Authorization: Bearer ${OPERATOR_ACCESS_TOKEN}" \
  --header "Content-Type: application/octet-stream" \
  --data-binary @delivery.xlsx \
  "${RUSTOK_ORIGIN}/api/digital-keys/imports?id=${BATCH_UUID}&format=xlsx&source=Supplier-PO-177&location=Digital-Warehouse&pool=SKU-POOL&currency=USD&unit_cost=12.50"
```

The file can contain up to 1,000 units and 2 MiB. Use a single XLSX worksheet
with a text column named `product_key`. Keep keys as text before entering them
so leading zeroes survive. Formulas and numeric key cells are rejected. For
CSV and XLSX, the historical header `type,sku,product_key` also works if every
SKU matches the batch pool. Save binary `.xls` workbooks as `.xlsx` before
uploading. The supported UTF-8 XML document has one `keys` root and one
`key` element per unit:

```xml
<keys>
  <key>000-DEMO-KEY</key>
</keys>
```

Use `GET /api/digital-keys/stock?pool=SKU-POOL` to see receiving history,
current available units and cost of issues by acquisition batch. Cost fields
are in the currency's minor units. Keep totals separate by currency.

## Verifying and issuing an invoice

1. List receipts with `GET /api/digital-keys/invoices`. Open a receipt with
   `GET /api/digital-keys/invoices/{id}`.
2. Verify payment, order details and buyer identity through trusted sources
   outside Magento. Approve with `POST /api/digital-keys/invoices/{id}/approve`.
   Use `POST /api/digital-keys/invoices/{id}/reject` for a rejected request.
3. Magento fetches only its own approved invoice keys, renders the buyer
   email in memory and acknowledges the handoff. Until acknowledgement it
   can fetch the same assigned keys again after a confirmed pre-send failure.
   Magento's `Dart_Productkeys` module quarantines uncertain mail sends. An operator can call
   the separate `disclose` route for audited recovery with direct authority.
4. Use the invoice detail for aggregated acquisition batches, issue times,
   delivery acknowledgement and unit costs.

## Posting stock documents in Accounting

Enable Accounting in the same deployment and tenant. In Accounting, configure
the account chart and posting rules for document type `digital_key` and
operations `receive` and `issue`. The accounts come from tenant configuration.
Use `POST /api/digital-keys/accounting/receive/{batch-id}` for a supplier batch
and `POST /api/digital-keys/accounting/issue/{invoice-id}` for assigned units.
The request has no amount or account fields. RusToK loads the original cost
and posts the nonzero amounts by currency. Retrying the same URL returns the
existing journal UUID. An operator with `digital_keys:execute` and
`accounting:update` can also use **Post stock movement** in either admin
client after an import or issue. Choose **Stock receipt** and enter the batch
ID, or choose **Write off cost of issued keys** and enter the issue receipt
ID. Both IDs are in **Batch and activity** for the inventory row, alongside
the original external invoice and invoice line IDs. The form returns the
Accounting journal ID. Posting is available with Accounting enabled.

Stock receipt and import take the operator from the authenticated session.
The inventory records that user once for the whole batch. A posted movement
identifies the operator who first completed it. A retry by another manager
returns the same journal entry with its original initiator.

## Accounting workspace

Enable Digital Keys and Accounting for the tenant. Expand **Digital key
accounting** below the inventory. The journal lists posted movements and
supports search by journal number, batch ID or issue receipt ID. Enable Flex
to open and edit a selected document's configurable fields.

Both clients read `GET /api/digital-keys/workspace` on entry, window focus
and **Refresh**. After changing a module or a role, return to the tab or
select **Refresh**. The Accounting section loads on first open. Inventory queries and receiving
are available through Digital Keys independently of that section.
With Accounting disabled for the tenant, both clients hide the Accounting
journal and posting controls. With Flex disabled, they hide only the
annotation controls. These availability changes preserve saved journal data
and annotations for authorized use after re-enable. Stock receipt and issue
remain Digital Keys operations. Currency and unit cost are acquisition facts
and stay visible with Accounting disabled. [Optional integration UI contract](../../../../docs/UI/module-package-architecture.md#optional-integrations-inside-module-editors)

The inventory trace and accounting author details resolve user display names
through the tenant's Auth directory. The current user can resolve their own
name. Viewing another user's name requires `users:read`. If the name is
unavailable, the record retains its user ID. Flex annotations show their latest
editor separately from the person responsible for the immutable posting.

Use **Add field** for shared text, whole number and yes/no fields.
For translated text, select **Separate text for each language** at creation.
The editor loads the preferred language with fallback. Saving writes only
changed values, using the active language for localized fields. Switch
languages after saving to edit the other translation. A definition
applies across Accounting documents. Use **Required** when the value must be
present when annotations are saved. Enter the values for the selected journal
and click **Save fields**. Store supplier references and other operational
metadata here. The posting rules for receipt and issue determine the accounts,
and Digital Keys supplies the acquisition cost. Configurable field values
remain separate from journal postings.

The journal requires `accounting:read`. Opening annotations requires the
`flex_schemas:list` and `flex_entries:read` grants. Creating a field requires `accounting:manage` and
`flex_schemas:create`. Saving values requires `accounting:update` and
`flex_entries:update`. Post the stock movement before editing its fields.

## Historical cutover

Inventory imports are for verified available units. Split legacy exports by
pool, verify exposure and supplier eligibility, and reconcile supplier
documents before importing. Keep historical issued rows separate so they
cannot be issued again. Legacy tables, backups, order emails, and media
uploads require their own incident reconciliation. The stock importer never
reads or removes Magento records.

## Verification

Run the module lint, publish-metadata validation and scoped Rust tests.
Use an isolated Magento instance to verify checkout invoice persistence,
configuration, mail transport and failure recovery before cutover.

## Related Documentation

- [API contract](../CRATE_API.md)
- [Verification status](./implementation-plan.md)
