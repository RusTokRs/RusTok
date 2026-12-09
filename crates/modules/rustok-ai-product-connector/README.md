# rustok-ai-product-connector

The optional native connector gives AI a restricted view of a selected Product
card and a localized-copy writer. Neither owner runtime depends on the other.
Reviewed native membership includes the connector only with both owners selected.

The connector uses the host-selected Product service. A compatible read and
command profile is required for copy so the revision is tracked by the same
authority. Copy preserves other locales, forwards the predecessor revision and
existing idempotency key, and cannot ask to mutate attributes, price, publication
status, or other non-copy fields. Attribute suggestions remain advisory.

## Known Limitations / Pending Implementation

- The connector creates no provider or data store. Remote Product uses the
  existing host-selected deployment pair, not a connector-owned transport.
- Module policy is checked before generation and again before writes, not held
  across provider execution.
- Source composition is not release adoption or deployment of a running host.

See [the owner contract](./CRATE_API.md) and [implementation plan](./docs/implementation-plan.md).
