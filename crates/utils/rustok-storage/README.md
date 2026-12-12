# rustok-storage

Public surface and contract invariants are documented in [CRATE_API.md](CRATE_API.md).

## Purpose

Construct the shared direct `object_store` runtime and canonical object keys
without hiding the external library behind a RusToK CRUD facade.

## Responsibilities

- local and optional S3-compatible runtime configuration;
- `Arc<dyn object_store::ObjectStore>` and optional `Signer` composition;
- chronological and SHA-256 key construction;
- opaque tenant/owner/instance namespace keys for isolated mutable storage;
- opt-in public delivery-base and backend-kind diagnostics; no implicit direct public URL.

## Interactions

The server creates one `StorageRuntime`. Domain owners receive it through host
composition, call `ObjectStore` directly, and own their metadata and lifecycle.
Media uses chronological tenant keys; module artifact CAS uses digest keys.
For the accepted portable installer target, the Local adapter base is derived
from `<instance-root>/storage`; another caller may supply any supported host
path, and an S3-compatible adapter uses the same logical keys without a local
directory. The physical base path is never object identity.

## Entry points

- `StorageRuntime`
- `StorageConfig`
- `ObjectKey::chronological`
- `DigestObjectKey::sha256`

The [AWS S3 CAS fence operator tool](./scripts/README.md#aws-s3-cas-credential-fence-maintenance-only)
implements reviewed policy application and exact readback for a supported
AWS bucket; it is not part of the serving runtime or complete provider proof.

See [module documentation](./docs/README.md) and the
[implementation plan](./docs/implementation-plan.md).

The [Linux offline physical inventory](./scripts/README.md#local-physical-inventory-linux-offline-read-only)
reports native staging files and filesystem anomalies without deleting files.

Exact AWS restore version maintenance uses the Modules owner journal.
Historical local journals must be preserved and imported. Cooperative sealing and bounded history export are
implemented in source, including partial and receipt-only records. Modules
imports this history atomically and gates new dispatch globally. The owner
also verifies independent signed IAM history and role-change decisions;
offline IAM/CloudTrail observations are evidence inputs, not those decisions.
Production historical completeness, trust-root provisioning, external writer
and credential fencing, and authenticated completion verification remain
open. See the
[operator procedure](./scripts/README.md#aws-s3-exact-restore-version-maintenance-exclusive-offline-maintenance).

The [abandoned restore writer fence](./scripts/README.md#aws-s3-abandoned-restore-writer-fence-exclusive-maintenance)
provides an opt-in AWS namespace policy with no writer exception. It is
not a production credential issuance lock or external quiescence proof.

## AI and agent boundary

Storage is infrastructure, not an agent-facing file catalog or knowledge owner.
AI-generated images already use the optional [AI Media connector](../../modules/rustok-ai-media-connector/README.md)
and the Media owner; tenant policy and Media permissions are checked before
inference and again before saving. The [AI Media vertical](../../modules/rustok-ai-media/README.md)
owns the image task descriptor. Do not expose raw object keys, storage
credentials, presigners, maintenance scripts or offline IAM evidence as AI
capabilities. A future knowledge consumer must use the relevant domain owner's
admitted read contract, not enumerate the physical object store.

## Delivery and verification status

The direct runtime and typed-key architecture are implemented. The scoped
source review and regressions are recorded in the implementation plan; its
`complete` status describes the runtime implementation, not a production
certification. Execute the current-revision tests and the relevant deployment
checks before accepting a backend or enabling destructive maintenance.
