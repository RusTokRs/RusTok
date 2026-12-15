# RusTok Search Mobile

Module-owned Flutter storefront search UI. The host provides `SearchRepository` and effective locale; result URL navigation remains host-owned.

- `repository.dart`: canonical storefront search, suggestions and filter presets through existing GraphQL surfaces. It preserves document suggestion identities and validates the owner’s 256-byte query limit/control-character rule.
- `screens.dart`: debounced suggestions, presets, scope-aware pagination and retry states. A failed next page retries the same offset without dropping results; repeating the same query preserves the prior snapshot on failure and retries offset zero. Document suggestions can open through the host, while unsupported suggestions fall back to a query.

Mounted at `/search` by `rustok_frontend_mobile`.
