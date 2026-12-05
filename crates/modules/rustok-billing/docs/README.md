# B2B Billing & Settlements Module Architecture Contract

## Purpose
The `billing` module provides canonical B2B Billing & Settlements domain functionality for RusToK.

## Responsibility Zone
- Sovereign domain model and persistence for billing
- Domain event descriptors for future transactional publication through Events
- RBAC permissions guard: `billing:read`, `billing:write`, `billing:admin`

## Integration
- Core runtime registration in `apps/server` via `RusToKModule`
- Current operations use owner transactions. When a durable consumer is wired, publication uses the host-selected Events profile.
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
