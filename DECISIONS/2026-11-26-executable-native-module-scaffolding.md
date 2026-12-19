# Executable native module scaffolding

- Date: 2026-11-26
- Decision status: Accepted
- Implementation status: In progress
- Owners: platform tooling and native module owners
- Extends: [Canonical native module source layout](./2026-09-18-canonical-native-module-source-layout.md), [Native module reference contract](./2026-09-18-canonical-native-module-reference-contract.md)
- Supersedes: None
- Superseded by: None

## Context

The identity scaffold registers a crate, documentation and optional adapter
packages. Developers still have to reconstruct platform integration from Blog and
other owners. Stable working examples should carry that integration into generated
code and prove its behavior in a disposable workspace.

## Decision

Extend `cargo xtask scaffold` with executable owner capabilities selected by
explicit input. Keep the same source layout, workspace dependency catalog,
preview and recoverable registration pipeline. A persisted capability names
an owner entity and declares its storage contract. Its generator emits a real
operation, views of owner state, migration and tests. The first storage
contract is a tenant-scoped record with required localized titles.

The complete localized publication example includes owner writes, selected
read-side projections, and selectable API, UI and CLI adapters. Attach a
capability only when its implementation, wiring and behavior tests exist.

`--local-records` selects the headless persisted example. It shares the
localized record, typed permission and revision contract with the publication
example. It produces the owner schema, embedded create/read/edit service and
its tests. Publication fields, public transports, capability bindings and UI
are added only by a profile that implements those contracts.

`--local-records --fba-resource <Resource>` adds an embedded and standalone
service-to-service profile for the three record operations. The composition
binds one dedicated service actor and an explicit tenant allowlist. The host
selects the provider at startup and keeps an unavailable remote provider
authoritative. The same owner transaction commits record writes with canonical
operation receipts so a retry can return the original committed result.

The localized publication profile can select the same authenticated
service-to-service deployment for owner commands. Publish, withdraw and edits
to published content commit the operation receipt and a sealed localized
refresh fact with the owner data. Search and Index both acknowledge that
fact after updating their projections. The same port reads published detail
and can admit a bounded batch by exact record ID, locale and owner revision.
Those operations verify owner state. The host owns Channel and discovery
policy and pagination. The standalone owner provides public browse and detail
through GraphQL and an optional storefront profile. The generated Leptos
native transport and the GraphQL contribution share the host-facing reader.
Leptos CSR and Next.js consume the same GraphQL documents. Ranked Search
uses the shared Search projection and audience runtime with an exact
owner-copy check. Cache is an optional storefront binding. The FBA
administration profile selects the shared gateway when `--admin-resource`
matches `--fba-resource` and renders the same browser operation names in both
administration hosts. Both interactive clients keep one operation UUID over
the initial request and its bounded uncertain-response retry.

## Sources of truth and ownership

- `xtask/src/scaffold` owns the renderer and its build-time inputs.
- The rendered module owns its schema, records, locales, permissions and lifecycle.
- Existing foundation and capability crates retain their platform semantics.
- Blog provides reference operations, and Tax provides the compact stateless example.

## Invariants

- Each package uses the canonical file placement contract and declares its actual dependencies.
- Data is tenant-scoped and localized copy is separate from identity.
- Writes take an explicit normalized locale. Reads report requested, effective and available locales.
- Edit commands require a predecessor revision. An unknown tenant or record never returns another tenant's data.
- The owner declares authorization and runtime bindings before publishing a transport.
- The embedded localized owner requires a typed permission resource at composition and checks tenant-wide authority for privileged commands and reads.
- Test evidence identifies each generated and exercised capability.

## Non-goals

The native scaffold does not infer a database schema or permission grants from
a module slug. Independent FBA services remain a selectable deployment step.

## Data, transaction, and concurrency boundary

