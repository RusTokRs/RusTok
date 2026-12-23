# rustok-security

Security Suite and Threat Protection module for RusToK

## Purpose
Provides sovereign Security domain capability for RusToK.

## Responsibility Zone
- Domain entities, state invariants and business rules for security
- Storage and transactional boundaries for security operations
- Authorized via the rustok-api permissions contract
- Default local quota and lockout adapters use Cache-owned non-evictable admission state.
  Saturation denies new rate-limit identities or reports admission unavailable for login,
  rather than discarding a live counter or lockout. Active deadlines use monotonic time.
  The local adapters do not claim cross-process or distributed enforcement; distributed
  deployments require an explicitly supplied port implementation.

## Entry points
- `SecurityModule` implementing `RusToKModule`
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
