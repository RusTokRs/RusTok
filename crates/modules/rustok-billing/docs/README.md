# B2B Billing & Settlements Module Architecture Contract

## Purpose
The `billing` module provides canonical B2B Billing & Settlements domain functionality for RusToK.

## Responsibility Zone
- Sovereign domain model and persistence for billing
- Domain event descriptors for future transactional publication through Events
- RBAC permissions guard: `billing:read`, `billing:write`, `billing:admin`

## Integration
- Core runtime registration in `apps/server` via `RusToKModule`
- Delivery will use the platform Events profile once the module wires its event descriptors
- Full-text search discovery projection via `rustok-core`
- Client surfaces in `admin/` and `storefront/`

## Verification
- Unit tests: `cargo test -p rustok-billing --lib`
- Module contract verification: `cargo xtask module validate billing`

## Related Documents
- [Implementation Plan](./implementation-plan.md)
- [Crate README](../README.md)
- [CRATE_API](../CRATE_API.md)
- [Backend Implementation Guide](../../../../docs/backend/module-backend-implementation.md)

## Related Documentation
- Documentation maps and registry contracts are centralized in `docs/modules/`.
