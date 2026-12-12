# Digiseller adapter

The protocol implementation lives in the [DigiSeller Connector](../../crates/modules/rustok-digiseller-connector/README.md).
Keep this compatibility launcher until the native RusToK path passes cutover verification.

The standalone `rustok-digiseller` process implements the JSON and UTF-8 XML
[Digiseller Supplier API](https://my.digiseller.com/inside/api_supplier.asp).
It verifies supplier signatures and confirms the invoice payment, product and
quantity with the [seller API](https://my.digiseller.com/inside/api_general.asp).
It authenticates to Digital Keys through a dedicated OAuth Service app. RusToK
owns inventory, assignments and disclosure history. The adapter has no database.
Run one independently configured instance per seller and RusToK store binding.

## Configure

1. Deploy RusToK with Digital Keys and the invoice lookup API. Create a tenant
   [Service app](../../docs/guides/connect-external-apps.md) with
   `client_credentials`. Grant `digital_keys:read`, `digital_keys:create` and
   `digital_keys:resolve` as scopes and permissions. Bind its OAuth client ID
   in `RUSTOK_DIGITAL_KEY_STORES` to a store ID such as `digiseller:70` and the
   mapped pool codes. Set `sales_channel: "Digiseller"` on the binding to
   record the channel on new invoices. Choose `issue_on_delivery: true` for automatic allocation
   after the adapter's verified payment, or leave it off for operator approval.
2. In the Digiseller seller cabinet create an API key with invoice details
   permission. Configure the Supplier API own key. Use separate secrets for
   Digiseller seller access, supplier signatures and RusToK OAuth.
3. Set the adapter's environment. Supply secrets via the deployment's secret
   store. Keep the same app identity when rotating the RusToK client secret.

| Setting | Value |
| --- | --- |
| `RUSTOK_ORIGIN` | HTTPS origin of the RusToK tenant |
| `RUSTOK_CLIENT_ID` | Client ID of the tenant Service app |
| `RUSTOK_CLIENT_SECRET` | Service app secret |
| `RUSTOK_STORE_ID` | Store ID in that app's Digital Keys binding |
| `DIGISELLER_SELLER_ID` | Digiseller account ID |
| `DIGISELLER_SELLER_API_KEY` | Digiseller seller API key with invoice details access |
| `DIGISELLER_SUPPLIER_KEY` | Supplier API own key used to verify callbacks |
| `DIGISELLER_PAYMENT_TIME_OFFSET` | Optional confirmed UTC offset for zone-less seller `date_pay` values, for example `+03:00` |
| `DIGISELLER_PRODUCTS` | Map from signed supplier product identifiers to marketplace product IDs and vault pools |
| `DIGISELLER_BIND` | Private listen address. Defaults to `127.0.0.1:8080`. |

For example, set `DIGISELLER_PRODUCTS` to this JSON:

```json
{
  "GAME-EU": {"product_id": 123456, "pool": "GAME-EU", "quantity": "single"},
  "LICENSE-TEAM": {"product_id": 789012, "pool": "LICENSE-TEAM", "quantity": "invoice"}
}
```

`single` is the default for fixed-price products. Use `invoice` when the
Digiseller invoice contains the authoritative unit count. Counts must be whole
units from 1 through 500. Use dedicated Digiseller products for separate pools.
Callback options are outside the supplier signature and do not select a pool
or quantity.

The adapter passes a verified seller payment date when the timestamp includes
an offset or the deployment supplies the correct offset. Deploy the RusToK
payment timestamp support before upgrading the adapter.

## Run and connect

```bash
cargo build -p rustok-digiseller --release
./target/release/rustok-digiseller
```

Publish the adapter behind HTTPS. In the Digiseller
[product form settings](https://my.digiseller.com/inside/api_content.asp),
set `address` to `https://<adapter-host>/supplier/order` and
`url_for_quantity` to `https://<adapter-host>/supplier/stock`. Select JSON
or XML with UTF-8 and enable `answer` so Digiseller delivers the response's
`goods` to the buyer. Allow multiple units only for products configured to
read the unit count from the verified invoice.

`GET /healthz` checks process liveness. Disable request and response payload
capture and caching on the order route. The authorized `goods` response
contains the buyer's keys.

## Delivery and recovery

The supplier stock check returns the current pool balance. Stock allocation is
atomic in RusToK when the verified paid invoice is approved. The check itself
does not reserve stock.

RusToK stores one receipt per service app and invoice. The adapter looks up
that receipt before submitting and returns the same assigned keys when
Digiseller repeats a callback. If Digiseller reports that the goods were
already delivered, the adapter requires a previously issued RusToK receipt
before returning keys. Keep existing product identifiers and
previously issued pools authorized while retries may still arrive. The first
response does not acknowledge delivery in RusToK because Digiseller may have
lost it. Digiseller continues to own delivery to the buyer. An unapproved
invoice, payment confirmation in progress or insufficient stock yields a
response without goods so Digiseller can retry. Upstream failures return an
HTTP error.

Before switching an existing supplier URL, reconcile pending invoices and
coordinate the supplier secret change. Verify a paid order, its duplicate
callback, an out-of-stock order and the actual buyer delivery on staging.
