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
there is no parallel Alloy descriptor. Native staging, build orchestration,
CAS materialization and installed-parent policy are separate boundaries.
