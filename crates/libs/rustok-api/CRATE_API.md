# rustok-api / CRATE_API

## Role

`rustok-api` is the canonical platform contract library for RusToK. It provides shared web,
request, tenant, authentication, locale, permission, and port abstractions for `apps/server` and
sovereign domain modules.

`rustok-api` contains **no domain business logic** and no direct table entities. It acts as the
stable transport-neutral foundation for multi-tenancy, authorization, and cross-boundary ports.

## Public surface

Deliberate public modules and exports:

- `context` — typed request contexts for multi-tenant and channel-aware execution:
  - `RequestContext` — trusted scope data without server features; Axum extraction remains server-only.
  - `context::is_oauth_scope_token`, `oauth_scope_list_is_bounded`, `parse_oauth_scope_parameter`, and `scope_matches` — pure scope syntax and matching helpers available without server features; authorization and HTTP extraction remain server-only.
  - `TenantContext`, `OptionalTenant`, `TenantContextExt`
  - `AuthContext`, `AuthPrincipalContext`, `AuthPrincipalKind`, `OptionalAuthContext`
  - `ChannelContext`, `ChannelResolutionOutcome`, `OptionalChannel`
  - `HostAuthorityContext`, `HostAuthority`
- `request` (server only) — native read continuation:
  - `NativeReadAuthority` — trusted host admission, not a credential or permission.
  - `NativeDocumentReadAuthority`, `NativeReadFuture` — provider for continuation under the original admitted document scope.
  - `NativeReadScope`, `NativeReadError` — extract the admitted request and run the entire owner read; refusal discards the result.
  - `NativeReadScope::observe_document_read` — compare an exact read under the originally admitted direct tenant; the callback receives its bound locale and retains all owner checks.
- `document_read` — comparison-only `DocumentReadProjection<T>` and `DocumentReadError`. The binding hashes the nonce, trusted tenant/actor/session, owner module and operation, exact requested and fallback locale, typed input and complete ordered response. `matches_initial` compares the original marker and canonical serialized initial value, not just record identity/revision or a consumer's lossy domain equality.
- `permissions` — platform-wide authorization vocabulary:
  - `Permission`, `Action`, `Resource`, `Permission::CATALOG` (advertised static selection vocabulary, not effective grants or every parseable pair)
  - `has_effective_permission`, `has_any_effective_permission`
- `ports` — cross-boundary application port mechanics:
  - `PortContext`, `PortCallPolicy`, `PortError`, `PortErrorKind`, `PortOperationKind`
  - `PortActor`, `PortActorKind`
- `runtime` (under `runtime` / `server` features) — host-managed runtime handles:
  - `HostRuntimeContext`, `HostSettingsSnapshot`
  - `SharedModuleEffectivePolicyReader::is_enabled` checks one module in the host-selected policy with a bounded read. It cannot replace a write transaction fence.
  - `granted_settings` and `granted_settings_in_tx` on the static readers expose `StaticModuleSettingsGrant` to trusted feature consumers. Providers without exact grant evidence return unavailable.
  - `tenant_module_settings`, `tenant_module_settings_in_tx`
- `richtext` — neutral document AST representation:
  - `RichTextDocument`, `RichTextNode`, `RichTextMark`, `RichTextView`, `RichTextProfileId`
- `locale` — canonical Unicode/CLDR locale tagging:
  - `RuntimeLocale`, `StoredLocale`, `TenantLocale`, `normalize_locale_tag`, `build_locale_candidates`
- `tenant_rbac` — tenant-scoped RBAC definitions:
  - `TenantRbacCatalog`, `TenantRbacRole`, `TenantRbacPermission`
- `module_policy` — owner-issued effective policy and minimal nonce-bound `ModuleDocumentPolicyProjection`; `ModuleEffectivePolicyReader::resolve_document_policy` requires fresh durable continuity and refuses when unsupported.
- `artifact_ui` & `artifact_permissions` — redacted UI projection contracts for host components.
- `digest` — constant-time SHA-256 and HMAC verification utilities.

## Feature flags

- `default` — Core context types, permissions, ports, richtext, locale, and neutral DTOs.
- `runtime` — Enables `HostRuntimeContext` and database transaction settings access (`sea-orm`).
- `server` — Enables Axum extractors, Async-GraphQL scalar/type conversions, and request locale helpers.

## Primary entry points

- [`TenantContext`](src/context/mod.rs) scopes database queries, caches and storage to one tenant. `matches_actor` requires an active resolved workspace and a non-nil actor bound to it. Permission checks remain operation-specific.
- [`AuthContext`](src/context/mod.rs): Carries validated actor identity and permission claims.
- [`Permission`](src/permissions.rs): Strongly-typed platform permission identifier.
- [`PortContext`](src/ports.rs): Invocation envelope for cross-module port execution.
- [`PortCallPolicy`](src/ports.rs): Enforces idempotent write or read-only constraints on port boundaries.
- [`HostRuntimeContext`](src/runtime.rs): Shared runtime provider bag for native adapters and server functions.
- [`NativeReadScope`](src/request/native_read.rs): Host-admitted native HTTP or document read continuation, with no credential renewal or transport fallback.

## Invariants

1. **Strict tenant scoping**: Request contexts never allow implicit cross-tenant data access.
2. **Fail-closed authorization**: Permission evaluation treats missing or malformed claims as access denial.
3. **Transport neutrality**: Core DTOs are framework-agnostic and serialize cleanly to JSON, GraphQL, and native IPC.
4. **Zero domain coupling**: Does not depend on module-specific entities or application services.

## Read-only delivery language projection

`SiteLocaleAdmission` is portable and has an HTTP extractor only under the
server feature. `with_channel_policy` binds an already verified owner policy
to `ChannelPublicationScope` (project, Channel ID/slug, revision), rejecting
invalid defaults and out-of-set or cyclic fallbacks. `matches_request`,
`admits`, `exact_candidates` and `select_exact` give consumers one exact language grammar;
no base-tag expansion or unrelated platform fallback is admitted in a
Channel scope. This snapshot grants no authoring or write authority.
