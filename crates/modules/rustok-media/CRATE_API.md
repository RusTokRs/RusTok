# rustok-media / CRATE_API

## Public Modules
`controllers`, `dto`, `entities`, `error`, `graphql`, `image`, `lifecycle`, `migrations`, `module`, `ports`, `public_image`, `service`, `translation_target`.

## Platform Capability Bindings
- **Core Module Registration**: Exposes `MediaModule` implementing `RusToKModule` (slug `"media"`) and `MigrationSource`.
- **Media Asset & Storage Service**:
  - `MediaService` providing uploads, blobs, renditions, lifecycle transitions, and usage snapshots.
  - Image processing pipeline (`ImageWorker`, `ImageRecipe`, `ImageResize`, `CropRect`, `ImageOutputFormat`).
  - Owner-local object write intents fence original/rendition publication against cleanup; unknown storage writes retain durable evidence. No new transport operation.
  - Storage reconciliation (`reconcile_storage`, `MediaReconciliationReport`): oldest-observation rotation for ready and delete-pending blobs, conditional result persistence, and confirmed point-in-time absence before marking a blob or staging object deleted.
- **Media Ports & Transports**:
  - `MediaAssetReadPort` (`get_asset`, `get_asset_reference_admission`, `list_assets`, `get_image_descriptor`, `get_translations`).
  - `MediaAssetWritePort` (`prepare_upload`, `complete_upload`, `delete_asset`, `retain_asset_reference`, `release_asset_reference`, `upsert_translation`, `reconcile_storage`).
  - `MediaAssetPorts` providing paired read/write access.
  - `MediaPublicImageReadPort` and `MediaPublicImageService` for public content delivery.
- **Localization & Translation**:
  - `MediaTranslationTargetProvider` implementing platform translation contracts.
  - `UpsertTranslationInput` and `ApplyExactMediaTranslationInput`.

## Domain Collaborations
- **Core Platform**: Integrates with `rustok-core` module system and `rustok-api` port context, call policies, and permissions.
- **Storage**: Uses `rustok-outbox-storage` for SQL command receipts and `rustok-storage` for binary objects.
- **Content & Commerce Consumers**: Provides reference admission (`retain_asset_reference`, `release_asset_reference`) to prevent premature deletion of active assets.

## Primary Public Types and Signatures
- `pub struct MediaModule`
- `pub struct MediaService`
- `LocalizedMediaImportPort::import_localized` accepts co-located bytes and an initial translation. An exact retry returns the original receipt.
- `pub trait MediaAssetReadPort`
- `pub trait MediaAssetWritePort`
- `pub struct MediaAssetPorts`
- `pub struct MediaItem`
- `pub struct MediaRenditionItem`
- `pub struct MediaTranslationItem`
- `pub struct MediaImageDescriptor`
- `pub struct MediaUploadRequest`
- `pub struct MediaUploadTarget`
- `pub enum MediaError`

## Dependencies on Other RusToK Crates
- `rustok-core`
- `rustok-api`
- `rustok-outbox-storage`
- `rustok-storage`
- `rustok-telemetry`
- `rustok-translation-targets`

## Common AI Mistakes
- Using wildcard re-exports (`pub use entities::*;`, `pub use ports::*;`) instead of explicit named imports.
- Passing binary blob payloads directly through cross-module port DTOs rather than using `MEDIA_OWNER_STREAMING_UPLOAD_PATH` or presigned URLs.
- Deleting media assets that are still retained by active domain references without checking `MediaAssetReferenceAdmission`.
- Bypassing idempotency keys or deadlines on write port calls.

## Minimum Contract Set

### Input DTOs/Commands
- `MediaUploadRequest` (`original_name`, `content_type`, `content_length`, `owner_module`)
- `MediaAssetReferenceInput` (`reference_id`, `owner_module`, `entity_type`, `field_name`)
- `UpsertTranslationInput` (`locale`, `alt_text`, `title`, `description`)
- `MediaReconciliationRequest` (`limit`)

### Domain Invariants
- Reference integrity: Media assets retained by active domain entity references cannot be deleted; attempts return `MediaError::AssetReferenced` (`PortError::conflict`).
- Bounded limits: Reconciliation limit is strictly bounded by `MAX_MEDIA_RECONCILIATION_LIMIT` (1,000); list queries are bounded by `MAX_MEDIA_LIST_LIMIT` (100).
- Idempotency & deadlines: All write operations (`MediaAssetWritePort`) require valid write policies with non-empty idempotency keys and active deadlines.
- Tenant isolation: Assets and blobs are strictly partitioned by `tenant_id`; requests with nil or mismatched tenant IDs fail with `PortError::validation`.

### Events / Outbox Side Effects
- Translation changes commit a cursor record with the owner transaction. Translation reads it through `TranslationTargetProvider::read_changes`.
- Asset deletions trigger asynchronous blob deletion from the backing object store upon reference release.

### Errors / Failure Codes
- `MediaError` variants: `NotFound`, `Forbidden`, `UnsupportedMimeType`, `InvalidMediaContent`, `FileTooLarge`, `AssetReferenced`, `AssetReferenceConflict`, `UploadSessionExpired`.
- `PortError` mapped to `Validation`, `NotFound`, `Forbidden`, `Conflict`, `Timeout`, `Unavailable`, or `InvariantViolation`.

- Upload control ports bind user sessions to the trusted User actor UUID; service/system actors share the tenant-scoped non-user lane. Expired presigned prepare receipts return a terminal conflict rather than an expired URL.
- Upload finalization and rendition processing use owner-local attempt UUIDs;
  retries may reclaim stale claims without changing transport DTOs.

- `MediaService::verify_ready_storage_references`: operator-only, database-first
  Ready blob and active asset link observation for one explicitly selected
  tenant under external writer/mount fencing; does not mutate or admit serving.
- `MediaService::inventory_storage` and `storage_inventory::MediaStorageInventory`:
  trusted operator-only tenant inventory, no transport port or deletion authority.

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

Embedded tenant hard-delete admission is now conservatively fenced by each owner when the local `tenants` relation exists at migration time. Taxonomy refuses deletion with legacy/protected Media slots or any retain journal history (including committed attempts until explicit retirement evidence is available). Media refuses native tenant cascades with live `taxonomy` holds. PostgreSQL uses nonwaiting relation/parent locks, read-committed visibility and RLS checks for parent admission; SQLite serializes writes. PostgreSQL tenant TRUNCATE is refused. New local Media-bearing rows/attempts cannot target a missing tenant. No cross-owner private-table query, synchronous release, or automatic tenant purge is added. Extracted profiles or a later-installed Tenant schema require separate coordinated retirement admission and verification; absence of a local trigger is not proof of safety. Existing temporary slot fence remains. Regression definitions are unrun.
