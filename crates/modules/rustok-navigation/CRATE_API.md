# rustok-navigation / CRATE_API

## Public surface

Deliberate public modules and exports:

- `dto`: Navigation DTOs (`ActiveMenuBindingResponse`, `BindActiveMenuInput`, `CreateMenuInput`, `MenuItemInput`, `MenuItemResponse`, `MenuItemTranslationInput`, `MenuLocation`, `MenuResponse`, `MenuTranslationInput`)
- `error`: `NavigationError`, `NavigationResult`
- `graphql`: Schema resolvers (`NavigationMutation`, `NavigationQuery`)
- `module`: `NavigationModule` implementation of `RusToKModule` and `MigrationSource`
- `services`: `MenuService`, `MenuBindingService`, and translation error code constants
- `translation_target`: `NavigationMenuTranslationTargetProvider` for platform translation integration

Services take the host's `StorageScope`. Use `MenuService::has_menu_for_location`
to check for an existing menu during import. `ActiveMenuBindingResponse` is
the service result. REST and GraphQL adapters attach the context identifier
to the published binding response.

## Platform Capability Bindings
- `NavigationModule` implements `rustok_core::module::RusToKModule` and `MigrationSource`.
- Declared as `ModuleKind::Optional`.
- Self-check returns `HealthStatus::Healthy`.
- Slug: `navigation`.
- Module dependency: `channel`. Translation apply uses shared SQL owner-operation receipts.
- Permissions: `Resource::Navigation` with `Action::Create`, `Read`, `Update`, `Delete`, `List`, `Manage`.

## Domain Collaborations
- Sovereign owner for localized navigation menus, nested items, and channel slot bindings.
- Coordinates channel scoping with `rustok-channel` (`ChannelContext`).
- Implements `NavigationMenuTranslationTargetProvider` for platform translation targets via `rustok-translation-targets`.
- Shared SQL operation receipts protect replay of owner commands.
- Exposes GraphQL mutations/queries and REST endpoints (`http::axum_router`).

## Minimum Contract Set

### Input DTOs/Commands

- GraphQL `menu(id, locale)` and HTTP `GET /api/menus/{id}` read a menu by ID.
  GraphQL `activeMenu(location, locale)`, HTTP `GET /api/menus/active/{location}`
  and the native storefront read the menu bound to the resolved Channel and slot.
- GraphQL `createMenu` and HTTP `POST /api/admin/menus` accept a localized menu
  aggregate: location, menu name translations, and a tree of items with localized
  titles, static URLs, positions, optional icons and optional children.
- GraphQL `bindActiveMenu` and HTTP `PUT /api/admin/menus/active/{location}`
  bind a `menu_id` into the resolved active Channel for the specified slot:
  header, footer, sidebar or mobile. The public mutations do not accept a Channel ID.
- There are no separate public menu-item update commands; the Translation target
  can apply a complete exact-locale name and title set.

### Domain Invariants

- Menu rows and their translations/items are tenant-scoped. The slot binding
  key is unique on `(tenant_id, channel_id, location)`.
- Each menu response reads its exact locale name, available locales and item
  titles from one database snapshot. An active-menu response reads the binding
  in that same snapshot. No locale fallback is performed.
- Translation applies the full locale aggregate in one transaction. Menu
  resource and menu-locale revisions guard against concurrent writes.
- Menu items require a nonempty static URL. Owner-resolved Page targets are not
  yet implemented.

### Events / Outbox Side Effects

- Translation apply uses durable owner receipts for idempotent replay.
- `navigation_translation_changes` stores cursor repair evidence. It is not a
  generic menu-change outbox event.

### Errors / Failure Codes

- Missing menus use `NavigationError::MenuNotFound`; an absent exact locale uses
  `MENU_LOCALE_NOT_FOUND`. Public GraphQL queries return null for either case;
  HTTP returns 404.
- A missing title in an existing exact-locale aggregate is an integrity error
  (`MENU_TRANSLATION_INTEGRITY`), not an absent translation or a fallback.
- `Validation`, `Forbidden`, `Conflict`, `ChannelUnavailable` and `Database`
  distinguish invalid commands, denied scope, conflicts, failed Channel
  authority checks and storage errors.
