# rustok-party

Counterparty & Legal Entities capability module for RusToK

## Purpose
Provides sovereign Counterparty & Legal Entities domain capability for RusToK.

## Responsibility Zone
- Domain entities, state invariants and business rules for party
- Storage and transactional boundaries for party operations
- Authorized via `rustok-api` permissions

## Entry points
- `PartyModule` implementing `RusToKModule`
- Domain services in `services`
- Domain event descriptors in `events`. Publication through Events is pending.
- Capability integration seams in `integrations`

## Interactions
- Search index projections via `rustok-core` search integration
- Multi-language translation targets via `rustok-translation-targets`

## Docs
- [Public Contract Reference (CRATE_API.md)](./CRATE_API.md)
- [Module Architecture Contract](./docs/README.md)
- [Implementation Plan](./docs/implementation-plan.md)
