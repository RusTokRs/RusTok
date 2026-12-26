# rustok-tenant / CRATE_API

## Public Modules
`dto`, `entities`, `error`, `module`, `ports`, `services`.

## Platform Capability Bindings
- **Core Module Registration**: Exposes `TenantModule` implementing `RusToKModule` (slug `"tenant"`, kind `ModuleKind::Core`) and `MigrationSource`.
- **Tenant Management**: Exposes `TenantService` for tenant creation, reads, metadata/active-state updates, routing identity, and module state inspection (no hard delete).
  - `create_tenant_in_transaction` composes a fresh tenant, initial locales and
    its lifecycle event into a caller-owned provisioning transaction. The caller
    must roll back if any composed Auth/RBAC step fails.
- **Port Capabilities**:
  - `ports::tenant_read_port` builds the embedded metadata reader for a composition root.
  - The platform registers `WebhookRouteFactory` and `JobContextFactory` and binds `StorefrontLanguages` from the selected storefront provider. These application contracts are defined in `rustok-api`.
  - `TenantReadPort` (`tenant.read_projection`): Transport-neutral read projections by tenant id, slug, or domain.
  - `TenantLocalePolicyPort`: Revisioned owner reads for platform composition. `application_locale_policy_port` verifies the project before returning `rustok_api::LocalePolicy` to applications.
  - Tenant identity, default-active tenant and locale-policy reads bound storage
    waits by the caller's deadline. Expiry returns retryable `port.deadline_exceeded`,
    not a missing or inactive tenant. This does not change write semantics.
  - `TenantService::replace_locale_policy`: Tenant admin command only; requires `tenants:manage`.
  - Portable definitions live in [rustok-tenant-ports](ports/README.md); the
    owner root reexports them unchanged. The `TenantStorefrontReadBinding`
    pairs explicitly selected tenant and locale-policy readers.
  - Native composition helpers `in_process_tenant_storefront_binding(db)`
    and compatibility `in_process_tenant_storefront_ports(db)` belong to
    the Tenant runtime, not to consumers.

## Domain Collaborations
- **Database & Migrations**: Runs schema migrations for `tenants` and `tenant_locales` with dependency descriptor on locale storage expansion.
- **SQLite identity projection**: The read-only `tenant_identity_keys(id)` view
  exposes only the stored key and preserves its storage class for atomic
  cross-owner identity checks. It does not authorize tenant access or replace
  the tenant read port. Consumers must fail closed if it is unavailable.
- **Events**: Publishes `tenant.created`, `tenant.updated`, `locale.enabled`, and `locale.disabled` atomically with the owner transaction.
- **RBAC**: Registers typed permissions (`tenants:*`, `modules:*`) via `rustok-api::Permission`.

## Primary Public Types and Signatures
- `pub struct TenantModule`
- Public tenant DTOs/services from `services`.
- `TenantService::list_active_tenant_ids_after(after: Option<Uuid>, limit: u64)`:
  returns a live, active-only UUID keyset page (limit clamped to 1..=100), ordered
  ascending by UUID value with an exclusive cursor, including across SQLite
  TEXT and BLOB representations. The cursor does not require its tenant row
  to remain present. It does not authorize subsequent effects.
- `TenantService::list_tenant_statuses_after(after: Option<Uuid>, limit: u64)`
  returns the same bounded exclusive UUID keyset, but projects only
  `TenantStatusProjection { id, is_active }` for **all** tenants. Trusted host
  recovery workers use it to settle already-admitted durable effects even
  after tenant deactivation; it is not a public cross-tenant transport or
  authority to accept new tenant work. SQLite shares the active-only cursor's
  normalization and PostgreSQL uses native UUID ordering.
- `TenantService::filter_active_tenant_ids_postgres(ids: &[Uuid])` filters a
  bounded deployment allowlist (at most 256 non-nil UUIDs) to its currently
  active IDs. It is a PostgreSQL scheduling hint, not execution authority.
- `TenantModule` implements `RusToKModule` with `ModuleKind::Core`.

## Events
- `TenantService::with_event_bus` uses the transactional publisher chosen by Events.
- `TenantService::new` supports readers. An event-producing write requires a
  publisher and rolls back on admission or publication failure.
- Installer bootstrap explicitly supplies its Outbox publisher before Events
  startup. The host publishes its selected locale-policy port to Translation.
- Consumes: N/A.

## Dependencies on Other RusToK Crates
- `rustok-api`
- `rustok-core`
- `rustok-events`

## Common AI Mistakes
- Mixes up `tenant slug` and internal `tenant_id`.
- Does not add tenant isolation in queries and access checks.
- Constructs a parallel tenant writer or makes lifecycle event publication conditional on host wiring.

## Minimum Contract Set

### Input DTOs/Commands
- Input contract is defined by the public DTOs/commands from the crate (see sections with `Create*Input`/`Update*Input`/query/filter above and corresponding `pub` exports in `src/lib.rs`).
- All changes to public DTO fields are considered breaking changes and require synchronized updates to transport adapters in `apps/server`.

### Domain Invariants
- Module invariants are enforced in services/state machines and DTO validation; invalid transitions/parameters must result in a domain error.
- Multi-tenant boundary invariants (tenant/resource isolation, auth context) are considered a mandatory part of the contract.

### Events / Outbox Side Effects
- Every tenant, tenant-module, or locale-policy mutation that changes owner state must publish its lifecycle event in the same owner transaction before commit.
- `TenantService::update_tenant` validates supplied fields and compares their
  canonical values under the tenant write fence. An unchanged patch preserves
  `updated_at` and emits no lifecycle event. Omitted domain preserves the claim;
  supplied blank domain releases it when one exists.
- Installer/bootstrap calls to `TenantService::ensure_tenant` use the same owner transaction and event contract as ordinary tenant creation.
- Event payload and event-type format must remain backward-compatible for cross-module consumers.

### Errors / Failure Codes
- Public `*Error`/`*Result` types of the module define the failure contract and must not lose semantics when mapped to HTTP/GraphQL/CLI.
- For validation/auth/conflict/not-found scenarios, a stable error-class must be maintained, used by tests and adapters.

The installed Tenant module publishes the portable `TenantReadFactory<C>`
through its runtime extensions. The native host supplies its concrete
connection type (`DatabaseConnection`); the owner implementation stays in
Tenant. Consumers may resolve this factory from the host to bind the selected
owner read projection without depending on or constructing their own tenant
service. Lookup requests still require the ordinary bounded read deadline;
consumers also enforce their local wait budget.
