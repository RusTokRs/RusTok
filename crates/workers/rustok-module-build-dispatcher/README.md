# rustok-module-build-dispatcher

This crate owns transport-neutral delivery handling for queued module builds.
`IggyModuleBuildDeliverySource` is the production external adapter for the
dedicated `module-build` topic. It owns one persistent consumer-group cursor
and commits an offset only after the owner persists a terminal result.
The result event uses the Events publisher selected for the shared owner
database and commits in the same transaction as that result.
Before invoking the remote worker, the dispatcher obtains the owner-issued
durable build claim. The queued event must match tenant, request, project and
attempt. Only the queued-to-running transition authorizes execution. Redelivery
while running, even after lease expiry, can only query the exact claim's
completed receipt; it cannot replace the claim or start another execution.
An unresolved outcome leaves the cursor unacknowledged, potentially blocking
later messages until reconciliation. A completed replay must reload and
validate the exact owner result before acknowledging.

The `rustok-module-build-dispatcher` binary is the separately deployable host
for that adapter. It has only a database connection, external Iggy credentials,
and an mTLS client identity for the build worker. It never starts Cargo or
shares a process with `apps/server` or `rustok-module-build-worker`.

It does not run Cargo, access CAS, or execute inside the server or build worker
process.

### Standalone journal route admission

The production dispatcher opens its Events subscription through
`IggyModuleBuildDeliverySource::open_for_database`, which delegates to
`IggyConsumerRuntime::for_database` and the opaque Events `ContractConsumer`.
Events selects the admitted route and generation, not the Module Build owner.
A retired journal or a non-broker Events profile cannot authorize a legacy
Iggy cursor. There is no unscoped dispatcher constructor. Each decoded queue delivery and its acknowledgement
are checked against the committed publication identity and captured generation.
The dispatcher checks generation before and after polling, even for an empty
poll. It holds the existing journal publication/maintenance fence through
the actual broker ACK, not across idle polling or remote build execution.
A refusal before ACK leaves the offset uncommitted. A confirmed broker ACK
followed by a SQL fence commit error is reported distinctly; it is not proof
of a failed broker ACK. Only the persisted historical combined broker profile admits its legacy
cursor. A different active Events backend needs its own supported delivery
adapter; the dispatcher never falls back to polling an Outbox table. Global route changes still require every dispatcher to be stopped.
Generation 2 requires the immutable successor release and exact group admission.
