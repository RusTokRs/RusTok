# rustok-api

## Purpose
`rustok-api` is the shared web/API adapter layer for RusToK. It hosts reusable request, tenant, auth, locale, permission, port and GraphQL-facing contracts used by `apps/server` and module crates that expose GraphQL or HTTP adapters.

## Responsibilities
- Provide reusable tenant and auth request context types.
- Provide reusable channel request context types for channel-aware runtime resolution.
- Provide the neutral `rustok-api::richtext` document, profile-identifier, and
  read-projection contracts shared by Next, Leptos, GraphQL, and native
  server-function adapters.
- Provide framework-neutral platform build/release snapshots and typed status,
  stage, and deployment-profile codes shared by owner ports, GraphQL adapters,
  and browser-safe native UI transports.
- Provide the host-safe artifact UI projection and redacted binding-audit DTOs
  shared by owner modules, server HTTP, GraphQL, Leptos, Next, and Flutter
  adapters without exposing descriptor-local catalogs, permissions, bindings,
  executable UI material, inputs, outputs, actors, traces, or credentials.
- Provide the minimized federated module-registry freshness DTO shared by the
  owner catalog port, GraphQL, native Leptos transport, and Next/headless
  clients without exposing endpoints or remote error content.
- Provide host/API request, tenant, auth, channel, locale, permission and port contracts.
- Provide the framework-independent manifest-to-runtime registry comparison contract used by the server composition root.
- Provide GraphQL helper types and error helpers shared across modules.
- The host-composed GraphQL read authority handle revalidates fresh protected
  reads; missing provider denies. It does not replace owner permission policy.
- `request::NativeReadScope` is the server-only native read boundary:
  extract the trusted host admission, then evaluate the existing read.
  Native HTTP POST retains its canonical middleware; an admitted document GET
  uses the host's original-request continuation with pre/post validation.
  Missing or crossed transport admission refuses, and a refused read result
  is discarded. This is not permission or write authority.
- Provide request-level locale and tenant resolution and shared selection of localized owner values. Display selection excludes malformed locale identities and storage-only `und`; storage inventory remains separate.
- Provide `HostRuntimeContext` for server-side Leptos/native adapters that need host-owned runtime handles without importing a host-wide application context.
- Provide the tenant-wide Search publication binding under the `runtime` feature.
  Native record owners contribute a visibility port and a factory that receives
  the platform's static settings reader. Search composes the binding as a gated
  audience policy.
- Provide the portable `localized_index` read port for exact owner projections.
  Host registration and embedded database factories require the `runtime` feature.
  The host supplies the tenant. The owner returns exact locale keys, positive
  revisions and published titles or tombstones through bounded reads.
  The optional host public-reader binding accepts a trusted tenant, Channel
  and locale scope and returns admitted records and an opaque continuation.
- Provide neutral port context/error primitives, policy helpers (`PortCallPolicy`) and typed error constructors for module-owned ports; `rustok-region` and migrated tenant, channel, product, customer, media, workflow, RBAC, tax, fulfillment, payment, pricing, cart, inventory, comments, search, order, index, email delivery, outbox relay, and page-builder publish paths use these shared primitives for FBA read/write boundaries.
- Own neutral permission contracts (`Permission`, `Action`, `Resource`, and the published `Permission::CATALOG` generated from named constants) and host request-locale policy contracts. Framework-neutral `Accept-Language` field parsing is delegated to `rustok-ui-i18n`; `extract_locale_tag_from_header` admits only runtime locales from the shared ranked preferences. Repeated HTTP Accept-Language fields share one byte/range budget and one quality order. Explicit query/header/cookie choices remain single preferences; otherwise the host tries ranked browser preferences against one tenant policy snapshot before using the site default. Browser negotiation retains canonical exclusions and ranked wildcards. The most specific named range controls exclusion, duplicate identities retain highest quality, and only unmatched enabled locales qualify for a positive wildcard. If every installed language is excluded, language negotiation remains advisory and the host serves the site default.
- Carry typed channel-resolution diagnostics (`channel_id`, `channel_slug`, `channel_resolution_source`, `channel_resolution_trace`) from host middleware into module adapters.
- Keep web-framework-oriented dependencies out of `rustok-core` while still allowing modular reuse.
- Stay a thin shared host/API layer. It must not absorb module-specific business logic, resolvers, or controllers.
- Prevent duplicate implementations of the same web/API contract in `apps/server` or individual module crates.

