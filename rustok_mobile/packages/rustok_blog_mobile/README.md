# RusTok Blog Mobile

Module-owned Flutter storefront UI for published Blog posts and public comments. The host provides `BlogRepository`, effective locale and tenant UUID; GraphQL queries use the existing Blog owner surfaces.

- `repository.dart`: cursor-paginated public posts, slug detail and public comment availability. Missing pagination fields and invalid comments states are errors, not empty results.
- `screens.dart`: refreshable list/detail, canonical slug redirects and comment pagination. A failed list refresh retains loaded posts and retries the first page without discarding the current cursor; only a successful refresh replaces the snapshot. The article and loaded comments remain visible during a comment-page failure; disabled, read-only, unavailable and timeout states are handled separately.

Mounted at `/blog` by `rustok_frontend_mobile`; canonical search links under `/modules/blog?slug=...` are redirected by the host.
