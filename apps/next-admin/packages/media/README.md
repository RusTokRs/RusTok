# @rustok/media-admin

Module-owned Next-admin surface for the Media module: tenant media library
(server-paginated list, usage, delete) over the shared `rustok-media` GraphQL — the same assets
the Rust FFA admin manages and page-builder images reference. Uploads remain
with the owning modules' flows.

The library shares the picker delivery-URL validation and displays non-addressable files as text, not broken links. Pagination is scoped to the current authenticated dashboard document and tenant. Library and image picker recover out-of-range pages with one fresh first-page owner read, preserving filters and session; malformed or foreign list results fail closed. Deletion is exclusive across library rows, disables paging during the mutation, and refreshes owner truth on every completion, including unconfirmed failures. No automatic mutation replay is performed. Browser and typecheck evidence remain pending.
