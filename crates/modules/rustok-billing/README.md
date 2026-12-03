# rustok-billing

B2B Billing & Settlements capability module for RusToK

## Purpose
Provides sovereign B2B Billing & Settlements domain capability for RusToK.

## Responsibility Zone
- Domain entities, state invariants and business rules for billing
- Storage and transactional boundaries for billing operations
- Authorized via `rustok-api` permissions

## Entry points
- `BillingModule` implementing `RusToKModule`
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
