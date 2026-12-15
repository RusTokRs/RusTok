# rustok-media-ports

Canonical Fluid Backend Architecture (FBA) ports, DTOs, errors, and optional gRPC transport adapters for the RusTok Media module.

## Roles

- Transport-neutral owner ports: `MediaAssetReadPort`, `MediaAssetWritePort`, `MediaPublicImageReadPort`.
- In-process `MediaAdminPort` for host-selected native Admin operations; not part of the remote gRPC surface.
- Pure DTOs, descriptors, and admission contracts with zero database or ORM dependencies.
- Optional gRPC client (`grpc-client`) and server (`grpc-server`) transport adapters backed by Protobuf wire contracts.

## Co-located localized import

`LocalizedMediaImportPort` imports an existing bounded binary body and its
initial translation. The authenticated caller supplies tenant binding,
Media create and update claims, a deadline and a stable idempotency key.
Retry the same request with the same key to recover the committed asset and
translation. Media rejects a different fingerprint under the same key.
Remote users upload through the streaming or presigned transport.

## Own ready image selection

`media.own_ready_images` serves authenticated image pickers and profile image
reference validation. The trusted host supplies tenant and verified user in `PortContext`;
service/system actors are not accepted. Listing returns at most 50 choices
without storage paths or URLs. Lookup rejects foreign, non-image and non-ready
assets. The embedded owner caps its query budget at two seconds. No gRPC
operation is provided for this capability.

## Reserved Taxonomy reference namespace (source only)

The existing Media reference ports reserve normalized `taxonomy` for trusted
owner grants: `media.reference.taxonomy.read` (lookup/list),
`media.reference.taxonomy.retain`, and `media.reference.taxonomy.release`.
Release also requires a service actor. Authorization precedes persistence and
receipt replay. gRPC checks authenticated context (client claims are replaced
by server authority) before invoking even an alternate provider. Embedded
trusted adapters supply the required grants; raw in-process owner methods
remain trusted owner internals. Other reference namespaces are unchanged.

Standalone Media denies this namespace by default. A trusted deployment may
explicitly set `RUSTOK_MEDIA_TAXONOMY_REFERENCE_ACCESS=true` to grant all three
capabilities to its existing authenticated bearer principal. This is not a new
per-tenant or per-module credential system; enable only for an already trusted
Media host. No activation or migration is implied. Regressions are unrun.
