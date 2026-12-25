# Security Module Implementation Plan

## Scope
Sovereign domain capability and client surfaces for Security.

## Current state
- Status: `in_progress`
- Architecture: FBA / FFA
- Backend crate: `rustok-security`
- Admin UI crate: `rustok-security-admin`
- Storefront UI crate: `rustok-security-storefront`

## Native Cache admission boundary

Security now consumes `rustok-cache-embedded` with the `admission` feature
only. Rate limiting and brute-force lockout use the unchanged non-evictable
bounded admission state and common fixed-window rounding, not the Cache
runtime or evictable value cache. No live quota may be evicted to fit a new
identity. Locked normal/build dependencies no longer contain the Cache root;
the admission feature is SDK-independent from Moka (Core's separate transitive
dependency is unchanged). Standalone library and source architecture checks passed; the admission-only
feature passed five tests, and Security rate limiter (6/6) and brute-force
lockout (5/5) tests passed, including capacity pressure and live lockout
retention. This does not select a deployment profile or claim live activation.

## Local work phases
- [x] Phase 1: Canonical FBA scaffolding and contract registration
- [ ] Phase 2: Domain entities and persistence migrations
- [ ] Phase 3: Application services and transactional use cases
- [ ] Phase 4: UI components, i18n and transport facade
- [ ] Phase 5: Verification and test suite lock

## Verification
- `cargo check -p rustok-security`
- `cargo test -p rustok-security --lib`
- `cargo xtask module validate security`

## Change rules
- Architecture changes must update this plan and relevant ADRs.
- Keep module contract synchronized with `rustok-module.toml`.
