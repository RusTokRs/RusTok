# forum-search-canonical-route-cutover

Status: source-ready / unvalidated; source-ready / maintainer execution pending.

This owner note records the source boundary required by the static contract. Runtime execution, compiled verification and admission remain maintainer-owned; no runtime result is claimed here.

## Source contract

Tests, Cargo, formatting, and CI were not run by the implementation agent; this note records source review only.

- source-ready / maintainer execution pending
- No compatibility fallback is added
- full Forum Search projection rebuild
- A canonical route is not an authorization token
- No tests, Node verifiers, formatting, Cargo commands

Existing indexed Forum documents carrying obsolete UUID-query route envelopes remain non-navigable.
A full Forum Search projection rebuild is therefore required for such documents;
the current projection supplies exact owner routes and never reconstructs them in Search.
A canonical route is not an authorization token: current owner admission still gates delivery.
`implementation-plan.md` remains the only authoritative roadmap for verification status.
The original source-only slice is not evidence of a deployed PostgreSQL reindex.
