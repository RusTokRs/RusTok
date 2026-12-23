# rustok-reactions-ports

Reactions-owned portable DTOs, bounded identities, catalog, authorization
decisions, subject provider and read/write contracts. The base graph has
no ORM, host context, owner runtime, or transport implementation.

Producers own subject existence, lifecycle, current revision, visibility and
authoritative reaction policy. Reactions owns actor state, aggregate rows,
command receipts and cleanup. The optional feature of a host selecting a
Reactions owner is distinct from a producer using these contracts.

Native factories use the separate `rustok-reactions-embedded` composition
package; never import that package from a portable caller.
