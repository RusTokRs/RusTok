# RusToK UI Auth

`@rustok/ui-auth` owns shared TypeScript authentication DTOs, error mapping,
and browser-session metadata helpers for RusToK frontend hosts.

## Boundary

- `@rustok/ui-auth/browser` is the browser adapter used by the Next storefront.
- Rust framework-neutral auth contracts live in `crates/ui/rustok-ui-auth`.
- Leptos signals, contexts, guards, and native server functions remain in
  `crates/modules/rustok-auth/ui`.
- Server authentication, authorization, token issuance, and tenant authority
  remain owned by the Auth and RBAC modules.

Do not add React, Next.js, Leptos, Dioxus, GraphQL execution, or domain policy
to this package. A host may adapt these values to its framework lifecycle but
must not fork the auth/session vocabulary.

## Entry point

```ts
import { getClientAuth, type AuthSession } from "@rustok/ui-auth/browser";
```

An absent tenant cookie is an empty value, never an invented `demo` identity. The host resolves
its tenant and must reject a foreign browser-session tenant rather than replace that scope.
A bearer without its tenant is not an authenticated or guest observation. The
host must not use a browser cookie to supply a missing request tenant.
The Next storefront observes this reader in its host-owned auth binding, and checks a fresh
snapshot before mutation continuations. Access tokens are not passed through RSC props.

Both the server and browser adapters use the same `admitStorefrontSession`
contract. Duplicate cookie names, malformed encodings, oversized bearers and
orphaned credentials produce an invalid observation, not an authenticated
viewer. Server components read the raw Cookie header and use
`storefrontAccessToken` to avoid selecting a duplicate or forwarding a bearer
for a different tenant. The account banner reads the verified Auth `me` query,
not the deprecated user-cookie projection.
