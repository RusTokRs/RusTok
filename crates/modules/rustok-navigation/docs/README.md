# Navigation Module

## Translation change ordering

The Navigation translation journal uses tenant-local commit positions for both
inventory and coverage. PostgreSQL assigns them at commit and SQLite
serializes writers. The migration backfills retained history. A legacy UUID
checkpoint replays that history instead of resuming from a potentially
skipped commit. Apply `m20261208_000001_order_navigation_translation_changes` and
drain old inventory readers before persisting versioned checkpoints.

## Purpose

Provide one owner for storefront navigation independent of page and commerce content owners.

## Responsibility Zone

The module owns `menus`, localized menu copies, nested items and active location bindings. A binding is identified by `(tenant_id, channel_id, location)`.

## Storage binding

The host selects the active project. HTTP and native storefront extract
`RequestStorage`. GraphQL uses the same admission checks, and Translation
validates its port context before binding storage. Services receive
`StorageScope` and operate on menus, localized copies, items, channel slots
and translation evidence. Starter uses an owner lookup for duplicate
locations and reads Channel through its owner service.

The existing schema keeps its partition columns, foreign keys, unique slot
key and translation journal positions. Creation batches the menu tree and
exact locale values in one transaction. Binding replacement checks the
original menu, modification time and partition in the update. Translation
apply retains the same receipt namespace and key.

REST and GraphQL keep the binding identifiers in their published response
shapes. The Rust service response contains slot and menu data. Navigation's
persistence models are private.

## Integration

GraphQL, HTTP and native storefront use tenant and channel contexts resolved
by the host. Public menu reads require effective tenant enablement; channel-scoped reads also ask the host-supplied
`ActiveChannelSelectionPort`. A disabled, inactive or foreign channel cannot
expose the menu, and a missing provider fails closed. Both the tenant-policy
read and Channel identity read have a two-second deadline; an unavailable
policy cannot be converted into an empty successful menu. Requests without a
resolved channel retain tenant-scoped reads by menu ID. Navigation admits
only its own public read scope. REST and GraphQL menu writes require current
module admission and the caller's existing permissions.
Administrative menu binding in HTTP and GraphQL requires Navigation update
permission and an active Channel in the current tenant, checked through
`ChannelActiveIdentityReadPort`. A public Navigation denial on that channel
does not prevent an administrator from setting its menu; an unavailable
provider prevents writes. Storefront components are contributed through the
generic `header_navigation` and `footer_navigation` slots.

The owner lookup used by Starter checks the exact location in the bound tenant
and selects at most one menu ID. The menu service regression covers missing and
present menus, different locations and different tenants.

## Known Limitations

Items currently persist static URLs only; Page slug changes do not update a
menu item. The accepted [page-link decision](../../../../DECISIONS/2026-10-09-page-layouts-and-menu-page-links.md)
requires a target discriminator and a host-supplied Pages route reader across
GraphQL, HTTP and storefront before page-target writes can be enabled. There
is no cross-module Pages dependency in Navigation.

## Translation target

`NavigationMenuTranslationTargetProvider` registers the exact
`navigation/menu` owner target. A resource is an entire menu locale aggregate:
the translated `menu_name` and one dynamically keyed `item:<uuid>:title` field
for every menu item. The provider exposes only exact source and target rows;
it never renders or applies fallback values.

`MenuService` owns apply. It validates the full item set, uses the menu
resource revision plus the source and target menu-locale revisions for CAS, and
updates the target menu row and all target item title rows in one transaction.
The shared SQL owner-operation receipt ledger provides replay-safe apply identity. Navigation uses the receipt and database clock schema from `rustok-outbox-storage`.
`navigation_translation_changes` records content-free resource revision and
lifecycle evidence for cursor repair. Navigation has no generic menu-change
outbox event, so the journal must not be treated as one.

## Verification

Owner-run compilation, migrations, GraphQL schema generation and transport checks are required before release. The focused Translation target checks are:

- `cargo test -p rustok-navigation translation_target --lib`
- `RUSTOK_NAVIGATION_TEST_POSTGRES_URL='<disposable PostgreSQL URL>' cargo test --locked -p rustok-navigation --test translation_target_postgres public_menu_read_keeps_name_and_item_titles_in_one_snapshot -- --ignored --exact`
- `cargo clippy -p rustok-navigation -p rustok-translation-targets --lib -- -D warnings`

## Related Documents

- [Implementation plan](implementation-plan.md)
- [Platform manifest contract](../../../../docs/modules/manifest.md)