## Interactions
- Used by `apps/server` as the current composition root.
- Used by module crates such as `rustok-blog`, `rustok-content`, `rustok-commerce`, and others when their GraphQL/REST adapters need shared host/API contracts.
- All feature profiles, including `runtime` and `server`, remain independent from `rustok-core`.
- `rustok-core` consumes API-owned contracts and adds runtime RBAC/security policy.
- Runtime-specific composition helpers remain owner-owned; `rustok-api` does not depend on outbox runtime wiring.

## Boundary Rules
- `apps/server` may wire and re-export `rustok-api`, but must not grow a second parallel shared API layer.
- Module crates may depend on `rustok-api` for shared host contracts, but keep module-specific transport code and domain behavior locally.
- New cross-module request/auth/GraphQL/port helpers should go into `rustok-api` only when they are genuinely shared and host/API-level.
- UI route/query/input helpers belong in `rustok-ui-core` and `leptos-ui-routing`, not in `rustok-api`.
- UI message catalogs, translation-key resolution, Unicode locale mechanics, and reusable `Accept-Language` parsing belong in `rustok-ui-i18n`; `rustok-api` owns host/request precedence and compatibility contracts, not a second parser.
- `rustok-api::normalize_locale_tag` is the host/storage projection over the canonical `rustok-ui-i18n` Unicode/CLDR normalizer and enforces the platform's 32-byte normalized locale width; it does not implement a second locale grammar.
- `RequestContext` is a projection of trusted request extensions; it never reconstructs tenant or effective-locale authority when upstream middleware evidence is missing.
- Richtext executable policy, profile definitions, validation, rendering, and
  plain-text extraction belong in `rustok-content-richtext`, not here.

## Entry points

- `admin_delegation::AdminDelegation` is the server host binding that
  revalidates the current request and returns a bounded lifetime for an
  exact tenant-wide permission delegated to a native owner.
- `src/lib.rs`
- `src/artifact_ui.rs`
- `src/context/`
- `src/request.rs`
- `src/runtime.rs`
- `src/module_registry_contract.rs`
- `src/module_marketplace.rs` — browser-safe catalog, governance and exact tenant artifact admission REST DTOs
- `src/ports.rs`
- `src/permissions.rs`
- `src/platform_build.rs`
- `src/locale.rs`
- `src/graphql/`
- `src/richtext.rs`

## Features

- `default = []`: neutral contracts with no core runtime dependency.
- `runtime`: SeaORM-backed host runtime context without HTTP or GraphQL frameworks.
- `server`: server-side auth/request/GraphQL adapters; it includes `runtime` and adds Axum and Async-GraphQL.

## Docs

- [CRATE_API.md](./CRATE_API.md): Public Rust API specification and invariants.
- [Module docs](./docs/README.md)
- [Platform docs index](../../../docs/index.md)


### Effective module access in GraphQL

Host-composed schemas supply `GraphqlRuntimeInputs` containing the
`SharedModuleEffectivePolicyReader`. `require_module_enabled` uses that
decision, including deployment defaults and dependency availability, and
fails closed if the reader is missing. Detached domain schemas without host
composition only check explicit tenant intent. The raw override query is
not the effective-policy API for host-backed transports.

For protected-document comparison, `ModuleEffectivePolicyReader::resolve_document_policy`
returns only a fresh `module_policy::ModuleDocumentPolicyProjection`: the
canonical enabled slugs and a nonce/tenant-bound digest of the exact owner
policy revision and durable continuity evidence. No operator denial reasons,
disabled identities or raw generations are returned. Providers unable to
establish an uncached coherent owner observation refuse. The digest is
comparison-only and does not authorize or fence a subsequent read or write.


For an admitted native record/list read, `NativeReadScope::observe_document_read`
resolves the direct principal and locale from the original trusted request,
executes the existing owner read under that scope and returns a
`document_read::DocumentReadProjection<T>`. The original document nonce,
tenant, actor, session, module, operation, requested/fallback locale, typed
input and entire ordered result are bound by one canonical SHA-256 digest.
Only the opaque binding and the actual authorized typed result are returned;
private identity/context facts are not published as separate metadata.
`matches_initial` requires both the original binding and identical canonical
serialized initial data, independent of consumer-specific domain equality. This neither grants authority nor replaces independent Auth,
module-policy or current owner admission; post-read scope refusal discards the
projection.


### Shared tenant slug policy

`tenant_slug::validate_tenant_slug` provides the existing normalized tenant
identifier grammar and reserved-keyword policy without storage or runtime
features. Channel's route contracts and Core's compatibility validator consume
this same canonical rule; the runtime retains its existing error type and UUID/
hostname validation. Route-specific normalization remains Channel-owned.
