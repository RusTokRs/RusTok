# RusTok Order Mobile

Module-owned Flutter order list/detail UI shared by customer and operator hosts. The host supplies `OrderRepository`; GraphQL methods keep storefront and admin access boundaries distinct.

- `repository.dart`: authenticated storefront order queries and tenant-scoped operator order queries. Lists request 20 items and validate the echoed page/size, total and `hasNext`; an empty page cannot claim another page. The GraphQL `Int` page is bounded to signed 32-bit values. Detail responses must match the requested order ID (case-insensitive). Only consistent, explicit GraphQL `UNAUTHENTICATED` or `PERMISSION_DENIED` errors are mapped to `OrderAccessException`; transport, mixed and unknown errors remain generic.
- `screens.dart`: list, status filtering, detail and retry states; `OrderSurface` selects the host-specific repository methods. Storefront hosts can provide `onSignIn` for unauthenticated access; permission-denied access does not offer retry, and a null order is distinct from an error. An access failure clears previously displayed list items; transient or malformed pagination keeps them and retries the same page. Changing status or surface invalidates late list responses, and detail rejects mismatched order IDs.

Mounted at `/orders` by both mobile hosts; admin access remains permission-controlled by the server. The storefront host preserves the requested order through sign-in.
