# CRM Deals & Pipelines Module Architecture Contract

## Purpose
The `deal` module provides canonical CRM Deals & Pipelines domain functionality for RusToK.

## Responsibility Zone
- Sovereign domain model and persistence for deal
- Domain event descriptors for future transactional publication through Events
- RBAC permissions guard: `deal:read`, `deal:write`, `deal:admin`

## Integration
- Core runtime registration in `apps/server` via `RusToKModule`
- Current operations use owner transactions. When a durable consumer is wired, publication uses the host-selected Events profile.
- Full-text search discovery projection via `rustok-core`
- Client surfaces in `admin/` and `storefront/`

## Verification
- Unit tests: `cargo test -p rustok-deal --lib`
- Module contract verification: `cargo xtask module validate deal`

## Related Documents
- [Implementation Plan](./implementation-plan.md)
- [Crate README](../README.md)
- [CRATE_API](../CRATE_API.md)
- [Backend Implementation Guide](../../../../docs/backend/module-backend-implementation.md)

## Related Documentation
- Documentation maps and registry contracts are centralized in `docs/modules/`.
