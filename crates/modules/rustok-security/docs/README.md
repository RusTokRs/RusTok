# Security Module Architecture Contract

## Purpose
The `security` module provides canonical Security domain functionality for RusToK.

## Responsibility Zone
- Sovereign domain model and persistence for security
- Domain event descriptors for future transactional publication through Events
- RBAC permissions guard: `security:read`, `security:write`, `security:admin`

## Integration
- Core runtime registration in `apps/server` via `RusToKModule`
- Delivery will use the platform Events profile once the module wires its event descriptors
- Full-text search discovery projection via `rustok-core`
- Client surfaces in `admin/` and `storefront/`

## Verification
- Unit tests: `cargo test -p rustok-security --lib`
- Module contract verification: `cargo xtask module validate security`

## Related Documents
- [Implementation Plan](./implementation-plan.md)
- [Module Platform Overview](../README.md)
- [Crate API Reference](../CRATE_API.md)
- [Backend Implementation Guide](../../../../docs/backend/module-backend-implementation.md)

## Related Documentation
- Documentation maps and registry contracts are centralized in `docs/modules/`.
