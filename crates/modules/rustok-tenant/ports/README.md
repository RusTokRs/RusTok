# rustok-tenant-ports

Portable Tenant read selectors, tenant projection, and revisioned locale-policy
read DTOs and traits. The Tenant owner continues to implement and authorize
these operations; this package has no SeaORM, Core, runtime or database factory.

The runtime adapts the selected owner to `rustok_api::LocalePolicyPort` for
application language reads. `TenantLocalePolicyEntry` reexports the shared
language entry to keep the existing wire format and reuse the returned
vector. Only the owner projection carries project identity.

`TenantStorefrontReadBinding` groups the selected project admission and
current Tenant locale-policy read for remaining platform consumers. It is
not a storefront publication authority. Commerce and other scoped delivery
operations consume the defining Channel policy instead. Independent Flex
translations consume a canonical explicit operation locale. The obsolete
Tenant authoring transaction port and storefront language adapter are removed.

`TenantLocalePolicyProjection::into_validated_policy` checks exact project
scope and the complete valid default/revision for the remaining owner and
platform language reads. Tenant lifecycle and locale-policy administration
retain their existing owner CAS, locks and events. Static module settings
remain a separate control-plane authority.

## Selected native read factory

`TenantReadFactory<C>` is the portable factory declaration for an installed
Tenant owner. The host chooses the concrete native connection type, while
platform adapters resolve the registered factory and obtain `TenantReadPort`
without linking the owner runtime or opening a new connection. The factory
is a copyable function pointer and does not grant tenant authority; lookup
semantics and the caller's deadline remain mandatory.
