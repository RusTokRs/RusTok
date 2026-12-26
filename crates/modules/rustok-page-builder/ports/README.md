# rustok-page-builder-ports

Page Builder owns the capability request/result envelopes, typed failures, tenant-contextual
project storage and authorized preview rendering collaborator contracts, and the reviewed
publication runtime identity. It also owns portable provider-health and rollout policy, scenario
context/render snapshots, baseline integrity and release policy, and the contextual baseline store
contract. It does not implement authorization, process-local sampling, persistence, project
rendering, or module lifecycle. The pure Fly dependency supplies canonical validation, rendering
policy data, and digest primitives;
no server, ORM, or Page Builder runtime is required.

The native owner composes the existing guarded service with Pages' contextual renderer and store.
The renderer collaborator is invoked only after the owner checks authority, rollout and Fly
validation. It is not an independently authorized public preview endpoint. The reviewed runtime
identity is a shared canonical input to Pages-owned publication and exact retained-source rebuild;
it does not confer permission to publish. Pages retains its transaction and immutable artifact
ownership.

Scenario baseline capture and actual candidate rendering stay in the native owner. Portable
validation checks the exact retained baseline/snapshot bytes and the existing SHA-256 and legacy
FNV fingerprints; the pure release comparison is not publication authority. Disabled, missing
and invalid baseline outcomes do not invoke candidate capture. Actual Pages CAS/journal storage
and publication admission remain owner-local.
