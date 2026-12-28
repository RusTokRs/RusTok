# FORUM-24H storefront topic routes

`forumStorefrontTopicRoute(locale, shortId, slug)` returns a canonical route
or a redirect to an authorized topic. It returns null for deleted routes.
`forumStorefrontTopicRouteDecision(locale, shortId, slug)` adds the FORUM-24K
`GONE` decision with a null canonical target.

Both fields derive `StorageScope` from the active request and validate the
actor and channel context before reading. The same binding scopes current
routes, historical aliases, merge redirects, and FORUM-24J deletion snapshots
and their channel lists. Live and redirect targets require the current topic
and category audience checks. `GONE` requires an eligible snapshot for the
latest generation of a currently deleted topic. Missing or restricted
routes return null.

See the [route contract](../contracts/forum-topic-route-storefront-graphql.json)
and [deletion disclosure](../contracts/forum-topic-route-authorized-gone-transport.json).
