# Commerce GraphQL channel error safety

`storefrontPricingChannels` reads the active directory from the
`ChannelPublicOptionsReadPort` selected by the host. It shares this Channel-owned
contract with the native Pricing storefront. There is one directory read, no
pagination cap, and no fallback to a concrete Channel service. The existing
Commerce tenant/module and request-channel admission checks still apply.
The directory call uses the trusted tenant, a service actor, a dedicated read
claim and a two-second deadline.

Mounted Pricing storefront queries use the selected
`ActiveChannelSelectionPort` for the request channel's exact active identity.
Pricing catalog, product, quote, and price-list reads use the host-selected
`ActiveChannelSelectionPort` for canonical Pricing scope. A missing provider
does not fall back to local Channel storage or silently broaden a scoped
request. Detached schemas retain the explicit embedded composition.
Cart/checkout admission and price writes are unchanged.

The port owns ordering, active filtering, and tenant display names. GraphQL
preserves that ordering and the existing `id`, `slug`, `name`, `isDefault`,
`isActive`, and `status` fields. Each returned row is active. Pricing admin,
which can also list inactive channels, is outside this boundary.

The transport maps only the port error category to a public error. A missing
provider, timeout or unavailable owner returns
`CHANNEL_TEMPORARILY_UNAVAILABLE` with `retryable: true`. Invalid requests,
missing resources, conflicts and projection failures use bounded static
envelopes. Provider codes, messages, context, database and serialization
payloads never cross the GraphQL error boundary or enter its diagnostics.

Focused checks:

```sh
node scripts/verify/verify-commerce-graphql-query-channel-error-safety.mjs
cargo test --locked -p rustok-commerce --test graphql_runtime_parity_test storefront_graphql_pricing
```
