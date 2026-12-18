# rustok-customer-ports

The Customer-owned read contract: implement or consume `CustomerReadPort` using the shared `rustok-api` context and errors. The package does not contain a provider, schema migrations, or database access. A runtime host selects and registers an `Arc<dyn CustomerReadPort>`; the embedded provider factory belongs to `rustok-customer`.


For the standard server, a deployment extension supplies exactly one typed
`Arc<dyn CustomerReadPort>` in its runtime registration hook. The host uses
that binding instead of the embedded reader. For an API-only build without the built-in
Customer runtime, omit `mod-customer` and select a matching deployment manifest.
The existing checkout migration history is still included.

The server integration tests exercise Commerce's mounted REST routes and
its GraphQL buyer fields in an API-only build using a reader registered through
runtime extensions. No Customer table is created in the fixture. Both
transports refuse private reads when the provider is missing or returns a
foreign tenant; GraphQL also covers a different buyer user in the same tenant.
REST and GraphQL cart creation persist the externally resolved customer ID.
Neither writes a cart or falls back to guest identity if the reader is missing
or returns the wrong user.

```sh
cargo test --locked -p rustok-server --no-default-features \
  --features mod-commerce --test commerce_customer_provider_runtime
```

The Commerce checkout regression removes the Customer table from a disposable
fixture and selects an external buyer reader. It completes checkout with the
manual payment fixture, then checks the order and payment buyer IDs. Same-key
replay returns 404 if the reader maps the user to another buyer and 503 if it
is unavailable; neither response exposes the stored order or payment. Once
the original buyer is confirmed again, replay returns the same order and
payment without changing them or the checkout journal. The test does not call
a live payment provider or carrier.

```sh
cargo test --locked -p rustok-commerce --lib store_checkout_revalidates_external_customer_on_replay
```
