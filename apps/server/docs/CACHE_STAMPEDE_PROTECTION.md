# Tenant cache stampede protection

The host registers one `TenantCacheInfrastructure` with its runtime
[`CacheService`](../../../crates/modules/rustok-cache/README.md#managed-typed-snapshots).
All [tenant profiles](../../../docs/operations/tenant-runtime-profiles.md)
use this path. A fixed installation supplies a UUID. A request can supply
a validated UUID, slug or host in a request-derived profile. The cache
never selects an organization or authorizes a user.

## Resolution

1. The host checks the durable Tenant generation and listener readiness.
   If the listener cannot vouch for the generation, a bounded direct owner
   read bypasses positive and negative storage.
2. Cache looks up a typed snapshot keyed by generation, selector kind and
   value. A hit skips serialized key construction, negative lookup,
   deserialization and the Tenant owner read.
3. Concurrent misses on one key share a load. The loader checks the existing
   negative backend once for an unknown or disabled tenant. Otherwise it
   asks the configured positive backend for a schema-3 envelope. The
   namespace remains `tenant-cache:v2`. Memory mode needs no external
   service. Backend selection belongs to Cache.
4. A positive backend miss invokes the Tenant read port. Missing and
   disabled results have distinct negative reasons. Owner and transport
   failures propagate without creating negative entries. The next request
   can retry. A successful fill must match the selector and identify an
   active tenant with a non-nil UUID.
5. The host rechecks the generation and readiness before accepting a
   result, including an error. A rotation makes older fills unreachable.
   Four consecutive changes fail the request. A hit is still checked
   against the selector. WebSocket slug assertions remain mandatory where
   required by the transport.

## Bounds and invalidation

| Data | Maximum lifetime | Per-process budget |
| --- | --- | --- |
| Decoded active contexts | Earlier of five minutes or the envelope hard deadline | 16 MiB by selector size, metadata and encoded payload weight |
| Serialized contexts | Five minutes with downward jitter | 16 MiB for the memory backend |
| Missing or inactive results | One minute with downward jitter | 1 MiB for the memory backend |
| Site language policies | One minute | 8 MiB by projection weight |

Tenant lifecycle changes rotate the existing generation. The routing and
locale listeners use the same service and invalidation channel. Locale
has its own per-tenant tokens because its projection and lifetime differ
from the routing record. Language negotiation remains request-specific.
A change to one language policy invalidates that tenant's entries. Gaps
or ambiguous invalidation events force a wider reset.

Quiescing the service closes access to decoded snapshots in both profiles.
Replacement and retirement prevent late results from serving under a new
target. None of these caches replace credential or write-side admission.

## Verification

`rustok_tenant_cache_hits` counts successful decoded or serialized hits.
`rustok_tenant_cache_coalesced_requests` counts requests sharing a successful
fill. A warm request leaves `rustok_tenant_cache_negative_misses` unchanged.
Occupancy and eviction counters describe the selected serialized backends.
Aggregate per-process metrics across replicas.

The [mounted resolver tests](../tests/tenant_resolver_invariants_test.rs)
cover both profiles, duplicate misses, isolation, invalidation, closed
database connections, cache quiescence and listener loss.

```sh
cargo test -p rustok-cache --lib -- local::tests:: typed::tests::
cargo test -p rustok-server --no-default-features --test tenant_resolver_invariants_test
cargo test -p rustok-server --no-default-features --lib -- middleware::locale:: tenant_locale_generation
```
