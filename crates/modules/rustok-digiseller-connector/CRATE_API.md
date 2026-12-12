# rustok-digiseller-connector / CRATE_API

## Role
Optional DigiSeller adapter for Digital Keys. No business API is published yet.

## Public surface
- `DigisellerConnectorModule`: module metadata and runtime registration.
- `src/lib.rs` is a thin facade. There are no public persistence entities.

## Primary entry points
- `DigisellerConnectorModule` from `src/module.rs`.

## Platform Capability Bindings
- Runtime module registration through `RusToKModule`.
- `MigrationSource` returns no migrations because no owner schema exists.

## Domain Collaborations
- None. External capabilities are not declared speculatively.

## Minimum Contract Set

### Input DTOs/Commands
- Not implemented. No create/update/delete commands are advertised.

### Domain Invariants
- Not implemented until the business aggregate is specified.

### Events / Outbox Side Effects
- None. There are no state-changing operations.

### Errors / Failure Codes
- No business error contract exists yet. No transport is exposed.
