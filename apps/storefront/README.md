# RusToK Storefront (Leptos)

The responsive header exposes the same registered navigation on small screens
through a native checkbox, without requiring hydration. Search, language and
owner action controls remain available. Browser verification is pending.

## Purpose

`apps/storefront` owns the Leptos-based storefront application for RusToK.

## Responsibilities

- Provide the Rust-first SSR storefront host.
- Mount module-owned storefront Leptos packages through manifest-driven wiring.
- Keep the Leptos storefront path aligned with `apps/next-frontend` at the contract level.

## Entry points

- `src/main.rs`
- `src/lib.rs` — module and canonical Pages route composition
- `src/modules/*`
- generic module route `/modules/{route_segment}`

## Interactions

- Uses `apps/server` through GraphQL and Leptos `#[server]` transport paths.
- Composes cross-module storefront workflows only through public owner contracts; `SearchStorefrontComposition` connects product-owned public catalog options to search-owned UI props.
- Mounts module-owned storefront packages from `crates/modules/rustok-*/storefront`.
- Consumes tenant-aware SEO runtime from `rustok-seo` through the shared Rust renderer `rustok-seo-render`.
- Stays in architectural parity with `apps/next-frontend` while remaining the Rust-first storefront host.

## Build composition

Default builds select Blog, Forum, and Profiles via `ui-blog`, `ui-forum`,
and `ui-profiles`. Without default features, `ssr` does not select these UI
packages. Build plans select them from the target snapshot; the server's
`mod-profiles` forwards `ui-profiles` only when Storefront is embedded. Without
it, the generated storefront has no Profiles registration. Live native
membership changes still require a candidate build and activation boundary;
selecting compile features does not change the serving composition.

Native Commerce checkout and its Cart, Fulfillment, Order and Payment
surfaces select together through `ui-commerce`. These surfaces already
require Commerce admission; selecting one of their backend owners independently
does not mount a checkout route. The default storefront keeps all five.
Without Commerce, Product retains the catalog and its read-only Cart
presentation types, not Cart's native server registrations or the Commerce
runtime. Cart declares native functions only for its own SSR or browser
hydration build, even if the host has globally enabled Leptos SSR.
The Product buyer asset feature still requires the native Commerce
surfaces so its Wasm client and server functions stay paired.

The SSR module UI generator reads the build job’s `RUSTOK_MODULES_MANIFEST`
when supplied, or workspace `modules.toml` for ordinary builds. The snapshot
selects generated UI registrations; corresponding managed Cargo features must
be selected before compilation. Without `ui-forum`, the Forum-specific SSR
route mounts are also absent.

## Standalone CSR tenant

Set `RUSTOK_TENANT_SLUG` (or `NEXT_PUBLIC_TENANT_SLUG` /
`NEXT_PUBLIC_DEFAULT_TENANT_SLUG`) in the environment **when building** the WASM
bundle. The first nonempty value is embedded as a public routing hint for one
storefront tenant; it is not a credential and cannot replace server tenant
resolution. Rebuild when changing the tenant. Without a usable hint the CSR
host shows an availability error; it does not infer the store from an admin
session or an unbound module-list meta tag. See [app docs](./docs/README.md).

## Known Limitations / Pending Implementation

- Blog discussion startup no longer requires a persisted access token; it
  binds the document tenant and delegates cookie restoration to Auth UI.
  Real mounted WASM, HttpOnly refresh and comment/reaction write verification
  remain pending.

- The shared Cart/Product client now has a source-level landing event consumer and count
  publisher, and Product receives the same host-supplied Cart capability as the drawer. These
  paths remain release blockers until the locked native/WASM builds and real mounted tenant,
  auth, navigation, in-flight and server-admission tests pass. See the [storefront contract](../../crates/modules/rustok-page-builder/storefront/README.md#purchase-and-cart-bridge).
- The client is included only with built Product buyer assets and a request CSP nonce. Without
  it, the SSR Cart trigger remains disabled and landing controls must report unavailable. A
  stopped or externally navigated owner does not remount in the same document; reload is required,
  and reload itself does not prove cancellation of an earlier transmitted request. Product selection
  writes preserve current host-owned query values and return the effective URL; a changed product
  handle or ambiguous query is refused rather than merged with a stale Product snapshot.
  Both Product and Cart URL writes revalidate the encoded result against the same
  256-pair and 16 KiB query limits as SSR and CSR. An oversized result is refused
  before history changes, preserving the current URL.
- Home and module SSR pass the request nonce to trusted module styles/scripts, including a Pages
  landing rendered in a home slot; nonce-bearing HTML responses are `private, no-store`. Canonical
  Pages compositions with a nonce cannot return a cached ETag/304. The new host response and
  module SSR nonce tests have not yet been run in the real workspace; mounted hydration, navigation
  and enforced-CSP behavior also need CI/maintainer verification. Synthetic browser tests do not
  certify the deployed host.

## Docs

- [App docs](./docs/README.md)
- [Platform docs index](../../docs/index.md)


## Optional locale-free shopper addresses

Set the Channels module's `hide_storefront_locale_prefix` switch to use bare
storefront document URLs for shoppers. Bare URLs use the admitted
`rustok-storefront-locale` preference, or the site's default language.
The language picker uses a same-origin localized link to update that preference;
shop URLs still use the Commerce-owned per-language segments. Bare document
responses are private and never emit revalidation validators. Explicit localized
URLs remain available to visitors without a shopper preference and to search
engines; they remain the canonical identities. Public assets and RSS are not
subject to shopper preference redirects.
