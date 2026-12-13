# rustok-secrets

The public surface and contract invariants are documented in [CRATE_API.md](CRATE_API.md).

`rustok-secrets` owns runtime secret-reference contracts and the resolver
registry used by capability and module integrations.

It stores no credentials. Callers persist `SecretRef { resolver, key }`, while
the process composes trusted resolver aliases and workload identities. Secret
values remain redacted through `secrecy::SecretString`. Ordinary resolutions cache
values for at most 60 seconds and can be invalidated after profile changes or rotation.
`SecretString` is re-exported for trusted host-consumer ports so downstream
owners do not need to unwrap secret material into an ordinary `String`.

Built-in resolvers cover environment variables, mounted files, Vault (token or
Kubernetes auth) and Kubernetes Secrets. The opt-in `cloud-providers` feature adds
AWS Secrets Manager via the default AWS credential chain, GCP Secret Manager
via ADC, and Azure Key Vault via workload, managed, or developer identity
selection. AI server runtime selects the feature; the neutral registry and
AI migration inventory do not. Resolver endpoints, namespaces,
projects, vault names, identities, and access policies are constructor-only
server configuration.

Every resolver registration has an exact-key, prefix, or tenant-prefix policy.
`resolve_for_tenant(...)` checks that policy before reading or returning a cached
value, so a persisted tenant reference cannot become an arbitrary environment or
cross-tenant secret read.

`resolve_fresh_for_tenant(...)` enforces the same policy and invokes the registered
resolver directly, without reading, writing or invalidating the registry cache.
Authentication consumers use this when every invocation needs a current credential.
`invalidate` followed by cached resolution is not a freshness fence: an overlapping
older resolution can refill the cache after invalidation. The fresh operation does
not change the caching behavior of existing consumers and does not promise a
linearizable external-secret snapshot. Focused cache/rotation/policy regression
definitions are authored but unrun; no provider/deployment evidence is implied.
