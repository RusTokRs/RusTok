# AI Media Connector implementation plan

## Scope

Replace the direct AI-to-Media runtime edge for the image asset task with an
embedded native connector. No change to AI payment policy, provider routing,
existing Media assets, or other AI verticals.

## Current state

- Optional module requires `ai` and `media` and selects automatic membership
  in reviewed native composition.
- Shipped tenant defaults select the connector without selecting Media.
  Effective policy requires both owners, and Media toggles do not write
  connector intent or run connector hooks. Connector opt-out is preserved.
- AI refuses to call the image provider when the sink admission fails.
- The Media owner commits asset, blob, initial translation and journal evidence
  in one database transaction and retains its existing object recovery rules.
- FFA: not applicable (no UI). FBA: embedded owner binding, no remote claim.
- Status of installed deployments is governed by admitted distributions and
  the installer; changing the source manifest does not migrate a running host.

## Release and Data Rollback Readiness

- Runtime kind: Optional
- Rollback unit: Component
- Data boundary owner: `data boundary: none`
- Native migrations: none
- Supported migration policy: none
- Predecessor standby strategy: none
- Rollback eligibility: `DeniedMaintenanceOnly`
- Previously stored assets remain Media-owned when the connector leaves the
  composition. Owner removal with in-flight generation and rollback evidence
  are still open; the connector does not infer a safe drain from tenant policy.

## Local work phases

- [x] Define the embedded owner binding, admission checks and rollback fixture.
- [ ] Verify native rollout and removal with in-flight generation.
- [ ] Define a Media-owned bytes update when a separate-process transport is needed.

## Verification

- `cargo xtask module lint ai_media_connector`
- `cargo xtask module validate ai_media_connector`
- `cargo test -p rustok-modules --test policy_commit_guard_sqlite ai_media_connector`
- `cargo test -p rustok-ai-media-connector --lib`
- `cargo test -p rustok-ai --features server --lib direct_image_asset_requires_admission_before_provider_and_preserves_receipt`
- Pending: native release adoption, PostgreSQL runtime evidence, and a separate
  authorized transport for remote Media bytes. No external inference or paid
  provider call is required by the local fixture.


## Change rules

Keep the published input contract in AI and persistence in Media. Do not
enable a provider or skip release admission from connector membership alone.
