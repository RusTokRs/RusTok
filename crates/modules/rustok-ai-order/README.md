# rustok-ai-order

For full public interface and operational contract definitions, see [CRATE_API.md](CRATE_API.md).

## Purpose

`rustok-ai-order` is a domain-owned AI support crate for order verticals.

## Responsibilities

- Own order AI vertical contracts (`order_analytics`, `order_ops_assistant`).
- Keep order automation/suggestion logic outside `rustok-ai` core runtime.

## Interactions

- Uses `rustok-ai` execution runtime.
- Describes advisory tasks. Distribution optionally binds the Order status reader to AI.

## Entry points

- `register_order_ai_verticals`


## Dependency boundary (re-verified)

- `rustok-ai-order` intentionally depends only on `serde`/`serde_json` and owns pure domain contracts.
- Provider calls, model runtime, and direct handler execution remain in `rustok-ai` (server runtime crate).
- The embedded reader supplies status only. Neither task receives checkout or mutation access.

## Docs

- [Module docs](./docs/README.md)
- Adapter controls are composed by the `rustok-ai` Leptos and Next.js admin
  surfaces; this support crate does not expose a standalone order-admin route.
- [Platform docs index](../../../docs/index.md)
