# rustok-cache-ports

The native value-cache contract owned by [Cache](../README.md). Import
`CacheBackend`, its value-operation error and CAS/fencing types from this package.
A consumer can accept an optional backend without depending on Core, Redis,
SeaORM, or the Cache service. The host supplies and scopes the backend; the
module owner remains the source of truth for values. This does not provide a
remote or guest cache transport.

## Embedded public record cache

`public_record::PublicRecordCachePort` is an optional cache for an admitted
public detail. An embedded owner supplies its module, tenant, record, exact
current revision, requested locale and optional fallback, plus a bounded
authoritative loader. The host-selected Cache provider owns the deployment
namespace, storage, key format, coalescing, TTL and weight limit. There is no
channel or tenant admission in this port: each caller must check admission
and current publication before consulting it. Cache must reject a mismatched
fill revision. On a cache error the caller reads the owner, not a stale value.
The port does not expose a network or guest cache transport.
