# rustok-customer-ports

The Customer-owned read contract: implement or consume `CustomerReadPort` using the shared `rustok-api` context and errors. The package does not contain a provider, schema migrations, or database access. A runtime host selects and registers an `Arc<dyn CustomerReadPort>`; the embedded provider factory belongs to `rustok-customer`.
