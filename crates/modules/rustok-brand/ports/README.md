# Brand public contracts

The transaction-bound Brand reference read admits active Brand identities in
the caller's tenant. The host supplies the native owner implementation with
the same borrowed transaction as the Product write. This base package has no
database, Brand runtime, or Product runtime dependencies.

A partial result means one or more requested references were not admitted.
Consumers must check exact tenant and set equality before storing links.
The provider retains the admission fence until the caller commits or rolls
back. No remote transaction adapter is currently advertised.

## Selected catalog and commands

`BrandCatalogReadPort` publishes seven owner operations: exact ID and slug
lookups, list, active reference validation, batch lookup, category list and
bounded active storefront directory. The directory and reference proof return
the effective tenant; the consumer validates the exact response scope. DTOs
and the pure Media logo presentation validator are canonical here, re-exported
by the owner for compatibility. No ORM, owner runtime or database connection is
in the portable package.

`BrandCatalogWritePort` publishes create, update and delete. The admitted
administrator supplies a bounded `PortContext` and durable command identity.
The owner admits the key before any current Brand/Media checks, commits its
response receipt and lifecycle Outbox event with the mutation, then returns.
Same key/payload replays the original result; changed intent conflicts. A
three-state patch distinguishes absent, null and a supplied logo/banner/site.

Commerce GraphQL selects the host provider, including explicit absence, rather
than instantiating Brand. The three GraphQL mutations accept an optional
`idempotencyKey`: old callers continue working with one invocation identity,
but only explicit stable keys support retry across requests. The owner-local
legacy CRUD APIs remain for existing same-owner native UI and fixtures; this
does not claim browser parity or a remote Brand transport.
