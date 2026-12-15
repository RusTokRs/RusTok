# `rustok-profiles-storefront`

For full public interface and operational contract definitions, see [CRATE_API.md](CRATE_API.md).

Module-owned storefront surface for public profiles and follow/unfollow controls.

## Contract

- route: `/modules/profiles?handle=<profile-handle>`;
- public profile data is loaded through the audience-bound Profiles owner presentation contract;
- anonymous visitors can view only profiles allowed by the canonical visibility matrix;
- authenticated human users can read and mutate directional follow state through Social Graph owner ports;
- follow-state reads include the current optional optimistic revision without exposing relation ids;
- self profiles never render a follow action;
- authenticated owners can save or clear their preferred profile language on
  their own profile; the native and GraphQL transports require the bound
  owner and confirm the canonical locale returned by Profiles;
- a profile language does not change the interface language;
- owners can pick or clear their avatar without changing their banner. The
  picker shows the newest 50 eligible images from their own Media uploads
  in this tenant without exposing private storage URLs. Uploading from the
  picker uses the same-origin Media multipart route and requires Media
  create permission. A successful upload selects an image but does not save
  it as the avatar;
- missing, restricted, hidden, blocked, and cross-tenant profiles share one unavailable state;
- native and GraphQL transports are selected explicitly and never fall back to each other;
- authenticated native profile reads, follow writes, locale writes, and avatar reads/writes carry the expected user and tenant slug from the verified client auth scope; server functions compare both against the current AuthContext and TenantContext before returning private state or mutating an owner;
- stale or missing native identity/tenant bindings fail closed; browser-side scope checks are supplementary and are not treated as server authorization;
- the native public profile read stays anonymous; for a ready browser session
  the separate authenticated read and write functions use the shared
  AuthorizedBrowserClient, so own-profile and follow controls see the verified actor;
- missing `RUSTOK_UI_TRANSPORT_PROFILE` deliberately selects Native, while explicit values are limited to `native` and `graphql`; unknown configured values fail closed instead of silently changing transport;
- optimistic revisions are retained after successful writes and revision-bearing reads;
- after a failed write, the UI performs one read-only state refresh and never retries the mutation automatically;
- selecting and assigning an avatar calls the host-supplied `MediaOwnReadyImageReadPort`. Clearing an avatar remains available without that provider.
- avatar/banner presentation calls `MediaPublicImageReadPort`, then Profiles revalidates tenant, uploader, and image MIME before rendering;
- server composition selects one `MediaPublicImageProvider` and publishes the same wrapper through `ModuleRuntimeExtensions` to GraphQL and native server-function `HostRuntimeContext`;
- at host composition, an explicitly configured remote provider wins over an existing extension provider, which wins over the embedded Media owner service. The consumer never constructs its own provider; an absent provider leaves the profile visible without images;
- invalid remote configuration or an unavailable configured gRPC service fails server startup rather than silently falling back;
- the package never imports `GrpcMediaProvider`, tonic, Media endpoints, object keys, or public route construction;
- absolute direct-public Media descriptors remain unchanged;
- an extracted transport may rebase a root-relative Media capability descriptor against a validated public Media origin before Profiles receives it;
- storage-relative images receive a Media-owned immutable capability URL containing the asset id and active-blob SHA-256; Profiles never constructs that URL;
- opaque, missing, invalid-owner, non-image, and unavailable descriptors degrade to the package fallback without hiding the profile;
- banner imagery is decorative, avatar fallbacks retain an accessible name, follow controls expose pressed/busy state, and async status is announced through live regions;
- the storefront never reads Media or Social Graph storage directly.

## Extraction boundary

`MediaPublicImageProvider` is transport-neutral. Embedded deployments use `MediaPublicImageService`. The server may select an extracted public-image provider through `RUSTOK_PROFILE_MEDIA_PROVIDER=grpc`, a validated HTTPS gRPC endpoint, bounded connection timeout, optional TLS domain, and optional Media public origin. Plaintext transport requires explicit loopback opt-in.

The returned descriptor may point to a Media-owned HTTP capability route, but image bytes and cache behavior never cross the Profiles or gRPC control plane. Source composition carries one selected wrapper to both presentation paths. Production mutual TLS/client identity, reachable Media HTTP ingress, Local/S3 capability delivery, and retained runtime evidence remain operational gates.

## Verification

```bash
cargo check -p rustok-profiles-storefront --all-targets
cargo test -p rustok-profiles-storefront
cargo test -p rustok-media --test public_image_proxy -- --nocapture
cargo test -p rustok-media --test port_conformance -- --nocapture
cargo test -p rustok-social-graph --test follow_state_sqlite -- --nocapture
node scripts/verify/verify-media-public-image-proxy.mjs
node scripts/verify/verify-profiles-media-provider-composition.mjs
node scripts/verify/verify-profiles-storefront-boundary.mjs
```

These commands are maintainer-run and were not executed while publishing this slice.
