# FORUM-24A topic route identity owner

`ForumTopicRouteService` builds canonical paths as
`/{locale}/forum/t/{short_id}/{slug}`. The short ID is the first 64 bits of the
topic UUID rendered as 16 lowercase hexadecimal characters. A collision in
the same storage scope and locale fails closed.

The append-only alias ledger stores redirect or gone decisions. Redirect
resolution derives the current canonical route from the target topic and
the stored locale. The storefront checks visibility before disclosing the
route decision.

See the [route identity contract](../contracts/forum-topic-route-identity-owner.json).
