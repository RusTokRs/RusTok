# rustok-seo-panel

> **For contributors and AI agents — read before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

## Purpose

For full API contracts, minimum contract sets, and invariants, see [CRATE_API.md](CRATE_API.md).

`rustok-seo-panel` provides reusable SEO authoring panels, widgets, and transport helpers for entity editors across admin and author-facing surfaces.

## Responsibilities

- Expose reusable Leptos panels (`SeoEntityPanel`) for embedding SEO authoring into owner-module routes and creator surfaces.
- Keep shared SEO GraphQL transport helpers out of domain-specific admin packages.
- Provide lightweight scoring and form helpers for explicit SEO metadata editing.
- Prepare reusable observability/remediation widgets for the SEO Phase D control-plane expansion.
- Provide a shared control-plane widget state contract (`loading/ready/empty/permission_denied/error`) for owner-module SEO surfaces.
- Consume the host-provided effective locale and canonicalize it before read/write flows instead of inventing a package-local locale override.
- Fence metadata reads, saves, revision publishing and AI generation by the mounted Auth generation and per-operation identity. Target, locale, tenant or Auth changes invalidate older continuations and clear the previous entity draft.
- Disable editable fields while a panel operation is in flight so a late save or AI response cannot overwrite concurrent typing.
- Preserve the ownership rule: content modules own their screens, while `rustok-seo` owns the shared capability contract.

## Interactions

- Consumed by `rustok-pages/admin`, `rustok-product/admin`, `rustok-blog/admin`, and `rustok-forum/admin`.
- Uses the shared `rustok-seo` GraphQL contract for explicit metadata reads/writes and revision publishing.
- Localizes panel chrome from the host locale and does not expose its own locale field in the SEO editor.
- Does not own tenant-toggled runtime behavior and is not itself a platform module.

## Entry points

- `SeoEntityPanel`
- `SeoCapabilityNotice`
- `SeoControlPlaneWidgets`
- `SeoControlPlaneWidgetStateCard`
- `SeoSnippetPreviewCard`
- `SeoRecommendationsCard`
- `SeoSummaryTile`
- `SeoEntityForm`
- `SeoMetaView`
- internal `transport` helpers for SEO GraphQL operations

## Current execution wave (Phase D)

The crate is aligned with SEO Phase D for:

- reusable event/delivery-status and remediation UI cards
- shared control-plane widget state contract with semantic permission/error handling
- host-locale-only owner-panel wiring for `pages/product/blog/forum`
- GraphQL/REST transport helper parity for Next and Leptos admin hosts
- verification and UX consistency checks across owner-module panels

See `docs/implementation-plan.md` for the active backlog.
