# Documentation `rustok-media`

`rustok-media` is the domain owner and metadata index for media asset management on the platform. It handles images, video and PDF assets while calling the host-provided `object_store` runtime directly; `rustok-storage` only constructs that runtime and enforces canonical keys.

## Purpose

- publish the canonical runtime media contract for upload, list, delete, translation, and public image delivery scenarios;
- keep media metadata, classification, validation, byte delivery, and transport surfaces inside the module;
- provide a platform media capability without diluting domain logic across host or consumer layers.

## Scope

- `MediaService`, media entities/DTOs, and translation update normalization;
- REST upload/list/get/delete/translation handlers on a narrow `MediaHttpRuntime` with DB and storage;
- typed cross-module image contract `MediaImageDescriptor`, delivery profile, and direct-public/proxy-required/not-addressable URL policy;
- `MediaAssetReadPort` and `MediaAssetWritePort` metadata/control contracts, including durable reference retain/release;
- the owner-only `MediaAssetReferenceAdmission` read fact, which exposes tenant identity plus typed lifecycle/reference eligibility without storage paths or delivery URLs;
- the bounded `MediaAssetReferenceListPage` read contract, which enumerates durable consumer-owned holds for one normalized owner module using a strict reference-ID keyset;
- the bounded `MediaAssetReferenceLookupResult` exact lookup, which resolves up to 1,000 unique stable consumer reference IDs under the trusted tenant and normalized owner scope;
- the durable `MediaAssetReference` retention control, which stores stable consumer-owned holds and blocks Media lifecycle deletion while retained. Release predicates the DELETE on the exact reference UUID, tenant, asset and normalized consumer module rather than authorizing a later UUID-only deletion. Absent references remain idempotent; conflicting identities are rejected;
- `MediaPublicImageReadPort`, which returns one owner result containing the canonical `MediaItem` and the public descriptor selected by Media policy;
- `MediaPublicImageProvider`, the host-selected instance of that port shared by Profiles and Commerce brand presentation; it contains no storage or transport configuration;
- `MediaPublicImageService`, which turns only storage-relative image descriptors into `/api/media/public/images/{id}/{checksum_sha256}` capability URLs;
- an unauthenticated Media-owned capability GET that derives tenant authority from `TenantContext`, verifies the active ready image blob and checksum, reads the object, and returns immutable bytes with ETag, content length/type, and `nosniff`;
- `rustok-media-ports` tonic adapter and conformance sources for metadata/control and public-image descriptors. Binary bodies remain outside gRPC; current-revision execution and production deployment evidence are separate gates;
- GraphQL and REST adapters of the module. GraphQL maps owner errors to canonical validation, not-found, forbidden, conflict and internal error codes. Technical database, object-store, storage-key and JSON errors are logged by the owner and return safe public messages through REST, GraphQL and the typed ports. GraphQL `media(publicImagesOnly: true)`
  and the admin native picker list active assets with ready, image-type active blobs;
  count and page use the same tenant-scoped predicate. Optional `filenameSearch` matches a
  literal substring of the original filename, not the storage key; blank terms clear the filter.
  General and module-scoped lists count and page only assets with an active blob
  belonging to the same asset and tenant, without requiring a Ready state. Missing or
  misowned active blob references are excluded without modifying metadata. Offsets beyond
  the observed total return an empty page. REST `/api/media` accepts `public_images_only` and `filename_search` (also their camelCase aliases), using the same owner predicate. GraphQL keeps canonical error codes and adds owner `retryable` extensions; REST temporary rendition conflicts and unavailable signing are retryable. gRPC rejects non-UUID tenant authority before provider dispatch and never echoes malformed request JSON in validation messages.
