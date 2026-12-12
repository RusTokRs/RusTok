# rustok-module-build-dispatcher

This crate owns transport-neutral delivery handling for queued module builds.
`IggyModuleBuildDeliverySource` is the production external adapter for the
dedicated `module-build` topic. It owns one persistent consumer-group cursor
and commits an offset only after the owner persists a terminal result.
The result event uses the Events publisher selected for the shared owner
database and commits in the same transaction as that result.
Before invoking the remote worker, the dispatcher obtains the owner-issued
durable build claim. A duplicate delivery that finds a live claim elsewhere is
left unacknowledged without starting another worker; only the claim holder can
persist the terminal result. If that holder is lost, the owner allows a later
delivery to replace the claim only after its lease expires. A completed replay
must reload and validate the exact owner result before acknowledging.

The `rustok-module-build-dispatcher` binary is the separately deployable host
for that adapter. It has only a database connection, external Iggy credentials,
and an mTLS client identity for the build worker. It never starts Cargo or
shares a process with `apps/server` or `rustok-module-build-worker`.

It does not run Cargo, access CAS, or execute inside the server or build worker
process.

### Standalone journal route admission

The production dispatcher opens its broker cursor through
`IggyModuleBuildDeliverySource::open_for_database`. When the shared database
has an admitted standalone journal, startup requires its active generation and
exact verified broker route. Each decoded queue delivery and its acknowledgement
are checked against the committed publication identity and captured generation.
A refusal stops the dispatcher without acknowledging the message. Historical
Outbox-backed delivery retains its existing path. These are short SQL checks,
not a lease across the remote build or broker ACK: global route changes still
require every dispatcher to be stopped. The second journal generation remains
closed until the global activation protocol is installed.