Generate a module-owned migration and private mappings for each declared
storage contract. An owner mutation commits its base row, locale rows and
any declared durable event together. External work runs after durable delivery.
The wired persisted profile registers its source in the canonical composed
migrator for the server and migration CLI. The generated migration date and
sequence place the new step after the existing inventory.

The administration table uses the shared foundation table predicate on the
owner's current localized titles in either deployment profile. PostgreSQL shares the Search engine's
full-text query syntax and also supports literal substrings. The SQLite
development profile supports literal substrings. For both profiles, the owner
applies tenant and publication filters, counts distinct records and reads the
page and translations in one snapshot. This query includes draft records and
never uses the public discovery projection as its administrative corpus.
The compact local-records profile omits the list. The standalone owner can run
the list without linking the Search runtime or a host database.

## Context dimensions

Embedded owner calls consume tenant identity and an explicit locale. Published
adapters derive tenant, channel, principal and locale from the platform context
and apply the owner permission contract. Read fallback has no write authority.

The standalone administration port trusts an explicitly configured gateway
credential over TLS. The gateway is the Auth and RBAC enforcement point. It
revalidates the original user credential, tenant membership, module enablement
and tenant-wide permission immediately before forwarding each operation or
retry. It sends one exact owner permission with the user UUID and the request.
It never forwards browser-supplied authority, role labels or wildcard grants.
The owner authenticates the gateway separately from service and replay
credentials and checks its tenant allowlist and the permission for the
decoded operation. Send correlation, trace context and a bounded deadline.
This boundary delegates one admitted operation. Revocation blocks subsequent
admissions and retries. A mutation already admitted can still settle in the
owner database. A call deadline limits waiting and a timeout has an uncertain
outcome. Operations that require
transactional revocation against host state must remain co-located until they
have an explicit cross-owner consistency contract.

Writes use a non-nil operation UUID supplied by the caller. The owner uses a
separate receipt key namespace for delegated users and binds tenant, user,
operation, subject and key. It verifies permission before admitting or
replaying the receipt. One owner transaction commits the effect, receipt and
required Outbox fact. Facts attribute the user who authorized the write.
After a confirmed rollback on a retryable error, release the receipt while
retaining the request fingerprint. Retry the same operation UUID. After an
uncertain commit, use the existing receipt recovery semantics.

## Events and projections

When selected, Search, Index and cache adapters use the existing capability
owners. The owner retains visibility policy. Integration tests demonstrate
publication, refresh, and removal or invalidation from the public read model.

The localized publication reference appends `ReindexRequested` with the owner
target `source:<module-slug>` on publish, published title edits and withdrawal.
The owner registers its bounded locale projection in the neutral Search source
registry. Search replaces the tenant/entity documents transactionally and
serializes that replacement with rebuilds in the same tenant/source scope.
The renderer registers the owner as gated through the host-owned [declared
audience contract](./2026-10-25-search-audience-declared-corpus.md). The same
tenant settings policy controls direct public reads, cached reads and current
Search candidate admission. Search also checks current publication in one
owner lookup for each candidate batch.

The embedded public reader can use its host's typed Cache service. It checks
current publication and revision against owner storage before cache lookup.
The generated storefront enables this binding only with `--with-public-cache`
and shares the reader between native and GraphQL requests.
Tenant, record, owner revision, requested locale and fallback locale identify a
cached response. A mutation makes the previous revision unreachable. A failed
cache read falls back to the authoritative owner query.

