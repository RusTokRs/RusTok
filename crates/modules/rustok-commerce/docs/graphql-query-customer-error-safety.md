# Commerce GraphQL storefront-customer error safety

## Current boundary

The GraphQL storefront uses the host-selected Customer owner for buyer identity checks in
queries and mutations. Mounted schemas use their selected binding; detached schemas
provide explicit host inputs. Commerce does not construct a local customer provider
when that binding is absent or refuses a request.

The shared REST and GraphQL identity adapter passes the authenticated user to
`CustomerReadPort`, bounds the read with a two-second deadline, and verifies the
returned tenant, user, and non-nil customer ID before using the projection. The GraphQL
context uses the admitted actor and request locale and channel when available. Missing
identity requires both `NotFound` and `customer.customer_by_user_not_found`; failed or
unavailable reads are not treated as guest access. The schema and Customer owner
contract are unchanged.

## Public envelopes

Non-identity failures are classified only by `PortErrorKind`.

| Owner kind | Public code | Public message | Retryable |
| --- | --- | --- | --- |
| Validation | `CUSTOMER_REQUEST_INVALID` | `Customer query is invalid` | false |
| NotFound | `CUSTOMER_RESOURCE_NOT_FOUND` | `Customer data was not found` | false |
| Conflict | `CUSTOMER_STATE_CONFLICT` | `Customer state conflicts with this query` | false |
| Forbidden | `CUSTOMER_ACCESS_DENIED` | `Customer query is not permitted` | false |
| Unavailable / Timeout | `CUSTOMER_TEMPORARILY_UNAVAILABLE` | `Customer data is temporarily unavailable` | true |
| InvariantViolation | `CUSTOMER_OPERATION_FAILED` | `Customer query could not be completed safely` | false |

The complete owner `PortError`, owner message content, owner code, and owner retryability are not copied into the GraphQL response.

## Bounded diagnostics

The Commerce transport keeps only bounded error diagnostics: closed owner kind, code length,
retryability, and owner-message shape or length. It does not log the complete owner
error or raw owner message. The historical source-only evidence JSON remains unchanged;
it describes the earlier diagnostic pass, not the current owner selection.

## Intended checks

```bash
node scripts/verify/verify-commerce-graphql-query-customer-error-safety.mjs
node scripts/verify/verify-customer-owner-error-diagnostic-safety.mjs
node scripts/verify/verify-customer-read-policy-context.mjs
node scripts/verify/verify-customer-read-local-context.mjs
cargo check -p rustok-commerce --lib
cargo check -p rustok-customer --lib
```
