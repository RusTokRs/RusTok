# rustok-tenant-ports

Portable Tenant read selectors, tenant projection, and revisioned locale-policy
read DTOs and traits. The Tenant owner continues to implement and authorize
these operations; this package has no SeaORM, Core, runtime or database factory.

`TenantStorefrontReadBinding` selects tenant admission and locale policy together.
A host publishes its selected binding; a consumer checks the exact tenant,
activity and locale policy, bounds the call and never constructs a local owner.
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
consumers resolve the registered factory and obtain the public `TenantReadPort`
without linking the owner runtime or opening a new connection. The factory
is a copyable function pointer and does not grant tenant authority; lookup
semantics and the caller's deadline remain mandatory.
