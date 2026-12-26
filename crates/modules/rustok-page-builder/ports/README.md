# rustok-page-builder-ports

Page Builder owns the capability request/result envelopes, typed failures, tenant-contextual
project storage and authorized preview rendering collaborator contracts, and the reviewed
publication runtime identity. This package does not implement authorization, rollout, persistence,
rendering, or module lifecycle. The pure Fly dependency supplies the canonical JSON depth bound;
no server, ORM, or Page Builder runtime is required.

The native owner composes the existing guarded service with Pages' contextual renderer and store.
The renderer collaborator is invoked only after the owner checks authority, rollout and Fly
validation. It is not an independently authorized public preview endpoint. The reviewed runtime
identity is a shared canonical input to Pages-owned publication and exact retained-source rebuild;
it does not confer permission to publish. Pages retains its transaction and immutable artifact
ownership.
