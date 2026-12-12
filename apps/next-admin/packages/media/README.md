# @rustok/media-admin

Module-owned Next-admin surface for the Media module: tenant media library
(server-paginated list, usage, delete) over the shared `rustok-media` GraphQL — the same assets
the Rust FFA admin manages and page-builder images reference. Uploads remain
with the owning modules' flows.

The library shares the picker delivery-URL validation and displays non-addressable files as text, not broken links. Pagination is scoped to the current authenticated session and tenant.
