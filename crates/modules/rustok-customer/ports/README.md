# rustok-customer-ports

The Customer-owned read contract: implement or consume `CustomerReadPort` using the shared `rustok-api` context and errors. The package does not contain a provider, schema migrations, or database access. A runtime host selects and registers an `Arc<dyn CustomerReadPort>`; the embedded provider factory belongs to `rustok-customer`.


For the standard server, a deployment extension supplies exactly one typed
`Arc<dyn CustomerReadPort>` in its runtime registration hook. The host uses
that binding instead of the embedded reader. For an API-only build without the built-in
Customer runtime, omit `mod-customer` and select a matching deployment manifest.
The existing checkout migration history is still included.
