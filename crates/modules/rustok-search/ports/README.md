# rustok-search-ports

Search owns the transport- and storage-independent projection document, page,
refresh scope, ranked Product axis request/witness/admission DTOs, and input bounds here. A source can construct projection data
without Core, SeaORM, the Search engine, or workspace patches.

The default feature set has no host dependencies, and all features remain
free of Core and storage drivers. Ranked Product axis DTOs live in the default
feature set and are re-exported from the separate native bridge; an owner can
publish a generic borrowed-transaction contract without Core or SeaORM. Native
providers inside the same server depend on [`rustok-search-embedded`](../embedded/README.md)
and import registration and source factories from `rustok_search_embedded`.
That bridge uses the existing Core runtime extensions and SeaORM transaction;
there is no Search registry or re-export in Core. The projection data does
not grant public admission: the host still applies tenant, channel, and live
publication policy at query time. This package is not a module installer.

A selected trusted native owner whose indexed documents do not require a live
audience policy can explicitly register source names through
`rustok_search_embedded::register_public_search_sources`. Search consumes these declarations
without a host-maintained module list. Gated owners must register publication
policies instead; unknown sources remain denied. This embedded declaration is
not a grant for untrusted portable or dynamic modules.

## Projection page admission

A source page may contain no visible documents and still advance its opaque
cursor over filtered owner candidates. `SearchProjectionPage::validate_bounds`
checks the requested page size and nonempty cursor of at most 8 KiB.
The owner driver checks every cursor seen in a rebuild, not only the immediate
predecessor, and rolls back before it can replace the live source scope on
malformed or repeated cursors. `validate_projection_child_page` verifies a
complete bounded page of strictly increasing non-nil IDs after the previous
ID before any child replacement; a short page terminates the scan. These
checks do not decide owner visibility or claim a deadline for an entire rebuild.

## Embedded public ranked queries

Enable `public-query` to use `public_query::PublicRankedSearchPort`.
The trusted scope type is available without the API crate's server feature.
The caller supplies trusted tenant/Channel context and the module/entity from
its registered publication. The host checks Channel admission and any
transport quota before invoking the port. Search requires a gated source,
transforms the term, checks current visibility before ranking and paging,
and returns only IDs, titles and whether another page exists. Limits are
1–50 hits, a 10,000 offset, and a 200-character term. Unavailable admission
does not fall back to an unscoped query. This feature does not require the
Search runtime or a storage driver. It does not expose a network endpoint.
