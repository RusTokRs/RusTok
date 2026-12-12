# Request trust, strict tenant fallback and forwarded-header policy

- Date: 2026-04-03
- Status: Accepted

## Context

`apps/server` used request host, client IP and proto information in multiple places (`tenant`, `channel`, rate limiting, OAuth browser-session cookies), but forwarded header trust was implicit and inconsistent. Tenant header resolution could also silently fall back to the default tenant in configurations where a tenant identifier was expected on every request.

These two behaviors weakened tenant isolation and made production safety depend too heavily on external ingress correctness.

## Decision

- Introduce a single runtime policy `settings.rustok.runtime.request_trust` with:
  - `forwarded_headers_mode = "ignore" | "trusted_only"`
  - `trusted_proxy_cidrs = []`
- Default to `ignore`, meaning `Forwarded` / `X-Forwarded-*` are not trusted unless an operator explicitly opts in.
- Route tenant, channel, rate-limit and OAuth secure-cookie transport decisions through one shared request-trust helper.
- Add an explicit tenant runtime profile with `settings.rustok.tenant.profile = "multi_tenant" | "single_tenant" | "development"`.
- Retain `settings.rustok.tenant.enabled` as an optional compatibility assertion. If supplied, `single_tenant` requires `false` and request-derived profiles require `true`. New configurations omit it.
- Permit `settings.rustok.tenant.fallback_mode = "default_tenant"` only in the `development` profile and only with header resolution.
- Reject the entire `development` profile in production, even when fallback is disabled.
- Keep the default production posture as strict:
  - `resolution=header` + `fallback_mode=disabled` => missing tenant header returns `400`
  - disabled tenants are rejected during tenant middleware resolution with `403`
  - `resolution=subdomain` requires configured `base_domains` and only accepts a single left-most label.

## Consequences

- Production deployments become safer by default against forwarded-header spoofing and accidental tenant confusion.
- Installations behind trusted ingress must explicitly declare proxy CIDR ranges before forwarded headers start influencing routing or rate limiting.
- Dev/test environments can opt into the explicit `development` profile and then enable `default_tenant` fallback when needed.
- Production deployments must declare either `multi_tenant` or `single_tenant`; implicit single-tenant behavior is rejected.
- Documentation and tests must keep the request-trust contract aligned across tenant, channel, rate limiting and OAuth browser-session flows.


## Canonical tenant context loading

HTTP middleware and self-resolving transports such as GraphQL WebSocket use the same cache-aware tenant read-port pipeline. Transport code may choose an identifier, but it must not query tenant persistence directly or reconstruct `TenantContext` independently. Resolution policy remains internal to the server crate; the public middleware facade exposes only the middleware and operational cache controls.

GraphQL WebSocket upgrade retains its Auth IP quota; each subsequent operation start also spends the shared API limiter's canonical IP-only bucket. The host resolves identity through request trust, not protocol payloads or internal headers. HTTP optional bearer dimensions now add a scope counter after the same mandatory IP counter, rather than replacing it. Operation cancellation is not charged; unavailable enabled budget denies admission.

## Mandatory IP admission (2026-12-01)

Every HTTP request matched by a rate-limit namespace charges the canonical
IP counter first. Optional JWT-verified tenant/app dimensions are an
additional charge, not an alternative allocation; Auth stays IP-only.
GraphQL WebSocket operation starts already use the API IP counter.
Preserve existing key formats and error contracts. Admission requires all
applicable charges to succeed; a successful IP charge is not refunded when
a secondary charge fails or the caller cancels. No multi-key Redis
atomicity or durable authorization is implied. Success headers use the
minimum remaining quota and conservative maximum reset. Shared NATs may
experience tighter aggregate quotas. All replicas must cut over to this
rule; past scoped charges cannot be reconstructed into the parent.
No new backend, namespace or configuration switch is introduced.
Source regressions are unrun.

The common HTTP edge normalizes request-target authority (including HTTP/2 `:authority`) into Host before request trust resolution. Duplicate or conflicting direct authorities fail closed; trusted forwarding remains a separate policy. Explicit blank tenant headers are invalid, not missing. In the single-tenant profile, self-resolving WebSocket handshakes select the configured default UUID and verify the provided slug against that tenant, never use it to select another tenant.

## Canonical network identity (2026-12-01)

Normalize IPv4-mapped IPv6 peers and forwarding hops to IPv4 before trust
matching and rate-limit identity construction. Explicit mapped IPv4 CIDRs
remain equivalent to IPv4 ranges; a broad native IPv6 CIDR does not imply
IPv4 trust. Direct and selected forwarded host authorities share syntax
validation, including numeric ports and no userinfo. Invalid selected
forwarded host does not switch authority. Preserve the trusted nearest-hop
append/overwrite contract and header family precedence. Existing mapped
IPv6 counter keys expire naturally; no migration or mixed-version parity
is implied. Source regressions are unrun.

## Native credential and REST session management admission (2026-12-01)

Classify the six native Auth credential-changing endpoints and the REST
session-management route family under the existing Auth IP-only namespace.
Keep native current-user on the API budget. The native admission uses the
original trusted peer before any HTTP relay; a subsequent upstream REST
request remains independently charged, including when both peers resolve
to the same IP. The path-family policy includes session listing; do not
introduce a forwarded-IP exception, a new limiter or an upstream bypass.
Standalone UI hosts and end-to-end relay accounting remain separate
boundaries. Composed policy regression source is unrun.
