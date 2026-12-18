# rustok-customer-ports

The Customer-owned read contract: implement or consume `CustomerReadPort` using the shared `rustok-api` context and errors. The package does not contain a provider, schema migrations, or database access. A runtime host selects and registers an `Arc<dyn CustomerReadPort>`; the embedded provider factory belongs to `rustok-customer`.


For the standard server, a deployment extension supplies exactly one typed
`Arc<dyn CustomerReadPort>` in its runtime registration hook. The host uses
that binding instead of the embedded reader. For an API-only build without the built-in
Customer runtime, omit `mod-customer` and select a matching deployment manifest.
The existing checkout migration history is still included.

The server integration test mounts Commerce's REST routes in an API-only
build and exercises a Buyer reader registered through runtime extensions,
with no Customer tables in its fixture. It also verifies that private
requests fail closed when the provider is missing or returns another tenant.

```sh
cargo test --locked -p rustok-server --no-default-features \
  --features mod-commerce --test commerce_customer_provider_runtime
```