For the relational Index, the localized record owner exposes tenant-scoped
keyset replay and exact-locale point loads. Distribution adapts the declared
schema, preserving source revision and locale identity and converting unpublished
rows to revisioned tombstones. This contract supplies internal replay independently
of Search. Publication, withdrawal and edits of published titles also append
the sealed Index refresh fact in the same owner transaction. The Index listener
stores the latest exact locale copies or tombstones before acknowledging the
event. Index queries use the owner's published revision and exact translation
predicate and the module control plane's explicit discovery decision in the
same PostgreSQL snapshot as filtering, pagination and counting. Public request
adapters also require trusted tenant, locale and Channel availability.
For a standalone owner, Distribution can select a gRPC replay reader for
the same ingestion and recovery path. The remote reader uses a dedicated
read-only credential. Generic Index queries deny rows for the remote schema.
The standalone scaffold's public browse endpoint reads bounded exact-locale
candidate IDs and revisions from Index. One owner lookup checks the candidate
batch. The host returns a title only for a currently published matching revision.
Detail reads the current exact locale directly from the owner. Both operations
require an active tenant, explicit module opt-in and Channel availability.
The host rechecks its policy after any owner result that it could return.
An owner or keyring failure is an operation error.

A standalone storefront generated with `--with-public-cache` can cache public
detail through the host Cache runtime at the existing Distribution read boundary.
The dedicated replay credential authorizes an exact-locale revision probe. The
owner checks current publication without loading the title. Only that admitted
revision permits a cache lookup. The key includes the deployment, module,
tenant, Channel, record, locale and revision. A miss reads the exact published
copy and only fills the key when the revision matches the probe. A newer copy
observed during the fill is returned directly after the host policy recheck.
A withdrawn copy, missing locale, or owner outage cannot be served from cache.
Cache failure or absence falls back to the exact owner read. An older owner
without the probe RPC supplies the revision through its existing exact read.
Browse and ranked Search follow their normal owner admission paths.

Browse tokens are confidential and authenticated by the deployment's Index
continuation keyring. Scope includes tenant, owner schema, exact locale and
Channel. Continuation advances over inspected candidates at a bounded scan
window. A window containing only stale rows can return an empty page and a
continuation. An admitted lookahead is left for the next request. Public browse
exposes continuation and omits a count because Index can contain stale
publications. The owner batch read and host policy recheck observe separate
database snapshots.
The persisted profile with an explicit admin resource contributes a public
records GraphQL query beside its existing admin operations. The field derives
tenant, channel ID and exact locale from the resolved request and accepts
cursor pagination. It checks the current Channel-owned module binding before
executing the Index query. Missing, inactive and foreign channels return an
empty page. Provider failures return an operation error. Public field names
use the host's storefront principal policy.

A persisted storefront attaches the same module route in Leptos and Next.js.
Browsing uses the Index cursor. A text query switches to the platform's ranked
Search with explicit module and entity scope and separate page state. Opening a
result reads the owner's current published record. The public owner operations
share the trusted tenant and Channel admission check. Both transports use the
same operation contract, while the two framework packages own their rendering.
A storefront can be selected independently of the privileged admin resource.
The root page has no automatic storefront slot. Both hosts register a separate
link to the module route for enabled tenants.

## Failure semantics

Unsupported or incomplete capability requests fail before apply. Generated
writes preserve the accepted revision, transaction and typed error contracts.
Select a fail-closed behavior for unavailable mandatory provider bindings.

## Migration and cutover

Keep existing identity-only operation and CLI attachment. Add implemented
capabilities through the same source transaction. Generated schema changes
follow native migration identity and deployment verification rules.

## Alternatives considered

- Empty files for every capability require callers to rebuild the integrations.
- Copying Blog directly transfers Blog-specific permissions, routes and schemas.
- A separate generator would duplicate registration and recovery semantics.

## Verification

Generate the module in a disposable workspace, apply the actual migrations, and
run its owner tests on supported databases. Exercise selected public entrypoints
and eventual projection changes before claiming readiness for those bindings.
For a [published owner contract](./2026-12-13-contract-first-fluid-architecture.md)
verify the embedded consumer independently of service selection. Check
generated dependencies and actual bindings on each affected migration.
The [generator plan](../xtask/docs/implementation-plan.md#public-contract-migration)
tracks remaining work and profile-specific acceptance.

## Consequences

New modules can reuse executable platform wiring and its regression cases.
Product-specific fields, invariants and permissions remain explicit owner input.
