# rustok-media

## Purpose

`rustok-media` owns media asset uploads, metadata, translations, delivery descriptors, and transport adapters for RusToK.

## FBA deployment scope

Media maintains a single domain module identity (`crates/modules/rustok-media`). Under the [canonical FBA owner-ports contract](../../../DECISIONS/2026-11-11-canonical-fba-owner-ports.md) and [canonical backend layout](../../../docs/backend/module-backend-implementation.md#remote-fba-module-layout):
- Contract and client/server adapters are defined in the nested `crates/modules/rustok-media/ports` package (`rustok-media-ports`, Cargo workspace member, zero database/ORM/storage driver dependencies).
- Out-of-process standalone service execution is provided by `src/bin/service.rs` behind feature `service` (`rustok-media-service`), with database sovereignty running against its own PostgreSQL schema without requiring foreign tables or `apps/server`.
- Modular monolith remains the default deployment mode; the host application selects between in-process local calls or authenticated loopback/TLS gRPC at runtime.
- Pure binary data transfers remain on dedicated HTTP streaming endpoints; binary bodies never enter the gRPC framing plane.

## Standalone Service Execution

To run Media as an isolated out-of-process service:

```bash
# Run migrations and launch standalone gRPC daemon on loopback (local development)
RUSTOK_MEDIA_SERVICE_BIND=127.0.0.1:7444 \
RUSTOK_MEDIA_DATABASE_URL=postgres://media_user:password@localhost:5432/media_db \
RUSTOK_MEDIA_GRPC_BEARER_TOKEN=secret-token \
RUSTOK_MEDIA_SERVICE_ALLOW_INSECURE_LOOPBACK=true \
cargo run -p rustok-media --bin rustok-media-service --features service
```

For production deployments, TLS certificates (`RUSTOK_MEDIA_SERVICE_TLS_CERT_PATH` and `RUSTOK_MEDIA_SERVICE_TLS_KEY_PATH`) must be supplied; non-loopback plaintext bindings are rejected.

## Build features

The default `server` feature includes the runtime and historical schema.
The global migrator selects only `migrations` without default features.
The same owner, DDL, journal entries and dependencies are used in both modes.

## Responsibilities

- Provide the shared media domain service and SeaORM entities for uploads and localized metadata with normalized locale/text translation inputs.
- Own media GraphQL and REST transport adapters for module-facing APIs. REST list supports the same optional literal filename and ready-image filters as GraphQL; general and module lists exclude missing or misowned active blob references before counting and paging; GraphQL owner errors preserve retryability in extensions. gRPC requires non-nil UUID tenant authority and does not echo malformed request JSON diagnostics.
- Keep REST upload/list/get/delete/translation handlers on narrow `MediaHttpRuntime` state; the manifest-declared Axum router builds it from `HostRuntimeContext` and a typed storage handle.
- Publish the module-owned Leptos admin UI crate `rustok-media-admin`.
- Own storage-backed media lifecycle state while calling the shared `object_store` runtime directly.
- Own write-port idempotency semantics and tenant-composite persistence
  integrity through the shared SQL `owner_operation_receipts` ledger under
  the `media` owner namespace.
- Publish `MediaTranslationTargetProvider` for bounded exact-locale discovery,
  exact reads, validation, CAS apply, exact aggregate coverage, and
  tenant-scoped change-cursor repair through the shared translation target
  registry. Media metadata fields are plain text and therefore publish an
  explicit empty protected-token ledger.
- Commit every translation write with an append-only owner cursor record.
  Translation reads it through the provider port. Provider apply commits its
  stable idempotency receipt in the same owner transaction.
- Commit translated-asset deletion and active-asset failure with
  deleted/unavailable translation cursor evidence so aggregate freshness
  cannot remain falsely current.
- Generate immutable source and rendition keys through the canonical tenant/date/shard policy.
- Own validated image edit recipes and bounded pure-Rust processing. Inspection, upload decoding and rendition frame probes/decoding pass the owner dimension and allocation limits to supported codecs; explicit pixel and raster checks remain mandatory. Inspection and newly uploaded image metadata use EXIF-oriented display dimensions; originals remain byte-for-byte unchanged. Codec limits are not a hard process-memory guarantee.
- Publish the module-local `rustok-media-cli` adapter with `media reconcile`, keeping CLI/runtime assembly outside the domain crate.
- Expose `MediaImageDescriptor` as the typed cross-module image contract (`url/alt/size/mime` + derived helpers, delivery profile, and public URL policy) for SEO and other read-side consumers.
- Publish `MediaAssetReadPort` / `media.asset_read` source-locked FBA evidence, including deadline/context guards, typed `PortError` retryability mapping, and `MediaAssetSummary` kind/usage metadata for consumers.
- Expose a bounded `MediaAssetReferenceListPage` owner-read operation for deterministic consumer-reference reconciliation; results are tenant-scoped and keyed by stable reference identity, without exposing Media storage details.
- Publish `MediaAssetWritePort` / `media.asset_write` for upload preparation/completion, deletion, translations, and tenant-scoped reconciliation. Binary bodies never enter generic write-port DTOs.
- Publish `MediaPublicImageReadPort` for public presentation through the embedded owner and implemented remote descriptor adapter. It returns the canonical `MediaItem` plus a Media-issued descriptor: direct-public URLs remain unchanged, storage-relative image paths become immutable capability URLs, and opaque references remain unavailable.
- Serve capability URLs at `/api/media/public/images/{id}/{checksum_sha256}`. The handler verifies tenant, active asset/blob, ready state, image MIME, active-blob SHA-256, object size, and the actual body SHA-256 before returning bytes with immutable cache headers and ETag.

## Interactions

- Depends on `rustok-core` for shared runtime helpers such as `generate_id()`.
- Depends on `object_store` directly for blob operations and on `rustok-storage` only for runtime construction, delivery configuration, and key policy.
- Depends on `rustok-api` for shared tenant/auth and port contracts.
- Uses `rustok-translation-targets` for the provider contract and
  `rustok-outbox-storage` for shared SQL operation receipts. The standalone
  Media service provisions those receipts and its own schema without `sys_events`.
- Exposes its own GraphQL and REST adapters; `apps/server` acts only as a composition root and re-export shim for media transport entry points.
- Exposes `mediaUsage` from the owner `MediaQuery`; `apps/server` only composes the module query.
- General and profile REST uploads validate a complete multipart envelope containing exactly one named `file` with filename and content type before owner persistence. Extra or incomplete parts are rejected.
- Media-library REST adapters require authenticated `AuthContext`; the public-image capability GET is intentionally unauthenticated and derives tenant authority from `TenantContext`, while an invalid id/checksum/tenant/lifecycle/MIME combination is indistinguishable as not found.
- `rustok-seo`, Profiles, and owner SEO providers consume Media-owned image descriptors without raw media blob coupling.
- Profiles revalidates tenant, uploader, and image MIME on the `MediaItem` returned alongside the descriptor; it never constructs the capability path.
- `rustok-media-admin` uses native Leptos `#[server]` functions as the default internal data layer, keeps GraphQL as the selected path for list/detail/translations/delete/usage, and preserves REST upload via `/api/media`.
- Media is a whole-module extraction pilot following canonical FBA. `rustok-media-ports` supplies metadata/control and public-image descriptor adapters. The owner HTTP/storage endpoint delivers bytes.

## Entry points

- `MediaService`
- `MediaTranslationTargetProvider`
- `MediaPublicImageService` / `MediaPublicImageReadPort`
- `MediaHttpRuntime`
- `load_media_usage_snapshot`
- `graphql::MediaQuery` / `graphql::MediaMutation`
- `controllers::axum_router`
- `rustok-media-admin`
- `MediaReconciliationDecision` / `MediaReconciliationReport`
- `rustok-media-cli` (`media reconcile [--limit <count>]`)
- `MediaAssetSummary` / `MediaAssetKind` / `MediaAssetUsageProfile`
- `MediaAssetReadPort` / `MediaAssetWritePort`
- `MediaAssetReferenceListRequest` / `MediaAssetReferenceListPage`
- `MediaUploadRequest` / `MediaUploadTarget`
- `rustok-media-ports::grpc::{GrpcMediaProvider, MediaGrpcService}`
- `CreateRenditionInput` / `MediaRenditionItem` / `ImageWorker`
- `PrepareUploadSessionInput` / `PreparedUploadSession`
- `MediaImageDescriptor` / `MediaImageDeliveryProfile` / `MediaImagePublicUrlPolicy`
- `MediaItem` / `MediaTranslationItem`
- `UploadInput` / `UpsertTranslationInput` / `NormalizedTranslationInput`

## Runtime notes

- Translation upserts convert external locale strings to
  `rustok_api::TenantLocale` before owner persistence, preserving canonical
  BCP47 casing and rejecting storage-only `und`; blank optional text fields
  become `None`, and translation lists are returned in locale order.
- `apply_exact_translation` locks the asset and ordered source/target locale
  rows in one owner transaction, checks both expected revisions, and advances
  only the exact target revision. Ordinary upserts, deletion admission, and
  missing-object reconciliation use the same asset write fence; stale probes
  cannot overwrite a newer blob lifecycle state.
- Provider apply admits a `media`-scoped shared receipt before the owner write,
  then commits its result with the Media mutation and change evidence in the
  same transaction; the generic ledger never owns Media lifecycle semantics.
- Change cursors are opaque, tenant-scoped positions assigned in commit
  order, not UUIDs. Every non-empty `read_changes` page returns the last
  consumed position. A legacy UUID checkpoint restarts the retained journal
  so a previously skipped change is not lost. Replaying a provider
  idempotency key does not append another change.
- Aggregate progress counts only exact target-row values for source-eligible
  active assets. It brackets count queries with the owner cursor and retries a
  changing observation instead of returning internally inconsistent facts.
- Reconciliation rotates delete-pending and ready blobs together by oldest persisted observation, even at limit one, and preserves owner-local lifecycle evidence. Results are conditional on the exact observed row; physical deletion requires a follow-up HEAD returning NotFound. Missing rendition output is isolated from a healthy source asset.
- Originals and renditions persist a Media-owned write intent before conditional object creation. Publication consumes the confirmed intent atomically with blob metadata; abandoned confirmed writes are fenced and reclaimed by reconciliation. Original and rendition PUT waits are bounded to 30 seconds; a timeout leaves an unresolved write intent and returns a retryable storage error. Unknown PUT outcomes retain evidence for offline recovery.
- Reconciliation checks object metadata size before reporting a ready blob healthy. Size mismatches remain retryable, preserve bytes and metadata for operator repair, and clear the diagnostic on a subsequent matching observation. HEAD and DELETE each have a 30-second owner deadline; a timeout is not absence. HEAD does not verify the object checksum.
- Upload-session reconciliation removes completed or expired staging objects and preserves retryable failures. Repeating finalization returns the asset already bound to the session. Replaying preparation returns a staging URL only while the session is pending and unexpired; finalizing is retryable, completed/failed sessions cannot expose the URL, and signing rechecks the session after provider I/O. Previously issued signed URLs remain valid until provider expiry.
- Public-image capability URLs bind the stable asset id to the active blob checksum. Changing the active blob changes the URL; deleting or failing the asset/blob makes the old URL unavailable.
- The public image handler returns `Cache-Control: public, max-age=31536000, immutable`, a checksum ETag, `nosniff`, and the owner MIME/length. Conditional GET supports weak and repeated `If-None-Match` tags only after full body integrity validation. It never exposes storage keys in the URL or an error body.
- Port calls require deadline semantics, UUID tenant context, non-retryable domain validation/access errors, and retryable unavailable errors for storage/database failures.

## Verification

- `cargo test -p rustok-media --test public_image_proxy -- --nocapture`
- `node scripts/verify/verify-media-public-image-proxy.mjs`
- existing Media module, lifecycle, FBA, admin-boundary, Local, and S3 verification commands remain maintainer-run.

## Docs

- [CRATE_API.md](CRATE_API.md)
- [Module docs](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
- [Media and Search extraction ADR](../../../DECISIONS/2026-07-16-media-search-extraction-boundaries.md)
- [Platform docs index](../../../docs/index.md)

Self-service image pickers use `myMediaImages` (GraphQL) or
`MediaService::list_own_ready_images` (native). Both are limited to the newest
50 active assets with ready image blobs uploaded by the verified actor
in the current tenant, and return only asset IDs and original names.
The general tenant media library still requires Media list permission.

`POST /api/media/profile-images` accepts one multipart `file` for the
authenticated human in the current tenant. It requires the existing Media
create permission and both modules to be enabled. Only verified PNG, JPEG
and WebP images up to 512 KiB and 2048 × 2048 are accepted. The response is
uncacheable and contains only the new asset ID and filename. Upload does not
change any profile fields.


### AI-generated images

The optional AI Media binding calls `LocalizedMediaImportPort`. Media
validates the content and commits the asset, blob, initial translation and
operation receipt together. Retrying the same operation returns its original
receipt. [Media ports](ports/README.md#co-located-localized-import)

Upload finalization and rendition processing use per-attempt UUID fences. A
fresh in-progress claim is not displaced; an unexpired upload can be reclaimed
after 60 seconds and a rendition after five minutes. Retryable storage/DB
failures release only the matching upload claim; validation failures remain
terminal. A replaced attempt cannot publish or settle its successor. Renditions refresh the exact claim and recheck the active source and immutable metadata after encoding, before PUT and again at publication; ambiguous commit recovery reads the current source under the owner fence. Invalid ready result metadata fails closed without replacing the existing object. Staged finalization rechecks its exact live claim after reading staging and again after image validation before starting the immutable PUT; publication retains the transactional fence.

For backup recovery, `media verify-references --tenant-id <uuid> --writers-drained`
is a separate read-only database-first diagnostic. It verifies every Ready
blob and active asset link for the explicit tenant, including absent files,
and reports unresolved PUTs. It neither repairs metadata nor grants serving
authority. Verified by [Run 51997846761](https://github.com/RusTokRs/RusTok/actions/runs/51997846761) on PostgreSQL 16. See [owner verification details](docs/README.md#restored-ready-reference-verification).

The owner CLI `media inventory --tenant-id <uuid> --limit <sample-count>` is
read-only. It lists tenant object/staging prefixes, classifies exact metadata
matches and untracked candidates, and reports unconfirmed PUT observations.
The limit caps samples per finding (and unknown PUT samples), not traversal.
LIST advancement and unresolved PUT HEAD probes have a 30-second wait deadline;
a stalled LIST fails the scan and a stalled HEAD is reported as a probe error.
Optional `--verify-checksums` streams SHA-256 for canonical, size-matched Ready blobs with a 30-second per-object deadline. This read-only mode reports checksum, stream/range, metadata and provider failures separately; it does not repair bytes or prove absence of unlisted objects.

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


### Host Translation authority

The server exposes the embedded Media Translation provider only for a
deployment-selected Media owner. A separately supplied asset read/write or
admin authority does not implicitly authorize a local metadata writer; that
deployment must publish an explicit Translation provider if it supports
exact-locale operations. A public-image presentation binding alone does not
replace asset ownership.
