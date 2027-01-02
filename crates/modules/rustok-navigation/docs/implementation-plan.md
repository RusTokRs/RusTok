# Navigation Implementation Plan

## Scope

Extract the navigation owner from Pages and complete an independent admin/storefront lifecycle.

## Current State

- Domain persistence, exact-locale reads and channel/location bindings are owned here.
- GraphQL, HTTP and storefront slot components are module-owned.
- The registered `navigation/menu` Translation target exposes an atomic locale
  aggregate: the menu name and every nested item title, with resource/source/
  target CAS, shared durable receipt replay, and a content-free owner cursor.
- Navigation has no generic menu-change outbox event. Its translation journal is
  repair evidence only and is committed atomically with the owner locale apply.
- Native repositories use the platform [storage binding](README.md#storage-binding)
  for reads, writes and Translation receipts. The same published queries and
  mutation response shapes serve both client transports.
- Admin authoring UI remains the next slice.

## Milestones

1. Owner extraction and transport composition.
2. Navigation admin list/editor and active binding controls.
3. Schema normalization that removes unused historical `page_id` storage.
4. Retained PostgreSQL migration, concurrent CAS, and cursor-recovery evidence
   before enabling the Navigation Translation pilot in production.

## Verification

### Public menu API comparison

The [Navigation channel case](../src/controllers.rs) checks the public
`GET /api/menus/{id}` route and GraphQL `menu` on the same migrated SQLite
store. It also keeps the direct handler check so a failure in HTTP context
extraction can be distinguished from a decision inside Navigation.

```sh
cargo test --locked -p rustok-navigation --lib controllers::public_channel_tests::menu_reads_use_the_same_host_channel_decision_without_channel_tables -- --exact
```

| Public request | REST | GraphQL |
| --- | --- | --- |
| Active channel or no channel selected | 200, `header` | Same menu and item IDs, exact locale, name, URL and tree, `HEADER` |
| Unknown ID, foreign menu or missing translation | 404 with a resource or locale code | Null `menu` without a field error |
| Disabled module, inactive or unknown channel | 404 `menu_not_found` | `MODULE_NOT_ENABLED` at `menu` |
| Missing or unavailable selection provider | 500 `internal_error` | `INTERNAL_SERVER_ERROR` at `menu` |
| Trusted channel belongs to a different project | HTTP extractor rejects the context with 500 before the handler | Navigation rejects the injected request with `MODULE_NOT_ENABLED` |

Use the selected Channel port and effective module policy. No private
Channel tables, browser login or real host resolver are involved. This
read-only operation has no receipt, event or reverse write to verify.

On 2027-01-02 at `a8af0e44dc` plus these working-tree changes, all eight
channel and module combinations passed. Both successful combinations also
checked the unknown ID, foreign project and missing translation. Both
selected tests passed with
`cargo --config 'profile.test.package."*".opt-level=0' test -j 1 --offline --locked -p rustok-navigation --lib controllers::public_channel_tests`.
The menu case passed independently with `--exact` in the same binary.
The second test exercises project grants at the handler boundary.

### Remaining checks

Run focused build, migration, GraphQL, HTTP, native storefront and browser
checks. Verification of binding replacement across two projects, withdrawal
during serving, and Translation replay against retained rows remains deferred.

## Update Rules

Update this plan whenever ownership, schema, transport or slot semantics change.
