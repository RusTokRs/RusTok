# rustok_pages_mobile

Published landing pages for the mobile storefront: one owner read
(`pageBySlug`) plus a structural renderer that turns the reviewed publish
output into native Flutter widgets.

## Scope

- Home landing: the host home reads `storefrontHomePage(locale)` — the assigned home is a public projection (`title`/`description`/non-null `landing`) — and renders only the landing when present. The read is optional: gated on the pages module and any failure preserves the built-in registry home, exactly like Next's `loadAssignedHome` (no error state). Locale-only variables; the tenant travels in the request headers.
- Route: `/pages/<slug>` (host). The page body is a single read — page
  identity, translation metadata (title fallback
  `translation.title → translation.metaTitle → slug`, like the Next route)
  and the published landing artifact. The authoring `body` document is
  never selected: only the reviewed publish output travels to the
  storefront, mirroring Next's `STOREFRONT_PAGE_QUERY`.
- **Rendering:** the landing arrives as sanitized HTML whose shape the
  owner already fixed (`rustok-page-builder::static_publish_policy` fails
  closed on a 39-tag allow-list and strips scripts, iframes and event
  handlers). The package parses that markup into a `LandingNode` tree and
  maps it onto native widgets — no web view. Text-heavy elements build a
  single flowing paragraph (`strong`/`em`/`a`/`br` inline), images resolve
  `http(s)` and `data:image` sources.
- **State:** `pageBySlug == null` → the not-found route, a non-published
  status (`draft`/`archived`/unknown) → the not-found route exactly like
  Next's `if (!landing) notFound()`, a failed owner read → the error route
  with verbatim `Something went wrong` copy. `FetchPolicy.networkOnly` —
  no cached reads.
- **Links:** internal `/…` targets go through the host resolver
  (`/pages/<slug>` and every mounted route); external links stay visible
  without a tap action — the sandbox has no URL launcher.
- **Section home:** `storefrontSectionHome(section, locale)` releases a
  module's own section homepage (the section enum and locale are the only
  inputs; the tenant travels in the request headers). The read is
  optional by construction — explicit `null` is absence, every transport
  failure throws — and feeds the tri-state `SectionHomeDecoration`:
  published landing renders through the structural renderer, a missing or
  empty landing falls back, a failed read surfaces the retryable
  unavailable state. Published shop-catalog markers
  (`data-rustok-shop-catalog`) are resolved by the plan reader and sunk
  with live host widgets: dedicated markers (categories, first valid
  arrival) win over a combined marker, page-builder roots never leak
  their own markers, and a landing without a usable slot renders exactly
  as published.

### Mobile v1 scope

- The landing stylesheet is not applied: content travels verbatim under
  the storefront theme (mobile layout, like every other surface).
- `form`, `input`, `select`, `textarea`, `option`, `audio`, `video` are
  skipped (they need the Fly action bridge); `button` renders inert.
- Home landing and search-page content are out of scope; the section-home
  decoration is mounted for the SHOP section only (the V1 path is the
  fixed `/shop`, locale literal `en`).

## Owner

| Field | Meaning |
| --- | --- |
| Query | `pageBySlug(slug:, locale:, tenantId:)`, `storefrontSectionHome(section:, locale:)` (`crates/modules/rustok-pages/src/graphql/query.rs`) |
| Fields | `id version status effectiveLocale translation landing` |
| Channel | `require_public_pages_channel_enabled` |
| Status vocabulary | `draft`/`published`/`archived` — anything else fails the read |
| Landing | sanitized HTML + stylesheet + `artifactHash` (publish output) |

GraphQL client: `graphql: ^5.2.3` through the repository boundary
(`GraphQlPagesRepository`); the host overrides `pagesRepositoryProvider`.

## Tests

- `test/repository_test.dart` — Next read shape, explicit-null absence,
  invalid status/landing failures, failed owner read as an error, plus the
  home projection (locale-only variables, null absence, malformed payload
  failures).
- `test/renderer_test.dart` — entity decoding, stray `<` stays text,
  void tags stay leafless, unclosed tags auto-close, internal link
  routing, external links inert.
- `test/screens_test.dart` — published landing rendering, not-found copy
  verbatim with `/` and `/search` actions, error copy with retry, landing
  link hand-off.

Written and reviewed in-repo; executed by the Dart test runner (this
sandbox has no Dart SDK).
