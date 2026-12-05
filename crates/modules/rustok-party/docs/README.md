# Counterparty & Legal Entities Module Architecture Contract

## Purpose
The `party` module provides canonical Counterparty & Legal Entities domain functionality for RusToK.

## Responsibility Zone
- Sovereign domain model and persistence for party
- Domain event descriptors for future transactional publication through Events
- RBAC permissions guard: `party:read`, `party:write`, `party:admin`

## Integration
- Core runtime registration in `apps/server` via `RusToKModule`
- Current operations use owner transactions. When a durable consumer is wired, publication uses the host-selected Events profile.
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