- image upload admission requires an enabled decoder and decodes the primary raster before any immutable PUT, using the same bounded blocking worker as renditions. BMP and TIFF decoders are enabled for Media; AVIF output encoding remains available, but AVIF input requires a separately enabled decoder. Inspection and newly uploaded image metadata report EXIF-oriented display dimensions, matching the rendition coordinate system. Both raw and oriented dimensions must satisfy owner limits. Original bytes remain unchanged; historical metadata is not rewritten. Animated or multi-page originals are preserved as uploaded; primary-raster validation is not a complete scan of later frames/pages. Profile uploads use their stricter limits in the same single decoding pass. Inspection, upload admission and rendition decoding use one owner policy for codec dimensions and allocation limits, including PNG constructor and GIF frame probe limits; explicit pixel and decoded-buffer checks remain authoritative. The worker bounds decoding concurrency, not all already-buffered ingress bytes;
- upload validation by size/MIME policy (ISO BMFF signature checks require a structurally valid initial `ftyp` box and use only its declared brands, not arbitrary bytes in subsequent boxes); upload preparation validates the same declared MIME and owner-module policy before admitting a receipt for either streaming or presigned transport; module-scoped storage namespace (`media/{zone}/tenants/{tenant_id}/modules/{owner_module}/...`), and tenant isolation before accessing storage;
- reconstruct published blob and upload-session keys from the owning tenant, row UUID, creation date and zone before reading, signing, returning delivery metadata or deleting. Published module-scoped keys must also match the asset's independently stored owner_module. Inventory uses the same canonical parser and reports published or staging row identity disagreements as metadata conflicts. Canonical historical tenant-only keys are accepted; invalid locators fail closed and reconciliation preserves the row for operator repair instead of touching bytes. No automatic metadata rewrite is performed;
- module-scoped media management: `owner_module` tracking, filtering with `list_by_module` (descending creation time and asset ID for stable pagination of equal timestamps), and cascading cleanup with `purge_module_media` on module deactivation/uninstallation. Purge traverses IDs in ascending keyset pages of 100, bounded by the initial maximum ID. Each deletion uses the normal owner fence and retention guard; failures stop the operation and already accepted tombstones remain durable. Pending physical deletion does not block traversal and may be retried on a later invocation. The return count measures accepted deletion calls, not confirmed object absence. Complete cleanup requires stopped module writes; the traversal is not a snapshot;
- module-owned admin UI package `rustok-media-admin`; all GraphQL media queries/mutations resolve the authenticated tenant when no explicit UUID assertion is supplied and reject mismatches; CSR uses the canonical tenant header, while existing explicit UUID clients remain compatible. Both `/api/media` and the legacy trailing-slash route reach the same list/upload handlers;
- observability signals for upload, delete, rendition, upload sessions, reconciliation, and storage health;
- owner-local lifecycle persistence and restart-safe reconciliation; presigned completion commits with asset publication, expired-session cleanup takes the same session fence and waits for signed PUT expiry before removing staging. Upload URL signing reserves time within the persisted session deadline and returns a conservative capability expiry; the write port uses a ten-minute session lifetime independently of the RPC deadline; blob and session reconciliation rotate retries through persisted timestamps, and cleanup records absence only after a HEAD returns NotFound. Each reconciliation HEAD or DELETE has a 30-second owner deadline; timeouts are retryable, never proof of absence. Ready-blob HEAD probes compare positive persisted size with observed size; mismatches preserve the object and metadata with retry evidence rather than reporting healthy or missing. The observation is fenced by the size and checksum metadata as well as lifecycle/reconciliation revision. HEAD checks size, not body checksum. Finalization pages only eligible asset tombstones (no remaining blobs or retained references) and applies the same guard to the terminal state write;
- immutable image renditions with bounded processing, source body integrity checks, rejection of animated GIF/WebP/APNG and multi-page TIFF inputs rather than silent flattening, WebP output geometry validated against libwebp's 16,383-pixel per-side limit before resize/encoding (actual output, not source or containment bounds), and decoded-buffer limits enforced before RGBA conversion, resize allocation and encoding (per-buffer limits, not an aggregate RSS guarantee), consuming encoder input reuses existing RGBA8 storage and releases the raster before JPEG encoding or PNG optimization, asset-fenced admission/publication, and exact processing-attempt settlement. After encoding, the owner rechecks the active source and immutable metadata and refreshes the exact rendition claim before PUT; publication repeats both checks. Ambiguous commit recovery uses the current asset under the same fence. Invalid ready result metadata (source alias, non-image MIME, nonpositive size or missing/nonpositive dimensions) is preserved for repair rather than reported as a valid rendition. Production ImageWorker instances share one process-local CPU concurrency budget (1–2 jobs); constructing a service per request cannot multiply the budget. Rendition source GET, bounded collection, checksum verification and blocking image processing share the same permit and 60-second deadline, including queue wait. Queued rendition requests do not fetch source bytes before admission, and the collected Bytes are passed to the worker without an additional source-sized copy. A timed-out or externally cancelled blocking job is aborted if still queued; an already running task retains its permit until it exits. A timed-out source loader releases the permit. Invalid recipes are rejected before polling the source loader, and worker construction rejects zero resource limits, unsupported frame counts and unrepresentable deadlines. Explicit custom workers have their own budget. This does not bound already-buffered inputs supplied to the public ImageWorker API, pending output publication or aggregate HTTP response memory;
- owner-local `media_object_write_intents` records before immutable original/rendition PUT; publication consumes the written intent in the same transaction as blob metadata. Confirmed unpublished writes become cleanup-eligible after 15 minutes or explicit compensation; cleanup fences publication before deleting and confirming absence. Reconciliation counts these candidates and removals in its existing inspected/deletions_completed totals. Original and rendition PUT waits are bounded to 30 seconds. A timeout is an unknown outcome, returns a retryable storage error, and leaves the intent in `writing`; it is not proof of cancellation or absence. Unknown PUT outcomes are never reclaimed by time alone.
- the `media/asset` translation-target provider, including exact-locale
  aggregate coverage and a tenant-scoped change cursor;
