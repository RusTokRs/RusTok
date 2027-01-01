# Modules public contracts

The Modules owner defines immutable artifact release references, source lineage,
descriptors, source-manifest validation and the bundled UI contribution schema
here. Native consumers such as Alloy use these exact types. Validation is
storage-independent and does not grant installation, publication or execution
authority: the host-selected owner services remain responsible for those
decisions.

The build worker checks the manifest against its selected request's exact slug,
version and runtime ABI using the same portable validation as Modules. An
artifact's digest, declaration, and lineage have one canonical representation;
there is no parallel Alloy descriptor. The selected Alloy staging port also
defines the command context, governance errors, fixed smoke evidence and exact
receipt validation; the native owner retains the transaction. Build orchestration,
CAS materialization and installed-parent policy are separate boundaries.

The authoring build submission port carries the exact immutable command and
its deterministic request identity, validated bounded receipt and one fixed
trusted local source archive profile. The prepared archive is not a
serializable path. The native owner alone publishes CAS, queues and settles
requests. The completed-build protocol and read-only result port now also live here: the
exact request/result and digest-pinned OCI validation is shared, while the
private native claim, queue, settlement and outbox remain with the owner.


The installed-parent policy contract defines the selected reader and evidence
for the exact tenant/release/installation, including policy and installation
scopes and matching grant revisions. Modules resolves the active installation
and policy in a single native read snapshot; consumer validation never creates
an installation, grant, or execution lease.
