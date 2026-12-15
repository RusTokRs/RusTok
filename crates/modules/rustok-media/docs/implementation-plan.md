# Implementation plan for `rustok-media`

## Target state

Media owns the complete asset lifecycle: stable assets, immutable source blobs, immutable renditions, edit recipes, upload sessions, translations, delivery descriptors, public image delivery, reconciliation, and deletion evidence. Bytes live in the direct `object_store` runtime. Searchable ownership and lifecycle state live in Media-owned database tables.

The modular monolith uses those tables in the shared PostgreSQL deployment. Whole-module extraction moves the schema and Media storage credentials together; it does not require a separate database server before extraction.

## Current state

- `rustok-media` publishes the migration for `media_assets`, `media_blobs`,
  `media_renditions`, `media_upload_sessions`, `media_translations`, and
  `media_translation_changes`. The Core Outbox migration owns the shared
  `owner_operation_receipts` ledger used by Media under owner slug `media`.
- Media translation writes convert transport strings to the canonical
  `rustok_api::TenantLocale` at the owner boundary; `und` and malformed locale
  tags cannot reach `media_translations`.
- Exact translation apply uses durable locale revisions and one transaction
  over the active asset plus ordered source/target rows. Stale source, stale
  target, unexpected target creation, and revision exhaustion fail closed.
  Ordinary upserts, exact apply, deletion admission and missing-object reconciliation
  share the owner asset write fence; SQLite acquires its write reservation before
  reading. Reconciliation rechecks the blob state under the asset fence instead of
  overwriting a newer lifecycle transition with a stale probe. Source regressions
  are authored; PostgreSQL concurrency execution remains a maintainer gate.
- `MediaTranslationTargetProvider` is registered by the server composition
  root as `media/asset`. It exposes bounded UUID cursor discovery, exact
  locale-only snapshots, stable field identities and hashes, permission floors,
  validation, one-resource CAS apply, exact source/target aggregate coverage,
  typed error severity, an explicit empty protected-token ledger for its
  plain-text fields, and a tenant-scoped owner change cursor. Aggregate reads
  use a stable
  before/after cursor window, count no locale fallback, and expose only
  source-eligible active assets.
- Provider apply commits the exact target update, stable idempotency receipt,
  and append-only change record in the same transaction. Replay returns the
  original receipt without another change record.
- Provider authorization is evaluated on every apply call. Its durable
  idempotency request hash is actor-neutral and binds the tenant, operation
  kind, exact patch, and mutation key, so a separately authorized Translation
  recovery operator can reconcile the original mutation identity without
  duplicating the owner write.
- Non-provider Media translation writes commit the same append-only change
  record atomically with the locale row, so REST, GraphQL,
  native, AI-originated, embedded-port, and provider paths cannot silently
  bypass inventory repair evidence.
- Translated-asset deletion and active-asset failure append deleted/unavailable
  cursor records in the same owner transaction as their
  lifecycle transition, preventing false-current Translation projections.
- Production inventory enablement still requires projection replay, cursor
  checkpoint recovery, and sustained multi-replica operational evidence.