- Local and env-gated S3-compatible lifecycle integration sources.

## Cross-module reference admission contract

Consumers that persist a relation to a Media asset must use
`MediaAssetReadPort::get_asset_reference_admission` before admission. The owner
returns the requested asset id, its tenant id, and one bounded state:
`admitted` requires an active asset with a ready active blob; `delete_pending`,
`deleted`, and `failed` are never admissible; `not_ready` covers an active
asset whose active blob is missing or not ready. Missing assets remain typed
`NotFound`, and a broken active-blob reference is an invariant failure.

The fact intentionally omits object keys, storage drivers, public URLs, checksums,
binary content and Media-private rows. Consumers therefore cannot reconstruct
Media lifecycle or delivery policy from the admission DTO. Media reconciliation
remains the only owner of storage truth.

## Public image delivery contract


1. A consumer requests a public image descriptor through `MediaPublicImageReadPort` with a deadline-bound `PortContext`.
2. Media loads only the tenant-scoped active asset and ready active blob.
3. Media returns the canonical `MediaItem` so the consumer can apply its own owner relation rule, such as Profiles uploader validation.
4. Absolute/root-relative public URLs remain unchanged.
5. Storage-relative image paths are replaced inside Media with a capability URL containing the asset id and active blob SHA-256. Consumers do not see or reconstruct the object key.
6. Opaque or non-image references return no descriptor, including non-image assets with direct-public file URLs. Capability URL construction requires an exact 64-digit hexadecimal persisted checksum; malformed metadata exposes no capability URL or proxy descriptor and is not automatically rewritten. Direct-public storage URLs retain their existing delivery policy.
7. The capability GET repeats tenant, lifecycle, image MIME, checksum, and object-size validation, then verifies the SHA-256 of the actual body before returning bytes. Same-size corruption is an invariant failure and cannot receive immutable cache headers or a conditional 304 response. Public image reads, staged upload finalization and rendition source reads use one Media-owned exact-length stream collector: the registered size (or staging GET size) must be positive and at most 50 MiB, the GET range must cover the entire object, and any excess chunk is rejected before copying it into the owner buffer. A short stream is rejected before serving or processing. Provider-level chunk allocation remains a separate resource bound. The Media REST adapter uses separate process-wide non-queuing admission limits: two multipart uploads (including profile uploads) and four public image responses. Excess requests receive retryable HTTP 503 before body collection. Both multipart routes require exactly one `file` with filename and content type and validate the complete envelope before persistence; duplicates, unrelated parts and incomplete bodies fail without publishing an asset. Multipart envelope size-limit errors preserve HTTP 413 with a static Media error; malformed envelopes remain HTTP 400, and internal read failures use a static retryable error. Multipart reading has a 120-second total deadline (HTTP 408); persistence is not cancelled by that deadline. Public image retrieval has a 30-second deadline, and a successful response retains its slot in the backing Bytes until the last transport clone is dropped. Conditional 304 responses support weak ETag comparison, comma-separated and repeated `If-None-Match` fields, and still require full validation and release the slot without a body. These limits cover these REST routes, not other ingress, staged completion, reverse proxy buffering or aggregate process RSS.
8. Invalid id, checksum, tenant, lifecycle, state, or MIME combinations are exposed uniformly as not found. Storage/database failures use static unavailable responses and retain details only in logs.
9. The URL is immutable for one active blob and carries one-year immutable cache semantics. A new active blob receives a different checksum URL; a deleted/failed asset no longer resolves.

