# rustok-channel-ports

`ChannelIndexIdentityReadPort` returns a tenant's identity generation and UUIDs
from the same Channel snapshot. Read the generation alone, all UUIDs, or the
UUIDs matching a bounded set of canonical slugs. Matches use identity
membership, including inactive Channels. Slug selectors must be nonempty,
unique, edge-trimmed, ASCII-lowercased, NUL-free and at most 100 UTF-8 bytes
each. Invalid selectors fail at the shared typed boundary before owner SQL or
gRPC dispatch. The PostgreSQL owner uses the same Unicode edge trim and ASCII-only lowercase for stored slugs and its identity-generation trigger; non-ASCII case variants remain distinct.

The optional `grpc-client` and `grpc-server` features provide the
`rustok.channel.v1.ChannelIndexIdentityService` adapter. The standalone service
validates exactly one service credential and the non-nil tenant allowlist
before delegating to the owner. Duplicate authorization metadata is rejected,
even when both credentials agree. Both embedded and remote callers must supply a nonblank service actor,
the identity-read claim, a tenant UUID and a deadline of at most 30 seconds.
The gRPC server validates the selector and the owner response before returning
it; the client independently checks tenant, generation, membership bounds and
UUID ordering. The client bounds the entire RPC locally as well as sending
the gRPC deadline; the server independently bounds the owner call. Both use
the existing workspace Tokio runtime only when the gRPC feature is enabled.
These are source changes; execution evidence remains pending. See [standalone Channel configuration](../README.md#standalone-index-identity-service).

For an embedded resolver that already holds a PostgreSQL transaction, enable
`embedded-read` and use `ChannelIndexIdentityTransactionReadPort`. It reuses that
transaction and applies the same service grant, tenant and deadline as the
regular identity port. The caller chooses the isolation level: use repeatable
read to share one snapshot with earlier reads. The port does not manage the
transaction.

## Active frontend identity

`ActiveChannelSelectionPort` verifies an active Channel by UUID, canonical slug,
or their exact pair. The shared verifier independently checks the returned
tenant, ID and slug. Missing or inactive identities are not an unscoped request.

With `embedded-read`, `ChannelActiveIdentityTransactionReadPort` reads the
exact identity inside an existing PostgreSQL snapshot. The caller chooses
repeatable read to correlate with domain facts; the port does not open or
finish a transaction. The revision-aware method observes a live identity or
retained tombstone at the requested revision floor. Inactive or deleted
identities return absence; missing or behind evidence requires retry. Neither
port knows or grants module eligibility, which belongs to Module Manager/Tenant.

`ChannelActiveIdentityReadPort` checks one exact Channel UUID against the
tenant in a trusted service context. Inactive, missing and foreign IDs return
the same negative result. The check uses the dedicated
`channel:active_identity:read` claim, not storefront module policy, so
authorized administrators can configure a Channel before public enablement.
The embedded provider is available in the shared host runtime; no remote
transport is advertised for this port.

The shared `admit_frontend_channel` helper checks the trusted request and
host-selected frontend identity via `ActiveChannelSelectionPort`, never a
module list. The unscoped request requires no Channel provider. GraphQL and
native storefront enabled-module lists return only Module Manager/Tenant
policy; no Channel allow/deny can change that list.

## Embedded language policy

`ChannelLocalePolicyTransactionPort<T>` reads the exact selected owner policy
on an existing transaction. `read_in` supplies display evidence only;
`read_for_authoring_in` pins the active storage scope and Channel until the
caller's commit or rollback. The latter requires a bounded service read claim
and exact Channel UUID and optional canonical slug. Consumers verify the
scope and explicit language using `authoring_locale_for`, which rejects an
inactive, invalid, foreign or disabled policy without renegotiating the locale.
This is not a remote transport or a new language owner. Historical receipts
do not acquire new language admission, and independent translations do not
need a Channel publication grant.

## Storefront language URLs

`ChannelLocalePrefixReadPort` returns only the selected Channel or verified Web
target's locale-prefix override. No override means the consumer may inherit the
tenant default; a missing provider or failed read keeps the language prefix.
The port requires the dedicated service claim and a bounded deadline. An
explicit target must still be attached to the selected Channel; a stale or
partial selection is rejected rather than inheriting channel settings.

`ChannelSectionRoutesReadPort` returns only custom Blog and Forum route
segments for the admitted locales, in request order. It verifies the live
Channel and explicit target (including attached non-Web targets) and excludes
default, reserved, and locale segments. A stale explicit target is rejected.
It does not grant module access or expose homepage assignments.

`ChannelShopRoutesReadPort` returns effective Shop routes for the selected
Channel, or default Shop routes for an unscoped request on a configured tenant.
An identified target must still belong to the selected Channel in the same
snapshot as its routing settings. A stale or incomplete target selection is
an error; an attached non-Web target inherits the Channel settings and only
an attached Web target can override them.
Only an unscoped request with no Channel records can read legacy tenant routes.
Inactive Channel records also prevent that fallback.

## Public channel options

`ChannelPublicOptionsReadPort` supplies the active tenant-owned directory for
public selectors. It returns only ID, slug, display name and default status,
without settings, targets, or inactive rows. One owner snapshot preserves
the existing display locale and ordering, with no pagination truncation. The
host-selected provider requires the `channel:public_options:read` service
claim and a bounded deadline. It does not replace module admission.

## Administrative channel options

`ChannelAdminOptionsReadPort` supplies an authenticated tenant's entire
directory, including inactive channels, for management selectors. Inactive
channels can still own records such as price lists. Channel owns ordering and
display names. The projection excludes settings, targets and credentials.

The caller must validate the signed-in user and tenant and authorize the
management operation before granting `channel:admin_options:read`. The selected
provider requires a non-nil user UUID, that dedicated grant and a bounded
deadline. Pricing admin grants it after product list/read permission checks.
This is a separate embedded port; the public directory remains active-only.

## Active channel selection

`ActiveChannelSelectionPort` resolves an explicit ID, normalized slug, or
matching pair to the tenant's canonical active identity. It reads no display
names, settings, target bindings or credentials. Missing, inactive and foreign
IDs are indistinguishable; an inconsistent pair is rejected. Callers use the
trusted `channel:active_selection:read` service grant and bound the deadline.
No selector means the caller selects its own unscoped behavior without invoking
the port. This read is not the write-time channel identity lock. The owner-controlled
[co-located native adapter](../embedded/README.md) is selected at composition
without bringing the full Channel runtime into a read-only service. The base
ports and gRPC client do not depend on that adapter.


The same package publishes the pure Shop/section route grammar
(`normalize_shop_segment`, `normalize_section_segment`, route defaults and
localized-map bound). It reuses the platform's storage-free tenant identifier
policy in `rustok-api`. Consumers must correlate the requested canonical locale
set and returned order, reject unsafe/noncanonical returned paths, and bound
their own wait. The legacy no-Channels result remains valid only for an
unscoped request. Native Channel editing and migration reuse this definition;
the portable package has no dependency on Channel runtime or Core.

## Embedded write reference

Enable `embedded-write` to use `ChannelWriteReferencePort`. It accepts the
actual transaction of an authorized caller, a trusted tenant and an explicit
ID, slug or pair. The Channel owner resolves that reference and retains its
identity lock through the caller's commit or rollback. Active and inactive
references are valid for management writes. An unscoped write does not call the
port. A conflict requires rolling back and retrying the whole transaction;
attempting to recover locally inside the failed transaction is not supported.

This port is co-located and generic over the host-selected transaction and
storage error (`ChannelWriteReferencePort<T, E>`). Native RusToK selects
`DatabaseTransaction` and `DbErr` in its owner and consumer code, not in the
portable package. It does not advertise a remote adapter. Read-only consumers
do not need the `embedded-write` feature.

## Embedded reference reads

Enable `embedded-read` for `ChannelReferenceReadPort`. It resolves a stored
ID, slug or pair in the caller's existing database connection or transaction,
without taking the write-reference lock. Inactive channels still have valid
identities. A foreign, missing or contradictory reference fails instead of
falling back to an unscoped result. This is not storefront channel admission;
public access must be checked separately. `ChannelReferenceReadPort<C, T, E>`
borrows a `ChannelReferenceConnection<'_, C, T>` from its caller. Both
`ChannelIndexIdentityTransactionReadPort<T>` and
`ChannelActiveIdentityTransactionReadPort<T>` similarly use the host's exact
transaction. Neither default nor native-feature ports depend on a database
driver or owner runtime; the concrete types and implementations stay at the
native owner and composition boundary.

## Embedded PostgreSQL projections

The `postgres-projection` feature exposes static Channel-owned SQL relations.
`POSTGRES_ACTIVE_CHANNEL_SELECTORS` projects tenant, ID and slug for active
channels. `POSTGRES_CHANNEL_SELECTORS` also includes inactive rows and exposes
their activity flag. Compose them in the caller's native PostgreSQL statement
to keep a single snapshot and allow row locks on the actual Channel owner.
Both relations refuse a same-named table outside the selected native schema,
including a temporary shadow. These relations take no raw caller input and
are not a substitute for module admission.

The same feature supplies the Sales Channel Index row and tombstone projection
(`SALES_CHANNEL_ROWS_CTE` and `SALES_CHANNEL_ROW_SELECT`), materialized
revision check (`SALES_CHANNEL_QUERY_MATERIALIZED_FRESHNESS`), and tenant
identity generation relation (`POSTGRES_IDENTITY_GENERATIONS`). These fragments
preserve the existing Index snapshot and freshness rules. Compose them only
within the trusted native schema, with the Index adapter's tenant binding
and its existing schema and freshness guards.

## Homepage operator projections

`ChannelHomepageAdminReadPort` is the portable read boundary for the Pages
homepage directory, assignment workspace and Web-routing workspace. The host issues the dedicated
`channel:homepage_admin:read` claim only after tenant-scoped Pages management
authorization. The owner requires a non-nil authenticated User or Service
principal, tenant, canonical locale, correlation and positive deadline (up to
30 seconds). No current route Channel is forwarded as workspace scope.
The active directory returns ordered channel/target options from one snapshot
(up to 1024 channels and 4096 targets, no silent truncation). The assignment
workspace returns exact channel/target identity, revision and the complete
ordered locale/section matrix (up to 2048 entries), including absent and
inherited assignments. Shared request/response validators reject malformed
or substituted identity, target, revision, duplicate scope, and missing or
extra rows. The Web workspace returns one route row per exact locale with
explicit and inherited/effective fields, derived in the same owner snapshot;
only attached Web targets qualify, and an absent inherited locale-prefix flag
is resolved by Pages against the selected Modules default. The caller bounds the whole future and independently validates
identity and completeness. A missing/withdrawn or failed provider never reads
Channel storage directly. This read contract does not transfer Pages publication
admission, mutate assignments, or claim command replay support.

### Homepage receipt-bound writes

`ChannelHomepageAdminWritePort` is a separate, host-selected capability with a
`channel:homepage_admin:write` claim, trusted tenant/principal, positive
bounded deadline and stable caller operation key. The stable `ChannelHomepageCommand`
is immutable; fresh `ChannelHomepageCommandAdmission` carries the globally
selected Channel policy revision and exact ordered enabled locale directory,
plus section/routing permission evidence. It is separate from the receipt
identity. Before either fresh command changes profile settings, the owner
compares the exact locale evidence on the locked Channel row with the
current owner configuration. A stale or substituted directory cannot grant
publication; Web route collision checks use that locked configuration.
Historical completed replay never depends on a subsequent locale edit.
`observe_homepage_command` returns only an exact saved result/failure; an absent
or in-progress observation is not permission to mutate and not proof of rollback.
`execute_homepage_command` atomically commits the settings CAS, owner side
effects and typed receipt through the existing native transaction and shared
Outbox receipt ledger. Replay validates the exact original scope, revision and
edit, never reads a newer profile. An unknown timeout/commit outcome retains the
fence; retry the original key. Pages remains responsible for authenticating,
authorizing and admitting a published landing before fresh assignment. No
cross-database transaction or remote write transport is claimed.