- Original uploads and rendition results reserve a durable Media-owned object write intent before conditional create. A confirmed intent is consumed atomically with blob publication; compensation and expiry reconciliation compete for that intent, not an absent blob query. Confirmed writes abandoned for 15 minutes are fenced before cleanup. Immutable original/rendition PUT waits have a 30-second owner deadline; timeouts preserve the `writing` intent and return retryable storage errors. Ambiguous PUT outcomes remain recorded for operator recovery; no time-only deletion, historical orphan coverage or live-provider quiescence claim. Source regressions unrun.
- Blob rows persist SHA-256, verified MIME, size, dimensions, timestamps, lifecycle state, retry count, and last error.
- Delete requests persist tombstones before deleting objects. Successful deletion and `NotFound` complete tombstones; transient failures remain restart-safe work.
- Reconciliation rotates delete-pending and ready rows together by oldest persisted observation, fences result writes against the observed row revision, isolates missing rendition results, and rotates expired staging cleanup by last update. Inconsistent completed sessions without a linked asset are isolated and rotated as retryable observations; their staging objects and completion evidence remain untouched for operator review. Asset tombstone finalization selects only candidates without remaining blob work or retained references before applying its limit, and rechecks the same owner predicate in the terminal update; a blocked oldest tombstone cannot starve later completed deletions. Every deletion path requires DELETE followed by HEAD NotFound, with a 30-second deadline per provider operation. Ready HEAD probes compare the exact persisted positive size; mismatches rotate as retryable evidence without deleting or declaring the object missing. A repaired size clears the error on a later observation; same-size corruption requires body verification, not HEAD. Observation settlement also fences size and checksum metadata. This is a point-in-time absence check, not a durable provider deletion or a fence against an already admitted signed PUT. Regression sources are unrun.
- Presigned S3 sessions persist tenant/actor, expected type/size, staging key, expiry, and completion. Signing and re-signing derive a whole-second capability lifetime from the remaining persisted window, reserve a bounded signing budget, and recheck the actor, pending state, canonical staging identity and absolute deadline before returning the URL. Successful prepare receipt replay applies the same pending-session admission; finalizing is retryable and completed/failed sessions cannot expose a staging URL. Previously issued URLs are not revoked. Zero-length direct preparation is invalid content, not a size overflow. The returned capability expiry is conservative; the control port uses a ten-minute owner session rather than treating its RPC deadline as binary-upload time. The direct preparation input accepts 2 seconds through 15 minutes. Source regression authored, unrun; external provider clock and in-flight PUT behavior remain runtime verification gates. The exact live finalization claim is refreshed after the staging read and again after image validation, before starting immutable PUT. Asset publication and completion commit atomically; expiry reconciliation fences publication before deleting staging. Cleanup waits until signed PUT expiry, including legacy early-cleanup markers, and preserves failed state and completion timestamps. Source regressions authored, provider runtime evidence pending.
- Immutable recipes normalize orientation and apply bounded transforms/encoders through a bounded worker. Animated PNG joins GIF/WebP in the rendition animation rejection policy; multi-page TIFF is likewise rejected using the existing TIFF codec's page-chain check, while single-page renditions and original uploads remain supported; RGBA conversion, resize allocation and encoding enforce the decoded-buffer byte limit even for originally compact grayscale/RGB sources. The worker rejects semaphore capacities above the Tokio limit, zero resource bounds, unsupported frame counts and unrepresentable deadlines instead of admitting impossible work. Inspection, upload and rendition codec setup share dimension/allocation limits, including animation probes; explicit pixel/raster checks remain in place. Invalid recipes do not fetch source bodies, and timeouts and dropped caller futures abort blocking jobs that have not started; running jobs retain admission. Codec limits are best-effort, not an aggregate RSS guarantee. Source regressions authored, unrun. Rendition admission and result publication take the asset write fence and require a ready active source. Asset deletion and confirmed source loss invalidate live rendition claims and Ready metadata in the same owner transaction, preserving result blob history; a failed source is not a deletion command for otherwise intact results. Regression sources authored, unrun. Processing validates the source body size and SHA-256; success and failure settlement require the exact per-attempt UUID; stale Processing can be reclaimed after five minutes. Unexpired Finalizing uploads can be reclaimed after 60 seconds, and retryable storage/database errors release only their exact claim. Both windows allow takeover rather than cancelling old workers. In-progress conflicts release retryable write-port receipts so a repeated idempotency key is not permanently poisoned. Renditions refresh the exact processing attempt after encoding, before immutable PUT, and at publication under the asset fence; both checks compare source identity, readiness and immutable metadata. Key construction failure settles the exact attempt. Ambiguous commit recovery verifies the attempt's own result blob and rechecks the current source under the asset fence before returning it. Invalid ready result metadata fails closed without replacing the existing object. Source regressions authored, multi-replica runtime evidence pending.
- REST list delegates optional ready-image and literal filename filters to the same owner query as GraphQL. Owner error retryability survives GraphQL extensions and REST temporary conflicts/signing failures. gRPC requires a non-nil tenant UUID at authentication/client/dispatch boundaries and returns static malformed JSON/response encoding diagnostics. Regression sources authored, unrun.
- Media descriptors classify URLs as direct-public, proxy-required, or not-addressable. `MediaItem.public_url` is never a storage object key: when a configured public base is absent, ready image assets use the Media-owned immutable public-image capability URL, while non-image assets expose no public URL until a Media-owned delivery capability exists.
- `MediaPublicImageReadPort` returns one owner result containing the canonical `MediaItem` and the descriptor selected by Media delivery policy.
- `MediaAssetReadPort::get_asset_reference_admission` publishes a bounded cross-module lifecycle fact: only `active + ready` assets are reference-admissible; delete-pending, deleted, failed, and not-ready states fail closed without exposing storage or delivery details.
- `MediaAssetWritePort::retain_asset_reference` / `release_asset_reference` publish durable Media-owned reference holds. Database lifecycle guards make retained references deletion-safe; shared write idempotency protects retries.
- `MediaPublicImageService` preserves direct-public descriptors, replaces storage-relative image paths with `/api/media/public/images/{id}/{active_blob_sha256}`, and drops opaque references.
- The public image handler verifies tenant, active asset/blob, ready state, image MIME, checksum, object metadata size, body size, and actual body SHA-256. Same-size object corruption fails closed before immutable cache or conditional response handling. It returns checksum ETag, one-year immutable cache semantics, content type/length, and `nosniff`. Conditional GET uses weak comparison across repeated/list-valued `If-None-Match` fields after integrity validation. General and profile multipart uploads share exact single-file envelope admission before persistence; extra or incomplete parts cannot publish an asset. Regression sources authored; checks unrun.
- Invalid id/checksum/tenant/lifecycle/state/MIME combinations are indistinguishable as not found; storage/database/invariant failures return static unavailable messages while details remain in logs.
- Profiles consumes this owner surface for GraphQL and native storefront avatar/banner presentation and independently revalidates tenant, uploader, and image MIME.
- `rustok-media-ports` now carries `MediaPublicImageAsset` through `GetPublicImageAsset` with deadline propagation, exact typed owner errors, trusted authority, and explicit operation authorization. Image bytes remain outside gRPC.

