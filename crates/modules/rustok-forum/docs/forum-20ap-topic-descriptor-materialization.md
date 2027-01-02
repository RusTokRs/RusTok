# FORUM-20AP initially non-public topic descriptor materialization

Status: source-ready / unvalidated; source-ready / maintainer execution pending.

This owner note records the source boundary required by the static contract. Runtime execution, compiled verification and admission remain maintainer-owned; no runtime result is claimed here.

## Source contract

- # FORUM-20AP initially non-public topic descriptor materialization
- source-ready / unvalidated
- Descriptor creation is not recipient authorization
- retryable selected capability withdrawal; no historical public-only check

Tests, Cargo, formatting, and CI were not run by the implementation agent; this note records source review only.

## 2027-01-02 selected authority cutover

The prior public-only branch has been removed. Selected capability withdrawal
returns retryable capability unavailable, including audience, direct candidate
and open authorization against an existing descriptor. The real SQLite
initially non-public descriptor scenario passed in the 369-case scoped Forum
verification; live deployed evidence is not claimed.
