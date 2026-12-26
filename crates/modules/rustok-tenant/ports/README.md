# rustok-tenant-ports

Portable Tenant read selectors, tenant projection, and revisioned locale-policy
read DTOs and traits. The Tenant owner continues to implement and authorize
these operations; this package has no SeaORM, Core, runtime or database factory.

The runtime adapts the selected owner to `rustok_api::LocalePolicyPort` for
application language reads. `TenantLocalePolicyEntry` reexports the shared
language entry to keep the existing wire format and reuse the returned
vector. Only the owner projection carries project identity.

`TenantStorefrontReadBinding` selects tenant admission and locale policy together.
The host uses the selected pair to publish `rustok_api::StorefrontLanguages`.
The adapter checks active identity and policy scope with a deadline for each
read. Commerce receives only the language snapshot.
The runtime retains reexports and its native owner factory for existing hosts.
Static module settings are a separate control-plane authority exposed by the
existing `rustok_api::StaticModuleSettingsReader`, not a Tenant locale contract.

The native TenantLocalePolicyTransactionPort<T> returns the same authoritative
revisioned projection through the caller's existing transaction. A consumer
that requires stable locale admission to commit must hold the Tenant parent
fence before reading the projection. The host selects the native provider;
the portable contract does not import SeaORM.

## Selected native read factory

`TenantReadFactory<C>` is the portable factory declaration for an installed
Tenant owner. The host chooses the concrete native connection type, while
platform adapters resolve the registered factory and obtain `TenantReadPort`
without linking the owner runtime or opening a new connection. The factory
is a copyable function pointer and does not grant tenant authority; lookup
semantics and the caller's deadline remain mandatory.