## FFA/FBA boundary

- FFA status: `in_progress`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`
- Provider contracts: `MediaAssetReadPort`, `MediaPublicImageReadPort`, and `MediaAssetWritePort`.
- Cross-module consumers receive typed descriptors and control operations, never object-store handles or storage keys.
- Local streaming REST and presigned object-store PUT are Media-owned binary transports. The public image capability GET is also Media-owned binary delivery; generic gRPC DTOs carry no bytes.
- `rustok-media-ports` provides tonic client/server adapters for metadata, public descriptor selection, and write/control contracts.
- The public-image gRPC server requires explicit `with_public_image_provider(...)` configuration and a separate `MediaGrpcOperation::GetPublicImageAsset` grant. Generic asset-read authorization does not imply public URL selection.
- Source-level embedded/loopback conformance now covers owner-selected capability descriptors, deadlines, deleted-state errors, and explicit trusted operation grants.
- Remote byte delivery is not a gRPC concern. Extracted deployments still need a reachable Media HTTP ingress, public base routing when a shared relative ingress is unavailable, cache/conditional-GET evidence, mTLS, readiness, isolated database/storage, rollback, and performance evidence.
- This addition does not promote Media beyond its current FBA status.
- Actual consumer startup selection is `RUSTOK_PROFILE_MEDIA_PROVIDER=grpc`,
  with `RUSTOK_PROFILE_MEDIA_GRPC_ENDPOINT` and optional
  `RUSTOK_PROFILE_MEDIA_PUBLIC_ORIGIN`. It replaces Profiles' public-image descriptor
  provider only. Other Media operations and HTTP byte delivery are not switched by it.
- The repository has no standalone `rustok-media-service` package or whole-module
  `RUSTOK_MEDIA_PROVIDER` selector. Media remains a proposed whole-module extraction pilot
  under the [July 16 proposal](../../../../DECISIONS/2026-07-16-media-search-extraction-boundaries.md),
  not an already deployed isolated owner. The remote descriptor source is not a substitute
  for a provider host, authenticated authority, HTTP ingress or production runtime evidence.

## Public image capability model

```text
/api/media/public/images/{asset_id}/{active_blob_sha256}
```

- The asset id is stable; the checksum binds the URL to one immutable active blob.
- Changing the active blob changes the capability URL.
- Deleting/failing the asset or active blob invalidates resolution.
- The URL contains no object key, tenant id, uploader id, filename, or storage backend detail.
- A missing storage public base never causes `MediaItem.public_url` to fall back to the internal object key; Media image items instead receive the same checksum-bound capability URL that `MediaPublicImageReadPort` returns.
- Tenant is selected by host `TenantContext`, not accepted from the path.
- The handler is unauthenticated because it serves an already approved public descriptor. It is not a private-download authorization mechanism.
- Capability disclosure has the same cache/revocation model as direct-public immutable media. Consumers must not use this path for private binary content.
- A relative capability URL requires deployment routing that sends the path to the Media HTTP owner. A separate Media origin must publish an owner-configured public URL before production extraction.

## Object layout

Media uses only `ObjectKey::chronological`:

```text
media/objects/tenants/{tenant_id}/YYYY/MM/DD/{shard}/{blob_id}.{ext}
media/staging/tenants/{tenant_id}/YYYY/MM/DD/{shard}/{upload_id}.upload
```

The database remains the index; consumers never derive or list these keys.

## Delivery order

1. **Completed — direct storage and canonical keys.**
2. **Completed — Media-owned persistence and lifecycle evidence.**
3. **Implemented — immutable image renditions and bounded processing.**
4. **Implemented — restart-safe reconciliation.**
5. **Implemented — metadata/write extraction control-plane conformance; rerun evidence after lifecycle/receipt changes.**
6. **Source-complete — public image capability and remote descriptor control plane.** Media owns descriptor selection and HTTP byte delivery; embedded and loopback gRPC providers expose the same `MediaPublicImageAsset`; Profiles consumes the owner result without constructing URLs. Compiled/runtime Local/S3, HTTP cache/conditional GET, deployment ingress, degradation, and production remote-provider evidence remain pending.
7. **Planned — Collaborative document reference retainment (`DocsMediaReferencePolicy`).** Support `rustok-docs` block-tree embeds via `MediaAssetWritePort::retain_asset_reference` and `release_asset_reference` so media assets embedded in active document blocks are retention-safe against automated orphan-cleanup jobs; provide signed streaming delivery capability for private workspace documents, alongside blurhash and responsive rendition exposure on `MediaAssetSummary`.

## Verification

- `scripts/verify/verify-media-admin-boundary.mjs` is the fast boundary
  guardrail for the module-owned admin package. It locks the host-neutral
  `HostRuntimeContext` native adapter alongside the parallel GraphQL and REST
  adapters. The embedded host supplies `MediaAdminProvider` only with the
  Media build feature and initialized storage (or a host-selected provider).
  The UI package and shared picker depend on the owner contract, not the
  runtime. Every native endpoint verifies the authenticated tenant, action
  permission and current effective Media policy before calling the provider.
  The host pairs the provider with the uncached request authority rather than
  the native router's cached operator list projection.
- `contracts/media-fba-registry.json` is the machine-readable provider
  contract. Its static and degraded-path evidence is retained in
  `contracts/evidence/media-contract-test-static-matrix.json`,
  `contracts/evidence/media-runtime-fallback-smoke.json`, and
  `contracts/evidence/media-port-error-matrix.json`.
- The whole-module extraction pilot and public URL policy remain governed by
  `DECISIONS/2026-07-16-media-search-extraction-boundaries.md`;
  `MediaAssetSummary` is the content-free read projection used by the FBA
  contract.
- `cargo test -p rustok-media --test public_image_proxy -- --nocapture`
- `cargo test -p rustok-media --test port_conformance -- --nocapture`
- `node scripts/verify/verify-media-public-image-proxy.mjs`
- `cargo test -p rustok-media`
- `cargo test -p rustok-media-ports`
- `cargo test -p rustok-media --features s3 --test s3_lifecycle`
- `cargo xtask module validate media`
- `cargo xtask module test media`
- `npm run verify:media:admin-boundary`
- `npm run verify:media:fba`
- `cargo test -p rustok-storage --all-features`

These commands are maintainer-run and were not executed while publishing this slice. Required new evidence covers storage-relative descriptor issuance, direct-public preservation, wrong-checksum/cross-tenant masking, active/ready/image gates, object-body delivery, immutable cache/ETag, Profiles owner revalidation, embedded/loopback descriptor parity, and production Media HTTP reachability.

## Change rules

1. Media owns media metadata, lifecycle, public descriptor selection, and public byte delivery; `rustok-storage` owns none of those domain decisions.
2. Never mutate an original or rendition object in place.
3. Never query media by listing object-store folders.
4. Never use an object key as a public URL or reconstruct a public delivery URL from storage internals outside Media; object keys remain owner-internal storage identity.
5. Consumers may apply their own relation policy to the returned `MediaItem`, but may not reconstruct a public URL.
6. Never add image bytes to generic gRPC DTOs; extracted deployments route the returned descriptor to Media-owned HTTP delivery.
7. Do not claim production public-image remote parity until the extracted deployment owns a reachable public URL/byte endpoint with retained cache, authority, readiness, and rollback evidence.
8. Keep FFA/FBA status and central registry evidence synchronized with UI or transport-boundary changes.

### Historical object inventory (source implemented, execution pending)

Media's read-only tenant inventory traverses both object and staging prefixes,
compares exact owner metadata and journal identities, and samples unresolved PUT
HEAD observations. It does not authorize deletion or claim a consistent cross-store
snapshot. Sample limits bound returned data, not full traversal; provider listing
and DB failures fail the command. Optional `--verify-checksums` adds sequential streaming SHA-256 for listed canonical size-matched Ready blobs, bounded per object by the existing size policy and a 30-second deadline. Digest mismatch, body/range mismatch, invalid metadata and failed probes are distinct read-only findings. No automatic repair or deletion; missing objects remain reconciliation's responsibility. Lifecycle and CLI regression sources authored, execution pending. Local physical staging and multipart inventory remain separate provider-specific work.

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
