# RusToK Profiles CLI

For full public interface and operational contract definitions, see [CRATE_API.md](CRATE_API.md).

Operational command adapters for the Profiles module.

## Responsibilities

- Parse profile maintenance commands.
- Invoke Profiles owner services with authenticated runtime context.
- Return structured results without duplicating profile policy.

## Interactions

The CLI host validates `--tenant-id` and supplies a resolved `CommandWorkspace`
before backfill starts. The adapter binds storage once and uses the workspace
default locale for new profiles. Existing report field names are preserved. Customer enrichment
is an optional host-provided `CustomerReadPort`: a Content command uses the
Auth name and workspace default locale without querying a nonexistent Customer
schema. A selected provider's error fails the command; it is not treated as
absence. The full CLI registry attaches the canonical Customer provider unless
the host already supplied one. Backfill writes use the host Events publisher when supplied, the admitted PostgreSQL
journal on standalone Iggy installations, or local Outbox before journal
initialization. Dry runs only read from the owners.

## Entry points

- `src/lib.rs` — command registration and dispatch.

See the [Profiles documentation](../docs/README.md) and the [module documentation map](../../../../docs/modules/_index.md).
