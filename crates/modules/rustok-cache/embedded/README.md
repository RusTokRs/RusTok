# rustok-cache-embedded

Native Cache-owned process-local primitives, without the Cache runtime,
backend selection, Redis, database access, distributed invalidation or worker
lifecycle.

- `value-cache`: weighted, coalesced, evictable values and bounded per-tenant
  local version tokens. The caller retains its own admission/revalidation fence.
- `admission`: non-evictable bounded authority for local quotas and lockouts.
  A full registry rejects new live state; it does not evict another actor's
  protection. This feature does not select Moka.

The Cache runtime retains its managed snapshot/admission lifecycle, distributed
counter authority and all backend orchestration. Host compatibility imports
re-export these exact native primitives; there is one implementation of each.