Direct-public media has the same public-delivery revocation model as before: once a public URL is disclosed, intermediary/client cache lifetime is governed by its immutable content identity. Consumers must not use this capability for private binary delivery.

## Integration

The Next Admin library reads usage and assets and deletes assets through the
same-origin GraphQL gateway. Its requests carry the tenant and expected
session, and a confirmed deletion triggers a fresh list and usage read.

- uses the host-provided direct `object_store` runtime; Media rows keep immutable object references and lifecycle metadata;
- `apps/server` remains the composition root and wiring layer for media routes/GraphQL;
- runtime guard relies on tenant resolution for public image delivery and tenant-scoped module enablement for other public surfaces;
- Profiles consumes the owner descriptor and separately revalidates tenant, profile uploader, and image MIME before presentation;
- `rustok-seo` and other metadata consumers may emit only Media-approved public descriptors;
- no consumer reads Media tables, object keys, or storage handles directly;
- reconciliation consumers may enumerate only owner-scoped reference identities through the public `MediaAssetReferenceListPage`; Media remains authoritative for hold persistence and lifecycle semantics.
- Translation consumes exact Media coverage only through
  `TranslationTargetProvider::read_progress`. Media aggregates source-eligible
  active assets, counts only exact target-row values, and brackets the
  aggregate with its owner cursor. Translation writes, translated-asset
  deletion, and active-asset failure all append cursor evidence transactionally.
  Ordinary and exact locale writers, deletion admission and missing-object
  reconciliation serialize on the tenant-scoped asset before reading mutable
  state. A stale missing-object probe cannot overwrite a newer tombstone.
  PostgreSQL assigns journal positions at commit under a tenant-local head;
  SQLite serializes writers. The migration backfills retained history. Roll
  out the migration before switching Media readers, and drain old inventory
  workers before storing the new versioned checkpoints: older readers cannot
  interpret them. A UUID checkpoint replays the retained journal once;
