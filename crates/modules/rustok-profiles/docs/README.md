# `rustok-profiles` Documentation

`rustok-profiles` is the domain module for the unified public user profile in RusToK. It defines the profile boundary over platform `users` without mixing auth identity, customer, and future seller/merchant surfaces.

## Purpose

- publish the canonical profile runtime contract for public profile and author/member summaries;
- keep storage, service, transport, privacy, operation telemetry, and module-owned storefront boundaries inside the Profiles module family;
- provide downstream modules with one author/member presentation source without a direct dependency on `users`;
- provide privacy/access-policy reads from the tenant-scoped base profile row without coupling decisions to localized presentation data;
- resolve `followers_only` through bounded directional Social Graph owner reads and fail closed on owner errors;
- validate self-service avatar/banner references through the Media owner port before persisting profile links;
- expose Media-selected direct or immutable capability image descriptors through a public-safe Profiles DTO without constructing URLs locally;
- select embedded or extracted Media presentation through a typed runtime provider rather than transport-specific consumer code;
- publish a profile-by-handle storefront page and authenticated follow/unfollow control without moving domain ownership into the host application;
- expose stable operation names, error codes, outcomes, duration, and retryability for GraphQL owner writes, event publication, and CLI backfill without recording profile content or infrastructure secrets.

## Storage binding

