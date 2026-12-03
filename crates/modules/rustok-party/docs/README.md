# Counterparty & Legal Entities Module Architecture Contract

## Purpose
The `party` module provides canonical Counterparty & Legal Entities domain functionality for RusToK.

## Responsibility Zone
- Sovereign domain model and persistence for party
- Domain event descriptors for future transactional publication through Events
- RBAC permissions guard: `party:read`, `party:write`, `party:admin`

## Integration
- Core runtime registration in `apps/server` via `RusToKModule`
- Delivery will use the platform Events profile once the module wires its event descriptors
- Full-text search discovery projection via `rustok-core`
- Client surfaces in `admin/` and `storefront/`

## Verification
- Unit tests: `cargo test -p rustok-party --lib`
- Module contract verification: `cargo xtask module validate party`

## Related Documents
- [Implementation Plan](./implementation-plan.md)
- [Module Platform Overview](../README.md)
- [Crate API Reference](../CRATE_API.md)
- [Backend Implementation Guide](../../../../docs/backend/module-backend-implementation.md)

## Related Documentation
- Documentation maps and registry contracts are centralized in `docs/modules/`.
