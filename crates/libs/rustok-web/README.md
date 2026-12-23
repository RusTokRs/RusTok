# rustok-web

## Purpose

`rustok-web` owns small Axum HTTP boundary helpers used by server and module HTTP
adapters.

## Responsibilities

- Provide shared HTTP error envelopes and response mapping.
- Keep Axum controller adapters consistent.
- Host reusable web-boundary helpers that are not domain logic.
- Protect outgoing cookie fields using the HTTP host's explicit HTTPS decision.
- Serve release-qualified content-addressed browser assets with immutable caching, strong ETag validation, strict 404s, and dual N/N+1 retention.
- With the opt-in `richtext-assets` feature, serve the shared editor frame,
  manifest-selected script, stylesheet and stable Leptos adapter without
  depending on the Content module.

## Entry Points

- `HttpError`
- `HttpResult`
- `ErrorBody`
- `port_error_to_http_error`
- `json_response`
- `BrowserAssetRegistry`
- `ReleaseQualifiedAsset`
- `ReleaseAssetSet`

## Interactions

- Used by `apps/server` and module HTTP controllers for shared response mapping.
- Maps typed module port errors into matching HTTP status codes while hiding infrastructure details.
- Carries exact optional owner `retryable` advice, preserving false and omitting unknown advice;
  neither status nor message text determines that field.
- Does not own runtime composition, domain errors, FBA metadata, CLI contracts, or UI transport.
See [CRATE_API.md](CRATE_API.md) for the formal public API surface and contract invariants.

See [docs](docs/README.md).
