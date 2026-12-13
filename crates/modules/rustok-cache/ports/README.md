# rustok-cache-ports

The native value-cache contract owned by [Cache](../README.md). Import
`CacheBackend`, its value-operation error and CAS/fencing types from this package.
A consumer can accept an optional backend without depending on Core, Redis,
SeaORM, or the Cache service. The host supplies and scopes the backend; the
module owner remains the source of truth for values. This does not provide a
remote or guest cache transport.