- the narrow `RUSTOK_PROFILE_MEDIA_PROVIDER=grpc` profile selects only Profiles public-image descriptors. The descriptor RPC source exists, while reachable Media HTTP byte delivery, provider authentication and deployment evidence remain required. No standalone `rustok-media-service` package or whole-module provider selector exists; see the [current scope](../README.md#known-limitations--pending-implementation).

## Verification

- `cargo test -p rustok-media --test public_image_proxy -- --nocapture`
- `node scripts/verify/verify-media-public-image-proxy.mjs`
- `cargo xtask module validate media`
- `cargo xtask module test media`
- `cargo test -p rustok-media --test port_conformance`
- existing targeted upload, translation, lifecycle, reconciliation, admin, Local, and S3 suites.

These commands are maintainer-run and were not executed while publishing this slice.

## Related documents

- [README crate](../README.md)
- [Implementation plan](./implementation-plan.md)
- [Admin package](../admin/README.md)
- [Canonical FBA ports](../ports/README.md)
- [Manifest layer contract](../../../../docs/modules/manifest.md)

## Atomic consumer control-port selection (2026-10-18)

`MediaAssetPorts::new(Arc<Owner>)` groups read/write capabilities from the same
owner instance, including `GrpcMediaProvider`. Consumers requiring durable reference
retention must not combine an unrelated read provider with an embedded write fallback.
The Product consumer uses receipt-bound retain-before-commit and a Product-owned durable
release queue; see its [workflow and open runtime gates](../../rustok-product/docs/media-reference-retention.md).
This does not advance Media transport readiness or certify a new remote deployment.

The Media write port locks the admitted receipt before changing a reference or
translation. Both the owner row and successful replay receipt commit in one
database transaction. Upload, deletion and reconciliation use their persisted
lifecycle checkpoints for object storage recovery and finalize the successful
port receipt in a separate database transaction. If receipt completion fails
with a retryable error, the owner rolls back that receipt transaction before
releasing its exact processing lease. A repeated key can then resume against
the durable lifecycle checkpoint without waiting for lease expiry. An
uncertain commit or lost lease remains governed by normal receipt recovery;
receipt failure must not turn an already committed owner operation into a
terminal failed receipt.

## Public-image HTTP retry advice (2026-10-30; source only)

`public_image_error` retains the Media port's exact `retryable` decision in the canonical
[`rustok-web` error body](../../../libs/rustok-web/CRATE_API.md), independently of its existing
privacy-preserving 404/internal-error status and static message policy. No status inference,
new retry loop, alternate image lookup or exposure of owner diagnostics is introduced.
This is a metadata-only source change, not new mounted/remote execution evidence.

## Restored Ready reference verification

Use the owner CLI against the separately selected restored database and
verified existing Local Storage root. Fence all database/Storage writers,
provider requests and mount changes before running:

```sh
rustok-cli media verify-references --tenant-id <uuid> --writers-drained
```

The Media owner scans Ready blob and active asset rows in bounded keyset
batches in its own read-only PostgreSQL snapshot, never from Storage LIST.
For each Ready blob it validates the independently stored asset/tenant and
canonical object key, checks the exact size, and streams the body checksum.
An absent object, wrong metadata, changed bytes or failed read is not a
successful reference. For each active asset its active blob must be Ready
and belong to the same asset and tenant. Unix Local Storage placement and
paths are checked before observation and root identity is rechecked after.
The redacted report includes counts, tenant and root device/inode but no
object keys/content; compare placement to the backup tool's verified root.
CLI returns failure for mismatches or unresolved PUTs and does not mutate
rows, repair files, run reconciliation or claim serving admission. An empty
scope is not proof that a tenant exists or that all tenants were covered.
Pending/deleted blob lifecycle, renditions, external references,
other owner domains, authenticated database/root admission and the
platform recovery operation ledger require separate checks.
[Run 51997846761](https://github.com/RusTokRs/RusTok/actions/runs/51997846761)
on `85aad2ec` passed the exact Media owner lifecycle test on a disposable
PostgreSQL 16 database owned by a non-superuser role, plus the exact CLI
option test and previous seventeen archive/migration checks. Missing object,
same-length corruption and invalid active link were refused without changing
rows/bytes; the second tenant remained healthy.
On the isolated PostgreSQL recovery path, `recovery_observation` now
binds verified Ready/active references and absence of unresolved PUTs to the
exact physical database, terminal migration journal digest, tenant and
Local Storage root under the canonical transaction writer fence. SQLite
fixtures do not emit recovery evidence. This unsigned observation must be
joined to independently admitted recovery context; it grants no serving
authority.
[Run 52002944410](https://github.com/RusTokRs/RusTok/actions/runs/52002944410) verified the bound owner observation on actual PostgreSQL 16.

## Unconfirmed object-write recovery

The journal's `writing` rows mean that the storage write may still be in flight,
may have failed, or may have completed before the database acknowledgement.
They deliberately remain outside automatic deletion. Inventory them through the
Media owner's database, not a global bucket scan:

```sql
SELECT id, tenant_id, object_key, created_at, updated_at
FROM media_object_write_intents WHERE state = 'writing'
ORDER BY updated_at, id;
```

Escalate old rows to an operator. Before any manual disposition, stop all Media
writers, fence provider requests and credentials, protect backups, verify the
exact key against Media blob metadata, and establish that no in-flight PUT can
still complete. The journal is not safe to discard or blindly change to written.
Historical orphan objects predating the migration are not automatically covered.
Confirmed-write cleanup assumes no further PUT is dispatched for an intent
after its successful acknowledgement; provider-side delayed request/retry
behavior and durable deletion after power loss remain separate evidence gates.
Deploy the migration before starting new writers and drain old writers before
claiming complete coverage. Do not downgrade with unresolved intents. Live
multi-replica, provider quiescence and power-loss verification remain open.

## Recovery of interrupted processing attempts

The nullable `attempt_id` columns in upload sessions and renditions identify
one claim, independent of database timestamp precision. Finalization may be
reclaimed after 60 seconds, provided the upload has not expired. Rendition
processing may be reclaimed after five minutes. These are soft takeover
windows, not worker cancellation or provider quiescence: the older worker may
continue I/O, but its UUID cannot publish or settle a replacement. Object-write
intents protect separately keyed output. Retryable staging/storage/DB failures
release the exact upload claim to Pending; content validation stays terminal.
Image worker timeouts and operational failures are retryable port errors,
not invalid-image validation failures. REST maps them to 504 or 503 and
GraphQL returns its static internal error; detailed worker diagnostics stay
in logs. If encountered during staged finalization, these failures release
the exact claim back to Pending.
Staging finalization has two independent process-local body slots, acquired
before a new claim and held through publication/settlement. Published replay
needs no slot. Saturation is a retryable storage-category error without a
session state change. Staging GET and body collection share a 30-second
deadline; timeout releases the exact claim for retry. After reading, the
attempt must still be current and unexpired before starting an immutable PUT,
and its soft takeover timestamp is refreshed. The publication transaction
still fences the attempt after PUT; the read deadline does not cover PUT or
database publication. The immutable PUT has its own 30-second wait deadline. These slots are separate from REST and rendition
admission and do not bound all process memory.
Recovery is request-driven; there is no autonomous rendition re-encoder.
Asset deletion and confirmed loss of the active source invalidate Pending,
Processing and Ready renditions in the owner asset transaction. Attempt IDs
are cleared, but result blob IDs remain as historical evidence. Source loss
does not delete otherwise intact rendition bytes; explicit asset deletion
still owns physical cleanup. A missing rendition result on an active asset
remains independently retryable.
The write port marks in-progress conflicts retryable and releases the owner
operation receipt, so the same idempotency key can resume the exact request.
Expired sessions remain terminal conflicts. Reconciliation preserves a
completed session without its linked asset as inconsistent evidence, records
a retryable observation, and rotates it behind other cleanup candidates
instead of aborting a tenant or all-tenant batch. It never deletes that
session's staging object automatically.
A successful presigned prepare receipt
never extends its original capability expiry: replay after that advertised
expiry or the persisted session expiry returns `media.upload_session_expired`;
a new upload requires a new idempotency key. Prepare replay exposes the original URL only for a live pending session with a canonical staging key and no cleanup marker. Finalizing is a retryable conflict; completed and failed sessions cannot return a staging URL. Signing rechecks the actor, pending state, canonical key and persisted expiry after the asynchronous provider call. Previously issued signed URLs are not revoked by these checks. User actors must supply a non-nil UUID and can complete or
replay only their own user-bound sessions. Finalization rechecks the user
binding after receipt admission and includes the observed actor in claim,
refresh and publication predicates. Trusted service/system actors
operate on the tenant-scoped non-user lane; their IDs are never persisted as
user UUIDs. Direct owner-local finalization remains a trusted internal entry
point. Service-to-service ownership within that non-user lane is not a separate
authorization boundary. Re-signing an existing session checks the immutable
upload metadata and user identity.

### Staging owner binding cutover

Migration `m20261212_000009_bind_media_upload_owner` adds nullable
`media_upload_sessions.owner_module`. New sessions always persist the
normalized module independently of the key; signing, finalization, publication
and cleanup require the same owner. The migration backfills module-scoped
sessions only from an existing same-tenant asset linked by upload_session_id.
Historical tenant-only sessions keep NULL and use the general module on
publication. A module-scoped historical session without a linked asset remains
unverified: no re-sign, read or delete is authorized from its key alone.
Drain old writers and outstanding signed sessions before applying the migration
and deploying new binaries (signed URLs can live up to 15 minutes). Inspect
unverified historical rows against independent evidence before repairing
owner_module; do not infer it from the locator or bulk-delete their objects.
Already published assets remain replayable. Rollback drops the owner field
and weakens staging identity checks; drain new writers first.
Drain older binaries before enabling this protocol, and before rollback; old
writers do not enforce the new attempt fence. Apply the schema migration first.

## Read-only historical object inventory

Use the Media command provider's `media inventory --tenant-id <uuid> --limit 100`
(with or without `--dry-run`). Tenant is mandatory. The command traverses
both Media object and staging prefixes, including pre-module historical keys,
using batches of 100 metadata rows. The limit (1–1000) bounds samples for each
finding and unresolved PUT samples, not the total number of listed objects.
Counts and listed byte totals describe observed objects, not a cross-store
snapshot or total physical disk use. Identity matches at a different key are
reported as metadata conflicts. Noncanonical unknown PUT keys are redacted
from samples. The sample order
is provider-dependent. The command returns an error on list or database failure
rather than reporting a partial scan as complete. Each LIST stream advancement
and unknown PUT HEAD has a 30-second provider wait deadline, not a total scan
deadline. A stalled LIST fails the scan; HEAD failures and timeouts are
reported per sample as probe errors, never as absence. No object or metadata
is modified by inventory itself.
Normal runtime initialization may provision the configured Local root.

Untracked candidates, visible deleted blobs or cleaned staging keys, metadata
conflicts, and size mismatches require operator review. The default inventory does not
verify body checksums. With `--verify-checksums`, canonical size-matched Ready blobs
are read sequentially with streaming SHA-256, a positive size bounded by the existing
Media maximum and a 30-second per-object GET/body deadline. Verified blobs are
classified as `blob_checksum_verified`; same-size digest mismatch, range/body-size
mismatch, invalid checksum metadata and provider/timeout failures have distinct
findings. Non-Ready blobs, staging, unknown writes and conflicts are not body-read.
The scan only verifies listed objects; missing objects remain reconciliation's
responsibility. Read and egress costs scale with the tenant's Ready bytes. Neither
mode inspects hidden Local temporary files, lists incomplete S3 multipart uploads
or scans other namespaces. A live publication or deletion may
change observations during the scan. Do not use the output as a deletion manifest:
quiesce/fence all writers and provider requests, verify ownership and backups,
and recheck exact metadata and storage before manual disposition. HEAD NotFound
for a writing intent never proves that a delayed PUT cannot complete. Inventory
output contains private storage keys and is for trusted operators only.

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

Media now serializes Taxonomy retain/release on a permanent exact generation
row, even before the first hold exists. An authorized release retires that
generation in the same transaction as exact hold deletion (including when
already absent). Late fresh retain commands and tuple rebinding are refused;
historical retain receipts may replay but do not restore a hold. Other owner
namespaces keep their existing behavior. The migration seeds current Taxonomy
holds and refuses rollback with any generation history. Generation rows have
no tenant/asset cascade. Quiesce old Media writers before migration/cutover;
pre-migration release receipts do not prove retirement and require a fresh
authorized release operation identity. This is not administrative release
authority: Taxonomy must still prove local retirement and authorize the exact
generation before invoking the Media release port. No cleanup caller or
runtime activation is added. SQLite regression source is authored; PostgreSQL
concurrency and real remote execution remain unverified.