The host supplies [StorageScope](../../../libs/rustok-api/docs/README.md#storage-scope).
Call `ProfileService::bind` once to obtain a `ProfileStore`. Its reads, backfill
planning and deprecated writes take business keys only. A lookup by handle,
user or mention starts with a bound query. Translations join the parent and
tag reads and deletes match both the binding and parent. The loader includes
the binding in its cache and batch keys. Provider responses still undergo
owner and binding checks.

Full saves and backfill share one transaction for the root, localized copy,
Taxonomy resolution, ordered tag links and publication. An empty tag list
clears only the bound profile's links. Backfill never overwrites a concurrent
winner. After a unique conflict it looks for the same user in the same
binding before reporting a skipped creation. Deprecated compatibility writes share
the storage logic but lack event publication. Production writers must use
`ProfileMutationService`.

GraphQL keeps the existing `tenantId` hint and receipt for clients that
detect a changed session. The hint can only confirm the server binding. The
receipt is projected from the admitted operation, never from a profile row.
The CLI keeps the existing report keys and uses the host's workspace. No
database migration or rewrite of existing profiles is needed.

## Profile edits

The native facade checks the current actor at the GraphQL boundary and
opens a [bound write](../../../libs/rustok-core/docs/README.md#bound-writes)
for handle, content, locale, visibility and media edits. Commands receive
a locked profile. They cannot select another project. The existing unique
index on profile and locale arbitrates translation updates, which preserve
the original ID and creation time. Locale changes require a readable copy,
including through the deprecated compatibility method.

The selected transactional writer records `ProfileUpdated` before commit.
Publication failure rolls back both profile and translation. The facade
reloads presentation through the owner reader after commit, so a read
failure at that point cannot roll back a committed edit. Provisioning and
account deactivation keep their own transactions. Deactivation uses the
Auth-owned `UserDeleted` event.

## Scope

- profile aggregate: `profiles`, `profile_translations`, `profile_tags`;
- `ProfileService`, `ProfilesReader`, `ProfileSummary`, and related DTO/enum contracts;
- `ProfilePrivacyReadPort` and the owner-local `ProfilePrivacyService` base-row adapter;
- mention lookup resolves a bounded handle batch from Profiles identity state
  without loading localized copy or Taxonomy tags. It omits missing and
  ineligible targets. The composing owner still revalidates the target on its
  write transaction; PostgreSQL takes ordered share locks during that recheck;
- bounded follower-policy composition through `SocialGraphPrivacyReadPort`;
- profile media owner/tenant/image validation over Media owner results;
- `MediaPublicImageProvider`, a transport-neutral `Arc<dyn MediaPublicImageReadPort>` wrapper supplied through schema/runtime extensions;
- `ProfileImagePresentation`, which accepts Media-selected absolute or root-relative image descriptors and rejects storage-relative/opaque/non-image descriptors that have not been made public by Media;
- public handle, display name, bio, avatar/banner references, locale, and visibility policy;
- GraphQL read/write surfaces for public profile lookup and self-service edit paths;
  self-service mutations require a human account in the request tenant.
  `updateMyProfileMedia` patches the avatar and banner independently: omit a
  slot to retain it, send `null` to remove it, or pass a Media asset UUID
  validated for the caller, tenant and slot. An empty patch is invalid; the
  media write still commits atomically with `profile.updated`.
- `rustok-profiles-storefront` with `core`, explicit native/GraphQL `transport`, locale bundles, and Leptos UI;
- `PROFILE_OPERATION_TARGET`, `PROFILE_BACKFILL_OPERATION`, `ProfileOperation`, `ProfileOperationTimer`, `ProfileBackfillTimer`, and stable `ProfileError` code/retryability classification;
- event contract `profile.updated` and owner-local CLI backfill path for existing users.

## Integration

- `users` remains the identity/security boundary and does not become the public profile source;
- `rustok-customer` remains a separate commerce-domain profile with optional linkage to `user_id`;
- `rustok-blog` and `rustok-forum` use request-scoped audience-aware profile summary batches for author presentation;
- notification recipient policy consumes the privacy owner port without reading profile translations, tags, or foreign tables;
- `rustok-social-graph` owns follow persistence, actor binding, tenant scope, batch caps, directional reads, and follow mutations. Profiles' runtime links only the [published privacy read contract](../../rustok-social-graph/ports/README.md) for followers-only decisions. The selected `SocialGraphPrivacyRuntime` is supplied by the host before the shared reader, GraphQL loaders and native storefront are composed. Missing or invalid follower evidence fails closed; ordinary visibility remains owner-local. The separate revision-bearing follow-state and mutation adapters retain their existing owner binding;
- The host supplies `MediaOwnReadyImageProvider` for authenticated image selection and validation. Profiles and its storefront depend only on `rustok-media-ports`, not the Media or storage implementation.
- `rustok-media` owns media lookup, public-addressability classification, capability URL construction, active-blob validation, and public byte delivery;
- GraphQL receives `MediaPublicImageProvider` from schema data or `ModuleRuntimeExtensions`; native storefront receives it from `HostRuntimeContext`. The host alone selects the embedded or remote provider. Without a provider, the profile stays visible without its images;
- Public profile image presentation never imports `GrpcMediaProvider`, tonic, Media endpoint configuration, object storage, or public route strings;
- Taxonomy owns the shared dictionary for `profile_tags`; Profiles owns attachments. The host supplies `ProfileTaxonomyRuntime`: the published `rustok-taxonomy-ports` read contract resolves tag snapshots with each profile’s requested/preferred/tenant locale chain, while Distribution binds the native outgoing writer to the existing embedded Taxonomy owner operation. Tag attachment, vocabulary writes and `profile.updated` remain in the caller transaction. Missing or malformed provider evidence cannot create attachments; no independent write topology is promised;
- `apps/storefront` mounts the manifest-declared `ProfilesView`; it does not own profile policy, Media provider selection, or follow state;
- native storefront server functions and GraphQL adapters use the same Profiles, Media, and Social Graph owner contracts and never fall back between their own page-data transports;
- GraphQL self-service writes and `profile.updated` publication emit `rustok_profiles::operations` records containing only operation, tenant/user correlation, outcome, duration, stable error code, and retryability;
- CLI backfill emits one aggregate `profile.backfill` record per command with tenant scope, dry-run/event flags, stage, counters, outcome, duration, stable error code, and retryability; it does not emit per-user telemetry;
- operation telemetry must not contain source email, generated handle, display copy, bio, locale values, Media ids/URLs, object keys, storage paths, or provider endpoints.

## Extraction boundary

Media control-plane descriptor selection may be embedded or remote because both implement `MediaPublicImageReadPort`. The returned descriptor can point to Media-owned HTTP delivery; binary image bytes and cache behavior never enter Profiles or generic gRPC DTOs. Deployment composition must register the selected provider and make its public descriptor URL reachable. Until compiled/live embedded and extracted-provider evidence exists, Profiles FBA remains `not_started`.

## Verification

- `cargo xtask module validate profiles`
- `cargo xtask module test profiles`
- `cargo check -p rustok-profiles-storefront --all-targets`
- `cargo test -p rustok-profiles-storefront`
- `cargo test -p rustok-media --test public_image_proxy -- --nocapture`
- `cargo test -p rustok-media --test port_conformance -- --nocapture`
- `cargo test -p rustok-social-graph --test follow_sqlite -- --nocapture`
- `node scripts/verify/verify-media-public-image-proxy.mjs`
- `node scripts/verify/verify-profiles-storefront-boundary.mjs`
- targeted tests for handle policy, locale fallback, summary batching, GraphQL self-service/public visibility, profile backfill, privacy audience/tenant isolation, follower overlay policy, media owner/tenant/MIME validation, public descriptor presentation, provider selection, stable operation/error classification, aggregate backfill stages/counters, sensitive-field telemetry exclusion, storefront input preparation, transport contract strings, and profile presentation helpers;
- storefront route/i18n/module-package and operation-telemetry verification after maintainer compilation.

## Related documents

- [README crate](../README.md)
- [Implementation plan](./implementation-plan.md)
- [Storefront package](../storefront/README.md)
- [Platform documentation map](../../../../docs/index.md)
- [poison-dedup-recovery-window-checkpoint.md](./poison-dedup-recovery-window-checkpoint.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [poison-duplicate-dlq-operations-checkpoint.md](./poison-duplicate-dlq-operations-checkpoint.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [poison-duplicate-moving-window-external-observer-runtime-checkpoint.md](./poison-duplicate-moving-window-external-observer-runtime-checkpoint.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [poison-duplicate-moving-window-scan-checkpoint.md](./poison-duplicate-moving-window-scan-checkpoint.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
- [poison-duplicate-rolling-window-checkpoint.md](./poison-duplicate-rolling-window-checkpoint.md) — source-ready owner note; runtime execution and admission remain maintainer-owned.
