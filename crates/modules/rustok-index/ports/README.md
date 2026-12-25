# rustok-index-ports

This package defines the native, storage-independent contract for publishing a
versioned Index schema and implementing a bounded replay source. A provider
declares its typed fields and links, produces `IndexMutation` values, and
implements `IndexSource::scan` and `IndexSource::load`. It owns the meaning and
visibility of its fields, but never writes Index storage directly.

The trusted host still selects, authorizes and registers providers through the
existing Index runtime. Request tenant/schema validation does not authenticate
the caller. This package does not publish an arbitrary query endpoint, a WASI
capability or a network protocol. Schema identities, fingerprints, mutation
encoding, cursor behavior, and deterministic replay delivery UUIDs are shared with the
Index runtime. Source adapters that already use a published replay UUID domain
must retain that domain and encoding when moving to this package.

See the [native source integration guide](../docs/module-source-integration.md)
and the [M9.6 independent supplier requirements](../docs/implementation-plan.md#public-index-and-query-graph-contracts).
Query Graph consumer admission and a separate-repository release remain
open. This source package does not publish the planner or a general query API.

## Embedded public localized browse

`public_localized_browse::PublicLocalizedBrowsePort` returns the ID and title
page for one registered public schema, trusted tenant and exact locale. The
host caller admits the Channel before invoking it. The selected Index runtime
applies the source's publication, revision and discovery rule in the same
snapshot as pagination. Unknown or unselected schemas fail closed. A selected
schema not yet present for the tenant returns an empty page. Invalid windows
and invalid continuations are separate errors. Tokens stay opaque to callers.
This is not a general query endpoint or a remote transport.

## Selected mutation projection

`IndexMutationProjectionFactory<C, T>` selects a projector scoped to one
published schema and source identity. The host supplies its native connection;
the caller can pass its own transaction to `apply_on` and
`has_terminal_delivery_on` for coordinated owner effects. Index owns tenant
schema persistence, validation, inbox deduplication and terminal result checks.
The portable contract has no database implementation; the native Index owner
binds it through runtime extensions. It does not authorize arbitrary callers
or substitute for the host's source admission.


## Selected structured query read

`IndexStructuredQueryReadPort` consumes the same typed tenant-scoped query
and projected page DTOs as the native query engine. The executable host
selects the portable reader from its materialized Index runtime; it does not
expose the SQL compiler, schema registry or database connection. Native
readiness, storage and budget failures map to bounded typed categories,
with all remaining planner or result-contract failures classified as
invalid contracts. The host remains responsible for caller authorization,
operation admission and deadlines. This is not a new public network endpoint.


## Selected source publication

`IndexSourcePublication<C>` contributes one exact schema, bounded replay
constructor, and incremental event route through the selected
`IndexSourcePublicationRegistrar<E, C>`. Index obtains the owner from the
trusted module registration context and validates all three catalog entries
before committing any of them. The host materializes the source through the
existing canonical bounded call-timeout adapter and validates the immutable
event registry against the staged source catalog. Constructors do not execute
SQL or start workers; publication without a selected registrar or trusted
owner scope fails closed.
