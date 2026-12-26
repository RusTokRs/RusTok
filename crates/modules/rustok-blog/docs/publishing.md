# Publishing an article

## From draft to storefront

1. **Create the draft.** Supply the target locale, title, canonical rich-text
   document and a new command UUID. Keep that UUID and the exact input until
   the outcome is known. A replay of the committed creation returns the same
   post ID. Load its detail separately if the caller has read authority.
2. **Edit a specific revision.** Send the revision you loaded and a command UUID
   for this edit. Omit unchanged fields. For nullable fields, distinguish
   clearing a value from keeping it. A replay uses the original patch and
   revision. A confirmed stale edit requires a fresh read and editorial review.
3. **Preview the draft.** An authorized author or editor mints a token. The
   bearer is returned once; the database retains its digest. TTL defaults to
   168 hours and accepts 1–720. REST preview uses the
   `x-blog-preview-token` header. Routed GraphQL preview also enforces the
   request's storage scope. Leaving draft revokes tokens in the transaction.
4. **Publish.** Publish immediately or set a due timestamp on a draft. The
   `runtime` scheduler uses host worker admission and checks the timestamp and
   current revision before committing publication and its event. If a due
   draft stays private, check the host's full/worker role, current Blog
   admission and the [scheduled-publish CLI report](../cli/README.md#publish-scheduled-posts).
5. **Read through the storefront.** A public request needs a published article
   visible on the selected channel. Unknown, hidden and unpublished records
   give the same absent result through the [published-read port](../ports/README.md).
   The response identifies the actual locale used.

Published posts may be unpublished to draft or archived. Restore returns an
archived post to draft. A former slug can resolve through an owner redirect;
post deletion retires its aliases. The Leptos client replaces the selected slug
after lookup. Permanent HTTP redirection still requires host route preflight.

## Calling the API

The [OpenAPI registration](../src/controllers/openapi.rs) lists Blog HTTP
operations and DTOs. The host exposes its assembled reference at
`/api/openapi.json` when enabled. The [query](../src/graphql/query.rs) and
[mutation](../src/graphql/mutation.rs) roots own the GraphQL contract. For
wire shapes, status codes and rejection extensions, use the
[working REST and GraphQL edit requests](../tests/post_edit_transport.rs).

Post edits use `command_id` in REST and `commandId` in GraphQL. Retain the
request after an uncertain response. Post list cursors are tied to their sort.
Start a new page sequence after changing sort. A bulk lifecycle request accepts
up to 100 IDs and returns successes and failures per ID; retry only the
applicable entries. [Rust command contract](../CRATE_API.md#replayable-post-creation)

## Widgets and homepages

Page Builder stores widget configuration under `props`. Blog validates props
and resolves data with the current reader's authority. Use the catalog,
validation and preview operations under `/api/blog/widgets/` or the matching
GraphQL roots. Preview is read-only. See the [widget scenarios](../tests/widgets.rs)
and [admin integration](../admin/README.md). For channel sites configure
**Pages → Homepages**. The Blog setting `storefront_home_page_id` supplies an
optional overview for a site without a channel.

## Feature boundaries

Blog provides drafts, preview, scheduled publication, category/tag filters and
post likes. Tag/category archives are filtered lists. Article bodies have no
inline image, table or embed editor. There is no trash or revision-history UI.
The reader composer creates comments; readers have no edit, delete or report UI.
Ordinary REST article reads require authentication; draft preview uses its own
bearer. Newsletter distribution, membership and paid access have separate owners
or require additional capabilities.
