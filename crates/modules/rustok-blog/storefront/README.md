# rustok-blog-storefront

> **For contributors and AI agents — choose the relevant guide before modifying this package:**
> [Architecture](../../../../docs/UI/module-package-architecture.md) |
> [Implementation](../../../../docs/UI/module-package-implementation.md) |
> [Verification](../../../../docs/UI/module-package-verification.md)

Leptos storefront UI package for the `rustok-blog` module.

## Responsibilities

- Exposes the blog storefront root view used by `apps/storefront`.
- Keeps blog-specific storefront UI inside the module package, including the
  [four listing layouts and three article layouts](../docs/README.md#martfury-inspired-public-layouts).
- Participates in the manifest-driven UI composition path through `rustok-module.toml`.
- Serves native RSS 2.0 through the Blog-owned feed projection (newest 25 public posts in first-publication order, ignoring pins), mounted as `/blog/feed.xml` and `/{locale}/blog/feed.xml` by the Leptos storefront host; deploys with `NEXT_PUBLIC_STOREFRONT_URL` or `NEXT_PUBLIC_SITE_URL` configured for absolute, trustworthy public links.
- Owns dual-path read access for published posts and selected `?slug=` rendering.
- Article layouts suggest up to three other published articles in the same
  channel. They list the current category first, then fill from the unfiltered
  Blog listing without including the open article. The archive's filters and
  cursor never carry into this section. This matches the Next.js article view.
- A nonblank `?q=` uses the canonical `rustok-search-storefront` native/GraphQL
  transport, not a substring filter on the Blog post page. It applies `category`,
  `tag`, locale and a nine-result offset before rendering canonical Blog cards;
  `?page=` is Search-only. Plain feeds still use Blog's pinned-post keyset
  cursor (`postsCursor`). A stale feed cursor cannot poison a search request;
  the public Search projection is validated and malformed metadata is surfaced
  as an error rather than silently disappearing.
- Renders the selected post's approved public comments from the Comments-owned projection; pending, spam, trash, and deleted comments never enter the storefront DTO.
- Composes the reusable Comments-owned public composer with a Blog-owned post-bound command; the browser cannot choose a generic Comments target.
- Owns public comment pagination through the `commentsPage` route query. Page parsing, upper bounds, total-page calculation, and canonical first-page clearing live in the framework-free `comments_pagination` policy. Both storefronts cap navigable pages at 10,000. If moderation removes the requested page, the visible page remains the one fetched and Previous returns directly to the last remaining page.
- Keeps storefront shell copy, selected-post route/query state, fetch request state, and presentation view-model helpers in framework-agnostic modules so Leptos remains a thin render/host-context adapter.
- Keeps Leptos render/bind code in `storefront/src/ui/leptos/mod.rs`; `storefront/src/lib.rs` only wires modules and re-exports `BlogView`.
- Native Leptos `#[server]` calls are isolated in `transport/native_server_adapter.rs`, with GraphQL kept as the required parallel selected path in `transport/graphql_adapter.rs` behind the build-profile-selected facade.
- Both write transports require authenticated `comments:create`, exact tenant scope, an enabled Blog channel, and a published post visible in the current channel before calling the Comments port.
- Native SSR transport receives DB and `TransactionalEventBus` through `HostRuntimeContext`; this package does not depend on host-framework runtime context.
- The native `blog/storefront-data` endpoint treats the middleware-resolved `TenantContext` as authoritative; only when that context is absent may a tenant fallback be supplied, and that fallback must exactly match the configured host tenant.

## Editorial homepage

The [Editorial Blog starter](../../rustok-pages/README.md#editorial-blog-starter)
composes the Blog overview from Page Builder sections. This package supplies
only the published Blog cards and topic links for admitted slots. The topics
come from Blog’s bounded public category directory, not from the current post
page. Page order and copy stay on the Pages artifact; search and filters go to
the archive.
Without an assigned editorial layout, the normal Blog list is still available.
Archive, category and tag link construction belongs to the shared routing
core; it is available to the default non-island storefront as well as SSR.
Only the editorial feed selection and presentation remain SSR-gated. The
[scoped Blog check workflow](../../../../.github/workflows/xtask-blog-check-evidence.yml)
checks the default storefront package separately from the backend/Admin and
runs the three exact localized archive-link routing cases.
[Run 51851355908](https://github.com/RusTokRs/RusTok/actions/runs/51851355908)
passed the independent default-feature Storefront check and all three exact
routing cases with no default features on `06e2535`. The separate
[mounted native Content storefront fixture](https://github.com/RusTokRs/RusTok/actions/runs/51851355758)
passed with demo off/on at that revision. Broader client acceptance remains
separate.

## Entry Points

- `BlogView` — root storefront view rendered from the host storefront slot registry.
- `BlogDiscussion` / `BlogDiscussionProps` — isolated interactive discussion and its serialized SSR snapshot (`comment-island`). The snapshot carries the exact post revision and both content/UI locale identities; malformed island payloads return a stable startup error before replacing the server markup. The Storefront host binds the public request tenant to AuthProvider, which restores the HttpOnly session; the island does not read a persisted access token. Anonymous visitors can mount the discussion while the Comments composer requires authentication. Mounted session restore and mutation verification remain pending.
  SSR-only builds compile the public thread and native write endpoint, but not
  the browser composer and its submission adapter.

## Interactions

- Consumed by `apps/storefront` via manifest-driven `build.rs` code generation.
- Uses native `#[server] -> HostRuntimeContext -> PostService/CommentService -> owner ports` on the SSR/hydrate path and the `rustok-blog` GraphQL post adapter on the headless/CSR path.
- Public slug reads use the [Blog read port](../ports/README.md) so the owner
  applies publication and channel visibility before resolving translations.
- GraphQL exposes approved public comments as the nested `GqlPost.publicComments` field, while the native adapter maps the same owner projection into `BlogPostDetail.publicComments`.
- Both transports receive the normalized comment page and use the same fixed page size. GraphQL serializes bounded `commentsPage/commentsPerPage`; native passes the same values into the owner list filter.
- The `rustok-comments-storefront-support` component owns editor/form state and submits a canonical `RichTextDocument`; Blog supplies only its exact post-bound action and selected reply parent.
- Discussion ordering is iterative and cycle-safe; orphaned replies remain visible and indentation is bounded. Comments unavailability and timeouts never render cached snapshots or enable replies; both transports show an explicit availability message and hide the composer. Those decisions live in `core/discussion.rs`.
- Reactions observe the canonical reactive Auth owner and discard callbacks from previous auth scopes; the Next consumer uses the existing storefront host auth hook and freshness fence. Token refresh refetches owner state without deriving actor identity from token strings.
- Reactions are rendered by the canonical `rustok-reactions-storefront::ReactionBar` using the exact positive Blog revision supplied by both native and GraphQL post details. Counts/revisions remain decimal strings and every mutation outcome is followed by a canonical owner read.
- Consumes the host-provided effective locale from `UiRouteContext`, reads the stable selected-post query key `slug`, and reacts to `commentsPage` through the shared route writer without losing the selected post.
- Should remain compatible with the host storefront slot and generic module page contract, including locale-prefixed routes via `UiRouteContext::module_route_base()`.

## Documentation

- See [CRATE_API.md](CRATE_API.md) for full contract specification.
- See [platform docs](../../../../docs/index.md).

## Verification boundary

This continuation adds pure discussion/search policies, canonical controls and the actual SSR-to-WASM discussion mount path. The Next Blog utility tests exercise exact reaction wire values and uncertain-write reload ordering. Mounted browser accessibility, authenticated Leptos persistence/reload and cross-client end-to-end parity still require runtime evidence; source checks do not certify those outcomes.

Comment retries in the Leptos discussion retain the exact actor, tenant, post, locale, parent and payload command identity until its own current-scope acknowledgement. A full 32-entry unresolved journal refuses new commands rather than evicting uncertain ones; existing retries remain available. The composer refuses overlapping submits and reply changes while pending. The interactive comment thread is keyed by the rendered Auth generation and readiness, so a retired Action cannot display feedback in the replacement scope; reply target and draft are remounted on Auth transitions (including refresh). A stale callback cannot capture the replacement actor. The mount-level actor/payload journal survives subtree replacement, and retired Auth scope responses cannot clear it or report success. This is a mount-local fence, not durable cross-reload deduplication; mounted concurrency and response-loss tests remain pending.
