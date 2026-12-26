---
id: doc://docs/modules/admin-parity.md
kind: architecture_reference
language: en
status: active
---

# Admin parity: Rust FFA admin vs classic Next admin

Both admins target the same owner operations and permissions. On the
Rust side the UI is the module-owned FFA package (`crates/modules/*/admin`, one
Leptos connector, composed by `apps/admin` via `/modules/:module_slug`). On the
Next side it is the module-owned package `apps/next-admin/packages/*`
(`@rustok/<module>-admin`, registered in `apps/next-admin/src/modules/index.ts`).
Keep surface coverage here and acceptance evidence in the
[owner plans](implementation-plans-registry.md).

Legend: ✅ module-owned surface exists · ❌ missing · ◐ exists under a different
owner/shape (noted).

| Module / surface | Rust FFA | Next | Notes |
|---|---|---|---|
| AI | ✅ | ✅ | |
| Auth (users/roles UI) | ✅ host features | ✅ host features | Shell-level, both |
| Automation | ✅ | ✅ | Verify inclusion in the selected [build](#build-selection). |
| Billing | — | ✅ host route | No Rust module crate; platform surface |
| Blog | ✅ | ✅ | Both implement post CRUD, lifecycle, channel scoping, image/SEO, scheduling and comment moderation. Category CRUD is currently Next-only; preview-token UI and localization parity still require work. |
| Brand | ✅ | ❌ | |
| Cache | ✅ | ✅ | |
| Channel | ✅ | ❌ | |
| Comments | ✅ | ❌ | |
| Commerce (orders/returns/shipping) | ✅ | ✅ `@rustok/commerce-admin` | Covers order/fulfillment/pricing surfaces in Next |
| Customer | ✅ | ❌ | |
| Design system | ✅ host page | ✅ host route | Shell-level, both |
| Digital Keys | ✅ | ✅ | Inventory, imports, invoice decisions and conditional Accounting journal. [Installed acceptance](../../crates/modules/rustok-digital-key/docs/implementation-plan.md#installed-operator-scenario) is open. |
| Email | ✅ | ✅ | |
| Events | ✅ (`events-module`) | ✅ | |
| Exclusive / workspaces | — | ✅ host routes | No Rust counterpart yet |
| Forms | ✅ | ✅ `@rustok/forms-admin` (2026-10-14) | Submission inbox + triage states |
| Forum | ✅ | ✅ | |
| Groups | ✅ | ❌ | |
| Iggy connector | ✅ | ✅ | |
| Index | ✅ | ❌ | Largely internal |
| Inventory | ✅ | ◐ via commerce package | |
| Marketplace (listing/seller) | ✅ | ❌ | |
| MCP | ✅ | ✅ | |
| Media | ✅ | ✅ `@rustok/media-admin` (2026-10-14) | Library list/usage/delete |
| Modules registry | ✅ host page | ✅ host route | Shell-level, both |
| Notifications | ✅ | ❌ | |
| Outbox | ✅ | ❌ | Largely internal |
| Page builder + Pages | ✅ | ✅ `@rustok/pages-admin` (2026-10-14) | Next: manage + deep-link to the Rust builder; no second editor |
| Pricing / product bundles / relations | ✅ | ◐ via commerce/product packages | |
| Product | ✅ | ✅ | |
| RBAC | ✅ | ✅ | |
| Region | ✅ | ❌ | |
| Search | ✅ | ✅ | |
| SEO | ✅ | ◐ host feature (`src/features/seo`) | Functional, but host-owned instead of module-owned in Next |
| Tenant | Tenant overview, language policy and Root workspace | Root workspace | Partial, browser evidence pending |
| Translation | ✅ | ✅ | |
| Workflow | ✅ | ✅ | |

## Build selection

At `801062e685` we compared the packages explicitly named in
`provides.admin_ui` against [non-optional Leptos dependencies](../../apps/admin/Cargo.toml)
and [static Next imports](../../apps/next-admin/src/modules/index.ts).
The counts cover only mapped packages outside each reviewed selection.

| Selection | Leptos dependencies | Next imports |
| --- | ---: | ---: |
| Core | 26 | 12 |
| Digital Case | 25 | 10 |

Stock `admin` and `admin-hydrate` now include `ui-automation`. The
Automation package manifest declares both module-owned admin packages.
The [server](../../apps/server/Cargo.toml) forwards it to embedded Admin
with `mod-automation`. Check both inclusion and exclusion on clean builds.
Inspect emitted assets, mounted routes, navigation and requests separately.
A reference alone proves neither shipment nor access. Test direct route
denial and tenant withdrawal after login. Record the separately deployed
Next.js Admin for [Digital Case](module-presets-plan.md#current-pilot-and-digital-case)
independently of embedded or standalone Leptos results.

## Consistency rules

- New module capability ships in **both** module-owned UIs or is explicitly
  recorded here as one-sided with a reason (internal-only, shell-level, or
  deep-linked — e.g. the visual builder is Rust-FFA-only by design and Next
  deep-links to it).
- Keep the same GraphQL operations and permission model across clients.
  Add new shared operations to the module's GraphQL first. Never add
  an admin-private business endpoint. Protected module-management operations
  share the GraphQL read/manage preflight plus credential/tenant/RBAC checks;
  exact static settings reads use the same host adapter in native and GraphQL
  profiles. Active platform build and build history require host read
  authority in both native and GraphQL paths; tenant Modules permissions
  do not grant global build access. This is an authorization contract,
  not a new UI parity claim.
  Next Admin keeps tenant registry confirmation independent from global
  build observation: a denied host read cannot disable otherwise admitted
  tenant lifecycle commands. Platform commands still require confirmed
  composition and an idle build; unsuccessful build/history reads are
  displayed as unavailable rather than confirmed empty results.
  Leptos likewise clears failed host build/history reads, loads lifecycle
  recovery plans at entry and refuses commands based on failed recovery reads.
  Its paired registry/tenant-settings refresh must reach acknowledged
  lifecycle revisions before admitting another write.
  Next Admin serializes lifecycle commands across its child dialogs and
  transition controls until owner reconciliation settles. Exact settings and
  recovery replay keys survive child remount within the admitted workspace;
  parent scope replacement invalidates them. Registry governance remains a
  separate owner-contract surface, now sharing the Next workspace dispatch
  lease. Its exact detail/status reads fence UI confirmation and receipt
  publication. Both hosts now pass the reviewed revision and matching
  idempotency key for reject, request-changes, hold and resume; the owner
  evaluates live owner-binding authority, replay and CAS under lock.
  Validation enqueue likewise carries the reviewed revision and explicit retry
  intent; worker-failed requests are actionable only when the owner proves
  durable failure evidence without manual rejection. Final approval forwards
  the exact reviewed revision, effective publisher ID and UUID and admits only independent platform
  reviewers; the owner records evidence and release atomically. Release/owner
  reviewed-evidence fencing remains outstanding.
  Digital Keys also uses existing
  owner HTTP operations. Its Leptos journal still needs native parity
  before [dual-path acceptance](../UI/module-package-architecture.md).
- Host shells (`apps/admin`, `apps/next-admin` app routes) only compose module
  packages and pass session/tenant context; they do not grow business UI.

## Blog feature parity (current implementation)

The two admin packages are independently implemented but must obey the Blog
owner's lifecycle, locale, channel, SEO, taxonomy, and optimistic revision
contracts. A checkmark in the table means that the UI surface exists, **not**
that every feature has equivalent controls.

| Capability | Leptos admin | Next admin | Owner rule |
| --- | --- | --- | --- |
| Post CRUD / publish / unpublish | Yes | Yes | Preserve revisions and honor rejected mutations |
| Archive / restore | Yes | Yes | Archived posts must be restored before publishing |
| Post categories | Post selector | Category CRUD and post selector | Taxonomy remains canonical; category management UI is still Next-only |
| Channel visibility | Editable | Editable | Empty allowlist is unrestricted across public channels |
| Scheduled publication | RFC3339 editor for create/draft | Local-time editor for create/draft | Backend owns publish timing and state transitions |
| Featured image | Editable URL | Editable URL | Absolute HTTP(S) or safe root-relative URLs |
| SEO | Blog-localized fields plus explicit owner SEO panel | Blog-localized SEO fields | Effective SEO composes base copy and explicit overrides. [Shared editor and availability work](../../crates/modules/rustok-seo/docs/implementation-plan.md#owner-editor-cutover). |
| Comments moderation | Yes | Yes | Comments owner gates permissions, availability, retention |
| Pin / unpin published posts | Yes | Yes | Only published posts may be pinned; pinned draft/archive rows may be unpinned |
| Preview tokens | No direct controls | No direct controls | Canonical Blog owner create/revoke operations exist |

The remaining gaps should not be concealed by parallel client-specific
defaults. Changes must exercise the same canonical owner API under both the
native server-function and GraphQL transport profiles, and verify that saving
in one admin does not destroy fields set by the other.
