# Digital Keys operator setup

## Host setup

1. Build the RusToK host with the `mod-digital_key` feature and include
   `digital_key` in the active composition. Apply the platform migrations
   and enable the module for the intended tenant.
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
3. Grant direct operator permissions according to duties. Fresh tenant
   super administrators inherit the resource through platform RBAC bootstrap.
   Existing tenants require an authorized operator to provision the new
   resource through the RBAC owner. Create a tenant Service app in
   [App Connections](../../../../docs/guides/connect-external-apps.md) with
   `client_credentials`, and grant only `digital_keys:create` as both scope and
   permission. Bind the app to the store's tenant HTTPS origin. Rotate the
   secret on the same app to preserve invoice replay identity.

## Receiving stock

Use a direct operator access token through the Authorization header. Send
raw file bytes. Record one receiving location, source reference, pool and
unit cost per batch. A retry sends the same UUID and metadata.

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
3. An operator with disclosure authority calls
   `POST /api/digital-keys/invoices/{id}/disclose` for an approved receipt and
   uses a trusted delivery channel. Keep the response out of browser caches,
   logs, shared files and Magento. Disclosure is audited. The invoice detail
   carries aggregated acquisition batches, issue times and unit costs.

## Historical cutover

Inventory imports are for verified available units. Split legacy exports by
pool, verify exposure and supplier eligibility, and reconcile supplier
documents before importing. Keep historical issued rows separate so they
cannot be issued again. Legacy tables, backups, order emails, and media
uploads require their own incident reconciliation. The stock importer never
reads or removes Magento records.

[API contract](../CRATE_API.md) · [Verification status](./implementation-plan.md)
